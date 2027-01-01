use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct DecodeParams {
    pub width: u32,
    pub height: u32,
    pub alpha_offset: u32,
    pub reserved: u32,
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
    pub stride: u32,
}
