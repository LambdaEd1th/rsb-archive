use super::{PackedRsgInfo, RsbPlanEdit, RsgPlanEdit};
use crate::schema::names::validate_storage_name;
use crate::{
    Result, RsbError, RsbHeader, RsgPart, RsgRecord, path_key, validate_dictionary_name,
    validate_packet_name,
};
use std::collections::{HashMap, HashSet};

pub(super) struct Changes<'a> {
    pub edits: HashMap<usize, &'a RsgPlanEdit>,
    pub removed: HashSet<usize>,
    pub structural: bool,
}

impl PackedRsgInfo {
    pub(super) fn texture_count(&self) -> u32 {
        self.files
            .iter()
            .filter(|file| file.texture.is_some())
            .count() as u32
    }

    fn validate(&self, name: &str) -> Result<()> {
        if self.header.magic != crate::RSG_MAGIC {
            return Err(RsbError::Other("invalid packed RSG signature".into()));
        }
        self.header
            .profile
            .validate(self.header.version, self.header.flags)?;
        if self.length < crate::RsgHeader::PARSED_PREFIX_SIZE || self.length > u32::MAX as usize {
            return Err(RsbError::Other("invalid packed RSG length".into()));
        }
        self.header.directory_range(self.length)?;
        for part in [RsgPart::General, RsgPart::Texture] {
            self.header.section(part).stored_range(self.length)?;
        }
        let mut paths = HashSet::new();
        let mut ids = HashSet::new();
        for file in &self.files {
            let path = &file.disk_path;
            validate_dictionary_name(path)?;
            let key = path_key(path);
            if key.is_empty() || !paths.insert(key) {
                return Err(RsbError::Other(format!(
                    "RSG packet {name} contains an empty or duplicate path {path}"
                )));
            }
            if let Some(texture) = &file.texture
                && !ids.insert(texture.entry.local_texture_index)
            {
                return Err(RsbError::Other(format!(
                    "duplicate texture ID {} in {name}",
                    texture.entry.local_texture_index
                )));
            }
        }
        if ids.iter().any(|&id| id as usize >= ids.len()) {
            return Err(RsbError::Other(format!(
                "texture IDs in {name} must start at zero and be contiguous"
            )));
        }
        Ok(())
    }
}

pub(super) fn changes<'a>(
    header: &RsbHeader,
    infos: &[RsgRecord],
    edit: &'a RsbPlanEdit,
) -> Result<Changes<'a>> {
    let mut edits = HashMap::new();
    let mut removed = HashSet::new();
    let mut structural = !edit.added_packets.is_empty() || !edit.removed_packets.is_empty();
    for item in &edit.packets {
        let i = item.packet_index;
        let info = infos
            .get(i)
            .ok_or_else(|| RsbError::Other(format!("RSG packet index {i} is out of range")))?;
        if edits.insert(i, item).is_some() {
            return Err(RsbError::Other(format!("duplicate edit of packet {i}")));
        }
        if info.name != item.name {
            validate_packet_name(&item.name, false)?;
        }
        if let Some(payload) = &item.payload {
            payload.validate(&item.name)?;
            structural |= payload.texture_count() != info.texture_count;
        }
    }
    for &i in &edit.removed_packets {
        if i >= infos.len() || edits.contains_key(&i) || !removed.insert(i) {
            return Err(RsbError::Other(format!(
                "invalid, duplicate or edited RSG removal {i}"
            )));
        }
    }
    if structural && !header.supports_structural_edits() {
        return Err(RsbError::Other(
            "structural edits require standard RSG, composite and AutoPool strides".into(),
        ));
    }
    for item in &edit.added_packets {
        validate_packet_name(&item.name, false)?;
        if let Some(group) = &item.group {
            validate_storage_name(&group.name)?;
            if !group.is_composite {
                validate_storage_name(&format!("{}_CompositeShell", group.name))?;
            }
        }
        item.payload.validate(&item.name)?;
    }
    Ok(Changes {
        edits,
        removed,
        structural,
    })
}
