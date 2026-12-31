use image::{Rgba, RgbaImage};
use rsb_archive::{PtxDecoder, PtxDescriptor, PtxEncodeOptions, PtxEncoder, PtxFormat};

fn encode(image: &RgbaImage, format: PtxFormat) -> Vec<u8> {
    PtxEncoder::encode_image(image, PtxEncodeOptions::new(format)).unwrap()
}

fn decode(data: &[u8], width: u32, height: u32, format: PtxFormat) -> RgbaImage {
    let descriptor = PtxDescriptor::new(width, height, format).unwrap();
    PtxDecoder::decode_with_descriptor(data, descriptor).unwrap()
}

#[test]
fn compressed_alpha_depends_only_on_opacity() {
    let format = PtxFormat::Etc1CompressedAlpha;
    let mut image = RgbaImage::from_fn(16, 5, |x, _| Rgba([40, 120, 190, (x * 17) as u8]));
    let data = encode(&image, format);
    let actual = decode(&data, 16, 5, format);
    let error: u32 = actual
        .pixels()
        .zip(image.pixels())
        .map(|(p, q)| u32::from(p[3].abs_diff(q[3])))
        .sum();
    assert!(
        error <= image.width() * image.height() * 5,
        "total alpha error {error}"
    );
    for (i, p) in image.pixels_mut().enumerate() {
        *p = Rgba([i as u8, 255, 0, p[3]]);
    }
    let recolored = encode(&image, format);
    assert_eq!(&recolored[data.len() / 2..], &data[data.len() / 2..]);
}

#[test]
fn palette_indices_start_in_the_high_nibble_and_pad_the_last_byte() {
    let image = RgbaImage::from_fn(5, 3, |x, y| Rgba([10, 20, 30, ((x + 5 * y) * 17) as u8]));
    let bytes = encode(&image, PtxFormat::Etc1Palette);
    assert_eq!(
        &bytes[16 + 17..],
        &[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xe0]
    );
    let output = decode(&bytes, 5, 3, PtxFormat::Etc1Palette);
    assert!(
        output
            .pixels()
            .zip(image.pixels())
            .all(|(a, b)| a[3] == b[3])
    );
}

#[test]
fn selects_the_correct_split_for_asymmetric_color_edges() {
    for flipped in [false, true] {
        let image = RgbaImage::from_fn(4, 4, |x, y| {
            let (u, v) = if flipped { (y, x) } else { (x, y) };
            let tint = (v * 6 + u % 2 * 4) as u8;
            if u < 2 {
                Rgba([210 + tint, 31 + tint, 5 + tint, 255])
            } else {
                Rgba([6 + tint, 88 + tint, 201 + tint, 255])
            }
        });
        let bytes = encode(&image, PtxFormat::Etc1);
        assert_eq!(bytes[3] & 1, u8::from(flipped));
        let decoded = decode(&bytes, 4, 4, PtxFormat::Etc1);
        for (a, b) in image.pixels().zip(decoded.pixels()) {
            assert!(
                a.0.into_iter().zip(b.0).all(|(x, y)| x.abs_diff(y) <= 14),
                "{a:?} vs {b:?}"
            );
        }
    }
}

#[test]
fn decodes_android_reference_pixels_in_both_block_modes() {
    // Independent reference from AOSP etc1_decode_image. Left: individual
    // endpoints. Right: flipped, signed differential endpoints.
    let data = [
        0xc2, 0x3a, 0x5e, 0x58, 0x00, 0xff, 0x55, 0xaa, 0x84, 0x6b, 0x58, 0xbb, 0xd2, 0x33, 0x33,
        0xaa,
    ];
    let pixels: [u32; 32] = [
        0xc32a_4cff,
        0xc32a_4cff,
        0x8cff_ffff,
        0x8cff_ffff,
        0x6c53_42ff,
        0x6c53_42ff,
        0xd4bb_aaff,
        0x341b_0aff,
        0xaf16_38ff,
        0xaf16_38ff,
        0x43cb_ffff,
        0x43cb_ffff,
        0x341b_0aff,
        0x341b_0aff,
        0x341b_0aff,
        0xd4bb_aaff,
        0xc32a_4cff,
        0xc32a_4cff,
        0x8cff_ffff,
        0x8cff_ffff,
        0x84a5_7bff,
        0x84a5_7bff,
        0x84a5_7bff,
        0x4263_39ff,
        0xaf16_38ff,
        0xaf16_38ff,
        0x43cb_ffff,
        0x43cb_ffff,
        0xcdee_c4ff,
        0xcdee_c4ff,
        0x84a5_7bff,
        0x4263_39ff,
    ];
    let actual = decode(&data, 8, 4, PtxFormat::Etc1);
    assert!(actual.pixels().map(|p| u32::from_be_bytes(p.0)).eq(pixels));
}

fn replace(
    data: &[u8],
    descriptor: PtxDescriptor,
    x: u32,
    y: u32,
    patch: &RgbaImage,
) -> Result<Vec<u8>, rsb_archive::PtxError> {
    let payload = rsb_archive::PtxPayload::parse(data, descriptor)?;
    PtxEncoder::replace_etc1_region(&payload, x, y, rsb_archive::Rgba8Surface::from_image(patch))
}

#[test]
fn edits_only_the_covered_blocks_in_each_etc1_plane() {
    let atlas = RgbaImage::from_fn(13, 11, |x, y| {
        Rgba([(x * 16) as u8, (y * 23) as u8, 61, ((x + y) * 9) as u8])
    });
    for format in [
        PtxFormat::Etc1,
        PtxFormat::Etc1A8,
        PtxFormat::Etc1CompressedAlpha,
        PtxFormat::Etc1Palette,
    ] {
        let desc = PtxDescriptor::new(13, 11, format).unwrap();
        let payload = encode(&atlas, format);
        let original = decode(&payload, 13, 11, format);
        let bytes = 4 * 3 * 8;
        for (x, y, w, h) in [(4, 4, 4, 4), (3, 2, 3, 5), (12, 9, 1, 2)] {
            let unchanged = image::imageops::crop_imm(&original, x, y, w, h).to_image();
            assert_eq!(replace(&payload, desc, x, y, &unchanged).unwrap(), payload);
            let patch = RgbaImage::from_pixel(w, h, Rgba([240, 10, 240, 255]));
            let edited = replace(&payload, desc, x, y, &patch).unwrap();
            let result = decode(&edited, 13, 11, format);
            for by in 0..3 {
                for bx in 0..4 {
                    let covered = (x / 4..(x + w).div_ceil(4)).contains(&bx)
                        && (y / 4..(y + h).div_ceil(4)).contains(&by);
                    if !covered {
                        let offset = (by * 4 + bx) as usize * 8;
                        assert_eq!(edited[offset..offset + 8], payload[offset..offset + 8]);
                        if format == PtxFormat::Etc1CompressedAlpha {
                            assert_eq!(
                                edited[bytes + offset..bytes + offset + 8],
                                payload[bytes + offset..bytes + offset + 8]
                            );
                        }
                    }
                }
            }
            assert_ne!(result.get_pixel(x, y), original.get_pixel(x, y));
            if matches!(format, PtxFormat::Etc1A8 | PtxFormat::Etc1Palette) {
                for (px, py, p) in result.enumerate_pixels() {
                    assert_eq!(
                        p[3],
                        if (x..x + w).contains(&px) && (y..y + h).contains(&py) {
                            255
                        } else {
                            original.get_pixel(px, py)[3]
                        }
                    );
                }
            }
        }
        for (x, y) in [(13, 0), (0, 11), (u32::MAX, 0)] {
            assert!(matches!(
                replace(&payload, desc, x, y, &RgbaImage::new(1, 1)),
                Err(rsb_archive::PtxError::InvalidRegion { .. })
            ));
        }
    }
}

#[test]
fn alpha_only_and_color_only_edits_are_independent() {
    let fmt = PtxFormat::Etc1CompressedAlpha;
    let desc = PtxDescriptor::new(4, 4, fmt).unwrap();
    let payload = encode(&RgbaImage::from_pixel(4, 4, Rgba([100, 150, 200, 20])), fmt);
    let mut patch = decode(&payload, 4, 4, fmt);
    for p in patch.pixels_mut() {
        p[3] = 240;
    }
    let edited = replace(&payload, desc, 0, 0, &patch).unwrap();
    assert_eq!(edited[..8], payload[..8]);
    assert_ne!(edited[8..], payload[8..]);
    let mut patch = decode(&payload, 4, 4, fmt);
    for p in patch.pixels_mut() {
        p[1] = 0;
    }
    let edited = replace(&payload, desc, 0, 0, &patch).unwrap();
    assert_eq!(edited[8..], payload[8..]);
    assert_ne!(edited[..8], payload[..8]);
}

#[test]
fn keeps_compact_palette_indices_until_a_new_opacity_is_needed() {
    let fmt = PtxFormat::Etc1Palette;
    let desc = PtxDescriptor::new(4, 4, fmt).unwrap();
    // Non-sorted five-entry palette, using three bits per pixel. Index 2
    // straddles two bytes. The unused bits in neighboring indices must survive.
    let mut raw = vec![0; 8];
    raw.extend([5, 7, 0, 15, 5, 13, 0b00000101, 0b00111000, 0, 0, 0, 0]);
    let one = |a| RgbaImage::from_pixel(1, 1, Rgba([0, 0, 0, a]));
    let changed = replace(&raw, desc, 2, 0, &one(221)).unwrap();
    assert_eq!(&changed[8..14], &raw[8..14]);
    assert_eq!(&changed[14..], &[0b00000110, 0b00111000, 0, 0, 0, 0]);
    let expanded = replace(&raw, desc, 2, 0, &one(34)).unwrap();
    assert_eq!(expanded[8], 16);
    let mut expected = decode(&raw, 4, 4, fmt);
    expected.get_pixel_mut(2, 0)[3] = 34;
    assert!(
        expected
            .pixels()
            .map(|p| p[3])
            .eq(decode(&expanded, 4, 4, fmt).pixels().map(|p| p[3]))
    );

    let binary = [0u8; 11];
    let updated = replace(&binary, desc, 3, 0, &one(255)).unwrap();
    assert_eq!(&updated[8..], &[0, 0x10, 0]);
}
