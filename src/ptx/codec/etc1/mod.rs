//! Ericsson Texture Compression (ETC1) codec and PvZ alpha variants.

mod alpha;
mod block;
mod decode;
mod edit;
mod encode;
mod fit;
mod palette;
mod plane;

pub(crate) use alpha::{apply_a8, apply_palette};
pub use block::{ETC1_MODIFIERS, color_clamp, decode_etc1_block};
pub use decode::{
    decode_etc1_a8_rgba8, decode_etc1_rgba8, decode_palette_alpha_rgba8,
    decode_palette_alpha_values,
};
#[cfg(feature = "gpu-core")]
pub(crate) use edit::Etc1Edit;
pub(crate) use edit::replace_region;
pub use encode::{encode_alpha, encode_palette_alpha_rgba8};
pub use fit::{encode_etc1_alpha_block, gen_etc1 as encode_etc1_block, gen_etc1, vertical_etc1};
pub(crate) use palette::{encode_palette, palette_size};
pub(crate) use plane::{Etc1Plane, apply_etc1, decode_plane, encode_plane};
