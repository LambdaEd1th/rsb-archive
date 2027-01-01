use crate::error::{Result, RsbError};
use crate::schema::dictionary::DictionaryValue;
use byteorder::{LE, ReadBytesExt, WriteBytesExt};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

/// Semantic RSG FourCC.
pub const RSG_FOURCC: [u8; 4] = *b"rsgp";

/// Numeric representation of the semantic [`RSG_FOURCC`].
///
/// RSG stores this numeric value in little-endian order, so the first four
/// bytes on disk are `pgsr`.
pub const RSG_MAGIC: u32 = u32::from_be_bytes(RSG_FOURCC);

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RsgHeader {
    /// Semantic FourCC value. Written as a little-endian [`u32`].
    pub magic: u32,
    pub version: u32,
    pub flags: u32,
    /// Resolved storage convention. This is context, not an extra on-disk field.
    #[serde(default)]
    pub profile: super::RsgProfile,
    pub information_size: u32,
    pub general_offset: u32,
    pub general_stored_size: u32,
    pub general_decoded_size: u32,
    pub texture_offset: u32,
    pub texture_stored_size: u32,
    pub texture_decoded_size: u32,
    pub directory_size: u32,
    pub directory_offset: u32,
}

impl RsgHeader {
    /// Fixed fields read before any optional extension or alignment bytes.
    pub const PARSED_PREFIX_SIZE: usize = 80;
    /// Minimum information size accepted by the PvZ2 iOS v4 direct lookup.
    pub const IOS_V4_MIN_INFORMATION_SIZE: usize = 0x5c;

    /// Attach the archive-level interpretation to an already parsed header.
    pub fn with_profile(mut self, profile: super::RsgProfile) -> Result<Self> {
        profile.validate(self.version, self.flags)?;
        if profile == super::RsgProfile::China
            && (self.general_stored_size != self.general_decoded_size
                || (self.flags == 0 && self.texture_stored_size != self.texture_decoded_size))
        {
            return Err(RsbError::Other("raw RSG section length mismatch".into()));
        }
        self.profile = profile;
        Ok(self)
    }

    /// Parse a complete standalone packet. A texture frame can identify the
    /// China profile. For general-only packets, use the parent archive profile.
    pub fn from_packet(packet: &[u8]) -> Result<Self> {
        let mut header = Self::read_from(&mut &packet[..])?;
        if let Some(probe) = super::RsgProbe::packet(&header, 0..packet.len() as u64) {
            let span = probe.range();
            if probe.matches_header(&packet[span.start as usize..span.end as usize]) {
                header.profile = super::RsgProfile::China;
            }
        }
        Ok(header)
    }

    /// Reads the fixed 80-byte header. Defaults to the standard flags until
    /// the caller attaches the profile detected in the enclosing archive.
    pub fn read_from(reader: &mut impl Read) -> Result<Self> {
        let mut bytes = [0; Self::PARSED_PREFIX_SIZE];
        reader.read_exact(&mut bytes)?;
        let mut reader = bytes.as_slice();
        let magic = reader.read_u32::<LE>()?;
        if magic != RSG_MAGIC {
            let found = magic.to_be_bytes();
            return Err(RsbError::InvalidMagic(
                String::from_utf8_lossy(&RSG_FOURCC).into_owned(),
                String::from_utf8_lossy(&found).to_string(),
            ));
        }

        let version = reader.read_u32::<LE>()?;
        if version != 3 && version != 4 {
            return Err(RsbError::InvalidVersion(version));
        }
        reader.read_u64::<LE>()?;

        let flags = reader.read_u32::<LE>()?;
        if flags > 3 {
            return Err(RsbError::InvalidCompression(flags));
        }

        let information_size = reader.read_u32::<LE>()?;
        let general_offset = reader.read_u32::<LE>()?;
        let general_stored_size = reader.read_u32::<LE>()?;
        let general_decoded_size = reader.read_u32::<LE>()?;
        reader.read_u32::<LE>()?;
        let texture_offset = reader.read_u32::<LE>()?;
        let texture_stored_size = reader.read_u32::<LE>()?;
        let texture_decoded_size = reader.read_u32::<LE>()?;
        let mut reserved = [0_u8; 20];
        reader.read_exact(&mut reserved)?;
        let directory_size = reader.read_u32::<LE>()?;
        let directory_offset = reader.read_u32::<LE>()?;

        Ok(Self {
            magic,
            version,
            flags,
            profile: super::RsgProfile::Standard,
            information_size,
            general_offset,
            general_stored_size,
            general_decoded_size,
            texture_offset,
            texture_stored_size,
            texture_decoded_size,
            directory_size,
            directory_offset,
        })
    }
}

#[derive(Debug, Clone)]
pub enum RsgPayload {
    General(GeneralPayload),
    Texture(TexturePayload),
}

#[derive(Debug, Clone)]
pub struct GeneralPayload {
    pub offset: u32,
    pub size: u32,
}

#[derive(Debug, Clone)]
pub struct TexturePayload {
    pub offset: u32,
    pub size: u32,
    pub local_texture_index: u32,
    pub width: u32,
    pub height: u32,
}

impl DictionaryValue for RsgPayload {
    fn read(reader: &mut impl Read) -> std::io::Result<Self> {
        let type_flag = reader.read_i32::<LE>()?;
        if type_flag == 1 {
            let offset = reader.read_u32::<LE>()?;
            let size = reader.read_u32::<LE>()?;
            let local_texture_index = reader.read_u32::<LE>()?;

            let mut buf = [0u8; 16];
            reader.read_exact(&mut buf)?;

            // buf[0..8] = padding
            // buf[8..12] = width
            // buf[12..16] = height

            let width = u32::from_le_bytes(buf[8..12].try_into().unwrap());
            let height = u32::from_le_bytes(buf[12..16].try_into().unwrap());

            Ok(RsgPayload::Texture(TexturePayload {
                offset,
                size,
                local_texture_index,
                width,
                height,
            }))
        } else {
            let offset = reader.read_u32::<LE>()?;
            let size = reader.read_u32::<LE>()?;
            Ok(RsgPayload::General(GeneralPayload { offset, size }))
        }
    }

    fn write(&self, writer: &mut impl Write) -> std::io::Result<()> {
        match self {
            RsgPayload::General(info) => {
                writer.write_i32::<LE>(0)?;
                writer.write_u32::<LE>(info.offset)?;
                writer.write_u32::<LE>(info.size)?;
            }
            RsgPayload::Texture(info) => {
                writer.write_i32::<LE>(1)?;
                writer.write_u32::<LE>(info.offset)?;
                writer.write_u32::<LE>(info.size)?;
                writer.write_u32::<LE>(info.local_texture_index)?;
                writer.write_all(&[0u8; 8])?;
                writer.write_u32::<LE>(info.width)?;
                writer.write_u32::<LE>(info.height)?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnpackedFile {
    pub path: String,
    #[serde(skip)]
    pub data: Vec<u8>,
    pub texture: Option<TextureEntryInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextureEntryInfo {
    pub local_texture_index: u32,
    pub width: u32,
    pub height: u32,
}
