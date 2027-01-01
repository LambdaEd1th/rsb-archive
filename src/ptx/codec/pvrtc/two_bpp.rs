//! PVRTC1 2 bpp. Each 8×4 word either stores one bit per texel or
//! two-bit weights on a checkerboard, interpolating the other half.
use super::{PvrtcWord, decode::endpoint, layout::get_morton_number_rect};
use crate::ptx::{Rgba8, Rgba8Surface, RgbaI32};
use crate::{Result, RsbError};
use image::RgbaImage;

const WEIGHTS: [i32; 4] = [0, 3, 5, 8];
const VERTICAL: u32 = 1 << 20;

fn stored(word: PvrtcWord, pos: u32) -> i32 {
    let bits = word.modulation_data();
    if !word.mode_bit() {
        return ((bits >> pos) & 1) as i32 * 8;
    }
    let shift = pos & !1;
    // Bits 0 and (only for directional modes) 20 signal the interpolation
    // mode. Their texels repeat the remaining high bit of the selector.
    let code = if shift == 0 || (shift == 20 && bits & 1 != 0) {
        ((bits >> (shift + 1)) & 1) * 3
    } else {
        (bits >> shift) & 3
    };
    WEIGHTS[code as usize]
}

fn weight(tile: &[PvrtcWord; 4], x: u32, y: u32) -> i32 {
    let at = |x: u32, y: u32| tile[((y / 4) * 2 + x / 8) as usize];
    let sample = |x, y| stored(at(x, y), (y & 3) * 8 + (x & 7));
    let current = at(x, y);
    if !current.mode_bit() || (x ^ y) & 1 == 0 {
        return sample(x, y);
    }
    // x is in 4..12 and y in 2..6, so the neighboring samples are always
    // in these four words, including across a wrapped texture boundary.
    let h = || sample(x - 1, y) + sample(x + 1, y);
    let v = || sample(x, y - 1) + sample(x, y + 1);
    match current.modulation_data() & (VERTICAL | 1) {
        1 => (h() + 1) / 2,
        bits if bits & 1 != 0 => (v() + 1) / 2,
        _ => (h() + v() + 2) / 4,
    }
}

// Interpolate the 5-bit RGB and 4-bit alpha planes before expanding them.
fn interpolate(p: &[RgbaI32; 4], x: i32, y: i32) -> RgbaI32 {
    let top = p[0] * (8 - x) + p[1] * x;
    let bottom = p[2] * (8 - x) + p[3] * x;
    let sum = top * (4 - y) + bottom * y;
    let rgb = |v: i32| (v >> 2) + (v >> 7);
    RgbaI32::new(
        rgb(sum.r),
        rgb(sum.g),
        rgb(sum.b),
        (sum.a >> 1) + (sum.a >> 5),
    )
}

struct Texel {
    word: usize,
    x: u32,
    y: u32,
    tile_x: u32,
    tile_y: u32,
    a: RgbaI32,
    b: RgbaI32,
}

/// Visit each texel once, sharing four endpoint decodes across 32 pixels.
fn visit(
    width: u32,
    height: u32,
    read: impl Fn(usize) -> PvrtcWord,
    mut pixel: impl FnMut(&[PvrtcWord; 4], Texel),
) {
    let (cols, rows) = ((width / 8) as i32, (height / 4) as i32);
    let at = |x, y| get_morton_number_rect(x & (cols - 1), y & (rows - 1), cols, rows);
    for by in 0..rows {
        for bx in 0..cols {
            let indices = [
                at(bx, by),
                at(bx + 1, by),
                at(bx, by + 1),
                at(bx + 1, by + 1),
            ];
            let words = indices.map(&read);
            let a = words.map(|w| endpoint((w.bits >> 32) as u32, true));
            let b = words.map(|w| endpoint((w.bits >> 48) as u32, false));
            for dy in 0..4 {
                let y = (by as u32 * 4 + 2 + dy) & (height - 1);
                for dx in 0..8 {
                    let x = (bx as u32 * 8 + 4 + dx) & (width - 1);
                    let i = indices[(dy / 2 * 2 + dx / 4) as usize];
                    pixel(
                        &words,
                        Texel {
                            word: i,
                            x,
                            y,
                            tile_x: dx + 4,
                            tile_y: dy + 2,
                            a: interpolate(&a, dx as i32, dy as i32),
                            b: interpolate(&b, dx as i32, dy as i32),
                        },
                    );
                }
            }
        }
    }
}

/// Decode the 2 bpp color plane, including direct, horizontal, vertical and
/// four-neighbor modulation. The output is straight-alpha RGBA8.
pub fn decode_pvrtc_2bpp_rgba8(data: &[u8], width: u32, height: u32) -> Result<RgbaImage> {
    let required = crate::ptx::payload::pvrtc2_plane_size(width, height)
        .map_err(|e| RsbError::DeserializationError(e.to_string()))?;
    let words = data
        .get(..required)
        .ok_or_else(|| RsbError::DeserializationError("truncated PVRTC1 2 bpp plane".into()))?
        .as_chunks::<8>()
        .0;
    let mut image = RgbaImage::new(width, height);
    visit(
        width,
        height,
        |i| PvrtcWord::new(u64::from_le_bytes(words[i])),
        |tile, p| {
            let w = weight(tile, p.tile_x, p.tile_y);
            let c = p.a * (8 - w) + p.b * w;
            image.put_pixel(
                p.x,
                p.y,
                image::Rgba([
                    (c.r >> 3) as u8,
                    (c.g >> 3) as u8,
                    (c.b >> 3) as u8,
                    (c.a >> 3) as u8,
                ]),
            );
        },
    );
    Ok(image)
}

fn rgba([r, g, b, a]: [u8; 4]) -> RgbaI32 {
    RgbaI32::new(r.into(), g.into(), b.into(), a.into())
}

fn distance(a: RgbaI32, b: RgbaI32) -> i32 {
    let delta = a - b;
    delta.dot(delta)
}

// Two-level regions favor one independent bit per texel. For gradients,
// interpolate along the smoother axis, or both axes for comparable variation.
fn endpoints(pixels: &[[u8; 4]; 32], include_alpha: bool) -> PvrtcWord {
    let mut low = [255; 4];
    let mut high = [0; 4];
    for p in pixels {
        for c in 0..4 {
            low[c] = low[c].min(p[c]);
            high[c] = high[c].max(p[c]);
        }
    }
    let mut direct_error = 0;
    let mut horizontal = 0;
    let mut vertical = 0;
    for (i, &p) in pixels.iter().enumerate() {
        let color = rgba(p);
        direct_error += distance(color, rgba(low)).min(distance(color, rgba(high)));
        if i % 8 != 0 {
            horizontal += distance(color, rgba(pixels[i - 1]));
        }
        if i >= 8 {
            vertical += distance(color, rgba(pixels[i - 8]));
        }
    }
    let mut word = PvrtcWord::default();
    if direct_error > distance(rgba(low), rgba(high)) {
        word.set_mode_bit(true);
        let mode = if horizontal * 2 < vertical {
            1
        } else if vertical * 2 < horizontal {
            1 | VERTICAL
        } else {
            0
        };
        word.set_modulation_data(mode);
    }
    let color = |[r, g, b, a]: [u8; 4]| Rgba8::new(r, g, b, a);
    word.set_color_a_rgba(color(low), include_alpha);
    word.set_color_b_rgba(color(high), include_alpha);
    word
}

/// Encode PVRTC1 RGBA 2 bpp in rectangular Morton order. Choose the mode
/// before fitting selectors against the actual wrapped endpoint planes.
pub fn encode_pvrtc_2bpp_rgba8(surface: Rgba8Surface<'_>, include_alpha: bool) -> Result<Vec<u8>> {
    let (width, height) = (surface.width(), surface.height());
    let length = crate::ptx::payload::pvrtc2_plane_size(width, height)
        .map_err(|e| RsbError::Other(e.to_string()))?;
    let (cols, rows) = ((width / 8) as i32, (height / 4) as i32);
    let source = |x, y| {
        let mut pixel = surface.pixel(x, y);
        if !include_alpha {
            pixel[3] = 255;
        }
        pixel
    };
    let mut words = vec![PvrtcWord::default(); length / 8];
    for by in 0..rows {
        for bx in 0..cols {
            let pixels = std::array::from_fn(|i| {
                source(bx as u32 * 8 + i as u32 % 8, by as u32 * 4 + i as u32 / 8)
            });
            words[get_morton_number_rect(bx, by, cols, rows)] = endpoints(&pixels, include_alpha);
        }
    }
    let mut modulation: Vec<_> = words.iter().map(PvrtcWord::modulation_data).collect();
    visit(
        width,
        height,
        |i| words[i],
        |_,
         Texel {
             word: i,
             x,
             y,
             a,
             b,
             ..
         }| {
            let interpolated = words[i].mode_bit();
            if interpolated && (x ^ y) & 1 != 0 {
                return;
            }
            let pos = (y & 3) * 8 + (x & 7);
            let direction = b - a;
            let projection = (rgba(source(x, y)) - a).dot(direction) * 16;
            let span = direction.dot(direction);
            if !interpolated {
                modulation[i] |= u32::from(projection > 8 * span) << pos;
            } else {
                let shift = pos & !1;
                if shift == 0 || (shift == 20 && modulation[i] & 1 != 0) {
                    modulation[i] |= u32::from(projection > 8 * span) << (shift + 1);
                } else {
                    let selector = u32::from(projection > 3 * span)
                        + u32::from(projection > 8 * span)
                        + u32::from(projection > 13 * span);
                    modulation[i] |= selector << shift;
                }
            }
        },
    );
    let mut output = Vec::with_capacity(length);
    for (mut word, bits) in words.into_iter().zip(modulation) {
        word.set_modulation_data(bits);
        output.extend_from_slice(&word.bits.to_le_bytes());
    }
    Ok(output)
}
