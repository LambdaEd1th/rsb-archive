use crate::ptx::{ChannelOrder, PtxDescriptor, PtxResult, codec::packed::PackedPixelFormat};
use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct DecodeParams {
    pub width: u32,
    pub height: u32,
    pub alpha_offset: u32,
    pub block_width: u32,
    pub blocks_x: u32,
    pub blocks_y: u32,
    pub output_stride_words: u32,
    pub alpha_mode: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct BlockEncodeParams {
    pub width: u32,
    pub height: u32,
    pub block_width: u32,
    pub block_height: u32,
    pub blocks_x: u32,
    pub blocks_y: u32,
    pub output_offset_words: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct AlphaEncodeParams {
    pub width: u32,
    pub height: u32,
    pub reserved_0: u32,
    pub reserved_1: u32,
    pub words_per_row: u32,
    pub reserved_2: u32,
    pub output_offset_words: u32,
    pub mode: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct AstcParams {
    pub width: u32,
    pub height: u32,
    pub block_width: u32,
    pub block_height: u32,
    pub columns: u32,
    pub stride: u32,
    pub partitions: u32,
    pub ldr_endpoints: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct PackedParams {
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub bytes_per_pixel: u32,
    pub format: u32,
    pub bgra: u32,
    pub tiled: u32,
    // RGBA-side stride in words for decoded pixels or bytes for the source
    // of an encode (input rows need not start on a word boundary).
    pub stride: u32,
}

impl PackedParams {
    pub fn new(d: PtxDescriptor, stride: u32) -> PtxResult<Self> {
        if d.format == crate::ptx::PtxFormat::Bgra8A8 {
            return Ok(Self {
                width: d.width,
                height: d.height,
                pitch: d.width * 4,
                bytes_per_pixel: 4,
                format: 149,
                bgra: 1,
                tiled: 0,
                stride,
            });
        }
        let format = PackedPixelFormat::from_ptx(d.format)?;
        let bytes_per_pixel = format.byte_len() as u32;
        Ok(Self {
            width: d.width,
            height: d.height,
            pitch: if d.format.is_tiled() {
                // Physical width of one row of complete 32x32 u16 tiles.
                d.width.div_ceil(32) * 64
            } else {
                d.row_pitch.unwrap_or(d.width * bytes_per_pixel)
            },
            bytes_per_pixel,
            format: format as u32,
            bgra: u32::from(d.channel_order == ChannelOrder::Bgra),
            tiled: u32::from(d.format.is_tiled()),
            stride,
        })
    }
}
