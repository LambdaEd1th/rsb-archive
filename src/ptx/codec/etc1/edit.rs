use super::{Etc1Plane, decode_etc1_block, encode_etc1_block, palette::replace_palette};
use crate::ptx::{PtxError, PtxFormat, PtxPayload, PtxResult, Rgba8, Rgba8Surface};

pub(crate) fn replace_region(
    payload: &PtxPayload<'_>,
    x: u32,
    y: u32,
    patch: Rgba8Surface<'_>,
) -> PtxResult<Vec<u8>> {
    let (edit, mut output) = Etc1Edit::prepare(payload, x, y, patch)?;
    for (offset, pixels) in edit.changes() {
        output[offset..offset + 8].copy_from_slice(&encode_etc1_block(&pixels).to_be_bytes());
    }
    Ok(output)
}

pub(crate) struct Etc1Edit<'a> {
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    patch: Rgba8Surface<'a>,
    color: &'a [u8],
    compressed_alpha: &'a [u8],
}

impl<'a> Etc1Edit<'a> {
    /// Preserve raw alpha and compact palette indices identically for CPU
    /// and GPU edits. Only ETC1 planes participate in block fitting.
    pub fn prepare(
        payload: &PtxPayload<'a>,
        x: u32,
        y: u32,
        patch: Rgba8Surface<'a>,
    ) -> PtxResult<(Self, Vec<u8>)> {
        let descriptor = payload.descriptor();
        let (width, height) = (descriptor.width, descriptor.height);
        payload.validate_region(x, y, patch.width(), patch.height())?;
        if !descriptor.format.is_etc1() {
            return Err(PtxError::UnsupportedFormat(descriptor.format));
        }
        let mut edit = Self {
            width,
            height,
            x,
            y,
            patch,
            color: payload.color(),
            compressed_alpha: &[],
        };
        let mut output = Vec::with_capacity(payload.data().len());
        output.extend_from_slice(payload.color());
        let Some(alpha) = payload.alpha() else {
            return Ok((edit, output));
        };
        let offset = output.len();
        match descriptor.format {
            PtxFormat::Etc1A8 => {
                output.extend_from_slice(alpha);
                for dy in 0..patch.height() {
                    let row = offset + (y + dy) as usize * width as usize + x as usize;
                    for dx in 0..patch.width() {
                        output[row + dx as usize] = patch.pixel(dx, dy)[3];
                    }
                }
            }
            PtxFormat::Etc1CompressedAlpha => {
                output.extend_from_slice(alpha);
                edit.compressed_alpha = alpha;
            }
            PtxFormat::Etc1Palette => {
                let pixels = crate::ptx::payload::pixel_count(width, height)?;
                output.extend_from_slice(&replace_palette(alpha, pixels, width, x, y, patch)?);
            }
            _ => return Err(PtxError::UnsupportedFormat(descriptor.format)),
        }
        Ok((edit, output))
    }

    pub fn changes(&self) -> impl Iterator<Item = (usize, [Rgba8; 16])> {
        self.changed_plane(self.color, Etc1Plane::Color, 0)
            .chain(self.changed_plane(self.compressed_alpha, Etc1Plane::Alpha, self.color.len()))
    }

    fn changed_plane(
        &self,
        plane: &[u8],
        kind: Etc1Plane,
        base: usize,
    ) -> impl Iterator<Item = (usize, [Rgba8; 16])> {
        let right = self.x + self.patch.width();
        let bottom = self.y + self.patch.height();
        let columns = self.width.div_ceil(4) as usize;
        let blocks = plane.as_chunks::<8>().0;
        let end = if plane.is_empty() {
            0
        } else {
            bottom.div_ceil(4)
        };
        (self.y / 4..end).flat_map(move |by| {
            (self.x / 4..right.div_ceil(4)).filter_map(move |bx| {
                let index = by as usize * columns + bx as usize;
                let mut old = [Rgba8::default(); 16];
                decode_etc1_block(u64::from_be_bytes(blocks[index]), &mut old);
                let mut changed = false;
                let pixels = std::array::from_fn(|i| {
                    let px = (bx * 4 + (i % 4) as u32).min(self.width - 1);
                    let py = (by * 4 + (i / 4) as u32).min(self.height - 1);
                    let previous = old[((px % 4) * 4 + py % 4) as usize];
                    let origin = match kind {
                        Etc1Plane::Color => previous,
                        Etc1Plane::Alpha => Rgba8::new(previous.g, previous.g, previous.g, 255),
                    };
                    if px < self.x || px >= right || py < self.y || py >= bottom {
                        return origin;
                    }
                    let [r, g, b, a] = self.patch.pixel(px - self.x, py - self.y);
                    let next = match kind {
                        Etc1Plane::Color => Rgba8::new(r, g, b, 255),
                        Etc1Plane::Alpha => Rgba8::new(a, a, a, 255),
                    };
                    changed |= next != origin;
                    next
                });
                // Avoid another generation of compression loss in an
                // untouched plane, even if the other plane changed.
                changed.then_some((base + index * 8, pixels))
            })
        })
    }
}
