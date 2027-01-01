use rsb_archive::{
    RSG_FOURCC, RSG_MAGIC, RsbError, RsgHeader, TextureEntryInfo, UnpackedFile, pack_rsg,
    unpack_rsg,
};
use std::io::Cursor;

fn sample_files() -> Vec<UnpackedFile> {
    vec![
        UnpackedFile {
            path: "DATA/CONFIG.RTON".into(),
            data: b"RTON sample configuration".to_vec(),
            texture: None,
        },
        UnpackedFile {
            path: "DATA/LEVELS/INTRO.RTON".into(),
            data: (0_u8..=127).collect(),
            texture: None,
        },
        UnpackedFile {
            path: "IMAGES/EXAMPLE.PTX".into(),
            data: vec![0x5a; 257],
            texture: Some(TextureEntryInfo {
                local_texture_index: 7,
                width: 16,
                height: 32,
            }),
        },
    ]
}

#[test]
fn round_trips_every_compression_flag() {
    for flags in 0..=3 {
        let expected = sample_files();
        let mut packed = Cursor::new(Vec::new());
        pack_rsg(&mut packed, &expected, 4, flags).unwrap();
        assert_eq!(&packed.get_ref()[..4], b"pgsr");
        assert_eq!(RSG_FOURCC, *b"rsgp");
        assert_eq!(RSG_MAGIC, u32::from_be_bytes(RSG_FOURCC));
        assert_eq!(RSG_MAGIC.to_le_bytes(), *b"pgsr");

        packed.set_position(0);
        let actual = unpack_rsg(&mut packed).unwrap();
        assert_eq!(actual.len(), expected.len(), "flags={flags}");

        for expected_file in expected {
            let actual_file = actual
                .iter()
                .find(|file| file.path == expected_file.path)
                .unwrap_or_else(|| panic!("missing {} with flags={flags}", expected_file.path));
            assert_eq!(actual_file.data, expected_file.data, "flags={flags}");
            assert_eq!(
                actual_file.texture.is_some(),
                expected_file.texture.is_some(),
                "flags={flags}"
            );
            assert_eq!(
                actual_file.texture.as_ref().map(|info| (
                    info.local_texture_index,
                    info.width,
                    info.height
                )),
                expected_file.texture.as_ref().map(|info| (
                    info.local_texture_index,
                    info.width,
                    info.height
                )),
                "flags={flags}"
            );
        }
    }
}

#[test]
fn reads_the_public_fixed_packet_header() {
    let mut packed = Cursor::new(Vec::new());
    pack_rsg(&mut packed, &sample_files(), 4, 3).unwrap();
    packed.set_position(0);

    let header = RsgHeader::read_from(&mut packed).unwrap();
    assert_eq!(header.magic, RSG_MAGIC);
    assert_eq!(header.version, 4);
    assert_eq!(header.flags, 3);
    assert_eq!(header.information_size, header.general_offset);
    assert!(header.directory_size > 0);
    assert_eq!(header.directory_offset, 92);
    assert!(header.general_decoded_size > 0);
    assert!(header.texture_decoded_size > 0);
}

#[test]
fn rejects_invalid_compression_flags() {
    let mut packed = Cursor::new(Vec::new());
    let error = pack_rsg(&mut packed, &sample_files(), 4, 4).unwrap_err();
    assert!(matches!(error, RsbError::InvalidCompression(4)));
}

#[test]
fn directory_kind_is_determined_by_texture_metadata_not_the_extension() {
    let mut files = sample_files();
    files[0].path = "IMAGES/GENERAL.PTX".into();
    files[2].path = "IMAGES/TEXTURE.DAT".into();
    let mut packed = Cursor::new(Vec::new());
    pack_rsg(&mut packed, &files, 4, 0).unwrap();
    packed.set_position(0);
    let result = unpack_rsg(&mut packed).unwrap();
    assert!(
        result
            .iter()
            .find(|f| f.path.ends_with(".PTX"))
            .unwrap()
            .texture
            .is_none()
    );
    assert_eq!(
        result
            .iter()
            .find(|f| f.path.ends_with(".DAT"))
            .unwrap()
            .texture,
        files[2].texture
    );
}

#[test]
fn preserves_raw_data_starting_with_a_zlib_header_in_either_section() {
    let mut files = sample_files();
    files[0].data = rsb_archive::compress_zlib(b"hello").unwrap();
    files[2].data[..2].copy_from_slice(&[0x78, 0x9c]);
    for flags in 0..=3 {
        let mut packet = Cursor::new(Vec::new());
        pack_rsg(&mut packet, &files, 4, flags).unwrap();
        packet.set_position(0);
        let roundtrip = unpack_rsg(&mut packet).unwrap();
        for item in &files {
            assert_eq!(
                roundtrip.iter().find(|x| x.path == item.path).unwrap().data,
                item.data
            );
        }
    }
}

#[test]
fn refuses_lossy_dictionary_names_and_round_trips_prefix_paths() {
    let mut files = sample_files();
    for path in ["测试.txt", "測試.txt", "ONE\0TWO"] {
        files[0].path = path.into();
        assert!(pack_rsg(&mut Cursor::new(Vec::new()), &files, 4, 3).is_err());
    }
    let mut packed = Cursor::new(Vec::new());
    let paths = [
        "a", "aB", "aBC", "aBcD", "abX", "ac", "b", "bC", "bD", "é/Name", "é/Other",
    ];
    let files: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| UnpackedFile {
            path: p.to_string(),
            data: vec![i as u8],
            texture: None,
        })
        .collect();
    pack_rsg(&mut packed, &files, 3, 0).unwrap();
    packed.set_position(0);
    let result = unpack_rsg(&mut packed).unwrap();
    for file in result {
        assert_eq!(paths[usize::from(file.data[0])], file.path);
    }
}

#[test]
fn selected_reads_match_complete_packets_at_nonzero_offsets() {
    use rsb_archive::{RsgDirectory, unpack_rsg_bytes};
    let files = sample_files();
    for version in [3, 4] {
        for flags in 0..=3 {
            let mut stream = Cursor::new(vec![0xab; 17]);
            stream.set_position(17);
            pack_rsg(&mut stream, &files, version, flags).unwrap();
            let bytes = &stream.get_ref()[17..];
            let size = bytes.len();
            let (header, directory) = RsgDirectory::from_packet(bytes).unwrap();
            assert_eq!(header.general_offset % 4096, 0);
            assert_eq!(header.texture_offset % 4096, 0);
            let full = unpack_rsg_bytes(bytes).unwrap();
            assert_eq!(full.len(), files.len());
            for file in &full {
                let alternate = file.path.to_ascii_lowercase().replace('/', "\\");
                let entry = directory.find(&alternate).unwrap();
                let compressed = flags & if file.texture.is_some() { 1 } else { 2 } != 0;
                assert_eq!(
                    entry.direct_range(&header, size).unwrap().is_none(),
                    compressed
                );
                assert_eq!(
                    entry.read_file(&mut stream, 17, size, &header).unwrap(),
                    file.data
                );
                assert!(entry.read_file(&mut stream, 17, 80, &header).is_err());
            }
        }
    }
}

#[test]
fn directory_rejects_ambiguous_names_and_invalid_spans() {
    use rsb_archive::RsgDirectory;
    let mut files = sample_files();
    files[1].path = "data\\Config.rton".into();
    let mut output = Cursor::new(Vec::new());
    pack_rsg(&mut output, &files, 4, 3).unwrap();
    let bytes = output.into_inner();
    let (mut header, directory) = RsgDirectory::from_packet(&bytes).unwrap();
    assert_eq!(directory.entries().len(), 3);
    assert!(directory.find("data/config.rton").is_err());
    assert!(directory.find("absent").is_err());
    let table = &bytes[header.directory_range(bytes.len()).unwrap()];
    assert!(RsgDirectory::parse(&header, &table[..table.len() - 1]).is_err());
    header.general_decoded_size = 0;
    assert!(RsgDirectory::parse(&header, table).is_err());
    header.directory_offset = u32::MAX;
    assert!(header.directory_range(bytes.len()).is_err());
}

#[test]
fn legacy_short_sections_require_exact_inflation() {
    let mut files = sample_files();
    files[0].data = vec![1; 16384];
    let mut output = Cursor::new(Vec::new());
    pack_rsg(&mut output, &files, 4, 2).unwrap();
    let mut bytes = output.into_inner();
    bytes[16..20].copy_from_slice(&0u32.to_le_bytes());
    let restored = rsb_archive::unpack_rsg_bytes(&bytes).unwrap();
    assert_eq!(restored[0].data, files[0].data);
    let header = RsgHeader::read_from(&mut bytes.as_slice()).unwrap();
    bytes[header.general_offset as usize] = 0;
    assert!(rsb_archive::unpack_rsg_bytes(&bytes).is_err());
}

#[test]
fn physical_order_survives_reopening_and_replacing_a_texture() {
    use rsb_archive::{
        RsgDirectory, RsgPart, RsgProfile, pack_rsg_with_profile, unpack_rsg_bytes_with_profile,
    };
    let mut files = sample_files();
    files.swap(0, 1); // the ordinary file that sorts last was stored first
    files[2].texture.as_mut().unwrap().local_texture_index = 0;
    let mut new = files[2].clone();
    new.path = "000.PTX".into();
    new.data = vec![0x33; 5121];
    new.texture.as_mut().unwrap().local_texture_index = 1;
    files.insert(0, new);
    for (profile, flags) in [
        (RsgProfile::Standard, 0),
        (RsgProfile::Standard, 3),
        (RsgProfile::China, 2),
    ] {
        let pack = |files: &[UnpackedFile]| {
            let mut out = Cursor::new(Vec::new());
            pack_rsg_with_profile(&mut out, files, 4, flags, profile).unwrap();
            out.into_inner()
        };
        let packet = pack(&files);
        let (header, dir) = RsgDirectory::from_packet(&packet).unwrap();
        assert_eq!(dir.entries()[0].path, "000.PTX");
        let header = header.with_profile(profile).unwrap();
        let tex = header
            .section(RsgPart::Texture)
            .from_packet(&packet)
            .unwrap();
        assert_eq!(&tex[..257], files[3].data);
        assert_eq!(&tex[4096..4096 + 5121], files[0].data);
        assert_eq!(dir.find("000.PTX").unwrap().offset, 4096);
        assert_eq!(dir.find("DATA/LEVELS/INTRO.RTON").unwrap().offset, 0);
        let reopened = unpack_rsg_bytes_with_profile(&packet, profile).unwrap();
        assert_eq!(reopened[0].path, files[1].path);
        assert_eq!(pack(&reopened), packet);
    }
}

#[test]
fn empty_zlib_general_has_one_aligned_frame_and_texture_stays_empty() {
    use rsb_archive::{RsgPart, RsgProfile, compress_rsg_zlib, pack_rsg_with_profile};
    for (profile, flags, expected) in [
        (RsgProfile::Standard, 0, 0),
        (RsgProfile::Standard, 1, 0),
        (RsgProfile::Standard, 2, 4096),
        (RsgProfile::Standard, 3, 4096),
        (RsgProfile::China, 2, 0),
    ] {
        let mut writer = Cursor::new(Vec::new());
        pack_rsg_with_profile(&mut writer, &[], 4, flags, profile).unwrap();
        let bytes = writer.into_inner();
        let h = RsgHeader::from_packet(&bytes)
            .unwrap()
            .with_profile(profile)
            .unwrap();
        assert_eq!(
            (
                h.general_decoded_size,
                h.general_stored_size,
                h.texture_stored_size
            ),
            (0, expected, 0)
        );
        assert_eq!(h.texture_offset, h.general_offset + expected);
        let range = h
            .section(RsgPart::General)
            .stored_range(bytes.len())
            .unwrap();
        assert_eq!(range.len(), expected as usize);
        if expected != 0 {
            assert_eq!(&bytes[range], compress_rsg_zlib(&[]).unwrap());
        }
    }
}

#[test]
fn repeated_texture_id_is_rejected_before_emitting_any_bytes() {
    let mut files = sample_files();
    let mut tex = files[2].clone();
    tex.path = "another.ptx".into();
    files.push(tex);
    let mut out = Cursor::new(Vec::new());
    assert!(pack_rsg(&mut out, &files, 4, 3).is_err());
    assert!(out.into_inner().is_empty());
}
