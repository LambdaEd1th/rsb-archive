use rsb_archive::{RSB_MAGIC, Rsb, RsbHeader, RsbWriter};
use std::io::{Cursor, Read, Seek, SeekFrom};

struct Counted {
    inner: Cursor<Vec<u8>>,
    reads: usize,
}

impl Read for Counted {
    fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
        self.reads += 1;
        self.inner.read(dst)
    }
}
impl Seek for Counted {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(from)
    }
}

#[test]
fn reads_short_standard_and_extended_rows_without_crossing_the_table() {
    for stride in [180, 184, 204, 256] {
        let end = 112 + 200 * stride;
        let header = RsbHeader {
            magic: RSB_MAGIC,
            version: 4,
            packet_table_offset: 112,
            packet_count: 200,
            packet_record_stride: stride,
            information_section_size: end,
            ..Default::default()
        };
        let mut bytes = vec![0; end as usize + 100];
        RsbWriter::new(Cursor::new(&mut bytes))
            .write_header(&header)
            .unwrap();
        for (i, row) in bytes[112..end as usize]
            .chunks_exact_mut(stride as usize)
            .enumerate()
        {
            row[..4].copy_from_slice(b"Test");
            let end = row.len();
            row[end - 8..end - 4].copy_from_slice(&(i as u32).to_le_bytes());
            row[end - 4..].copy_from_slice(&(17 + i as u32).to_le_bytes());
        }
        let mut input = Counted {
            inner: Cursor::new(bytes),
            reads: 0,
        };
        let mut file = Rsb::open(&mut input).unwrap();
        let infos = file
            .read_rsg_info_with_layout(rsb_archive::TableLayout::EndRelative)
            .unwrap();
        assert_eq!(infos.len(), 200);
        for (i, info) in infos.iter().enumerate() {
            assert_eq!(info.name, "Test");
            assert_eq!(info.texture_count, i as u32);
            assert_eq!(info.first_texture_index, i as u32 + 17);
            assert_eq!(
                info.packet_descriptor
                    .unwrap()
                    .texture_decoded_size
                    .is_some(),
                stride != 180
            );
        }
        assert_eq!(input.inner.position(), end as u64);
        assert!(input.reads < 40);
    }
}

#[test]
fn rejects_impossible_group_member_counts() {
    let header = RsbHeader {
        magic: RSB_MAGIC,
        version: 4,
        composite_table_offset: 112,
        composite_count: 1,
        composite_record_stride: 1156,
        ..Default::default()
    };
    let mut bytes = vec![0; 112 + 1156];
    RsbWriter::new(Cursor::new(&mut bytes))
        .write_header(&header)
        .unwrap();
    bytes[112 + 1152..].copy_from_slice(&65u32.to_le_bytes());
    assert!(
        Rsb::open(Cursor::new(bytes))
            .unwrap()
            .read_composite_info()
            .is_err()
    );
}

#[test]
fn fixed_offsets_survive_padded_packet_and_composite_rows() {
    let header = RsbHeader {
        magic: RSB_MAGIC,
        version: 4,
        information_section_size: 4096,
        packet_table_offset: 112,
        packet_count: 1,
        packet_record_stride: 256,
        composite_table_offset: 368,
        composite_count: 1,
        composite_record_stride: 1160,
        ..Default::default()
    };
    let mut bytes = vec![0; 4096];
    RsbWriter::new(Cursor::new(&mut bytes))
        .write_header(&header)
        .unwrap();
    for (at, n) in [(112 + 196, 2u32), (112 + 200, 7), (368 + 1152, 1)] {
        bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    let mut archive = Rsb::open(Cursor::new(&bytes)).unwrap();
    let packet = &archive.read_rsg_info().unwrap()[0];
    assert_eq!((packet.texture_count, packet.first_texture_index), (2, 7));
    assert_eq!(archive.read_composite_info().unwrap()[0].members.len(), 1);
    let other = rsb_archive::TableLayout::EndRelative;
    assert_eq!(
        archive.read_rsg_info_with_layout(other).unwrap()[0].texture_count,
        0
    );
    assert!(
        archive.read_composite_info_with_layout(other).unwrap()[0]
            .members
            .is_empty()
    );
}

#[test]
fn pool_slots_and_member_filter_words_round_trip_exactly() {
    use rsb_archive::{AutoPoolInfo, CompositeInfo, CompositeMember, PacketIndex};
    let header = RsbHeader {
        magic: RSB_MAGIC,
        version: 4,
        information_section_size: 4096,
        composite_table_offset: 112,
        composite_count: 1,
        composite_record_stride: 1156,
        pool_table_offset: 1268,
        pool_count: 1,
        pool_record_stride: 152,
        ..Default::default()
    };
    let member = CompositeMember {
        packet_index: PacketIndex(9),
        resolution_filter: 1200,
        secondary_filter_raw: [12, 0, 0, 0],
        extra_word: 123,
    };
    assert!(member.matches(1200, [12, 0, 0, 0]));
    assert!(!member.matches(640, [12, 0, 0, 0]));
    assert!(!member.matches(1200, [15, 0, 0, 0]));
    let any = CompositeMember {
        resolution_filter: 0,
        secondary_filter_raw: [0; 4],
        ..member.clone()
    };
    assert!(any.matches(768, [7, 8, 9, 10]));
    let group = CompositeInfo {
        name: "Group".into(),
        is_composite: true,
        members: vec![member, any],
    };
    let pool = AutoPoolInfo {
        name: "Custom".into(),
        general_slot_bytes: 0x4000,
        texture_slot_bytes: 0x2000,
        slot_count: 3,
        extra_words: [15, 123, 0xffff_ffff],
    };
    let mut data = Cursor::new(vec![0; 4096]);
    let mut writer = RsbWriter::new(&mut data);
    writer.write_header(&header).unwrap();
    writer
        .write_composite_info(std::slice::from_ref(&group))
        .unwrap();
    writer
        .write_autopool_info(std::slice::from_ref(&pool))
        .unwrap();
    data.set_position(0);
    let mut archive = Rsb::open(data).unwrap();
    assert_eq!(
        archive.read_composite_info().unwrap()[0].members,
        group.members
    );
    assert_eq!(archive.read_autopool_info().unwrap(), [pool]);
}
