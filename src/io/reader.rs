use crate::error::{Result, RsbError};
use crate::schema::dictionary::read_dictionary;
use crate::schema::types::{
    DescriptionGroup, DescriptionResources, DescriptionSubGroup, PropertiesPtxInfo, RSB_MAGIC,
    ResourceIndexEntry, ResourcesDescription, RsbHeader, RsgRecord,
};
use crate::utils::read_string_at;
use byteorder::{LE, ReadBytesExt};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};

pub struct Rsb<R> {
    pub(super) reader: R,
    pub header: RsbHeader,
}

impl<R: Read + Seek> Rsb<R> {
    pub fn open(mut reader: R) -> Result<Self> {
        let magic = reader.read_u32::<LE>()?;
        if magic != RSB_MAGIC {
            let found = magic.to_be_bytes();
            return Err(RsbError::InvalidMagic(
                "rsb1".to_string(),
                String::from_utf8_lossy(&found).to_string(),
            ));
        }

        let version = reader.read_u32::<LE>()?;
        reader.read_u32::<LE>()?; // Skip 4 bytes

        let mut header = RsbHeader {
            magic,
            version,
            ..Default::default()
        };

        header.information_section_size = reader.read_u32::<LE>()?;
        header.resource_path_section_size = reader.read_u32::<LE>()?;
        header.resource_path_section_offset = reader.read_u32::<LE>()?;
        reader.read_u64::<LE>()?; // Skip 8: Twinning ConstantBlock unknown_5+6
        header.packet_name_index_size = reader.read_u32::<LE>()?;
        header.packet_name_index_offset = reader.read_u32::<LE>()?;
        header.packet_count = reader.read_u32::<LE>()?;
        header.packet_table_offset = reader.read_u32::<LE>()?;
        header.packet_record_stride = reader.read_u32::<LE>()?;
        header.composite_count = reader.read_u32::<LE>()?;
        header.composite_table_offset = reader.read_u32::<LE>()?;
        header.composite_record_stride = reader.read_u32::<LE>()?;
        header.composite_name_index_size = reader.read_u32::<LE>()?;
        header.composite_name_index_offset = reader.read_u32::<LE>()?;
        header.pool_count = reader.read_u32::<LE>()?;
        header.pool_table_offset = reader.read_u32::<LE>()?;
        header.pool_record_stride = reader.read_u32::<LE>()?;
        header.texture_count = reader.read_u32::<LE>()?;
        header.texture_table_offset = reader.read_u32::<LE>()?;
        header.texture_record_stride = reader.read_u32::<LE>()?;
        header.manifest_groups_offset = reader.read_u32::<LE>()?;
        header.manifest_resources_offset = reader.read_u32::<LE>()?;
        header.manifest_strings_offset = reader.read_u32::<LE>()?;

        // v4+: information_without_manifest_section_size
        // Twinning: Header<4> adds this field after string_manifest_information_section_offset.
        // When manifests are empty, it equals information_section_size.
        if version >= 4 {
            header.information_without_manifest_section_size = reader.read_u32::<LE>()?;
        }

        Ok(Rsb { reader, header })
    }

    /// Name dictionaries carry local row numbers, never runtime pool IDs.
    pub fn read_packet_name_index(&mut self) -> Result<Vec<(String, crate::PacketIndex)>> {
        Ok(read_dictionary(
            &mut self.reader,
            self.header.packet_name_index_offset.into(),
            self.header.packet_name_index_size.into(),
        )?)
    }

    pub fn read_composite_name_index(&mut self) -> Result<Vec<(String, crate::CompositeIndex)>> {
        Ok(read_dictionary(
            &mut self.reader,
            self.header.composite_name_index_offset.into(),
            self.header.composite_name_index_size.into(),
        )?)
    }

    /// Read only the on-disk dictionary. See [Self::read_directory_index]
    /// when the header omits it or advertises an empty table.
    pub fn read_resource_index(&mut self) -> Result<Vec<ResourceIndexEntry>> {
        if self.header.omits_resource_index() {
            return Ok(Vec::new());
        }
        let raw = read_dictionary::<crate::PacketIndex, _>(
            &mut self.reader,
            self.header.resource_path_section_offset as u64,
            self.header.resource_path_section_size as u64,
        )?;
        if let Some((path, index)) = raw
            .iter()
            .find(|(_, index)| index.0 >= self.header.packet_count)
        {
            return Err(RsbError::Other(format!(
                "resource {path} refers to missing packet {}",
                index.0
            )));
        }
        Ok(raw
            .into_iter()
            .map(|(n, p)| ResourceIndexEntry {
                path: n,
                packet_index: p,
            })
            .collect())
    }

    /// Reconstruct every resource location without inflating packet bodies.
    /// The returned file list is complete or an error is returned.
    pub fn read_directory_index(
        &mut self,
        infos: &[RsgRecord],
        source_len: u64,
    ) -> Result<Vec<ResourceIndexEntry>> {
        if infos.len() != self.header.packet_count as usize {
            return Err(RsbError::Other("incomplete RSG record list".into()));
        }
        let mut entries = Vec::new();
        for (index, info) in infos.iter().enumerate() {
            let start = info.packet_range(source_len)?.start;
            self.reader.seek(SeekFrom::Start(start))?;
            let header = crate::RsgHeader::read_from(&mut self.reader)?;
            let directory = info.read_directory(&mut self.reader, &header, source_len)?;
            entries.extend(directory.into_resources(crate::PacketIndex(index as u32)));
        }
        Ok(entries)
    }

    pub fn read_resources_description(
        &mut self,
        _out_folder: &str,
    ) -> Result<ResourcesDescription> {
        let groups_offset = self.header.manifest_groups_offset as u64;
        let resources_offset = self.header.manifest_resources_offset as u64;
        let strings_offset = self.header.manifest_strings_offset as u64;

        self.reader.seek(SeekFrom::Start(groups_offset))?;

        let mut groups = HashMap::new();

        // Temporary structure to hold index data for the second pass
        struct TempRsgInfo {
            rsg_id: String,
            resources_info_list: Vec<u32>, // list of infoOffsetPart2
        }
        struct TempCompositeInfo {
            id: String,
            rsg_infos: Vec<TempRsgInfo>,
        }
        let mut temp_composites = Vec::new();

        // 1st Pass: Read Part 1 (Structure)
        while self.reader.stream_position()? < resources_offset {
            let id_offset = self.reader.read_u32::<LE>()?;
            let id = read_string_at(&mut self.reader, strings_offset + id_offset as u64)?;

            let packet_count = self.reader.read_u32::<LE>()?;

            let check_val = self.reader.read_u32::<LE>()?;
            if check_val != 0x10 {
                // Log warning or ignore? C# throws.
                // println!("Warning: Invalid RSG number check: {:x} at {}", check_val, self.reader.stream_position()? - 4);
            }

            let mut subgroups = HashMap::new();
            let mut temp_rsgs = Vec::new();

            for _ in 0..packet_count {
                let resolution_ratio = self.reader.read_u32::<LE>()?;
                let mut lang_buf = [0u8; 4];
                self.reader.read_exact(&mut lang_buf)?;
                let language = String::from_utf8_lossy(&lang_buf)
                    .trim_matches('\0')
                    .to_string();

                let packet_name_offset = self.reader.read_u32::<LE>()?;
                let rsg_id =
                    read_string_at(&mut self.reader, strings_offset + packet_name_offset as u64)?;

                let resources_number = self.reader.read_u32::<LE>()?;

                let mut resources_offsets = Vec::new();
                for _ in 0..resources_number {
                    let resource_info_offset = self.reader.read_u32::<LE>()?;
                    resources_offsets.push(resource_info_offset);
                }

                subgroups.insert(
                    rsg_id.clone(),
                    DescriptionSubGroup {
                        res: resolution_ratio.to_string(),
                        language,
                        resources: HashMap::new(),
                    },
                );

                temp_rsgs.push(TempRsgInfo {
                    rsg_id,
                    resources_info_list: resources_offsets,
                });
            }

            let is_composite = !id.ends_with("_CompositeShell");
            groups.insert(
                id.clone(),
                DescriptionGroup {
                    composite: is_composite,
                    subgroups,
                },
            );

            temp_composites.push(TempCompositeInfo {
                id,
                rsg_infos: temp_rsgs,
            });
        }

        // 2nd Pass: Read Part 2 (Details) using info from 1st pass
        for comp in temp_composites {
            if let Some(group_entry) = groups.get_mut(&comp.id) {
                for rsg_info in comp.rsg_infos {
                    if let Some(subgroup_entry) = group_entry.subgroups.get_mut(&rsg_info.rsg_id) {
                        for resource_info_offset in rsg_info.resources_info_list {
                            self.reader.seek(SeekFrom::Start(
                                resources_offset + resource_info_offset as u64,
                            ))?;

                            let _check1 = self.reader.read_u32::<LE>()?; // Should be 0
                            let type_val = self.reader.read_u16::<LE>()? as i32;
                            let _check2 = self.reader.read_u16::<LE>()?; // Should be 0x1C

                            let ptx_end = self.reader.read_u32::<LE>()?;
                            let ptx_begin = self.reader.read_u32::<LE>()?;
                            let res_id_offset = self.reader.read_u32::<LE>()?;
                            let path_offset = self.reader.read_u32::<LE>()?;

                            let res_id = read_string_at(
                                &mut self.reader,
                                strings_offset + res_id_offset as u64,
                            )?;
                            let res_path = read_string_at(
                                &mut self.reader,
                                strings_offset + path_offset as u64,
                            )?;

                            let props_num = self.reader.read_u32::<LE>()?;

                            let mut ptx_info = None;
                            // Older writers emitted [position, position) for an absent PTX block.
                            if ptx_end != ptx_begin {
                                let begin = resources_offset + u64::from(ptx_begin);
                                let end = resources_offset + u64::from(ptx_end);
                                if begin != self.reader.stream_position()?
                                    || end < begin + 24
                                    || end > strings_offset
                                {
                                    return Err(RsbError::Other(
                                        "invalid resource texture interval".into(),
                                    ));
                                }
                                let imagetype = self.reader.read_u16::<LE>()?.to_string();
                                let aflags = self.reader.read_u16::<LE>()?.to_string();
                                let x = self.reader.read_u16::<LE>()?.to_string();
                                let y = self.reader.read_u16::<LE>()?.to_string();
                                let ax = self.reader.read_u16::<LE>()?.to_string();
                                let ay = self.reader.read_u16::<LE>()?.to_string();
                                let aw = self.reader.read_u16::<LE>()?.to_string();
                                let ah = self.reader.read_u16::<LE>()?.to_string();
                                let rows = self.reader.read_u16::<LE>()?.to_string();
                                let cols = self.reader.read_u16::<LE>()?.to_string();
                                let parent_offset_rel = self.reader.read_u32::<LE>()?;
                                let parent = read_string_at(
                                    &mut self.reader,
                                    strings_offset + parent_offset_rel as u64,
                                )?;

                                self.reader.seek(SeekFrom::Start(end))?;
                                ptx_info = Some(PropertiesPtxInfo {
                                    imagetype,
                                    aflags,
                                    x,
                                    y,
                                    ax,
                                    ay,
                                    aw,
                                    ah,
                                    rows,
                                    cols,
                                    parent,
                                });
                            }

                            let mut properties = HashMap::new();
                            for _ in 0..props_num {
                                let key_offset = self.reader.read_u32::<LE>()?;
                                let _check_prop = self.reader.read_u32::<LE>()?; // Should be 0
                                let val_offset = self.reader.read_u32::<LE>()?;

                                let key = read_string_at(
                                    &mut self.reader,
                                    strings_offset + key_offset as u64,
                                )?;
                                let val = read_string_at(
                                    &mut self.reader,
                                    strings_offset + val_offset as u64,
                                )?;
                                properties.insert(key, val);
                            }

                            subgroup_entry.resources.insert(
                                res_id,
                                DescriptionResources {
                                    res_type: type_val,
                                    path: res_path,
                                    ptx_info,
                                    properties,
                                },
                            );
                        }
                    }
                }
            }
        }

        Ok(ResourcesDescription { groups })
    }

    /// Resolve packet storage once after reading the RSG table. The probe
    /// checks a bounded sample of texture data and restores the cursor.
    pub fn rsg_profile(&mut self, infos: &[RsgRecord]) -> Result<crate::RsgProfile> {
        crate::RsgProfile::detect(&mut self.reader, self.header.version, infos, u64::MAX)
    }

    pub fn extract_packet(&mut self, info: &RsgRecord) -> Result<Vec<u8>> {
        if info.rsg_length == 0 {
            return Ok(Vec::new());
        }

        self.reader.seek(SeekFrom::Start(info.rsg_offset as u64))?;
        let mut buf = vec![0u8; info.rsg_length as usize];
        self.reader.read_exact(&mut buf)?;
        Ok(buf)
    }
}
