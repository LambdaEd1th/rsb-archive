#![cfg(all(feature = "gpu-core", not(target_arch = "wasm32")))]

use image::{Rgba, RgbaImage, imageops};
use rsb_archive::{
    ASTC_BLOCK_SIZES, AstcQuality, ChannelOrder, DecodeBackend, PtxDecoder, PtxDescriptor,
    PtxFormat, PtxGpuCodec, PtxGpuError, PtxPayload, PtxPayloadLayout, Rgba8Surface,
    encode_astc_rgba8,
};

#[path = "support/gpu.rs"]
mod gpu;
use gpu::codec;

fn assert_close(actual: &[u8], expected: &[u8], tolerance: u8) {
    assert_eq!(actual.len(), expected.len());
    if let Some((i, (a, b))) = actual
        .iter()
        .zip(expected)
        .enumerate()
        .find(|(_, (a, b))| a.abs_diff(**b) > tolerance)
    {
        panic!("byte {i} differs by more than {tolerance}: {a} vs {b}");
    }
}

async fn check_preview(codec: &PtxGpuCodec, payload: &PtxPayload<'_>, tolerance: u8) {
    let cpu = PtxDecoder::decode_payload(payload).unwrap();
    let actual = codec.decode_payload(payload).await.unwrap();
    assert_close(&actual, cpu.as_raw(), tolerance);
    let (w, h) = (cpu.width().div_ceil(3), cpu.height().div_ceil(2));
    let expected = imageops::resize(&cpu, w, h, imageops::FilterType::Triangle);
    let actual = codec.decode_preview(payload, w, h).await.unwrap();
    assert_close(&actual, expected.as_raw(), tolerance + 1);
}

#[test]
fn reads_every_packed_layout_with_pitch_swizzle_and_partial_tiles() {
    pollster::block_on(async {
        let Some(codec) = codec(false, wgpu::Limits::default()).await else {
            return;
        };
        let (w, h) = (35, 33);
        for code in (0..4).chain(21..24).chain([149]).chain(200..211) {
            let format = PtxFormat::from(code);
            assert!(format.supports_gpu_decode());
            for (pad, order) in [
                (0, ChannelOrder::Rgba),
                (4, ChannelOrder::Bgra),
                (3, ChannelOrder::Bgra),
            ] {
                let pitch = format.bytes_per_pixel().map(|n| w * n + pad);
                let desc = PtxDescriptor::new(w, h, format)
                    .unwrap()
                    .with_row_pitch(pitch)
                    .with_channel_order(order);
                let len = PtxPayloadLayout::for_encode(desc).unwrap().total_len;
                let data = (0..len)
                    .map(|i| (i * 113 + i / 7) as u8)
                    .collect::<Vec<_>>();
                let payload = PtxPayload::parse(&data, desc).unwrap();
                let uploaded = codec.upload_payload(&payload, None).unwrap();
                let direct = matches!(code, 0 | 208) && pad != 3;
                assert_eq!(
                    uploaded.backend(),
                    if direct {
                        DecodeBackend::Direct
                    } else {
                        DecodeBackend::Compute
                    }
                );
                check_preview(&codec, &payload, 0).await;
            }
        }
    });
}

#[test]
fn astc_uses_all_footprints_and_clips_both_edges() {
    pollster::block_on(async {
        let Some(portable) = codec(false, wgpu::Limits::default()).await else {
            return;
        };
        let native = codec(true, wgpu::Limits::default()).await.filter(|codec| {
            codec
                .device()
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC)
        });
        for (bw, bh) in ASTC_BLOCK_SIZES {
            let (w, h) = (bw + 1, 2 * bh - 1);
            let image = RgbaImage::from_fn(w, h, |x, y| {
                Rgba([
                    (17 * x) as u8,
                    (21 * y) as u8,
                    (7 * x + 9 * y) as u8,
                    (13 * x + 31 * y) as u8,
                ])
            });
            let data = encode_astc_rgba8(
                Rgba8Surface::from_image(&image),
                bw,
                bh,
                AstcQuality::FASTEST,
            )
            .unwrap();
            let format = PtxFormat::Astc {
                block_width: bw,
                block_height: bh,
            };
            let payload =
                PtxPayload::parse(&data, PtxDescriptor::new(w, h, format).unwrap()).unwrap();
            assert_eq!(
                portable.upload_payload(&payload, None).unwrap().backend(),
                DecodeBackend::Compute
            );
            check_preview(&portable, &payload, 0).await;
            if let Some(codec) = native.as_ref() {
                let uploaded = codec.upload_payload(&payload, None).unwrap();
                assert_eq!(uploaded.backend(), DecodeBackend::HardwareCompressed);
                assert_eq!((uploaded.width(), uploaded.height()), (w, h));
                assert_eq!(
                    (uploaded.texture().width(), uploaded.texture().height()),
                    (2 * bw, 2 * bh)
                );
                check_preview(codec, &payload, 1).await;
            }
        }
    });
}

#[test]
fn astc_compute_handles_full_digit_groups_and_maximum_scratch_indices() {
    pollster::block_on(async {
        let Some(codec) = codec(false, wgpu::Limits::default()).await else {
            return;
        };
        // Synthetic 8x8 blocks exercise modes outside the fast encoder's subset.
        let data = [
            0x2aad_a4c9_523c_dade_a1a7_c3c4_b8cc_b006_u128, // 192 levels, 32-bit trit window
            0x4599_5459_26c6_5ad3_0a20_2a00_04f8_3402,      // 160 levels, partial quint group
            0x8679_4c33_5406_cad3_c464_0612_0968_f806,      // four partitions, 18 endpoint values
            0x9f42_7bde_c484_3759_0000_0000_32f0_0544,      // 64 weights
            0xbdca_c744_d5ca_b827_c000_0000_d526_0445,      // 64 weights, two planes
        ]
        .map(u128::to_le_bytes);
        let desc = PtxDescriptor::new(40, 8, PtxFormat::from(163)).unwrap();
        let payload = PtxPayload::parse(data.as_flattened(), desc).unwrap();
        assert_eq!(
            codec.upload_payload(&payload, None).unwrap().backend(),
            DecodeBackend::Compute
        );
        check_preview(&codec, &payload, 0).await;
    });
}

#[test]
fn malformed_blocks_report_coordinates_before_any_upload() {
    pollster::block_on(async {
        let Some(codec) = codec(true, wgpu::Limits::default()).await else {
            return;
        };
        let desc = PtxDescriptor::new(7, 5, PtxFormat::from(160)).unwrap();
        let mut data = [
            0xfc, 0xfd, 255, 255, 255, 255, 255, 255, 1, 2, 3, 4, 5, 6, 7, 8,
        ]
        .repeat(4);
        data[48..].fill(0);
        let payload = PtxPayload::parse(&data, desc).unwrap();
        let error = codec.decode_payload(&payload).await.unwrap_err();
        assert!(error.to_string().contains("(1, 1)"));
        assert!(codec.upload_payload(&payload, None).is_err());
        data[48..].copy_from_slice(&[0xfc, 0xfd, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
        let payload = PtxPayload::parse(&data, desc).unwrap();
        // The CPU accepts noncanonical void extents. Do not let a driver
        // substitute an error color for those blocks.
        assert_eq!(
            codec.upload_payload(&payload, None).unwrap().backend(),
            DecodeBackend::Compute
        );
        check_preview(&codec, &payload, 0).await;
        assert!(codec.decode_preview(&payload, 0, 1).await.is_err());
        assert!(codec.decode_preview(&payload, 8, 1).await.is_err());

        // A synthetic mixed-mode block has an unsupported HDR partition
        // before an LDR partition. Both paths must advance the same cursor.
        let mixed = [
            2, 244, 97, 219, 52, 96, 6, 86, 40, 240, 39, 29, 235, 182, 71, 241,
        ];
        let desc = PtxDescriptor::new(4, 4, PtxFormat::from(160)).unwrap();
        let payload = PtxPayload::parse(&mixed, desc).unwrap();
        assert_eq!(
            codec.upload_payload(&payload, None).unwrap().backend(),
            DecodeBackend::Compute
        );
        check_preview(&codec, &payload, 0).await;
    });
}

#[test]
fn small_device_limits_fall_back_before_dispatch() {
    pollster::block_on(async {
        let limits = wgpu::Limits {
            max_texture_dimension_2d: 64,
            max_compute_workgroups_per_dimension: 1,
            max_storage_buffer_binding_size: 512,
            ..Default::default()
        };
        let Some(codec) = codec(false, limits).await else {
            return;
        };
        let data = [99; 65];
        for w in [9, 65] {
            let desc = PtxDescriptor::new(w, 1, PtxFormat::A8).unwrap();
            let payload = PtxPayload::parse(&data[..w as usize], desc).unwrap();
            check_preview(&codec, &payload, 0).await;
            if w == 9 {
                assert_eq!(
                    codec.upload_payload(&payload, None).unwrap().backend(),
                    DecodeBackend::CpuFallback
                );
            } else {
                assert!(matches!(
                    codec.upload_payload(&payload, None),
                    Err(PtxGpuError::TextureTooLarge { .. })
                ));
            }
        }
    });
}

#[test]
fn preview_renderer_never_filters_in_padded_edge_texels() {
    use rsb_archive::{PreviewOptions, PtxPreviewRenderer};
    pollster::block_on(async {
        let Some(codec) = codec(true, wgpu::Limits::default()).await else {
            return;
        };
        // Store a contrasting edge in the last row and column of a real
        // compressed block, then expose only the top-left 3x3 region.
        let image = RgbaImage::from_fn(4, 4, |x, y| {
            if x == 3 || y == 3 {
                Rgba([0, 0, 255, 255])
            } else {
                Rgba([255, 0, 0, 255])
            }
        });
        let data = encode_astc_rgba8(Rgba8Surface::from_image(&image), 4, 4, AstcQuality::FASTEST)
            .unwrap();
        let desc = PtxDescriptor::new(3, 3, PtxFormat::from(160)).unwrap();
        let payload = PtxPayload::parse(&data, desc).unwrap();
        let texture = codec.upload_payload(&payload, None).unwrap();
        let expected = PtxDecoder::decode_payload(&payload).unwrap();
        let device = codec.device();
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let renderer = PtxPreviewRenderer::new(device, format);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 12,
                height: 12,
                depth_or_array_layers: 1,
            },
            format,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let stride = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(12 * stride),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.render(
            &mut encoder,
            &target.create_view(&Default::default()),
            &texture,
            PreviewOptions::new(12, 12),
        );
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            target.size(),
        );
        codec.queue().submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            sender.send(result).unwrap()
        });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receiver.recv().unwrap().unwrap();
        let bytes = slice.get_mapped_range().unwrap();
        for y in [0, 11] {
            for x in [0, 11] {
                let idx = (y * stride + x * 4) as usize;
                assert_close(&bytes[idx..idx + 4], &expected.get_pixel(x / 4, y / 4).0, 1);
            }
        }
        drop(bytes);
        buffer.unmap();
    });
}

#[test]
fn resolved_etc1_planes_keep_their_meaning_on_a_hardware_device() {
    use rsb_archive::PtxRsbMetadata;
    pollster::block_on(async {
        let Some(codec) = codec(true, wgpu::Limits::default()).await else {
            return;
        };
        let hardware = codec
            .device()
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2);
        let mut bytes = vec![0; 32];
        for (alpha, format) in [
            (0, PtxFormat::Etc1),
            (35, PtxFormat::Etc1A8),
            (32, PtxFormat::Etc1CompressedAlpha),
            (6, PtxFormat::Etc1Palette),
        ] {
            bytes.resize(32 + alpha, 0);
            let desc =
                PtxDescriptor::from_rsb_payload(5, 7, PtxRsbMetadata::new(147), &bytes).unwrap();
            assert_eq!(desc.format, format);
            let payload = PtxPayload::parse(&bytes, desc).unwrap();
            let upload = codec.upload_payload(&payload, None).unwrap();
            if hardware && alpha == 0 {
                assert_eq!(upload.backend(), DecodeBackend::HardwareCompressed);
                assert_eq!(
                    (upload.texture().width(), upload.texture().height()),
                    (8, 8)
                );
            } else {
                assert_eq!(upload.backend(), DecodeBackend::Compute);
            }
            check_preview(&codec, &payload, 0).await;
        }
        // ETC2 uses differential overflow for its extended modes. This ETC1
        // payload must preserve the software decoder's clamped color instead.
        let bytes = [4, 0, 0, 2, 0, 0, 0, 0];
        let payload =
            PtxPayload::parse(&bytes, PtxDescriptor::new(4, 4, PtxFormat::Etc1).unwrap()).unwrap();
        assert_eq!(
            codec.upload_payload(&payload, None).unwrap().backend(),
            DecodeBackend::Compute
        );
        check_preview(&codec, &payload, 0).await;
    });
}

#[test]
fn decodes_two_bpp_mixed_modes_and_wraps_across_rectangular_edges() {
    pollster::block_on(async {
        let Some(codec) = codec(false, Default::default()).await else {
            return;
        };
        for (w, h) in [(16, 8), (32, 128), (128, 16), (256, 256)] {
            let d = PtxDescriptor::new(w, h, PtxFormat::Pvrtc1Rgba2Bpp).unwrap();
            let mut state = 0x45aa7b88u32;
            let mut bytes: Vec<u8> = (0..w * h / 4)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    state as u8
                })
                .collect();
            for (i, word) in bytes.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                word[4] = (word[4] & !1) | u8::from(i % 4 != 0);
                word[0] = (word[0] & !1) | u8::from(i % 4 >= 2);
                if i % 4 >= 2 {
                    word[2] = (word[2] & !16) | (((i % 2) as u8) << 4);
                }
            }
            let payload = PtxPayload::parse(&bytes, d).unwrap();
            assert_eq!(
                codec.upload_payload(&payload, None).unwrap().backend(),
                DecodeBackend::Compute
            );
            check_preview(&codec, &payload, 0).await;
        }
    });
}
