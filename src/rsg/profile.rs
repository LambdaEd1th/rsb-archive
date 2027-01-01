//! RSG v4 uses the same integer for two different storage conventions.
//! The archive is the unit of detection: a general-only packet carrying 2
//! cannot distinguish a raw China section from a damaged standard stream.
use super::{
    RsgHeader, RsgPart,
    zstd::{FRAME_MAGIC, frame_size},
};
use crate::{Result, RsbError, RsgRecord};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

/// Interpretation of the RSG flags, independent of the container version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RsgProfile {
    /// Two zlib bits, bit 1 for ordinary files and bit 0 for textures.
    #[default]
    Standard,
    /// PvZ2 China v4. Ordinary files are raw. The whole word selects the
    /// texture codec (0 raw, 1 zlib, 2 Zstandard).
    China,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RsgCodec {
    Raw,
    Zlib,
    Zstd,
}

/// Bounded read plan shared by synchronous and range-based archive readers.
/// A successful probe selects [`RsgProbe::profile`]. If none match and no
/// I/O or frame error occurred, `fallback` is `None` for an ambiguous v4 bundle.
#[derive(Debug)]
pub struct RsgDetection {
    pub probes: Vec<RsgProbe>,
    pub fallback: Option<RsgProfile>,
}

impl RsgProfile {
    pub fn validate(self, version: u32, flags: u32) -> Result<()> {
        if !matches!(version, 3 | 4) || (self == Self::China && version != 4) {
            return Err(RsbError::InvalidVersion(version));
        }
        if flags > 3 || (self == Self::China && flags > 2) {
            return Err(RsbError::InvalidCompression(flags));
        }
        Ok(())
    }

    pub(crate) fn codec(self, flags: u32, part: RsgPart) -> RsgCodec {
        match (self, part) {
            (Self::China, RsgPart::General) => RsgCodec::Raw,
            (Self::China, RsgPart::Texture) if flags == 2 => RsgCodec::Zstd,
            (_, RsgPart::Texture) if flags & 1 != 0 => RsgCodec::Zlib,
            (_, RsgPart::General) if flags & 2 != 0 => RsgCodec::Zlib,
            _ => RsgCodec::Raw,
        }
    }

    /// Evidence available to a raw patch decoder before the target payload
    /// exists. Equal lengths and general-only packets are ambiguous. When the
    /// bytes are available, use [`Self::detect`] instead.
    pub fn metadata_hint(version: u32, infos: &[RsgRecord]) -> Option<Self> {
        if version != 4 {
            return Some(Self::Standard);
        }
        let mut hint = None;
        for d in infos.iter().filter_map(|i| i.packet_descriptor) {
            let Some(tex_size) = d.texture_decoded_size else {
                continue;
            };
            let flags = d.flags;
            let stored = d.general_stored_size;
            let size = d.general_decoded_size;
            let tex_stored = d.texture_stored_size;
            if flags == 3 || (flags == 2 && stored != size) {
                return Some(Self::Standard);
            }
            if flags == 2 && tex_stored != 0 && tex_size != 0 && tex_stored != tex_size {
                hint = Some(Self::China);
            }
        }
        hint
    }

    /// Small, bounded reads for asynchronous sources such as browser Blobs.
    /// Read each returned range until [`RsgProbe::check`] succeeds. Only
    /// small frames are inspected in full. Decoding always verifies the
    /// output size and padding, even for very large sections.
    pub fn probes(version: u32, infos: &[RsgRecord], source_len: u64) -> Vec<RsgProbe> {
        if version != 4 {
            return Vec::new();
        }
        let mut probes = Vec::new();
        let mut manifest = None;
        for (index, info) in infos.iter().enumerate() {
            let Some(crate::PacketDescriptor {
                flags: 2,
                general_offset: general,
                general_stored_size: stored,
                general_decoded_size: size,
                texture_offset: offset,
                texture_stored_size: tex_stored,
                texture_decoded_size: Some(tex_size),
                ..
            }) = info.packet_descriptor
            else {
                continue;
            };
            if stored != size {
                continue;
            }
            let Ok(range) = info.packet_range(source_len) else {
                continue;
            };
            if let Some(probe) =
                RsgProbe::texture(index, range.clone(), offset, tex_stored, tex_size)
            {
                probes.push(probe);
            }
            // Deleting or recompressing the last Zstandard texture must
            // not strand a bundle's remaining flag-2 general packets. The
            // manifest is recognizable as *raw* RTON v1, unlike a zlib stream.
            if manifest.is_none()
                && stored >= 8
                && info.name.starts_with("__MANIFESTGROUP__")
                && let Some(start) = section_offset(range, general, stored)
            {
                manifest = Some(RsgProbe {
                    offset: start,
                    stored,
                    index,
                    marker: Marker::Manifest,
                });
            }
        }
        // Prefer small, fully verifiable frames. Try other candidates
        // if an individual packet is damaged.
        probes.sort_unstable_by_key(|p| (p.stored, p.index));
        probes.truncate(4);
        if manifest.is_some() && Self::metadata_hint(version, infos) != Some(Self::Standard) {
            probes.extend(manifest);
        }
        probes
    }

    /// Include a small equal-length general partition as positive evidence
    /// for Standard. A file inside a raw China section can itself be a zlib
    /// stream, so check the full decoded length rather than just two bytes.
    pub fn detection(version: u32, infos: &[RsgRecord], source_len: u64) -> RsgDetection {
        let mut probes = Self::probes(version, infos, source_len);
        let mut fallback = Some(Self::Standard);
        if Self::metadata_hint(version, infos) != Some(Self::Standard) {
            let mut general = None;
            for (index, info) in infos.iter().enumerate() {
                let Some(crate::PacketDescriptor {
                    flags: 2,
                    general_offset: offset,
                    general_stored_size: stored,
                    general_decoded_size: size,
                    texture_decoded_size: Some(_),
                    ..
                }) = info.packet_descriptor
                else {
                    continue;
                };
                if size == 0 || stored != size {
                    continue;
                }
                fallback = None;
                if stored <= 64 * 1024
                    && general.is_none_or(|probe: RsgProbe| probe.stored > stored)
                    && let Ok(range) = info.packet_range(source_len)
                    && let Some(offset) = section_offset(range, offset, stored)
                {
                    general = Some(RsgProbe {
                        offset,
                        stored,
                        index,
                        marker: Marker::GeneralZlib,
                    });
                }
            }
            probes.extend(general);
        }
        RsgDetection { probes, fallback }
    }

    /// Return `None` when the available bytes do not establish which codec
    /// to use for a flag-2 general partition. Callers may retain a known
    /// source profile or request an explicit choice. Never retry failed zlib
    /// decoding as raw data. Restores the stream position on errors too.
    pub fn detect_known(
        reader: &mut (impl Read + Seek),
        version: u32,
        infos: &[RsgRecord],
        source_len: u64,
    ) -> Result<Option<Self>> {
        let plan = Self::detection(version, infos, source_len);
        if plan.probes.is_empty() {
            return Ok(plan.fallback);
        }
        let position = reader.stream_position()?;
        let mut result = Ok(plan.fallback);
        for probe in plan.probes {
            let mut data = vec![0; probe.read_len()];
            match probe
                .read(reader, &mut data)
                .and_then(|()| probe.check(&data))
            {
                Ok(true) if probe.profile() == Self::China || result.is_ok() => {
                    result = Ok(Some(probe.profile()));
                    break;
                }
                Ok(_) => (),
                Err(error) => result = Err(error),
            }
        }
        reader.seek(SeekFrom::Start(position))?;
        result
    }

    /// Detect the archive profile, defaulting to Standard for an ambiguous
    /// bundle. [`Self::detect_known`] distinguishes this case.
    pub fn detect(
        reader: &mut (impl Read + Seek),
        version: u32,
        infos: &[RsgRecord],
        source_len: u64,
    ) -> Result<Self> {
        Ok(Self::detect_known(reader, version, infos, source_len)?.unwrap_or_default())
    }
}

fn section_offset(packet: Range<u64>, offset: u32, stored: u32) -> Option<u64> {
    if offset < RsgHeader::PARSED_PREFIX_SIZE as u32 {
        return None;
    }
    let start = packet.start.checked_add(u64::from(offset))?;
    (start.checked_add(u64::from(stored))? <= packet.end).then_some(start)
}

#[derive(Clone, Copy, Debug)]
enum Marker {
    Texture(u32),
    Manifest,
    GeneralZlib,
}

/// A bounded archive-relative range that can identify the storage convention.
#[derive(Clone, Copy, Debug)]
pub struct RsgProbe {
    index: usize,
    offset: u64,
    stored: u32,
    marker: Marker,
}

impl RsgProbe {
    // Largest possible Zstandard frame header, including the signature.
    const PREFIX: usize = 18;

    fn texture(
        index: usize,
        packet: Range<u64>,
        offset: u32,
        stored: u32,
        expected: u32,
    ) -> Option<Self> {
        if expected == 0 || stored < 6 {
            return None;
        }
        Some(Self {
            offset: section_offset(packet, offset, stored)?,
            stored,
            index,
            marker: Marker::Texture(expected),
        })
    }

    pub(super) fn packet(header: &RsgHeader, packet: Range<u64>) -> Option<Self> {
        if header.version != 4
            || header.flags != 2
            || header.general_stored_size != header.general_decoded_size
        {
            return None;
        }
        Self::texture(
            0,
            packet,
            header.texture_offset,
            header.texture_stored_size,
            header.texture_decoded_size,
        )
    }

    fn read_len(self) -> usize {
        match self.marker {
            Marker::Manifest => 8,
            Marker::GeneralZlib => self.stored as usize,
            Marker::Texture(_) if self.stored <= 64 * 1024 => self.stored as usize,
            Marker::Texture(_) => Self::PREFIX,
        }
    }

    /// Storage convention indicated by a successful check.
    pub fn profile(self) -> RsgProfile {
        match self.marker {
            Marker::GeneralZlib => RsgProfile::Standard,
            Marker::Manifest | Marker::Texture(_) => RsgProfile::China,
        }
    }

    /// Position in the input packet table, retained when probes are sorted.
    /// An editor can inspect a pending packet without rewriting the archive.
    pub fn packet_index(self) -> usize {
        self.index
    }

    pub fn range(self) -> Range<u64> {
        self.offset..self.offset + self.read_len() as u64
    }

    /// Match the exact range returned by [`Self::range`]. A strong marker
    /// declares the section size, in addition to the four-byte signature.
    /// Try another probe on error. If all candidates fail, surface the error
    /// instead of presenting damaged, equal-sized frames as raw textures.
    pub fn check(self, data: &[u8]) -> Result<bool> {
        if data.len() != self.read_len() {
            return Err(RsbError::Other("incomplete RSG compression probe".into()));
        }
        if !self.matches_header(data) {
            return Ok(false);
        }
        if let Marker::Texture(size) = self.marker
            && data.len() == self.stored as usize
        {
            frame_size(data, size)?;
        }
        Ok(true)
    }

    pub(super) fn matches_header(self, prefix: &[u8]) -> bool {
        match self.marker {
            Marker::GeneralZlib => {
                crate::is_zlib_stream(prefix)
                    && crate::decompress_zlib_exact(prefix, self.stored as usize).is_ok()
            }
            Marker::Manifest => prefix == b"RTON\x01\0\0\0",
            Marker::Texture(expected) => {
                prefix.starts_with(&FRAME_MAGIC)
                    && matches!(zstd_native::content_size(prefix),
                    Ok(Some(size)) if size == u64::from(expected))
            }
        }
    }

    fn read(self, reader: &mut (impl Read + Seek), bytes: &mut [u8]) -> Result<()> {
        reader.seek(SeekFrom::Start(self.offset))?;
        reader.read_exact(bytes)?;
        Ok(())
    }

    pub(super) fn read_header(self, reader: &mut (impl Read + Seek)) -> Result<bool> {
        let mut bytes = [0; Self::PREFIX];
        let prefix = &mut bytes[..Self::PREFIX.min(self.stored as usize)];
        self.read(reader, prefix)?;
        Ok(self.matches_header(prefix))
    }
}
