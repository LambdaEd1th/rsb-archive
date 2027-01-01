//! Track byte-for-byte copies separately from unverified replacement textures.
use super::{PackedRsgInfo, RsbArchiveEdit, RsbPlanEdit};
use crate::{PtxFormat, Result, Rsb, RsbPtxInfo, RsgProfile, RsgRecord, UnpackedFile, path_key};
use std::{collections::HashMap, io::Cursor};

/// Local IDs that still refer to the original bytes across one or more edits.
/// This is only needed to retain formats the library cannot validate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextureCopies(HashMap<u32, u32>);

impl TextureCopies {
    /// Use None on the first edit of an original packet. Reordering or deleting
    /// siblings changes local IDs, while a rename may keep only the ID.
    pub fn track(previous: Option<&Self>, before: &[UnpackedFile], after: &[UnpackedFile]) -> Self {
        let mut by_path = HashMap::new();
        let mut by_id = HashMap::new();
        for file in before {
            if let Some(entry) = &file.texture {
                let id = entry.local_texture_index;
                let source = match previous {
                    Some(copies) => match copies.0.get(&id) {
                        Some(&source) => source,
                        None => continue,
                    },
                    None => id,
                };
                let data = (source, file.data.as_slice());
                by_path.insert(path_key(&file.path), data);
                by_id.insert(id, data);
            }
        }
        let mut copies = Self::default();
        for file in after {
            let Some(entry) = &file.texture else { continue };
            let id = entry.local_texture_index;
            if let Some(&(source, bytes)) = by_path
                .get(&path_key(&file.path))
                .or_else(|| by_id.get(&id))
                && bytes == file.data
            {
                copies.0.insert(id, source);
            }
        }
        copies
    }

    pub fn annotate(&self, packet: &mut PackedRsgInfo) {
        for file in &mut packet.files {
            if let Some(texture) = &mut file.texture {
                texture.original_local_index =
                    self.0.get(&texture.entry.local_texture_index).copied();
            }
        }
    }
}

impl RsbPtxInfo {
    pub(super) fn same_layout(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.pitch == other.pitch
            && self.format == other.format
            && self.extra_word_10 == other.extra_word_10
            && self.extra_word_14 == other.extra_word_14
    }
}

impl RsbArchiveEdit {
    /// The in-memory convenience API owns both sides of the edit. Only revisit
    /// source bytes when the packet actually contains an unsupported codec.
    pub(super) fn annotate_opaque_copies(
        &self,
        source: &[u8],
        infos: &[RsgRecord],
        profile: RsgProfile,
        plan: &mut RsbPlanEdit,
    ) -> Result<()> {
        if !self
            .packets
            .iter()
            .any(|p| p.files.iter().any(|f| f.texture.is_some()))
        {
            return Ok(());
        }
        let table = Rsb::open(Cursor::new(source))?.read_ptx_info()?;
        for (input, output) in self.packets.iter().zip(&mut plan.packets) {
            let Some(record) = infos.get(input.packet_index) else {
                continue;
            };
            let Some(payload) = &mut output.payload else {
                continue;
            };
            let first = record.first_texture_index as usize;
            let Some(records) =
                table.get(first..first.saturating_add(record.texture_count as usize))
            else {
                continue;
            };
            if records
                .iter()
                .any(|t| matches!(PtxFormat::from(t.format), PtxFormat::Unknown(_)))
            {
                let range = record.packet_range(source.len() as u64)?;
                let raw = &source[range.start as usize..range.end as usize];
                let files = crate::unpack_rsg_bytes_with_profile(raw, profile)?;
                TextureCopies::track(None, &files, &input.files).annotate(payload);
            }
        }
        Ok(())
    }
}
