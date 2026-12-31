use crate::ptx::Rgba8Surface;
use crate::ptx::error::{PtxError, Result};

fn depth(count: u8) -> usize {
    (u8::BITS - count.saturating_sub(1).leading_zeros()).max(1) as usize
}

pub(crate) fn palette_size(count: u8, pixels: usize) -> Result<usize> {
    pixels
        .checked_mul(depth(count))
        .and_then(|n| n.div_ceil(8).checked_add(1 + usize::from(count)))
        .ok_or(PtxError::DimensionsOverflow)
}

struct Palette<'a> {
    colors: &'a [u8],
    indices: &'a [u8],
    depth: usize,
}

impl<'a> Palette<'a> {
    fn parse(data: &'a [u8], pixels: usize) -> Result<Self> {
        let count = *data
            .first()
            .ok_or_else(|| PtxError::InvalidPalette("missing palette count".into()))?;
        let expected = palette_size(count, pixels)?;
        if data.len() != expected {
            return Err(PtxError::InvalidPalette(format!(
                "expected {expected} palette bytes, found {}",
                data.len()
            )));
        }
        let (colors, indices) = data[1..].split_at(usize::from(count));
        Ok(Self {
            colors: if count == 0 { &[0, 15] } else { colors },
            indices,
            depth: depth(count),
        })
    }

    fn value(&self, pixel: usize) -> u8 {
        let start = pixel * self.depth;
        let mut index = 0;
        for bit in start..start + self.depth {
            index = index * 2 + usize::from((self.indices[bit / 8] >> (7 - bit % 8)) & 1);
        }
        *self.colors.get(index).unwrap_or(&self.colors[0])
    }

    fn set_index(&self, indices: &mut [u8], pixel: usize, index: u8) {
        let start = pixel * self.depth;
        for i in 0..self.depth {
            let offset = start + i;
            let shift = 7 - offset % 8;
            let bit = (index >> (self.depth - 1 - i)) & 1;
            let byte = &mut indices[offset / 8];
            *byte = (*byte & !(1 << shift)) | (bit << shift);
        }
    }
}

pub(super) fn decode_palette(data: &[u8], pixels: usize) -> Result<impl Iterator<Item = u8> + '_> {
    let palette = Palette::parse(data, pixels)?;
    Ok((0..pixels).map(move |i| {
        let value = palette.value(i);
        (value << 4) | value
    }))
}

// Fixed 16-entry palette. Store the first four-bit index in the high nibble.
fn full_palette(pixels: usize, value: impl Fn(usize) -> u8) -> Result<Vec<u8>> {
    let mut output = Vec::with_capacity(palette_size(16, pixels)?);
    output.push(16);
    output.extend(0u8..16);
    for i in (0..pixels).step_by(2) {
        let low = if i + 1 < pixels { value(i + 1) } else { 0 };
        output.push((value(i) << 4) | low);
    }
    Ok(output)
}

pub(crate) fn encode_palette(surface: Rgba8Surface<'_>) -> Result<Vec<u8>> {
    let pixels = crate::ptx::payload::pixel_count(surface.width(), surface.height())?;
    let width = surface.width() as usize;
    full_palette(pixels, |i| {
        surface.pixel((i % width) as u32, (i / width) as u32)[3] >> 4
    })
}

/// Patch indices in their original order and bit depth. If a compact palette
/// lacks a new opacity, only the index stream needs a full conversion.
pub(super) fn replace_palette(
    data: &[u8],
    pixels: usize,
    width: u32,
    x: u32,
    y: u32,
    patch: Rgba8Surface<'_>,
) -> Result<Vec<u8>> {
    let palette = Palette::parse(data, pixels)?;
    let mut lookup = [None; 16];
    for (index, &color) in palette.colors.iter().enumerate() {
        let slot = lookup
            .get_mut(usize::from(color))
            .ok_or_else(|| PtxError::InvalidPalette("alpha entry exceeds four bits".into()))?;
        *slot = Some(index as u8);
    }
    let mut result = data.to_vec();
    let indices = &mut result[data.len() - palette.indices.len()..];
    for dy in 0..patch.height() {
        for dx in 0..patch.width() {
            let i = (y + dy) as usize * width as usize + (x + dx) as usize;
            let value = patch.pixel(dx, dy)[3] >> 4;
            if palette.value(i) == value {
                continue;
            }
            if let Some(index) = lookup[usize::from(value)] {
                palette.set_index(indices, i, index);
            } else {
                return full_palette(pixels, |j| {
                    let px = (j % width as usize) as u32;
                    let py = (j / width as usize) as u32;
                    if (x..x + patch.width()).contains(&px) && (y..y + patch.height()).contains(&py)
                    {
                        patch.pixel(px - x, py - y)[3] >> 4
                    } else {
                        palette.value(j)
                    }
                });
            }
        }
    }
    Ok(result)
}
