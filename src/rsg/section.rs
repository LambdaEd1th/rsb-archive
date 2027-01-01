use crate::{
    Result, RsbError, RsgCodec, RsgHeader, decompress_rsg_zstd, decompress_zlib_exact,
    is_zlib_stream,
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, ops::Range};

/// Ordinary files and textures have separate storage spans.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RsgPart {
    General,
    Texture,
}

impl RsgPart {
    /// A compressed general partition includes a padded zlib stream even
    /// when empty. Empty texture and raw partitions occupy no storage.
    pub fn has_storage(self, codec: RsgCodec, decoded_len: usize) -> bool {
        decoded_len != 0 || (self == Self::General && codec == RsgCodec::Zlib)
    }
}

/// The storage span and decoded length of one RSG partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RsgSection {
    pub offset: u32,
    pub stored_size: u32,
    pub size: u32,
    pub codec: RsgCodec,
}

impl RsgHeader {
    pub fn section(&self, part: RsgPart) -> RsgSection {
        let (offset, stored_size, size) = match part {
            RsgPart::General => (
                self.general_offset,
                self.general_stored_size,
                self.general_decoded_size,
            ),
            RsgPart::Texture => (
                self.texture_offset,
                self.texture_stored_size,
                self.texture_decoded_size,
            ),
        };
        RsgSection {
            offset,
            stored_size,
            size,
            codec: self.profile.codec(self.flags, part),
        }
    }

    /// Packet-relative range to fetch for a directory-only read.
    pub fn directory_range(&self, packet_size: usize) -> Result<Range<usize>> {
        checked_range(self.directory_offset, self.directory_size, packet_size)
    }
}

pub(super) fn checked_range(offset: u32, length: u32, limit: usize) -> Result<Range<usize>> {
    let start = offset as usize;
    start
        .checked_add(length as usize)
        .filter(|&end| end <= limit)
        .map(|end| start..end)
        .ok_or_else(|| RsbError::Other("RSG range exceeds the packet".into()))
}

impl RsgSection {
    pub fn stored_range(self, packet_size: usize) -> Result<Range<usize>> {
        if self.stored_size == 0 && self.size == 0 {
            return Ok(0..0);
        }
        checked_range(self.offset, self.stored_size, packet_size)
    }

    /// Flat data can be sliced directly, even when the first file is itself zlib.
    pub fn is_flat(self) -> bool {
        self.codec == RsgCodec::Raw && self.stored_size >= self.size
    }

    /// Decode just this section. Borrow ordinary uncompressed data, ignoring padding.
    pub fn decode<'a>(self, stored: &'a [u8]) -> Result<Cow<'a, [u8]>> {
        if self.size == 0 {
            return Ok(Cow::Borrowed(&[]));
        }
        if stored.len() != self.stored_size as usize {
            return Err(RsbError::Other("incomplete RSG data section".into()));
        }
        if self.is_flat() {
            return Ok(Cow::Borrowed(&stored[..self.size as usize]));
        }
        if self.codec == RsgCodec::Zstd {
            return decompress_rsg_zstd(stored, self.size).map(Cow::Owned);
        }
        // Some legacy packets omit a compression bit. Only attempt recovery if
        // the stored section is too short to be raw and inflates to the exact size.
        if self.codec == RsgCodec::Raw && !is_zlib_stream(stored) {
            return Err(RsbError::Other("short uncompressed RSG section".into()));
        }
        decompress_zlib_exact(stored, self.size as usize).map(Cow::Owned)
    }

    pub fn from_packet(self, packet: &[u8]) -> Result<Cow<'_, [u8]>> {
        self.decode(&packet[self.stored_range(packet.len())?])
    }
}
