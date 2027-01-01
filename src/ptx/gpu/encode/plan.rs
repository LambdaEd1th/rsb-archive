//! Plan bounded, independently encodable rows. Splits are always at block
//! boundaries so a partial block sees the same edge as a whole-image encode.
use super::super::{
    PtxGpuCodec, Result,
    dispatch::groups,
    params::{AlphaEncodeParams, BlockEncodeParams, PackedParams},
    pipelines::Kernel,
    util::{align_usize, usize_to_u32},
};
use super::Job;
use crate::ptx::{AstcQuality, PtxDescriptor, PtxFormat, PtxPayloadLayout, codec::astc};

// The palette count and 16 entries are inserted once on the host. The
// index stream can start at an unaligned byte in the final PTX payload.
pub(super) const PALETTE: [u8; 17] = [16, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

#[derive(Clone, Copy)]
pub(super) struct Pass {
    pub kernel: Kernel,
    pub uniform: [u32; 8],
    pub groups: [u32; 2],
}

pub(super) struct Strip {
    pub rows: u32,
    pub stride: u32,
    pub color_len: usize,
    pub output_len: usize,
    pub storage_size: u64,
    pub passes: Vec<Pass>,
}

impl Job<'_> {
    pub(super) fn plan(&self, mut d: PtxDescriptor) -> Result<Option<Strip>> {
        let alignment = match d.format {
            PtxFormat::Astc { block_height, .. } => block_height,
            PtxFormat::Pvrtc1Rgba2Bpp => 8,
            PtxFormat::Pvrtc1Rgba4Bpp | PtxFormat::Pvrtc1Rgb4BppA8 => 4,
            f if f.is_etc1() => 4,
            f if f.is_tiled() => 32,
            _ => 1,
        };
        loop {
            if let Some(strip) = self.try_rows(d)? {
                return Ok(Some(strip));
            }
            let units = (d.height - 1) / alignment;
            if units == 0 {
                return Ok(None);
            }
            d.height = units.div_ceil(2) * alignment;
        }
    }

    pub(super) fn try_rows(&self, d: PtxDescriptor) -> Result<Option<Strip>> {
        let codec = self.codec;
        let (width, height) = (d.width, d.height);
        let packed = d.format.bytes_per_pixel().is_some() || d.format.is_tiled();
        let stride = if packed { self.stride } else { width * 4 };
        if !codec.fits_storage(u64::from(stride) * u64::from(height)) {
            return Ok(None);
        }

        let layout = PtxPayloadLayout::for_encode(d)?;
        let output_len = if d.format == PtxFormat::Etc1Palette {
            layout.total_len - PALETTE.len()
        } else {
            layout.total_len
        };
        if !codec.fits_storage(output_len as u64) {
            return Ok(None);
        }
        let storage_size = align_usize(output_len, 4)? as u64;
        let mut passes = Vec::with_capacity(3);
        let offset = usize_to_u32(layout.color.end)? / 4;
        let block = |kernel, bw, bh, output_offset_words, flags| {
            let params = BlockEncodeParams {
                width,
                height,
                block_width: bw,
                block_height: bh,
                blocks_x: width.div_ceil(bw),
                blocks_y: height.div_ceil(bh),
                output_offset_words,
                flags,
            };
            Pass {
                kernel,
                uniform: bytemuck::cast(params),
                groups: groups(params.blocks_x, params.blocks_y),
            }
        };
        match d.format {
            PtxFormat::Astc {
                block_width: bw,
                block_height: bh,
            } => {
                passes.push(block(
                    Kernel::EncodeAstc,
                    bw,
                    bh,
                    0,
                    astc::preview_modes(bw, bh),
                ));
                if codec.supports_astc_search() {
                    // Bound the work of one submission independently of the
                    // device's buffer size, even for multi-megapixel atlases.
                    const MAX_TEXELS: u64 = 512 * 1024;
                    let texels = u64::from(width.div_ceil(bw))
                        * u64::from(height.div_ceil(bh))
                        * u64::from(bw * bh);
                    if height > bh && texels > MAX_TEXELS {
                        return Ok(None);
                    }
                    passes.push(Pass::astc_search(width, height, bw, bh, self.quality));
                } else if self.quality != AstcQuality::FASTEST {
                    // The initial preview pass alone cannot honor higher effort.
                    return Ok(None);
                }
            }
            f if f.is_etc1() => {
                passes.push(block(Kernel::EncodeEtc1, 4, 4, 0, 0));
                if f == PtxFormat::Etc1CompressedAlpha {
                    passes.push(block(Kernel::EncodeEtc1, 4, 4, offset, 2));
                }
            }
            f if f.is_pvrtc1() => {
                let bw = if f == PtxFormat::Pvrtc1Rgba2Bpp { 8 } else { 4 };
                let flags = u32::from(self.include_alpha && f != PtxFormat::Pvrtc1Rgb4BppA8);
                passes.push(block(Kernel::EncodePvrtcEndpoints, bw, 4, 0, flags));
                passes.push(block(Kernel::EncodePvrtcModulation, bw, 4, 0, flags));
            }
            _ => {
                let words = usize_to_u32(layout.color.end)?.div_ceil(4);
                let params = PackedParams::new(d, stride)?;
                let words_per_row = params.pitch.div_ceil(4);
                passes.push(Pass {
                    kernel: Kernel::EncodePacked,
                    uniform: bytemuck::cast(params),
                    groups: groups(words_per_row, words.div_ceil(words_per_row)),
                });
            }
        }

        let alpha = match d.format {
            PtxFormat::Etc1A8 | PtxFormat::Pvrtc1Rgb4BppA8 | PtxFormat::Bgra8A8 => Some((4, 1)),
            PtxFormat::Etc1Palette => Some((8, 3)),
            _ => None,
        };
        if let Some((pixels_per_word, mode)) = alpha {
            // Words can straddle consecutive rows for odd widths.
            let words = (width * height).div_ceil(pixels_per_word);
            let words_per_row = width.div_ceil(pixels_per_word);
            passes.push(Pass {
                kernel: Kernel::EncodeAlpha,
                uniform: bytemuck::cast(AlphaEncodeParams {
                    width,
                    height,
                    reserved_0: 0,
                    reserved_1: 0,
                    words_per_row,
                    reserved_2: 0,
                    output_offset_words: offset,
                    mode,
                }),
                groups: groups(words_per_row, words.div_ceil(words_per_row)),
            });
        }
        if !passes.iter().all(|p| codec.fits_dispatch(p.groups)) {
            return Ok(None);
        }
        Ok(Some(Strip {
            rows: height,
            stride,
            color_len: layout.color.end,
            output_len,
            storage_size,
            passes,
        }))
    }
}

impl PtxGpuCodec {
    /// Whether the device can refine the initial ASTC fit. Large inputs
    /// must also fit at least one block row within the dispatch limits.
    pub fn supports_astc_search(&self) -> bool {
        self.supports_compute()
            && self.limits.max_storage_buffers_per_shader_stage >= 3
            && self.limits.max_bindings_per_bind_group >= 4
            && self.limits.max_compute_workgroup_size_x >= 32
            && self.limits.max_compute_workgroup_storage_size >= 256
            && self.fits_storage(astc::gpu::search::MAX_BYTES)
    }
}

impl Pass {
    fn astc_search(width: u32, height: u32, bw: u32, bh: u32, quality: AstcQuality) -> Self {
        let (lanes, refinements) = match quality.get() {
            0..=9 => (8, 1),
            10..=34 => (16, 1),
            35..=74 => (24, 2),
            75..=98 => (32, 2),
            99 => (32, 3),
            _ => (32, 4),
        };
        let (cols, rows) = (width.div_ceil(bw), height.div_ceil(bh));
        Self {
            kernel: Kernel::SearchAstc { bw, bh },
            uniform: [width, height, bw, bh, cols, rows, refinements, lanes],
            groups: [cols, rows],
        }
    }

    /// Each PVRTC strip reads local RGBA rows but addresses a single global
    /// Morton plane. A8 is row-major, immediately following that entire plane.
    pub fn pvrtc_strip(mut self, row: u32, height: u32, color_len: usize) -> Self {
        if self.kernel == Kernel::EncodeAlpha {
            let mut params: AlphaEncodeParams = bytemuck::cast(self.uniform);
            params.output_offset_words = (color_len / 4) as u32 + row * (params.width / 4);
            self.uniform = bytemuck::cast(params);
        } else {
            let mut params: BlockEncodeParams = bytemuck::cast(self.uniform);
            params.blocks_y = height / 4;
            params.output_offset_words = row / 4;
            self.uniform = bytemuck::cast(params);
        }
        self
    }
}
