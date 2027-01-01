use super::{Job, PtxPayloadLayout, Result, Rgba8Surface, STORAGE, Strip, rows};

impl Job<'_> {
    /// PVRTC uses the four neighboring endpoints, including wraparound at
    /// both edges. Finish all endpoint rows before fitting any modulation.
    /// Only the smaller encoded plane has to fit in a single storage binding.
    pub(super) async fn pvrtc(
        &self,
        surface: Rgba8Surface<'_>,
        strip: &Strip,
        layout: &PtxPayloadLayout,
    ) -> Result<Vec<u8>> {
        let codec = self.codec;
        let height = surface.height();
        // Both the texture and each strip have a power-of-two height.
        debug_assert!(height.is_multiple_of(strip.rows));
        let output = codec
            .buffers
            .take(&codec.device, layout.total_len as u64, STORAGE);
        let (endpoints, modulation) = strip.passes.split_at(1);
        for passes in [endpoints, modulation] {
            for row in (0..height).step_by(strip.rows as usize) {
                let input = self.upload(rows(surface, row, strip.rows)?, strip)?;
                let local: Vec<_> = passes
                    .iter()
                    .map(|p| p.pvrtc_strip(row, height, layout.color.end))
                    .collect();
                let encoder = self.dispatch(&input, &output, &local);
                codec.queue.submit(Some(encoder.finish()));
                codec.buffers.recycle(input);
            }
        }
        let encoder = codec.device.create_command_encoder(&Default::default());
        self.read(codec.submit_readback(encoder, output)).await
    }
}
