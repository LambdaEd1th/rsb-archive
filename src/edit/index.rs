//! Map original packet, pool and texture indices once for all output tables.
use super::{PackedRsgInfo, RsbPlanEdit, validate::Changes};
use crate::{
    PacketIndex, PoolIndex, ResourceIndexEntry, Result, RsbError, RsbPtxInfo, RsgRecord, path_key,
};
use std::collections::{HashMap, HashSet};

pub(super) struct Row<'a> {
    pub old: Option<usize>,
    pub info: RsgRecord,
    pub payload: Option<&'a PackedRsgInfo>,
}

pub(super) struct Index<'a> {
    pub rows: Vec<Row<'a>>,
    pub remap: Vec<Option<usize>>,
    /// Source pool rows in output order. A new packet gets a new pool.
    pub pools: Vec<PoolIndex>,
    pub shared: HashSet<PoolIndex>,
}

impl<'a> Index<'a> {
    pub fn build(
        pool_count: u32,
        infos: &[RsgRecord],
        edit: &'a RsbPlanEdit,
        changes: &Changes<'a>,
    ) -> Result<Self> {
        let mut rows = Vec::with_capacity(infos.len() + edit.added_packets.len());
        let mut remap = vec![None; infos.len()];
        let mut owned = HashSet::new();
        let mut shared = HashSet::new();
        for info in infos {
            if !owned.insert(info.pool_index) {
                shared.insert(info.pool_index);
            }
        }
        for (i, info) in infos.iter().enumerate() {
            if changes.removed.contains(&i) {
                continue;
            }
            let mut info = info.clone();
            let update = changes.edits.get(&i);
            if let Some(item) = update {
                info.name.clone_from(&item.name);
            }
            let payload = update.and_then(|item| item.payload.as_ref());
            if let Some(p) = payload {
                info.texture_count = p.texture_count();
            }
            remap[i] = Some(rows.len());
            rows.push(Row {
                old: Some(i),
                info,
                payload,
            });
        }
        for item in &edit.added_packets {
            rows.push(Row {
                old: None,
                payload: Some(&item.payload),
                info: RsgRecord {
                    name: item.name.clone(),
                    rsg_offset: 0,
                    rsg_length: 0,
                    pool_index: PoolIndex(0),
                    texture_count: item.payload.texture_count(),
                    first_texture_index: 0,
                    packet_descriptor: None,
                },
            });
        }
        let mut pools = Vec::new();
        if changes.structural {
            // Keep the original pool order, dropping only rows whose last
            // owner was removed. A pool is independent of packet row order.
            let retained: HashSet<_> = rows
                .iter()
                .filter(|row| row.old.is_some())
                .map(|row| row.info.pool_index)
                .collect();
            pools.extend(
                (0..pool_count)
                    .map(PoolIndex)
                    .filter(|p| !owned.contains(p) || retained.contains(p)),
            );
            let mapping: HashMap<_, _> = pools
                .iter()
                .enumerate()
                .map(|(i, &old)| (old, PoolIndex(i as u32)))
                .collect();
            let mut next_pool = pools.len();
            let mut first = 0u32;
            for row in &mut rows {
                row.info.pool_index = if row.old.is_some() {
                    *mapping.get(&row.info.pool_index).ok_or_else(|| {
                        RsbError::Other(format!(
                            "RSG {} refers to missing pool {}",
                            row.info.name, row.info.pool_index.0
                        ))
                    })?
                } else {
                    let index = PoolIndex::try_from(next_pool)
                        .map_err(|_| RsbError::Other("RSG pool count exceeds u32".into()))?;
                    next_pool += 1;
                    index
                };
                row.info.first_texture_index = first;
                first = first
                    .checked_add(row.info.texture_count)
                    .ok_or_else(|| RsbError::Other("global PTX count exceeds u32".into()))?;
            }
        }
        Ok(Self {
            rows,
            remap,
            pools,
            shared,
        })
    }

    pub fn textures(
        &self,
        infos: &[RsgRecord],
        original: Vec<RsbPtxInfo>,
        edit: &RsbPlanEdit,
        structural: bool,
    ) -> Result<Option<Vec<RsbPtxInfo>>> {
        if !structural && edit.ptx_infos.is_none() {
            self.validate_textures(infos, &original, &original)?;
            return Ok(None);
        }
        let mut result = if let Some(table) = &edit.ptx_infos {
            table.clone()
        } else {
            let mut table = Vec::with_capacity(original.len());
            for row in &self.rows {
                let old = row.old.map(|i| &infos[i]);
                if old.map_or(0, |i| i.texture_count) != row.info.texture_count {
                    return Err(RsbError::Other(
                        "provide the complete resized RsbArchiveEdit::ptx_infos table".into(),
                    ));
                }
                if let Some(info) = old
                    && info.texture_count != 0
                {
                    let end = info
                        .first_texture_index
                        .checked_add(info.texture_count)
                        .ok_or_else(|| RsbError::Other("PTX range overflow".into()))?;
                    let slice = original
                        .get(info.first_texture_index as usize..end as usize)
                        .ok_or_else(|| {
                            RsbError::Other(format!("invalid PTX range in {}", info.name))
                        })?;
                    table.extend_from_slice(slice);
                }
            }
            table
        };
        let required = if structural {
            self.rows.last().map_or(0, |p| {
                (p.info.first_texture_index + p.info.texture_count) as usize
            })
        } else {
            original.len()
        };
        if result.len() != required {
            return Err(RsbError::Other(format!(
                "expected {required} global PTX records, got {}",
                result.len()
            )));
        }
        if edit.ptx_infos.is_some() {
            for row in &self.rows {
                let old = row.old.map(|index| &infos[index]);
                for id in 0..row.info.texture_count {
                    let index = row
                        .info
                        .first_texture_index
                        .checked_add(id)
                        .ok_or_else(|| RsbError::Other("PTX range overflow".into()))?
                        as usize;
                    let item = result.get_mut(index).ok_or_else(|| {
                        RsbError::Other(format!("invalid PTX range in {}", row.info.name))
                    })?;
                    let prior =
                        old.and_then(|record| original.get(record.global_texture_index(id)?));
                    normalize_pitch(item, prior, index)?;
                    if row.payload.is_none() && !prior.is_some_and(|p| p.same_layout(item)) {
                        return Err(RsbError::Other(format!(
                            "PTX {index} layout changes require a matching RSG payload"
                        )));
                    }
                }
            }
        }
        for (i, item) in result.iter_mut().enumerate() {
            item.global_texture_index = i as i32;
        }
        self.validate_textures(infos, &original, &result)?;
        Ok(Some(result))
    }

    fn validate_textures(
        &self,
        infos: &[RsgRecord],
        original: &[RsbPtxInfo],
        table: &[RsbPtxInfo],
    ) -> Result<()> {
        for row in &self.rows {
            let Some(payload) = row.payload else { continue };
            for file in &payload.files {
                let Some(texture) = &file.texture else {
                    continue;
                };
                let id = texture.entry.local_texture_index;
                let info = row
                    .info
                    .global_texture_index(id)
                    .and_then(|i| table.get(i))
                    .ok_or_else(|| {
                        RsbError::Other(format!("texture {id} outside table in {}", row.info.name))
                    })?;
                if let Err(error) = texture.validate(info) {
                    if matches!(error, crate::PtxError::UnknownFormatCode(_))
                        && let (Some(old), Some(local)) = (row.old, texture.original_local_index)
                        && let Some(index) = infos[old].global_texture_index(local)
                        && original
                            .get(index)
                            .is_some_and(|prior| prior.same_layout(info))
                    {
                        continue;
                    }
                    return Err(RsbError::Other(format!(
                        "{} / {}: {error}",
                        row.info.name, file.disk_path
                    )));
                }
            }
        }
        Ok(())
    }

    /// Keep the byte representation of existing keys, including the separator
    /// and case style. Only changed paths need to enter the dictionary encoder.
    pub fn resources(
        &self,
        original: Vec<ResourceIndexEntry>,
        changes: &Changes<'a>,
    ) -> Result<Option<Vec<ResourceIndexEntry>>> {
        let mut owned = HashSet::new();
        let mut new = HashMap::new();
        for (new_index, row) in self.rows.iter().enumerate() {
            let Some(payload) = row.payload else { continue };
            if let Some(old) = row.old {
                for path in &changes.edits[&old].original_paths {
                    owned.insert((old, path_key(path)));
                }
            }
            for file in &payload.files {
                let path = &file.disk_path;
                if new
                    .insert(path_key(path), (PacketIndex(new_index as u32), path))
                    .is_some()
                {
                    return Err(collision(path));
                }
            }
        }
        let mut modified = false;
        let mut output = Vec::with_capacity(original.len());
        let mut keys = HashSet::new();
        for mut item in original {
            let old = item.packet_index.as_usize();
            let key = path_key(&item.path);
            let updated = self
                .remap
                .get(old)
                .ok_or_else(|| RsbError::Other(format!("unknown resource packet {old}")))?
                .map(|i| PacketIndex(i as u32));
            // A resource can move to another packet or replace a removed
            // packet's entry. Reuse its original bytes just like the RSG writer.
            let target = if updated.is_none() || owned.contains(&(old, key.clone())) {
                if let Some((packet, disk_path)) = new.remove(&key) {
                    if disk_path != &item.path {
                        return Err(RsbError::Other(format!(
                            "packed key {disk_path} does not match the original spelling {}",
                            item.path
                        )));
                    }
                    Some(packet)
                } else {
                    None
                }
            } else {
                updated
            };
            let Some(target) = target else {
                modified = true;
                continue;
            };
            if !keys.insert(key) {
                return Err(collision(&item.path));
            }
            modified |= target != item.packet_index;
            item.packet_index = target;
            output.push(item);
        }
        if !modified && new.is_empty() {
            return Ok(None);
        }
        for (key, (packet_index, path)) in new {
            if path.chars().count() > 1023 {
                return Err(RsbError::Other(format!(
                    "resource path exceeds 1023 bytes: {path}"
                )));
            }
            if keys.contains(&key) {
                return Err(collision(path));
            }
            output.push(ResourceIndexEntry {
                path: path.clone(),
                packet_index,
            });
        }
        Ok(Some(output))
    }
}

fn collision(path: &str) -> RsbError {
    RsbError::Other(format!(
        "resource path {path} collides with another archive entry"
    ))
}

// Reindexing an untouched record must not reinterpret a platform-specific pitch.
fn normalize_pitch(item: &mut RsbPtxInfo, prior: Option<&RsbPtxInfo>, index: usize) -> Result<()> {
    if prior.is_some_and(|old| old.same_layout(item)) {
        return Ok(());
    }
    let Ok(format) = crate::resolve_rsb_format(
        item.format.into(),
        item.extra_word_10.and_then(|n| u32::try_from(n).ok()),
        item.extra_word_14,
    ) else {
        // Unknown platform formats can still be copied as opaque bytes.
        return Ok(());
    };
    item.pitch = format
        .rsb_pitch(u32::try_from(item.width).unwrap_or_default(), item.pitch)
        .map_err(|error| RsbError::Other(format!("PTX {index}: {error}")))?;
    Ok(())
}
