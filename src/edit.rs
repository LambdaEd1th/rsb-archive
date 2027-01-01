//! Payload-independent save planning and convenience rebuilding.
mod copies;
pub use copies::TextureCopies;
mod index;
mod keys;
pub use keys::RsbResourceKeys;
mod layout;
mod metadata;
mod names;
pub use names::{PacketNames, RsbNameTables};
mod plan;
mod validate;

use crate::{
    Result, Rsb, RsbError, RsbPtxInfo, RsgHeader, RsgProfile, UnpackedFile, rsg::pack::pack_indexed,
};
pub use plan::{RsbPacketSource, RsbSavePlan};
use serde::{Deserialize, Serialize};
use std::io::Cursor;

/// Complete replacement for one RSG packet inside an existing RSB archive.
///
/// `original_paths` identifies the resource-index entries owned by the old
/// packet. `files` becomes the new packet file list. Local texture IDs must be
/// contiguous from zero. When the texture count changes,
/// [`RsbArchiveEdit::ptx_infos`] must contain the complete rebuilt global
/// texture table.
#[derive(Clone, Debug)]
pub struct RsgPacketEdit {
    pub packet_index: usize,
    pub original_paths: Vec<String>,
    pub name: String,
    pub version: u32,
    pub compression_flags: u32,
    pub files: Vec<UnpackedFile>,
}

/// Group placement for an RSG packet added to an existing archive.
///
/// A non-composite group normally contains one packet and is serialized with
/// the `_CompositeShell` suffix used by RSB archives. Zero filters match all contexts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RsgPacketGroup {
    pub name: String,
    pub is_composite: bool,
    pub resolution_filter: u32,
    pub secondary_filter_raw: [u8; 4],
    pub extra_word: u32,
}

impl RsgPacketGroup {
    pub fn storage_name(&self) -> String {
        if self.is_composite {
            self.name.clone()
        } else {
            format!("{}_CompositeShell", self.name)
        }
    }
}

/// A new RSG packet appended while rebuilding an existing RSB archive.
///
/// Textures are supported when [`RsbArchiveEdit::ptx_infos`] includes
/// their metadata after all original packet ranges.
#[derive(Clone, Debug)]
pub struct RsgPacketAddition {
    pub name: String,
    pub version: u32,
    pub compression_flags: u32,
    pub files: Vec<UnpackedFile>,
    pub group: Option<RsgPacketGroup>,
}

/// Changes applied while rebuilding an existing RSB archive.
#[derive(Clone, Debug, Default)]
pub struct RsbArchiveEdit {
    pub packets: Vec<RsgPacketEdit>,
    /// RSG packets appended to the archive.
    pub added_packets: Vec<RsgPacketAddition>,
    /// Original packet indices removed from the archive.
    ///
    /// Their resource paths, composite placements, autopools, and global
    /// texture metadata are removed and the remaining indices are
    /// rebuilt automatically.
    pub removed_packets: Vec<usize>,
    /// Replaces the global PTX metadata table.
    ///
    /// The table may grow or shrink when an edited packet adds or removes
    /// textures. Every packet's global texture range is then rebuilt
    /// from its ordered texture entries.
    pub ptx_infos: Option<Vec<RsbPtxInfo>>,
}

/// A directory entry sufficient to validate changed textures during a streaming save.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackedFile {
    /// Exact spelling written to the inner dictionary.
    pub disk_path: String,
    pub texture: Option<PackedTexture>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackedTexture {
    pub entry: crate::TextureEntryInfo,
    pub byte_len: usize,
    /// Source ID only for a verified byte-for-byte copy. See [TextureCopies].
    pub original_local_index: Option<u32>,
    /// First byte after a possible ETC1 plane, when available without inflating a section.
    pub palette_count: Option<u8>,
}

/// Description of an already encoded RSG. The caller retains the bytes at
/// `payload_slot` and can send this small value to a worker for layout planning.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackedRsgInfo {
    pub payload_slot: usize,
    pub length: usize,
    pub header: RsgHeader,
    pub files: Vec<PackedFile>,
}

impl PackedRsgInfo {
    /// Obtain the directory and header without inflating either section.
    pub fn from_packet(payload_slot: usize, bytes: &[u8]) -> Result<Self> {
        let (header, directory) = crate::RsgDirectory::from_packet(bytes)?;
        let files = directory
            .into_entries()
            .into_iter()
            .map(|entry| PackedFile {
                disk_path: entry.path,
                texture: entry.texture.map(|texture| PackedTexture {
                    entry: texture,
                    byte_len: entry.size as usize,
                    original_local_index: None,
                    palette_count: None,
                }),
            })
            .collect();
        Ok(Self {
            payload_slot,
            length: bytes.len(),
            header,
            files,
        })
    }

    fn pack(
        buffers: &mut Vec<Vec<u8>>,
        files: &[UnpackedFile],
        version: u32,
        flags: u32,
        profile: RsgProfile,
        keys: &RsbResourceKeys<'_>,
    ) -> Result<Self> {
        let mut writer = Cursor::new(Vec::new());
        pack_indexed(&mut writer, files, version, flags, profile, Some(keys))?;
        let packet = writer.into_inner();
        let info = Self {
            payload_slot: buffers.len(),
            header: RsgHeader::read_from(&mut &packet[..])?.with_profile(profile)?,
            length: packet.len(),
            files: files.iter().map(|file| keys.packed_file(file)).collect(),
        };
        buffers.push(packet);
        Ok(info)
    }
}

/// An edited packet. Use `None` for a rename that reuses the original bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RsgPlanEdit {
    pub packet_index: usize,
    pub name: String,
    pub original_paths: Vec<String>,
    pub payload: Option<PackedRsgInfo>,
}

/// A new encoded packet and its optional placement.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RsgPlanAddition {
    pub name: String,
    pub group: Option<RsgPacketGroup>,
    pub payload: PackedRsgInfo,
}

/// Layout inputs for [`RsbSavePlan::build`]. No packet bodies are serialized.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RsbPlanEdit {
    /// Complete original directory contents when a nonempty RSB had no path
    /// dictionary. Never synthesize an index from just the changed packets.
    pub directory_index: Option<Vec<crate::ResourceIndexEntry>>,
    pub packets: Vec<RsgPlanEdit>,
    pub added_packets: Vec<RsgPlanAddition>,
    pub removed_packets: Vec<usize>,
    pub ptx_infos: Option<Vec<RsbPtxInfo>>,
}

impl RsbArchiveEdit {
    /// Encode replacements with the enclosing RSB's path convention.
    pub fn prepare_indexed(
        &self,
        profile: RsgProfile,
        keys: &RsbResourceKeys<'_>,
    ) -> Result<(RsbPlanEdit, Vec<Vec<u8>>)> {
        let mut buffers = Vec::new();
        let mut edit = RsbPlanEdit {
            removed_packets: self.removed_packets.clone(),
            ptx_infos: self.ptx_infos.clone(),
            ..Default::default()
        };
        for packet in &self.packets {
            edit.packets.push(RsgPlanEdit {
                packet_index: packet.packet_index,
                original_paths: packet.original_paths.clone(),
                name: packet.name.clone(),
                payload: Some(PackedRsgInfo::pack(
                    &mut buffers,
                    &packet.files,
                    packet.version,
                    packet.compression_flags,
                    profile,
                    keys,
                )?),
            });
        }
        for packet in &self.added_packets {
            edit.added_packets.push(RsgPlanAddition {
                name: packet.name.clone(),
                group: packet.group.clone(),
                payload: PackedRsgInfo::pack(
                    &mut buffers,
                    &packet.files,
                    packet.version,
                    packet.compression_flags,
                    profile,
                    keys,
                )?,
            });
        }
        Ok((edit, buffers))
    }
}

/// Rebuild an in-memory bundle. Unchanged RSGs are copied from the original
/// slice. Streaming writers can call [`RsbSavePlan::build`] directly.
pub fn rebuild_rsb(source: &[u8], edit: &RsbArchiveEdit) -> Result<Vec<u8>> {
    rebuild(source, edit, None)
}

/// Rebuild an archive whose storage convention is already known, including
/// a China bundle that no longer contains any Zstandard textures.
pub fn rebuild_rsb_with_profile(
    source: &[u8],
    edit: &RsbArchiveEdit,
    profile: RsgProfile,
) -> Result<Vec<u8>> {
    rebuild(source, edit, Some(profile))
}

fn rebuild(source: &[u8], edit: &RsbArchiveEdit, profile: Option<RsgProfile>) -> Result<Vec<u8>> {
    let mut archive = Rsb::open(Cursor::new(source))?;
    archive.header.validated_metadata_len(source.len() as u64)?;
    let infos = archive.read_rsg_info()?;
    let end = infos
        .iter()
        .map(|info| info.rsg_offset)
        .min()
        .unwrap_or(archive.header.information_section_size);
    if end < archive.header.information_section_size || end as usize > source.len() {
        return Err(RsbError::Other(
            "invalid RSB metadata or first packet offset".into(),
        ));
    }
    let profile = match profile {
        Some(profile) => profile,
        None => archive.rsg_profile(&infos)?,
    };
    let needs_paths = !edit.packets.is_empty()
        || !edit.added_packets.is_empty()
        || !edit.removed_packets.is_empty();
    let recover =
        needs_paths && archive.header.resource_path_section_size == 0 && !infos.is_empty();
    let paths = if recover {
        archive.read_directory_index(&infos, source.len() as u64)?
    } else if needs_paths {
        archive.read_resource_index()?
    } else {
        Vec::new()
    };
    let (mut plan_edit, buffers) = edit.prepare_indexed(profile, &RsbResourceKeys::new(&paths))?;
    edit.annotate_opaque_copies(source, &infos, profile, &mut plan_edit)?;
    if recover {
        plan_edit.directory_index = Some(paths);
    }
    let plan = RsbSavePlan::from_index(
        source[..end as usize].to_vec(),
        source.len() as u64,
        &plan_edit,
        &archive.header,
        &infos,
    )?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(plan.byte_len as usize)
        .map_err(|_| RsbError::Other("unable to allocate rebuilt RSB".into()))?;
    plan.write_to(&mut Cursor::new(source), &buffers, &mut output)?;
    Ok(output)
}
