//! Build the rate and geometry choices for one ASTC footprint. The shader
//! fits pixels and scores decoded candidates. Bit budgets, integer codes and
//! partition labels come from the same tables as the Rust encoder.
use super::super::{
    grid::{Grid, Mode, grids, preview_modes},
    pack::Format,
    partition::append_gpu_patterns,
    sequence::{QUINTS, Quant, TRITS},
};
use std::collections::BTreeMap;

const LANES: usize = 32;
const NO_SPLIT: u32 = 4;
pub(crate) const MAX_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy)]
struct Rate {
    grid: &'static Grid,
    mode: &'static Mode,
    colors: &'static Quant,
}

// Different endpoint precision and decimation penalties give a mix of fine
// grids for detailed blocks and fine endpoints for low-contrast blocks.
fn rates(w: u32, h: u32, values: usize, dual: bool, parts: usize) -> Vec<Rate> {
    let bits = if parts == 1 { 111 } else { 99 } - u32::from(dual) * 2;
    let mut pool = Vec::new();
    for grid in grids(w, h) {
        for mode in grid.modes.iter().filter(|m| m.dual == dual) {
            if let Some(colors) = bits
                .checked_sub(mode.bits)
                .and_then(|b| Quant::colors(values * parts, b))
            {
                pool.push(Rate { grid, mode, colors });
            }
        }
    }
    let mut chosen = Vec::new();
    for i in 0..12 {
        let color_cost = [6.0, 32.0, 1.0, 128.0][i % 4];
        let grid_cost = [1.0, 0.25, 0.045][i / 4];
        let cost = |rate: &Rate| {
            let x = rate.grid.width as f64 / f64::from(w);
            let y = rate.grid.height as f64 / f64::from(h);
            grid_cost * (1.0 - x * y + (x - y).abs() * 0.1)
                + 1.0 / ((rate.mode.quant.levels - 1) as f64).powi(2)
                + color_cost / ((rate.colors.levels - 1) as f64).powi(2)
        };
        let Some((index, _)) = pool
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| cost(a).total_cmp(&cost(b)))
        else {
            break;
        };
        chosen.push(pool.remove(index));
    }
    chosen
}

#[derive(Default)]
struct Tables {
    tail: Vec<u32>,
    quantizers: BTreeMap<(usize, bool), u32>,
    taps: BTreeMap<(usize, usize), u32>,
}

impl Tables {
    fn quantizer(&mut self, q: &Quant, weight: bool) -> u32 {
        *self
            .quantizers
            .entry((q.levels, weight))
            .or_insert_with(|| q.append_gpu_codes(&mut self.tail, weight))
    }

    // Each record matches Choice in search_astc.wgsl. A split stores both
    // the isolated component and the bit position of its plane selector.
    fn choice(&mut self, rate: Rate, format: Format, split: u32, labels: u32) -> [u32; 8] {
        let Rate { grid, mode, colors } = rate;
        let taps = *self
            .taps
            .entry((grid.width, grid.height))
            .or_insert_with(|| grid.append_gpu_taps(&mut self.tail));
        let mut header = u32::from(mode.id);
        if labels != 0 {
            // The shader selects a partition seed from the sampled colors.
            header |= (1 << 11) | ((format as u32) << 25);
        } else {
            header |= (format as u32) << 13;
        }
        let plane = if mode.dual {
            split | ((126 - mode.bits) << 8)
        } else {
            NO_SPLIT
        };
        [
            header,
            grid.width as u32,
            grid.height as u32,
            plane,
            self.quantizer(mode.quant, true),
            self.quantizer(colors, false),
            taps,
            labels,
        ]
    }
}

#[derive(Clone, Copy)]
enum Trial {
    Original,
    Single,
    Dual,
    Pair(usize, u32), // Rate rank and one-based mask rank.
    Scale(usize),
    ScalePair(u32),
}

// Each successive group of eight retains every lower-effort candidate.
// Grayscale blocks spend unused color trials on further weight grids.
const SCHEDULE: [Trial; LANES] = {
    use Trial::*;
    [
        Original,
        Single,
        Single,
        Single,
        Dual,
        Pair(0, 1),
        Pair(0, 2),
        Single,
        Dual,
        Dual,
        Dual,
        Scale(0),
        Pair(0, 3),
        Pair(0, 4),
        Single,
        Scale(1),
        Dual,
        Dual,
        Dual,
        Dual,
        Pair(1, 1),
        Pair(1, 2),
        Pair(1, 3),
        Pair(1, 4),
        ScalePair(1),
        ScalePair(2),
        ScalePair(3),
        ScalePair(4),
        Pair(2, 1),
        Pair(2, 2),
        Pair(2, 3),
        Pair(2, 4),
    ]
};

pub(crate) fn tables(w: u32, h: u32) -> Vec<u32> {
    let mut t = Tables::default();
    append_gpu_patterns(w, h, &mut t.tail);
    let mut data = Vec::new();
    // Reconstruct all three possible initial modes for exact error scoring.
    let sharp = preview_modes(w, h);
    for id in [0x42, sharp & 2047, (sharp >> 16) & 2047] {
        let (grid, mode) = grids(w, h)
            .iter()
            .find_map(|g| {
                g.modes
                    .iter()
                    .find(|m| u32::from(m.id) == id)
                    .map(|m| (g, m))
            })
            .unwrap();
        let colors = Quant::colors(8, 111 - mode.bits).unwrap();
        debug_assert_eq!(colors.levels, 256);
        data.extend(t.choice(Rate { grid, mode, colors }, Format::Rgba, NO_SPLIT, 0));
    }
    // Class bits in the shader represent chroma and non-opaque alpha.
    // Scaled endpoints reuse the budgets of the next smaller class.
    let single = [2, 4, 6, 8].map(|n| rates(w, h, n, false, 1));
    let pair = [2, 4, 6, 8].map(|n| rates(w, h, n, false, 2));
    let formats: [(Format, Option<Format>, &[u32]); 4] = [
        (Format::Luminance, None, &[]),
        (Format::LuminanceAlpha, None, &[3]),
        (Format::Rgb, Some(Format::RgbScale), &[1, 0, 2]),
        (Format::Rgba, Some(Format::RgbScaleAlpha), &[3, 0, 1, 2]),
    ];
    for (class, (direct, scaled, channels)) in formats.into_iter().enumerate() {
        let dual = rates(w, h, direct.count(), true, 1);
        let mut regular = single[class].iter().copied().cycle();
        let mut splits = dual
            .iter()
            .flat_map(|&rate| channels.iter().map(move |&c| (c, rate)))
            .cycle();
        for trial in SCHEDULE {
            let choice = match (trial, scaled) {
                (Trial::Original, _) => [0; 8], // Lane zero reads the initial pass.
                (Trial::Pair(rank, bucket), _) => {
                    t.choice(pair[class][rank], direct, NO_SPLIT, bucket)
                }
                (Trial::Scale(rank), Some(format)) => {
                    t.choice(single[class - 1][rank], format, NO_SPLIT, 0)
                }
                (Trial::ScalePair(bucket), Some(format)) => {
                    t.choice(pair[class - 1][0], format, NO_SPLIT, bucket)
                }
                (Trial::Dual | Trial::ScalePair(_), _) if !channels.is_empty() => {
                    let (channel, rate) = splits.next().unwrap();
                    t.choice(rate, direct, channel, 0)
                }
                _ => t.choice(regular.next().unwrap(), direct, NO_SPLIT, 0),
            };
            data.extend(choice);
        }
    }
    data.extend(TRITS.iter().copied().map(u32::from));
    data.extend(QUINTS.iter().copied().map(u32::from));
    data.extend(t.tail);
    debug_assert!((data.len() * 4) as u64 <= MAX_BYTES);
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidate_tables_cover_every_footprint() {
        for (w, h) in crate::ptx::ASTC_BLOCK_SIZES {
            let words = tables(w, h);
            assert!((words.len() * 4) as u64 <= MAX_BYTES);
            let tail = &words[(3 + 4 * LANES) * 8 + TRITS.len() + QUINTS.len()..];
            assert!(tail[0] >= 4); // One seed in every search bucket.
            assert_eq!(tail[1], 3 + (w * h).div_ceil(32));
            assert!(2 + tail[0] * tail[1] < u32::from(u16::MAX));
        }
    }
}
