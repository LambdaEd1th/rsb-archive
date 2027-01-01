//! Assemble LDR blocks with shared or per-partition color endpoint formats.

use super::{
    decoder_core::compute_endpoints,
    fit::{Lines, Pixel},
    grid::{Mode, Weights},
    partition::Partition,
    sequence::Quant,
};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Format {
    Luminance = 0,
    LuminanceDelta = 1,
    LuminanceAlpha = 4,
    LuminanceAlphaDelta = 5,
    RgbScale = 6,
    Rgb = 8,
    RgbDelta = 9,
    RgbScaleAlpha = 10,
    Rgba = 12,
    RgbaDelta = 13,
}

impl Format {
    pub fn count(self) -> usize {
        (self as usize / 4 + 1) * 2
    }

    fn delta(self, [a, b]: [Pixel; 2]) -> Self {
        let small = |n| (0..n).all(|i: usize| (b[i] - a[i]).abs() <= 31.0);
        match self {
            Self::Luminance if (a[0] - b[0]).abs() <= 63.0 => Self::LuminanceDelta,
            Self::LuminanceAlpha if small(4) => Self::LuminanceAlphaDelta,
            Self::Rgb if small(3) => Self::RgbDelta,
            Self::Rgba if small(4) => Self::RgbaDelta,
            _ => self,
        }
    }

    fn encode(self, [a, b]: [Pixel; 2], q: &Quant, dest: &mut [u8]) {
        let byte = |v: f32| q.nearest(v.round().clamp(0.0, 255.0) as u8);
        let sum = |p: [u8; 4]| u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]);
        match self {
            Self::LuminanceDelta => {
                let lo = a[0].min(b[0]).round() as u8;
                let hi = a[0].max(b[0]).round() as u8;
                dest[0] = q.nearest(lo << 2);
                dest[1] = q.nearest((lo & 0xc0) | (hi - lo).min(63));
            }
            Self::LuminanceAlphaDelta | Self::RgbDelta | Self::RgbaDelta => {
                // The signed six-bit delta carries the high bit of its base.
                // Order the RGB endpoints first to avoid unintended contraction.
                let (mut lo, mut hi) = (a.map(|v| v.round() as u8), b.map(|v| v.round() as u8));
                if sum(lo) > sum(hi) {
                    std::mem::swap(&mut lo, &mut hi);
                }
                for (i, pair) in dest.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let c = if self == Self::LuminanceAlphaDelta && i == 1 {
                        3
                    } else {
                        i
                    };
                    let delta = (i16::from(hi[c]) - i16::from(lo[c])).clamp(-32, 31);
                    pair[0] = q.nearest(lo[c] << 1);
                    pair[1] = q.nearest((lo[c] & 0x80) | ((delta as u8 & 63) << 1));
                }
            }
            Self::Luminance | Self::LuminanceAlpha => {
                let grey = |p: Pixel| byte((p[0] + p[1] + p[2]) / 3.0);
                dest[..2].copy_from_slice(&[grey(a), grey(b)]);
                if self == Self::LuminanceAlpha {
                    dest[2..].copy_from_slice(&[byte(a[3]), byte(b[3])]);
                }
            }
            Self::RgbScale | Self::RgbScaleAlpha => {
                let (low, high) = if sum(a.map(byte)) > sum(b.map(byte)) {
                    (b, a)
                } else {
                    (a, b)
                };
                let mut numerator = 0.0;
                let mut denominator = 0.0;
                for c in 0..3 {
                    dest[c] = byte(high[c]);
                    let v = f32::from(dest[c]);
                    numerator += low[c] * v;
                    denominator += v * v;
                }
                dest[3] = byte(256.0 * numerator / denominator.max(1.0));
                if self == Self::RgbScaleAlpha {
                    dest[4..].copy_from_slice(&[byte(low[3]), byte(high[3])]);
                }
            }
            Self::Rgb | Self::Rgba => {
                let (mut lo, mut hi) = (a.map(byte), b.map(byte));
                if sum(lo) > sum(hi) {
                    std::mem::swap(&mut lo, &mut hi);
                }
                for (c, pair) in dest.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    pair.copy_from_slice(&[lo[c], hi[c]]);
                }
            }
        }
    }
}

/// Endpoint formats can span two adjacent classes. A shared format has
/// no high header bits, leaving more space for the quantized values.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Formats {
    list: [Format; 4],
    pub values: usize,
    pub extra: u32,
    header: u32,
}

impl Formats {
    pub fn shared(format: Format, count: usize) -> Self {
        Self {
            list: [format; 4],
            values: format.count() * count,
            extra: 0,
            header: if count == 1 {
                format as u32
            } else {
                (format as u32) << 2
            },
        }
    }

    pub fn adaptive(lines: &Lines, count: usize) -> Self {
        let mut list = [Format::Luminance; 4];
        for (k, &[a, b]) in lines[..count].iter().enumerate() {
            let opaque = a[3] >= 254.5 && b[3] >= 254.5;
            let grey = [a, b]
                .iter()
                .all(|p| (p[0] - p[1]).abs() < 3.0 && (p[1] - p[2]).abs() < 3.0);
            let mut numerator = 0.0;
            let mut denominator = 0.0;
            for c in 0..3 {
                numerator += a[c] * b[c];
                denominator += b[c] * b[c];
            }
            let scale = (numerator / denominator.max(1.0)).clamp(0.0, 1.0);
            let same_hue = (0..3).all(|c| (a[c] - scale * b[c]).abs() <= 8.0);
            list[k] = match (opaque, grey, same_hue) {
                (true, true, _) => Format::Luminance,
                (false, true, _) => Format::LuminanceAlpha,
                (true, _, true) => Format::RgbScale,
                (false, _, true) => Format::RgbScaleAlpha,
                (true, _, _) => Format::Rgb,
                _ => Format::Rgba,
            };
        }
        Self::from_list(list, count)
    }

    /// A delta code has the same number of values as its direct counterpart.
    /// Reuse the grid shortlist only when the header size also stays the same.
    pub fn deltas(self, lines: &Lines, count: usize) -> Option<Self> {
        let mut list = self.list;
        for k in 0..count {
            list[k] = list[k].delta(lines[k]);
        }
        if list == self.list {
            return None;
        }
        let packed = Self::from_list(list, count);
        (packed.extra == self.extra).then_some(packed)
    }

    fn from_list(mut list: [Format; 4], count: usize) -> Self {
        if list[..count].iter().all(|&m| m == list[0]) {
            return Self::shared(list[0], count);
        }
        let largest = list[..count].iter().map(|&m| m as u32 >> 2).max().unwrap();
        let base = largest.saturating_sub(1);
        let mut header = base + 1;
        let mut values = 0;
        for (i, m) in list[..count].iter_mut().enumerate() {
            if (*m as u32 >> 2) < base {
                *m = match (*m, base) {
                    (Format::Luminance, 1) => Format::LuminanceAlpha,
                    (Format::LuminanceAlpha, 2) => Format::RgbScaleAlpha,
                    _ => Format::Rgb,
                };
            }
            let code = *m as u32;
            header |= ((code >> 2) - base) << (2 + i);
            header |= (code & 3) << (2 + count + 2 * i);
            values += m.count();
        }
        if list[..count].iter().all(|&m| m == list[0]) {
            return Self::shared(list[0], count);
        }
        Self {
            list,
            values,
            extra: 3 * count as u32 - 4,
            header,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Endpoints {
    pub decoded: [[[u8; 4]; 2]; 4],
    values: [u8; 18],
}

impl Endpoints {
    pub fn new(lines: &Lines, parts: usize, format: Formats, q: &Quant) -> Self {
        let mut decoded = [[[0; 4]; 2]; 4];
        let mut values = [0; 18];
        let mut offset = 0;
        for k in 0..parts {
            let mode = format.list[k];
            let dest = &mut values[offset..offset + mode.count()];
            mode.encode(lines[k], q, dest);
            decoded[k] = compute_endpoints(&mut &*dest, mode as u32);
            offset += mode.count();
        }
        Self { decoded, values }
    }

    pub fn lines(&self) -> Lines {
        self.decoded.map(|pair| pair.map(|p| p.map(f32::from)))
    }
}

pub(super) struct Layout<'a> {
    pub mode: &'a Mode,
    pub format: Formats,
    pub colors: &'static Quant,
    pub split: Option<usize>,
}

impl Layout<'_> {
    pub fn pack(
        &self,
        part: &Partition,
        endpoints: &Endpoints,
        weights: &[Weights; 2],
        nodes: usize,
    ) -> [u8; 16] {
        let mut block = u128::from(self.mode.id) | (((part.count - 1) as u128) << 11);
        let offset = if part.count == 1 {
            block |= u128::from(self.format.header) << 13;
            17
        } else {
            block |= u128::from(part.seed) << 13;
            block |= u128::from(self.format.header & 63) << 23;
            block |=
                u128::from(self.format.header >> 6) << (128 - self.mode.bits - self.format.extra);
            29
        };
        let count = self.format.values;
        debug_assert!(
            offset
                + self.colors.bits(count)
                + self.format.extra
                + self.mode.bits
                + u32::from(self.split.is_some()) * 2
                <= 128
        );
        block |= self.colors.pack(&endpoints.values[..count]) << offset;
        let stream = if let Some(channel) = self.split {
            block |= (channel as u128) << (126 - self.mode.bits - self.format.extra);
            let mut merged = [0; 64];
            for i in 0..nodes {
                merged[i * 2] = weights[0][i];
                merged[i * 2 + 1] = weights[1][i];
            }
            self.mode.quant.pack(&merged[..nodes * 2])
        } else {
            self.mode.quant.pack(&weights[0][..nodes])
        };
        (block | stream.reverse_bits()).to_le_bytes()
    }
}

pub(super) fn solid(color: [u8; 4]) -> [u8; 16] {
    // LDR void extent covering the entire footprint.
    let mut block = [0xff; 16];
    block[..2].copy_from_slice(&[0xfc, 0xfd]);
    for (pair, v) in block[8..].as_chunks_mut::<2>().0.iter_mut().zip(color) {
        pair.fill(v);
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ptx::codec::astc::{
        ASTC_BLOCK_SIZES,
        decoder_core::{Footprint, astc_decode_block, interpolate},
        grid::{MAX_PIXELS, grids},
    };

    #[test]
    fn packed_grids_reconstruct_the_pixels_used_for_scoring() {
        // Vary the endpoint count so the test also exercises incomplete
        // trit and quint groups at the ends of the two bit streams.
        let variants = [
            Format::Luminance,
            Format::LuminanceDelta,
            Format::LuminanceAlpha,
            Format::LuminanceAlphaDelta,
            Format::RgbScale,
            Format::Rgb,
            Format::RgbDelta,
            Format::RgbScaleAlpha,
            Format::Rgba,
            Format::RgbaDelta,
        ];
        let lines = [[[17.0, 66.0, 139.0, 240.0], [46.0, 53.0, 156.0, 213.0]]; 4];
        let mut seen = [false; 16];
        for (w, h) in ASTC_BLOCK_SIZES {
            for grid in grids(w, h) {
                for mode in &grid.modes {
                    let split = mode.dual.then_some(mode.id as usize % 4);
                    let available = 111 - mode.bits - 2 * u32::from(mode.dual);
                    let mut variant = variants[mode.id as usize % variants.len()];
                    if Quant::colors(variant.count(), available).is_none() {
                        variant = Format::Luminance;
                    }
                    seen[variant as usize] = true;
                    let format = Formats::shared(variant, 1);
                    let colors = Quant::colors(format.values, available).unwrap();
                    let layout = Layout {
                        mode,
                        format,
                        colors,
                        split,
                    };
                    let endpoints = Endpoints::new(&lines, 1, format, colors);
                    let mut planes = [[0; 64]; 2];
                    let mut weights = [[0; MAX_PIXELS]; 2];
                    for (p, plane) in planes.iter_mut().enumerate() {
                        for (i, v) in plane[..grid.len()].iter_mut().enumerate() {
                            *v = mode.quant.nearest(((i * 31 + p * 17 + 9) % 65) as u8);
                        }
                        grid.infill(plane, &mut weights[p][..(w * h) as usize]);
                    }
                    let data = layout.pack(&Partition::SINGLE, &endpoints, &planes, grid.len());
                    assert!(astc_decode_block(
                        &data,
                        Footprint::new(w, h),
                        |x, y, pixel| {
                            let [a, b] = endpoints.decoded[0];
                            let expected = std::array::from_fn(|c| {
                                let plane = usize::from(split == Some(c));
                                let v = weights[plane][(y * w + x) as usize];
                                interpolate(a[c], b[c], u32::from(v))
                            });
                            assert_eq!(pixel, expected, "{w}x{h} mode {}", mode.id);
                        }
                    ));
                }
            }
        }
        assert!(variants.into_iter().all(|v| seen[v as usize]));
    }
}
