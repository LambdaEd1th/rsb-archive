use rsb_archive::{
    RsbError, RsgCodec, RsgDirectory, RsgHeader, RsgPart, RsgProfile, RsgRecord, TextureEntryInfo,
    UnpackedFile, compress_rsg_zstd, compress_zlib, decompress_rsg_zstd, pack_rsg_with_profile,
    unpack_rsg, unpack_rsg_bytes, unpack_rsg_bytes_with_profile, unpack_rsg_with_profile,
};
use std::io::Cursor;

fn general() -> UnpackedFile {
    UnpackedFile {
        path: "DATA/SAMPLE.BIN".into(),
        data: compress_zlib(b"already compressed").unwrap(),
        texture: None,
    }
}

fn texture(size: usize) -> UnpackedFile {
    UnpackedFile {
        path: "IMAGES/A.PTX".into(),
        data: vec![0xa5; size],
        texture: Some(TextureEntryInfo {
            local_texture_index: 0,
            width: 16,
            height: 16,
        }),
    }
}

fn pack(files: &[UnpackedFile], profile: RsgProfile, flags: u32) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    pack_rsg_with_profile(&mut out, files, 4, flags, profile).unwrap();
    out.into_inner()
}

fn info(packet: &[u8], offset: u32) -> RsgRecord {
    let header = RsgHeader::from_packet(packet).unwrap();
    RsgRecord {
        name: "SAMPLE".into(),
        rsg_offset: offset,
        rsg_length: packet.len() as u32,
        pool_index: rsb_archive::PoolIndex(0),
        texture_count: u32::from(header.texture_decoded_size != 0),
        first_texture_index: 0,
        packet_descriptor: Some(header.descriptor()),
    }
}

#[test]
fn china_modes_keep_general_files_flat_and_choose_the_texture_codec() {
    for (flags, codec) in [(0, RsgCodec::Raw), (1, RsgCodec::Zlib), (2, RsgCodec::Zstd)] {
        let files = [general(), texture(2704)];
        let packet = pack(&files, RsgProfile::China, flags);
        let (header, dir) = RsgDirectory::from_packet(&packet).unwrap();
        let header = header.with_profile(RsgProfile::China).unwrap();
        let tex = header.section(RsgPart::Texture);
        assert_eq!(tex.codec, codec);
        // Even compressed textures occupy exactly one 4 KiB block here.
        assert_eq!((tex.stored_size, tex.size), (4096, 4096));
        assert_eq!(header.section(RsgPart::General).codec, RsgCodec::Raw);
        let unpacked = unpack_rsg_bytes_with_profile(&packet, RsgProfile::China).unwrap();
        let mut source = Cursor::new([&[0; 13][..], &packet].concat());
        for file in files {
            let entry = dir.find(&file.path).unwrap();
            let range = entry.direct_range(&header, packet.len()).unwrap();
            assert_eq!(range.is_some(), file.texture.is_none() || flags == 0);
            assert_eq!(
                entry
                    .read_file(&mut source, 13, packet.len(), &header)
                    .unwrap(),
                file.data
            );
            assert_eq!(
                unpacked.iter().find(|f| f.path == file.path).unwrap().data,
                file.data
            );
        }
        source.set_position(13);
        assert_eq!(unpack_rsg(&mut source).unwrap().len(), 2);
        assert_eq!(unpack_rsg_bytes(&packet).unwrap().len(), 2);
    }
}

#[test]
fn detects_the_bundle_once_including_equal_sized_frames_and_raw_only_siblings() {
    let raw = pack(&[general()], RsgProfile::China, 2);
    assert!(unpack_rsg_bytes(&raw).is_err());
    for size in [2704, 8192] {
        let tex = pack(&[texture(size)], RsgProfile::China, 2);
        let infos = [info(&raw, 0), info(&tex, raw.len() as u32)];
        let mut reader = Cursor::new([raw.as_slice(), &tex].concat());
        let end = reader.get_ref().len() as u64;
        reader.set_position(73);
        let profile = RsgProfile::detect(&mut reader, 4, &infos, end).unwrap();
        assert_eq!(reader.position(), 73);
        assert_eq!(profile, RsgProfile::China);
        assert_eq!(
            RsgProfile::metadata_hint(4, &infos),
            (size > 4096).then_some(profile)
        );
        reader.set_position(0);
        assert_eq!(
            unpack_rsg_with_profile(&mut reader, profile).unwrap()[0].data,
            general().data
        );
        assert_eq!(unpack_rsg_bytes(&tex).unwrap()[0].data, texture(size).data);
        assert!(RsgProfile::probes(3, &infos, end).is_empty());
        assert!(RsgProfile::probes(4, &infos, end - 1).is_empty());
        let probes = RsgProfile::probes(4, &infos, end);
        let span = probes[0].range();
        let bytes = &mut reader.get_mut()[span.start as usize..span.end as usize];
        assert!(probes[0].check(bytes).unwrap());
        *bytes.last_mut().unwrap() = 1;
        assert!(probes[0].check(bytes).is_err());
        assert!(RsgProfile::detect(&mut reader, 4, &infos, end).is_err());
        assert_eq!(reader.position(), raw.len() as u64);
        assert!(unpack_rsg_bytes(&reader.get_ref()[raw.len()..]).is_err());
    }
}

#[test]
fn standard_flag_two_and_damaged_zlib_do_not_turn_into_china_packets() {
    let mut packet = pack(&[general(), texture(2704)], RsgProfile::Standard, 2);
    let infos = [info(&packet, 0)];
    let profile =
        RsgProfile::detect(&mut Cursor::new(&packet), 4, &infos, packet.len() as u64).unwrap();
    assert_eq!(profile, RsgProfile::Standard);
    let header = RsgHeader::from_packet(&packet).unwrap();
    assert_eq!(header.section(RsgPart::Texture).codec, RsgCodec::Raw);
    assert_eq!(header.section(RsgPart::General).codec, RsgCodec::Zlib);
    assert_eq!(header.general_decoded_size, header.general_stored_size);
    packet[header.general_offset as usize] = 0;
    assert!(unpack_rsg_bytes(&packet).is_err());
}

#[test]
fn rejects_unsupported_china_headers_and_short_general_sections() {
    let mut out = Cursor::new(Vec::new());
    for (version, flags) in [(3, 2), (4, 3), (4, 4)] {
        assert!(pack_rsg_with_profile(&mut out, &[], version, flags, RsgProfile::China).is_err());
    }
    assert!(out.into_inner().is_empty());
    let packet = pack(&[general()], RsgProfile::China, 2);
    let mut header = RsgHeader::from_packet(&packet).unwrap();
    header.general_stored_size -= 1;
    assert!(header.with_profile(RsgProfile::China).is_err());
}

#[test]
fn checks_frame_boundaries_declared_lengths_and_padding() {
    // Independent libzstd 1.5.7 frame, without outer RSG padding.
    let frame = [
        0x28, 0xb5, 0x2f, 0xfd, 0x60, 0x00, 0x0f, 0x95, 0x00, 0x00, 0x58, 0x4c, 0x61, 0x77, 0x6e,
        0x46, 0x6f, 0x72, 0x67, 0x65, 0x2d, 0x61, 0x01, 0x00, 0xf2, 0xf7, 0x81, 0x17,
    ];
    let mut data = b"LawnForge-".to_vec();
    data.resize(4096, b'a');
    assert_eq!(decompress_rsg_zstd(&frame, 4096).unwrap(), data);
    assert!(compress_rsg_zstd(&[]).unwrap().is_empty());
    let mut encoded = compress_rsg_zstd(&data).unwrap();
    assert_eq!(encoded.len(), 4096);
    assert_eq!(decompress_rsg_zstd(&encoded, 4096).unwrap(), data);
    encoded[4095] = 1;
    for wrong in [
        &encoded[..],
        &frame[..25],
        &[frame, frame].concat(),
        &[&frame[..], &[0; 4096]].concat(),
        &[0; 4],
    ] {
        assert!(matches!(
            decompress_rsg_zstd(wrong, 4096),
            Err(RsbError::Zstd(_))
        ));
    }
    for size in [0, 4095, 4097, u32::MAX] {
        assert!(decompress_rsg_zstd(&frame, size).is_err());
    }
    // Independent Zstandard fixture with a 4 KiB window and no content size.
    let no_size = [
        0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x10, 0x95, 0x00, 0x00, 0x58, 0x4c, 0x61, 0x77, 0x6e, 0x46,
        0x6f, 0x72, 0x67, 0x65, 0x2d, 0x61, 0x01, 0x00, 0xf2, 0xf7, 0x81, 0x17,
    ];
    assert_eq!(decompress_rsg_zstd(&no_size, 4096).unwrap(), data);
    assert!(decompress_rsg_zstd(&no_size, 4095).is_err());
    let mut oversized_window = no_size;
    oversized_window[5] = 0x70; // 16 MiB window, well above the 8 MiB minimum limit.
    assert!(decompress_rsg_zstd(&oversized_window, 4096).is_err());
}

#[test]
fn larger_incompressible_textures_are_still_encoded_and_probed_with_a_bounded_read() {
    let mut file = texture(128 * 1024);
    let mut counter = 7u32;
    for byte in &mut file.data {
        counter = counter.wrapping_mul(1664525).wrapping_add(1013904223);
        *byte = (counter >> 24) as u8;
    }
    let raw = pack(std::slice::from_ref(&file), RsgProfile::China, 2);
    let (header, directory) = RsgDirectory::from_packet(&raw).unwrap();
    assert_eq!(header.profile, RsgProfile::China);
    let section = header.section(RsgPart::Texture);
    assert!(section.stored_size > section.size);
    let entry = &directory.entries()[0];
    assert!(entry.direct_range(&header, raw.len()).unwrap().is_none());
    let infos = [info(&raw, 0)];
    let probe = RsgProfile::probes(4, &infos, raw.len() as u64)[0];
    assert_eq!(probe.range().count(), 18);
    assert_eq!(
        RsgProfile::detect(&mut Cursor::new(&raw), 4, &infos, raw.len() as u64).unwrap(),
        RsgProfile::China
    );
    assert_eq!(unpack_rsg_bytes(&raw).unwrap()[0].data, file.data);
}

#[test]
fn unreadable_candidates_and_non_rton_manifests_do_not_mask_valid_packets() {
    let tex = pack(&[texture(512)], RsgProfile::China, 2);
    let mut broken = tex.clone();
    let start = RsgHeader::from_packet(&tex).unwrap().texture_offset as usize;
    broken[start] = 0;
    let mut infos = vec![info(&broken, 0), info(&tex, broken.len() as u32)];
    let data = [broken, tex].concat();
    let end = data.len() as u64;
    let mut reader = Cursor::new(data);
    assert_eq!(
        RsgProfile::detect(&mut reader, 4, &infos, end).unwrap(),
        RsgProfile::China
    );
    infos[1].packet_descriptor = Some(Default::default());
    assert_eq!(
        RsgProfile::detect(&mut reader, 4, &infos, end).unwrap(),
        RsgProfile::Standard
    );
    let compressed = pack(&[general()], RsgProfile::Standard, 2);
    let mut row = info(&compressed, 0);
    row.name = "__MANIFESTGROUP__".into();
    assert_eq!(
        RsgProfile::detect(
            &mut Cursor::new(&compressed),
            4,
            &[row],
            compressed.len() as u64
        )
        .unwrap(),
        RsgProfile::Standard
    );
}

#[test]
fn distinguishes_ambiguous_raw_general_data_from_a_verified_zlib_section() {
    for (profile, expected) in [
        (RsgProfile::China, None),
        (RsgProfile::Standard, Some(RsgProfile::Standard)),
    ] {
        let mut packet = pack(&[general()], profile, 2);
        let infos = [info(&packet, 0)];
        let len = packet.len() as u64;
        let mut cursor = Cursor::new(&packet);
        cursor.set_position(27);
        assert_eq!(
            RsgProfile::detect_known(&mut cursor, 4, &infos, len).unwrap(),
            expected
        );
        assert_eq!(cursor.position(), 27);
        assert_eq!(
            RsgProfile::detect(&mut cursor, 4, &infos, len).unwrap(),
            RsgProfile::Standard
        );
        let plan = RsgProfile::detection(4, &infos, len);
        assert_eq!(plan.fallback, None);
        let probe = plan.probes[0];
        let range = probe.range();
        assert_eq!(probe.profile(), RsgProfile::Standard);
        assert_eq!(
            probe
                .check(&packet[range.start as usize..range.end as usize])
                .unwrap(),
            expected.is_some()
        );
        packet[range.start as usize] = 0;
        assert_eq!(
            RsgProfile::detect_known(&mut Cursor::new(&packet), 4, &infos, len).unwrap(),
            None
        );
        assert!(unpack_rsg_bytes(&packet).is_err());
    }
    assert_eq!(
        RsgProfile::detection(3, &[], 0).fallback,
        Some(RsgProfile::Standard)
    );
}
