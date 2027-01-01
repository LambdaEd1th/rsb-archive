pub use super::descriptor::PacketDescriptor;
pub use super::indices::{CompositeIndex, NameIndex, PacketIndex, PoolIndex};
use crate::rsg::types::TextureEntryInfo;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// How the sizes of a rewritten packet affect the allocation of its pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolSizing {
    /// A dedicated slot follows the packet's exact allocation.
    Exact,
    /// Never shrink a shared slot or a patch target's reserved capacity.
    GrowOnly,
}

/// Semantic RSB FourCC (`rsb1`).
///
/// RSB stores this numeric value in little-endian order, so the first four
/// bytes on disk are `1bsr`.
pub const RSB_MAGIC: u32 = u32::from_be_bytes(*b"rsb1");

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct RsbHeader {
    /// Semantic FourCC value. Written as a little-endian [`u32`].
    pub magic: u32,
    pub version: u32,
    /// Total size of the header + metadata sections (including manifests).
    /// Twinning: `information_section_size`.  Used by PvZ2 RSM init (arg3=1) for allocation.
    pub information_section_size: u32,
    /// Size of the resource path (file list) section.
    /// Twinning: `resource_path_section_size`.
    pub resource_path_section_size: u32,
    /// Byte offset to the resource path (file list) section.
    /// Twinning: `resource_path_section_offset`.
    pub resource_path_section_offset: u32,
    pub packet_name_index_size: u32,
    pub packet_name_index_offset: u32,
    pub packet_count: u32,
    pub packet_table_offset: u32,
    pub packet_record_stride: u32, // 204
    pub composite_count: u32,
    pub composite_table_offset: u32,
    pub composite_record_stride: u32, // 1156
    pub composite_name_index_size: u32,
    pub composite_name_index_offset: u32,
    pub pool_count: u32,
    pub pool_table_offset: u32,
    pub pool_record_stride: u32, // 152
    pub texture_count: u32,
    pub texture_table_offset: u32,
    pub texture_record_stride: u32,
    pub manifest_groups_offset: u32,
    pub manifest_resources_offset: u32,
    pub manifest_strings_offset: u32,
    /// v4+: size of the information section excluding manifest data.
    /// Equal to `information_section_size` when manifests are empty.
    /// PvZ2 uses this when loading individual resources (arg3=0) to save memory.
    /// Twinning: `information_without_manifest_section_size`
    #[serde(default)]
    pub information_without_manifest_section_size: u32,
}

impl RsbHeader {
    /// Returns the metadata section size for the loading context.
    /// Mirrors PvZ2's `sub_1024b8fb8` arg3 logic:
    /// - `include_manifest=true` → `information_section_size` (offset 0x0C)
    /// - `include_manifest=false` && v4+ → `information_without_manifest_section_size` (offset 0x6C)
    /// - `include_manifest=false` && v1-3 → `information_section_size` (offset 0x0C)
    pub fn metadata_size(&self, include_manifest: bool) -> u32 {
        if !include_manifest && self.version >= 4 {
            self.information_without_manifest_section_size
        } else {
            self.information_section_size
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceIndexEntry {
    pub path: String,
    pub packet_index: PacketIndex,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RsgRecord {
    pub name: String,
    pub rsg_offset: u32,
    pub rsg_length: u32,
    pub pool_index: PoolIndex,
    pub texture_count: u32,
    pub first_texture_index: u32,
    /// Mirrored packet fields, normally 36 bytes in a 204-byte record.
    pub packet_descriptor: Option<PacketDescriptor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompositeInfo {
    pub name: String,
    pub is_composite: bool,
    pub members: Vec<CompositeMember>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompositeMember {
    pub packet_index: PacketIndex,
    /// A zero filter is a wildcard. The secondary code is compared as a raw word.
    pub resolution_filter: u32,
    pub secondary_filter_raw: [u8; 4],
    pub extra_word: u32,
}

impl CompositeMember {
    pub fn matches(&self, resolution: u32, secondary: [u8; 4]) -> bool {
        (self.resolution_filter == 0 || self.resolution_filter == resolution)
            && (self.secondary_filter_raw == [0; 4] || self.secondary_filter_raw == secondary)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoPoolInfo {
    pub name: String,
    /// Includes the starting offset of the general section.
    pub general_slot_bytes: u32,
    pub texture_slot_bytes: u32,
    pub slot_count: u32,
    pub extra_words: [u32; 3],
}

/// Fixed fields in the iOS layout precede any row extensions. Other layouts
/// can explicitly place the texture range and member count at the row end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableLayout {
    FixedOffsets,
    EndRelative,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct RsbPtxInfo {
    pub global_texture_index: i32,
    pub width: i32,
    pub height: i32,
    pub pitch: i32,
    pub format: i32,
    /// Raw word at +0x10. Its meaning depends on the platform and texture layout.
    pub extra_word_10: Option<i32>,
    /// Raw word at +0x14, present in 24-byte records.
    pub extra_word_14: Option<i32>,
}

// Structs for description.json serialization
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourcesDescription {
    pub groups: HashMap<String, DescriptionGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DescriptionGroup {
    pub composite: bool,
    pub subgroups: HashMap<String, DescriptionSubGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DescriptionSubGroup {
    pub res: String,
    pub language: String,
    pub resources: HashMap<String, DescriptionResources>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DescriptionResources {
    #[serde(rename = "type")]
    pub res_type: i32,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ptx_info: Option<PropertiesPtxInfo>,
    pub properties: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PropertiesPtxInfo {
    pub imagetype: String,
    pub aflags: String,
    pub x: String,
    pub y: String,
    pub ax: String,
    pub ay: String,
    pub aw: String,
    pub ah: String,
    pub rows: String,
    pub cols: String,
    pub parent: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RsbManifest {
    pub version: u32,
    pub ptx_info_size: u32,
    pub path: RsbPathInfo,
    pub group: Vec<ManifestGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RsbPathInfo {
    pub rsgs: Vec<String>,
    pub packet_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestGroup {
    pub name: String,
    pub is_composite: bool,
    pub subgroup: Vec<ManifestSubgroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestSubgroup {
    pub name_packet: String,
    pub category: [String; 2],
    pub packet_info: ManifestPacketInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestPacketInfo {
    pub version: u32,
    pub compression_flags: u32,
    pub res: Vec<ManifestRes>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestRes {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<TextureEntryInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ptx_info: Option<RsbPtxInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ptx_property: Option<ManifestPtxProperty>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestPtxProperty {
    pub format: i32,
    pub pitch: i32,
    /// Raw word at +0x10. Its meaning depends on the platform and texture layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_word_10: Option<i32>,
    /// Raw word at +0x14, present in 24-byte records.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_word_14: Option<i32>,
}

impl CompositeInfo {
    pub fn storage_name(&self) -> String {
        if self.is_composite {
            self.name.clone()
        } else {
            format!("{}_CompositeShell", self.name)
        }
    }
}
