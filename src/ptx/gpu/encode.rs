mod edit;
mod plan;
mod pvrtc;

use self::plan::{PALETTE, Pass, Strip};
use super::{
    EncodeBackend, GpuEncodeOptions, GpuEncodedPtx, PtxGpuCodec, PtxGpuError, Result,
    buffers::{INPUT, STORAGE},
    dispatch::{create_uniform, dispatch_groups},
    pipelines::{Kernel, Pipelines},
    readback::map_buffer,
    util::align_usize,
};
use crate::ptx::{
    AstcQuality, PtxDescriptor, PtxEncodeOptions, PtxEncoder, PtxFormat, PtxPayloadLayout,
    Rgba8Surface, encode_pvrtc_2bpp_rgba8, encode_pvrtc_4bpp_rgba8,
};

impl PtxGpuCodec {
    /// Encode tightly packed RGBA8 pixels. The fast ASTC path is intended
    /// for previews. Use encode_surface for quality-controlled ASTC output.
    pub async fn encode_fast_rgba8(
        &self,
        rgba8: &[u8],
        width: u32,
        height: u32,
        options: GpuEncodeOptions,
    ) -> Result<GpuEncodedPtx> {
        if !options.format.supports_gpu_encode() {
            return Err(PtxGpuError::unsupported(options.format));
        }
        let stride = width
            .checked_mul(4)
            .ok_or(PtxGpuError::DimensionsOverflow)?;
        let surface = Rgba8Surface::new(rgba8, width, height, stride)?;
        let mut layout = PtxEncodeOptions::new(options.format);
        layout.astc_quality = AstcQuality::FASTEST;
        self.encode(surface, layout, options.include_alpha, options.label)
            .await
    }

    /// Encode a strided source using the same pitch and channel order as
    /// PtxEncoder. ASTC quality controls GPU search effort, with different
    /// candidates than the CPU encoder. Devices without the required limits
    /// use the requested CPU quality instead.
    pub async fn encode_surface(
        &self,
        surface: Rgba8Surface<'_>,
        options: PtxEncodeOptions,
    ) -> Result<GpuEncodedPtx> {
        if !options.format.supports_gpu_encode() {
            return Err(PtxGpuError::unsupported(options.format));
        }
        self.encode(surface, options, true, None).await
    }

    async fn encode(
        &self,
        surface: Rgba8Surface<'_>,
        options: PtxEncodeOptions,
        include_alpha: bool,
        label: Option<&'static str>,
    ) -> Result<GpuEncodedPtx> {
        let d = options.descriptor(surface)?;
        let layout = PtxPayloadLayout::for_encode(d)?;
        let fallback = || cpu_fallback(surface, options, include_alpha);
        let Some(pipelines) = &self.pipelines else {
            return fallback();
        };
        let job = Job {
            codec: self,
            pipelines,
            label: label.unwrap_or("PTX encode"),
            stride: surface.stride(),
            include_alpha,
            quality: options.astc_quality,
        };
        let Some(strip) = job.plan(d)? else {
            return fallback();
        };
        let header = if d.format == PtxFormat::Etc1Palette {
            &PALETTE[..]
        } else {
            &[]
        };
        let data = if strip.rows == d.height {
            let mut data = job.run(surface, &strip).await?;
            if !header.is_empty() {
                data.splice(strip.color_len..strip.color_len, header.iter().copied());
            }
            data
        } else if d.format.is_pvrtc1() {
            if !self.fits_storage(layout.total_len as u64) {
                return fallback();
            }
            job.pvrtc(surface, &strip, &layout).await?
        } else {
            // Keep the two planes contiguous, with a single palette header.
            // A non-final strip always holds a whole number of index bytes.
            let mut data = vec![0u8; layout.total_len];
            let mut color = 0;
            let mut alpha = layout.color.end;
            data[alpha..alpha + header.len()].copy_from_slice(header);
            alpha += header.len();
            let mut row = 0;
            while row < d.height {
                let tail;
                let part = if d.height - row < strip.rows {
                    let last = PtxDescriptor {
                        height: d.height - row,
                        ..d
                    };
                    let Some(plan) = job.try_rows(last)? else {
                        return fallback();
                    };
                    tail = plan;
                    &tail
                } else {
                    &strip
                };
                let band = rows(surface, row, part.rows)?;
                let bytes = job.run(band, part).await?;
                let (rgb, a) = bytes.split_at(part.color_len);
                data[color..color + rgb.len()].copy_from_slice(rgb);
                data[alpha..alpha + a.len()].copy_from_slice(a);
                color += rgb.len();
                alpha += a.len();
                row += part.rows;
            }
            debug_assert_eq!(color, layout.color.end);
            debug_assert_eq!(alpha, layout.total_len);
            data
        };
        Ok(GpuEncodedPtx {
            data,
            backend: EncodeBackend::Compute,
        })
    }
}

struct Job<'a> {
    codec: &'a PtxGpuCodec,
    pipelines: &'a Pipelines,
    label: &'static str,
    stride: u32,
    include_alpha: bool,
    quality: AstcQuality,
}

fn rows(surface: Rgba8Surface<'_>, first: u32, count: u32) -> Result<Rgba8Surface<'_>> {
    let start = first as usize * surface.stride() as usize;
    Ok(Rgba8Surface::new(
        &surface.data()[start..],
        surface.width(),
        count,
        surface.stride(),
    )?)
}

impl Job<'_> {
    async fn run(&self, surface: Rgba8Surface<'_>, strip: &Strip) -> Result<Vec<u8>> {
        let input = self.upload(surface, strip)?;
        let output = self
            .codec
            .buffers
            .take(&self.codec.device, strip.storage_size, STORAGE);
        let encoder = self.dispatch(&input, &output, &strip.passes);
        let staging = self.codec.submit_readback(encoder, output);
        self.codec.buffers.recycle(input);
        let mut data = self.read(staging).await?;
        data.truncate(strip.output_len);
        Ok(data)
    }

    fn upload(&self, surface: Rgba8Surface<'_>, strip: &Strip) -> Result<wgpu::Buffer> {
        let codec = self.codec;
        let device = &codec.device;
        let tight;
        let src = if surface.stride() == strip.stride {
            &surface.data()[..strip.stride as usize * strip.rows as usize]
        } else {
            // Block encoders read tightly packed words. Only compact padded
            // sources and only the rows belonging to this dispatch.
            tight = surface.to_image();
            tight.as_raw().as_slice()
        };
        let input = codec
            .buffers
            .take(device, align_usize(src.len(), 4)? as u64, INPUT);
        let whole = src.len() & !3;
        codec.queue.write_buffer(&input, 0, &src[..whole]);
        if whole != src.len() {
            let mut tail = [0; 4];
            tail[..src.len() - whole].copy_from_slice(&src[whole..]);
            codec.queue.write_buffer(&input, whole as u64, &tail);
        }
        Ok(input)
    }

    fn dispatch(
        &self,
        input: &wgpu::Buffer,
        output: &wgpu::Buffer,
        passes: &[Pass],
    ) -> wgpu::CommandEncoder {
        let device = &self.codec.device;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some(self.label),
        });
        for pass in passes {
            let uniform = create_uniform(device, &pass.uniform, "PTX encode parameters");
            let mut bindings = vec![
                input.as_entire_binding(),
                output.as_entire_binding(),
                uniform.as_entire_binding(),
            ];
            if let Kernel::SearchAstc { bw, bh } = pass.kernel {
                bindings.push(
                    self.pipelines
                        .search_table(device, bw, bh)
                        .as_entire_binding(),
                );
            }
            dispatch_groups(
                device,
                &mut encoder,
                self.pipelines.pipeline(device, pass.kernel),
                &bindings,
                pass.groups,
                self.label,
            );
        }
        encoder
    }

    async fn read(&self, staging: wgpu::Buffer) -> Result<Vec<u8>> {
        let data = map_buffer(&self.codec.device, &staging).await?;
        self.codec.buffers.recycle(staging);
        Ok(data)
    }
}

fn cpu_fallback(
    surface: Rgba8Surface<'_>,
    options: PtxEncodeOptions,
    include_alpha: bool,
) -> Result<GpuEncodedPtx> {
    let data = if options.format == PtxFormat::Pvrtc1Rgba2Bpp && !include_alpha {
        encode_pvrtc_2bpp_rgba8(surface, false)?
    } else if options.format == PtxFormat::Pvrtc1Rgba4Bpp && !include_alpha {
        encode_pvrtc_4bpp_rgba8(surface, false)?
    } else {
        PtxEncoder::encode_surface(surface, options)?
    };
    Ok(GpuEncodedPtx {
        data,
        backend: EncodeBackend::CpuFallback,
    })
}
