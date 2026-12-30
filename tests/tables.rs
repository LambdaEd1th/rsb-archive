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
            rsg_info_begin_offset: 112,
            rsg_number: 200,
            rsg_info_each_length: stride,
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
        let infos = file.read_rsg_info().unwrap();
        assert_eq!(infos.len(), 200);
        for (i, info) in infos.iter().enumerate() {
            assert_eq!(info.name, "Test");
            assert_eq!(info.ptx_number, i as u32);
            assert_eq!(info.ptx_before_number, i as u32 + 17);
            assert_eq!(
                info.packet_head_info.as_ref().unwrap().len(),
                if stride == 180 { 32 } else { 36 }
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
        composite_info_begin_offset: 112,
        composite_number: 1,
        composite_info_each_length: 1156,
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
