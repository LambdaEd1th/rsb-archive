use crate::{
    Result, RsbError, RsgDirectory, RsgHeader, RsgPart, RsgProbe, RsgProfile, RsgSection,
    UnpackedFile,
};
use std::io::{Read, Seek, SeekFrom};

fn unpack(directory: RsgDirectory, general: &[u8], textures: &[u8]) -> Result<Vec<UnpackedFile>> {
    // Full materialization is the input to editing. Keep the original
    // payload order even when the lookup directory is lexicographic.
    let mut entries = directory.into_entries();
    entries.sort_by_key(|entry| (entry.texture.is_some(), entry.offset));
    entries
        .into_iter()
        .map(|entry| {
            let section = match entry.part() {
                RsgPart::General => general,
                RsgPart::Texture => textures,
            };
            let data = entry.bytes(section)?.to_vec();
            Ok(entry.into_file(data))
        })
        .collect()
}

/// Unpack an in-memory packet, borrowing flat sections until file materialization.
pub fn unpack_rsg_bytes(packet: &[u8]) -> Result<Vec<UnpackedFile>> {
    let (header, directory) = RsgDirectory::from_packet(packet)?;
    unpack_sections(packet, &header, directory)
}

/// Use archive context for packets with no independently identifiable frame.
pub fn unpack_rsg_bytes_with_profile(
    packet: &[u8],
    profile: RsgProfile,
) -> Result<Vec<UnpackedFile>> {
    let header = RsgHeader::read_from(&mut &packet[..])?.with_profile(profile)?;
    let directory = RsgDirectory::parse(&header, &packet[header.directory_range(packet.len())?])?;
    unpack_sections(packet, &header, directory)
}

fn unpack_sections(
    packet: &[u8],
    header: &RsgHeader,
    directory: RsgDirectory,
) -> Result<Vec<UnpackedFile>> {
    let general = header.section(RsgPart::General).from_packet(packet)?;
    let textures = header.section(RsgPart::Texture).from_packet(packet)?;
    unpack(directory, &general, &textures)
}

pub fn unpack_rsg(reader: &mut (impl Read + Seek)) -> Result<Vec<UnpackedFile>> {
    let start = reader.stream_position()?;
    let mut header = RsgHeader::read_from(reader)?;
    if let Some(probe) = RsgProbe::packet(&header, start..u64::MAX)
        && probe.read_header(reader)?
    {
        header.profile = RsgProfile::China;
    }
    unpack_stream(reader, start, header)
}

/// Read a packet at the current stream position using known archive semantics.
pub fn unpack_rsg_with_profile(
    reader: &mut (impl Read + Seek),
    profile: RsgProfile,
) -> Result<Vec<UnpackedFile>> {
    let start = reader.stream_position()?;
    let header = RsgHeader::read_from(reader)?.with_profile(profile)?;
    unpack_stream(reader, start, header)
}

fn unpack_stream(
    reader: &mut (impl Read + Seek),
    start: u64,
    header: RsgHeader,
) -> Result<Vec<UnpackedFile>> {
    let directory = RsgDirectory::read(reader, offset(start, header.file_list_offset)?, &header)?;
    let general = read_section(reader, start, header.section(RsgPart::General))?;
    let textures = read_section(reader, start, header.section(RsgPart::Texture))?;
    unpack(directory, &general, &textures)
}

fn offset(start: u64, relative: u32) -> Result<u64> {
    start
        .checked_add(relative.into())
        .ok_or_else(|| RsbError::Other("RSG offset overflow".into()))
}

fn read_section(
    reader: &mut (impl Read + Seek),
    start: u64,
    section: RsgSection,
) -> Result<Vec<u8>> {
    if section.size == 0 {
        return Ok(Vec::new());
    }
    reader.seek(SeekFrom::Start(offset(start, section.offset)?))?;
    let mut data = Vec::new();
    reader
        .take(section.stored_size.into())
        .read_to_end(&mut data)?;
    if section.is_flat() && data.len() == section.stored_size as usize {
        data.truncate(section.size as usize);
        Ok(data)
    } else {
        Ok(section.decode(&data)?.into_owned())
    }
}
