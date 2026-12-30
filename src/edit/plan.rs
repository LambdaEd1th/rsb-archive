use super::{RsbPlanEdit, index::Index, metadata::Metadata, validate};
use crate::{RSG_DATA_ALIGNMENT, Result, Rsb, RsbError, io::fixed_name};
use serde::{Deserialize, Serialize};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

/// An unchanged source range or an already encoded packet identified by its slot.
/// The length excludes any extra alignment padding supplied by the plan.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum RsbPacketSource {
    Original { offset: u64, length: usize },
    Packed { slot: usize, length: usize },
}

impl RsbPacketSource {
    pub fn length(self) -> usize {
        match self {
            Self::Original { length, .. } | Self::Packed { length, .. } => length,
        }
    }
    pub fn padding(self) -> usize {
        (RSG_DATA_ALIGNMENT - self.length() % RSG_DATA_ALIGNMENT) % RSG_DATA_ALIGNMENT
    }
}

/// A validated scatter/gather layout for both native writers and browser Blobs.
#[derive(Debug)]
pub struct RsbSavePlan {
    pub metadata: Vec<u8>,
    pub packets: Vec<RsbPacketSource>,
    pub byte_len: u64,
}

fn invalid(msg: &str) -> RsbError {
    RsbError::Other(msg.into())
}

impl RsbSavePlan {
    /// Plan the output using only the metadata and descriptions of changed RSGs.
    /// `source_len` bounds unchanged ranges even when the manifest was already edited.
    pub fn build(metadata: Vec<u8>, source_len: u64, edit: &RsbPlanEdit) -> Result<Self> {
        let mut archive = Rsb::open(Cursor::new(metadata.as_slice()))?;
        archive.header.metadata_length(metadata.len() as u64)?;
        let infos = archive.read_rsg_info()?;
        let header = archive.header;
        Self::from_index(metadata, source_len, edit, &header, &infos)
    }

    pub(super) fn from_index(
        metadata: Vec<u8>,
        source_len: u64,
        edit: &RsbPlanEdit,
        header: &crate::RsbHeader,
        infos: &[crate::RsgInfo],
    ) -> Result<Self> {
        let changes = validate::changes(header, infos, edit)?;
        let index = Index::build(infos, edit, &changes)?;
        let Metadata {
            mut bytes, header, ..
        } = Metadata::build(metadata, infos, &index, &changes, edit)?;
        let mut pos = bytes.len() as u64;
        let mut packets = Vec::with_capacity(index.rows.len());
        for (i, row) in index.rows.into_iter().enumerate() {
            let mut info = row.info;
            let source = if let Some(payload) = row.payload {
                RsbPacketSource::Packed {
                    slot: payload.slot,
                    length: payload.length,
                }
            } else {
                let offset = info.packet_range(source_len)?.start;
                RsbPacketSource::Original {
                    offset,
                    length: info.rsg_length as usize,
                }
            };
            let length = (source.length() as u64) + (source.padding() as u64);
            let end = pos
                .checked_add(length)
                .filter(|&e| e <= u64::from(u32::MAX))
                .ok_or_else(|| invalid("rebuilt RSB exceeds the 4 GiB limit"))?;
            info.rsg_offset = pos as u32;
            info.rsg_length = length as u32;
            let renamed = row.old.is_none_or(|old| info.name != infos[old].name);
            let record = header.rsg_record_mut(&mut bytes, i)?;
            if renamed {
                fixed_name(&mut record[..128], &info.name)?;
            }
            record[128..132].copy_from_slice(&info.rsg_offset.to_le_bytes());
            record[132..136].copy_from_slice(&info.rsg_length.to_le_bytes());
            if changes.structural {
                record[136..140].copy_from_slice(&info.pool_index.to_le_bytes());
                record[196..200].copy_from_slice(&info.ptx_number.to_le_bytes());
                record[200..204].copy_from_slice(&info.ptx_before_number.to_le_bytes());
            }
            if renamed
                && let Ok(pool) = u32::try_from(info.pool_index)
                && pool < header.autopool_number
            {
                let record = header.pool_record_mut(&mut bytes, pool as usize)?;
                fixed_name(&mut record[..128], &format!("{}_AutoPool", info.name))?;
            }
            if let Some(payload) = row.payload {
                header.update_packet_metadata(&mut bytes, i, &info, &payload.header)?;
            }
            pos = end;
            packets.push(source);
        }
        Ok(Self {
            metadata: bytes,
            packets,
            byte_len: pos,
        })
    }

    /// Stream the plan with bounded memory. The output should be a separate
    /// destination until all input ranges have been consumed and verified.
    pub fn write_to<R: Read + Seek + ?Sized>(
        &self,
        mut original: &mut R,
        packed: &[impl AsRef<[u8]>],
        output: &mut impl Write,
    ) -> Result<()> {
        output.write_all(&self.metadata)?;
        let padding = [0; RSG_DATA_ALIGNMENT];
        for &source in &self.packets {
            match source {
                RsbPacketSource::Original { offset, length } => {
                    original.seek(SeekFrom::Start(offset))?;
                    let mut limited = (&mut original).take(length as u64);
                    if io::copy(&mut limited, output)? != length as u64 {
                        return Err(invalid("source RSG was truncated during save"));
                    }
                }
                RsbPacketSource::Packed { slot, length } => {
                    let payload = packed
                        .get(slot)
                        .map(AsRef::as_ref)
                        .filter(|data| data.len() == length)
                        .ok_or_else(|| invalid("missing or resized prepared RSG"))?;
                    output.write_all(payload)?;
                }
            }
            output.write_all(&padding[..source.padding()])?;
        }
        Ok(())
    }
}
