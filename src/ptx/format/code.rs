#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct PtxFormatCode(pub i32);

impl PtxFormatCode {
    pub const fn new(value: i32) -> Self {
        Self(value)
    }

    pub const fn get(self) -> i32 {
        self.0
    }
}

impl From<i32> for PtxFormatCode {
    fn from(value: i32) -> Self {
        Self(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PtxFormat {
    Rgba8888,
    Rgba4444,
    Rgb565,
    Rgba5551,
    Rgba4444Block,
    Rgb565Block,
    Rgba5551Block,
    Pvrtc1Rgba4Bpp,
    Pvrtc1Rgba2Bpp,
    Etc1,
    Pvrtc1Rgb4BppA8,
    /// iOS 149: tightly packed BGRA8 color, then a separate A8 texture.
    Bgra8A8,
    /// ETC1 color followed by an uncompressed A8 plane.
    Etc1A8,
    /// ETC1 color followed by a second ETC1-compressed grayscale plane.
    Etc1CompressedAlpha,
    Etc1Palette,
    Astc {
        block_width: u32,
        block_height: u32,
    },
    A8,
    L8,
    La88,
    Al88,
    La44,
    Al44,
    Rgb332,
    Rgb888,
    Argb8888,
    Argb4444,
    Argb1555,
    Unknown(i32),
}

impl PtxFormat {
    pub const fn bytes_per_pixel(self) -> Option<u32> {
        match self {
            Self::Rgba8888 | Self::Argb8888 => Some(4),
            Self::Rgba4444
            | Self::Rgb565
            | Self::Rgba5551
            | Self::Argb4444
            | Self::Argb1555
            | Self::La88
            | Self::Al88 => Some(2),
            Self::Rgb888 => Some(3),
            Self::A8 | Self::L8 | Self::La44 | Self::Al44 | Self::Rgb332 => Some(1),
            _ => None,
        }
    }

    pub const fn is_pvrtc1(self) -> bool {
        matches!(
            self,
            Self::Pvrtc1Rgba2Bpp | Self::Pvrtc1Rgba4Bpp | Self::Pvrtc1Rgb4BppA8
        )
    }

    pub const fn is_etc1(self) -> bool {
        matches!(
            self,
            Self::Etc1 | Self::Etc1A8 | Self::Etc1CompressedAlpha | Self::Etc1Palette
        )
    }

    /// Regions can be edited without recompressing surrounding pixels.
    pub const fn supports_packed_edit(self) -> bool {
        self.bytes_per_pixel().is_some() || self.is_tiled() || matches!(self, Self::Bgra8A8)
    }

    pub const fn is_tiled(self) -> bool {
        matches!(
            self,
            Self::Rgba4444Block | Self::Rgb565Block | Self::Rgba5551Block
        )
    }

    /// GPU upload and readback accept all resolved two-dimensional PTX formats.
    /// Actual acceleration also depends on the device's features and limits.
    pub const fn supports_gpu_decode(self) -> bool {
        match self {
            Self::Astc {
                block_width,
                block_height,
            } => crate::ptx::is_valid_astc_block_size(block_width, block_height),
            Self::Unknown(_) => false,
            _ => true,
        }
    }

    /// Fast GPU encoding is available for every resolved two-dimensional
    /// format. This does not guarantee that a particular image fits a device.
    pub const fn supports_gpu_encode(self) -> bool {
        self.supports_gpu_decode()
    }

    /// Formats supported in both directions.
    pub const fn is_gpu_supported(self) -> bool {
        self.supports_gpu_decode() && self.supports_gpu_encode()
    }
}

impl From<i32> for PtxFormat {
    fn from(value: i32) -> Self {
        match value {
            0 => Self::Rgba8888,
            1 => Self::Rgba4444,
            2 => Self::Rgb565,
            3 => Self::Rgba5551,
            21 => Self::Rgba4444Block,
            22 => Self::Rgb565Block,
            23 => Self::Rgba5551Block,
            30 => Self::Pvrtc1Rgba4Bpp,
            31 => Self::Pvrtc1Rgba2Bpp,
            147 => Self::Etc1,
            148 => Self::Pvrtc1Rgb4BppA8,
            149 => Self::Bgra8A8,
            160 => Self::Astc {
                block_width: 4,
                block_height: 4,
            },
            161 => Self::Astc {
                block_width: 5,
                block_height: 5,
            },
            162 => Self::Astc {
                block_width: 6,
                block_height: 6,
            },
            163 => Self::Astc {
                block_width: 8,
                block_height: 8,
            },
            200 => Self::A8,
            201 => Self::L8,
            202 => Self::La88,
            203 => Self::Al88,
            204 => Self::La44,
            205 => Self::Al44,
            206 => Self::Rgb332,
            207 => Self::Rgb888,
            208 => Self::Argb8888,
            209 => Self::Argb4444,
            210 => Self::Argb1555,
            code => Self::Unknown(code),
        }
    }
}
