use image::RgbaImage;

use super::{decode_etc1_block, encode_etc1_alpha_block, encode_etc1_block};
use crate::ptx::Rgba8Surface;
use crate::ptx::color::Rgba8;
use crate::ptx::error::{PtxError, Result};
use crate::ptx::payload::{etc1_plane_size, pixel_count};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Etc1Plane {
    Color,
    Alpha,
}

pub(crate) fn encode_plane(surface: Rgba8Surface<'_>, plane: Etc1Plane) -> Result<Vec<u8>> {
    let blocks_x = surface.width().div_ceil(4);
    let blocks_y = surface.height().div_ceil(4);
    let capacity = etc1_plane_size(surface.width(), surface.height())?;
    let mut output = Vec::with_capacity(capacity);
    for block_y in 0..blocks_y {
        for block_x in 0..blocks_x {
            let pixels = std::array::from_fn(|i| {
                // Edge blocks repeat the last valid texel on each axis.
                let x = (block_x * 4 + (i % 4) as u32).min(surface.width() - 1);
                let y = (block_y * 4 + (i / 4) as u32).min(surface.height() - 1);
                let [r, g, b, a] = surface.pixel(x, y);
                Rgba8::new(r, g, b, a)
            });
            let block = match plane {
                Etc1Plane::Color => encode_etc1_block(&pixels),
                Etc1Plane::Alpha => encode_etc1_alpha_block(&pixels),
            };
            output.extend_from_slice(&block.to_be_bytes());
        }
    }
    Ok(output)
}

fn blocks(data: &[u8], width: u32, height: u32) -> Result<&[[u8; 8]]> {
    let expected = etc1_plane_size(width, height)?;
    if data.len() != expected {
        return Err(PtxError::InvalidPayloadSize {
            format: crate::ptx::PtxFormat::Etc1,
            expected,
            actual: data.len(),
        });
    }
    Ok(data.as_chunks::<8>().0)
}

pub(crate) fn decode_plane(data: &[u8], width: u32, height: u32) -> Result<RgbaImage> {
    let blocks = blocks(data, width, height)?;
    let len = pixel_count(width, height)?
        .checked_mul(4)
        .ok_or(PtxError::DimensionsOverflow)?;
    let mut output = vec![0; len];
    visit_texels(blocks, width, height, |offset, pixel| {
        output[offset..offset + 4].copy_from_slice(&[pixel.r, pixel.g, pixel.b, pixel.a]);
    });
    RgbaImage::from_raw(width, height, output).ok_or(PtxError::DimensionsOverflow)
}

pub(crate) fn apply_etc1(image: &mut RgbaImage, alpha: &[u8]) -> Result<()> {
    let (width, height) = image.dimensions();
    let blocks = blocks(alpha, width, height)?;
    let output = image.as_mut();
    visit_texels(blocks, width, height, |offset, pixel| {
        output[offset + 3] = pixel.g;
    });
    Ok(())
}

fn visit_texels(blocks: &[[u8; 8]], width: u32, height: u32, mut write: impl FnMut(usize, Rgba8)) {
    let columns = width.div_ceil(4) as usize;
    for (index, &block) in blocks.iter().enumerate() {
        let left = (index % columns) as u32 * 4;
        let top = (index / columns) as u32 * 4;
        let mut decoded = [Rgba8::default(); 16];
        decode_etc1_block(u64::from_be_bytes(block), &mut decoded);
        for y in 0..(height - top).min(4) {
            let row = (top + y) as usize * width as usize + left as usize;
            for x in 0..(width - left).min(4) {
                // The ETC1 selector order is column-major within each block.
                write((row + x as usize) * 4, decoded[(x * 4 + y) as usize]);
            }
        }
    }
}
