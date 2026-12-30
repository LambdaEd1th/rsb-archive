//! Table placement and the boundary between indexes and the optional manifest.
use crate::{ResourcesDescription, Result, RsbError, RsbHeader, RsbWriter};
use std::io::Cursor;

pub(super) fn size(len: usize) -> Result<u32> {
    u32::try_from(len).map_err(|_| RsbError::Other("RSB metadata exceeds u32".into()))
}

impl RsbHeader {
    fn prefix(&self) -> usize {
        if self.version >= 4 { 112 } else { 108 }
    }

    /// In physical order for standard bundles. Sparse or differently ordered
    /// layouts can still be edited without moving their opaque regions.
    fn tables(&mut self) -> [(&mut u32, u64); 7] {
        let bytes = |count: u32, stride: u32| u64::from(count) * u64::from(stride);
        [
            (
                &mut self.resource_path_section_offset,
                u64::from(self.resource_path_section_size),
            ),
            (
                &mut self.rsg_list_begin_offset,
                u64::from(self.rsg_list_length),
            ),
            (
                &mut self.composite_info_begin_offset,
                bytes(self.composite_number, self.composite_info_each_length),
            ),
            (
                &mut self.composite_list_begin_offset,
                u64::from(self.composite_list_length),
            ),
            (
                &mut self.rsg_info_begin_offset,
                bytes(self.rsg_number, self.rsg_info_each_length),
            ),
            (
                &mut self.autopool_info_begin_offset,
                bytes(self.autopool_number, self.autopool_info_each_length),
            ),
            (
                &mut self.ptx_info_begin_offset,
                bytes(self.ptx_number, self.ptx_info_each_length),
            ),
        ]
    }

    /// Older editors sometimes appended tables after the string pool. In that
    /// case keep the entire old prefix instead of cutting through a live index.
    pub(super) fn manifest_boundary(&self, metadata: &[u8]) -> Result<usize> {
        let length = self.metadata_length(metadata.len() as u64)?;
        let mut boundary = length;
        if self.part1_begin_offset != 0 {
            let start = self.part1_begin_offset as usize;
            if start < self.prefix()
                || self.part1_begin_offset > self.part2_begin_offset
                || self.part2_begin_offset > self.part3_begin_offset
                || self.part3_begin_offset as usize > length
            {
                return Err(RsbError::Other("invalid RSB manifest boundaries".into()));
            }
            boundary = start;
        }
        let mut tables = self.clone();
        let mut occupied = Vec::new();
        for (offset, len) in tables.tables() {
            if len == 0 {
                continue;
            }
            let start = u64::from(*offset);
            let end = start + len;
            if start < self.prefix() as u64
                || end > length as u64
                || occupied.iter().any(|&(a, b)| a < end && start < b)
            {
                return Err(RsbError::Other(
                    "invalid or overlapping RSB metadata tables".into(),
                ));
            }
            occupied.push((start, end));
            if end > boundary as u64 {
                boundary = length;
            }
        }
        Ok(boundary)
    }

    /// Only replace a dense run of known tables followed by zero padding.
    /// This lets small additions consume existing alignment space.
    pub(super) fn compact_tables(
        &mut self,
        original: &Self,
        bytes: &mut Vec<u8>,
        boundary: usize,
    ) -> Result<()> {
        let mut pos = self.prefix();
        let mut old = original.clone();
        let mut changed = false;
        for ((offset, len), (_, new_len)) in old.tables().into_iter().zip(self.tables()) {
            if len != 0 {
                if pos != *offset as usize {
                    return Ok(());
                }
                pos += len as usize;
            }
            changed |= len != new_len;
        }
        if !changed || pos > boundary || bytes[pos..boundary].iter().any(|&b| b != 0) {
            return Ok(());
        }
        let mut packed = Vec::with_capacity(boundary);
        packed.extend_from_slice(&bytes[..self.prefix()]);
        for (offset, len) in self.tables() {
            if len == 0 {
                continue;
            }
            let data = bytes
                .get(*offset as usize..)
                .and_then(|tail| tail.get(..len as usize))
                .ok_or_else(|| RsbError::Other("truncated RSB table".into()))?;
            *offset = size(packed.len())?;
            packed.extend_from_slice(data);
        }
        if self.part1_begin_offset != 0 {
            packed.resize(packed.len().max(boundary), 0);
        }
        *bytes = packed;
        Ok(())
    }

    pub(super) fn patch_header(&self, metadata: &mut [u8]) -> Result<()> {
        let mut buffer = Cursor::new([0; 112]);
        RsbWriter::new(&mut buffer).write_header(self)?;
        let fields = buffer.into_inner();
        let end = self.prefix();
        let prefix = metadata
            .get_mut(..end)
            .ok_or_else(|| RsbError::Other("truncated RSB header".into()))?;
        // Preserve reserved words at 8 and 24 from the original bundle.
        prefix[12..24].copy_from_slice(&fields[12..24]);
        prefix[32..].copy_from_slice(&fields[32..end]);
        Ok(())
    }

    /// Replace the embedded description in a metadata prefix. Packet offsets
    /// continue to refer to the original source until the save plan is built.
    pub fn replace_resources_description(
        &self,
        metadata: &[u8],
        description: &ResourcesDescription,
    ) -> Result<Vec<u8>> {
        let end = self.manifest_boundary(metadata)?;
        let mut header = self.clone();
        let mut output = Cursor::new(metadata[..end].to_vec());
        output.set_position(end as u64);
        RsbWriter::new(&mut output).write_resources_description(description, &mut header)?;
        let mut bytes = output.into_inner();
        header.information_section_size = size(bytes.len())?;
        if header.version >= 4 {
            header.information_without_manifest_section_size = header.part1_begin_offset;
        }
        header.patch_header(&mut bytes)?;
        Ok(bytes)
    }
}
