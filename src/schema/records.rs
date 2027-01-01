//! Shared layout of the RSG and AutoPool records used by archive and patch writers.
use crate::{Result, RsbError, RsbHeader, RsgHeader, RsgRecord};

pub(crate) const NAME_BYTES: usize = 128;
pub(crate) const RSG_STRIDE: usize = 204;
pub(crate) const POOL_STRIDE: usize = 152;
pub(crate) const COMPOSITE_STRIDE: usize = 1156;

impl RsbHeader {
    /// PvZ2 uses this sentinel to opt out of a global path dictionary.
    pub fn omits_resource_index(&self) -> bool {
        self.resource_path_section_offset == u32::MAX
    }

    /// Validate the bounded prefix used to open an archive without reading payloads.
    /// A host may impose a smaller memory budget or use a buffered stream instead.
    pub fn validated_metadata_len(&self, source_len: u64) -> Result<usize> {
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
                "packet name",
                self.packet_name_index_offset,
                self.packet_name_index_size,
                1,
                1,
            ),
            (
                "composite name",
                self.composite_name_index_offset,
                self.composite_name_index_size,
                1,
                1,
            ),
            (
                "composite",
                self.composite_table_offset,
                self.composite_count,
                self.composite_record_stride,
                132,
            ),
            (
                "AutoPool",
                self.pool_table_offset,
                self.pool_count,
                self.pool_record_stride,
                136,
            ),
            (
                "RSG",
                self.packet_table_offset,
                self.packet_count,
                self.packet_record_stride,
                180,
            ),
            (
                "PTX",
                self.texture_table_offset,
                self.texture_count,
                self.texture_record_stride,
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
        self.packet_record_stride as usize == RSG_STRIDE
            && (self.composite_count == 0
                || self.composite_record_stride as usize == COMPOSITE_STRIDE)
            && self.pool_record_stride as usize == POOL_STRIDE
    }
}

impl RsgRecord {
    /// Resolve an RSG directory ID within this packet's own global range.
    pub fn global_texture_index(&self, local: u32) -> Option<usize> {
        if local >= self.texture_count {
            return None;
        }
        self.first_texture_index
            .checked_add(local)
            .map(|i| i as usize)
    }

    /// Check a single packet independently so a damaged entry need not hide its siblings.
    pub fn packet_range(&self, source_len: u64) -> Result<std::ops::Range<u64>> {
        let start = u64::from(self.rsg_offset);
        let end = start + u64::from(self.rsg_length);
        if (self.rsg_length as usize) < RsgHeader::PARSED_PREFIX_SIZE || end > source_len {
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

impl RsbHeader {
    pub(crate) fn rsg_record_mut<'a>(
        &self,
        metadata: &'a mut [u8],
        index: usize,
    ) -> Result<&'a mut [u8]> {
        record_mut(
            metadata,
            self.packet_table_offset,
            self.packet_record_stride,
            self.packet_count,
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
            self.pool_table_offset,
            self.pool_record_stride,
            self.pool_count,
            index,
            136,
        )
    }

    /// Relocate a copied packet without normalizing its descriptors or pool.
    pub fn update_packet_range(
        &self,
        metadata: &mut [u8],
        index: usize,
        info: &RsgRecord,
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
        info: &RsgRecord,
        packet: &RsgHeader,
        sizing: crate::PoolSizing,
    ) -> Result<()> {
        let record = self.rsg_record_mut(metadata, index)?;
        write_packet_range(record, info);
        let fields = packet.descriptor();
        // Short records end in their two PTX indices and may omit the last size.
        let length = if record.len() >= 184 { 36 } else { 32 };
        fields.write_to(&mut record[140..140 + length]);
        if info.pool_index.0 < self.pool_count {
            let pool = self.pool_record_mut(metadata, info.pool_index.as_usize())?;
            let general_bytes = packet
                .general_offset
                .checked_add(packet.general_decoded_size)
                .ok_or_else(|| RsbError::Other("RSG pool allocation exceeds u32".into()))?;
            for (field, needed) in pool[128..136]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip([general_bytes, packet.texture_decoded_size])
            {
                if sizing == crate::PoolSizing::Exact || u32::from_le_bytes(*field) < needed {
                    *field = needed.to_le_bytes();
                }
            }
        }
        Ok(())
    }
}

fn write_packet_range(record: &mut [u8], info: &RsgRecord) {
    record[128..132].copy_from_slice(&info.rsg_offset.to_le_bytes());
    record[132..136].copy_from_slice(&info.rsg_length.to_le_bytes());
}
