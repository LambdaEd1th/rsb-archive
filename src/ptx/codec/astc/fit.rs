//! Continuous color fit. The split component, if any, has its own independent
//! weights. The two planes still share a single endpoint ordering.

use super::{grid::MAX_PIXELS, partition::Partition};

pub(super) type Pixel = [f32; 4];
pub(super) type Lines = [[Pixel; 2]; 4];
pub(super) type Field = [[f32; MAX_PIXELS]; 2];
pub(super) type Infilled = [[u8; MAX_PIXELS]; 2];

#[derive(Default, Copy, Clone)]
struct Moments {
    count: f32,
    sum: Pixel,
    products: [Pixel; 4],
}

impl Moments {
    fn add(&mut self, p: Pixel) {
        self.count += 1.0;
        for i in 0..4 {
            self.sum[i] += p[i];
            for (j, &x) in p[..=i].iter().enumerate() {
                self.products[i][j] += p[i] * x;
            }
        }
    }

    // Rank-one covariance means a partition fits one pair of endpoints.
    // The trace and Frobenius norm estimate the energy off that line
    // without needing an eigensolve for every candidate seed.
    fn residual(&self) -> f32 {
        if self.count <= 1.0 {
            return 0.0;
        }
        let mut trace = 0.0;
        let mut norm = 0.0;
        for i in 0..4 {
            let mean = self.sum[i] / self.count;
            for j in 0..=i {
                let c = self.products[i][j] - mean * self.sum[j];
                if i == j {
                    trace += c;
                    norm += c * c;
                } else {
                    norm += 2.0 * c * c;
                }
            }
        }
        (trace - norm / trace.max(1.0)).max(0.0) + 0.002 * trace
    }

    fn line(&self, split: Option<usize>) -> (Pixel, Pixel) {
        let mean = self.sum.map(|v| v / self.count);
        let mut cov = [[0.0; 4]; 4];
        let mut axis = 0;
        for i in 0..4 {
            for j in 0..=i {
                if Some(i) != split && Some(j) != split {
                    let v = self.products[i][j] - self.sum[i] * mean[j];
                    cov[i][j] = v;
                    cov[j][i] = v;
                }
            }
            if cov[i][i] > cov[axis][axis] {
                axis = i;
            }
        }
        // A positive channel-range vector can be orthogonal to *all* of
        // the variation, for example when red rises exactly as green falls.
        // The largest variance column is nonzero for any varying block.
        let mut dir = cov[axis];
        for _ in 0..5 {
            let length = dot(dir, dir);
            if length <= 1e-10 {
                return (mean, [0.0; 4]);
            }
            let next = dir.map(|x| x / length.sqrt());
            dir = cov.map(|row| dot(row, next));
        }
        let length = dot(dir, dir).sqrt().max(1e-10);
        (mean, dir.map(|x| x / length))
    }
}

#[inline]
pub(super) fn dot(a: Pixel, b: Pixel) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}

pub(super) fn partition_cost(pixels: &[Pixel], masks: &[u64]) -> f32 {
    let n = pixels.len().min(64);
    let mut cost = 0.0;
    for &mask in masks {
        let mut subset = mask;
        let mut stats = Moments::default();
        while subset != 0 {
            let i = subset.trailing_zeros() as usize;
            stats.add(pixels[i * pixels.len() / n]);
            subset &= subset - 1;
        }
        cost += stats.residual();
    }
    cost
}

pub(super) fn principal_lines(pixels: &[Pixel], part: &Partition, split: Option<usize>) -> Lines {
    let mut stats = [Moments::default(); 4];
    for (i, &p) in pixels.iter().enumerate() {
        stats[part.at(i)].add(p);
    }
    let mut axes = [([0.0; 4], [0.0; 4]); 4];
    for k in 0..part.count {
        axes[k] = stats[k].line(split);
    }
    let mut lo = [[f32::INFINITY; 2]; 4];
    let mut hi = [[f32::NEG_INFINITY; 2]; 4];
    for (i, &p) in pixels.iter().enumerate() {
        let k = part.at(i);
        let (mean, dir) = axes[k];
        let v = dot(std::array::from_fn(|c| p[c] - mean[c]), dir);
        lo[k][0] = lo[k][0].min(v);
        hi[k][0] = hi[k][0].max(v);
        if let Some(c) = split {
            lo[k][1] = lo[k][1].min(p[c]);
            hi[k][1] = hi[k][1].max(p[c]);
        }
    }
    let mut lines = [[[0.0; 4]; 2]; 4];
    for k in 0..part.count {
        let (mean, dir) = axes[k];
        for (end, range) in [lo[k], hi[k]].into_iter().enumerate() {
            lines[k][end] = std::array::from_fn(|c| {
                if Some(c) == split {
                    range[1]
                } else {
                    (mean[c] + range[0] * dir[c]).clamp(0.0, 255.0)
                }
            });
        }
    }
    lines
}

/// Project against the *decoded* endpoints after quantization. This also
/// accounts for endpoint swaps caused by direct RGB's blue contraction bit.
pub(super) fn project(
    pixels: &[Pixel],
    part: &Partition,
    split: Option<usize>,
    lines: &Lines,
    field: &mut Field,
) {
    let mut axes = [[0.0; 4]; 4];
    let mut extra = [0.0; 4];
    for k in 0..part.count {
        let [lo, hi] = lines[k];
        let mut delta: Pixel = std::array::from_fn(|c| hi[c] - lo[c]);
        if let Some(c) = split {
            if delta[c].abs() > 1e-5 {
                extra[k] = 64.0 / delta[c];
            }
            delta[c] = 0.0;
        }
        let scale = 64.0 / dot(delta, delta).max(1e-8);
        axes[k] = delta.map(|v| v * scale);
    }
    for (i, &p) in pixels.iter().enumerate() {
        let k = part.at(i);
        let offset: Pixel = std::array::from_fn(|c| p[c] - lines[k][0][c]);
        field[0][i] = dot(axes[k], offset).clamp(0.0, 64.0);
        if let Some(c) = split {
            field[1][i] = (offset[c] * extra[k]).clamp(0.0, 64.0);
        }
    }
}

#[derive(Copy, Clone, Default)]
struct Equation {
    n: f32,
    sum: f32,
    sq: f32,
    color: Pixel,
    product: Pixel,
}

impl Equation {
    fn solve(&self, c: usize) -> Option<[f32; 2]> {
        let det = self.n * self.sq - self.sum * self.sum;
        if det < 1e-5 {
            return None;
        }
        let slope = (self.n * self.product[c] - self.sum * self.color[c]) / det;
        let lo = (self.color[c] - slope * self.sum) / self.n;
        Some([lo.clamp(0.0, 255.0), (lo + 64.0 * slope).clamp(0.0, 255.0)])
    }
}

pub(super) fn refit(
    pixels: &[Pixel],
    part: &Partition,
    split: Option<usize>,
    weights: &Infilled,
    lines: &mut Lines,
) {
    let mut equations = [[Equation::default(); 2]; 4];
    for (i, &pixel) in pixels.iter().enumerate() {
        let pair = &mut equations[part.at(i)];
        for plane in 0..=usize::from(split.is_some()) {
            let eq = &mut pair[plane];
            let v = f32::from(weights[plane][i]);
            eq.n += 1.0;
            eq.sum += v;
            eq.sq += v * v;
            for (c, &component) in pixel.iter().enumerate() {
                eq.color[c] += component;
                eq.product[c] += component * v;
            }
        }
    }
    for k in 0..part.count {
        for c in 0..4 {
            let eq = &equations[k][usize::from(Some(c) == split)];
            if let Some([a, b]) = eq.solve(c) {
                lines[k][0][c] = a;
                lines[k][1][c] = b;
            }
        }
    }
}
