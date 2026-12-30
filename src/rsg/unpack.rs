use crate::{Result, RsbError, RsgDirectory, RsgHeader, RsgPart, RsgSection, UnpackedFile};
use std::io::{Read, Seek, SeekFrom};

fn unpack(directory: RsgDirectory, general: &[u8], textures: &[u8]) -> Result<Vec<UnpackedFile>> {
    directory
        .into_entries()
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
    let general = header.section(RsgPart::General).from_packet(packet)?;
    let textures = header.section(RsgPart::Texture).from_packet(packet)?;
    unpack(directory, &general, &textures)
}

pub fn unpack_rsg(reader: &mut (impl Read + Seek)) -> Result<Vec<UnpackedFile>> {
    let start = reader.stream_position()?;
    let header = RsgHeader::read_from(reader)?;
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
