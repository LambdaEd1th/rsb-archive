use image::{Rgba, RgbaImage, imageops};
use rsb_archive::{
    ASTC_BLOCK_SIZES, AstcQuality, PtxDecoder, PtxDescriptor, PtxEncoder, PtxError, PtxFormat,
    PtxPayload, Rgba8Surface, decode_astc_rgba8, encode_astc_rgba8,
};

const QUALITY: AstcQuality = AstcQuality::MEDIUM;

#[test]
fn edits_only_changed_blocks_with_strided_pixels_and_partial_edges() {
    for (bw, bh) in ASTC_BLOCK_SIZES {
        let (w, h) = (bw * 2 + 1, bh + 2);
        let desc = PtxDescriptor::new(
            w,
            h,
            PtxFormat::Astc {
                block_width: bw,
                block_height: bh,
            },
        )
        .unwrap();
        let image = RgbaImage::from_fn(w, h, |x, y| Rgba([x as u8 * 7, y as u8 * 13, 53, 237]));
        let original = encode_astc_rgba8(
            Rgba8Surface::from_image(&image),
            bw,
            bh,
            AstcQuality::FASTEST,
        )
        .unwrap();
        let payload = PtxPayload::parse(&original, desc).unwrap();
        let decoded = PtxDecoder::decode_payload(&payload).unwrap();
        let crop = imageops::crop_imm(&decoded, bw - 1, bh - 1, bw + 2, 3).to_image();
        let mut bytes = Vec::new();
        for row in crop.rows() {
            for p in row {
                bytes.extend(p.0);
            }
            bytes.extend([0xee; 8]);
        }
        let apply = |bytes: &[u8]| {
            let source = Rgba8Surface::new(bytes, bw + 2, 3, (bw + 4) * 4).unwrap();
            PtxEncoder::replace_astc_region(&payload, bw - 1, bh - 1, source, QUALITY).unwrap()
        };
        // The crop intersects every block. Identical samples must be a no-op
        // even if the original encoder used a different quality preset.
        assert_eq!(apply(&bytes), original);
        let replacement = [0, 151, 251, 32];
        for row in 1..=2 {
            let index = ((bw + 4) * row + bw + 1) as usize * 4;
            bytes[index..index + 4].copy_from_slice(&replacement);
        }
        let edited = apply(&bytes);
        assert_eq!(&edited[..80], &original[..80]);
        let image = decode_astc_rgba8(&edited, w, h, bw, bh).unwrap();
        assert_eq!(image.get_pixel(w - 1, h - 1).0, replacement);
        assert_eq!(image.get_pixel(w - 1, h - 2).0, replacement);
    }
}

#[test]
fn rejects_invalid_regions_and_formats_before_writing() {
    let patch = Rgba8Surface::new(&[0; 16], 2, 2, 8).unwrap();
    let desc = PtxDescriptor::new(5, 5, PtxFormat::from(161)).unwrap();
    let payload = PtxPayload::parse(&[0; 16], desc).unwrap();
    for (x, y) in [(u32::MAX, 0), (0, u32::MAX), (4, 2), (2, 4)] {
        assert!(matches!(
            PtxEncoder::replace_astc_region(&payload, x, y, patch, QUALITY),
            Err(PtxError::InvalidRegion { .. })
        ));
    }
    let empty = RgbaImage::new(0, 3);
    assert!(matches!(
        PtxEncoder::replace_astc_region(&payload, 0, 0, Rgba8Surface::from_image(&empty), QUALITY),
        Err(PtxError::InvalidRegion { .. })
    ));
    let desc = PtxDescriptor::new(2, 2, PtxFormat::Rgba8888).unwrap();
    let other = PtxPayload::parse(&[0; 16], desc).unwrap();
    assert!(matches!(
        PtxEncoder::replace_astc_region(&other, 0, 0, patch, QUALITY),
        Err(PtxError::UnsupportedFormat(_))
    ));
}

#[test]
fn reads_only_the_blocks_needed_for_a_partial_edit() {
    let desc = PtxDescriptor::new(10, 5, PtxFormat::from(161)).unwrap();
    let original = [0; 32];
    let payload = PtxPayload::parse(&original, desc).unwrap();
    let patch = Rgba8Surface::new(&[176; 100], 5, 5, 20).unwrap();
    let edited = PtxEncoder::replace_astc_region(&payload, 5, 0, patch, QUALITY).unwrap();
    assert_eq!(&edited[..16], &original[..16]);
    let repaired = decode_astc_rgba8(&edited[16..], 5, 5, 5, 5).unwrap();
    assert!(repaired.pixels().all(|p| p.0 == [176; 4]));
    assert!(matches!(
        PtxEncoder::replace_astc_region(&payload, 3, 0, patch, QUALITY),
        Err(PtxError::Codec(_))
    ));
}

#[test]
fn large_offset_edits_match_independently_encoded_rows() {
    // 32 x 32 edited blocks exercise native row scheduling. The final row
    // and column are partial and the first row and column stay untouched.
    let (w, h) = (163, 164);
    let encode = |image: &RgbaImage| {
        encode_astc_rgba8(Rgba8Surface::from_image(image), 5, 5, QUALITY).unwrap()
    };
    let image = RgbaImage::from_fn(w, h, |x, y| {
        if x < 5 || y < 5 {
            return Rgba([0; 4]);
        }
        let blue = if x / 5 == y / 5 { x } else { 73 };
        Rgba([(x / 5) as u8, (y / 5) as u8, blue as u8, 255])
    });
    let mut expected = Vec::new();
    for y in (0..h).step_by(5) {
        let row = imageops::crop_imm(&image, 0, y, w, 5.min(h - y)).to_image();
        expected.extend(encode(&row));
    }
    assert_eq!(encode(&image), expected);

    let original = encode(&RgbaImage::new(w, h));
    let desc = PtxDescriptor::new(w, h, PtxFormat::from(161)).unwrap();
    let payload = PtxPayload::parse(&original, desc).unwrap();
    let patch = imageops::crop_imm(&image, 5, 5, w - 5, h - 5).to_image();
    let edited =
        PtxEncoder::replace_astc_region(&payload, 5, 5, Rgba8Surface::from_image(&patch), QUALITY)
            .unwrap();
    assert_eq!(edited, expected);
}
