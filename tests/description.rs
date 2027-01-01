use rsb_archive::{RSB_MAGIC, ResourcesDescription, Rsb, RsbHeader, RsbWriter};
use serde_json::json;
use std::io::Cursor;

fn make_description() -> (Vec<u8>, RsbHeader, ResourcesDescription) {
    let description: ResourcesDescription = serde_json::from_value(json!({
        "groups":{"Main":{"composite":true,"subgroups":{"Art":{
            "res":"768","language":"ENUS","resources":{
                "A":{"type":0,"path":"PLAIN","properties":{"id":"123"}},
                "B":{"type":0,"path":"ATLAS","properties":{"extra":"property"},
                    "ptx_info":{"imagetype":"0","aflags":"1","x":"0","y":"0",
                        "ax":"10","ay":"12","aw":"64","ah":"64","rows":"1","cols":"1","parent":"A"}}
            }
        }}}}
    }))
    .unwrap();
    let mut header = RsbHeader {
        magic: RSB_MAGIC,
        version: 4,
        information_without_manifest_section_size: 112,
        ..Default::default()
    };
    let mut data = Cursor::new(Vec::new());
    let mut writer = RsbWriter::new(&mut data);
    writer.write_header(&header).unwrap();
    writer
        .write_resources_description(&description, &mut header)
        .unwrap();
    header.information_section_size = data.position() as u32;
    data.set_position(0);
    RsbWriter::new(&mut data).write_header(&header).unwrap();
    (data.into_inner(), header, description)
}

#[test]
fn ordinary_image_does_not_consume_properties_as_texture_info() {
    let (mut data, h, expected) = make_description();
    let offsets = h.manifest_resources_offset as usize + 8;
    assert_eq!(&data[offsets..offsets + 8], &[0; 8]);
    for endpoint in [0u32, 28] {
        data[offsets..offsets + 8].copy_from_slice(&endpoint.to_le_bytes().repeat(2));
        let mut a = Rsb::open(Cursor::new(&data)).unwrap();
        assert_eq!(
            serde_json::to_value(a.read_resources_description("").unwrap()).unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
    }
}

#[test]
fn invalid_texture_range_returns_an_error() {
    let (mut data, h, _) = make_description();
    let offsets = h.manifest_resources_offset as usize + 8;
    data[offsets..offsets + 4].copy_from_slice(&32u32.to_le_bytes());
    data[offsets + 4..offsets + 8].copy_from_slice(&28u32.to_le_bytes());
    assert!(
        Rsb::open(Cursor::new(&data))
            .unwrap()
            .read_resources_description("")
            .is_err()
    );
}

#[test]
fn repeated_description_edits_replace_the_previous_string_pool() {
    let (mut data, h, description) = make_description();
    data[8..12].copy_from_slice(b"head");
    data[24..32].copy_from_slice(b"reserved");
    let original = data.len();
    for _ in 0..5 {
        let current = Rsb::open(Cursor::new(&data)).unwrap().header;
        data = current
            .replace_resources_description(&data, &description)
            .unwrap();
        let mut next = Rsb::open(Cursor::new(&data)).unwrap();
        assert_eq!(next.header.manifest_groups_offset, h.manifest_groups_offset);
        assert_eq!(next.header.information_section_size as usize, original);
        assert_eq!(&data[8..12], b"head");
        assert_eq!(&data[24..32], b"reserved");
        assert_eq!(
            serde_json::to_value(next.read_resources_description("").unwrap()).unwrap(),
            serde_json::to_value(&description).unwrap()
        );
    }
}
