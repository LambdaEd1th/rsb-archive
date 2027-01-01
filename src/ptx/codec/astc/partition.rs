//! Match color clusters to ASTC's procedural partition seeds. Matching uses
//! at most 64 sample points. The subsequent fit scores every texel.

use super::{ASTC_BLOCK_SIZES, decoder_core::select_2d_partition, grid::MAX_PIXELS};
use std::{collections::BTreeSet, sync::OnceLock};

pub(super) const MAX_TRIALS: usize = 24;

pub(super) struct Partition {
    pub count: usize,
    pub seed: u32,
    pub labels: [u8; MAX_PIXELS],
}

impl Partition {
    pub const SINGLE: Self = Self {
        count: 1,
        seed: 0,
        labels: [0; MAX_PIXELS],
    };

    fn new(w: u32, h: u32, count: usize, seed: u32) -> Self {
        let mut labels = [0; MAX_PIXELS];
        for i in 0..w * h {
            labels[i as usize] = select_2d_partition(seed, i % w, i / w, count, w * h < 32) as u8;
        }
        Self {
            count,
            seed,
            labels,
        }
    }

    #[inline]
    pub fn at(&self, i: usize) -> usize {
        self.labels[i] as usize
    }
}

type Masks = [u64; 4];

fn masks(labels: &[u8]) -> Masks {
    let mut masks = [0; 4];
    let n = labels.len().min(64);
    for i in 0..n {
        masks[labels[i * labels.len() / n] as usize] |= 1 << i;
    }
    masks
}

struct Pattern {
    bits: Masks,
    seed: u32,
}

fn patterns(w: u32, h: u32, count: usize) -> &'static [Pattern] {
    static TABLES: [[OnceLock<Vec<Pattern>>; 3]; ASTC_BLOCK_SIZES.len()] =
        [const { [const { OnceLock::new() }; 3] }; ASTC_BLOCK_SIZES.len()];
    let index = ASTC_BLOCK_SIZES
        .iter()
        .position(|&size| size == (w, h))
        .expect("validated footprint");
    TABLES[index][count - 2].get_or_init(|| {
        let mut known = BTreeSet::new();
        let mut patterns = Vec::new();
        for seed in 0..1024 {
            let part = Partition::new(w, h, count, seed);
            let mut bits = masks(&part.labels[..(w * h) as usize]);
            bits[..count].sort_unstable();
            if bits[0] != 0 && known.insert(bits) {
                patterns.push(Pattern { bits, seed });
            }
        }
        patterns
    })
}

// Each GPU record contains the two-partition seed, a 64-sample mask
// for comparison and the exact label of every texel for the winning fit.
// Inverting both labels gives the same mask distance.
#[cfg(feature = "gpu-core")]
pub(super) fn append_gpu_patterns(w: u32, h: u32, words: &mut Vec<u32>) {
    let patterns = patterns(w, h, 2);
    words.extend([patterns.len() as u32, 3 + (w * h).div_ceil(32)]);
    for pattern in patterns {
        let mask = pattern.bits[0];
        words.extend([pattern.seed << 13, mask as u32, (mask >> 32) as u32]);
        let part = Partition::new(w, h, 2, pattern.seed);
        for chunk in part.labels[..(w * h) as usize].chunks(32) {
            words.push(
                chunk
                    .iter()
                    .rev()
                    .fold(0, |word, &b| (word << 1) | u32::from(b)),
            );
        }
    }
}

#[inline]
fn distance(a: [f32; 4], b: [f32; 4]) -> f32 {
    let mut score = 0.0;
    for i in 0..4 {
        score += (a[i] - b[i]) * (a[i] - b[i]);
    }
    score
}

fn cluster(pixels: &[[f32; 4]], count: usize) -> Option<Masks> {
    // Farthest-point seeding is deterministic even when two axes have
    // the same range or an equal and opposite color change.
    let mut centers = [pixels[0]; 4];
    let mut nearest = [f32::INFINITY; MAX_PIXELS];
    for c in 1..count {
        let mut max = 0.0;
        for (i, &p) in pixels.iter().enumerate() {
            nearest[i] = nearest[i].min(distance(p, centers[c - 1]));
            if nearest[i] > max {
                max = nearest[i];
                centers[c] = p;
            }
        }
        if max == 0.0 {
            return None;
        }
    }
    let mut labels = [0u8; MAX_PIXELS];
    for _ in 0..2 {
        let mut sums = [[0.0; 4]; 4];
        let mut sizes = [0u32; 4];
        for (i, &p) in pixels.iter().enumerate() {
            let mut best = 0;
            let mut score = f32::INFINITY;
            for (k, &center) in centers[..count].iter().enumerate() {
                let error = distance(p, center);
                if error < score {
                    score = error;
                    best = k;
                }
            }
            labels[i] = best as u8;
            sizes[best] += 1;
            for (s, v) in sums[best].iter_mut().zip(p) {
                *s += v;
            }
        }
        for c in 0..count {
            if sizes[c] != 0 {
                centers[c] = sums[c].map(|v| v / sizes[c] as f32);
            }
        }
    }
    Some(masks(&labels[..pixels.len()]))
}

fn mismatch(a: Masks, b: Masks, count: usize, n: u32) -> u32 {
    if count == 2 {
        let different = (a[0] ^ b[0]).count_ones();
        return different.min(n - different);
    }
    // Match without assuming a particular numeric order of the labels.
    let mut hits = 0;
    for &mask in &a[..count] {
        hits += b[..count]
            .iter()
            .map(|&v| (mask & v).count_ones())
            .max()
            .unwrap();
    }
    n - hits
}

pub(super) fn candidates(
    w: u32,
    h: u32,
    pixels: &[[f32; 4]],
    count: usize,
    limit: usize,
) -> impl Iterator<Item = Partition> {
    let mut best = [(u32::MAX, 0usize); MAX_TRIALS];
    let table = patterns(w, h, count);
    if limit > 0
        && let Some(target) = cluster(pixels, count)
    {
        for (index, pattern) in table.iter().enumerate() {
            let cost = mismatch(target, pattern.bits, count, pixels.len().min(64) as u32);
            if cost < best[MAX_TRIALS - 1].0 {
                let pos = best.partition_point(|&(v, _)| v <= cost);
                best.copy_within(pos..MAX_TRIALS - 1, pos + 1);
                best[pos] = (cost, index);
            }
        }
    }
    let mut ranked = best.map(|(cost, index)| {
        if cost == u32::MAX {
            return (f32::INFINITY, 0);
        }
        let pattern = &table[index];
        (
            super::fit::partition_cost(pixels, &pattern.bits[..count]),
            pattern.seed,
        )
    });
    ranked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    ranked
        .into_iter()
        .take(limit)
        .take_while(|(score, _)| score.is_finite())
        .map(move |(_, seed)| Partition::new(w, h, count, seed))
}
