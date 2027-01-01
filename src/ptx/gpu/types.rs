use crate::PtxFormat;

/// Compatibility alias. CPU and GPU consume the same resolved PTX format.
pub type PtxGpuFormat = PtxFormat;

#[derive(Debug, Clone, Copy)]
pub struct PtxTextureDescriptor<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub format: PtxFormat,
    pub label: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeBackend {
    /// Native RGBA or BGRA bytes, with no decompression pass.
    Direct,
    HardwareCompressed,
    Compute,
    CpuFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeBackend {
    /// WGSL encoding, including any requested ASTC search passes.
    ComputeFast,
    /// Device limits required the CPU path, or no blocks needed encoding.
    CpuFallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuEncodedPtx {
    pub data: Vec<u8>,
    pub backend: EncodeBackend,
}

#[derive(Debug, Clone, Copy)]
pub struct GpuEncodeOptions {
    pub format: PtxFormat,
    /// Retain embedded alpha for PVRTC4. A separate A8 plane is always kept.
    pub include_alpha: bool,
    pub label: Option<&'static str>,
}

impl GpuEncodeOptions {
    pub const fn new(format: PtxFormat) -> Self {
        Self {
            format,
            include_alpha: true,
            label: None,
        }
    }
}
