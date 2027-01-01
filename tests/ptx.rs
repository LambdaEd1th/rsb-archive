use image::{Rgba, RgbaImage};
use rsb_archive::{
    ChannelOrder, PtxDecoder, PtxDescriptor, PtxEncodeOptions, PtxEncoder, PtxFormat,
    PtxFormatCode, PtxPayload, PtxPayloadLayout, PtxRsbMetadata, Rgba8Surface, resolve_rsb_format,
};

#[test]
fn resolves_ambiguous_rsb_formats_once() {
    assert_eq!(
        resolve_rsb_format(PtxFormatCode(30), None, None).unwrap(),
        PtxFormat::Pvrtc1Rgba4Bpp
    );
    assert_eq!(
        resolve_rsb_format(PtxFormatCode(30), None, Some(1)).unwrap(),
        PtxFormat::Pvrtc1Rgba4Bpp
    );
    assert_eq!(
        resolve_rsb_format(PtxFormatCode(30), Some(49), Some(100)).unwrap(),
        PtxFormat::Etc1Palette
    );
    assert_eq!(
        resolve_rsb_format(PtxFormatCode(147), None, None).unwrap(),
        PtxFormat::Etc1
    );
    assert_eq!(
        resolve_rsb_format(PtxFormatCode(147), Some(64), Some(100)).unwrap(),
        PtxFormat::Etc1Palette
    );
    assert!(resolve_rsb_format(PtxFormatCode(-1), None, None).is_err());
}

#[test]
fn resolves_ambiguous_rsb_formats_from_payload_layout() {
    let metadata = |code, additional_byte_count| PtxRsbMetadata {
        format_code: PtxFormatCode(code),
        extra_word_10: additional_byte_count,
        extra_word_14: Some(100),
        row_pitch: None,
        channel_order: ChannelOrder::Rgba,
    };

    let etc1 = PtxDescriptor::from_rsb_payload(4, 4, metadata(147, None), &[0; 8]).unwrap();
    assert_eq!(etc1.format, PtxFormat::Etc1);

    let etc1_a8 = PtxDescriptor::from_rsb_payload(4, 4, metadata(147, None), &[0; 24]).unwrap();
    assert_eq!(etc1_a8.format, PtxFormat::Etc1A8);

    let etc1_compressed_alpha =
        PtxDescriptor::from_rsb_payload(4, 4, metadata(147, None), &[0; 16]).unwrap();
    assert_eq!(etc1_compressed_alpha.format, PtxFormat::Etc1CompressedAlpha);

    let mut palette = vec![0; 8];
    palette.push(16);
    palette.extend(0..16);
    palette.extend([0; 8]);
    let etc1_palette =
        PtxDescriptor::from_rsb_payload(4, 4, metadata(147, Some(25)), &palette).unwrap();
    assert_eq!(etc1_palette.format, PtxFormat::Etc1Palette);

    let pvrtc = PtxDescriptor::from_rsb_payload(8, 8, metadata(30, None), &[0; 32]).unwrap();
    assert_eq!(pvrtc.format, PtxFormat::Pvrtc1Rgba4Bpp);
}

#[test]
fn computes_block_and_alpha_ranges_for_odd_dimensions() {
    let raw = PtxDescriptor::new(5, 7, PtxFormat::Etc1A8).unwrap();
    let raw_layout = PtxPayloadLayout::for_encode(raw).unwrap();
    assert_eq!(raw_layout.color, 0..32);
    assert_eq!(raw_layout.alpha.unwrap().range, 32..67);

    let compressed = PtxDescriptor::new(5, 7, PtxFormat::Etc1CompressedAlpha).unwrap();
    let compressed_layout = PtxPayloadLayout::for_encode(compressed).unwrap();
    assert_eq!(compressed_layout.color, 0..32);
    assert_eq!(compressed_layout.alpha.unwrap().range, 32..64);

    let palette = PtxDescriptor::new(5, 7, PtxFormat::Etc1Palette).unwrap();
    assert_eq!(PtxPayloadLayout::for_encode(palette).unwrap().total_len, 67);
}

#[test]
fn packed_formats_have_consistent_byte_order() {
    let image = RgbaImage::from_pixel(1, 1, Rgba([18, 107, 212, 149]));
    let cases = [
        (PtxFormat::La88, vec![112, 149], [112, 112, 112, 149]),
        (PtxFormat::Al88, vec![149, 112], [112, 112, 112, 149]),
        (PtxFormat::Rgb332, vec![15], [0, 109, 255, 255]),
        (
            PtxFormat::Argb8888,
            vec![212, 107, 18, 149],
            [18, 107, 212, 149],
        ),
    ];
    for (format, expected_bytes, expected_pixel) in cases {
        let encoded = PtxEncoder::encode_image(&image, PtxEncodeOptions::new(format)).unwrap();
        assert_eq!(encoded, expected_bytes, "{format:?}");
        let descriptor = PtxDescriptor::new(1, 1, format).unwrap();
        let decoded = PtxDecoder::decode_with_descriptor(&encoded, descriptor).unwrap();
        assert_eq!(decoded.get_pixel(0, 0).0, expected_pixel, "{format:?}");
    }
}

#[test]
fn linear_pitch_and_apple_channel_order_are_explicit() {
    let descriptor = PtxDescriptor::new(1, 2, PtxFormat::Rgba8888)
        .unwrap()
        .with_row_pitch(Some(8))
        .with_channel_order(ChannelOrder::Bgra);
    let bytes = [30, 20, 10, 40, 0, 0, 0, 0, 70, 60, 50, 80, 0, 0, 0, 0];
    let decoded = PtxDecoder::decode_with_descriptor(&bytes, descriptor).unwrap();
    assert_eq!(decoded.get_pixel(0, 0).0, [10, 20, 30, 40]);
    assert_eq!(decoded.get_pixel(0, 1).0, [50, 60, 70, 80]);
}

#[test]
fn tiled_payloads_include_complete_edge_tiles() {
    let image = RgbaImage::from_pixel(1, 1, Rgba([255, 0, 0, 255]));
    let bytes =
        PtxEncoder::encode_image(&image, PtxEncodeOptions::new(PtxFormat::Rgb565Block)).unwrap();
    assert_eq!(bytes.len(), 32 * 32 * 2);
    let descriptor = PtxDescriptor::new(1, 1, PtxFormat::Rgb565Block).unwrap();
    let decoded = PtxDecoder::decode_with_descriptor(&bytes, descriptor).unwrap();
    assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
}

#[test]
fn every_cpu_entry_rejects_truncated_payloads_without_panicking() {
    let formats = [
        PtxFormat::Rgba8888,
        PtxFormat::Rgba4444,
        PtxFormat::A8,
        PtxFormat::Rgb888,
        PtxFormat::Argb8888,
        PtxFormat::Rgba4444Block,
        PtxFormat::Etc1,
        PtxFormat::Etc1A8,
        PtxFormat::Etc1CompressedAlpha,
        PtxFormat::Etc1Palette,
        PtxFormat::Astc {
            block_width: 4,
            block_height: 4,
        },
    ];
    for format in formats {
        let descriptor = PtxDescriptor::new(4, 4, format).unwrap();
        let layout = PtxPayloadLayout::for_encode(descriptor).unwrap();
        let truncated = vec![0; layout.total_len.saturating_sub(1)];
        assert!(
            PtxPayload::parse(&truncated, descriptor).is_err(),
            "{format:?}"
        );
    }
}

#[test]
fn manifest_decoder_delegates_to_resolved_descriptor() {
    let image = RgbaImage::from_fn(4, 4, |x, y| {
        Rgba([x as u8 * 40, y as u8 * 50, 90, (x + y) as u8 * 30])
    });
    let encoded =
        PtxEncoder::encode_image(&image, PtxEncodeOptions::new(PtxFormat::Etc1A8)).unwrap();
    let decoded =
        PtxDecoder::decode_rgba8(&encoded, 4, 4, 147, None, Some(100), None, false).unwrap();
    for (actual, source) in decoded.pixels().zip(image.pixels()) {
        assert_eq!(actual[3], source[3]);
    }

    let metadata = PtxRsbMetadata {
        format_code: PtxFormatCode(147),
        extra_word_10: None,
        extra_word_14: Some(100),
        row_pitch: None,
        channel_order: ChannelOrder::Rgba,
    };
    assert_eq!(
        PtxDescriptor::from_rsb_payload(4, 4, metadata, &encoded)
            .unwrap()
            .format,
        PtxFormat::Etc1A8
    );
}

#[test]
fn rgba8_etc1_palette_entry_matches_ptx_encoder_dispatch() {
    use rsb_archive::Rgba8Surface;
    use rsb_archive::ptx::codec::etc1::{decode_palette_alpha_rgba8, encode_palette_alpha_rgba8};

    let rgba8 = RgbaImage::from_fn(4, 4, |x, y| {
        Rgba([
            (x * 55) as u8,
            (y * 63) as u8,
            ((x + y) * 29) as u8,
            ((x + y) * 31) as u8,
        ])
    });
    let canonical = encode_palette_alpha_rgba8(Rgba8Surface::from_image(&rgba8)).unwrap();
    let dispatched =
        PtxEncoder::encode_image(&rgba8, PtxEncodeOptions::new(PtxFormat::Etc1Palette)).unwrap();
    assert_eq!(canonical, dispatched);
    let decoded = decode_palette_alpha_rgba8(&canonical, 4, 4).unwrap();
    let descriptor = PtxDescriptor::new(4, 4, PtxFormat::Etc1Palette).unwrap();
    let dispatched_decoded = PtxDecoder::decode_with_descriptor(&canonical, descriptor).unwrap();
    assert_eq!(decoded, dispatched_decoded);
}

#[test]
fn resolves_rsb_pitch_after_resolving_platform_aliases() {
    for (code, expected) in [
        (160, 256),
        (161, 208),
        (162, 176),
        (163, 128),
        (30, 32),
        (148, 256),
        (0, 256),
    ] {
        let format = PtxFormat::from(code);
        assert_eq!(format.rsb_pitch(64, 0).unwrap(), expected);
        assert_eq!(format.rsb_pitch(64, expected).unwrap(), expected);
    }
    let palette = resolve_rsb_format(30.into(), Some(1), None).unwrap();
    assert_eq!(palette.rsb_pitch(64, 0).unwrap(), 0);
    assert_eq!(palette.rsb_pitch(64, 17).unwrap(), 17);
    assert!(PtxFormat::from(161).rsb_pitch(64, 192).is_err());
    assert!(PtxFormat::from(30).rsb_pitch(64, 256).is_err());
    assert!(PtxFormat::from(148).rsb_pitch(64, 32).is_err());
    assert!(PtxFormat::Rgba8888.rsb_pitch(64, 255).is_err());
    assert_eq!(PtxFormat::Rgba8888.rsb_pitch(64, 272).unwrap(), 272);
    assert!(PtxFormat::Rgba8888.rsb_pitch(u32::MAX, 0).is_err());
    assert!(PtxFormat::from(161).rsb_pitch(u32::MAX, 0).is_err());
    assert!(PtxFormat::from(161).rsb_pitch(0, 0).is_err());
    assert!(PtxFormat::from(161).rsb_pitch(64, -1).is_err());
}

#[test]
fn packed_edits_keep_every_byte_outside_the_patch_including_padding() {
    let (w, h) = (67, 35);
    let (x, y) = (29, 31);
    let patch = RgbaImage::from_fn(38, 4, |i, j| {
        Rgba([i as u8, j as u8, 240, 127 + (i % 2) as u8])
    });
    let surface = Rgba8Surface::from_image(&patch);
    for code in (0..4).chain(21..24).chain(200..211) {
        let format = PtxFormat::from(code);
        let mut options = PtxEncodeOptions::new(format);
        options.channel_order = ChannelOrder::Bgra;
        options.row_pitch = format.bytes_per_pixel().map(|n| n * w + 5);
        let desc = PtxDescriptor::new(w, h, format)
            .unwrap()
            .with_channel_order(options.channel_order)
            .with_row_pitch(options.row_pitch);
        let layout = PtxPayloadLayout::for_encode(desc).unwrap();
        let original = vec![0xad; layout.total_len];
        let payload = PtxPayload::parse(&original, desc).unwrap();
        let mut atlas = RgbaImage::new(w, h);
        image::imageops::replace(&mut atlas, &patch, x.into(), y.into());
        let expected = PtxEncoder::encode_image(&atlas, options).unwrap();
        let edited = PtxEncoder::replace_packed_region(&payload, x, y, surface).unwrap();
        // Independently mark bytes belonging to the patch by encoding a
        // white mask. Every packed format represents opaque white as all ones.
        let mut mask = RgbaImage::new(w, h);
        image::imageops::replace(
            &mut mask,
            &RgbaImage::from_pixel(38, 4, Rgba([255; 4])),
            x.into(),
            y.into(),
        );
        let mask = PtxEncoder::encode_image(&mask, options).unwrap();
        for (i, &v) in edited.iter().enumerate() {
            assert_eq!(
                v,
                if mask[i] != 0 {
                    expected[i]
                } else {
                    original[i]
                },
                "{format:?} byte {i}"
            );
        }
        assert!(PtxEncoder::replace_packed_region(&payload, x + 1, y, surface).is_err());
    }
}

#[test]
fn ios_bgra8_a8_uses_separate_alpha_and_preserves_ignored_bytes_on_sprite_edits() {
    use rsb_archive::{
        ChannelOrder, PtxDecoder, PtxDescriptor, PtxEncodeOptions, PtxEncoder, PtxFormat,
        PtxPayload, Rgba8Surface,
    };
    let format = PtxFormat::from(149);
    assert_eq!(format, PtxFormat::Bgra8A8);
    assert_eq!(format.rsb_pitch(256, 0).unwrap(), 1024);
    let mut d = PtxDescriptor::new(2, 1, format).unwrap();
    let bytes = [3, 2, 1, 0, 6, 5, 4, 91, 32, 128];
    for order in [ChannelOrder::Rgba, ChannelOrder::Bgra] {
        d.channel_order = order;
        let payload = PtxPayload::parse(&bytes, d).unwrap();
        assert_eq!(payload.color(), &bytes[..8]);
        assert_eq!(payload.alpha().unwrap(), [32, 128]);
        let image = PtxDecoder::decode_payload(&payload).unwrap();
        assert_eq!(image.as_raw(), &[1, 2, 3, 32, 4, 5, 6, 128]);
        let encoded = PtxEncoder::encode_image(&image, PtxEncodeOptions::new(format)).unwrap();
        assert_eq!(encoded, [3, 2, 1, 255, 6, 5, 4, 255, 32, 128]);
        let patch = Rgba8Surface::new(&[44, 33, 22, 11], 1, 1, 4).unwrap();
        assert_eq!(
            PtxEncoder::replace_packed_region(&payload, 1, 0, patch).unwrap(),
            [3, 2, 1, 0, 22, 33, 44, 91, 32, 11]
        );
    }
    assert!(PtxPayload::parse(&bytes[..9], d).is_err());
    assert_eq!(PtxFormat::from(150), PtxFormat::Unknown(150));
}
