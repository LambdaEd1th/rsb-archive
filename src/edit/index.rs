//! Map original packet, pool and texture indices once for all output tables.
use super::{PackedRsgInfo, RsbPlanEdit, validate::Changes};
use crate::{FileListInfo, Result, RsbError, RsbPtxInfo, RsgInfo, normalize_path, path_key};
use std::collections::{HashMap, HashSet};

pub(super) struct Row<'a> {
    pub old: Option<usize>,
    pub info: RsgInfo,
    pub payload: Option<&'a PackedRsgInfo>,
}

pub(super) struct Index<'a> {
    pub rows: Vec<Row<'a>>,
    pub remap: Vec<Option<usize>>,
}

impl<'a> Index<'a> {
    pub fn build(infos: &[RsgInfo], edit: &'a RsbPlanEdit, changes: &Changes<'a>) -> Result<Self> {
        let mut rows = Vec::with_capacity(infos.len() + edit.added_packets.len());
        let mut remap = vec![None; infos.len()];
        let mut pools = HashSet::new();
        for (i, info) in infos.iter().enumerate() {
            if changes.removed.contains(&i) {
                continue;
            }
            let mut info = info.clone();
            if changes.structural && !pools.insert(info.pool_index) {
                return Err(RsbError::Other(format!(
                    "duplicate pool {}",
                    info.pool_index
                )));
            }
            let update = changes.edits.get(&i);
            if let Some(item) = update {
                info.name.clone_from(&item.name);
            }
            let payload = update.and_then(|item| item.payload.as_ref());
            if let Some(p) = payload {
                info.ptx_number = p.texture_count();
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
                info: RsgInfo {
                    name: item.name.clone(),
                    rsg_offset: 0,
                    rsg_length: 0,
                    pool_index: 0,
                    ptx_number: item.payload.texture_count(),
                    ptx_before_number: 0,
                    packet_head_info: None,
                },
            });
        }
        if changes.structural {
            let mut first = 0u32;
            for (i, row) in rows.iter_mut().enumerate() {
                row.info.pool_index = i32::try_from(i)
                    .map_err(|_| RsbError::Other("RSG pool count exceeds i32".into()))?;
                row.info.ptx_before_number = first;
                first = first
                    .checked_add(row.info.ptx_number)
                    .ok_or_else(|| RsbError::Other("global PTX count exceeds u32".into()))?;
            }
        }
        Ok(Self { rows, remap })
    }

    pub fn textures(
        &self,
        infos: &[RsgInfo],
        original: Vec<RsbPtxInfo>,
        edit: &RsbPlanEdit,
        structural: bool,
    ) -> Result<Option<Vec<RsbPtxInfo>>> {
        if !structural && edit.ptx_infos.is_none() {
            return Ok(None);
        }
        let mut result = if let Some(table) = &edit.ptx_infos {
            table.clone()
        } else {
            let mut table = Vec::with_capacity(original.len());
            for row in &self.rows {
                let old = row.old.map(|i| &infos[i]);
                if old.map_or(0, |i| i.ptx_number) != row.info.ptx_number {
                    return Err(RsbError::Other(
                        "provide the complete resized RsbArchiveEdit::ptx_infos table".into(),
                    ));
                }
                if let Some(info) = old
                    && info.ptx_number != 0
                {
                    let end = info
                        .ptx_before_number
                        .checked_add(info.ptx_number)
                        .ok_or_else(|| RsbError::Other("PTX range overflow".into()))?;
                    let slice = original
                        .get(info.ptx_before_number as usize..end as usize)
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
                (p.info.ptx_before_number + p.info.ptx_number) as usize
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
        for (i, item) in result.iter_mut().enumerate() {
            item.ptx_index = i as i32;
        }
        Ok(Some(result))
    }

    /// Keep the byte representation of existing keys, including the separator
    /// and case style. Only changed paths need to enter the dictionary encoder.
    pub fn resources(
        &self,
        original: Vec<FileListInfo>,
        infos: &[RsgInfo],
        changes: &Changes<'a>,
    ) -> Result<Option<Vec<FileListInfo>>> {
        let style = KeyStyle::detect(&original);
        let mut owned = HashSet::new();
        let mut new = HashMap::new();
        for row in &self.rows {
            let Some(payload) = row.payload else { continue };
            if let Some(old) = row.old {
                for path in &changes.edits[&old].original_paths {
                    owned.insert((infos[old].pool_index, path_key(path)));
                }
            }
            for (path, _) in &payload.files {
                if new
                    .insert(path_key(path), (row.info.pool_index, path))
                    .is_some()
                {
                    return Err(collision(path));
                }
            }
        }
        let mut modified = false;
        let moved: HashMap<_, _> = infos
            .iter()
            .enumerate()
            .map(|(index, info)| {
                (
                    info.pool_index,
                    self.remap[index].map(|i| self.rows[i].info.pool_index),
                )
            })
            .collect();
        let mut output = Vec::with_capacity(original.len());
        let mut keys = HashSet::new();
        for mut item in original {
            let pool = item.pool_index;
            let key = path_key(&item.name_path);
            let updated = if changes.structural {
                *moved
                    .get(&pool)
                    .ok_or_else(|| RsbError::Other(format!("unknown resource pool {pool}")))?
            } else {
                Some(pool)
            };
            let Some(target) = updated else {
                modified = true;
                continue;
            };
            if owned.contains(&(pool, key.clone())) {
                if !new.get(&key).is_some_and(|(next, _)| *next == target) {
                    modified = true;
                    continue;
                }
                new.remove(&key);
            }
            if !keys.insert(key) {
                return Err(collision(&item.name_path));
            }
            modified |= target != pool;
            item.pool_index = target;
            output.push(item);
        }
        if !modified && new.is_empty() {
            return Ok(None);
        }
        for (key, (pool_index, path)) in new {
            if keys.contains(&key) {
                return Err(collision(path));
            }
            output.push(FileListInfo {
                name_path: style.encode(&normalize_path(path)),
                pool_index,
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

struct KeyStyle {
    uppercase: bool,
    backslash: bool,
}

impl KeyStyle {
    fn detect(items: &[FileListInfo]) -> Self {
        let uppercase = !items.is_empty()
            && items
                .iter()
                .all(|e| !e.name_path.bytes().any(|b| b.is_ascii_lowercase()));
        let backslash = items.iter().any(|e| e.name_path.contains('\\'))
            && !items.iter().any(|e| e.name_path.contains('/'));
        Self {
            uppercase,
            backslash,
        }
    }
    fn encode(&self, name: &str) -> String {
        let mut path = if self.backslash {
            name.replace('/', "\\")
        } else {
            name.to_owned()
        };
        if self.uppercase {
            path.make_ascii_uppercase();
        }
        path
    }
}

/// Preserve lookup names independently of mixed-case fixed-length display names.
pub(super) fn lookup_keys(
    original: Vec<FileListInfo>,
    names: impl Iterator<Item = (String, i32)>,
) -> Vec<FileListInfo> {
    let style = KeyStyle::detect(&original);
    let existing: HashMap<_, _> = original
        .into_iter()
        .map(|item| (item.name_path.to_ascii_lowercase(), item.name_path))
        .collect();
    names
        .map(|(name, pool_index)| FileListInfo {
            name_path: existing
                .get(&name.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| style.encode(&name)),
            pool_index,
        })
        .collect()
}
