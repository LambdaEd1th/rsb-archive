//! One Zstandard frame followed by the RSG alignment bytes. Never feed a
//! second frame or the padding to a concatenating decoder.
use super::zlib::{RSG_DATA_ALIGNMENT, padding_for_data_len};
use crate::{Result, RsbError};
use std::io::Read;
use zstd::zstd_safe::{find_frame_compressed_size, get_dict_id_from_frame, get_frame_content_size};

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
    let declared = get_frame_content_size(data).map_err(|_| invalid("invalid frame header"))?;
    if declared.is_some_and(|size| size != u64::from(expected)) {
        return Err(invalid("frame content size differs from the RSG section"));
    }
    if get_dict_id_from_frame(data).is_some() {
        return Err(invalid("external dictionaries are not supported"));
    }
    let len =
        find_frame_compressed_size(data).map_err(|_| invalid("invalid or truncated frame"))?;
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
    let mut decoder = zstd::stream::read::Decoder::with_buffer(&data[..len])?.single_frame();
    // A small frame may still ask for a full compressor window. Larger
    // sections can never need more history than their own output.
    let log = u32::BITS - expected.saturating_sub(1).leading_zeros();
    decoder.window_log_max(log.clamp(23, 30))?;
    let mut output = Vec::with_capacity((expected as usize).min(8 * 1024 * 1024));
    decoder
        .take(u64::from(expected) + 1)
        .read_to_end(&mut output)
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
    let mut out = zstd::bulk::compress(data, DEFAULT_ZSTD_LEVEL)
        .map_err(|error| RsbError::Zstd(error.to_string()))?;
    out.resize(out.len() + padding_for_data_len(out.len())?, 0);
    Ok(out)
}
