use crate::{Result, RsbError, RsgHeader, decompress_zlib_exact, is_zlib_stream};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, ops::Range};

/// RSG flags use bit 1 for regular files and bit 0 for texture data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RsgPart {
    General,
    Texture,
}

/// The storage span and decoded length of one RSG partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RsgSection {
    pub offset: u32,
    pub stored_size: u32,
    pub size: u32,
    pub compressed: bool,
}

impl RsgHeader {
    pub fn section(&self, part: RsgPart) -> RsgSection {
        match part {
            RsgPart::General => RsgSection {
                offset: self.part0_offset,
                stored_size: self.part0_zlib,
                size: self.part0_size,
                compressed: self.flags & 2 != 0,
            },
            RsgPart::Texture => RsgSection {
                offset: self.part1_offset,
                stored_size: self.part1_zlib,
                size: self.part1_size,
                compressed: self.flags & 1 != 0,
            },
        }
    }

    /// Packet-relative range to fetch for a directory-only read.
    pub fn directory_range(&self, packet_size: usize) -> Result<Range<usize>> {
        checked_range(self.file_list_offset, self.file_list_length, packet_size)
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
        if self.size == 0 {
            return Ok(0..0);
        }
        checked_range(self.offset, self.stored_size, packet_size)
    }

    /// Flat data can be sliced directly, even when the first file is itself zlib.
    pub fn is_flat(self) -> bool {
        !self.compressed && self.stored_size >= self.size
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
        // Some legacy packets omit a compression bit. Only attempt recovery if
        // the stored section is too short to be raw and inflates to the exact size.
        if !self.compressed && !is_zlib_stream(stored) {
            return Err(RsbError::Other("short uncompressed RSG section".into()));
        }
        decompress_zlib_exact(stored, self.size as usize).map(Cow::Owned)
    }

    pub fn from_packet(self, packet: &[u8]) -> Result<Cow<'_, [u8]>> {
        self.decode(&packet[self.stored_range(packet.len())?])
    }
}
