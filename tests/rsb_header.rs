use rsb_archive::{RSB_MAGIC, Rsb, RsbHeader, RsbWriter};
use std::io::Cursor;

#[test]
fn writes_and_reads_version_four_header() {
    let header = RsbHeader {
        magic: RSB_MAGIC,
        version: 4,
        information_section_size: 0x4000,
        resource_path_section_size: 0x120,
        resource_path_section_offset: 0x70,
        packet_name_index_size: 0x40,
        packet_name_index_offset: 0x190,
        packet_count: 3,
        packet_table_offset: 0x1d0,
        packet_record_stride: 204,
        composite_count: 2,
        composite_table_offset: 0x440,
        composite_record_stride: 1156,
        composite_name_index_size: 0x80,
        composite_name_index_offset: 0x520,
        pool_count: 1,
        pool_table_offset: 0x5a0,
        pool_record_stride: 152,
        texture_count: 5,
        texture_table_offset: 0x638,
        texture_record_stride: 24,
        manifest_groups_offset: 0x1000,
        manifest_resources_offset: 0x2000,
        manifest_strings_offset: 0x3000,
        information_without_manifest_section_size: 0x3800,
    };

    let mut writer = RsbWriter::new(Cursor::new(Vec::new()));
    writer.write_header(&header).unwrap();

    let bytes = writer.writer.into_inner();
    assert_eq!(&bytes[..4], b"1bsr");

    let rsb = Rsb::open(Cursor::new(bytes)).unwrap();
    assert_eq!(rsb.header.magic, header.magic);
    assert_eq!(rsb.header.magic.to_be_bytes(), *b"rsb1");
    assert_eq!(rsb.header.version, header.version);
    assert_eq!(
        rsb.header.information_section_size,
        header.information_section_size
    );
    assert_eq!(
        rsb.header.resource_path_section_offset,
        header.resource_path_section_offset
    );
    assert_eq!(rsb.header.packet_count, header.packet_count);
    assert_eq!(rsb.header.packet_record_stride, header.packet_record_stride);
    assert_eq!(rsb.header.texture_count, header.texture_count);
    assert_eq!(
        rsb.header.information_without_manifest_section_size,
        header.information_without_manifest_section_size
    );
    assert_eq!(rsb.header.metadata_size(true), 0x4000);
    assert_eq!(rsb.header.metadata_size(false), 0x3800);
}
