use super::{
    AstcQuality,
    decoder_core::interpolate,
    fit::{self, Field, Infilled, Lines, Pixel},
    grid::{self, Grid, MAX_PIXELS, MAX_WEIGHTS, Mode, Weights},
    pack::{Endpoints, Format, Formats, Layout},
    partition::{self, Partition},
    sequence::Quant,
};

/// Higher presets keep the same candidate ordering and expand the search.
/// Each refinement competes with the original quantized fit.
#[derive(Clone, Copy)]
struct Budget {
    modes: usize,
    alternatives: usize,
    planes: usize,
    partitions: [usize; 3],
    refinements: usize,
}

impl Budget {
    fn new(quality: AstcQuality) -> Self {
        let (modes, alternatives, planes, partitions, refinements) = match quality.get() {
            0..=9 => (1, 0, 0, [0, 0, 0], 0),
            10..=34 => (3, 1, 1, [0, 0, 0], 1),
            35..=74 => (7, 3, 2, [3, 2, 1], 2),
            75..=98 => (10, 4, 3, [5, 2, 1], 3),
            99 => (16, 6, 4, [10, 5, 2], 4),
            _ => (32, 10, 4, [24, 12, 6], 6),
        };
        Self {
            modes,
            alternatives,
            planes,
            partitions,
            refinements,
        }
    }
}

pub(super) struct Search {
    width: u32,
    height: u32,
    grids: &'static [Grid],
    budget: Budget,
}

struct Block<'a> {
    source: &'a [[u8; 4]],
    valid_width: usize,
    stride: usize,
    pixels: &'a [Pixel],
    opaque: bool,
    grey: bool,
}

impl Block<'_> {
    fn format(&self) -> Format {
        match (self.grey, self.opaque) {
            (true, true) => Format::Luminance,
            (true, false) => Format::LuminanceAlpha,
            (false, true) => Format::Rgb,
            (false, false) => Format::Rgba,
        }
    }

    fn scale_format(&self) -> Format {
        if self.opaque {
            Format::RgbScale
        } else {
            Format::RgbScaleAlpha
        }
    }
}

struct Best {
    error: u64,
    data: [u8; 16],
}

#[derive(Clone, Copy)]
struct Choice {
    cost: f32,
    grid: &'static Grid,
    mode: &'static Mode,
    colors: &'static Quant,
}

struct Shortlist {
    format: Formats,
    limit: usize,
    choices: [Option<Choice>; 32],
}

impl Shortlist {
    fn cutoff(&self) -> f32 {
        self.choices[self.limit - 1].map_or(f32::INFINITY, |v| v.cost)
    }

    fn add(&mut self, choice: Choice) {
        let pos = self.choices[..self.limit]
            .partition_point(|c| c.is_some_and(|v| v.cost <= choice.cost));
        self.choices.copy_within(pos..self.limit - 1, pos + 1);
        self.choices[pos] = Some(choice);
    }
}

struct Model<'a> {
    part: &'a Partition,
    split: Option<usize>,
    lines: Lines,
}

impl Model<'_> {
    fn fields(&self, pixels: &[Pixel]) -> (Field, [f32; 2]) {
        let mut field = [[0.0; MAX_PIXELS]; 2];
        fit::project(pixels, self.part, self.split, &self.lines, &mut field);
        let mut scale = [0.0; 2];
        for &[a, b] in &self.lines[..self.part.count] {
            for c in 0..4 {
                let plane = usize::from(self.split == Some(c));
                let diff = b[c] - a[c];
                scale[plane] += diff * diff;
            }
        }
        (field, scale.map(|s| s / (4096.0 * self.part.count as f32)))
    }
}

impl Search {
    pub fn new(width: u32, height: u32, quality: AstcQuality) -> Self {
        Self {
            width,
            height,
            grids: grid::grids(width, height),
            budget: Budget::new(quality),
        }
    }

    pub fn encode(&self, source: &[[u8; 4]], valid_width: usize, valid_height: usize) -> [u8; 16] {
        let mut pixels = [[0.0; 4]; MAX_PIXELS];
        let mut opaque = true;
        let mut grey = true;
        let mut varies = [false; 4];
        for (i, &p) in source.iter().enumerate() {
            pixels[i] = p.map(f32::from);
            opaque &= p[3] == 255;
            grey &= p[0] == p[1] && p[1] == p[2];
            for c in 0..4 {
                varies[c] |= p[c] != source[0][c];
            }
        }
        let pixels = &pixels[..source.len()];
        let block = Block {
            // Replicated padding participates in grid fitting but must not
            // outweigh real texels when comparing competing encodings.
            source: &source[..valid_height * self.width as usize],
            valid_width,
            stride: self.width as usize,
            pixels,
            opaque,
            grey,
        };
        let mut best = Best {
            error: u64::MAX,
            data: [0; 16],
        };
        let single = &Partition::SINGLE;
        let model = self.model(&block, single, None, self.budget.modes, &mut best);
        debug_assert_ne!(best.error, u64::MAX);
        if best.error == 0 || self.budget.alternatives == 0 {
            return best.data;
        }

        // Try independent channels in descending order of residual energy.
        let [a, b] = model.lines[0];
        let axis: Pixel = std::array::from_fn(|i| b[i] - a[i]);
        let inverse = 1.0 / fit::dot(axis, axis).max(1e-6);
        let mut residual = [0.0; 4];
        for &p in pixels {
            let d: Pixel = std::array::from_fn(|i| p[i] - a[i]);
            let t = fit::dot(d, axis) * inverse;
            for c in 0..4 {
                let r = d[c] - t * axis[c];
                residual[c] += r * r;
            }
        }
        let mut channels = [3, 0, 1, 2];
        channels.sort_by(|&l, &r| residual[r].total_cmp(&residual[l]));
        for c in channels
            .into_iter()
            .filter(|&c| varies[c])
            .take(self.budget.planes)
        {
            if residual[c] < 0.01 {
                continue;
            }
            self.model(&block, single, Some(c), self.budget.alternatives, &mut best);
            if best.error == 0 {
                return best.data;
            }
        }

        for (i, &limit) in self.budget.partitions.iter().enumerate() {
            let count = i + 2;
            if limit == 0 || (count == 4 && !grey && !opaque) {
                continue;
            }
            for part in partition::candidates(self.width, self.height, pixels, count, limit) {
                self.model(&block, &part, None, self.budget.alternatives, &mut best);
                if best.error == 0 {
                    return best.data;
                }
            }
        }
        best.data
    }

    fn model<'a>(
        &self,
        block: &Block<'_>,
        part: &'a Partition,
        split: Option<usize>,
        limit: usize,
        best: &mut Best,
    ) -> Model<'a> {
        let mut lines = fit::principal_lines(block.pixels, part, split);
        for pair in &mut lines[..part.count] {
            if pair[0][..3].iter().sum::<f32>() > pair[1][..3].iter().sum::<f32>() {
                pair.swap(0, 1);
            }
        }
        let model = Model { part, split, lines };
        let main = Formats::shared(block.format(), part.count);
        let alternate = Formats::shared(block.scale_format(), part.count);
        let adaptive = if part.count > 1 {
            Formats::adaptive(&lines, part.count)
        } else {
            main
        };
        let mut formats = [Some(main), None, None];
        if !block.grey && self.budget.alternatives != 0 && split.is_none() {
            formats[1] = Some(alternate);
        }
        if !formats.contains(&Some(adaptive)) {
            formats[2] = Some(adaptive);
        }
        let mut plans = formats.map(|format| {
            format.filter(|f| f.values <= 18).map(|format| Shortlist {
                format,
                limit: if format == main {
                    limit
                } else {
                    self.budget.alternatives.min(limit)
                },
                choices: [None; 32],
            })
        });
        self.rank(&model, block.pixels, &mut plans);
        for plan in plans.iter().flatten() {
            let format = plan.format;
            let deltas = format.deltas(&lines, part.count);
            for choice in plan.choices[..plan.limit].iter().flatten() {
                let layout = Layout {
                    mode: choice.mode,
                    colors: choice.colors,
                    format,
                    split,
                };
                self.refine(block, &model, choice.grid, &layout, best);
                if best.error != 0
                    && choice.colors.levels < 256
                    && let Some(format) = deltas
                {
                    self.refine(
                        block,
                        &model,
                        choice.grid,
                        &Layout { format, ..layout },
                        best,
                    );
                }
                if best.error == 0 {
                    return model;
                }
            }
        }
        model
    }

    /// Reuse each grid projection and weight-error estimate across all
    /// endpoint formats. Only shortlisted combinations get the full fit.
    fn rank(&self, model: &Model<'_>, pixels: &[Pixel], plans: &mut [Option<Shortlist>]) {
        let (ideal, scale) = model.fields(pixels);
        let len = pixels.len();
        let dual = model.split.is_some();
        let planes = 1 + usize::from(dual);
        let available = if model.part.count == 1 { 111 } else { 99 } - 2 * u32::from(dual);
        let mut projected = [[0.0; MAX_WEIGHTS]; 2];
        for grid in self.grids {
            if grid.len() * planes > MAX_WEIGHTS {
                continue;
            }
            let mut spatial = 0.0;
            for p in 0..planes {
                spatial += grid.project(&ideal[p][..len], &mut projected[p]) * scale[p];
            }
            if plans.iter().flatten().all(|plan| spatial >= plan.cutoff()) {
                continue;
            }
            for mode in &grid.modes {
                if mode.dual != dual {
                    continue;
                }
                let mut weight_cost = None;
                for plan in plans.iter_mut().flatten() {
                    let format = plan.format;
                    let Some(bits) = available.checked_sub(mode.bits + format.extra) else {
                        continue;
                    };
                    let Some(colors) = Quant::colors(format.values, bits) else {
                        continue;
                    };
                    let step = 255.0 / (colors.levels - 1) as f32;
                    let cost = spatial + (step * step - 1.0) * len as f32 * 0.16;
                    if cost >= plan.cutoff() {
                        continue;
                    }
                    let loss = weight_cost.get_or_insert_with(|| {
                        let mut total = 0.0;
                        for plane in 0..planes {
                            let mut sum = 0.0;
                            for &v in &projected[plane][..grid.len()] {
                                let diff = v - f32::from(mode.quant.nearest(v.round() as u8));
                                sum += diff * diff;
                            }
                            total += scale[plane] * sum * len as f32 / grid.len() as f32;
                        }
                        total
                    });
                    let cost = cost + *loss;
                    if cost < plan.cutoff() {
                        plan.add(Choice {
                            grid,
                            mode,
                            colors,
                            cost,
                        });
                    }
                }
            }
        }
    }

    fn refine(
        &self,
        block: &Block<'_>,
        model: &Model<'_>,
        grid: &Grid,
        layout: &Layout<'_>,
        best: &mut Best,
    ) {
        let part = model.part;
        let split = model.split;
        let n = block.pixels.len();
        let mut lines = model.lines;
        let mut previous = None;
        let mut field: Field = [[0.0; MAX_PIXELS]; 2];
        let mut weights: [Weights; 2] = [[0; MAX_WEIGHTS]; 2];
        let mut infilled: Infilled = [[0; MAX_PIXELS]; 2];
        for round in 0..=self.budget.refinements {
            let endpoints = Endpoints::new(&lines, part.count, layout.format, layout.colors);
            if previous == Some(endpoints.decoded) {
                break;
            }
            previous = Some(endpoints.decoded);
            lines = endpoints.lines();
            fit::project(block.pixels, part, split, &lines, &mut field);
            let mut projected = [0.0; MAX_WEIGHTS];
            for plane in 0..=usize::from(split.is_some()) {
                grid.project(&field[plane][..n], &mut projected);
                for (w, &value) in weights[plane][..grid.len()].iter_mut().zip(&projected) {
                    *w = layout.mode.quant.nearest(value.round() as u8);
                }
                grid.infill(&weights[plane], &mut infilled[plane][..n]);
            }
            let error = score(block, part, split, &endpoints, &infilled, best.error);
            if error < best.error {
                best.error = error;
                best.data = layout.pack(part, &endpoints, &weights, grid.len());
                if error == 0 {
                    return;
                }
            }
            if round < self.budget.refinements {
                fit::refit(block.pixels, part, split, &infilled, &mut lines);
            }
        }
    }
}

fn score(
    block: &Block<'_>,
    part: &Partition,
    split: Option<usize>,
    endpoints: &Endpoints,
    weights: &Infilled,
    cutoff: u64,
) -> u64 {
    let mut error = 0;
    let planes: [usize; 4] = std::array::from_fn(|c| usize::from(Some(c) == split));
    for (i, p) in block.source.iter().enumerate() {
        if block.valid_width != block.stride && i % block.stride >= block.valid_width {
            continue;
        }
        let [a, b] = endpoints.decoded[part.at(i)];
        let mut rgb = 0;
        let mut alpha = 0;
        for c in 0..4 {
            let v = interpolate(a[c], b[c], u32::from(weights[planes[c]][i]));
            let d = i32::from(p[c]) - i32::from(v);
            if c < 3 {
                rgb += d * d;
            } else {
                alpha = d * d;
            }
        }
        // Retain hidden RGB while favoring visible colors and alpha edges.
        error += ((64 + i32::from(p[3])) * rgb + 384 * alpha) as u64;
        if error >= cutoff {
            break;
        }
    }
    error
}
