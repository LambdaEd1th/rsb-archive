use super::super::{
    PtxGpuCodec, Result,
    dispatch::{create_uniform, dispatch_groups, groups},
    params::{AstcParams, DecodeParams, PackedParams},
    pipelines::Kernel,
    util::usize_to_u32,
};
use super::{buffers::STORAGE, plan::rgba_bytes};
use crate::ptx::{ChannelOrder, PtxFormat, PtxPayload, codec::packed::PackedPixelFormat};
use wgpu::{BindingResource, Buffer, CommandEncoder, util::DeviceExt};

impl PtxGpuCodec {
    /// Write decoded rows directly into a buffer. Only uploads to a renderable
    /// texture need a padded stride. Readbacks and resize passes use tight rows.
    pub(super) fn decode_buffer(
        &self,
        encoder: &mut CommandEncoder,
        payload: &PtxPayload<'_>,
        kernel: Kernel,
        stride: u32,
    ) -> Result<Buffer> {
        let pipelines = self.pipelines.as_ref().expect("compute plan");
        let d = payload.descriptor();
        let (width, height) = (d.width, d.height);
        let mut workgroups = groups(width, height);
        let mut tables = None;
        let label = "PTX decode parameters";
        let uniform = match d.format {
            PtxFormat::Astc {
                block_width,
                block_height,
            } => {
                let table = pipelines.astc_table(&self.device, block_width, block_height);
                tables = Some(table.data.as_entire_binding());
                workgroups = [width.div_ceil(block_width), height.div_ceil(block_height)];
                create_uniform(
                    &self.device,
                    &AstcParams {
                        width,
                        height,
                        block_width,
                        block_height,
                        columns: workgroups[0],
                        stride,
                        partitions: table.partitions,
                        ldr_endpoints: crate::ptx::codec::astc::LDR_ENDPOINTS,
                    },
                    label,
                )
            }
            PtxFormat::Etc1
            | PtxFormat::Etc1A8
            | PtxFormat::Etc1CompressedAlpha
            | PtxFormat::Etc1Palette
            | PtxFormat::Pvrtc4BppRgba
            | PtxFormat::Pvrtc4BppRgbaA8 => {
                let alpha_mode = match d.format {
                    PtxFormat::Etc1A8 | PtxFormat::Pvrtc4BppRgbaA8 => 1,
                    PtxFormat::Etc1CompressedAlpha => 2,
                    PtxFormat::Etc1Palette => 3,
                    _ => 0,
                };
                create_uniform(
                    &self.device,
                    &DecodeParams {
                        width,
                        height,
                        alpha_offset: if payload.alpha().is_some() {
                            usize_to_u32(payload.color().len())?
                        } else {
                            0
                        },
                        reserved: 0,
                        blocks_x: width.div_ceil(4),
                        blocks_y: height.div_ceil(4),
                        output_stride_words: stride,
                        alpha_mode,
                    },
                    label,
                )
            }
            format => {
                let packed = PackedPixelFormat::from_ptx(format)?;
                let bytes_per_pixel = packed.byte_len() as u32;
                create_uniform(
                    &self.device,
                    &PackedParams {
                        width,
                        height,
                        pitch: d.row_pitch.unwrap_or(width * bytes_per_pixel),
                        bytes_per_pixel,
                        format: packed as u32,
                        bgra: u32::from(d.channel_order == ChannelOrder::Bgra),
                        tiled: u32::from(format.is_tiled()),
                        stride,
                    },
                    label,
                )
            }
        };
        let input = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("PTX encoded bytes"),
                contents: payload.data(),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let output = self
            .buffers
            .take(&self.device, rgba_bytes(stride, height), STORAGE);
        let mut bindings = vec![
            input.as_entire_binding(),
            output.as_entire_binding(),
            uniform.as_entire_binding(),
        ];
        bindings.extend(tables);
        dispatch_groups(
            &self.device,
            encoder,
            pipelines.decoder(&self.device, kernel),
            &bindings,
            workgroups,
            "PTX decode",
        );
        Ok(output)
    }

    pub(super) fn sample(
        &self,
        encoder: &mut CommandEncoder,
        source: BindingResource<'_>,
        [w, h]: [u32; 2],
        [width, height]: [u32; 2],
    ) -> Buffer {
        let pipelines = self.pipelines.as_ref().expect("compute plan");
        let kernel = match source {
            BindingResource::TextureView(_) => Kernel::Sample,
            _ => Kernel::Resize,
        };
        let output = self
            .buffers
            .take(&self.device, rgba_bytes(width, height), STORAGE);
        let uniform = create_uniform(&self.device, &[width, height, w, h], "PTX preview size");
        dispatch_groups(
            &self.device,
            encoder,
            pipelines.decoder(&self.device, kernel),
            &[
                source,
                output.as_entire_binding(),
                uniform.as_entire_binding(),
            ],
            groups(width, height),
            "PTX sample",
        );
        output
    }
}
