use std::ops::Range;

use super::error::{PtxError, Result};
use super::{PtxDescriptor, PtxFormat};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PtxAlphaEncoding {
    A8,
    Etc1,
    Palette,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtxPlaneLayout {
    pub range: Range<usize>,
    pub encoding: PtxAlphaEncoding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtxPayloadLayout {
    pub color: Range<usize>,
    pub alpha: Option<PtxPlaneLayout>,
    pub total_len: usize,
}

impl PtxPayloadLayout {
    pub fn for_decode(descriptor: PtxDescriptor, data: &[u8]) -> Result<Self> {
        let count = if descriptor.format == PtxFormat::Etc1Palette {
            let offset = etc1_plane_size(descriptor.width, descriptor.height)?;
            Some(
                *data
                    .get(offset)
                    .ok_or_else(|| PtxError::InvalidPalette("missing palette count".into()))?,
            )
        } else {
            None
        };
        Self::for_length(descriptor, data.len(), count)
    }

    /// Streaming plans have directory sizes, but may not own the texture data.
    pub(crate) fn for_length(
        descriptor: PtxDescriptor,
        length: usize,
        palette_count: Option<u8>,
    ) -> Result<Self> {
        let count = if descriptor.format == PtxFormat::Etc1Palette && palette_count.is_none() {
            let pixels = pixel_count(descriptor.width, descriptor.height)?;
            let color = etc1_plane_size(descriptor.width, descriptor.height)?;
            let tail = length.checked_sub(color);
            Some(
                (0..=u8::MAX)
                    .find(|&count| {
                        crate::ptx::codec::etc1::palette_size(count, pixels)
                            .is_ok_and(|len| Some(len) == tail)
                    })
                    .ok_or_else(|| {
                        PtxError::InvalidPalette("size does not match any palette".into())
                    })?,
            )
        } else {
            palette_count
        };
        let layout = Self::build(descriptor, count)?;
        if length != layout.total_len {
            return Err(PtxError::InvalidPayloadSize {
                format: descriptor.format,
                expected: layout.total_len,
                actual: length,
            });
        }
        Ok(layout)
    }

    pub fn for_encode(descriptor: PtxDescriptor) -> Result<Self> {
        Self::build(descriptor, None)
    }

    fn build(descriptor: PtxDescriptor, palette_count: Option<u8>) -> Result<Self> {
        let width = descriptor.width;
        let height = descriptor.height;
        if width == 0 || height == 0 {
            return Err(PtxError::EmptyTexture);
        }
        let pixels = pixel_count(width, height)?;
        let single_plane = |len| Self {
            color: 0..len,
            alpha: None,
            total_len: len,
        };

        match descriptor.format {
            PtxFormat::Rgba8888
            | PtxFormat::Rgba4444
            | PtxFormat::Rgb565
            | PtxFormat::Rgba5551
            | PtxFormat::A8
            | PtxFormat::L8
            | PtxFormat::La88
            | PtxFormat::Al88
            | PtxFormat::La44
            | PtxFormat::Al44
            | PtxFormat::Rgb332
            | PtxFormat::Rgb888
            | PtxFormat::Argb8888
            | PtxFormat::Argb4444
            | PtxFormat::Argb1555 => {
                let bytes_per_pixel = descriptor
                    .format
                    .bytes_per_pixel()
                    .expect("matched a packed pixel format");
                let minimum_pitch = width
                    .checked_mul(bytes_per_pixel)
                    .ok_or(PtxError::DimensionsOverflow)?;
                let pitch = descriptor.row_pitch.unwrap_or(minimum_pitch);
                if pitch < minimum_pitch {
                    return Err(PtxError::InvalidRowPitch {
                        pitch,
                        minimum: minimum_pitch,
                    });
                }
                Ok(single_plane(checked_usize(
                    u64::from(pitch) * u64::from(height),
                )?))
            }
            PtxFormat::Rgba4444Block | PtxFormat::Rgb565Block | PtxFormat::Rgba5551Block => {
                let blocks = u64::from(width.div_ceil(32)) * u64::from(height.div_ceil(32));
                Ok(single_plane(checked_usize(blocks * 32 * 32 * 2)?))
            }
            PtxFormat::Etc1 => Ok(single_plane(etc1_plane_size(width, height)?)),
            PtxFormat::Etc1A8 | PtxFormat::Pvrtc1Rgb4BppA8 | PtxFormat::Bgra8A8 => {
                let color_len = match descriptor.format {
                    PtxFormat::Etc1A8 => etc1_plane_size(width, height)?,
                    PtxFormat::Pvrtc1Rgb4BppA8 => pvrtc_plane_size(width, height)?,
                    _ => {
                        let pitch = descriptor.row_pitch.unwrap_or_default();
                        descriptor.format.rsb_pitch(
                            width,
                            i32::try_from(pitch).map_err(|_| PtxError::DimensionsOverflow)?,
                        )?;
                        pixels.checked_mul(4).ok_or(PtxError::DimensionsOverflow)?
                    }
                };
                let total_len = color_len
                    .checked_add(pixels)
                    .ok_or(PtxError::DimensionsOverflow)?;
                Ok(Self {
                    color: 0..color_len,
                    alpha: Some(PtxPlaneLayout {
                        range: color_len..total_len,
                        encoding: PtxAlphaEncoding::A8,
                    }),
                    total_len,
                })
            }
            PtxFormat::Etc1CompressedAlpha => {
                let color_len = etc1_plane_size(width, height)?;
                let total_len = color_len
                    .checked_mul(2)
                    .ok_or(PtxError::DimensionsOverflow)?;
                Ok(Self {
                    color: 0..color_len,
                    alpha: Some(PtxPlaneLayout {
                        range: color_len..total_len,
                        encoding: PtxAlphaEncoding::Etc1,
                    }),
                    total_len,
                })
            }
            PtxFormat::Etc1Palette => {
                let color_len = etc1_plane_size(width, height)?;
                let count = palette_count.unwrap_or(16);
                let alpha_len = crate::ptx::codec::etc1::palette_size(count, pixels)?;
                let total_len = color_len
                    .checked_add(alpha_len)
                    .ok_or(PtxError::DimensionsOverflow)?;
                Ok(Self {
                    color: 0..color_len,
                    alpha: Some(PtxPlaneLayout {
                        range: color_len..total_len,
                        encoding: PtxAlphaEncoding::Palette,
                    }),
                    total_len,
                })
            }
            PtxFormat::Pvrtc1Rgba2Bpp => Ok(single_plane(pvrtc2_plane_size(width, height)?)),
            PtxFormat::Pvrtc1Rgba4Bpp => Ok(single_plane(pvrtc_plane_size(width, height)?)),
            PtxFormat::Astc {
                block_width,
                block_height,
            } => Ok(single_plane(
                crate::ptx::codec::astc::astc_data_size(width, height, block_width, block_height)
                    .map_err(PtxError::from)?,
            )),
            PtxFormat::Unknown(code) => Err(PtxError::UnknownFormatCode(code)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PtxPayload<'a> {
    descriptor: PtxDescriptor,
    data: &'a [u8],
    layout: PtxPayloadLayout,
}

impl<'a> PtxPayload<'a> {
    pub fn parse(data: &'a [u8], descriptor: PtxDescriptor) -> Result<Self> {
        let layout = PtxPayloadLayout::for_decode(descriptor, data)?;
        Ok(Self {
            descriptor,
            data,
            layout,
        })
    }

    pub const fn descriptor(&self) -> PtxDescriptor {
        self.descriptor
    }

    pub(crate) fn validate_region(&self, x: u32, y: u32, width: u32, height: u32) -> Result<()> {
        if width == 0
            || height == 0
            || x.checked_add(width)
                .is_none_or(|right| right > self.descriptor.width)
            || y.checked_add(height)
                .is_none_or(|bottom| bottom > self.descriptor.height)
        {
            return Err(PtxError::InvalidRegion {
                x,
                y,
                width,
                height,
            });
        }
        Ok(())
    }

    pub fn layout(&self) -> &PtxPayloadLayout {
        &self.layout
    }

    pub const fn data(&self) -> &'a [u8] {
        self.data
    }

    pub fn color(&self) -> &'a [u8] {
        &self.data[self.layout.color.clone()]
    }

    pub fn alpha(&self) -> Option<&'a [u8]> {
        self.layout
            .alpha
            .as_ref()
            .map(|plane| &self.data[plane.range.clone()])
    }
}

pub(crate) fn pixel_count(width: u32, height: u32) -> Result<usize> {
    checked_usize(u64::from(width) * u64::from(height))
}

pub(crate) fn etc1_plane_size(width: u32, height: u32) -> Result<usize> {
    checked_usize(u64::from(width.div_ceil(4)) * u64::from(height.div_ceil(4)) * 8)
}

pub(crate) fn pvrtc2_plane_size(width: u32, height: u32) -> Result<usize> {
    if width < 16 || height < 8 || !width.is_power_of_two() || !height.is_power_of_two() {
        return Err(PtxError::InvalidPvrtc2BppDimensions { width, height });
    }
    let pixels = pixel_count(width, height)?;
    if pixels > isize::MAX as usize / 4 {
        return Err(PtxError::DimensionsOverflow);
    }
    Ok(pixels / 4)
}

pub(crate) fn pvrtc_plane_size(width: u32, height: u32) -> Result<usize> {
    if width < 4 || height < 4 || !width.is_power_of_two() || !height.is_power_of_two() {
        return Err(PtxError::InvalidPvrtcDimensions { width, height });
    }
    pixel_count(width, height)?
        .checked_div(2)
        .ok_or(PtxError::DimensionsOverflow)
}

fn checked_usize(value: u64) -> Result<usize> {
    usize::try_from(value).map_err(|_| PtxError::DimensionsOverflow)
}
