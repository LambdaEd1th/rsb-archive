//! Pure Rust ASTC LDR codec.

/// Endpoint modes consumed by the LDR decoder (0, 1, 4–6, 8–10, 12, 13).
/// Other modes produce its error color without advancing the value cursor.
#[cfg(feature = "gpu-core")]
pub(crate) const LDR_ENDPOINTS: u32 = 0x3773;

mod decode;
mod decoder_core;
mod edit;
mod encode;
mod fit;
mod format;
#[cfg(feature = "gpu-core")]
pub(crate) mod gpu;
mod grid;
mod pack;
mod partition;
mod search;
mod sequence;

pub use decode::decode_astc_rgba8;
pub(crate) use edit::replace_region;
pub use encode::encode_astc_rgba8;
pub use format::{ASTC_BLOCK_SIZES, AstcQuality, astc_data_size, is_valid_astc_block_size};
#[cfg(feature = "gpu-core")]
pub(crate) use grid::preview_modes;
