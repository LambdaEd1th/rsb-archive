# rsb-archive

`rsb-archive` is a Rust library for reading and writing PopCap/PvZ2 RSB bundles,
packing and unpacking their RSG packets, and decoding or encoding embedded PTX
textures.

It is an independent format crate: applications can depend on it without the
Toolkit UI, a CLI, or an aggregate SDK.

## Features

- Read RSB headers, file lists, packet metadata, composites, auto pools, PTX
  metadata, and resource descriptions.
- Represent the RSB/RSG Magic values as the semantic `rsb1`/`rsgp` FourCCs and
  encode them as little-endian `u32` values (`1bsr`/`pgsr` on disk).
- Write RSB metadata sections and extract embedded RSG packets.
- Rebuild an existing RSB after adding, replacing, deleting, renaming, or
  recompressing files in its RSG packets while preserving unknown metadata and
  rewriting the resource/RSG indexes.
- Add, remove, or replace complete Part-0 RSG packets while rebuilding packet,
  resource-path, group, and auto-pool indices.
- Read and write standard zlib RSGs and PvZ2 China v4 Zstandard textures.
- Decode and encode common PTX pixel formats, including ETC1, PVRTC, and ASTC.
- Serialize public metadata types with Serde.
- Use generic `Read + Seek` and `Write + Seek` streams instead of filesystem-only
  APIs.

## Installation

```toml
[dependencies]
rsb-archive = { git = "https://github.com/LambdaEd1th/rsb-archive" }
```

ASTC and PVRTC decoding and encoding are implemented in pure Rust. They do not
require a C/C++ compiler or architecture-specific native libraries, and are
available on WebAssembly. RSG storage uses `flate2` with its default Rust
backend for zlib and `zstd-native` with the `portable` feature for Zstandard.
Neither codec requires a C compiler, including on `wasm32-unknown-unknown`.

### Optional WGPU acceleration

Enable `gpu` to use the PTX codec and preview renderer with a WGPU 31
device and queue, including WebGL2 rendering. Use `gpu-core` for native or
WebGPU devices without pulling the WebGL2 backend into a Web Worker. The
calling application must use the same WGPU major version.

```toml
[dependencies]
rsb-archive = {
    git = "https://github.com/LambdaEd1th/rsb-archive",
    features = ["gpu"],
}
```

All resolved RSB texture formats support both `supports_gpu_decode()` and
`supports_gpu_encode()`. Reuse a `PtxGpuCodec` per device to share pipelines,
lookup tables and scratch buffers. Each pipeline is created on first use.

- `upload_payload` takes a validated `PtxPayload`. RGBA and BGRA can upload
  directly. WGSL handles pitched rows, 32×32 tiles and packed channels.
- Devices with ASTC or ETC2 can sample compressed blocks directly. The
  allocation includes whole blocks at the edges. Use `PtxGpuTexture::width()`
  and `height()` for logical dimensions. `PtxPreviewRenderer` clips sampling
  to this rectangle and preserves the aspect ratio.
- Portable WGSL handles all 14 two-dimensional ASTC LDR footprints, ETC1
  with its separate alpha planes, and PVRTC4 with or without A8.
- `decode_payload` returns tightly packed RGBA8. `decode_preview` accepts a
  target width and height within the original image and applies a triangle
  filter before readback. GPU rounding can vary slightly across devices.
  Use `PtxDecoder` for byte-exact exports and edits.
- `encode_surface` takes a borrowed `Rgba8Surface` and `PtxEncodeOptions`.
  Source stride, output pitch and channel order are independent. The encoder
  can split large inputs at block or tile boundaries. PVRTC needs its whole
  encoded plane for interpolation across the seams.
- `replace_packed_region` writes only the sprite bytes, preserving original row
  and tile padding. `replace_etc1_region` batches changed color and grayscale
  blocks and retains the original bytes of untouched blocks.

Insufficient compute or buffer limits select the CPU path. Uploading beyond
the device's maximum texture dimension returns `TextureTooLarge`. Keep the
original payload available for CPU recovery if a device or mapping fails.

Use `supported_optional_features(&adapter)` when requesting the WGPU device.
CPU and compute ETC1 encoders score both block splits and the individual
and differential modes with the same integer error metric. PVRTC1 4bpp
decoders interpolate the RGB555 and A4 endpoints before expanding to RGBA8.

`encode_fast_rgba8` uses the lowest ASTC effort. On devices with
`supports_astc_search()`, each block keeps its initial fit as a candidate
and compares decoded error across weight grids, endpoint precisions,
independent channel weights and two-partition masks. `encode_surface`
uses `astc_quality` to expand this search and refine the endpoints.
GPU and CPU presets have different candidate sets. Use `PtxEncoder` when
you need the CPU encoder's output. If the search is unavailable, higher
efforts fall back to the requested CPU quality.

CPU and GPU APIs use the same resolved `PtxFormat`. `Etc1A8` represents an
uncompressed A8 plane, while `Etc1CompressedAlpha` represents a second ETC1
grayscale plane. The compatibility fields `alpha_size` and `alpha_format`
correspond to PvZ2 China's `additional_byte_count` and `scale`; they are not
an alpha-codec enum.

All CPU codec boundaries use RGBA8: `Rgba8Surface<'_>` borrows row-strided
input bytes without copying, and decoders return `image::RgbaImage`. `Rgba8`
is the four-byte block-working pixel, while widened `RgbaI32` or floating-point
values are used only for interpolation and encoder search. Codec entry points
accept `Rgba8Surface<'_>` or `image::RgbaImage`; no dynamic-image compatibility
layer is exposed.

## Decode a PTX payload

Resolve ambiguous RSB format codes once, validate and split the payload, then
pass the same descriptor or payload to CPU and GPU consumers:

```rust,no_run
use rsb_archive::{
    ChannelOrder, PtxDecoder, PtxDescriptor, PtxFormatCode, PtxPayload,
    PtxRsbMetadata,
};

fn decode(
    bytes: &[u8],
    width: u32,
    height: u32,
) -> Result<image::RgbaImage, rsb_archive::PtxError> {
    let descriptor = PtxDescriptor::from_rsb_payload(
        width,
        height,
        PtxRsbMetadata {
            format_code: PtxFormatCode(147),
            alpha_size: None,
            alpha_format: Some(100),
            row_pitch: None,
            channel_order: ChannelOrder::Rgba,
        },
        bytes,
    )?;
    let payload = PtxPayload::parse(bytes, descriptor)?;
    PtxDecoder::decode_payload(&payload)
}
```

All payload length, block-grid, row-pitch, color-plane and alpha-plane
validation lives in `PtxPayloadLayout`; backends do not independently guess
plane offsets.

## Replace an ETC1 sprite

Resolve the original format with `PtxDescriptor::from_rsb_payload` and parse
the bytes with `PtxPayload::parse`. Pass that payload, the top-left pixel
coordinates and a borrowed `Rgba8Surface` to `PtxEncoder::replace_etc1_region`.

The returned PTX preserves unchanged 4×4 blocks in each ETC1 plane. Pixels
sharing a modified block can change through lossy recompression. A8 updates
are pixel-exact. Palette indices are packed most-significant bit first.
When a new opacity requires expanding a compact palette, update the RSB
additional byte count from the new payload's `alpha()` length if the table
stores that field. Preserve the original format code and scale.

## Read an RSB

```rust,no_run
use rsb_archive::Rsb;
use std::fs::File;

fn main() -> rsb_archive::Result<()> {
    let file = File::open("main.rsb")?;
    let mut rsb = Rsb::open(file)?;

    println!("RSB version: {}", rsb.header.version);
    for packet in rsb.read_rsg_info()? {
        println!("{}: {} bytes", packet.name, packet.rsg_length);
    }

    Ok(())
}
```

## Pack and unpack an RSG

```rust,no_run
use rsb_archive::{Part1Extra, UnpackedFile, pack_rsg, unpack_rsg};
use std::io::Cursor;

fn main() -> rsb_archive::Result<()> {
    let files = vec![UnpackedFile {
        path: "IMAGES/EXAMPLE.PTX".into(),
        data: vec![0; 16],
        is_part1: true,
        part1_info: Some(Part1Extra {
            id: 0,
            width: 2,
            height: 2,
        }),
    }];

    let mut packed = Cursor::new(Vec::new());
    pack_rsg(&mut packed, &files, 4, 3)?;

    packed.set_position(0);
    let unpacked = unpack_rsg(&mut packed)?;
    assert_eq!(unpacked[0].path, "IMAGES/EXAMPLE.PTX");

    Ok(())
}
```

`pack_rsg` uses the standard two-bit compression flags. A compressed general
section includes a padded zlib stream even when empty. Empty texture sections
have no stream. RSG zlib uses level 9. The generic `compress_zlib` helper
continues to use level 6.

| Flag | Part 0 | Part 1 |
| --- | --- | --- |
| `0` | raw | raw |
| `1` | raw | zlib |
| `2` | zlib | raw |
| `3` | zlib | zlib |

### PvZ2 China v4

Resolve the profile once per archive. In `RsgProfile::China`, Part 0 is raw
and the entire flag selects Part 1 storage. Values `0`, `1` and `2` mean
raw, zlib and Zstandard respectively. Zstandard sections contain one frame
followed by zero padding to 4096 bytes. Padding can make the stored size
equal to or greater than the decoded size.

```rust,no_run
use rsb_archive::{Rsb, unpack_rsg_bytes_with_profile};
use std::fs::File;

fn main() -> rsb_archive::Result<()> {
    let mut archive = Rsb::open(File::open("main.rsb")?)?;
    let packets = archive.read_rsg_info()?;
    let profile = archive.rsg_profile(&packets)?;
    for packet in packets {
        let raw = archive.extract_packet(&packet)?;
        let files = unpack_rsg_bytes_with_profile(&raw, profile)?;
        println!("{} has {} entries", packet.name, files.len());
    }
    Ok(())
}
```

`RsgProfile::detect_known` checks representative texture frames, a raw
flag-2 RTON v1 manifest and a bounded equal-length zlib section. `None` signals
an ambiguous bundle, for example after removing its last texture and manifest.
Carry the source profile through a save or request an explicit choice.
`RsgProfile::detect` defaults to Standard when ambiguous. Async readers can use
`RsgProfile::detection` and each probe's packet index, range and profile.
For a fixed header, call `RsgHeader::read_from(reader)?.with_profile(profile)?`.
Use `section.codec` to distinguish raw, zlib and Zstandard data.

A standalone flag-2 RSG with only ordinary files is ambiguous. Automatic
reads default to standard storage without a positive marker. Use
`unpack_rsg_with_profile` or `unpack_rsg_bytes_with_profile` for known China
packets. Use `pack_rsg_with_profile` and `RsbArchiveEdit::prepare_with_profile`
for writes. `rebuild_rsb` detects the source profile, and
`rebuild_rsb_with_profile` accepts an explicit choice.

## Preserve layout during edits

`rebuild_rsb` and `rebuild_rsb_with_profile` use the source directory’s case
and separator conventions for both dictionaries. To prepare edits separately,
use `RsbResourceKeys::new(&index)` and `RsbArchiveEdit::prepare_indexed`.
Standalone packers write the keys supplied by the caller.

Full unpacking returns files in physical order. Keep ordinary files in that
order and append new ones. Packing orders textures by local ID. The file
dictionary remains sorted by key. An archive edit copies untouched packets
directly, so they keep their original compressed bytes.

Use `PtxFormat::rsb_pitch(width, pitch)` after resolving the platform format.
Zero requests a default. Linear rows retain valid padding. For 64 pixels,
ASTC 5×5 uses 208, PVRTC4 uses 32 and iOS PVRTC4 + A8 uses 256. Code 30
can also represent ETC1 palette data, which has no such PVRTC rule.

## Read a single RSG entry

Use `RsgDirectory::from_packet` for an in-memory packet. For a file or
a browser Blob, read the header and fetch only its directory.

```rust,no_run
use rsb_archive::{RsgDirectory, RsgHeader};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

fn main() -> rsb_archive::Result<()> {
    let mut file = File::open("data.rsg")?;
    let size = file.metadata()?.len() as usize;
    let header = RsgHeader::read_from(&mut file)?;
    let range = header.directory_range(size)?;
    file.seek(SeekFrom::Start(range.start as u64))?;
    let mut table = vec![0; range.len()];
    file.read_exact(&mut table)?;
    let directory = RsgDirectory::parse(&header, &table)?;
    let entry = directory.find("DATA/CONFIG.RTON")?;
    let bytes = entry.read_file(&mut file, 0, size, &header)?;
    assert_eq!(bytes.len(), entry.size as usize);
    Ok(())
}
```

For an embedded packet, add its base offset to the directory seek and pass
that base to `read_file`. Flat files use a direct range. For repeated reads
in a compressed partition, decode it once with `RsgSection::decode` and
use `RsgEntry::bytes` for each file.

## Edit an existing RSB

`rebuild_rsb` copies unedited packets byte-for-byte and rebuilds only the
packets supplied through `RsbArchiveEdit`. It also writes new resource and RSG
path dictionaries, packet offsets, auto-pool sizes, and optional fixed-index
PTX metadata:

```rust,no_run
use rsb_archive::{
    Rsb, RsbArchiveEdit, RsgHeader, RsgPacketEdit, rebuild_rsb, unpack_rsg,
};
use std::io::Cursor;

fn replace_first_file(source: &[u8]) -> rsb_archive::Result<Vec<u8>> {
    let mut archive = Rsb::open(Cursor::new(source))?;
    let info = archive.read_rsg_info()?.remove(0);
    let raw = archive.extract_packet(&info)?;
    let header = RsgHeader::read_from(&mut Cursor::new(&raw))?;
    let mut files = unpack_rsg(&mut Cursor::new(raw))?;
    let original_paths = files.iter().map(|file| file.path.clone()).collect();
    files[0].data = b"replacement data".to_vec();

    rebuild_rsb(
        source,
        &RsbArchiveEdit {
            packets: vec![RsgPacketEdit {
                packet_index: 0,
                original_paths,
                name: info.name,
                version: header.version,
                compression_flags: header.flags,
                files,
            }],
            ptx_infos: None,
            ..Default::default()
        },
    )
}
```

Part-1 textures can be added or removed. Local IDs in each edited packet must
remain contiguous from zero, and `RsbArchiveEdit::ptx_infos` must contain the
complete resized global metadata table. The rebuild recalculates every packet's
PTX count and global begin index. Dimensions, format, pitch, additional byte
count, and scale are stored in the same table.

Complete RSG additions use `RsgPacketAddition`, optionally with an
`RsgPacketGroup` placement, while `RsbArchiveEdit::removed_packets` contains
original packet indices to delete. New RSG packets may contain Part-1 textures
when their metadata is included at the end of `ptx_infos`. Removing a complete
original RSG also removes its global Part-1 metadata range automatically and
reindexes the remaining packet, texture, resource, autopool, and composite
records. A custom `ptx_infos` table is only required when the same rebuild also
adds textures or otherwise changes retained packet texture counts.

### Plan a streaming save

Call `RsbHeader::metadata_length` to validate the source prefix. Use
`RsbArchiveEdit::prepare` to encode edits once, or describe existing
packed bytes with `PackedRsgInfo::from_packet`. A `RsgPlanEdit` with
`payload: None` changes only the packet name. Pass the metadata prefix,
source length and edits to `RsbSavePlan::build`. Write the plan to a
separate destination using `write_to`. A browser can assemble the same
ranges and packed slots as Blob slices, including each part's `padding()`.

Validate names before editing. The dictionary stores one byte per
character and reserves zero as its terminator. `validate_dictionary_name`
rejects characters outside that range. `validate_packet_name` also checks
the derived AutoPool and optional simple group names.

## Compression helpers

```rust
use rsb_archive::{
    compress_rsg_zlib, compress_zlib_with_level, decompress_zlib_exact,
};

let source = b"PopCap resource data";

// A regular zlib-wrapped DEFLATE stream.
let stream = compress_zlib_with_level(source, 9)?;
assert_eq!(decompress_zlib_exact(&stream, source.len())?, source);

// The RSG representation, zero-padded to a 4096-byte boundary.
let stored_section = compress_rsg_zlib(source)?;
assert_eq!(decompress_zlib_exact(&stored_section, source.len())?, source);

# Ok::<(), rsb_archive::RsbError>(())
```

Set `RSB_ARCHIVE_REAL_SAMPLE` to a standard zlib bundle and
`RSB_ARCHIVE_CHINA_SAMPLE` to a China v4 bundle containing Zstandard textures.
The real-file tests skip any sample that is unavailable.

```sh
RSB_ARCHIVE_REAL_SAMPLE=/path/to/main.rsb \
RSB_ARCHIVE_CHINA_SAMPLE=/path/to/china/config.rsb \
    cargo test -p rsb-archive --all-features --test real_rsb -- --nocapture
```

## Encode an ASTC PTX payload

```rust,no_run
use image::RgbaImage;
use rsb_archive::{AstcQuality, PtxEncoder, Rgba8Surface};

fn encode(image: &RgbaImage) -> rsb_archive::Result<Vec<u8>> {
    PtxEncoder::encode_astc_rgba8(
        Rgba8Surface::from_image(image),
        4,
        4,
        AstcQuality::MEDIUM,
    )
}
```

The CPU codec supports all 14 two-dimensional LDR footprints. Decoding
uses linear UNORM8 interpolation. Encoding searches weight grids, color
endpoint formats, separate weight planes and up to four partitions.
Large native images use independent block rows. WebAssembly uses the same
encoder on the calling thread.

`AstcQuality` accepts the `0..=100` range used by Twinning. The six presets
expand the search from `FASTEST` to `EXHAUSTIVE`. The default is `MEDIUM`.
Simple blocks can produce identical bytes at several presets.

## Replace an ASTC sprite

Pass a parsed atlas and the top-left pixel coordinates. The returned PTX
keeps all non-intersecting blocks and unchanged decoded blocks byte-for-byte.
Only pixels sharing a modified block can incur additional compression loss.

```rust,no_run
use rsb_archive::{AstcQuality, PtxEncoder, PtxPayload, PtxResult, Rgba8Surface};

fn replace(atlas: &PtxPayload<'_>, sprite: Rgba8Surface<'_>) -> PtxResult<Vec<u8>> {
    PtxEncoder::replace_astc_region(atlas, 10, 15, sprite, AstcQuality::MEDIUM)
}
```

## Encode a PVRTC PTX payload

```rust,no_run
use image::RgbaImage;
use rsb_archive::{Rgba8Surface, encode_pvrtc_4bpp_rgba8};

fn encode(image: &RgbaImage) -> rsb_archive::Result<Vec<u8>> {
    encode_pvrtc_4bpp_rgba8(Rgba8Surface::from_image(image), true)
}
```

The second argument controls whether alpha participates in the PVRTC endpoint
and modulation search. `PtxEncoder` disables it automatically for the
PVRTC+A8 format because that format stores an independent uncompressed alpha
plane. Width and height must each be powers of two and at least four pixels.

The PvZ2 China PTX format codes follow Twinning's conversion map:

| PTX code | ASTC footprint |
| --- | --- |
| `160` | `4x4` |
| `161` | `5x5` |
| `162` | `6x6` |
| `163` | `8x8` |

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE).
