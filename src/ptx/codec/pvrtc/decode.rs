use super::layout::{BILINEAR_FACTORS, WEIGHTS, get_morton_number_rect};
use super::packet::PvrTcPacket;
use crate::error::{Result, RsbError};
use crate::ptx::color::{Rgba8, RgbaI32};
use image::RgbaImage;

// PVRTC interpolates RGB555 and A4. Word A reserves bit zero for the
// modulation mode, so it has one fewer blue bit than word B.
fn endpoint(word: u32, is_a: bool) -> RgbaI32 {
    let word = (word & 0xffff) as i32;
    let expand4 = |v: i32| (v << 1) | (v >> 3);
    if word & 0x8000 != 0 {
        let blue = if is_a {
            (word & 30) | ((word >> 4) & 1)
        } else {
            word & 31
        };
        RgbaI32::new((word >> 10) & 31, (word >> 5) & 31, blue, 15)
    } else {
        let blue = if is_a {
            ((word & 14) << 1) | ((word >> 2) & 3)
        } else {
            expand4(word & 15)
        };
        RgbaI32::new(
            expand4((word >> 8) & 15),
            expand4((word >> 4) & 15),
            blue,
            (word >> 11) & 14,
        )
    }
}

fn interpolate(colors: &[RgbaI32; 4], weights: [u8; 4]) -> RgbaI32 {
    let sum = colors[0] * i32::from(weights[0])
        + colors[1] * i32::from(weights[1])
        + colors[2] * i32::from(weights[2])
        + colors[3] * i32::from(weights[3]);
    // Preserve the four fractional bits through bilinear filtering. Expand
    // to eight bits only here, before blending the two endpoint planes.
    let rgb = |v: i32| (v >> 1) + (v >> 6);
    RgbaI32::new(rgb(sum.r), rgb(sum.g), rgb(sum.b), sum.a + (sum.a >> 4))
}

pub fn decode_4bpp(packets: &[PvrTcPacket], width: i32) -> Vec<Rgba8> {
    let mut result = vec![Rgba8::default(); (width * width) as usize];
    decode_4bpp_rect(width, width, |i| packets[i], |i, pixel| result[i] = pixel);
    result
}

fn decode_4bpp_rect(
    width: i32,
    height: i32,
    packet: impl Fn(usize) -> PvrTcPacket,
    mut write: impl FnMut(usize, Rgba8),
) {
    let blocks_x = width / 4;
    let blocks_y = height / 4;
    let at = |x, y| packet(get_morton_number_rect(x, y, blocks_x, blocks_y));
    // Visit the square between four block centers. Its sixteen pixels all
    // interpolate the same endpoints, including across the texture seam.
    for by in 0..blocks_y {
        let next_y = (by + 1) & (blocks_y - 1);
        for bx in 0..blocks_x {
            let next_x = (bx + 1) & (blocks_x - 1);
            let tile = [
                at(bx, by),
                at(next_x, by),
                at(bx, next_y),
                at(next_x, next_y),
            ];
            let plane_a = tile.map(|p| endpoint((p.pvr_tc_word >> 32) as u32, true));
            let plane_b = tile.map(|p| endpoint((p.pvr_tc_word >> 48) as u32, false));
            for dy in 0..4 {
                let y = (by * 4 + 2 + dy) & (height - 1);
                for dx in 0..4 {
                    let x = (bx * 4 + 2 + dx) & (width - 1);
                    let index = ((y & 3) * 4 + (x & 3)) as usize;
                    let packet = tile[(dy / 2 * 2 + dx / 2) as usize];
                    let selector = (packet.modulation_data() >> (index * 2)) & 3;
                    let offset =
                        usize::from(packet.use_punchthrough_alpha()) * 16 + selector as usize * 4;
                    let weights = &WEIGHTS[offset..offset + 4];
                    let a = interpolate(&plane_a, BILINEAR_FACTORS[index]);
                    let b = interpolate(&plane_b, BILINEAR_FACTORS[index]);
                    let color = a * i32::from(weights[0]) + b * i32::from(weights[1]);
                    let alpha = a.a * i32::from(weights[2]) + b.a * i32::from(weights[3]);
                    let target = y as usize * width as usize + x as usize;
                    write(
                        target,
                        Rgba8::new(
                            (color.r >> 3) as u8,
                            (color.g >> 3) as u8,
                            (color.b >> 3) as u8,
                            (alpha >> 3) as u8,
                        ),
                    );
                }
            }
        }
    }
}

/// Decodes PVRTC1 4bpp into canonical RGBA8 pixels.
pub fn decode_pvrtc_4bpp_rgba8(data: &[u8], width: u32, height: u32) -> Result<RgbaImage> {
    let required = crate::ptx::payload::pvrtc_plane_size(width, height)
        .map_err(|error| RsbError::DeserializationError(error.to_string()))?;
    if data.len() < required {
        return Err(RsbError::DeserializationError(
            "Insufficient data for PVRTC".into(),
        ));
    }
    let bytes = required
        .checked_mul(8)
        .ok_or_else(|| RsbError::DeserializationError("PVRTC dimensions overflow".into()))?;
    let mut rgba = vec![0u8; bytes];
    let packets = data.as_chunks::<8>().0;
    decode_4bpp_rect(
        width as i32,
        height as i32,
        |i| PvrTcPacket::new(u64::from_le_bytes(packets[i])),
        |i, p| {
            rgba[i * 4..i * 4 + 4].copy_from_slice(&[p.r, p.g, p.b, p.a]);
        },
    );
    RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| RsbError::DeserializationError("PVRTC dimensions overflow".into()))
}

/// Decodes PVRTC1 4bpp plus an A8 plane into canonical RGBA8 pixels.
pub fn decode_pvrtc_4bpp_a8_rgba8(
    data_pvrtc: &[u8],
    data_alpha: &[u8],
    width: u32,
    height: u32,
) -> Result<RgbaImage> {
    let mut image = decode_pvrtc_4bpp_rgba8(data_pvrtc, width, height)?;

    if data_alpha.len() < image.as_raw().len() / 4 {
        return Err(RsbError::DeserializationError(
            "Insufficient alpha data for PVRTC+A8".into(),
        ));
    }

    for (pixel, &alpha) in image.pixels_mut().zip(data_alpha) {
        pixel[3] = alpha;
    }
    Ok(image)
}
