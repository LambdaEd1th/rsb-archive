use byteorder::{LE, ReadBytesExt, WriteBytesExt};
use std::collections::HashMap;
use std::io::{Read, Result, Seek, SeekFrom, Write};

pub trait DictionaryValue: Sized {
    fn read(reader: &mut impl Read) -> Result<Self>;
    fn write(&self, writer: &mut impl Write) -> Result<()>;
}

impl DictionaryValue for i32 {
    fn read(reader: &mut impl Read) -> Result<Self> {
        reader.read_i32::<LE>()
    }

    fn write(&self, writer: &mut impl Write) -> Result<()> {
        writer.write_i32::<LE>(*self)?;
        Ok(())
    }
}

pub fn read_dictionary<P: DictionaryValue, R: Read + Seek>(
    reader: &mut R,
    start_offset: u64,
    length: u64,
) -> Result<Vec<(String, P)>> {
    reader.seek(SeekFrom::Start(start_offset))?;
    // Bound both the underlying read-ahead and the logical dictionary offset.
    let buffer =
        std::io::BufReader::with_capacity(length.min(64 * 1024) as usize, reader.take(length));
    let mut input = buffer.take(length);
    let mut files = Vec::new();
    let mut branches = HashMap::new();
    let mut path = String::new();
    while input.limit() != 0 {
        let word = input.read_u32::<LE>()?;
        let ch = word as u8;
        let sibling = u64::from(word >> 8) * 4;
        if sibling != 0 {
            // The sibling uses the prefix before this character.
            if sibling < length - input.limit() || sibling >= length {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "invalid file-list sibling offset",
                ));
            }
            branches.insert(sibling, path.clone());
        }
        if ch == 0 {
            let payload = P::read(&mut input)?;
            let next = branches
                .remove(&(length - input.limit()))
                .unwrap_or_default();
            files.push((std::mem::replace(&mut path, next), payload));
        } else {
            path.push(char::from(ch));
        }
    }
    if !path.is_empty() || !branches.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "incomplete RSB file-list entry",
        ));
    }
    Ok(files)
}

pub fn write_dictionary<P: DictionaryValue, W: Write + Seek>(
    writer: &mut W,
    start_offset: u64,
    items: &[(String, P)],
) -> Result<()> {
    if writer.stream_position()? != start_offset {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "file-list start does not match the stream position",
        ));
    }
    write_entries(
        writer,
        items.iter().map(|(name, item)| (name.as_str(), item)),
    )
}

pub(crate) fn write_entries<'a, P: DictionaryValue + 'a>(
    writer: &mut impl Write,
    items: impl Iterator<Item = (&'a str, &'a P)>,
) -> Result<()> {
    use std::io::{Error, ErrorKind};
    let mut entries = items
        .map(|(name, payload)| {
            crate::validate_dictionary_name(name)
                .map_err(|e| Error::new(ErrorKind::InvalidInput, e))?;
            let bytes = name.chars().map(|c| c as u8).collect::<Vec<_>>();
            Ok((bytes, payload))
        })
        .collect::<Result<Vec<_>>>()?;
    entries.sort_by_cached_key(|(name, _)| name.to_ascii_uppercase());
    // The only live branches are prefixes of the previous item. Each entry
    // in the stack points to a 24-bit sibling field in the output buffer.
    let mut output = Vec::new();
    let mut previous = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for (name, payload) in entries {
        let shared = previous
            .iter()
            .zip(&name)
            .take_while(|(a, b)| a == b)
            .count();
        if !stack.is_empty() {
            let words = output.len() / 4;
            if words > 0x00ff_ffff || !output.len().is_multiple_of(4) {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "RSB dictionary exceeds the 24-bit word offset",
                ));
            }
            let pos = stack[shared];
            output[pos..pos + 3].copy_from_slice(&(words as u32).to_le_bytes()[..3]);
            stack.truncate(shared);
        }
        for &c in name[shared..].iter().chain(std::iter::once(&0)) {
            stack.push(output.len() + 1);
            output.extend_from_slice(&[c, 0, 0, 0]);
        }
        payload.write(&mut output)?;
        previous = name;
    }
    writer.write_all(&output)
}
