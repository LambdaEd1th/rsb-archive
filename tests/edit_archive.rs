use rsb_archive::{
    AutoPoolInfo, RSB_MAGIC, RSG_MAGIC, ResourceIndexEntry, Rsb, RsbArchiveEdit, RsbHeader,
    RsbPtxInfo, RsbWriter, RsgPacketAddition, RsgPacketEdit, RsgPacketGroup, RsgRecord,
    TextureEntryInfo, UnpackedFile, pack_rsg, rebuild_rsb, unpack_rsg,
};
use std::io::{Cursor, Seek, SeekFrom, Write};

const PACKET_OFFSET: u32 = 0x1000;

fn pad_to(bytes: &mut Vec<u8>, length: usize) {
    bytes.resize(length, 0);
}

fn sample_file(path: &str, data: &[u8]) -> UnpackedFile {
    UnpackedFile {
        path: path.into(),
        data: data.into(),
        texture: None,
    }
}

fn sample_texture(path: &str, id: u32, width: u32, height: u32) -> UnpackedFile {
    UnpackedFile {
        path: path.into(),
        data: vec![0; usize::try_from(width * height * 4).unwrap()],
        texture: Some(TextureEntryInfo {
            local_texture_index: id,
            width,
            height,
        }),
    }
}

fn sample_archive() -> Vec<u8> {
    sample_archive_with_paths("DATA/OLD.RTON", "DATA/REMOVE.TXT")
}

fn sample_archive_with_paths(old: &str, remove: &str) -> Vec<u8> {
    let files = vec![sample_file(old, b"old"), sample_file(remove, b"remove")];
    let mut packet = Cursor::new(Vec::new());
    pack_rsg(&mut packet, &files, 4, 3).unwrap();
    let mut packet = packet.into_inner();
    let packet_head = rsb_archive::RsgHeader::from_packet(&packet)
        .unwrap()
        .descriptor();
    let packet_length = packet.len().next_multiple_of(0x1000);
    pad_to(&mut packet, packet_length);

    let header = RsbHeader {
        magic: RSB_MAGIC,
        version: 4,
        information_section_size: PACKET_OFFSET,
        resource_path_section_size: 0,
        resource_path_section_offset: 0x100,
        packet_name_index_size: 0,
        packet_name_index_offset: 0x200,
        packet_count: 1,
        packet_table_offset: 0x300,
        packet_record_stride: 204,
        composite_count: 0,
        composite_table_offset: 0,
        composite_record_stride: 1156,
        composite_name_index_size: 0,
        composite_name_index_offset: 0,
        pool_count: 1,
        pool_table_offset: 0x500,
        pool_record_stride: 152,
        texture_count: 0,
        texture_table_offset: 0x600,
        texture_record_stride: 16,
        manifest_groups_offset: 0,
        manifest_resources_offset: 0,
        manifest_strings_offset: 0,
        information_without_manifest_section_size: PACKET_OFFSET,
    };
    let info = RsgRecord {
        name: "Sample_Common".into(),
        rsg_offset: PACKET_OFFSET,
        rsg_length: packet_length as u32,
        pool_index: rsb_archive::PoolIndex(0),
        texture_count: 0,
        first_texture_index: 0,
        packet_descriptor: Some(packet_head),
    };

    let mut output = Cursor::new(vec![0; PACKET_OFFSET as usize]);
    output.seek(SeekFrom::Start(0x100)).unwrap();
    let (directory_offset, directory_size) = RsbWriter::new(&mut output)
        .write_resource_index(&[
            ResourceIndexEntry {
                path: old.into(),
                packet_index: rsb_archive::PacketIndex(0),
            },
            ResourceIndexEntry {
                path: remove.into(),
                packet_index: rsb_archive::PacketIndex(0),
            },
        ])
        .unwrap();
    output.seek(SeekFrom::Start(0x200)).unwrap();
    let (rsg_list_offset, packet_name_index_size) = RsbWriter::new(&mut output)
        .write_name_index(&[(info.name.clone(), rsb_archive::PacketIndex(0))])
        .unwrap();
    output.seek(SeekFrom::Start(0x300)).unwrap();
    RsbWriter::new(&mut output)
        .write_rsg_info(std::slice::from_ref(&info))
        .unwrap();
    output.seek(SeekFrom::Start(0x500)).unwrap();
    RsbWriter::new(&mut output)
        .write_autopool_info(&[AutoPoolInfo {
            name: "Sample_Common_AutoPool".into(),
            general_slot_bytes: 0x1000,
            texture_slot_bytes: 0,
            slot_count: 1,
            extra_words: [0; 3],
        }])
        .unwrap();

    let mut header = header;
    header.resource_path_section_offset = directory_offset;
    header.resource_path_section_size = directory_size;
    header.packet_name_index_offset = rsg_list_offset;
    header.packet_name_index_size = packet_name_index_size;
    output.seek(SeekFrom::Start(0)).unwrap();
    RsbWriter::new(&mut output).write_header(&header).unwrap();
    output
        .seek(SeekFrom::Start(u64::from(PACKET_OFFSET)))
        .unwrap();
    output.write_all(&packet).unwrap();
    output.into_inner()
}

#[test]
fn rebuilds_packet_contents_and_archive_indexes() {
    let source = sample_archive();
    let replacement = RsgPacketEdit {
        packet_index: 0,
        original_paths: vec!["DATA/OLD.RTON".into(), "DATA/REMOVE.TXT".into()],
        name: "Sample_Renamed".into(),
        version: 4,
        compression_flags: 2,
        files: vec![
            sample_file("DATA/RENAMED.RTON", b"new contents"),
            sample_file("DATA/ADDED.BIN", &[1, 2, 3, 4]),
        ],
    };
    let rebuilt = rebuild_rsb(
        &source,
        &RsbArchiveEdit {
            packets: vec![replacement],
            ptx_infos: None,
            ..Default::default()
        },
    )
    .unwrap();

    let mut archive = Rsb::open(Cursor::new(&rebuilt)).unwrap();
    assert_eq!(archive.header.magic, RSB_MAGIC);
    assert!(archive.header.information_section_size > PACKET_OFFSET);
    assert_eq!(
        archive.header.information_without_manifest_section_size,
        archive.header.information_section_size
    );

    let dictionary = archive.read_resource_index().unwrap();
    let paths = dictionary
        .iter()
        .map(|entry| entry.path.as_str())
        .collect::<Vec<_>>();
    assert!(paths.contains(&"DATA/RENAMED.RTON"));
    assert!(paths.contains(&"DATA/ADDED.BIN"));
    assert!(!paths.contains(&"DATA/OLD.RTON"));
    assert!(!paths.contains(&"DATA/REMOVE.TXT"));

    let info = archive.read_rsg_info().unwrap().remove(0);
    assert_eq!(info.name, "Sample_Renamed");
    assert_eq!(
        archive.read_autopool_info().unwrap().remove(0).name,
        "Sample_Renamed_AutoPool"
    );
    assert_eq!(info.rsg_offset, archive.header.information_section_size);
    assert_eq!(info.rsg_offset % 0x1000, 0);
    assert_eq!(info.rsg_length % 0x1000, 0);
    let raw = archive.extract_packet(&info).unwrap();
    assert_eq!(&raw[..4], RSG_MAGIC.to_le_bytes().as_slice());

    let mut raw_cursor = Cursor::new(raw);
    let files = unpack_rsg(&mut raw_cursor).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(
        files
            .iter()
            .find(|file| file.path == "DATA/RENAMED.RTON")
            .unwrap()
            .data,
        b"new contents"
    );
    assert_eq!(
        files
            .iter()
            .find(|file| file.path == "DATA/ADDED.BIN")
            .unwrap()
            .data,
        [1, 2, 3, 4]
    );
}

#[test]
fn adds_and_removes_general_rsg_packets_and_reindexes_tables() {
    let source = sample_archive();
    let rebuilt = rebuild_rsb(
        &source,
        &RsbArchiveEdit {
            added_packets: vec![RsgPacketAddition {
                name: "Added_Common".into(),
                version: 4,
                compression_flags: 2,
                files: vec![sample_file("DATA/ADDED.RTON", b"added packet")],
                group: Some(RsgPacketGroup {
                    name: "Added_Common".into(),
                    is_composite: false,
                    resolution_filter: 0,
                    secondary_filter_raw: [0; 4],
                    extra_word: 0,
                }),
            }],
            removed_packets: vec![0],
            ..Default::default()
        },
    )
    .unwrap();

    let mut archive = Rsb::open(Cursor::new(&rebuilt)).unwrap();
    assert_eq!(archive.header.packet_count, 1);
    assert_eq!(archive.header.pool_count, 1);
    assert_eq!(archive.header.composite_count, 1);
    let dictionary = archive.read_resource_index().unwrap();
    assert_eq!(dictionary.len(), 1);
    assert_eq!(dictionary[0].path, "DATA/ADDED.RTON");
    assert_eq!(dictionary[0].packet_index.0, 0);

    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].name, "Added_Common");
    assert_eq!(infos[0].pool_index.0, 0);
    assert_eq!(infos[0].texture_count, 0);
    let files = unpack_rsg(&mut Cursor::new(archive.extract_packet(&infos[0]).unwrap())).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "DATA/ADDED.RTON");
    assert_eq!(files[0].data, b"added packet");

    let groups = archive.read_composite_info().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].name, "Added_Common");
    assert!(!groups[0].is_composite);
    assert_eq!(groups[0].members[0].packet_index.0, 0);
}

#[test]
fn adds_an_empty_general_rsg_packet() {
    let source = sample_archive();
    let rebuilt = rebuild_rsb(
        &source,
        &RsbArchiveEdit {
            added_packets: vec![RsgPacketAddition {
                name: "Empty_Common".into(),
                version: 4,
                compression_flags: 2,
                files: Vec::new(),
                group: Some(RsgPacketGroup {
                    name: "Empty_Common".into(),
                    is_composite: false,
                    resolution_filter: 0,
                    secondary_filter_raw: [0; 4],
                    extra_word: 0,
                }),
            }],
            ..Default::default()
        },
    )
    .unwrap();

    let mut archive = Rsb::open(Cursor::new(&rebuilt)).unwrap();
    assert_eq!(archive.header.packet_count, 2);
    assert_eq!(archive.header.pool_count, 2);
    assert_eq!(archive.header.composite_count, 1);
    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(infos[1].name, "Empty_Common");
    assert_eq!(infos[1].texture_count, 0);
    let files = unpack_rsg(&mut Cursor::new(archive.extract_packet(&infos[1]).unwrap())).unwrap();
    assert!(files.is_empty());
}

#[test]
fn adds_a_new_rsg_packet_with_a_texture() {
    let source = sample_archive();
    let rebuilt = rebuild_rsb(
        &source,
        &RsbArchiveEdit {
            added_packets: vec![RsgPacketAddition {
                name: "Added_Texture".into(),
                version: 4,
                compression_flags: 1,
                files: vec![sample_texture("ATLASES/ADDED.PTX", 0, 2, 2)],
                group: Some(RsgPacketGroup {
                    name: "Added_Texture".into(),
                    is_composite: false,
                    resolution_filter: 0,
                    secondary_filter_raw: [0; 4],
                    extra_word: 0,
                }),
            }],
            ptx_infos: Some(vec![RsbPtxInfo {
                global_texture_index: 0,
                width: 2,
                height: 2,
                pitch: 8,
                format: 0,
                extra_word_10: None,
                extra_word_14: None,
            }]),
            ..Default::default()
        },
    )
    .unwrap();

    let mut archive = Rsb::open(Cursor::new(&rebuilt)).unwrap();
    assert_eq!(archive.header.packet_count, 2);
    assert_eq!(archive.header.texture_count, 1);
    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(infos[1].name, "Added_Texture");
    assert_eq!(infos[1].texture_count, 1);
    assert_eq!(infos[1].first_texture_index, 0);
    let files = unpack_rsg(&mut Cursor::new(archive.extract_packet(&infos[1]).unwrap())).unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].texture.is_some());
    assert_eq!(files[0].texture.as_ref().unwrap().local_texture_index, 0);
}

#[test]
fn adds_and_deletes_textures_and_resizes_the_global_table() {
    let source = sample_archive();
    let added_files = vec![
        sample_file("DATA/OLD.RTON", b"old"),
        sample_file("DATA/REMOVE.TXT", b"remove"),
        sample_texture("ATLASES/NEW_TEXTURE.PTX", 0, 2, 2),
    ];
    let rebuilt = rebuild_rsb(
        &source,
        &RsbArchiveEdit {
            packets: vec![RsgPacketEdit {
                packet_index: 0,
                original_paths: vec!["DATA/OLD.RTON".into(), "DATA/REMOVE.TXT".into()],
                name: "Sample_Common".into(),
                version: 4,
                compression_flags: 3,
                files: added_files.clone(),
            }],
            ptx_infos: Some(vec![RsbPtxInfo {
                global_texture_index: 0,
                width: 2,
                height: 2,
                pitch: 8,
                format: 0,
                extra_word_10: None,
                extra_word_14: None,
            }]),
            ..Default::default()
        },
    )
    .unwrap();

    let mut archive = Rsb::open(Cursor::new(&rebuilt)).unwrap();
    assert_eq!(archive.header.texture_count, 1);
    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(infos[0].texture_count, 1);
    assert_eq!(infos[0].first_texture_index, 0);
    let ptx_infos = archive.read_ptx_info().unwrap();
    assert_eq!(ptx_infos.len(), 1);
    assert_eq!((ptx_infos[0].width, ptx_infos[0].height), (2, 2));
    let files = unpack_rsg(&mut Cursor::new(archive.extract_packet(&infos[0]).unwrap())).unwrap();
    let texture = files
        .iter()
        .find(|file| file.path == "ATLASES/NEW_TEXTURE.PTX")
        .unwrap();
    assert!(texture.texture.is_some());
    assert_eq!(texture.texture.as_ref().unwrap().local_texture_index, 0);

    let without_texture = files
        .iter()
        .filter(|file| file.texture.is_none())
        .cloned()
        .collect::<Vec<_>>();
    let rebuilt_again = rebuild_rsb(
        &rebuilt,
        &RsbArchiveEdit {
            packets: vec![RsgPacketEdit {
                packet_index: 0,
                original_paths: files.iter().map(|file| file.path.clone()).collect(),
                name: "Sample_Common".into(),
                version: 4,
                compression_flags: 3,
                files: without_texture,
            }],
            ptx_infos: Some(Vec::new()),
            ..Default::default()
        },
    )
    .unwrap();

    let mut reopened = Rsb::open(Cursor::new(&rebuilt_again)).unwrap();
    assert_eq!(reopened.header.texture_count, 0);
    let infos = reopened.read_rsg_info().unwrap();
    assert_eq!(infos[0].texture_count, 0);
    assert_eq!(infos[0].first_texture_index, 0);
    assert!(reopened.read_ptx_info().unwrap().is_empty());
    assert!(
        unpack_rsg(&mut Cursor::new(
            reopened.extract_packet(&infos[0]).unwrap()
        ))
        .unwrap()
        .iter()
        .all(|file| file.texture.is_none())
    );
}

#[test]
fn removes_texture_rsg_packets_and_reindexes_global_metadata() {
    let source = sample_archive();
    let textured = rebuild_rsb(
        &source,
        &RsbArchiveEdit {
            added_packets: vec![
                RsgPacketAddition {
                    name: "Texture_A".into(),
                    version: 4,
                    compression_flags: 1,
                    files: vec![sample_texture("ATLASES/A.PTX", 0, 2, 2)],
                    group: Some(RsgPacketGroup {
                        name: "Texture_A".into(),
                        is_composite: false,
                        resolution_filter: 0,
                        secondary_filter_raw: [0; 4],
                        extra_word: 0,
                    }),
                },
                RsgPacketAddition {
                    name: "Texture_B".into(),
                    version: 4,
                    compression_flags: 1,
                    files: vec![sample_texture("ATLASES/B.PTX", 0, 4, 4)],
                    group: Some(RsgPacketGroup {
                        name: "Texture_B".into(),
                        is_composite: false,
                        resolution_filter: 0,
                        secondary_filter_raw: [0; 4],
                        extra_word: 0,
                    }),
                },
            ],
            ptx_infos: Some(vec![
                RsbPtxInfo {
                    global_texture_index: 0,
                    width: 2,
                    height: 2,
                    pitch: 8,
                    format: 0,
                    extra_word_10: None,
                    extra_word_14: None,
                },
                RsbPtxInfo {
                    global_texture_index: 1,
                    width: 4,
                    height: 4,
                    pitch: 16,
                    format: 0,
                    extra_word_10: None,
                    extra_word_14: None,
                },
            ]),
            ..Default::default()
        },
    )
    .unwrap();

    let rebuilt = rebuild_rsb(
        &textured,
        &RsbArchiveEdit {
            removed_packets: vec![1],
            ..Default::default()
        },
    )
    .unwrap();

    let mut archive = Rsb::open(Cursor::new(&rebuilt)).unwrap();
    assert_eq!(archive.header.packet_count, 2);
    assert_eq!(archive.header.texture_count, 1);

    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(
        infos
            .iter()
            .map(|info| info.name.as_str())
            .collect::<Vec<_>>(),
        ["Sample_Common", "Texture_B"]
    );
    assert_eq!(infos[1].texture_count, 1);
    assert_eq!(infos[1].first_texture_index, 0);

    let ptx_infos = archive.read_ptx_info().unwrap();
    assert_eq!(ptx_infos.len(), 1);
    assert_eq!(ptx_infos[0].global_texture_index, 0);
    assert_eq!((ptx_infos[0].width, ptx_infos[0].height), (4, 4));

    let dictionary = archive.read_resource_index().unwrap();
    assert!(!dictionary.iter().any(|entry| entry.path == "ATLASES/A.PTX"));
    assert!(
        dictionary
            .iter()
            .any(|entry| entry.path == "ATLASES/B.PTX" && entry.packet_index.0 == 1)
    );

    let groups = archive.read_composite_info().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].name, "Texture_B");
    assert_eq!(groups[0].members[0].packet_index.0, 1);
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn check_sizes(bytes: &[u8]) {
    let mut archive = Rsb::open(Cursor::new(bytes)).unwrap();
    let records = archive.read_rsg_info().unwrap();
    let header = &archive.header;
    for (i, info) in records.iter().enumerate() {
        let packet = info.rsg_offset as usize;
        let record = header.packet_table_offset as usize + i * 204;
        let pool = header.pool_table_offset as usize + info.pool_index.as_usize() * 152;
        assert_eq!(word(bytes, record + 160), word(bytes, packet + 32));
        assert_eq!(word(bytes, record + 172), word(bytes, packet + 48));
        assert_eq!(
            word(bytes, pool + 128),
            word(bytes, packet + 24) + word(bytes, packet + 32)
        );
        assert_eq!(word(bytes, pool + 132), word(bytes, packet + 48));
    }
}

fn replace_sample(files: Vec<UnpackedFile>) -> RsbArchiveEdit {
    RsbArchiveEdit {
        packets: vec![RsgPacketEdit {
            packet_index: 0,
            original_paths: vec!["DATA/OLD.RTON".into(), "DATA/REMOVE.TXT".into()],
            name: "Sample_Common".into(),
            version: 4,
            compression_flags: 3,
            files,
        }],
        ..Default::default()
    }
}

#[test]
fn keeps_mirrored_sizes_and_unknown_record_bytes_after_edits() {
    let mut source = sample_archive();
    source[0x300 + 188] = 73;
    source[0x500 + 136] = 7;
    let edit = replace_sample(vec![sample_file("DATA/OLD.RTON", &vec![1; 5000])]);
    let simple = rebuild_rsb(&source, &edit).unwrap();
    check_sizes(&simple);
    let mut structural = edit.clone();
    structural.added_packets.push(RsgPacketAddition {
        name: "Atlas".into(),
        version: 4,
        compression_flags: 3,
        files: vec![sample_texture("DATA/ATLAS.PTX", 0, 4, 4)],
        group: None,
    });
    structural.ptx_infos = Some(vec![RsbPtxInfo {
        width: 4,
        height: 4,
        pitch: 16,
        ..Default::default()
    }]);
    let rebuilt = rebuild_rsb(&source, &structural).unwrap();
    check_sizes(&rebuilt);
    let h = Rsb::open(Cursor::new(&rebuilt)).unwrap().header;
    assert_eq!(rebuilt[h.packet_table_offset as usize + 188], 73);
    assert_eq!(rebuilt[h.pool_table_offset as usize + 136], 7);
    assert_eq!(word(&rebuilt, h.pool_table_offset as usize + 152 + 136), 1);
    let edit = RsbArchiveEdit {
        packets: vec![RsgPacketEdit {
            packet_index: 1,
            original_paths: vec!["DATA/ATLAS.PTX".into()],
            name: "Atlas".into(),
            version: 4,
            compression_flags: 1,
            files: vec![sample_texture("DATA/ATLAS.PTX", 0, 64, 64)],
        }],
        ptx_infos: Some(vec![RsbPtxInfo {
            width: 64,
            height: 64,
            pitch: 256,
            ..Default::default()
        }]),
        ..Default::default()
    };
    check_sizes(&rebuild_rsb(&rebuilt, &edit).unwrap());
}

#[test]
fn equal_length_replacements_reuse_dictionaries_and_preserve_unknown_fields() {
    let mut bytes = sample_archive();
    bytes[8..12].copy_from_slice(b"head");
    bytes[24..32].copy_from_slice(b"preserve");
    let before = bytes.clone();
    for n in 0..5 {
        let edit = replace_sample(vec![
            sample_file(r"DATA\OLD.RTON", &[n; 3]),
            sample_file("DATA/REMOVE.TXT", b"remove"),
        ]);
        bytes = rebuild_rsb(&bytes, &edit).unwrap();
        assert_eq!(word(&bytes, 12), PACKET_OFFSET);
        assert_eq!(&bytes[8..12], b"head");
        assert_eq!(&bytes[24..32], b"preserve");
        assert_eq!(bytes[0x100..0x300], before[0x100..0x300]);
    }
}

#[test]
fn rename_plan_references_original_bytes_and_validates_derived_names() {
    use rsb_archive::{RsbPacketSource, RsbPlanEdit, RsbSavePlan, RsgPlanEdit};
    let bytes = sample_archive();
    let rename = |name: &str| {
        RsbSavePlan::build(
            bytes[..4096].to_vec(),
            bytes.len() as u64,
            &RsbPlanEdit {
                packets: vec![RsgPlanEdit {
                    packet_index: 0,
                    name: name.into(),
                    original_paths: vec![],
                    payload: None,
                }],
                ..Default::default()
            },
        )
    };
    assert!(rename(&"x".repeat(119)).is_err());
    assert!(rename("测试").is_err());
    let plan = rename(&"x".repeat(118)).unwrap();
    assert!(matches!(
        plan.packets[0],
        RsbPacketSource::Original { offset: 4096, .. }
    ));
    let mut output = Vec::new();
    plan.write_to(&mut Cursor::new(&bytes), &[] as &[&[u8]], &mut output)
        .unwrap();
    assert_eq!(&output[plan.metadata.len()..], &bytes[4096..]);
    assert!(
        plan.write_to(
            &mut Cursor::new(&bytes[..4120]),
            &[] as &[&[u8]],
            &mut Vec::new()
        )
        .is_err()
    );
}

#[test]
fn replacing_a_packet_cannot_claim_another_packets_name_or_path() {
    let original = sample_archive();
    let bytes = rebuild_rsb(
        &original,
        &RsbArchiveEdit {
            added_packets: vec![RsgPacketAddition {
                name: "other".into(),
                version: 4,
                compression_flags: 2,
                group: None,
                files: vec![sample_file("DATA/OTHER", b"data")],
            }],
            ..Default::default()
        },
    )
    .unwrap();
    let mut edit = replace_sample(vec![sample_file("PATH", b"value")]);
    edit.packets[0].name = "OtHer".into();
    assert!(rebuild_rsb(&bytes, &edit).is_err());
    edit.packets[0].name = "First".into();
    edit.packets[0].files[0].path = r"data\other".into();
    edit.packets[0].original_paths.push("data/other".into());
    assert!(rebuild_rsb(&bytes, &edit).is_err());
}

#[test]
fn moving_a_dictionary_keeps_the_embedded_manifest_offsets_relative_to_the_new_boundary() {
    let mut bytes = sample_archive();
    let mut h = Rsb::open(Cursor::new(&bytes)).unwrap().header;
    h.manifest_groups_offset = 0x800;
    h.manifest_resources_offset = 0x810;
    h.manifest_strings_offset = 0x820;
    h.information_without_manifest_section_size = 0x800;
    bytes[0x800..0x810].copy_from_slice(&[1; 16]);
    bytes[0x820..0x830].copy_from_slice(&[3; 16]);
    RsbWriter::new(Cursor::new(&mut bytes))
        .write_header(&h)
        .unwrap();
    let output = rebuild_rsb(
        &bytes,
        &replace_sample(vec![sample_file(
            "DATA/BIGGER/NAME/THAN/THE/FIRST/DIRECTORY.BIN",
            b"data",
        )]),
    )
    .unwrap();
    let h = Rsb::open(Cursor::new(&output)).unwrap().header;
    let first = h.manifest_groups_offset as usize;
    assert!(first > 0x800);
    assert_eq!(
        h.information_without_manifest_section_size,
        h.manifest_groups_offset
    );
    assert_eq!(h.manifest_resources_offset, h.manifest_groups_offset + 16);
    assert_eq!(h.manifest_strings_offset, h.manifest_groups_offset + 32);
    assert_eq!(&output[first..first + 48], &bytes[0x800..0x830]);
}

#[test]
fn a_dense_archive_reuses_tail_padding_and_keeps_extension_bytes() {
    let mut source = sample_archive();
    let mut header = Rsb::open(Cursor::new(&source)).unwrap().header;
    let mut pos = 112usize;
    let mut prefix = vec![0; PACKET_OFFSET as usize];
    for (offset, len) in [
        (
            &mut header.resource_path_section_offset,
            header.resource_path_section_size,
        ),
        (
            &mut header.packet_name_index_offset,
            header.packet_name_index_size,
        ),
        (&mut header.packet_table_offset, 204),
        (&mut header.pool_table_offset, 152),
    ] {
        let src = *offset as usize;
        prefix[pos..pos + len as usize].copy_from_slice(&source[src..src + len as usize]);
        *offset = pos as u32;
        pos += len as usize;
    }
    let record = header.packet_table_offset as usize;
    prefix[record + 188] = 53;
    RsbWriter::new(Cursor::new(&mut prefix))
        .write_header(&header)
        .unwrap();
    source[..prefix.len()].copy_from_slice(&prefix);
    let initial = source.clone();
    for i in 1..=3 {
        source = rebuild_rsb(
            &source,
            &RsbArchiveEdit {
                added_packets: vec![RsgPacketAddition {
                    name: format!("New_{i}"),
                    version: 4,
                    compression_flags: 2,
                    group: None,
                    files: vec![sample_file(&format!("Data/Added{i}.txt"), b"added")],
                }],
                ..Default::default()
            },
        )
        .unwrap();
        let mut bundle = Rsb::open(Cursor::new(&source)).unwrap();
        assert_eq!(bundle.header.information_section_size, PACKET_OFFSET);
        assert_eq!(bundle.header.packet_count, 1 + i);
        assert_eq!(source[bundle.header.packet_table_offset as usize + 188], 53);
        let table = bundle.read_rsg_info().unwrap();
        assert_eq!(
            &source[PACKET_OFFSET as usize..initial.len()],
            &initial[PACKET_OFFSET as usize..]
        );
        let mut data = Cursor::new(bundle.extract_packet(table.last().unwrap()).unwrap());
        assert_eq!(unpack_rsg(&mut data).unwrap()[0].data, b"added");
        assert!(
            bundle
                .read_resource_index()
                .unwrap()
                .iter()
                .any(|file| file.path == format!("DATA/ADDED{i}.TXT"))
        );
    }
}

#[test]
fn invalid_or_overlapping_metadata_is_rejected_before_a_save() {
    let source = sample_archive();
    for (field, value) in [
        (12, u32::MAX),
        (44, 0x100),
        (48, 179),
        (76, 0x300),
        (40, u32::MAX),
    ] {
        let mut bytes = source.clone();
        bytes[field..field + 4].copy_from_slice(&value.to_le_bytes());
        assert!(
            rebuild_rsb(&bytes, &RsbArchiveEdit::default()).is_err(),
            "header word at {field}"
        );
    }
}

#[test]
fn padding_before_the_first_packet_is_not_an_embedded_manifest() {
    let mut bytes = sample_archive();
    bytes[12..16].copy_from_slice(&0x800u32.to_le_bytes());
    bytes[0x900..0x906].copy_from_slice(b"opaque");
    let saved = rebuild_rsb(&bytes, &RsbArchiveEdit::default()).unwrap();
    let h = Rsb::open(Cursor::new(&saved)).unwrap().header;
    assert_eq!(
        [
            h.manifest_groups_offset,
            h.manifest_resources_offset,
            h.manifest_strings_offset
        ],
        [0; 3]
    );
    assert_eq!(&saved[0x900..0x906], b"opaque");
    assert_eq!(
        &bytes[PACKET_OFFSET as usize..],
        &saved[PACKET_OFFSET as usize..]
    );
}

#[test]
fn rebuilds_china_packets_and_keeps_the_raw_manifest_after_removing_textures() {
    use rsb_archive::{RsgProfile, rebuild_rsb_with_profile, unpack_rsg_bytes_with_profile};
    let manifest = RsgPacketEdit {
        packet_index: 0,
        original_paths: vec!["DATA/OLD.RTON".into(), "DATA/REMOVE.TXT".into()],
        name: "__MANIFESTGROUP__".into(),
        version: 4,
        compression_flags: 2,
        files: vec![sample_file(
            "PROPERTIES/RESOURCES.RTON",
            b"RTON\x01\0\0\0\xffDONE",
        )],
    };
    let source = rebuild_rsb_with_profile(
        &sample_archive(),
        &RsbArchiveEdit {
            packets: vec![manifest],
            added_packets: vec![RsgPacketAddition {
                name: "Atlas".into(),
                version: 4,
                compression_flags: 2,
                files: vec![sample_texture("A.PTX", 0, 16, 16)],
                group: None,
            }],
            ptx_infos: Some(vec![RsbPtxInfo {
                width: 16,
                height: 16,
                pitch: 64,
                ..Default::default()
            }]),
            ..Default::default()
        },
        RsgProfile::China,
    )
    .unwrap();
    let mut archive = Rsb::open(Cursor::new(&source)).unwrap();
    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(archive.rsg_profile(&infos).unwrap(), RsgProfile::China);
    let tex = archive.extract_packet(&infos[1]).unwrap();
    let data = b"RTON\x01\0\0\0\xffDONE";
    let changed = rebuild_rsb(
        &source,
        &RsbArchiveEdit {
            packets: vec![RsgPacketEdit {
                packet_index: 0,
                original_paths: vec!["PROPERTIES/RESOURCES.RTON".into()],
                name: "__MANIFESTGROUP__".into(),
                version: 4,
                compression_flags: 2,
                files: vec![
                    sample_file("PROPERTIES/RESOURCES.RTON", data),
                    sample_file("PROPERTIES/TEXT", b"changed"),
                ],
            }],
            ..Default::default()
        },
    )
    .unwrap();
    let mut archive = Rsb::open(Cursor::new(&changed)).unwrap();
    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(archive.extract_packet(&infos[1]).unwrap(), tex);
    let raw = archive.extract_packet(&infos[0]).unwrap();
    let removed = rebuild_rsb(
        &changed,
        &RsbArchiveEdit {
            removed_packets: vec![1],
            ..Default::default()
        },
    )
    .unwrap();
    let mut archive = Rsb::open(Cursor::new(&removed)).unwrap();
    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(infos.len(), 1);
    let profile = archive.rsg_profile(&infos).unwrap();
    assert_eq!(profile, RsgProfile::China);
    assert_eq!(archive.extract_packet(&infos[0]).unwrap(), raw);
    let files = unpack_rsg_bytes_with_profile(&raw, profile).unwrap();
    assert_eq!(files[0].data, data);
    assert_eq!(files[1].data, b"changed");
}

// Traverse the encoded trie exactly as a client query does. A permissive
// path_key() lookup after materialization would mask wrong disk spellings.
fn lookup(table: &[u8], query: &str) -> Option<usize> {
    let mut word = 0;
    for byte in query
        .replace('/', "\\")
        .to_ascii_uppercase()
        .bytes()
        .chain([0])
    {
        loop {
            let node = u32::from_le_bytes(table.get(word * 4..word * 4 + 4)?.try_into().ok()?);
            if byte == node as u8 {
                word += 1;
                break;
            }
            let next = (node >> 8) as usize;
            if byte < node as u8 || next <= word {
                return None;
            }
            word = next;
        }
    }
    Some(word * 4)
}

#[test]
fn rebuild_encodes_the_same_client_keys_in_the_bundle_and_packet() {
    use rsb_archive::{RsgDirectory, RsgProfile, rebuild_rsb_with_profile};
    let bytes = sample_archive_with_paths(r"DATA\OLD.RTON", r"DATA\REMOVE.TXT");
    let mut change = RsbArchiveEdit {
        packets: vec![RsgPacketEdit {
            packet_index: 0,
            original_paths: vec!["DATA/OLD.RTON".into(), "DATA/REMOVE.TXT".into()],
            name: "Sample_Common".into(),
            version: 4,
            compression_flags: 2,
            files: vec![
                sample_file("data/Old.rton", b"old"),
                sample_file("Images/LfProbe.txt", b"added"),
            ],
        }],
        ..Default::default()
    };
    for profile in [RsgProfile::Standard, RsgProfile::China] {
        let next = rebuild_rsb_with_profile(&bytes, &change, profile).unwrap();
        let mut archive = Rsb::open(Cursor::new(&next)).unwrap();
        let h = &archive.header;
        let outer = &next[h.resource_path_section_offset as usize..]
            [..h.resource_path_section_size as usize];
        let info = archive.read_rsg_info().unwrap().remove(0);
        let packet = archive.extract_packet(&info).unwrap();
        let (h, dir) = RsgDirectory::from_packet(&packet).unwrap();
        let inner = &packet[h.directory_range(packet.len()).unwrap()];
        for name in ["images/lfprobe.txt", "data/old.rton"] {
            assert_eq!(
                dir.find(name).unwrap().path,
                name.replace('/', "\\").to_ascii_uppercase()
            );
            assert!(lookup(outer, name).is_some());
            assert!(lookup(inner, name).is_some());
        }
    }
    change.packets[0]
        .files
        .push(sample_file(r"IMAGES\LFPROBE.TXT", b"collision"));
    assert!(rebuild_rsb(&bytes, &change).is_err());
}

#[test]
fn derives_pitch_when_adding_a_compressed_texture_and_checks_later_table_edits() {
    let source = sample_archive();
    let mut texture = sample_texture("A.PTX", 0, 64, 64);
    texture.data = vec![0; 13 * 13 * 16];
    let mut edit = RsbArchiveEdit {
        added_packets: vec![RsgPacketAddition {
            name: "Atlas".into(),
            version: 4,
            compression_flags: 1,
            files: vec![texture],
            group: None,
        }],
        ptx_infos: Some(vec![RsbPtxInfo {
            width: 64,
            height: 64,
            format: 161,
            ..Default::default()
        }]),
        ..Default::default()
    };
    let bytes = rebuild_rsb(&source, &edit).unwrap();
    let mut archive = Rsb::open(Cursor::new(&bytes)).unwrap();
    assert_eq!(archive.read_ptx_info().unwrap()[0].pitch, 208);
    edit.added_packets.clear();
    edit.ptx_infos.as_mut().unwrap()[0].pitch = 64;
    assert!(
        rebuild_rsb(&bytes, &edit)
            .unwrap_err()
            .to_string()
            .contains("pitch")
    );
}

#[test]
fn moving_a_file_between_packets_retains_its_mixed_case_disk_key() {
    let name = r"Data\Old.rton";
    let original = sample_archive_with_paths(name, "Data/remove.txt");
    let rebuilt = rebuild_rsb(
        &original,
        &RsbArchiveEdit {
            removed_packets: vec![0],
            added_packets: vec![RsgPacketAddition {
                name: "NewPacket".into(),
                version: 4,
                compression_flags: 3,
                files: vec![sample_file("data/old.RTON", b"moved")],
                group: None,
            }],
            ..Default::default()
        },
    )
    .unwrap();
    let mut bundle = Rsb::open(Cursor::new(&rebuilt)).unwrap();
    let info = bundle.read_rsg_info().unwrap().remove(0);
    let outer = bundle.read_resource_index().unwrap();
    assert_eq!(outer.len(), 1);
    assert_eq!(outer[0].path, name);
    let packet = bundle.extract_packet(&info).unwrap();
    let (_, directory) = rsb_archive::RsgDirectory::from_packet(&packet).unwrap();
    assert_eq!(directory.entries()[0].path, name);
}

#[test]
fn validates_local_texture_dimensions_and_length_even_when_global_table_is_unchanged() {
    let file = sample_texture("T.PTX", 0, 4, 4);
    let input = sample_archive();
    let mut edit = RsbArchiveEdit {
        added_packets: vec![RsgPacketAddition {
            name: "Images".into(),
            version: 4,
            compression_flags: 1,
            files: vec![file.clone()],
            group: None,
        }],
        ptx_infos: Some(vec![RsbPtxInfo {
            width: 4,
            height: 4,
            pitch: 16,
            ..Default::default()
        }]),
        ..Default::default()
    };
    let rsb = rebuild_rsb(&input, &edit).unwrap();
    edit.added_packets.clear();
    edit.ptx_infos = None;
    edit.packets.push(RsgPacketEdit {
        name: "Images".into(),
        packet_index: 1,
        version: 4,
        compression_flags: 1,
        original_paths: vec![file.path.clone()],
        files: vec![file],
    });
    rebuild_rsb(&rsb, &edit).unwrap();
    edit.packets[0].files[0].texture.as_mut().unwrap().width = 5;
    assert!(
        rebuild_rsb(&rsb, &edit)
            .unwrap_err()
            .to_string()
            .contains("does not match")
    );
    edit.packets[0].files[0].texture.as_mut().unwrap().width = 4;
    edit.packets[0].files[0].data.pop();
    let err = rebuild_rsb(&rsb, &edit).unwrap_err().to_string();
    assert!(err.contains("T.PTX") && err.contains("63"), "{err}");
}

fn add_general(name: &str, path: &str) -> RsgPacketAddition {
    RsgPacketAddition {
        name: name.into(),
        version: 4,
        compression_flags: 0,
        files: vec![sample_file(path, b"added")],
        group: Some(RsgPacketGroup {
            name: name.into(),
            is_composite: false,
            resolution_filter: 0,
            secondary_filter_raw: [0; 4],
            extra_word: 0,
        }),
    }
}

#[test]
fn pool_order_never_selects_the_resource_or_name_dictionary_row() {
    use rsb_archive::{PacketIndex, PoolIndex};
    let mut source = rebuild_rsb(
        &sample_archive(),
        &RsbArchiveEdit {
            added_packets: vec![add_general("Second", "NEW/SECOND.TXT")],
            ..Default::default()
        },
    )
    .unwrap();
    let h = Rsb::open(Cursor::new(&source)).unwrap().header;
    let a = h.packet_table_offset as usize + 136;
    source[a..a + 4].copy_from_slice(&1u32.to_le_bytes());
    source[a + 204..a + 208].fill(0);
    let p = h.pool_table_offset as usize;
    source[p..p + 304].rotate_left(152);
    let mut edit = replace_sample(vec![sample_file("New/First.txt", b"first")]);
    edit.packets[0].name = "Renamed".into();
    edit.added_packets
        .push(add_general("Third", "New/Third.txt"));
    let output = rebuild_rsb(&source, &edit).unwrap();
    let mut archive = Rsb::open(Cursor::new(&output)).unwrap();
    let rows = archive.read_rsg_info().unwrap();
    assert_eq!(
        rows.iter().map(|i| i.pool_index).collect::<Vec<_>>(),
        [PoolIndex(1), PoolIndex(0), PoolIndex(2)]
    );
    assert_eq!(
        archive.read_autopool_info().unwrap()[1].name,
        "Renamed_AutoPool"
    );
    let names = archive.read_packet_name_index().unwrap();
    let paths = archive.read_resource_index().unwrap();
    for (i, expected) in ["NEW/FIRST.TXT", "NEW/SECOND.TXT", "NEW/THIRD.TXT"]
        .into_iter()
        .enumerate()
    {
        let row = PacketIndex(i as u32);
        assert!(
            paths
                .iter()
                .any(|item| item.path == expected && item.packet_index == row)
        );
        assert!(
            names
                .iter()
                .any(|(name, k)| name.eq_ignore_ascii_case(&rows[i].name) && *k == row)
        );
    }
    let output = rebuild_rsb(
        &output,
        &RsbArchiveEdit {
            removed_packets: vec![1],
            ..Default::default()
        },
    )
    .unwrap();
    let mut archive = Rsb::open(Cursor::new(output)).unwrap();
    assert_eq!(archive.read_rsg_info().unwrap()[0].pool_index, PoolIndex(0));
    assert_eq!(
        archive.read_autopool_info().unwrap()[0].name,
        "Renamed_AutoPool"
    );
}

#[test]
fn structural_edits_preserve_shared_pool_capacity_names_and_slots() {
    let mut source = rebuild_rsb(
        &sample_archive(),
        &RsbArchiveEdit {
            added_packets: vec![add_general("Sibling", "DATA/SIBLING.TXT")],
            ..Default::default()
        },
    )
    .unwrap();
    let mut h = Rsb::open(Cursor::new(&source)).unwrap().header;
    h.pool_count = 1;
    let sibling = h.packet_table_offset as usize + 204 + 136;
    source[sibling..sibling + 4].fill(0);
    let p = h.pool_table_offset as usize;
    source[p + 128..p + 132].copy_from_slice(&0x10000u32.to_le_bytes());
    source[p + 136..p + 140].copy_from_slice(&3u32.to_le_bytes());
    RsbWriter::new(Cursor::new(&mut source))
        .write_header(&h)
        .unwrap();
    let mut edit = replace_sample(vec![sample_file("DATA/OLD.RTON", b"tiny")]);
    edit.packets[0].name = "Renamed".into();
    edit.added_packets
        .push(add_general("Third", "DATA/THIRD.TXT"));
    let output = rebuild_rsb(&source, &edit).unwrap();
    let mut archive = Rsb::open(Cursor::new(&output)).unwrap();
    assert_eq!(archive.header.pool_count, 2);
    let infos = archive.read_rsg_info().unwrap();
    assert_eq!(infos[0].pool_index, infos[1].pool_index);
    let pools = archive.read_autopool_info().unwrap();
    assert_eq!(pools[0].name, "Sample_Common_AutoPool");
    assert_eq!(pools[0].slot_count, 3);
    assert_eq!(pools[0].general_slot_bytes, 0x10000);
    edit.packets[0].files[0].data.resize(0x21000, 0);
    let output = rebuild_rsb(&source, &edit).unwrap();
    assert!(
        Rsb::open(Cursor::new(output))
            .unwrap()
            .read_autopool_info()
            .unwrap()[0]
            .general_slot_bytes
            >= 0x21000
    );
}

#[test]
fn empty_bundle_uses_client_keys_and_preserves_single_byte_names() {
    use rsb_archive::{PacketIndex, RsgDirectory};
    let empty = rebuild_rsb(
        &sample_archive(),
        &RsbArchiveEdit {
            removed_packets: vec![0],
            ..Default::default()
        },
    )
    .unwrap();
    let write = |path: &str| {
        rebuild_rsb(
            &empty,
            &RsbArchiveEdit {
                added_packets: vec![add_general("CaféField", path)],
                ..Default::default()
            },
        )
    };
    let data = write("LfProbeDir/LfCheck.txt").unwrap();
    let mut archive = Rsb::open(Cursor::new(&data)).unwrap();
    let at = archive.header.packet_table_offset as usize;
    assert_eq!(&data[at..at + 10], b"Caf\xe9Field\0");
    let resources = archive.read_resource_index().unwrap();
    assert_eq!(resources[0].path, r"LFPROBEDIR\LFCHECK.TXT");
    assert_eq!(
        archive.read_packet_name_index().unwrap(),
        [("CAFéFIELD".into(), PacketIndex(0))]
    );
    assert_eq!(
        archive.read_composite_name_index().unwrap()[0].0,
        "CAFéFIELD_COMPOSITESHELL"
    );
    let row = &archive.read_rsg_info().unwrap()[0];
    assert_eq!(row.name, "CaféField");
    let packet = archive.extract_packet(row).unwrap();
    let directory = RsgDirectory::from_packet(&packet).unwrap().1;
    assert_eq!(directory.entries()[0].path, resources[0].path);
    assert!(write(&"x".repeat(1023)).is_ok());
    assert!(write(&"x".repeat(1024)).is_err());
}

#[test]
fn independent_composite_aliases_survive_packet_renames_and_block_shadowing() {
    let mut second = add_general("Second", "New/Second.txt");
    second.group.as_mut().unwrap().name = "Alias".into();
    let source = rebuild_rsb(
        &sample_archive(),
        &RsbArchiveEdit {
            added_packets: vec![second],
            ..Default::default()
        },
    )
    .unwrap();
    let renamed = |name: &str| {
        rebuild_rsb(
            &source,
            &RsbArchiveEdit {
                packets: vec![RsgPacketEdit {
                    packet_index: 1,
                    original_paths: vec!["NEW/SECOND.TXT".into()],
                    name: name.into(),
                    version: 4,
                    compression_flags: 0,
                    files: vec![sample_file("NEW/SECOND.TXT", b"changed")],
                }],
                ..Default::default()
            },
        )
    };
    let result = renamed("Changed").unwrap();
    assert_eq!(
        Rsb::open(Cursor::new(result))
            .unwrap()
            .read_composite_info()
            .unwrap()[0]
            .name,
        "Alias"
    );
    assert!(renamed("alias_compositeshell").is_err());
    assert!(
        rebuild_rsb(
            &source,
            &RsbArchiveEdit {
                added_packets: vec![add_general("Alias", "Third")],
                ..Default::default()
            }
        )
        .is_err()
    );
}

#[test]
fn sentinel_and_empty_index_recover_complete_directories_before_rebuilding() {
    let original = rebuild_rsb(
        &sample_archive(),
        &RsbArchiveEdit {
            added_packets: vec![add_general("Second", "DATA/SECOND.TXT")],
            ..Default::default()
        },
    )
    .unwrap();
    for offset in [u32::MAX, 0] {
        let mut data = original.clone();
        data[16..20].fill(0);
        data[20..24].copy_from_slice(&offset.to_le_bytes());
        let edited = rebuild_rsb(
            &data,
            &replace_sample(vec![sample_file("Data/New.txt", b"new")]),
        )
        .unwrap();
        let mut reader = Rsb::open(Cursor::new(&edited)).unwrap();
        let records = reader.read_rsg_info().unwrap();
        let paths = reader
            .read_directory_index(&records, edited.len() as u64)
            .unwrap();
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[1].path, "DATA/SECOND.TXT");
        assert_eq!(reader.header.omits_resource_index(), offset == u32::MAX);
        assert_eq!(
            reader.read_resource_index().unwrap().len(),
            if offset == u32::MAX { 0 } else { 2 }
        );
    }
}

#[test]
fn dictionary_only_aliases_survive_renames_and_reserve_both_namespaces() {
    use rsb_archive::{CompositeIndex, CompositeInfo, CompositeMember, PacketIndex};
    let mut data = sample_archive();
    let mut header = Rsb::open(Cursor::new(&data)).unwrap().header;
    let mut out = Cursor::new(&mut data);
    out.set_position(0x200);
    let mut writer = RsbWriter::new(&mut out);
    (_, header.packet_name_index_size) = writer
        .write_name_index(&[
            ("Sample_Common".into(), PacketIndex(0)),
            ("Shortcut".into(), PacketIndex(0)),
        ])
        .unwrap();
    out.set_position(0x700);
    (header.composite_table_offset, _) = RsbWriter::new(&mut out)
        .write_composite_info(&[CompositeInfo {
            name: "Sample_Common".into(),
            is_composite: false,
            members: vec![CompositeMember {
                packet_index: PacketIndex(0),
                resolution_filter: 0,
                secondary_filter_raw: [0; 4],
                extra_word: 9,
            }],
        }])
        .unwrap();
    header.composite_count = 1;
    out.set_position(0xc00);
    (
        header.composite_name_index_offset,
        header.composite_name_index_size,
    ) = RsbWriter::new(&mut out)
        .write_name_index(&[
            ("SAMPLE_COMMON_COMPOSITESHELL".into(), CompositeIndex(0)),
            ("VIEW".into(), CompositeIndex(0)),
        ])
        .unwrap();
    out.set_position(0);
    RsbWriter::new(out).write_header(&header).unwrap();
    let mut edit = replace_sample(vec![sample_file("DATA/OLD.RTON", b"x")]);
    edit.packets[0].name = "Changed".into();
    edit.added_packets
        .push(add_general("New", "DATA/EXTRA.TXT"));
    let rebuilt = rebuild_rsb(&data, &edit).unwrap();
    let mut reader = Rsb::open(Cursor::new(&rebuilt)).unwrap();
    let tables = reader.read_name_tables().unwrap();
    assert_eq!(reader.header.composite_count, 2);
    assert_eq!(tables.groups[0].name, "Sample_Common");
    assert_eq!(tables.groups[0].members[0].extra_word, 9);
    assert!(
        tables
            .composite_keys
            .contains(&("VIEW".into(), CompositeIndex(0)))
    );
    assert!(
        tables
            .packet_keys
            .contains(&("Shortcut".into(), PacketIndex(0)))
    );
    assert!(
        tables
            .packet_keys
            .contains(&("Changed".into(), PacketIndex(0)))
    );
    for name in ["sHortcut", "view", "Sample_Common"] {
        edit.added_packets[0].name = name.into();
        edit.added_packets[0].group.as_mut().unwrap().name = name.into();
        assert!(matches!(
            rebuild_rsb(&data, &edit),
            Err(rsb_archive::RsbError::NameConflict(_))
        ));
    }
    let removed = rebuild_rsb(
        &rebuilt,
        &RsbArchiveEdit {
            removed_packets: vec![0],
            ..Default::default()
        },
    )
    .unwrap();
    let tables = Rsb::open(Cursor::new(removed))
        .unwrap()
        .read_name_tables()
        .unwrap();
    assert_eq!(tables.packet_keys, [("New".into(), PacketIndex(0))]);
    assert_eq!(
        tables.composite_keys,
        [("NEW_COMPOSITESHELL".into(), CompositeIndex(0))]
    );
}

#[test]
fn unknown_formats_require_an_unchanged_payload_and_layout() {
    let mut edit = replace_sample(vec![sample_texture("A.PTX", 0, 4, 4)]);
    edit.ptx_infos = Some(vec![RsbPtxInfo {
        width: 4,
        height: 4,
        pitch: 16,
        ..Default::default()
    }]);
    let mut source = rebuild_rsb(&sample_archive(), &edit).unwrap();
    let at = Rsb::open(Cursor::new(&source))
        .unwrap()
        .header
        .texture_table_offset as usize;
    source[at + 12..at + 16].copy_from_slice(&150u32.to_le_bytes());
    edit.ptx_infos = None;
    let packet = &mut edit.packets[0];
    packet.original_paths = vec!["A.PTX".into()];
    packet.files.push(sample_file("B.TXT", b"new"));
    packet.files[0].path = "RENAMED.PTX".into();
    let rebuilt = rebuild_rsb(&source, &edit).unwrap();
    let mut archive = Rsb::open(Cursor::new(rebuilt)).unwrap();
    assert_eq!(archive.read_ptx_info().unwrap()[0].format, 150);
    assert_eq!(archive.read_resource_index().unwrap().len(), 2);
    edit.packets[0].files[0].data[0] ^= 1;
    let error = rebuild_rsb(&source, &edit).unwrap_err().to_string();
    assert!(error.contains("unknown PTX format code 150"), "{error}");
    edit.packets[0].files[0].data[0] ^= 1;
    edit.ptx_infos = Some(vec![RsbPtxInfo {
        width: 4,
        height: 4,
        pitch: 16,
        format: 151,
        ..Default::default()
    }]);
    assert!(rebuild_rsb(&source, &edit).is_err());
}

#[test]
fn metadata_only_edits_cannot_desynchronize_texture_dimensions() {
    let mut edit = replace_sample(vec![sample_texture("A.PTX", 0, 4, 4)]);
    edit.ptx_infos = Some(vec![RsbPtxInfo {
        width: 4,
        height: 4,
        pitch: 16,
        ..Default::default()
    }]);
    let source = rebuild_rsb(&sample_archive(), &edit).unwrap();
    edit.packets.clear();
    edit.ptx_infos.as_mut().unwrap()[0].height = 3;
    let error = rebuild_rsb(&source, &edit).unwrap_err().to_string();
    assert!(error.contains("require a matching RSG payload"), "{error}");
    let row = Rsb::open(Cursor::new(source))
        .unwrap()
        .read_rsg_info()
        .unwrap()
        .remove(0);
    assert_eq!(row.global_texture_index(0), Some(0));
    assert_eq!(row.global_texture_index(1), None);
}
