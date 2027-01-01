//! Choose a path before allocating or submitting anything. The same payload
//! can fit as a sampled texture but exceed the device's storage binding limit.
use super::super::{
    PtxGpuCodec, PtxGpuError, Result, dispatch::groups, pipelines::Kernel, util::align_u32,
};
use crate::ptx::{ChannelOrder, PtxFormat, PtxPayload, codec::astc};
use wgpu::{Features, TextureFormat};

#[derive(Debug, Clone, Copy)]
pub(super) enum Source {
    Native(TextureFormat),
    Compute(Kernel),
    Cpu,
}

impl PtxGpuCodec {
    /// None denotes upload for rendering, Some denotes an RGBA readback.
    pub(super) fn plan(
        &self,
        payload: &PtxPayload<'_>,
        target: Option<[u32; 2]>,
    ) -> Result<Source> {
        let d = payload.descriptor();
        let (w, h) = (d.width, d.height);
        let limit = self.limits.max_texture_dimension_2d;
        let texture_fits = w.max(h) <= limit;
        if let Some([width, height]) = target {
            payload.validate_region(0, 0, width, height)?;
            // Keep the filter's per-invocation footprint bounded. Very large
            // ratios are handled by image's separable CPU implementation.
            if !self.supports_compute()
                || !self.fits_dispatch(groups(width, height))
                || w.div_ceil(width) > 32
                || h.div_ceil(height) > 32
                || !self.fits_storage(rgba_bytes(width, height))
            {
                return Ok(Source::Cpu);
            }
        } else if !texture_fits {
            return Err(PtxGpuError::TextureTooLarge {
                width: w,
                height: h,
                limit,
            });
        }

        let features = self.device.features();
        let native = texture_fits
            && (target.is_none() || self.limits.max_sampled_textures_per_shader_stage > 0);
        let (kernel, workgroups) = match d.format {
            PtxFormat::Astc {
                block_width: bw,
                block_height: bh,
            } => {
                let compatible = astc::gpu::validate(payload.color(), w, bw, bh)?;
                if native
                    && compatible
                    && features.contains(Features::TEXTURE_COMPRESSION_ASTC)
                    && w.div_ceil(bw) <= limit / bw
                    && h.div_ceil(bh) <= limit / bh
                {
                    return Ok(Source::Native(astc_texture_format(bw, bh)?));
                }
                if self.limits.max_storage_buffers_per_shader_stage < 3
                    || self.limits.max_compute_workgroup_size_x < 32
                    || self.limits.max_compute_workgroup_storage_size < 480
                    || self.limits.max_bindings_per_bind_group < 4
                    || !self.fits_storage(astc::gpu::MAX_TABLE_BYTES)
                {
                    return Ok(Source::Cpu);
                }
                (Kernel::Astc, [w.div_ceil(bw), h.div_ceil(bh)])
            }
            PtxFormat::Etc1
                if native
                    && features.contains(Features::TEXTURE_COMPRESSION_ETC2)
                    && w.div_ceil(4) <= limit / 4
                    && h.div_ceil(4) <= limit / 4
                    && etc2_compatible(payload.color()) =>
            {
                return Ok(Source::Native(TextureFormat::Etc2Rgb8Unorm));
            }
            format if format.is_etc1() => (Kernel::Etc, groups(w, h)),
            PtxFormat::Pvrtc4BppRgba | PtxFormat::Pvrtc4BppRgbaA8 => (Kernel::Pvrtc, groups(w, h)),
            PtxFormat::Rgba8888 | PtxFormat::Argb8888
                if native && d.row_pitch.is_none_or(|v| v.is_multiple_of(4)) =>
            {
                let format =
                    if d.format == PtxFormat::Argb8888 || d.channel_order == ChannelOrder::Bgra {
                        TextureFormat::Bgra8Unorm
                    } else {
                        TextureFormat::Rgba8Unorm
                    };
                return Ok(Source::Native(format));
            }
            PtxFormat::Unknown(_) => return Err(PtxGpuError::UnsupportedFormat),
            _ => (Kernel::Packed, groups(w, h)),
        };
        let stride = if target.is_some() {
            w
        } else {
            upload_stride(w)
        };
        if self.supports_compute()
            && self.fits_dispatch(workgroups)
            && self.fits_storage(payload.data().len() as u64)
            && self.fits_storage(rgba_bytes(stride, h))
        {
            Ok(Source::Compute(kernel))
        } else {
            Ok(Source::Cpu)
        }
    }
}

pub(super) fn upload_stride(width: u32) -> u32 {
    align_u32(width, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT / 4)
}

pub(super) fn rgba_bytes(stride: u32, height: u32) -> u64 {
    (u64::from(stride) * u64::from(height)).saturating_mul(4)
}

// ETC2 reinterprets a differential overflow as one of its new color modes.
// Keep ETC1 decoder semantics for those blocks by using the compute path.
fn etc2_compatible(bytes: &[u8]) -> bool {
    bytes.as_chunks::<8>().0.iter().all(|block| {
        block[3] & 2 == 0
            || block[..3].iter().all(|&c| {
                let delta = ((c as i8) << 5) >> 5;
                (0..32).contains(&((c >> 3) as i8 + delta))
            })
    })
}

fn astc_texture_format(width: u32, height: u32) -> Result<wgpu::TextureFormat> {
    use wgpu::AstcBlock::*;
    let block = match (width, height) {
        (4, 4) => B4x4,
        (5, 4) => B5x4,
        (5, 5) => B5x5,
        (6, 5) => B6x5,
        (6, 6) => B6x6,
        (8, 5) => B8x5,
        (8, 6) => B8x6,
        (8, 8) => B8x8,
        (10, 5) => B10x5,
        (10, 6) => B10x6,
        (10, 8) => B10x8,
        (10, 10) => B10x10,
        (12, 10) => B12x10,
        (12, 12) => B12x12,
        _ => return Err(PtxGpuError::InvalidAstcFootprint { width, height }),
    };
    Ok(wgpu::TextureFormat::Astc {
        block,
        channel: wgpu::AstcChannel::Unorm,
    })
}
