use crate::error::{Result, RsbError};
use crate::schema::records::{COMPOSITE_STRIDE, NAME_BYTES, POOL_STRIDE, RSG_STRIDE};
use crate::schema::types::*;
use byteorder::{LE, WriteBytesExt};
use std::collections::HashMap;
use std::io::{Seek, Write};

pub struct RsbWriter<W: Write + Seek> {
    pub writer: W,
}

impl<W: Write + Seek> RsbWriter<W> {
    pub fn new(writer: W) -> Self {
        Self { writer }
    }

    pub fn write_header(&mut self, header: &RsbHeader) -> Result<()> {
        if header.magic != RSB_MAGIC {
            let found = header.magic.to_be_bytes();
            return Err(RsbError::InvalidMagic(
                "rsb1".to_string(),
                String::from_utf8_lossy(&found).to_string(),
            ));
        }
        self.writer.write_u32::<LE>(header.magic)?;
        self.writer.write_u32::<LE>(header.version)?;
        self.writer.write_u32::<LE>(0)?; // Padding/reserved at 0x8? Sen reads 0
        self.writer
            .write_u32::<LE>(header.information_section_size)?;

        self.writer
            .write_u32::<LE>(header.resource_path_section_size)?;
        self.writer
            .write_u32::<LE>(header.resource_path_section_offset)?;

        // Bytes 0x18-0x1F: constant zero padding (Twinning: unknown_5, unknown_6)
        self.writer.write_u64::<LE>(0)?;

        self.writer.write_u32::<LE>(header.rsg_list_length)?;
        self.writer.write_u32::<LE>(header.rsg_list_begin_offset)?;
        self.writer.write_u32::<LE>(header.rsg_number)?;
        self.writer.write_u32::<LE>(header.rsg_info_begin_offset)?;
        self.writer.write_u32::<LE>(header.rsg_info_each_length)?;

        self.writer.write_u32::<LE>(header.composite_number)?;
        self.writer
            .write_u32::<LE>(header.composite_info_begin_offset)?;
        self.writer
            .write_u32::<LE>(header.composite_info_each_length)?;
        self.writer.write_u32::<LE>(header.composite_list_length)?;
        self.writer
            .write_u32::<LE>(header.composite_list_begin_offset)?;

        self.writer.write_u32::<LE>(header.autopool_number)?;
        self.writer
            .write_u32::<LE>(header.autopool_info_begin_offset)?;
        self.writer
            .write_u32::<LE>(header.autopool_info_each_length)?;

        self.writer.write_u32::<LE>(header.ptx_number)?;
        self.writer.write_u32::<LE>(header.ptx_info_begin_offset)?;
        self.writer.write_u32::<LE>(header.ptx_info_each_length)?;

        self.writer.write_u32::<LE>(header.part1_begin_offset)?;
        self.writer.write_u32::<LE>(header.part2_begin_offset)?;
        self.writer.write_u32::<LE>(header.part3_begin_offset)?;

        // v4+: information_without_manifest_section_size (Twinning)
        if header.version >= 4 {
            self.writer
                .write_u32::<LE>(header.information_without_manifest_section_size)?;
        }

        Ok(())
    }

    pub fn write_resources_description(
        &mut self,
        desc: &ResourcesDescription,
        header: &mut RsbHeader,
    ) -> Result<()> {
        // We need to generate Part 1, Part 2, Part 3.
        // Part 3 is the string pool. Part 1 and 2 reference it.
        // We'll write to temporary buffers first, then combine.

        let mut part1_buf = Vec::new();
        let mut part2_buf = Vec::new();
        let mut part3_buf = Vec::new();

        // Initialize string pool with empty string at offset 0
        let mut string_pool: HashMap<String, u32> = HashMap::new();

        // Helper to add string to pool and return offset
        let mut add_string = |s: &str| -> std::io::Result<u32> {
            if let Some(&off) = string_pool.get(s) {
                Ok(off)
            } else {
                let off = part3_buf.len() as u32;
                string_pool.insert(s.to_string(), off);
                part3_buf.write_all(s.as_bytes())?;
                part3_buf.write_u8(0)?;
                Ok(off)
            }
        };

        // Initialize with empty string
        add_string("")?;

        // Sort keys for deterministic output (Sen does foreach on Keys, which is undefined order in C#,
        // usually definition order or hash order. To be safe/stable, we sort).
        // Sen source uses `resourcesDescription.groups.Keys` which comes from Dictionary.
        // We should sort.

        let mut group_keys: Vec<&String> = desc.groups.keys().collect();
        group_keys.sort();

        for g_key in group_keys {
            let id_offset_part3 = add_string(g_key)?;
            part1_buf.write_u32::<LE>(id_offset_part3)?;

            let group = &desc.groups[g_key];
            let mut subgroup_keys: Vec<&String> = group.subgroups.keys().collect();
            subgroup_keys.sort();

            part1_buf.write_u32::<LE>(subgroup_keys.len() as u32)?; // rsgNumber
            part1_buf.write_u32::<LE>(0x10)?; // checkVal

            for sub_key in subgroup_keys {
                let sub = &group.subgroups[sub_key];

                // Resolution ratio i32
                let res_val = sub.res.parse::<i32>().unwrap_or(0);
                part1_buf.write_i32::<LE>(res_val)?;

                // Language 4 chars
                let mut lang_bytes = sub.language.as_bytes().to_vec();
                if lang_bytes.is_empty() {
                    part1_buf.write_u32::<LE>(0)?;
                } else {
                    lang_bytes.resize(4, 0x20); // Pad with spaces if needed? Sen: "language + '    '".Substring(0,4)
                    // Sen: if empty write 0, else write 4 chars.
                    // The logic `(language + "    ")[..4]` implies space padding.
                    part1_buf.write_all(&lang_bytes[..4])?;
                }

                let rsg_id_offset = add_string(sub_key)?;
                part1_buf.write_u32::<LE>(rsg_id_offset)?;

                let mut res_keys: Vec<&String> = sub.resources.keys().collect();
                res_keys.sort();

                part1_buf.write_u32::<LE>(res_keys.len() as u32)?; // resourcesNumber

                for res_key in res_keys {
                    let resource = &sub.resources[res_key];

                    let info_offset_part2 = part2_buf.len() as u32;
                    part1_buf.write_u32::<LE>(info_offset_part2)?;

                    // Write Part 2 Entry
                    part2_buf.write_u32::<LE>(0)?; // Check 0
                    part2_buf.write_u16::<LE>(resource.res_type as u16)?;
                    part2_buf.write_u16::<LE>(0x1C)?; // Check 0x1C

                    // Placeholders for PTX offsets (written later)
                    let ptx_offsets_pos = part2_buf.len();
                    part2_buf.write_u32::<LE>(0)?; // End
                    part2_buf.write_u32::<LE>(0)?; // Begin

                    let res_id_off = add_string(res_key)?;
                    let path_off = add_string(&resource.path)?;

                    part2_buf.write_u32::<LE>(res_id_off)?;
                    part2_buf.write_u32::<LE>(path_off)?;

                    part2_buf.write_u32::<LE>(resource.properties.len() as u32)?;

                    // Write PTX optional info
                    if resource.res_type == 0
                        && let Some(ptx) = &resource.ptx_info
                    {
                        let ptx_begin = part2_buf.len() as u32;
                        part2_buf.write_u16::<LE>(ptx.imagetype.parse().unwrap_or(0))?;
                        part2_buf.write_u16::<LE>(ptx.aflags.parse().unwrap_or(0))?;
                        part2_buf.write_u16::<LE>(ptx.x.parse().unwrap_or(0))?;
                        part2_buf.write_u16::<LE>(ptx.y.parse().unwrap_or(0))?;
                        part2_buf.write_u16::<LE>(ptx.ax.parse().unwrap_or(0))?;
                        part2_buf.write_u16::<LE>(ptx.ay.parse().unwrap_or(0))?;
                        part2_buf.write_u16::<LE>(ptx.aw.parse().unwrap_or(0))?;
                        part2_buf.write_u16::<LE>(ptx.ah.parse().unwrap_or(0))?;
                        part2_buf.write_u16::<LE>(ptx.rows.parse().unwrap_or(1))?;
                        part2_buf.write_u16::<LE>(ptx.cols.parse().unwrap_or(1))?;
                        let parent_off = add_string(&ptx.parent)?;
                        part2_buf.write_u32::<LE>(parent_off)?;
                        let ptx_end = part2_buf.len() as u32;

                        // Go back and fill offsets
                        // Write to vec by index
                        // ptx_offsets_pos is index of End
                        // ptx_offsets_pos + 4 is index of Begin
                        let mut slice = &mut part2_buf[ptx_offsets_pos..ptx_offsets_pos + 8];
                        slice.write_u32::<LE>(ptx_end)?;
                        slice.write_u32::<LE>(ptx_begin)?;
                    }

                    // Write Properties
                    let mut prop_keys: Vec<&String> = resource.properties.keys().collect();
                    prop_keys.sort();

                    for p_key in prop_keys {
                        let val = &resource.properties[p_key];
                        let k_off = add_string(p_key)?;
                        let v_off = add_string(val)?;

                        part2_buf.write_u32::<LE>(k_off)?;
                        part2_buf.write_u32::<LE>(0)?; // padding/check? Sen reads 0 check here
                        part2_buf.write_u32::<LE>(v_off)?;
                    }
                }
            }
        }

        // Write buffers to writer and update header
        // Align writer to verify?

        header.part1_begin_offset = self.offset()?;
        self.writer.write_all(&part1_buf)?;

        header.part2_begin_offset = self.offset()?;
        self.writer.write_all(&part2_buf)?;

        header.part3_begin_offset = self.offset()?;
        self.writer.write_all(&part3_buf)?;

        Ok(())
    }

    pub fn write_file_list(&mut self, file_list: &[FileListInfo]) -> Result<(u32, u32)> {
        let start_offset = self.offset()?;

        crate::schema::file_list::write_entries(
            &mut self.writer,
            file_list
                .iter()
                .map(|info| (info.name_path.as_str(), &info.pool_index)),
        )?;
        let end_offset = self.offset()?;
        Ok((start_offset, end_offset - start_offset))
    }

    pub fn write_composite_info(&mut self, composites: &[CompositeInfo]) -> Result<(u32, u32)> {
        let start = self.offset()?;
        for group in composites {
            if group.packet_info.len() > 64 {
                return Err(RsbError::Other("composite group exceeds 64 packets".into()));
            }
            let mut record = [0; COMPOSITE_STRIDE];
            let name = group.storage_name();
            super::fixed_name(&mut record[..NAME_BYTES], &name)?;
            for (packet, entry) in group
                .packet_info
                .iter()
                .zip(record[128..1152].as_chunks_mut::<16>().0.iter_mut())
            {
                entry[..4].copy_from_slice(&packet.packet_index.to_le_bytes());
                let category = packet.category[0].parse::<i32>().unwrap_or_default();
                entry[4..8].copy_from_slice(&category.to_le_bytes());
                let language = packet.category[1].as_bytes();
                if language.len() > 4 {
                    return Err(RsbError::Other("RSG locale exceeds four bytes".into()));
                }
                entry[8..8 + language.len()].copy_from_slice(language);
            }
            record[1152..].copy_from_slice(&(group.packet_info.len() as u32).to_le_bytes());
            self.writer.write_all(&record)?;
        }
        Ok((start, COMPOSITE_STRIDE as u32))
    }

    pub fn write_autopool_info(&mut self, pools: &[AutoPoolInfo]) -> Result<(u32, u32)> {
        let start = self.offset()?;
        for pool in pools {
            let mut record = [0; POOL_STRIDE];
            super::fixed_name(&mut record[..NAME_BYTES], &pool.name)?;
            record[128..132].copy_from_slice(&pool.part0_size.to_le_bytes());
            record[132..136].copy_from_slice(&pool.part1_size.to_le_bytes());
            record[136..140].copy_from_slice(&1u32.to_le_bytes());
            self.writer.write_all(&record)?;
        }
        Ok((start, POOL_STRIDE as u32))
    }

    pub fn write_rsg_info(
        &mut self,
        infos: &[RsgInfo],
        ptx_counts: &[(u32, u32)],
    ) -> Result<(u32, u32)> {
        let start = self.offset()?;
        if infos.len() != ptx_counts.len() {
            return Err(RsbError::Other("each RSG needs a PTX range".into()));
        }
        for (info, &(count, first)) in infos.iter().zip(ptx_counts) {
            let mut record = [0; RSG_STRIDE];
            super::fixed_name(&mut record[..NAME_BYTES], &info.name)?;
            record[128..132].copy_from_slice(&info.rsg_offset.to_le_bytes());
            record[132..136].copy_from_slice(&info.rsg_length.to_le_bytes());
            record[136..140].copy_from_slice(&info.pool_index.to_le_bytes());
            if let Some(fields) = &info.packet_head_info {
                let len = fields.len().min(36);
                record[140..140 + len].copy_from_slice(&fields[..len]);
                // The mirrored size replaces a reserved word in raw RSG headers.
                if len >= 20 {
                    record.copy_within(156..160, 160);
                }
            }
            record[196..200].copy_from_slice(&count.to_le_bytes());
            record[200..204].copy_from_slice(&first.to_le_bytes());
            self.writer.write_all(&record)?;
        }
        Ok((start, RSG_STRIDE as u32))
    }

    pub fn write_ptx_info(&mut self, ptx_infos: &[RsbPtxInfo], each_len: u32) -> Result<u32> {
        let start_offset = self.offset()?;

        if !ptx_infos.is_empty() && !matches!(each_len, 16 | 20 | 24) {
            return Err(RsbError::Other(format!(
                "unsupported PTX record length {each_len}"
            )));
        }
        for info in ptx_infos {
            self.writer.write_i32::<LE>(info.width)?;
            self.writer.write_i32::<LE>(info.height)?;
            self.writer.write_i32::<LE>(info.pitch)?;
            self.writer.write_i32::<LE>(info.format)?;

            if each_len >= 0x14 {
                self.writer.write_i32::<LE>(info.alpha_size.unwrap_or(0))?;
            }
            if each_len >= 0x18 {
                self.writer
                    .write_i32::<LE>(info.alpha_format.unwrap_or(0))?;
            }
        }

        Ok(start_offset)
    }

    fn offset(&mut self) -> Result<u32> {
        u32::try_from(self.writer.stream_position()?)
            .map_err(|_| RsbError::Other("RSB offset exceeds u32".into()))
    }
}
