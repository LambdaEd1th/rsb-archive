use super::{PtxFormat, PtxFormatCode};
use crate::ptx::error::{PtxError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ChannelOrder {
    #[default]
    Rgba,
    Bgra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PtxRsbMetadata {
    pub format_code: PtxFormatCode,
    /// Raw word at +0x10. Its meaning depends on the platform and texture layout.
    pub extra_word_10: Option<u32>,
    /// Raw word at +0x14, present in 24-byte records.
    pub extra_word_14: Option<i32>,
    pub row_pitch: Option<u32>,
    pub channel_order: ChannelOrder,
}

impl PtxRsbMetadata {
    pub fn new(format_code: impl Into<PtxFormatCode>) -> Self {
        Self {
            format_code: format_code.into(),
            extra_word_10: None,
            extra_word_14: None,
            row_pitch: None,
            channel_order: ChannelOrder::Rgba,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PtxDescriptor {
    pub width: u32,
    pub height: u32,
    pub format: PtxFormat,
    pub row_pitch: Option<u32>,
    pub channel_order: ChannelOrder,
}

impl PtxDescriptor {
    pub fn new(width: u32, height: u32, format: PtxFormat) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(PtxError::EmptyTexture);
        }
        Ok(Self {
            width,
            height,
            format,
            row_pitch: None,
            channel_order: ChannelOrder::Rgba,
        })
    }

    pub fn from_rsb(width: u32, height: u32, metadata: PtxRsbMetadata) -> Result<Self> {
        let mut descriptor = Self::new(
            width,
            height,
            resolve_rsb_format(
                metadata.format_code,
                metadata.extra_word_10,
                metadata.extra_word_14,
            )?,
        )?;
        descriptor.row_pitch = metadata.row_pitch.filter(|pitch| *pitch > 0);
        descriptor.channel_order = metadata.channel_order;
        Ok(descriptor)
    }

    /// Resolves an RSB texture format using both metadata and the encoded
    /// payload.
    ///
    /// Codes 30 and 147 have multiple platform layouts. Extension words
    /// can suggest an interpretation but only the actual planes confirm it.
    pub fn from_rsb_payload(
        width: u32,
        height: u32,
        metadata: PtxRsbMetadata,
        data: &[u8],
    ) -> Result<Self> {
        Self::resolve_layout(width, height, metadata, |d| {
            crate::PtxPayloadLayout::for_decode(d, data).is_ok()
        })
    }

    pub(crate) fn resolve_layout(
        width: u32,
        height: u32,
        metadata: PtxRsbMetadata,
        accepts: impl Fn(Self) -> bool,
    ) -> Result<Self> {
        let metadata_format = resolve_rsb_format(
            metadata.format_code,
            metadata.extra_word_10,
            metadata.extra_word_14,
        )?;
        let candidates: &[PtxFormat] = match metadata.format_code.get() {
            30 if metadata_format == PtxFormat::Etc1Palette => {
                &[PtxFormat::Etc1Palette, PtxFormat::Pvrtc1Rgba4Bpp]
            }
            30 => &[PtxFormat::Pvrtc1Rgba4Bpp, PtxFormat::Etc1Palette],
            147 if metadata_format == PtxFormat::Etc1Palette => &[
                PtxFormat::Etc1Palette,
                PtxFormat::Etc1A8,
                PtxFormat::Etc1CompressedAlpha,
                PtxFormat::Etc1,
            ],
            147 => &[
                PtxFormat::Etc1,
                PtxFormat::Etc1A8,
                PtxFormat::Etc1CompressedAlpha,
                PtxFormat::Etc1Palette,
            ],
            _ => &[metadata_format],
        };
        let format = candidates
            .iter()
            .copied()
            .find(|format| Self::new(width, height, *format).is_ok_and(&accepts))
            .unwrap_or(metadata_format);
        let mut descriptor = Self::new(width, height, format)?;
        descriptor.row_pitch = metadata.row_pitch.filter(|pitch| *pitch > 0);
        descriptor.channel_order = metadata.channel_order;
        Ok(descriptor)
    }

    pub const fn with_row_pitch(mut self, row_pitch: Option<u32>) -> Self {
        self.row_pitch = row_pitch;
        self
    }

    pub const fn with_channel_order(mut self, channel_order: ChannelOrder) -> Self {
        self.channel_order = channel_order;
        self
    }
}

pub fn resolve_rsb_format(
    code: PtxFormatCode,
    extra_word_10: Option<u32>,
    _extra_word_14: Option<i32>,
) -> Result<PtxFormat> {
    let format = match code.get() {
        30 if extra_word_10.unwrap_or(0) > 0 => PtxFormat::Etc1Palette,
        30 => PtxFormat::Pvrtc1Rgba4Bpp,
        147 if extra_word_10.unwrap_or(0) > 0 => PtxFormat::Etc1Palette,
        147 => PtxFormat::Etc1,
        value => PtxFormat::from(value),
    };
    match format {
        PtxFormat::Unknown(value) => Err(PtxError::UnknownFormatCode(value)),
        format => Ok(format),
    }
}
