//! Preserve opaque bytes and reuse existing section capacity. If a table grows,
//! append only that table before the manifest and relocate its references.
use super::{
    RsbPlanEdit,
    index::{Index, lookup_keys},
    validate::Changes,
};
use crate::schema::{
    file_list::read_file_list,
    records::{POOL_STRIDE, RSG_STRIDE},
};
use crate::{
    FileListInfo, RSG_DATA_ALIGNMENT, Result, Rsb, RsbError, RsbHeader, RsbWriter, RsgInfo,
};
use std::io::Cursor;

pub(super) struct Metadata {
    pub bytes: Vec<u8>,
    pub header: RsbHeader,
    manifest: Vec<u8>,
}

use super::layout::size;

fn names(data: &[u8], pos: u32, len: u32) -> Result<Vec<FileListInfo>> {
    let list = read_file_list::<i32, _>(&mut Cursor::new(data), pos.into(), len.into())?;
    Ok(list
        .into_iter()
        .map(|(name_path, pool_index)| FileListInfo {
            name_path,
            pool_index,
        })
        .collect())
}

impl Metadata {
    pub fn build(
        mut bytes: Vec<u8>,
        infos: &[RsgInfo],
        index: &Index<'_>,
        changes: &Changes<'_>,
        edit: &RsbPlanEdit,
    ) -> Result<Self> {
        let mut archive = Rsb::open(Cursor::new(bytes.as_slice()))?;
        let original = archive.header.clone();
        let resources = if changes.structural || changes.edits.values().any(|e| e.payload.is_some())
        {
            index.resources(archive.read_file_list()?, infos, changes)?
        } else {
            None
        };
        let textures = if changes.structural || edit.ptx_infos.is_some() {
            index.textures(infos, archive.read_ptx_info()?, edit, changes.structural)?
        } else {
            None
        };
        let rename = index
            .rows
            .iter()
            .any(|row| row.old.is_some_and(|i| infos[i].name != row.info.name));
        let boundary = original.manifest_boundary(&bytes)?;
        let manifest = if original.part1_begin_offset != 0
            && boundary == original.part1_begin_offset as usize
        {
            bytes.split_off(boundary)
        } else {
            Vec::new()
        };
        let boundary = bytes.len();
        let mut m = Self {
            bytes,
            header: original.clone(),
            manifest,
        };
        if let Some(list) = resources {
            (
                m.header.resource_path_section_offset,
                m.header.resource_path_section_size,
            ) = m.dictionary(
                original.resource_path_section_offset,
                original.resource_path_section_size,
                &list,
            )?;
        }
        if rename || changes.structural {
            let old = names(
                &m.bytes,
                original.rsg_list_begin_offset,
                original.rsg_list_length,
            )?;
            let list = lookup_keys(
                old,
                index
                    .rows
                    .iter()
                    .map(|row| (row.info.name.clone(), row.info.pool_index)),
            );
            (m.header.rsg_list_begin_offset, m.header.rsg_list_length) = m.dictionary(
                original.rsg_list_begin_offset,
                original.rsg_list_length,
                &list,
            )?;
        }
        if changes.structural {
            m.groups(&original, index, edit)?;
            m.packet_tables(&original, index, infos)?;
        }
        if let Some(table) = textures {
            let mut encoded = Cursor::new(Vec::new());
            RsbWriter::new(&mut encoded).write_ptx_info(&table, original.ptx_info_each_length)?;
            m.header.ptx_info_begin_offset = m.place(
                original.ptx_info_begin_offset,
                original.ptx_number,
                original.ptx_info_each_length,
                &encoded.into_inner(),
            )?;
            m.header.ptx_number = size(table.len())?;
        }
        m.header.compact_tables(&original, &mut m.bytes, boundary)?;
        m.finish()?;
        Ok(m)
    }

    /// Place data into its existing region if it fits. Never reclaim unknown gaps.
    fn place(&mut self, offset: u32, count: u32, stride: u32, data: &[u8]) -> Result<u32> {
        let capacity = u64::from(count) * u64::from(stride);
        let start = offset as usize;
        if capacity != 0
            && (start < 108 || capacity > self.bytes.len().saturating_sub(start) as u64)
        {
            return Err(RsbError::Other("invalid RSB metadata table".into()));
        }
        if data.len() as u64 <= capacity {
            if !data.is_empty() {
                self.bytes[start..start + data.len()].copy_from_slice(data);
            }
            return Ok(offset);
        }
        let pos = size(self.bytes.len())?;
        self.bytes.extend_from_slice(data);
        Ok(pos)
    }

    fn dictionary(
        &mut self,
        offset: u32,
        length: u32,
        list: &[FileListInfo],
    ) -> Result<(u32, u32)> {
        let mut buffer = Cursor::new(Vec::new());
        let (_, len) = RsbWriter::new(&mut buffer).write_file_list(list)?;
        Ok((self.place(offset, length, 1, &buffer.into_inner())?, len))
    }

    fn packet_tables(
        &mut self,
        original: &RsbHeader,
        index: &Index<'_>,
        infos: &[RsgInfo],
    ) -> Result<()> {
        let mut records = Vec::with_capacity(index.rows.len() * RSG_STRIDE);
        let mut pools = Vec::with_capacity(index.rows.len() * POOL_STRIDE);
        for row in &index.rows {
            if let Some(i) = row.old {
                records.extend_from_slice(original.rsg_record_mut(&mut self.bytes, i)?);
                let pool = infos[i].pool_index;
                if let Ok(pool) = u32::try_from(pool)
                    && pool < original.autopool_number
                {
                    pools.extend_from_slice(
                        original.pool_record_mut(&mut self.bytes, pool as usize)?,
                    );
                    continue;
                }
            } else {
                records.extend_from_slice(&[0; RSG_STRIDE]);
            }
            let mut pool = [0; POOL_STRIDE];
            crate::io::fixed_name(&mut pool[..128], &format!("{}_AutoPool", row.info.name))?;
            if original.version >= 4 {
                pool[136..140].copy_from_slice(&1u32.to_le_bytes());
            }
            pools.extend_from_slice(&pool);
        }
        self.header.rsg_info_begin_offset = self.place(
            original.rsg_info_begin_offset,
            original.rsg_number,
            original.rsg_info_each_length,
            &records,
        )?;
        self.header.rsg_number = size(index.rows.len())?;
        self.header.autopool_info_begin_offset = self.place(
            original.autopool_info_begin_offset,
            original.autopool_number,
            original.autopool_info_each_length,
            &pools,
        )?;
        self.header.autopool_number = self.header.rsg_number;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        let h = &mut self.header;
        let has_tail = !self.manifest.is_empty();
        if has_tail {
            let next = size(self.bytes.len())?;
            let delta = next
                .checked_sub(h.part1_begin_offset)
                .ok_or_else(|| RsbError::Other("invalid manifest position".into()))?;
            size(
                self.bytes
                    .len()
                    .checked_add(self.manifest.len())
                    .ok_or_else(|| RsbError::Other("RSB metadata overflow".into()))?,
            )?;
            h.part1_begin_offset = next;
            h.part2_begin_offset += delta;
            h.part3_begin_offset += delta;
            if h.version >= 4 && delta != 0 {
                h.information_without_manifest_section_size = next;
            }
            self.bytes.append(&mut self.manifest);
        }
        let end = self
            .bytes
            .len()
            .checked_next_multiple_of(RSG_DATA_ALIGNMENT)
            .ok_or_else(|| RsbError::Other("RSB metadata size overflow".into()))?;
        h.information_section_size = size(end)?;
        if h.version >= 4 && !has_tail {
            h.information_without_manifest_section_size = size(end)?;
        }
        self.bytes.resize(end, 0);
        h.patch_header(&mut self.bytes)
    }
}

impl Metadata {
    // Keep the full 16-byte placement records, including their platform word.
    fn groups(
        &mut self,
        original: &RsbHeader,
        index: &Index<'_>,
        edit: &RsbPlanEdit,
    ) -> Result<()> {
        use crate::schema::records::COMPOSITE_STRIDE;
        use crate::{CompositeInfo, CompositePacketInfo};
        use std::collections::HashSet;
        if edit.removed_packets.is_empty() && edit.added_packets.iter().all(|p| p.group.is_none()) {
            return Ok(());
        }
        let mut encoded = Cursor::new(Vec::new());
        let mut keys = Vec::new();
        let mut seen = HashSet::new();
        for i in 0..original.composite_number as usize {
            let offset = original.composite_info_begin_offset as usize + i * COMPOSITE_STRIDE;
            let mut record: [u8; COMPOSITE_STRIDE] = self
                .bytes
                .get(offset..)
                .and_then(|b| b.get(..COMPOSITE_STRIDE))
                .ok_or_else(|| RsbError::Other("invalid composite record".into()))?
                .try_into()
                .unwrap();
            let n = u32::from_le_bytes(record[1152..].try_into().unwrap()) as usize;
            if n > 64 {
                return Err(RsbError::Other("invalid composite membership count".into()));
            }
            let mut kept = 0;
            for slot in 0..n {
                let from = 128 + slot * 16;
                let old = u32::from_le_bytes(record[from..from + 4].try_into().unwrap()) as usize;
                let Some(new) = index
                    .remap
                    .get(old)
                    .ok_or_else(|| RsbError::Other("composite refers to unknown RSG".into()))?
                else {
                    continue;
                };
                let to = 128 + kept * 16;
                record.copy_within(from..from + 16, to);
                record[to..to + 4].copy_from_slice(&(*new as u32).to_le_bytes());
                kept += 1;
            }
            if kept == 0 && n != 0 {
                continue;
            }
            record[128 + kept * 16..128 + n * 16].fill(0);
            record[1152..].copy_from_slice(&(kept as u32).to_le_bytes());
            let len = record[..128].iter().position(|&x| x == 0).unwrap_or(128);
            let name = String::from_utf8(record[..len].to_vec())?;
            seen.insert(name.to_ascii_lowercase());
            keys.push((name, keys.len() as i32));
            encoded.get_mut().extend_from_slice(&record);
        }
        encoded.set_position(encoded.get_ref().len() as u64);
        let first_added = index.rows.len() - edit.added_packets.len();
        for (i, packet) in edit.added_packets.iter().enumerate() {
            let Some(group) = &packet.group else { continue };
            let info = CompositeInfo {
                name: group.name.clone(),
                is_composite: group.is_composite,
                packet_number: 1,
                packet_info: vec![CompositePacketInfo {
                    packet_index: (first_added + i) as i32,
                    category: group.category.clone(),
                }],
            };
            let name = info.storage_name();
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(RsbError::Other(format!("duplicate composite group {name}")));
            }
            keys.push((name, keys.len() as i32));
            RsbWriter::new(&mut encoded).write_composite_info(&[info])?;
        }
        let old = names(
            &self.bytes,
            original.composite_list_begin_offset,
            original.composite_list_length,
        )?;
        let list = lookup_keys(old, keys.into_iter());
        (
            self.header.composite_list_begin_offset,
            self.header.composite_list_length,
        ) = self.dictionary(
            original.composite_list_begin_offset,
            original.composite_list_length,
            &list,
        )?;
        self.header.composite_info_begin_offset = self.place(
            original.composite_info_begin_offset,
            original.composite_number,
            original.composite_info_each_length,
            &encoded.into_inner(),
        )?;
        self.header.composite_number = size(list.len())?;
        self.header.composite_info_each_length = COMPOSITE_STRIDE as u32;
        Ok(())
    }
}
