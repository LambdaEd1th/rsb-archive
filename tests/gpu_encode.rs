#![cfg(all(feature = "gpu-core", not(target_arch = "wasm32")))]

#[path = "support/gpu.rs"]
mod gpu;

use gpu::codec;
use rsb_archive::{
    ChannelOrder, EncodeBackend, GpuEncodeOptions, PtxDecoder, PtxDescriptor, PtxEncodeOptions,
    PtxEncoder, PtxError, PtxFormat, PtxGpuCodec, PtxGpuError, PtxPayload, PtxPayloadLayout,
    Rgba8Surface,
};

fn packed() -> impl Iterator<Item = PtxFormat> {
    (0..4)
        .chain(21..24)
        .chain([149])
        .chain(200..211)
        .map(PtxFormat::from)
}

fn pixels(stride: u32, h: u32) -> Vec<u8> {
    let mut state = 0x60be3c91u32;
    // Include nonzero padding and trailing bytes that should never be read.
    (0..stride * h + 9)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

async fn compare(
    codec: &PtxGpuCodec,
    surface: Rgba8Surface<'_>,
    options: PtxEncodeOptions,
    backend: EncodeBackend,
) {
    let cpu = PtxEncoder::encode_surface(surface, options).unwrap();
    let result = codec.encode_surface(surface, options).await.unwrap();
    assert_eq!(result.backend, backend, "{options:?}");
    assert_eq!(result.data.len(), cpu.len());
    if let Some(i) = result.data.iter().zip(&cpu).position(|(a, b)| a != b) {
        panic!(
            "{options:?} byte {i}: GPU {} vs CPU {}",
            result.data[i], cpu[i]
        );
    }
}

#[test]
fn writes_every_packed_format_with_odd_strides_and_partial_tiles() {
    pollster::block_on(async {
        let Some(codec) = codec(false, wgpu::Limits::default()).await else {
            return;
        };
        for format in packed() {
            assert!(format.supports_gpu_encode());
            for (w, h, pad, extra, order) in [
                (1, 1, 0, 0, ChannelOrder::Rgba),
                (3, 7, 3, 1, ChannelOrder::Bgra),
                (32, 32, 0, 0, ChannelOrder::Rgba),
                (31, 33, 1, 8, ChannelOrder::Rgba),
                (35, 65, 2, 3, ChannelOrder::Bgra),
                (257, 269, 0, 0, ChannelOrder::Bgra),
            ] {
                let stride = w * 4 + pad;
                let src = pixels(stride, h);
                let surface = Rgba8Surface::new(&src, w, h, stride).unwrap();
                let mut options = PtxEncodeOptions::new(format);
                options.channel_order = order;
                options.row_pitch = format.bytes_per_pixel().map(|bpp| w * bpp + extra);
                compare(&codec, surface, options, EncodeBackend::Compute).await;
                if pad == 0 {
                    let expected =
                        PtxEncoder::encode_surface(surface, PtxEncodeOptions::new(format)).unwrap();
                    let fast = codec
                        .encode_fast_rgba8(&src, w, h, GpuEncodeOptions::new(format))
                        .await
                        .unwrap();
                    assert_eq!(fast.backend, EncodeBackend::Compute);
                    assert_eq!(fast.data, expected);
                }
            }
        }
    });
}

#[test]
fn limited_buffers_preserve_tile_order_and_separate_alpha_planes() {
    pollster::block_on(async {
        let Some(codec) = codec(
            false,
            wgpu::Limits {
                max_storage_buffer_binding_size: 5120,
                ..Default::default()
            },
        )
        .await
        else {
            return;
        };
        let (w, h, stride) = (35, 99, 141);
        let src = pixels(stride, h);
        let surface = Rgba8Surface::new(&src, w, h, stride).unwrap();
        for format in packed().chain([
            PtxFormat::Etc1,
            PtxFormat::Etc1A8,
            PtxFormat::Etc1CompressedAlpha,
            PtxFormat::Etc1Palette,
        ]) {
            let mut options = PtxEncodeOptions::new(format);
            options.row_pitch = format.bytes_per_pixel().map(|bpp| w * bpp + 3);
            compare(&codec, surface, options, EncodeBackend::Compute).await;
        }
        let mut options = PtxEncodeOptions::new(PtxFormat::A8);
        options.row_pitch = Some(5121);
        compare(&codec, surface, options, EncodeBackend::CpuFallback).await;
    });
}

#[test]
fn validates_before_dispatch_and_retains_astc_quality() {
    pollster::block_on(async {
        let Some(codec) = codec(
            false,
            wgpu::Limits {
                max_storage_buffer_binding_size: 8192,
                ..Default::default()
            },
        )
        .await
        else {
            return;
        };
        let src = pixels(36, 9);
        let surface = Rgba8Surface::new(&src, 9, 9, 36).unwrap();
        let mut options = PtxEncodeOptions::new(PtxFormat::Rgb888);
        options.row_pitch = Some(26);
        assert!(matches!(
            codec.encode_surface(surface, options).await,
            Err(PtxGpuError::Ptx(PtxError::InvalidRowPitch { .. }))
        ));
        assert!(matches!(
            codec
                .encode_fast_rgba8(&src, 9, 9, GpuEncodeOptions::new(PtxFormat::Unknown(-1)))
                .await,
            Err(PtxGpuError::UnsupportedFormat)
        ));
        let invalid = PtxFormat::Astc {
            block_width: 7,
            block_height: 7,
        };
        assert!(!invalid.supports_gpu_encode());
        assert!(matches!(
            codec
                .encode_surface(surface, PtxEncodeOptions::new(invalid))
                .await,
            Err(PtxGpuError::InvalidAstcFootprint { .. })
        ));
        compare(
            &codec,
            surface,
            PtxEncodeOptions::new(PtxFormat::from(161)),
            EncodeBackend::CpuFallback,
        )
        .await;
    });
}

#[test]
fn edits_only_changed_blocks_and_preserves_packed_padding() {
    pollster::block_on(async {
        let Some(codec) = codec(false, Default::default()).await else {
            return;
        };
        let (w, h) = (101, 73);
        let patch_pixels = pixels(81 * 4 + 3, 70);
        let patch = Rgba8Surface::new(&patch_pixels, 81, 70, 81 * 4 + 3).unwrap();
        for format in packed() {
            let d = PtxDescriptor::new(w, h, format)
                .unwrap()
                .with_channel_order(ChannelOrder::Bgra)
                .with_row_pitch(format.bytes_per_pixel().map(|n| n * w + 3));
            let bytes = vec![0xa7; PtxPayloadLayout::for_encode(d).unwrap().total_len];
            let payload = PtxPayload::parse(&bytes, d).unwrap();
            let result = codec
                .replace_packed_region(&payload, 20, 3, patch)
                .await
                .unwrap();
            assert_eq!(result.backend, EncodeBackend::Compute);
            assert_eq!(
                result.data,
                PtxEncoder::replace_packed_region(&payload, 20, 3, patch).unwrap()
            );
        }
        for format in [
            PtxFormat::Etc1,
            PtxFormat::Etc1A8,
            PtxFormat::Etc1CompressedAlpha,
            PtxFormat::Etc1Palette,
        ] {
            let d = PtxDescriptor::new(w, h, format).unwrap();
            let mut raw = PtxEncoder::encode_image(
                &image::RgbaImage::new(w, h),
                PtxEncodeOptions::new(format),
            )
            .unwrap();
            if format == PtxFormat::Etc1Palette {
                raw.truncate(PtxPayloadLayout::for_encode(d).unwrap().color.end);
                raw.extend([2, 0, 15]);
                raw.extend(vec![0x55; (w as usize * h as usize).div_ceil(8)]);
            }
            let payload = PtxPayload::parse(&raw, d).unwrap();
            let image = PtxDecoder::decode_payload(&payload).unwrap();
            let same = codec
                .replace_etc1_region(&payload, 0, 0, Rgba8Surface::from_image(&image))
                .await
                .unwrap();
            assert_eq!(same.data, raw);
            let result = codec
                .replace_etc1_region(&payload, 20, 3, patch)
                .await
                .unwrap();
            assert_eq!(result.backend, EncodeBackend::Compute);
            assert_eq!(
                result.data,
                PtxEncoder::replace_etc1_region(&payload, 20, 3, patch).unwrap()
            );
        }
    });
}

#[test]
fn pvrtc_strips_use_the_neighbors_across_strips_and_at_both_seams() {
    pollster::block_on(async {
        let Some(codec) = codec(
            false,
            wgpu::Limits {
                max_storage_buffer_binding_size: 6144,
                ..Default::default()
            },
        )
        .await
        else {
            return;
        };
        for (w, h) in [(32, 128), (64, 64), (128, 32)] {
            let stride = w * 4 + 1;
            let src = pixels(stride, h);
            let surface = Rgba8Surface::new(&src, w, h, stride).unwrap();
            for format in [
                PtxFormat::Pvrtc1Rgba2Bpp,
                PtxFormat::Pvrtc1Rgba4Bpp,
                PtxFormat::Pvrtc1Rgb4BppA8,
                PtxFormat::Bgra8A8,
            ] {
                compare(
                    &codec,
                    surface,
                    PtxEncodeOptions::new(format),
                    EncodeBackend::Compute,
                )
                .await;
            }
        }
    });
}
