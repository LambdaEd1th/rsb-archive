use super::ETC1_MODIFIERS;
use crate::ptx::Rgba8;

#[derive(Clone, Copy)]
struct Fit {
    bits: u64,
    error: u32,
}

impl Fit {
    const WORST: Self = Self {
        bits: 0,
        error: u32::MAX,
    };
}

/// Score the colors that the decoder can actually represent, including
/// clipping. Input pixels are row-major, ETC1 selector bits are column-major.
fn fit_half(pixels: &[Rgba8; 16], indices: [usize; 8], base: [i32; 3], table_shift: u32) -> Fit {
    let mut best = Fit::WORST;
    for (table, &[small, large]) in ETC1_MODIFIERS.iter().enumerate() {
        let options =
            [small, large, -small, -large].map(|delta| base.map(|x| (x + delta).clamp(0, 255)));
        let mut bits = (table as u64) << table_shift;
        let mut error = 0;
        for index in indices {
            let pixel = pixels[index];
            let mut minimum = u32::MAX;
            let mut choice = 0;
            for (selector, [r, g, b]) in options.into_iter().enumerate() {
                let dr = i32::from(pixel.r) - r;
                let dg = i32::from(pixel.g) - g;
                let db = i32::from(pixel.b) - b;
                let distance = (dr * dr + dg * dg + db * db) as u32;
                if distance < minimum {
                    minimum = distance;
                    choice = selector as u64;
                }
            }
            error += minimum;
            if error >= best.error {
                break;
            }
            let offset = (index % 4) * 4 + index / 4;
            bits |= ((choice & 1) | ((choice >> 1) << 16)) << offset;
        }
        if error < best.error {
            best = Fit { bits, error };
            if error == 0 {
                break;
            }
        }
    }
    best
}

fn fit_split(pixels: &[Rgba8; 16], flip: bool) -> Fit {
    let halves = if flip {
        [[0, 1, 2, 3, 4, 5, 6, 7], [8, 9, 10, 11, 12, 13, 14, 15]]
    } else {
        [[0, 1, 4, 5, 8, 9, 12, 13], [2, 3, 6, 7, 10, 11, 14, 15]]
    };
    let sums = halves.map(|indices| {
        let mut sum = [0i32; 3];
        for i in indices {
            let p: Rgba8 = pixels[i];
            sum[0] += i32::from(p.r);
            sum[1] += i32::from(p.g);
            sum[2] += i32::from(p.b);
        }
        sum
    });

    let mut best = Fit::WORST;
    for differential in [true, false] {
        let levels = if differential { 31 } else { 15 };
        // Each half sums eight channels in 0..=255. Round once when
        // quantizing the mean to four or five endpoint bits.
        let [first, second] = sums.map(|sum| sum.map(|x| (x * levels + 1020) / 2040));
        let mut header = u64::from(flip) << 32 | u64::from(differential) << 33;
        if differential && (0..3).any(|ch| !(-4..=3).contains(&(second[ch] - first[ch]))) {
            continue;
        }
        for ch in 0..3 {
            let field = if differential {
                (first[ch] << 3) | ((second[ch] - first[ch]) & 7)
            } else {
                (first[ch] << 4) | second[ch]
            };
            header |= (field as u64) << (56 - 8 * ch);
        }
        let expand = |v| {
            if differential {
                (v << 3) | (v >> 2)
            } else {
                v * 17
            }
        };
        let a = fit_half(pixels, halves[0], first.map(expand), 37);
        if a.error >= best.error {
            continue;
        }
        let b = fit_half(pixels, halves[1], second.map(expand), 34);
        let error = a.error + b.error;
        if error < best.error {
            best = Fit {
                bits: header | a.bits | b.bits,
                error,
            };
            if error == 0 {
                break;
            }
        }
    }
    best
}

/// Encode row-major texels using the top/bottom split.
pub fn vertical_etc1(colors: &[Rgba8; 16]) -> u64 {
    fit_split(colors, true).bits
}

/// Encode row-major RGB texels, searching both splits and endpoint modes.
pub fn gen_etc1(colors: &[Rgba8; 16]) -> u64 {
    let left_right = fit_split(colors, false);
    if left_right.error == 0 {
        return left_right.bits;
    }
    let top_bottom = fit_split(colors, true);
    if top_bottom.error < left_right.error {
        top_bottom.bits
    } else {
        left_right.bits
    }
}

/// Encode the alpha channel of row-major RGBA texels as grayscale ETC1.
pub fn encode_etc1_alpha_block(colors: &[Rgba8; 16]) -> u64 {
    gen_etc1(&colors.map(|p| Rgba8::new(p.a, p.a, p.a, 255)))
}
