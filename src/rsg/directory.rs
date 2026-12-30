//! Directory-only access for native files, sliced Web Blobs and in-memory RSGs.
use crate::schema::file_list::read_file_list;
use crate::{Part1Extra, Result, RsbError, RsgHeader, RsgPart, RsgPayload, UnpackedFile, path_key};
use std::{
    collections::HashMap,
    io::{Cursor, Read, Seek},
    ops::Range,
};

#[derive(Clone, Debug)]
pub struct RsgEntry {
    pub path: String,
    pub offset: u32,
    pub size: u32,
    pub texture: Option<Part1Extra>,
}

impl RsgEntry {
    pub fn part(&self) -> RsgPart {
        if self.texture.is_some() {
            RsgPart::Texture
        } else {
            RsgPart::General
        }
    }

    /// A direct packet-relative file range, or `None` for a compressed partition.
    pub fn direct_range(
        &self,
        header: &RsgHeader,
        packet_size: usize,
    ) -> Result<Option<Range<usize>>> {
        let section = header.section(self.part());
        let range = self.data_range(section.size as usize)?;
        if !section.is_flat() {
            return Ok(None);
        }
        let start = section.stored_range(packet_size)?.start;
        Ok(Some(start + range.start..start + range.end))
    }

    /// File extent relative to the start of its decoded partition.
    pub fn data_range(&self, limit: usize) -> Result<Range<usize>> {
        super::section::checked_range(self.offset, self.size, limit).map_err(|_| {
            RsbError::PacketDataOutOfBounds {
                path: self.path.clone(),
            }
        })
    }

    pub fn bytes<'a>(&self, decoded: &'a [u8]) -> Result<&'a [u8]> {
        Ok(&decoded[self.data_range(decoded.len())?])
    }

    /// Read one file at a known packet offset. For several files in a compressed
    /// partition, decode it once with RsgSection and reuse RsgEntry::bytes.
    pub fn read_file(
        &self,
        reader: &mut (impl Read + Seek),
        packet_offset: u64,
        packet_size: usize,
        header: &RsgHeader,
    ) -> Result<Vec<u8>> {
        let section = header.section(self.part());
        let direct = self.direct_range(header, packet_size)?;
        let span = match &direct {
            Some(file) => file.clone(),
            None => section.stored_range(packet_size)?,
        };
        let start = packet_offset
            .checked_add(span.start as u64)
            .ok_or_else(|| RsbError::Other("RSG file offset overflow".into()))?;
        reader.seek(std::io::SeekFrom::Start(start))?;
        let mut data = Vec::new();
        reader.take(span.len() as u64).read_to_end(&mut data)?;
        if data.len() != span.len() {
            return Err(RsbError::PacketDataOutOfBounds {
                path: self.path.clone(),
            });
        }
        if direct.is_some() {
            Ok(data)
        } else {
            Ok(self.bytes(&section.decode(&data)?)?.to_vec())
        }
    }

    pub fn into_file(self, data: Vec<u8>) -> UnpackedFile {
        UnpackedFile {
            path: self.path,
            data,
            is_part1: self.texture.is_some(),
            part1_info: self.texture,
        }
    }
}

/// A validated file list. Duplicate normalized paths are retained for browsing
/// but rejected by named reads.
#[derive(Clone, Debug)]
pub struct RsgDirectory {
    entries: Vec<RsgEntry>,
    lookup: std::sync::OnceLock<HashMap<String, Option<usize>>>,
}

impl RsgDirectory {
    /// Inspect an in-memory packet without decoding either partition.
    pub fn from_packet(packet: &[u8]) -> Result<(RsgHeader, Self)> {
        let header = RsgHeader::read_from(&mut Cursor::new(packet))?;
        let directory = Self::parse(&header, &packet[header.directory_range(packet.len())?])?;
        Ok((header, directory))
    }

    pub fn parse(header: &RsgHeader, table: &[u8]) -> Result<Self> {
        if table.len() != header.file_list_length as usize {
            return Err(RsbError::Other("RSG file-list length mismatch".into()));
        }
        Self::read(&mut Cursor::new(table), 0, header)
    }

    pub(super) fn read(
        reader: &mut (impl Read + Seek),
        offset: u64,
        header: &RsgHeader,
    ) -> Result<Self> {
        let items =
            read_file_list::<RsgPayload, _>(reader, offset, header.file_list_length.into())?;
        let mut entries = Vec::with_capacity(items.len());
        for (path, payload) in items {
            let entry = match payload {
                RsgPayload::Part0(f) => RsgEntry {
                    path,
                    offset: f.offset,
                    size: f.size,
                    texture: None,
                },
                RsgPayload::Part1(f) => RsgEntry {
                    path,
                    offset: f.offset,
                    size: f.size,
                    texture: Some(Part1Extra {
                        id: f.id,
                        width: f.width,
                        height: f.height,
                    }),
                },
            };
            entry.data_range(header.section(entry.part()).size as usize)?;
            entries.push(entry);
        }
        Ok(Self {
            entries,
            lookup: Default::default(),
        })
    }

    pub fn entries(&self) -> &[RsgEntry] {
        &self.entries
    }
    pub fn into_entries(self) -> Vec<RsgEntry> {
        self.entries
    }

    pub fn find(&self, path: &str) -> Result<&RsgEntry> {
        self.index_of(path).map(|index| &self.entries[index])
    }

    pub fn index_of(&self, path: &str) -> Result<usize> {
        let lookup = self.lookup.get_or_init(|| {
            let mut index = HashMap::with_capacity(self.entries.len());
            for (i, entry) in self.entries.iter().enumerate() {
                index
                    .entry(path_key(&entry.path))
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(i));
            }
            index
        });
        match lookup.get(&path_key(path)) {
            Some(Some(i)) => Ok(*i),
            Some(None) => Err(RsbError::Other(format!("ambiguous RSG entry {path}"))),
            None => Err(RsbError::Other(format!("missing RSG entry {path}"))),
        }
    }
}
