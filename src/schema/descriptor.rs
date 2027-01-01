use crate::RsgHeader;
use serde::{Deserialize, Serialize};

/// The RSB mirrors RSG fields but stores an additional size at RSG offset 0x24.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PacketDescriptor {
    pub flags: u32,
    pub information_size: u32,
    pub general_offset: u32,
    pub general_stored_size: u32,
    pub general_decoded_size: u32,
    pub general_size_copy: u32,
    pub texture_offset: u32,
    pub texture_stored_size: u32,
    /// Absent from short, 180-byte packet records.
    pub texture_decoded_size: Option<u32>,
}

impl RsgHeader {
    pub fn descriptor(&self) -> PacketDescriptor {
        PacketDescriptor {
            flags: self.flags,
            information_size: self.information_size,
            general_offset: self.general_offset,
            general_stored_size: self.general_stored_size,
            general_decoded_size: self.general_decoded_size,
            general_size_copy: self.general_decoded_size,
            texture_offset: self.texture_offset,
            texture_stored_size: self.texture_stored_size,
            texture_decoded_size: Some(self.texture_decoded_size),
        }
    }
}

impl PacketDescriptor {
    pub(crate) fn parse(bytes: &[u8]) -> Self {
        let (words, _) = bytes.as_chunks::<4>();
        let get = |i: usize| u32::from_le_bytes(words[i]);
        Self {
            flags: get(0),
            information_size: get(1),
            general_offset: get(2),
            general_stored_size: get(3),
            general_decoded_size: get(4),
            general_size_copy: get(5),
            texture_offset: get(6),
            texture_stored_size: get(7),
            texture_decoded_size: words.get(8).copied().map(u32::from_le_bytes),
        }
    }
    pub(crate) fn write_to(&self, bytes: &mut [u8]) {
        let words = [
            self.flags,
            self.information_size,
            self.general_offset,
            self.general_stored_size,
            self.general_decoded_size,
            self.general_size_copy,
            self.texture_offset,
            self.texture_stored_size,
            self.texture_decoded_size.unwrap_or(0),
        ];
        for (out, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            out.copy_from_slice(&word.to_le_bytes());
        }
    }
}
