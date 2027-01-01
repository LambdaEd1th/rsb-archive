use super::{RsgCodec, RsgPart, RsgProfile};
use crate::error::{Result, RsbError};
use crate::rsg::types::{GeneralPayload, RSG_MAGIC, RsgPayload, TexturePayload, UnpackedFile};
use crate::rsg::zlib::{RSG_DATA_ALIGNMENT, RSG_ZLIB_LEVEL, padding_for_data_len};
use crate::schema::dictionary::write_entries;
use byteorder::{LE, WriteBytesExt};
use flate2::{Compression, write::ZlibEncoder};
use std::io::{Seek, SeekFrom, Write};

const DIRECTORY_OFFSET: u32 = super::RsgHeader::IOS_V4_MIN_INFORMATION_SIZE as u32;
const ZEROS: [u8; RSG_DATA_ALIGNMENT] = [0; RSG_DATA_ALIGNMENT];

fn too_large() -> RsbError {
    RsbError::Other("RSG data exceeds 32-bit packet offsets".into())
}

fn position(writer: &mut impl Seek, base: u64) -> Result<u32> {
    writer
        .stream_position()?
        .checked_sub(base)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(too_large)
}

fn write_files(writer: &mut impl Write, files: &[(usize, &UnpackedFile)]) -> Result<()> {
    for &(_, file) in files {
        writer.write_all(&file.data)?;
        writer.write_all(&ZEROS[..padding_for_data_len(file.data.len())?])?;
    }
    Ok(())
}

/// Stream raw and zlib data. Zstandard uses one contiguous, file-aligned
/// input to reproduce the game's frame layout.
fn write_partition(
    writer: &mut (impl Write + Seek),
    files: &[(usize, &UnpackedFile)],
    part: RsgPart,
    codec: RsgCodec,
    size: u32,
) -> Result<u32> {
    if !part.has_storage(codec, size as usize) {
        return Ok(0);
    }
    let start = writer.stream_position()?;
    match codec {
        RsgCodec::Raw => {
            write_files(writer, files)?;
            return Ok(size);
        }
        RsgCodec::Zlib => {
            let mut encoder = ZlibEncoder::new(&mut *writer, Compression::new(RSG_ZLIB_LEVEL));
            write_files(&mut encoder, files)?;
            encoder
                .finish()
                .map_err(|source| RsbError::ZlibCompression { source })?;
        }
        RsgCodec::Zstd => {
            let mut data = Vec::with_capacity(size as usize);
            write_files(&mut data, files)?;
            let stored = super::zstd::compress_rsg_zstd(&data)?;
            writer.write_all(&stored)?;
            return position(writer, start);
        }
    }
    let stored = position(writer, start)?;
    writer.write_all(&ZEROS[..padding_for_data_len(stored as usize)?])?;
    position(writer, start)
}

pub fn pack_rsg<W: Write + Seek>(
    writer: &mut W,
    files: &[UnpackedFile],
    version: u32,
    flags: u32,
) -> Result<()> {
    pack_rsg_with_profile(writer, files, version, flags, RsgProfile::Standard)
}

/// Encode with the storage convention of the enclosing bundle.
pub fn pack_rsg_with_profile<W: Write + Seek>(
    writer: &mut W,
    files: &[UnpackedFile],
    version: u32,
    flags: u32,
    profile: RsgProfile,
) -> Result<()> {
    pack_indexed(writer, files, version, flags, profile, None)
}

pub(crate) fn pack_indexed(
    writer: &mut (impl Write + Seek),
    files: &[UnpackedFile],
    version: u32,
    flags: u32,
    profile: RsgProfile,
    keys: Option<&crate::RsbResourceKeys<'_>>,
) -> Result<()> {
    profile.validate(version, flags)?;
    let paths = keys.map(|keys| keys.encode(files)).transpose()?;

    // Plan once. Both the directory offsets and the actual payload writer
    // must follow the same order. The trie sorts its own keys independently.
    let mut body = files.iter().enumerate().collect::<Vec<_>>();
    body.sort_by_key(|(_, file)| file.texture.as_ref().map(|p| p.local_texture_index));
    let mut previous_id = None;
    let mut sizes = [0_u32; 2];
    let mut entries = Vec::with_capacity(files.len());
    for &(index, file) in &body {
        let len = file.data.len();
        let size = u32::try_from(len).map_err(|_| too_large())?;
        let total = &mut sizes[usize::from(file.texture.is_some())];
        let offset = *total;
        let padding = padding_for_data_len(len)? as u32;
        *total = offset
            .checked_add(size)
            .and_then(|n| n.checked_add(padding))
            .ok_or_else(too_large)?;
        let payload = if let Some(info) = &file.texture {
            if previous_id.replace(info.local_texture_index) == Some(info.local_texture_index) {
                return Err(RsbError::Other(format!(
                    "duplicate texture ID {}",
                    info.local_texture_index
                )));
            }
            RsgPayload::Texture(TexturePayload {
                offset,
                size,
                local_texture_index: info.local_texture_index,
                width: info.width,
                height: info.height,
            })
        } else {
            RsgPayload::General(GeneralPayload { offset, size })
        };
        let name = paths
            .as_ref()
            .map_or(file.path.as_str(), |names| names[index].as_str());
        entries.push((name, payload));
    }
    let start = writer.stream_position()?;
    writer.write_all(&ZEROS[..DIRECTORY_OFFSET as usize])?;
    write_entries(
        writer,
        entries.iter().map(|(path, payload)| (*path, payload)),
    )?;
    let directory_end = position(writer, start)?;
    writer.write_all(&ZEROS[..padding_for_data_len(directory_end as usize)?])?;
    let general = position(writer, start)?;
    let (ordinary, textures) =
        body.split_at(body.partition_point(|(_, file)| file.texture.is_none()));
    let general_stored = write_partition(
        writer,
        ordinary,
        RsgPart::General,
        profile.codec(flags, RsgPart::General),
        sizes[0],
    )?;
    let texture = position(writer, start)?;
    let texture_stored = write_partition(
        writer,
        textures,
        RsgPart::Texture,
        profile.codec(flags, RsgPart::Texture),
        sizes[1],
    )?;
    let end = position(writer, start)?;
    writer.seek(SeekFrom::Start(start))?;
    // information_size is the aligned end of the index, the same as the start of the general section.
    for value in [
        RSG_MAGIC,
        version,
        0,
        0,
        flags,
        general,
        general,
        general_stored,
        sizes[0],
        0,
        texture,
        texture_stored,
        sizes[1],
    ] {
        writer.write_u32::<LE>(value)?;
    }
    writer.seek(SeekFrom::Start(start + 72))?;
    writer.write_u32::<LE>(directory_end - DIRECTORY_OFFSET)?;
    writer.write_u32::<LE>(DIRECTORY_OFFSET)?;
    writer.seek(SeekFrom::Start(start + u64::from(end)))?;
    Ok(())
}
