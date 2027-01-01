use super::PtxFormat;
use crate::ptx::{PtxError, PtxResult, is_valid_astc_block_size};

impl PtxFormat {
    /// Resolve a zero RSB pitch or check an explicit value before writing.
    /// This field is not the GPU upload stride for every format. In particular,
    /// the iOS PVRTC + A8 table records an unpacked, four-byte-per-pixel pitch.
    /// Resolve format aliases (notably 30) before calling this method.
    pub fn rsb_pitch(self, width: u32, pitch: i32) -> PtxResult<i32> {
        if width == 0 {
            return Err(PtxError::EmptyTexture);
        }
        let expected = match self {
            Self::Astc {
                block_width,
                block_height,
            } => {
                if !is_valid_astc_block_size(block_width, block_height) {
                    return Err(PtxError::InvalidAstcFootprint {
                        width: block_width,
                        height: block_height,
                    });
                }
                width.div_ceil(block_width).checked_mul(16)
            }
            Self::Pvrtc1Rgba2Bpp => Some(width.div_ceil(4)),
            Self::Pvrtc1Rgba4Bpp => Some(width.div_ceil(2)),
            Self::Pvrtc1Rgb4BppA8 | Self::Bgra8A8 => width.checked_mul(4),
            _ => match self.bytes_per_pixel() {
                Some(size) => width.checked_mul(size),
                // No universal formula for tiled and ETC1 variants.
                None => Some(0),
            },
        }
        .and_then(|value| i32::try_from(value).ok())
        .ok_or(PtxError::DimensionsOverflow)?;
        if pitch == 0 {
            return Ok(expected);
        }
        if pitch < 0
            || (matches!(
                self,
                Self::Astc { .. }
                    | Self::Pvrtc1Rgba4Bpp
                    | Self::Pvrtc1Rgba2Bpp
                    | Self::Pvrtc1Rgb4BppA8
                    | Self::Bgra8A8
            ) && pitch != expected)
        {
            return Err(PtxError::InvalidRsbPitch {
                format: self,
                pitch,
                expected,
            });
        }
        if self.bytes_per_pixel().is_some() && pitch < expected {
            return Err(PtxError::InvalidRowPitch {
                pitch: pitch as u32,
                minimum: expected as u32,
            });
        }
        Ok(pitch)
    }
}
