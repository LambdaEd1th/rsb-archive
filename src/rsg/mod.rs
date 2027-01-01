mod directory;
pub mod pack;
mod profile;
mod section;
pub mod types;
pub mod unpack;
pub mod zlib;
mod zstd;

pub use self::zstd::{DEFAULT_ZSTD_LEVEL, compress_rsg_zstd, decompress_rsg_zstd};
pub use directory::{RsgDirectory, RsgEntry};
pub use pack::{pack_rsg, pack_rsg_with_profile};
pub use profile::{RsgCodec, RsgDetection, RsgProbe, RsgProfile};
pub use section::{RsgPart, RsgSection};
pub use types::{
    GeneralPayload, RSG_FOURCC, RSG_MAGIC, RsgHeader, RsgPayload, TextureEntryInfo, TexturePayload,
    UnpackedFile,
};
pub use unpack::{
    unpack_rsg, unpack_rsg_bytes, unpack_rsg_bytes_with_profile, unpack_rsg_with_profile,
};
pub use zlib::{
    DEFAULT_ZLIB_LEVEL, RSG_DATA_ALIGNMENT, RSG_ZLIB_LEVEL, compress_rsg_zlib,
    compress_rsg_zlib_with_level, compress_zlib, compress_zlib_with_level, decompress_zlib,
    decompress_zlib_exact, is_zlib_stream,
};
