//! Cross-check RSG texture entries with their global RSB records before writing.
use super::{PtxDescriptor, PtxError, PtxPayloadLayout, PtxResult, PtxRsbMetadata};
use crate::{PackedTexture, RsbPtxInfo, TextureEntryInfo};

impl PackedTexture {
    pub(crate) fn new(entry: TextureEntryInfo, data: &[u8]) -> Self {
        let palette_count = super::payload::etc1_plane_size(entry.width, entry.height)
            .ok()
            .and_then(|n| data.get(n))
            .copied();
        Self {
            entry,
            byte_len: data.len(),
            original_local_index: None,
            palette_count,
        }
    }

    pub(crate) fn validate(&self, info: &RsbPtxInfo) -> PtxResult<PtxDescriptor> {
        let entry = &self.entry;
        if info.width <= 0
            || info.height <= 0
            || entry.width != info.width as u32
            || entry.height != info.height as u32
        {
            return Err(PtxError::InconsistentDimensions {
                local_width: entry.width,
                local_height: entry.height,
                width: info.width,
                height: info.height,
            });
        }
        let mut metadata = PtxRsbMetadata::new(info.format);
        metadata.row_pitch = u32::try_from(info.pitch).ok();
        metadata.extra_word_10 = info.extra_word_10.and_then(|n| n.try_into().ok());
        metadata.extra_word_14 = info.extra_word_14;
        let layout = |d| PtxPayloadLayout::for_length(d, self.byte_len, self.palette_count);
        let descriptor = PtxDescriptor::resolve_layout(entry.width, entry.height, metadata, |d| {
            layout(d).is_ok()
        })?;
        descriptor.format.rsb_pitch(entry.width, info.pitch)?;
        layout(descriptor)?;
        Ok(descriptor)
    }
}
impl RsbPtxInfo {
    /// Validate an incoming packet entry before replacing the original packet.
    pub fn validate_texture(
        &self,
        entry: &TextureEntryInfo,
        data: &[u8],
    ) -> PtxResult<PtxDescriptor> {
        let descriptor = PackedTexture::new(entry.clone(), data).validate(self)?;
        PtxPayloadLayout::for_decode(descriptor, data)?;
        Ok(descriptor)
    }
}
