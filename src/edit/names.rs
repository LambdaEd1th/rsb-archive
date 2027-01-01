//! One namespace check for interactive edits and the final save plan.
use crate::{
    CompositeIndex, CompositeInfo, PacketIndex, Result, Rsb, RsbError,
    schema::names::validate_storage_name, validate_packet_name,
};
use std::{
    collections::HashSet,
    io::{Read, Seek},
};

/// Original names, including aliases that exist only in the lookup dictionaries.
#[derive(Clone, Debug, Default)]
pub struct RsbNameTables {
    pub groups: Vec<CompositeInfo>,
    pub packet_keys: Vec<(String, PacketIndex)>,
    pub composite_keys: Vec<(String, CompositeIndex)>,
}

impl<R: Read + Seek> Rsb<R> {
    pub fn read_name_tables(&mut self) -> Result<RsbNameTables> {
        Ok(RsbNameTables {
            groups: self.read_composite_info()?,
            packet_keys: self.read_packet_name_index()?,
            composite_keys: self.read_composite_name_index()?,
        })
    }
}

#[derive(Default)]
pub(super) struct ResolvedNames {
    pub groups: Vec<Option<String>>,
    pub packet_keys: Vec<(String, PacketIndex)>,
    pub composite_keys: Vec<(String, CompositeIndex)>,
}

/// List original rows in storage order. A removed row has no current name.
/// New packets and their optional group storage names follow separately.
#[derive(Default)]
pub struct PacketNames<'a> {
    original: Vec<(&'a str, Option<&'a str>)>,
    additions: Vec<(&'a str, Option<String>)>,
}

impl<'a> PacketNames<'a> {
    pub fn existing(&mut self, original: &'a str, current: Option<&'a str>) {
        self.original.push((original, current));
    }

    pub fn add(&mut self, name: &'a str, group_storage_name: Option<String>) {
        self.additions.push((name, group_storage_name));
    }

    /// New one-packet groups follow the same naming rule as the save writer.
    pub fn add_simple(&mut self, name: &'a str) {
        self.add(name, Some(format!("{name}_CompositeShell")));
    }

    pub fn validate(&self, tables: &RsbNameTables) -> Result<()> {
        self.resolve(tables).map(drop)
    }

    pub(super) fn resolve(&self, tables: &RsbNameTables) -> Result<ResolvedNames> {
        let mut output = ResolvedNames::default();
        let packets = Keys::new(
            self.original.len(),
            &tables.packet_keys,
            PacketIndex::as_usize,
        )?;
        let groups = Keys::new(
            tables.groups.len(),
            &tables.composite_keys,
            CompositeIndex::as_usize,
        )?;
        let mut occupied = HashSet::new();
        let mut changed = HashSet::new();
        let mut packet = 0;
        let mut register = |old: Option<usize>, name: &str| -> Result<()> {
            let before = old.map(|i| self.original[i].0);
            if before != Some(name) {
                validate_packet_name(name, false)?;
                changed.insert(name.to_ascii_uppercase());
            }
            packets.emit(old, before, name, |key, disk| {
                if !occupied.insert(key) {
                    return Err(RsbError::NameConflict(disk));
                }
                output.packet_keys.push((disk, PacketIndex(packet)));
                Ok(())
            })?;
            packet += 1;
            Ok(())
        };
        for (i, &(_, current)) in self.original.iter().enumerate() {
            if let Some(name) = current {
                register(Some(i), name)?;
            }
        }
        for (name, _) in &self.additions {
            register(None, name)?;
        }
        let mut seen = HashSet::new();
        let mut group = 0;
        let mut register = |old, before: Option<&str>, name: &str| -> Result<()> {
            let is_new = before != Some(name);
            if is_new {
                validate_storage_name(name)?;
            }
            groups.emit(old, before, name, |key, disk| {
                if changed.contains(&key) || is_new && occupied.contains(&key) || !seen.insert(key)
                {
                    return Err(RsbError::NameConflict(disk));
                }
                output.composite_keys.push((disk, CompositeIndex(group)));
                Ok(())
            })?;
            group += 1;
            Ok(())
        };
        for (i, group) in tables.groups.iter().enumerate() {
            let mut keep = group.members.is_empty();
            let stored = group.storage_name();
            let mut name = stored.clone();
            for member in &group.members {
                let &(before, after) = self
                    .original
                    .get(member.packet_index.as_usize())
                    .ok_or_else(|| RsbError::Other("composite refers to unknown RSG".into()))?;
                if let Some(after) = after {
                    keep = true;
                    if !group.is_composite
                        && group.members.len() == 1
                        && group.name.eq_ignore_ascii_case(before)
                        && before != after
                        && !groups.has_alias(i, &stored)
                    {
                        name = format!("{after}_CompositeShell");
                    }
                }
            }
            if keep {
                register(Some(i), Some(stored.as_str()), &name)?;
            }
            output.groups.push(keep.then_some(name));
        }
        for (_, name) in &self.additions {
            if let Some(name) = name {
                register(None, None, name)?;
            }
        }
        Ok(output)
    }
}

struct Keys<'a> {
    uppercase: bool,
    by_row: Vec<Vec<&'a str>>,
}

impl<'a> Keys<'a> {
    fn new<I: Copy>(
        rows: usize,
        entries: &'a [(String, I)],
        index: fn(I) -> usize,
    ) -> Result<Self> {
        let mut uppercase = true;
        let mut by_row = vec![Vec::new(); rows];
        for (name, i) in entries {
            uppercase &= !name.bytes().any(|c| c.is_ascii_lowercase());
            by_row
                .get_mut(index(*i))
                .ok_or_else(|| RsbError::Other(format!("name {name} points outside its table")))?
                .push(name.as_str());
        }
        Ok(Self { uppercase, by_row })
    }

    fn has_alias(&self, row: usize, primary: &str) -> bool {
        self.by_row[row]
            .iter()
            .any(|key| !key.eq_ignore_ascii_case(primary))
    }

    // One physical row may own more than one key. Keep the stored spelling
    // of unchanged keys and remap every alias to the surviving row.
    fn emit(
        &self,
        old: Option<usize>,
        before: Option<&str>,
        name: &str,
        mut write: impl FnMut(String, String) -> Result<()>,
    ) -> Result<()> {
        let mut found = false;
        if let Some(row) = old {
            for &disk in &self.by_row[row] {
                let same = disk.eq_ignore_ascii_case(name);
                found |= same;
                if same || !before.is_some_and(|b| disk.eq_ignore_ascii_case(b)) {
                    write(disk.to_ascii_uppercase(), disk.to_owned())?;
                }
            }
        }
        if !found {
            let key = name.to_ascii_uppercase();
            let disk = if self.uppercase {
                key.clone()
            } else {
                name.to_owned()
            };
            write(key, disk)?;
        }
        Ok(())
    }
}
