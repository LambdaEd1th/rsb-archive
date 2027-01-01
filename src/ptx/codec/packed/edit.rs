//! Convert only the replacement. A decoded atlas would lose nonzero row
//! padding and texels stored beyond the visible edge of a partial tile.
use super::{
    PackedPixelFormat,
    tiled::{TILE_HEIGHT, TILE_WIDTH},
};
use crate::ptx::{
    ChannelOrder, PtxDescriptor, PtxEncodeOptions, PtxFormat, PtxPayload, PtxResult, Rgba8Surface,
};

pub(crate) struct PackedEdit<'a> {
    original: &'a [u8],
    descriptor: PtxDescriptor,
    x: u32,
    y: u32,
    width: u32,
    format: PackedPixelFormat,
}

impl<'a> PackedEdit<'a> {
    pub fn new(
        payload: &'a PtxPayload<'_>,
        x: u32,
        y: u32,
        patch: Rgba8Surface<'_>,
    ) -> PtxResult<Self> {
        payload.validate_region(x, y, patch.width(), patch.height())?;
        let descriptor = payload.descriptor();
        Ok(Self {
            original: payload.data(),
            descriptor,
            x,
            y,
            width: patch.width(),
            format: if descriptor.format == PtxFormat::Bgra8A8 {
                PackedPixelFormat::Rgba8888
            } else {
                PackedPixelFormat::from_ptx(descriptor.format)?
            },
        })
    }

    pub fn options(&self) -> PtxEncodeOptions {
        // Encode a tight, linear patch even for a tiled destination.
        let mut options = PtxEncodeOptions::new((self.format as i32).into());
        options.channel_order = if self.descriptor.format == PtxFormat::Bgra8A8 {
            ChannelOrder::Bgra
        } else {
            self.descriptor.channel_order
        };
        options
    }

    pub fn apply(&self, patch: &[u8]) -> Vec<u8> {
        let d = self.descriptor;
        let mut data = self.original.to_vec();
        let bpp = self.format.byte_len();
        for (dy, row) in patch.chunks_exact(self.width as usize * bpp).enumerate() {
            let y = self.y + dy as u32;
            if d.format == PtxFormat::Bgra8A8 {
                let alpha = d.width as usize * d.height as usize * 4;
                let first = y as usize * d.width as usize + self.x as usize;
                for (i, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
                    let offset = (first + i) * 4;
                    data[offset..offset + 3].copy_from_slice(&pixel[..3]);
                    data[alpha + first + i] = pixel[3];
                }
                continue;
            }
            if !d.format.is_tiled() {
                let pitch = d.row_pitch.unwrap_or(d.width * bpp as u32);
                let offset = y as usize * pitch as usize + self.x as usize * bpp;
                data[offset..offset + row.len()].copy_from_slice(row);
                continue;
            }
            let mut x = self.x;
            while x < self.x + self.width {
                let tile = (y / TILE_HEIGHT) as usize * d.width.div_ceil(TILE_WIDTH) as usize
                    + (x / TILE_WIDTH) as usize;
                let local = y % TILE_HEIGHT * TILE_WIDTH + x % TILE_WIDTH;
                let dst = (tile * (TILE_WIDTH * TILE_HEIGHT) as usize + local as usize) * bpp;
                let src = (x - self.x) as usize * bpp;
                let count = (TILE_WIDTH - x % TILE_WIDTH).min(self.x + self.width - x);
                let len = count as usize * bpp;
                data[dst..dst + len].copy_from_slice(&row[src..src + len]);
                x += count;
            }
        }
        data
    }
}
