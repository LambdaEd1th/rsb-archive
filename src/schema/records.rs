//! Shared layout of the RSG and AutoPool records used by archive and patch writers.
use crate::{Result, RsbError, RsbHeader, RsgHeader, RsgInfo};

pub(crate) const NAME_BYTES: usize = 128;
pub(crate) const RSG_STRIDE: usize = 204;
pub(crate) const POOL_STRIDE: usize = 152;
pub(crate) const COMPOSITE_STRIDE: usize = 1156;

impl RsbHeader {
    /// Validate the bounded prefix used to open an archive without reading payloads.
    /// A host may impose a smaller memory budget or use a buffered stream instead.
    pub fn metadata_length(&self, source_len: u64) -> Result<usize> {
        let len = u64::from(self.information_section_size);
        let prefix = if self.version >= 4 { 112 } else { 108 };
        if len < prefix || len > source_len {
            return Err(RsbError::Other("invalid RSB metadata length".into()));
        }
        for (name, offset, count, stride, minimum) in [
            (
                "resource path",
                self.resource_path_section_offset,
                self.resource_path_section_size,
                1,
                1,
            ),
            (
                "RSG",
                self.rsg_info_begin_offset,
                self.rsg_number,
                self.rsg_info_each_length,
                180,
            ),
            (
                "PTX",
                self.ptx_info_begin_offset,
                self.ptx_number,
                self.ptx_info_each_length,
                16,
            ),
        ] {
            let start = u64::from(offset);
            let end = start + u64::from(count) * u64::from(stride);
            if count != 0 && (stride < minimum || start < prefix || end > len) {
                return Err(RsbError::Other(format!(
                    "invalid RSB {name} table range or stride"
                )));
            }
        }
        Ok(len as usize)
    }

    /// Layouts in which packet and texture counts can be changed losslessly.
    pub fn supports_structural_edits(&self) -> bool {
        self.rsg_info_each_length as usize == RSG_STRIDE
            && (self.composite_number == 0
                || self.composite_info_each_length as usize == COMPOSITE_STRIDE)
            && self.autopool_info_each_length as usize == POOL_STRIDE
    }
}

impl RsgInfo {
    /// Check a single packet independently so a damaged entry need not hide its siblings.
    pub fn packet_range(&self, source_len: u64) -> Result<std::ops::Range<u64>> {
        let start = u64::from(self.rsg_offset);
        let end = start + u64::from(self.rsg_length);
        if (self.rsg_length as usize) < RsgHeader::SIZE || end > source_len {
            return Err(RsbError::Other(format!(
                "RSG {} lies outside the source archive",
                self.name
            )));
        }
        Ok(start..end)
    }
}

fn record_mut(
    bytes: &mut [u8],
    offset: u32,
    stride: u32,
    count: u32,
    index: usize,
    minimum: usize,
) -> Result<&mut [u8]> {
    if index >= count as usize || (stride as usize) < minimum {
        return Err(RsbError::Other("invalid RSB record index or stride".into()));
    }
    index
        .checked_mul(stride as usize)
        .and_then(|pos| pos.checked_add(offset as usize))
        .and_then(|pos| bytes.get_mut(pos..))
        .and_then(|tail| tail.get_mut(..stride as usize))
        .ok_or_else(|| RsbError::Other("RSB record exceeds the metadata region".into()))
}

impl RsgHeader {
    /// Fields mirrored in a standard 204-byte RSG record, starting at byte 140.
    /// The RSG's reserved word at 36 is a second Part 0 size in the RSB.
    pub fn descriptor_fields(&self) -> [u8; 36] {
        let mut data = [0; 36];
        let fields = [
            self.flags,
            self.file_offset,
            self.part0_offset,
            self.part0_zlib,
            self.part0_size,
            self.part0_size,
            self.part1_offset,
            self.part1_zlib,
            self.part1_size,
        ];
        for (word, value) in data.as_chunks_mut::<4>().0.iter_mut().zip(fields) {
            word.copy_from_slice(&value.to_le_bytes());
        }
        data
    }
}

impl RsbHeader {
    pub(crate) fn rsg_record_mut<'a>(
        &self,
        metadata: &'a mut [u8],
        index: usize,
    ) -> Result<&'a mut [u8]> {
        record_mut(
            metadata,
            self.rsg_info_begin_offset,
            self.rsg_info_each_length,
            self.rsg_number,
            index,
            180,
        )
    }

    pub(crate) fn pool_record_mut<'a>(
        &self,
        metadata: &'a mut [u8],
        index: usize,
    ) -> Result<&'a mut [u8]> {
        record_mut(
            metadata,
            self.autopool_info_begin_offset,
            self.autopool_info_each_length,
            self.autopool_number,
            index,
            136,
        )
    }

    /// Relocate a copied packet without normalizing its descriptors or pool.
    pub fn update_packet_range(
        &self,
        metadata: &mut [u8],
        index: usize,
        info: &RsgInfo,
    ) -> Result<()> {
        write_packet_range(self.rsg_record_mut(metadata, index)?, info);
        Ok(())
    }

    /// Update a re-encoded packet's location, mirrored sizes and pool allocation.
    /// Other fields, including pool flags and texture indices, retain their original values.
    pub fn update_packet_metadata(
        &self,
        metadata: &mut [u8],
        index: usize,
        info: &RsgInfo,
        packet: &RsgHeader,
    ) -> Result<()> {
        let record = self.rsg_record_mut(metadata, index)?;
        write_packet_range(record, info);
        let fields = packet.descriptor_fields();
        // Short records end in their two PTX indices and may omit the last size.
        let length = if record.len() >= 184 { 36 } else { 32 };
        record[140..140 + length].copy_from_slice(&fields[..length]);
        if let Ok(pool_index) = u32::try_from(info.pool_index)
            && pool_index < self.autopool_number
        {
            let pool = self.pool_record_mut(metadata, pool_index as usize)?;
            let part0_end = packet
                .part0_offset
                .checked_add(packet.part0_size)
                .ok_or_else(|| RsbError::Other("RSG pool allocation exceeds u32".into()))?;
            pool[128..132].copy_from_slice(&part0_end.to_le_bytes());
            pool[132..136].copy_from_slice(&packet.part1_size.to_le_bytes());
        }
        Ok(())
    }
}

fn write_packet_range(record: &mut [u8], info: &RsgInfo) {
    record[128..132].copy_from_slice(&info.rsg_offset.to_le_bytes());
    record[132..136].copy_from_slice(&info.rsg_length.to_le_bytes());
}
