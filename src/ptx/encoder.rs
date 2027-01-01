use image::RgbaImage;

use crate::error::Result as RsbResult;
use crate::ptx::codec::astc::{AstcQuality, encode_astc_rgba8};
use crate::ptx::codec::etc1::{Etc1Plane, encode_palette, encode_plane};
use crate::ptx::codec::packed::{PackedEdit, encode_linear, encode_tiled};
use crate::ptx::codec::pvrtc::{encode_pvrtc_2bpp_rgba8, encode_pvrtc_4bpp_rgba8};
use crate::ptx::error::{PtxError, Result};
use crate::ptx::{ChannelOrder, PtxDescriptor, PtxFormat, PtxPayload, Rgba8Surface};

#[derive(Debug, Clone, Copy)]
pub struct PtxEncodeOptions {
    pub format: PtxFormat,
    pub row_pitch: Option<u32>,
    pub channel_order: ChannelOrder,
    pub astc_quality: AstcQuality,
}

impl PtxEncodeOptions {
    pub const fn new(format: PtxFormat) -> Self {
        Self {
            format,
            row_pitch: None,
            channel_order: ChannelOrder::Rgba,
            astc_quality: AstcQuality::MEDIUM,
        }
    }

    pub(crate) fn descriptor(self, surface: Rgba8Surface<'_>) -> Result<PtxDescriptor> {
        Ok(
            PtxDescriptor::new(surface.width(), surface.height(), self.format)?
                .with_row_pitch(self.row_pitch)
                .with_channel_order(self.channel_order),
        )
    }
}

pub struct PtxEncoder;

impl PtxEncoder {
    pub fn encode_surface(surface: Rgba8Surface<'_>, options: PtxEncodeOptions) -> Result<Vec<u8>> {
        let descriptor = options.descriptor(surface)?;
        match options.format {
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
            | PtxFormat::Argb1555 => encode_linear(surface, descriptor),
            PtxFormat::Rgba4444Block | PtxFormat::Rgb565Block | PtxFormat::Rgba5551Block => {
                encode_tiled(surface, descriptor)
            }
            PtxFormat::Etc1 => encode_plane(surface, Etc1Plane::Color),
            PtxFormat::Bgra8A8 => {
                let layout = crate::ptx::PtxPayloadLayout::for_encode(descriptor)?;
                let mut output = Vec::with_capacity(layout.total_len);
                for y in 0..surface.height() {
                    for x in 0..surface.width() {
                        let [r, g, b, _] = surface.pixel(x, y);
                        output.extend_from_slice(&[b, g, r, 255]);
                    }
                }
                append_a8(&mut output, surface);
                Ok(output)
            }
            PtxFormat::Etc1A8 => {
                let mut output = encode_plane(surface, Etc1Plane::Color)?;
                append_a8(&mut output, surface);
                Ok(output)
            }
            PtxFormat::Etc1CompressedAlpha => {
                let mut output = encode_plane(surface, Etc1Plane::Color)?;
                output.extend(encode_plane(surface, Etc1Plane::Alpha)?);
                Ok(output)
            }
            PtxFormat::Etc1Palette => {
                let mut output = encode_plane(surface, Etc1Plane::Color)?;
                output.extend(encode_palette(surface)?);
                Ok(output)
            }
            PtxFormat::Pvrtc1Rgba2Bpp => {
                encode_pvrtc_2bpp_rgba8(surface, true).map_err(PtxError::from)
            }
            PtxFormat::Pvrtc1Rgba4Bpp | PtxFormat::Pvrtc1Rgb4BppA8 => {
                let mut output =
                    encode_pvrtc_4bpp_rgba8(surface, options.format == PtxFormat::Pvrtc1Rgba4Bpp)
                        .map_err(PtxError::from)?;
                if options.format == PtxFormat::Pvrtc1Rgb4BppA8 {
                    append_a8(&mut output, surface);
                }
                Ok(output)
            }
            PtxFormat::Astc {
                block_width,
                block_height,
            } => encode_astc_rgba8(surface, block_width, block_height, options.astc_quality)
                .map_err(PtxError::from),
            PtxFormat::Unknown(code) => Err(PtxError::UnknownFormatCode(code)),
        }
    }

    pub fn encode_image(image: &RgbaImage, options: PtxEncodeOptions) -> Result<Vec<u8>> {
        Self::encode_surface(Rgba8Surface::from_image(image), options)
    }

    /// Replace just the visible texels of a linear or 32x32 tiled PTX.
    /// All other bytes, including row and tile padding, are retained.
    pub fn replace_packed_region(
        payload: &PtxPayload<'_>,
        x: u32,
        y: u32,
        replacement: Rgba8Surface<'_>,
    ) -> Result<Vec<u8>> {
        let edit = PackedEdit::new(payload, x, y, replacement)?;
        let bytes = Self::encode_surface(replacement, edit.options())?;
        Ok(edit.apply(&bytes))
    }

    /// Replace an ETC1 atlas region and return the complete PTX payload.
    /// Only intersecting 4x4 blocks can change. Separate alpha is retained,
    /// including compact palettes when they represent the new values.
    pub fn replace_etc1_region(
        payload: &PtxPayload<'_>,
        x: u32,
        y: u32,
        replacement: Rgba8Surface<'_>,
    ) -> Result<Vec<u8>> {
        super::codec::etc1::replace_region(payload, x, y, replacement)
    }

    /// Replace an ASTC region in a complete PTX payload. Blocks outside the
    /// region and blocks whose decoded pixels are unchanged stay byte-exact.
    /// Pixels sharing a changed block can incur another generation of loss.
    pub fn replace_astc_region(
        payload: &PtxPayload<'_>,
        x: u32,
        y: u32,
        replacement: Rgba8Surface<'_>,
        quality: AstcQuality,
    ) -> Result<Vec<u8>> {
        super::codec::astc::replace_region(payload, x, y, replacement, quality)
    }

    /// Encodes canonical RGBA8 pixels as ASTC without an intermediate image copy.
    pub fn encode_astc_rgba8(
        surface: Rgba8Surface<'_>,
        block_width: u32,
        block_height: u32,
        quality: AstcQuality,
    ) -> RsbResult<Vec<u8>> {
        encode_astc_rgba8(surface, block_width, block_height, quality)
    }
}

fn append_a8(output: &mut Vec<u8>, surface: Rgba8Surface<'_>) {
    for y in 0..surface.height() {
        for x in 0..surface.width() {
            output.push(surface.pixel(x, y)[3]);
        }
    }
}
