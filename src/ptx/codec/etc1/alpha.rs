use image::RgbaImage;

use super::palette::decode_palette;
use crate::ptx::error::{PtxError, Result};

pub(crate) fn apply_a8(image: &mut RgbaImage, alpha: &[u8]) -> Result<()> {
    let expected = image.width() as usize * image.height() as usize;
    if alpha.len() != expected {
        return Err(PtxError::InvalidPayloadSize {
            format: crate::ptx::PtxFormat::Etc1A8,
            expected,
            actual: alpha.len(),
        });
    }
    for (pixel, &value) in image.pixels_mut().zip(alpha) {
        pixel[3] = value;
    }
    Ok(())
}

pub(crate) fn apply_palette(image: &mut RgbaImage, data: &[u8]) -> Result<()> {
    let values = decode_palette(data, image.as_raw().len() / 4)?;
    for (pixel, alpha) in image.pixels_mut().zip(values) {
        pixel[3] = alpha;
    }
    Ok(())
}
