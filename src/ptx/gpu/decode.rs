pub(super) mod buffers;
mod compute;
mod plan;
mod upload;

use self::{buffers::STAGING, plan::Source};
use super::{
    PtxGpuCodec, PtxGpuError, PtxGpuTexture, PtxTextureDescriptor, Result, readback::map_buffer,
};
use crate::ptx::{PtxDecoder, PtxDescriptor, PtxPayload};
use image::imageops;

impl<'a> PtxTextureDescriptor<'a> {
    fn payload(self) -> Result<PtxPayload<'a>> {
        if !self.format.supports_gpu_decode() {
            return Err(PtxGpuError::unsupported(self.format));
        }
        let d = PtxDescriptor::new(self.width, self.height, self.format)?;
        Ok(PtxPayload::parse(self.data, d)?)
    }
}

impl PtxGpuCodec {
    pub fn upload(&self, descriptor: PtxTextureDescriptor<'_>) -> Result<PtxGpuTexture> {
        self.upload_payload(&descriptor.payload()?, descriptor.label)
    }

    /// Decode a tightly packed texture into RGBA8 pixels.
    pub async fn decode_rgba8(&self, descriptor: PtxTextureDescriptor<'_>) -> Result<Vec<u8>> {
        self.decode_payload(&descriptor.payload()?).await
    }

    /// Decode a previously resolved layout, including pitched, tiled and
    /// multi-plane RSB payloads. The returned rows contain no padding.
    pub async fn decode_payload(&self, payload: &PtxPayload<'_>) -> Result<Vec<u8>> {
        let d = payload.descriptor();
        self.decode_preview(payload, d.width, d.height).await
    }

    /// Decode and optionally downsample to a nonzero size within the source.
    /// Filtering occurs before readback. A device lacking compute or sufficient
    /// buffer capacity falls back to the CPU codec and the same triangle filter.
    pub async fn decode_preview(
        &self,
        payload: &PtxPayload<'_>,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        let d = payload.descriptor();
        let src = [d.width, d.height];
        let dst = [width, height];
        let plan = self.plan(payload, Some(dst))?;
        if matches!(plan, Source::Cpu) {
            let image = PtxDecoder::decode_payload(payload)?;
            return Ok(if src == dst {
                image.into_raw()
            } else {
                imageops::resize(&image, width, height, imageops::FilterType::Triangle).into_raw()
            });
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("PTX readback"),
            });
        let mut intermediate = None;
        let output = match plan {
            Source::Native(format) => {
                // Use linear UNORM for byte readback. Rendering to the screen
                // instead uses the sRGB counterpart in upload_payload.
                let texture = self.upload_native(payload, format, Some("PTX source"));
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                self.sample(
                    &mut encoder,
                    wgpu::BindingResource::TextureView(&view),
                    src,
                    dst,
                )
            }
            Source::Compute(kernel) => {
                let decoded = self.decode_buffer(&mut encoder, payload, kernel, d.width)?;
                if src == dst {
                    decoded
                } else {
                    let resized = self.sample(&mut encoder, decoded.as_entire_binding(), src, dst);
                    intermediate = Some(decoded);
                    resized
                }
            }
            Source::Cpu => unreachable!(),
        };
        let staging = self.buffers.take(&self.device, output.size(), STAGING);
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, output.size());
        self.queue.submit(Some(encoder.finish()));
        if let Some(buffer) = intermediate {
            self.buffers.recycle(buffer);
        }
        self.buffers.recycle(output);
        let bytes = map_buffer(&self.device, &staging).await?;
        self.buffers.recycle(staging);
        Ok(bytes)
    }
}
