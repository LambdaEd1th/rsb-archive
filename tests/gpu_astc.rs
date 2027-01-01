#![cfg(all(feature = "gpu-core", not(target_arch = "wasm32")))]

#[path = "support/gpu.rs"]
mod gpu;

use image::{Rgba, RgbaImage};
use rsb_archive::{
    ASTC_BLOCK_SIZES, AstcQuality, EncodeBackend, GpuEncodeOptions, PtxEncodeOptions, PtxFormat,
    Rgba8Surface, decode_astc_rgba8,
};

fn image(bw: u32, bh: u32) -> RgbaImage {
    RgbaImage::from_fn(8 * bw - 1, 5 * bh - 2, |x, y| {
        let a = ((x * 71 + y * 19) % 256) as u8;
        let b = ((x * 29 + y * 41) % 256) as u8;
        Rgba(match (x / bw + 3 * (y / bh)) % 8 {
            0 => [0; 4],
            1 => [a, a, a, 255],
            2 => [a, a, a, b],
            3 => [a, b, 255 - a, 255],
            4 => [a, 255 - a, 74, b],
            5 if x % bw < bw / 2 => [255, 35, 42, 0],
            5 => [15, 97, 225, 255],
            6 => [a, a / 3, a / 2, b],
            _ if x % bw > y % bh => [30, a, 231, b],
            _ => [210, 4, b, 255],
        })
    })
}

// Use the decoder as an independent check of every emitted header, color
// and weight stream. Replicated texels outside the image do not contribute.
fn errors(src: &RgbaImage, bytes: &[u8], bw: u32, bh: u32) -> Vec<u64> {
    let (w, h) = src.dimensions();
    let decoded = decode_astc_rgba8(bytes, w, h, bw, bh).unwrap();
    let cols = w.div_ceil(bw);
    let mut scores = vec![0; (cols * h.div_ceil(bh)) as usize];
    for (x, y, pixel) in src.enumerate_pixels() {
        let other = decoded.get_pixel(x, y);
        let delta = |i: usize| u64::from(pixel[i].abs_diff(other[i])).pow(2);
        scores[((y / bh) * cols + x / bw) as usize] +=
            (64 + u64::from(pixel[3])) * (delta(0) + delta(1) + delta(2)) + 384 * delta(3);
    }
    scores
}

#[test]
fn astc_search_never_increases_decoded_block_error() {
    pollster::block_on(async {
        let Some(codec) = gpu::codec(false, Default::default()).await else {
            return;
        };
        // A small storage limit permits the initial fast pass but not the
        // lookup tables. It gives us the incumbent without a second shader.
        let Some(preview) = gpu::codec(
            false,
            wgpu::Limits {
                max_storage_buffer_binding_size: 48 * 1024,
                ..Default::default()
            },
        )
        .await
        else {
            return;
        };
        assert!(codec.supports_astc_search());
        assert!(!preview.supports_astc_search());
        for (bw, bh) in ASTC_BLOCK_SIZES {
            let format = PtxFormat::Astc {
                block_width: bw,
                block_height: bh,
            };
            let src = image(bw, bh);
            let initial = preview
                .encode_fast_rgba8(
                    src.as_raw(),
                    src.width(),
                    src.height(),
                    GpuEncodeOptions::new(format),
                )
                .await
                .unwrap();
            assert_eq!(initial.backend, EncodeBackend::ComputeFast);
            let mut previous = errors(&src, &initial.data, bw, bh);
            for quality in [
                AstcQuality::FASTEST,
                AstcQuality::FAST,
                AstcQuality::MEDIUM,
                AstcQuality::THOROUGH,
                AstcQuality::VERY_THOROUGH,
                AstcQuality::EXHAUSTIVE,
            ] {
                let mut options = PtxEncodeOptions::new(format);
                options.astc_quality = quality;
                let result = codec
                    .encode_surface(Rgba8Surface::from_image(&src), options)
                    .await
                    .unwrap();
                assert_eq!(result.backend, EncodeBackend::ComputeFast);
                let scores = errors(&src, &result.data, bw, bh);
                for (i, (&new, &old)) in scores.iter().zip(&previous).enumerate() {
                    assert!(
                        new <= old,
                        "{bw}x{bh} {quality:?}, block {i}: {new} > {old}"
                    );
                }
                if quality == AstcQuality::FASTEST {
                    assert!(
                        scores.iter().sum::<u64>() < previous.iter().sum::<u64>(),
                        "{bw}x{bh}"
                    );
                    let fast = codec
                        .encode_fast_rgba8(
                            src.as_raw(),
                            src.width(),
                            src.height(),
                            GpuEncodeOptions::new(format),
                        )
                        .await
                        .unwrap();
                    assert_eq!(fast, result);
                }
                previous = scores;
            }
        }
    });
}
