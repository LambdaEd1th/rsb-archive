//! Read fixed-width index tables in bounded blocks. Extra bytes in extended
//! records are opaque. PvZ2 reads fixed offsets even when a stride is larger.
use super::reader::Rsb;
use crate::schema::records::{COMPOSITE_STRIDE, POOL_STRIDE, RSG_STRIDE};
use crate::{
    AutoPoolInfo, CompositeInfo, CompositeMember, PacketDescriptor, PacketIndex, PoolIndex, Result,
    RsbError, RsbPtxInfo, RsgRecord, TableLayout,
};
use byteorder::{LE, ReadBytesExt};
use std::io::{BufReader, Read, Seek, SeekFrom};

fn rows<const WIDTH: usize, T>(
    reader: &mut (impl Read + Seek),
    offset: u32,
    count: u32,
    stride: u32,
    minimum: usize,
    tail: usize,
    mut decode: impl FnMut(&[u8]) -> Result<T>,
) -> Result<Vec<T>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let width = stride as usize;
    if width < minimum {
        return Err(RsbError::Other(format!(
            "invalid RSB table stride {width}, expected at least {minimum}"
        )));
    }
    reader.seek(SeekFrom::Start(offset.into()))?;
    let len = u64::from(count) * u64::from(stride);
    let mut input = BufReader::with_capacity(len.min(64 * 1024) as usize, reader.take(len));
    let mut result = Vec::new();
    let mut buffer = [0; WIDTH];
    let row = &mut buffer[..width.min(WIDTH)];
    for _ in 0..count {
        if width == row.len() {
            input.read_exact(row)?;
        } else {
            let split = row.len() - tail;
            input.read_exact(&mut row[..split])?;
            let skip = (width - row.len()) as u64;
            if std::io::copy(&mut input.by_ref().take(skip), &mut std::io::sink())? != skip {
                return Err(RsbError::Other("truncated RSB table extension".into()));
            }
            input.read_exact(&mut row[split..])?;
        }
        result.push(decode(row)?);
    }
    Ok(result)
}

use super::record_name as name;

impl<R: Read + Seek> Rsb<R> {
    pub fn read_rsg_info(&mut self) -> Result<Vec<RsgRecord>> {
        self.read_rsg_info_with_layout(TableLayout::FixedOffsets)
    }

    pub fn read_rsg_info_with_layout(&mut self, layout: TableLayout) -> Result<Vec<RsgRecord>> {
        let h = &self.header;
        rows::<RSG_STRIDE, _>(
            &mut self.reader,
            h.packet_table_offset,
            h.packet_count,
            h.packet_record_stride,
            180,
            if layout == TableLayout::EndRelative {
                8
            } else {
                0
            },
            |row| {
                let mut fields = &row[128..];
                let mut textures = &row[row.len() - 8..];
                let end = if row.len() >= 184 { 176 } else { 172 };
                Ok(RsgRecord {
                    name: name(row),
                    rsg_offset: fields.read_u32::<LE>()?,
                    rsg_length: fields.read_u32::<LE>()?,
                    pool_index: PoolIndex(fields.read_u32::<LE>()?),
                    packet_descriptor: Some(PacketDescriptor::parse(&row[140..end])),
                    texture_count: textures.read_u32::<LE>()?,
                    first_texture_index: textures.read_u32::<LE>()?,
                })
            },
        )
    }

    pub fn read_composite_info(&mut self) -> Result<Vec<CompositeInfo>> {
        self.read_composite_info_with_layout(TableLayout::FixedOffsets)
    }

    pub fn read_composite_info_with_layout(
        &mut self,
        layout: TableLayout,
    ) -> Result<Vec<CompositeInfo>> {
        let h = &self.header;
        rows::<COMPOSITE_STRIDE, _>(
            &mut self.reader,
            h.composite_table_offset,
            h.composite_count,
            h.composite_record_stride,
            132,
            if layout == TableLayout::EndRelative {
                4
            } else {
                0
            },
            |row| {
                let stored = name(row);
                let simple = stored.strip_suffix("_CompositeShell");
                let end = row.len() - 4;
                let member_count = (&row[end..]).read_u32::<LE>()?;
                let (slots, _) = row[128..end].as_chunks::<16>();
                if member_count as usize > slots.len() {
                    return Err(RsbError::Other(
                        "composite has more packets than slots".into(),
                    ));
                }
                let mut members = Vec::with_capacity(member_count as usize);
                for slot in &slots[..member_count as usize] {
                    let mut slot = slot.as_slice();
                    members.push(CompositeMember {
                        packet_index: PacketIndex(slot.read_u32::<LE>()?),
                        resolution_filter: slot.read_u32::<LE>()?,
                        secondary_filter_raw: slot.read_u32::<LE>()?.to_le_bytes(),
                        extra_word: slot.read_u32::<LE>()?,
                    });
                }
                Ok(CompositeInfo {
                    name: simple.unwrap_or(&stored).to_string(),
                    is_composite: simple.is_none(),
                    members,
                })
            },
        )
    }

    pub fn read_autopool_info(&mut self) -> Result<Vec<AutoPoolInfo>> {
        let h = &self.header;
        rows::<POOL_STRIDE, _>(
            &mut self.reader,
            h.pool_table_offset,
            h.pool_count,
            h.pool_record_stride,
            136,
            0,
            |row| {
                let mut fields = &row[128..];
                let general_slot_bytes = fields.read_u32::<LE>()?;
                let texture_slot_bytes = fields.read_u32::<LE>()?;
                let slot_count = if fields.len() >= 4 {
                    fields.read_u32::<LE>()?
                } else {
                    1
                };
                let mut extra_words = [0; 3];
                for word in extra_words.iter_mut().take(fields.len() / 4) {
                    *word = fields.read_u32::<LE>()?;
                }
                Ok(AutoPoolInfo {
                    name: name(row),
                    general_slot_bytes,
                    texture_slot_bytes,
                    slot_count,
                    extra_words,
                })
            },
        )
    }

    pub fn read_ptx_info(&mut self) -> Result<Vec<RsbPtxInfo>> {
        let h = &self.header;
        let stride = h.texture_record_stride;
        if h.texture_count != 0 && !matches!(stride, 16 | 20 | 24) {
            return Err(RsbError::Other(format!(
                "unsupported PTX record length {stride}"
            )));
        }
        let mut index = 0;
        rows::<24, _>(
            &mut self.reader,
            h.texture_table_offset,
            h.texture_count,
            stride,
            16,
            0,
            |mut fields| {
                let global_texture_index = index;
                index += 1;
                Ok(RsbPtxInfo {
                    global_texture_index,
                    width: fields.read_i32::<LE>()?,
                    height: fields.read_i32::<LE>()?,
                    pitch: fields.read_i32::<LE>()?,
                    format: fields.read_i32::<LE>()?,
                    extra_word_10: (stride >= 20)
                        .then(|| fields.read_i32::<LE>())
                        .transpose()?,
                    extra_word_14: (stride == 24)
                        .then(|| fields.read_i32::<LE>())
                        .transpose()?,
                })
            },
        )
    }
}
