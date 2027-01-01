//! Preserve opaque bytes and reuse existing section capacity. If a table grows,
//! append only that table before the manifest and relocate its references.
use super::{RsbPlanEdit, index::Index, validate::Changes};
use crate::schema::{
    records::{POOL_STRIDE, RSG_STRIDE},
    types::NameIndex,
};
use crate::{
    PacketIndex, RSG_DATA_ALIGNMENT, Result, Rsb, RsbError, RsbHeader, RsbWriter, RsgRecord,
};
use std::io::Cursor;

pub(super) struct Metadata {
    pub bytes: Vec<u8>,
    pub header: RsbHeader,
    manifest: Vec<u8>,
}

use super::layout::size;

impl Metadata {
    pub fn build(
        mut bytes: Vec<u8>,
        infos: &[RsgRecord],
        index: &Index<'_>,
        changes: &Changes<'_>,
        edit: &RsbPlanEdit,
    ) -> Result<Self> {
        let mut archive = Rsb::open(Cursor::new(bytes.as_slice()))?;
        let original = archive.header.clone();
        let resources = if changes.structural || changes.edits.values().any(|e| e.payload.is_some())
        {
            if original.resource_path_section_size == 0 && original.packet_count > 0 {
                let directory = edit.directory_index.as_ref().ok_or_else(|| {
                    RsbError::Other(
                        "complete RSG directories are required to edit a bundle without a resource index".into(),
                    )
                })?;
                let updated = index.resources(directory.clone(), changes)?;
                // The sentinel means no external dictionary is wanted. An
                // ordinary empty table can instead be restored in full.
                if original.omits_resource_index() {
                    None
                } else {
                    Some(updated.unwrap_or_else(|| directory.clone()))
                }
            } else if original.omits_resource_index() {
                index.resources(Vec::new(), changes)?;
                None
            } else {
                index.resources(archive.read_resource_index()?, changes)?
            }
        } else {
            None
        };
        let textures = if changes.structural
            || edit.ptx_infos.is_some()
            || changes
                .edits
                .values()
                .any(|e| e.payload.as_ref().is_some_and(|p| p.texture_count() > 0))
        {
            index.textures(infos, archive.read_ptx_info()?, edit, changes.structural)?
        } else {
            None
        };
        let rename = index
            .rows
            .iter()
            .any(|row| row.old.is_some_and(|i| infos[i].name != row.info.name));
        let old_names = if rename || changes.structural {
            Some(archive.read_name_tables()?)
        } else {
            None
        };
        let boundary = original.manifest_boundary(&bytes)?;
        let manifest = if original.manifest_groups_offset != 0
            && boundary == original.manifest_groups_offset as usize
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
                &list
                    .into_iter()
                    .map(|entry| (entry.path, entry.packet_index))
                    .collect::<Vec<_>>(),
            )?;
        }
        if let Some(tables) = old_names {
            let mut naming = crate::PacketNames::default();
            for (i, info) in infos.iter().enumerate() {
                naming.existing(
                    &info.name,
                    index.remap[i].map(|new| index.rows[new].info.name.as_str()),
                );
            }
            for packet in &edit.added_packets {
                naming.add(
                    &packet.name,
                    packet.group.as_ref().map(|group| group.storage_name()),
                );
            }
            let resolved = naming.resolve(&tables)?;
            if changes.structural
                || tables
                    .groups
                    .iter()
                    .zip(&resolved.groups)
                    .any(|(g, n)| n.as_ref() != Some(&g.storage_name()))
            {
                m.groups(&original, index, edit, &resolved)?;
            }
            (
                m.header.packet_name_index_offset,
                m.header.packet_name_index_size,
            ) = m.dictionary(
                original.packet_name_index_offset,
                original.packet_name_index_size,
                &resolved.packet_keys,
            )?;
        }
        if changes.structural {
            m.packet_tables(&original, index)?;
        }
        if let Some(table) = textures {
            let mut encoded = Cursor::new(Vec::new());
            RsbWriter::new(&mut encoded).write_ptx_info(&table, original.texture_record_stride)?;
            m.header.texture_table_offset = m.place(
                original.texture_table_offset,
                original.texture_count,
                original.texture_record_stride,
                &encoded.into_inner(),
            )?;
            m.header.texture_count = size(table.len())?;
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

    fn dictionary<I: NameIndex>(
        &mut self,
        offset: u32,
        length: u32,
        list: &[(String, I)],
    ) -> Result<(u32, u32)> {
        let mut buffer = Cursor::new(Vec::new());
        let (_, len) = RsbWriter::new(&mut buffer).write_name_index(list)?;
        Ok((self.place(offset, length, 1, &buffer.into_inner())?, len))
    }

    fn packet_tables(&mut self, original: &RsbHeader, index: &Index<'_>) -> Result<()> {
        let mut records = Vec::with_capacity(index.rows.len() * RSG_STRIDE);
        let mut pools = Vec::with_capacity(index.pools.len() * POOL_STRIDE);
        for old in &index.pools {
            pools.extend_from_slice(original.pool_record_mut(&mut self.bytes, old.as_usize())?);
        }
        for row in &index.rows {
            if let Some(i) = row.old {
                records.extend_from_slice(original.rsg_record_mut(&mut self.bytes, i)?);
                continue;
            }
            records.extend_from_slice(&[0; RSG_STRIDE]);
            let mut pool = [0; POOL_STRIDE];
            crate::io::fixed_name(&mut pool[..128], &format!("{}_AutoPool", row.info.name))?;
            if original.version >= 4 {
                pool[136..140].copy_from_slice(&1u32.to_le_bytes());
            }
            pools.extend_from_slice(&pool);
        }
        self.header.packet_table_offset = self.place(
            original.packet_table_offset,
            original.packet_count,
            original.packet_record_stride,
            &records,
        )?;
        self.header.packet_count = size(index.rows.len())?;
        self.header.pool_table_offset = self.place(
            original.pool_table_offset,
            original.pool_count,
            original.pool_record_stride,
            &pools,
        )?;
        self.header.pool_count = size(pools.len() / POOL_STRIDE)?;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        let h = &mut self.header;
        let has_tail = !self.manifest.is_empty();
        if has_tail {
            let next = size(self.bytes.len())?;
            let delta = next
                .checked_sub(h.manifest_groups_offset)
                .ok_or_else(|| RsbError::Other("invalid manifest position".into()))?;
            size(
                self.bytes
                    .len()
                    .checked_add(self.manifest.len())
                    .ok_or_else(|| RsbError::Other("RSB metadata overflow".into()))?,
            )?;
            h.manifest_groups_offset = next;
            h.manifest_resources_offset += delta;
            h.manifest_strings_offset += delta;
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
    // Edit only membership indices and proven derived names. Copy all opaque bytes.
    fn groups(
        &mut self,
        original: &RsbHeader,
        index: &Index<'_>,
        edit: &RsbPlanEdit,
        resolved: &super::names::ResolvedNames,
    ) -> Result<()> {
        use crate::schema::records::COMPOSITE_STRIDE;
        use crate::{CompositeInfo, CompositeMember};
        let stride = if original.composite_count == 0 {
            COMPOSITE_STRIDE
        } else {
            original.composite_record_stride as usize
        };
        let count_offset = stride.min(COMPOSITE_STRIDE) - 4;
        let mut encoded = Cursor::new(Vec::new());
        for (i, name) in resolved.groups.iter().enumerate() {
            let Some(name) = name else { continue };
            let offset = original.composite_table_offset as usize + i * stride;
            let record = self
                .bytes
                .get(offset..)
                .and_then(|s| s.get(..stride))
                .ok_or_else(|| RsbError::Other("invalid composite record".into()))?;
            let base = encoded.get_ref().len();
            encoded.get_mut().extend_from_slice(record);
            let record = &mut encoded.get_mut()[base..];
            let n = u32::from_le_bytes(record[count_offset..count_offset + 4].try_into().unwrap())
                as usize;
            let mut kept = 0;
            for slot in 0..n {
                let from = 128 + slot * 16;
                let old = u32::from_le_bytes(record[from..from + 4].try_into().unwrap()) as usize;
                let Some(new) = index.remap[old] else {
                    continue;
                };
                let to = 128 + kept * 16;
                record.copy_within(from..from + 16, to);
                record[to..to + 4].copy_from_slice(&(new as u32).to_le_bytes());
                kept += 1;
            }
            record[128 + kept * 16..128 + n * 16].fill(0);
            record[count_offset..count_offset + 4].copy_from_slice(&(kept as u32).to_le_bytes());
            if crate::io::record_name(record) != *name {
                crate::io::fixed_name(&mut record[..128], name)?;
            }
        }
        encoded.set_position(encoded.get_ref().len() as u64);
        let first_added = index.rows.len() - edit.added_packets.len();
        for (i, packet) in edit.added_packets.iter().enumerate() {
            let Some(group) = &packet.group else { continue };
            let info = CompositeInfo {
                name: group.name.clone(),
                is_composite: group.is_composite,
                members: vec![CompositeMember {
                    packet_index: PacketIndex((first_added + i) as u32),
                    resolution_filter: group.resolution_filter,
                    secondary_filter_raw: group.secondary_filter_raw,
                    extra_word: group.extra_word,
                }],
            };
            RsbWriter::new(&mut encoded).write_composite_info(&[info])?;
        }
        (
            self.header.composite_name_index_offset,
            self.header.composite_name_index_size,
        ) = self.dictionary(
            original.composite_name_index_offset,
            original.composite_name_index_size,
            &resolved.composite_keys,
        )?;
        self.header.composite_table_offset = self.place(
            original.composite_table_offset,
            original.composite_count,
            original.composite_record_stride,
            encoded.get_ref(),
        )?;
        self.header.composite_count = size(encoded.get_ref().len() / stride)?;
        self.header.composite_record_stride = stride as u32;
        Ok(())
    }
}
