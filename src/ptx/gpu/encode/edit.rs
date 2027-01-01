use super::super::{EncodeBackend, GpuEncodedPtx, PtxGpuCodec, Result};
use crate::ptx::{
    PtxEncodeOptions, PtxFormat, PtxPayload, Rgba8Surface,
    codec::{etc1::Etc1Edit, packed::PackedEdit},
};

impl PtxGpuCodec {
    /// Encode only the patch, then scatter its rows into the original
    /// pitched or tiled texture. Off-region bytes are preserved verbatim.
    pub async fn replace_packed_region(
        &self,
        payload: &PtxPayload<'_>,
        x: u32,
        y: u32,
        replacement: Rgba8Surface<'_>,
    ) -> Result<GpuEncodedPtx> {
        let edit = PackedEdit::new(payload, x, y, replacement)?;
        let mut result = self.encode_surface(replacement, edit.options()).await?;
        result.data = edit.apply(&result.data);
        Ok(result)
    }

    /// Batch changed color and grayscale ETC1 blocks together. Keep their
    /// original byte offsets, independent of the temporary batch layout.
    pub async fn replace_etc1_region(
        &self,
        payload: &PtxPayload<'_>,
        x: u32,
        y: u32,
        replacement: Rgba8Surface<'_>,
    ) -> Result<GpuEncodedPtx> {
        let (edit, mut data) = Etc1Edit::prepare(payload, x, y, replacement)?;
        // At most a 1024x1024 RGBA plane, even for multi-megapixel atlases.
        const COLUMNS: usize = 256;
        const STRIDE: usize = COLUMNS * 4 * 4;
        let mut changes = edit.changes();
        let mut offsets = Vec::new();
        let mut pixels = Vec::new();
        let mut backend = EncodeBackend::CpuFallback;
        loop {
            offsets.clear();
            pixels.clear();
            for (offset, block) in changes.by_ref().take(COLUMNS * COLUMNS) {
                let column = offsets.len() % COLUMNS;
                if column == 0 {
                    pixels.resize(pixels.len() + 4 * STRIDE, 0u8);
                }
                let start = pixels.len() - 4 * STRIDE + column * 16;
                for (i, p) in block.iter().enumerate() {
                    let pos = start + i / 4 * STRIDE + i % 4 * 4;
                    pixels[pos..pos + 4].copy_from_slice(&p.to_pixel().0);
                }
                offsets.push(offset);
            }
            if offsets.is_empty() {
                break;
            }
            let width = offsets.len().min(COLUMNS) * 4;
            let height = offsets.len().div_ceil(COLUMNS) * 4;
            let batch = Rgba8Surface::new(&pixels, width as u32, height as u32, STRIDE as u32)?;
            let encoded = self
                .encode_surface(batch, PtxEncodeOptions::new(PtxFormat::Etc1))
                .await?;
            if encoded.backend == EncodeBackend::ComputeFast {
                backend = EncodeBackend::ComputeFast;
            }
            for (&offset, bytes) in offsets.iter().zip(encoded.data.as_chunks::<8>().0) {
                data[offset..offset + 8].copy_from_slice(bytes);
            }
        }
        Ok(GpuEncodedPtx { data, backend })
    }
}
