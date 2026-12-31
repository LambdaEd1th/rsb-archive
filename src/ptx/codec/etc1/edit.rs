use super::{Etc1Plane, decode_etc1_block, encode_etc1_block, palette::replace_palette};
use crate::ptx::{PtxError, PtxFormat, PtxPayload, PtxResult, Rgba8, Rgba8Surface};

pub(crate) fn replace_region(
    payload: &PtxPayload<'_>,
    x: u32,
    y: u32,
    patch: Rgba8Surface<'_>,
) -> PtxResult<Vec<u8>> {
    let descriptor = payload.descriptor();
    let (width, height) = (descriptor.width, descriptor.height);
    let right = x.checked_add(patch.width());
    let bottom = y.checked_add(patch.height());
    if patch.width() == 0
        || patch.height() == 0
        || right.is_none_or(|v| v > width)
        || bottom.is_none_or(|v| v > height)
    {
        return Err(PtxError::InvalidRegion {
            x,
            y,
            width: patch.width(),
            height: patch.height(),
        });
    }
    if !descriptor.format.is_etc1() {
        return Err(PtxError::UnsupportedFormat(descriptor.format));
    }
    let mut output = Vec::with_capacity(payload.data().len());
    output.extend_from_slice(payload.color());
    let edit = Edit {
        width,
        height,
        x,
        y,
        patch,
    };
    edit.replace_blocks(&mut output, Etc1Plane::Color);
    let Some(alpha) = payload.alpha() else {
        return Ok(output);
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
            edit.replace_blocks(&mut output[offset..], Etc1Plane::Alpha);
        }
        PtxFormat::Etc1Palette => {
            let pixels = crate::ptx::payload::pixel_count(width, height)?;
            output.extend_from_slice(&replace_palette(alpha, pixels, width, x, y, patch)?);
        }
        _ => return Err(PtxError::UnsupportedFormat(descriptor.format)),
    }
    Ok(output)
}

struct Edit<'a> {
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    patch: Rgba8Surface<'a>,
}

impl Edit<'_> {
    fn replace_blocks(&self, plane: &mut [u8], kind: Etc1Plane) {
        let xs = self.x..self.x + self.patch.width();
        let ys = self.y..self.y + self.patch.height();
        let columns = self.width.div_ceil(4) as usize;
        let blocks = plane.as_chunks_mut::<8>().0;
        for by in (ys.start / 4)..ys.end.div_ceil(4) {
            for bx in (xs.start / 4)..xs.end.div_ceil(4) {
                let block = &mut blocks[by as usize * columns + bx as usize];
                let mut old = [Rgba8::default(); 16];
                decode_etc1_block(u64::from_be_bytes(*block), &mut old);
                let mut changed = false;
                let pixels = std::array::from_fn(|i| {
                    let px = (bx * 4 + (i % 4) as u32).min(self.width - 1);
                    let py = (by * 4 + (i / 4) as u32).min(self.height - 1);
                    let previous = old[((px % 4) * 4 + py % 4) as usize];
                    let origin = match kind {
                        Etc1Plane::Color => previous,
                        Etc1Plane::Alpha => Rgba8::new(previous.g, previous.g, previous.g, 255),
                    };
                    if !xs.contains(&px) || !ys.contains(&py) {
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
                // Do not introduce another generation of compression loss in
                // an untouched plane, even if the other plane changed.
                if changed {
                    *block = encode_etc1_block(&pixels).to_be_bytes();
                }
            }
        }
    }
}
