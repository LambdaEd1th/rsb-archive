//! Pure Rust ASTC LDR codec.

mod decode;
mod decoder_core;
mod edit;
mod encode;
mod fit;
mod format;
mod grid;
mod pack;
mod partition;
mod search;
mod sequence;

pub use decode::decode_astc_rgba8;
pub(crate) use edit::replace_region;
pub use encode::encode_astc_rgba8;
pub use format::{ASTC_BLOCK_SIZES, AstcQuality, astc_data_size, is_valid_astc_block_size};
#[cfg(feature = "gpu")]
pub(crate) use grid::preview_modes;
