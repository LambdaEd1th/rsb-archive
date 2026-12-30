use crate::error::{Result, RsbError};
use crate::schema::file_list::read_file_list;
use crate::schema::types::{
    DescriptionGroup, DescriptionResources, DescriptionSubGroup, FileListInfo, PropertiesPtxInfo,
    RSB_MAGIC, ResourcesDescription, RsbHeader, RsgInfo,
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
        header.rsg_list_length = reader.read_u32::<LE>()?;
        header.rsg_list_begin_offset = reader.read_u32::<LE>()?;
        header.rsg_number = reader.read_u32::<LE>()?;
        header.rsg_info_begin_offset = reader.read_u32::<LE>()?;
        header.rsg_info_each_length = reader.read_u32::<LE>()?;
        header.composite_number = reader.read_u32::<LE>()?;
        header.composite_info_begin_offset = reader.read_u32::<LE>()?;
        header.composite_info_each_length = reader.read_u32::<LE>()?;
        header.composite_list_length = reader.read_u32::<LE>()?;
        header.composite_list_begin_offset = reader.read_u32::<LE>()?;
        header.autopool_number = reader.read_u32::<LE>()?;
        header.autopool_info_begin_offset = reader.read_u32::<LE>()?;
        header.autopool_info_each_length = reader.read_u32::<LE>()?;
        header.ptx_number = reader.read_u32::<LE>()?;
        header.ptx_info_begin_offset = reader.read_u32::<LE>()?;
        header.ptx_info_each_length = reader.read_u32::<LE>()?;
        header.part1_begin_offset = reader.read_u32::<LE>()?;
        header.part2_begin_offset = reader.read_u32::<LE>()?;
        header.part3_begin_offset = reader.read_u32::<LE>()?;

        // v4+: information_without_manifest_section_size
        // Twinning: Header<4> adds this field after string_manifest_information_section_offset.
        // When manifests are empty, it equals information_section_size.
        if version >= 4 {
            header.information_without_manifest_section_size = reader.read_u32::<LE>()?;
        }

        Ok(Rsb { reader, header })
    }

    pub fn read_file_list(&mut self) -> Result<Vec<FileListInfo>> {
        let raw = read_file_list::<i32, _>(
            &mut self.reader,
            self.header.resource_path_section_offset as u64,
            self.header.resource_path_section_size as u64,
        )?;
        Ok(raw
            .into_iter()
            .map(|(n, p)| FileListInfo {
                name_path: n,
                pool_index: p,
            })
            .collect())
    }

    pub fn read_resources_description(
        &mut self,
        _out_folder: &str,
    ) -> Result<ResourcesDescription> {
        let part1_offset = self.header.part1_begin_offset as u64;
        let part2_offset = self.header.part2_begin_offset as u64;
        let part3_offset = self.header.part3_begin_offset as u64;

        self.reader.seek(SeekFrom::Start(part1_offset))?;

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
        while self.reader.stream_position()? < part2_offset {
            let id_offset_part3 = self.reader.read_u32::<LE>()?;
            let id = read_string_at(&mut self.reader, part3_offset + id_offset_part3 as u64)?;

            let rsg_number = self.reader.read_u32::<LE>()?;

            let check_val = self.reader.read_u32::<LE>()?;
            if check_val != 0x10 {
                // Log warning or ignore? C# throws.
                // println!("Warning: Invalid RSG number check: {:x} at {}", check_val, self.reader.stream_position()? - 4);
            }

            let mut subgroups = HashMap::new();
            let mut temp_rsgs = Vec::new();

            for _ in 0..rsg_number {
                let resolution_ratio = self.reader.read_u32::<LE>()?;
                let mut lang_buf = [0u8; 4];
                self.reader.read_exact(&mut lang_buf)?;
                let language = String::from_utf8_lossy(&lang_buf)
                    .trim_matches('\0')
                    .to_string();

                let rsg_id_offset_part3 = self.reader.read_u32::<LE>()?;
                let rsg_id =
                    read_string_at(&mut self.reader, part3_offset + rsg_id_offset_part3 as u64)?;

                let resources_number = self.reader.read_u32::<LE>()?;

                let mut resources_offsets = Vec::new();
                for _ in 0..resources_number {
                    let info_offset_part2 = self.reader.read_u32::<LE>()?;
                    resources_offsets.push(info_offset_part2);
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
                        for info_offset_part2 in rsg_info.resources_info_list {
                            self.reader
                                .seek(SeekFrom::Start(part2_offset + info_offset_part2 as u64))?;

                            let _check1 = self.reader.read_u32::<LE>()?; // Should be 0
                            let type_val = self.reader.read_u16::<LE>()? as i32;
                            let _check2 = self.reader.read_u16::<LE>()?; // Should be 0x1C

                            let ptx_end = self.reader.read_u32::<LE>()?;
                            let ptx_begin = self.reader.read_u32::<LE>()?;
                            let res_id_offset = self.reader.read_u32::<LE>()?;
                            let path_offset = self.reader.read_u32::<LE>()?;

                            let res_id = read_string_at(
                                &mut self.reader,
                                part3_offset + res_id_offset as u64,
                            )?;
                            let res_path = read_string_at(
                                &mut self.reader,
                                part3_offset + path_offset as u64,
                            )?;

                            let props_num = self.reader.read_u32::<LE>()?;

                            let mut ptx_info = None;
                            // Older writers emitted [position, position) for an absent PTX block.
                            if ptx_end != ptx_begin {
                                let begin = part2_offset + u64::from(ptx_begin);
                                let end = part2_offset + u64::from(ptx_end);
                                if begin != self.reader.stream_position()?
                                    || end < begin + 24
                                    || end > part3_offset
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
                                    part3_offset + parent_offset_rel as u64,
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
                                    part3_offset + key_offset as u64,
                                )?;
                                let val = read_string_at(
                                    &mut self.reader,
                                    part3_offset + val_offset as u64,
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
    pub fn rsg_profile(&mut self, infos: &[RsgInfo]) -> Result<crate::RsgProfile> {
        crate::RsgProfile::detect(&mut self.reader, self.header.version, infos, u64::MAX)
    }

    pub fn extract_packet(&mut self, info: &RsgInfo) -> Result<Vec<u8>> {
        if info.rsg_length == 0 {
            return Ok(Vec::new());
        }

        self.reader.seek(SeekFrom::Start(info.rsg_offset as u64))?;
        let mut buf = vec![0u8; info.rsg_length as usize];
        self.reader.read_exact(&mut buf)?;
        Ok(buf)
    }
}
