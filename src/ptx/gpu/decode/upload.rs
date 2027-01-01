use super::super::{DecodeBackend, PtxGpuCodec, PtxGpuTexture, Result};
use super::plan::{Source, upload_stride};
use crate::ptx::{PtxDecoder, PtxPayload};
use wgpu::{TexelCopyBufferLayout, Texture, TextureFormat};

impl PtxGpuCodec {
    /// Upload a validated PTX, preserving row pitch and channel order. The
    /// returned view is sRGB. Use the logical dimensions for preview layout.
    pub fn upload_payload(
        &self,
        payload: &PtxPayload<'_>,
        label: Option<&str>,
    ) -> Result<PtxGpuTexture> {
        let d = payload.descriptor();
        let (w, h) = (d.width, d.height);
        let (texture, backend) = match self.plan(payload, None)? {
            Source::Native(format) => {
                let texture = self.upload_native(payload, format.add_srgb_suffix(), label);
                let backend = if format.is_compressed() {
                    DecodeBackend::HardwareCompressed
                } else {
                    DecodeBackend::Direct
                };
                (texture, backend)
            }
            Source::Compute(kernel) => {
                let stride = upload_stride(w);
                let mut encoder = self
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor { label });
                let output = self.decode_buffer(&mut encoder, payload, kernel, stride)?;
                let texture = self.texture(w, h, TextureFormat::Rgba8UnormSrgb, label);
                encoder.copy_buffer_to_texture(
                    wgpu::TexelCopyBufferInfo {
                        buffer: &output,
                        layout: layout(stride * 4),
                    },
                    texture.as_image_copy(),
                    texture.size(),
                );
                self.queue.submit(Some(encoder.finish()));
                self.buffers.recycle(output);
                (texture, DecodeBackend::Compute)
            }
            Source::Cpu => {
                let rgba = PtxDecoder::decode_payload(payload)?;
                let texture = self.texture(w, h, TextureFormat::Rgba8UnormSrgb, label);
                self.queue.write_texture(
                    texture.as_image_copy(),
                    rgba.as_raw(),
                    layout(w * 4),
                    texture.size(),
                );
                (texture, DecodeBackend::CpuFallback)
            }
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(PtxGpuTexture::new(texture, view, w, h, backend))
    }

    pub(super) fn upload_native(
        &self,
        payload: &PtxPayload<'_>,
        format: TextureFormat,
        label: Option<&str>,
    ) -> Texture {
        let d = payload.descriptor();
        let (bw, bh) = format.block_dimensions();
        let cols = d.width.div_ceil(bw);
        let rows = d.height.div_ceil(bh);
        let pitch = if format.is_compressed() {
            cols * format.block_copy_size(None).expect("color texture")
        } else {
            d.row_pitch.unwrap_or(d.width * 4)
        };
        let texture = self.texture(cols * bw, rows * bh, format, label);
        self.queue.write_texture(
            texture.as_image_copy(),
            payload.color(),
            layout(pitch),
            texture.size(),
        );
        texture
    }

    fn texture(
        &self,
        width: u32,
        height: u32,
        format: TextureFormat,
        label: Option<&str>,
    ) -> Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }
}

fn layout(pitch: u32) -> TexelCopyBufferLayout {
    TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(pitch),
        rows_per_image: None,
    }
}
