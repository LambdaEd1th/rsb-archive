//! One Zstandard frame followed by the RSG alignment bytes. Never feed a
//! second frame or the padding to a concatenating decoder.
use super::zlib::{RSG_DATA_ALIGNMENT, padding_for_data_len};
use crate::{Result, RsbError};
use zstd_native::{FrameHeader, frame_compressed_size};

/// Matches the texture frames observed in PvZ2 China iOS 4.3.42.3.
pub const DEFAULT_ZSTD_LEVEL: i32 = 19;
pub(super) const FRAME_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

fn invalid(message: &str) -> RsbError {
    RsbError::Zstd(message.to_owned())
}

pub(super) fn frame_size(data: &[u8], expected: u32) -> Result<usize> {
    if !data.starts_with(&FRAME_MAGIC) {
        return Err(invalid("missing frame signature"));
    }
    let header = FrameHeader::parse(data).map_err(|_| invalid("invalid frame header"))?;
    if header
        .content_size
        .is_some_and(|size| size != u64::from(expected))
    {
        return Err(invalid("frame content size differs from the RSG section"));
    }
    // Keep the decoder's history bound even for frames with no declared size.
    let log = u32::BITS - expected.saturating_sub(1).leading_zeros();
    if header.window_size > (1u64 << log.clamp(23, 30)) {
        return Err(invalid("frame window exceeds the section limit"));
    }
    if header.dict_id != 0 {
        return Err(invalid("external dictionaries are not supported"));
    }
    let len = frame_compressed_size(data).map_err(|_| invalid("invalid or truncated frame"))?;
    let padding = &data[len..];
    if padding.len() >= RSG_DATA_ALIGNMENT || padding.iter().any(|&byte| byte != 0) {
        return Err(invalid("invalid section alignment padding"));
    }
    Ok(len)
}

/// Decode exactly one RSG texture frame. Bound the output even when the
/// producer omitted the frame content size. Unpadded frames are valid.
pub fn decompress_rsg_zstd(data: &[u8], expected: u32) -> Result<Vec<u8>> {
    let len = frame_size(data, expected)?;
    let output = zstd_native::decompress_with_limit(&data[..len], expected as usize)
        .map_err(|error| RsbError::Zstd(error.to_string()))?;
    if output.len() != expected as usize {
        return Err(invalid("decoded length differs from the RSG section"));
    }
    Ok(output)
}

/// Encode a nonempty, already file-aligned texture section. As with
/// `pack_rsg_with_profile`, an empty partition occupies no bytes.
pub fn compress_rsg_zstd(data: &[u8]) -> Result<Vec<u8>> {
    if data.is_empty() {
        return Ok(Vec::new());
    }
    u32::try_from(data.len()).map_err(|_| invalid("section exceeds 32 bits"))?;
    // A single bulk call matches the game's block boundaries. A streaming
    // encoder may emit different blocks even with the same pledged size.
    let mut out = zstd_native::compress(data, DEFAULT_ZSTD_LEVEL)
        .map_err(|error| RsbError::Zstd(error.to_string()))?;
    out.resize(out.len() + padding_for_data_len(out.len())?, 0);
    Ok(out)
}
