//! Reader, writer, packet, and texture codecs for PopCap/PvZ2 RSB bundles.
//!
//! The crate works with standard Rust streams and does not depend on the
//! Toolkit application. Start with [`Rsb`] to inspect an existing bundle,
//! [`RsbWriter`] to write metadata, [`pack_rsg`] and [`unpack_rsg`] for packet
//! payloads, or [`PtxDecoder`] and [`PtxEncoder`] for embedded textures.

mod edit;
pub mod error;
pub mod io;
pub mod ptx;
pub mod rsg;
pub mod schema;
mod utils;

pub use edit::{
    PackedFile, PackedRsgInfo, PackedTexture, PacketNames, RsbArchiveEdit, RsbNameTables,
    RsbPacketSource, RsbPlanEdit, RsbResourceKeys, RsbSavePlan, RsgPacketAddition, RsgPacketEdit,
    RsgPacketGroup, RsgPlanAddition, RsgPlanEdit, TextureCopies, rebuild_rsb,
    rebuild_rsb_with_profile,
};
pub use error::{Result, RsbError};
pub use io::reader::Rsb;
pub use io::writer::RsbWriter;
#[cfg(feature = "gpu-core")]
pub use ptx::gpu::{
    DecodeBackend, EncodeBackend, GpuEncodeOptions, GpuEncodedPtx, PreviewOptions, PtxGpuCodec,
    PtxGpuError, PtxGpuTexture, PtxPreviewRenderer, PtxTextureDescriptor,
    optional_texture_features, supported_optional_features,
};
pub use ptx::{
    ASTC_BLOCK_SIZES, AstcQuality, ChannelOrder, PtxAlphaEncoding, PtxDecoder, PtxDescriptor,
    PtxEncodeOptions, PtxEncoder, PtxError, PtxFormat, PtxFormatCode, PtxPayload, PtxPayloadLayout,
    PtxPlaneLayout, PtxResult, PtxRsbMetadata, RgbI32, Rgba8, Rgba8Surface, RgbaI32,
    astc_data_size, decode_astc_rgba8, decode_pvrtc_2bpp_rgba8, decode_pvrtc_4bpp_a8_rgba8,
    decode_pvrtc_4bpp_rgba8, encode_astc_rgba8, encode_pvrtc_2bpp_rgba8, encode_pvrtc_4bpp_rgba8,
    is_valid_astc_block_size, resolve_rsb_format,
};
pub use rsg::{
    DEFAULT_ZLIB_LEVEL, DEFAULT_ZSTD_LEVEL, GeneralPayload, RSG_DATA_ALIGNMENT, RSG_FOURCC,
    RSG_MAGIC, RSG_ZLIB_LEVEL, RsgCodec, RsgDetection, RsgDirectory, RsgEntry, RsgHeader, RsgPart,
    RsgPayload, RsgProbe, RsgProfile, RsgSection, TextureEntryInfo, TexturePayload, UnpackedFile,
    compress_rsg_zlib, compress_rsg_zlib_with_level, compress_rsg_zstd, compress_zlib,
    compress_zlib_with_level, decompress_rsg_zstd, decompress_zlib, decompress_zlib_exact,
    is_zlib_stream, pack_rsg, pack_rsg_with_profile, unpack_rsg, unpack_rsg_bytes,
    unpack_rsg_bytes_with_profile, unpack_rsg_with_profile,
};
pub use schema::types::*;

pub use schema::names::{normalize_path, path_key, validate_dictionary_name, validate_packet_name};
