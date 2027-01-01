//! Valid weight grids and fixed-point interpolation for each 2D footprint.
//! A grid is shared by all bit rates that use the same sample positions.

use super::{ASTC_BLOCK_SIZES, decoder_core::weight_layout, sequence::Quant};
use std::sync::OnceLock;

pub(super) const MAX_PIXELS: usize = 144;
pub(super) const MAX_WEIGHTS: usize = 64;
pub(super) type Weights = [u8; MAX_WEIGHTS];

pub(super) struct Mode {
    pub id: u16,
    pub dual: bool,
    pub bits: u32,
    pub quant: &'static Quant,
}

pub(super) struct Grid {
    pub width: usize,
    pub height: usize,
    pub modes: Vec<Mode>,
    taps: Vec<Tap>,
    normalization: [f32; MAX_WEIGHTS],
}

struct Tap {
    index: [u8; 4],
    coeff: [u8; 4],
}

impl Tap {
    fn new(x: u32, y: u32, w: u32, h: u32, gw: u32, gh: u32) -> Self {
        // Match the decoder's 4-bit fractional coordinate and rounded cross term.
        let scale = |v, n, g| (((1024 + n / 2) / (n - 1)) * v * (g - 1) + 32) >> 6;
        let gx: u32 = scale(x, w, gw);
        let gy: u32 = scale(y, h, gh);
        let base = gx / 16 + gy / 16 * gw;
        let (fx, fy) = (gx % 16, gy % 16);
        let xy = (fx * fy + 8) >> 4;
        let coeff = [16 + xy - fx - fy, fx - xy, fy - xy, xy].map(|v| v as u8);
        let mut index = [base, base + 1, base + gw, base + gw + 1].map(|v| v as u8);
        for (i, c) in index.iter_mut().zip(coeff) {
            if c == 0 {
                *i = 0;
            }
        }
        Self { index, coeff }
    }

    #[inline]
    fn value(&self, weights: &Weights) -> u8 {
        let mut sum = 8;
        for i in 0..4 {
            sum += u32::from(self.coeff[i]) * u32::from(weights[self.index[i] as usize]);
        }
        (sum >> 4) as u8
    }
}

impl Grid {
    fn new(w: u32, h: u32, gw: u32, gh: u32) -> Self {
        // An empty table represents an exact one-to-one grid.
        let mut taps = Vec::new();
        let mut normalization = [0.0; MAX_WEIGHTS];
        if (gw, gh) != (w, h) {
            taps.reserve_exact((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    let tap = Tap::new(x, y, w, h, gw, gh);
                    for i in 0..4 {
                        normalization[tap.index[i] as usize] += f32::from(tap.coeff[i]);
                    }
                    taps.push(tap);
                }
            }
            for n in &mut normalization[..(gw * gh) as usize] {
                *n = 1.0 / n.max(1.0);
            }
        }
        Self {
            width: gw as usize,
            height: gh as usize,
            modes: Vec::new(),
            taps,
            normalization,
        }
    }

    pub fn len(&self) -> usize {
        self.width * self.height
    }

    /// Fit a reduced grid by applying the transpose of its interpolation
    /// matrix, then correcting the residual. Identity grids need no solve.
    pub fn project(&self, target: &[f32], out: &mut [f32; MAX_WEIGHTS]) -> f32 {
        if self.taps.is_empty() {
            out[..target.len()].copy_from_slice(target);
            return 0.0;
        }
        let n = self.len();
        out[..n].fill(0.0);
        for (tap, &v) in self.taps.iter().zip(target) {
            for i in 0..4 {
                out[tap.index[i] as usize] += f32::from(tap.coeff[i]) * v;
            }
        }
        for (i, value) in out[..n].iter_mut().enumerate() {
            *value *= self.normalization[i];
        }
        let mut residual = [0.0; MAX_WEIGHTS];
        let mut error = 0.0;
        for (tap, &v) in self.taps.iter().zip(target) {
            let mut value = 0.0;
            for i in 0..4 {
                value += f32::from(tap.coeff[i]) * out[tap.index[i] as usize];
            }
            let diff = v - value * (1.0 / 16.0);
            error += diff * diff;
            for i in 0..4 {
                residual[tap.index[i] as usize] += f32::from(tap.coeff[i]) * diff;
            }
        }
        for i in 0..n {
            out[i] = (out[i] + residual[i] * self.normalization[i]).clamp(0.0, 64.0);
        }
        error
    }

    /// Store the exact infill taps and the reciprocal column sums used
    /// for projection. The identity grid needs no table entries.
    #[cfg(feature = "gpu-core")]
    pub(super) fn append_gpu_taps(&self, data: &mut Vec<u32>) -> u32 {
        if self.taps.is_empty() {
            return 0;
        }
        let offset = data.len() as u32;
        for tap in &self.taps {
            data.extend([u32::from_le_bytes(tap.index), u32::from_le_bytes(tap.coeff)]);
        }
        data.extend(self.normalization[..self.len()].iter().map(|v| v.to_bits()));
        offset
    }

    pub fn infill(&self, weights: &Weights, out: &mut [u8]) {
        if self.taps.is_empty() {
            out.copy_from_slice(&weights[..out.len()]);
        } else {
            for (pixel, tap) in out.iter_mut().zip(&self.taps) {
                *pixel = tap.value(weights);
            }
        }
    }
}

pub(super) fn grids(w: u32, h: u32) -> &'static [Grid] {
    static GRIDS: [OnceLock<Vec<Grid>>; ASTC_BLOCK_SIZES.len()] =
        [const { OnceLock::new() }; ASTC_BLOCK_SIZES.len()];
    let index = ASTC_BLOCK_SIZES
        .iter()
        .position(|&size| size == (w, h))
        .expect("validated footprint");
    GRIDS[index].get_or_init(|| {
        let mut grids: Vec<Grid> = Vec::new();
        for id in 0..2048 {
            let Some((gw, gh, dual, levels)) = weight_layout(id) else {
                continue;
            };
            if gw > w || gh > h {
                continue;
            }
            let i = grids
                .iter()
                .position(|g| g.width == gw as usize && g.height == gh as usize)
                .unwrap_or_else(|| {
                    grids.push(Grid::new(w, h, gw, gh));
                    grids.len() - 1
                });
            let quant = Quant::weights(levels);
            let bits = quant.bits(grids[i].len() << usize::from(dual));
            grids[i].modes.push(Mode {
                id,
                dual,
                bits,
                quant,
            });
        }
        grids.sort_by_key(|g| std::cmp::Reverse(g.len()));
        grids
    })
}

/// Single-plane modes for sharp two-color edges. Preserve the full grid
/// on one axis, leaving 64 bits for unquantized RGBA endpoints.
#[cfg(feature = "gpu-core")]
pub(crate) fn preview_modes(w: u32, h: u32) -> u32 {
    let modes = grids(w, h);
    let select = |horizontal: bool| {
        let mut best = None;
        for grid in modes {
            if (horizontal && grid.width != w as usize)
                || (!horizontal && grid.height != h as usize)
            {
                continue;
            }
            let other = if horizontal { grid.height } else { grid.width };
            for mode in &grid.modes {
                if !mode.dual && mode.bits <= 47 && matches!(mode.quant.levels, 2 | 4) {
                    let bits = mode.quant.levels / 2;
                    best = best.max(Some((other, bits, mode.id)));
                }
            }
        }
        // The shader receives two 16-bit descriptors, each containing an
        // 11-bit block mode, secondary axis size and weight precision.
        let (other, bits, id) = best.expect("every ASTC footprint has a binary or four-level grid");
        u32::from(id) | ((other as u32) << 11) | (((bits - 1) as u32) << 15)
    };
    select(true) | (select(false) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footprints_have_the_reference_set_of_weight_modes() {
        let expected = [
            145, 195, 255, 310, 370, 393, 459, 555, 454, 524, 621, 687, 731, 775,
        ];
        for ((w, h), count) in ASTC_BLOCK_SIZES.into_iter().zip(expected) {
            let available = grids(w, h);
            assert_eq!(
                available.iter().map(|g| g.modes.len()).sum::<usize>(),
                count,
                "{w}x{h}"
            );
            for grid in available {
                let mut pixels = [0; MAX_PIXELS];
                grid.infill(&[64; MAX_WEIGHTS], &mut pixels[..(w * h) as usize]);
                assert!(pixels[..(w * h) as usize].iter().all(|&v| v == 64));
            }
        }
    }
}
