//! Read fixed-width index tables in bounded blocks. Extra bytes in extended
//! records are opaque. Counts and texture indices live at the end of a row.
use super::reader::Rsb;
use crate::schema::records::{COMPOSITE_STRIDE, NAME_BYTES, POOL_STRIDE, RSG_STRIDE};
use crate::{
    AutoPoolInfo, CompositeInfo, CompositePacketInfo, Result, RsbError, RsbPtxInfo, RsgInfo,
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

fn name(row: &[u8]) -> String {
    let bytes = &row[..NAME_BYTES];
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

impl<R: Read + Seek> Rsb<R> {
    pub fn read_rsg_info(&mut self) -> Result<Vec<RsgInfo>> {
        let h = &self.header;
        rows::<RSG_STRIDE, _>(
            &mut self.reader,
            h.rsg_info_begin_offset,
            h.rsg_number,
            h.rsg_info_each_length,
            180,
            8,
            |row| {
                let mut fields = &row[128..];
                let mut textures = &row[row.len() - 8..];
                let end = if row.len() >= 184 { 176 } else { 172 };
                Ok(RsgInfo {
                    name: name(row),
                    rsg_offset: fields.read_u32::<LE>()?,
                    rsg_length: fields.read_u32::<LE>()?,
                    pool_index: fields.read_i32::<LE>()?,
                    packet_head_info: Some(row[140..end].to_vec()),
                    ptx_number: textures.read_u32::<LE>()?,
                    ptx_before_number: textures.read_u32::<LE>()?,
                })
            },
        )
    }

    pub fn read_composite_info(&mut self) -> Result<Vec<CompositeInfo>> {
        let h = &self.header;
        rows::<COMPOSITE_STRIDE, _>(
            &mut self.reader,
            h.composite_info_begin_offset,
            h.composite_number,
            h.composite_info_each_length,
            132,
            4,
            |row| {
                let stored = name(row);
                let simple = stored.strip_suffix("_CompositeShell");
                let end = row.len() - 4;
                let packet_number = (&row[end..]).read_u32::<LE>()?;
                let (slots, _) = row[128..end].as_chunks::<16>();
                if packet_number as usize > slots.len() {
                    return Err(RsbError::Other(
                        "composite has more packets than slots".into(),
                    ));
                }
                let mut packet_info = Vec::with_capacity(packet_number as usize);
                for slot in &slots[..packet_number as usize] {
                    let mut slot = slot.as_slice();
                    let packet_index = slot.read_i32::<LE>()?;
                    let id = slot.read_i32::<LE>()?.to_string();
                    let locale = String::from_utf8_lossy(&slot[..4])
                        .trim_matches('\0')
                        .to_string();
                    packet_info.push(CompositePacketInfo {
                        packet_index,
                        category: [id, locale],
                    });
                }
                Ok(CompositeInfo {
                    name: simple.unwrap_or(&stored).to_string(),
                    is_composite: simple.is_none(),
                    packet_number,
                    packet_info,
                })
            },
        )
    }

    pub fn read_autopool_info(&mut self) -> Result<Vec<AutoPoolInfo>> {
        let h = &self.header;
        rows::<POOL_STRIDE, _>(
            &mut self.reader,
            h.autopool_info_begin_offset,
            h.autopool_number,
            h.autopool_info_each_length,
            136,
            0,
            |row| {
                let mut fields = &row[128..];
                Ok(AutoPoolInfo {
                    name: name(row),
                    part0_size: fields.read_u32::<LE>()?,
                    part1_size: fields.read_u32::<LE>()?,
                })
            },
        )
    }

    pub fn read_ptx_info(&mut self) -> Result<Vec<RsbPtxInfo>> {
        let h = &self.header;
        let stride = h.ptx_info_each_length;
        if h.ptx_number != 0 && !matches!(stride, 16 | 20 | 24) {
            return Err(RsbError::Other(format!(
                "unsupported PTX record length {stride}"
            )));
        }
        let mut index = 0;
        rows::<24, _>(
            &mut self.reader,
            h.ptx_info_begin_offset,
            h.ptx_number,
            stride,
            16,
            0,
            |mut fields| {
                let ptx_index = index;
                index += 1;
                Ok(RsbPtxInfo {
                    ptx_index,
                    width: fields.read_i32::<LE>()?,
                    height: fields.read_i32::<LE>()?,
                    pitch: fields.read_i32::<LE>()?,
                    format: fields.read_i32::<LE>()?,
                    alpha_size: (stride >= 20)
                        .then(|| fields.read_i32::<LE>())
                        .transpose()?,
                    alpha_format: (stride == 24)
                        .then(|| fields.read_i32::<LE>())
                        .transpose()?,
                })
            },
        )
    }
}
