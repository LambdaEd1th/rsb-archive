# rsb-archive

`rsb-archive` is a Rust library for reading and writing PopCap/PvZ2 RSB bundles,
packing and unpacking their RSG packets, and decoding or encoding embedded PTX
textures.

It is an independent format crate: applications can depend on it without the
Toolkit UI, a CLI, or an aggregate SDK.

## Features

- Read RSB headers, path dictionaries, packet records, composites, AutoPools, PTX
  metadata, and resource descriptions.
- Represent the RSB/RSG Magic values as the semantic `rsb1`/`rsgp` FourCCs and
  encode them as little-endian `u32` values (`1bsr`/`pgsr` on disk).
- Write RSB metadata sections and extract embedded RSG packets.
- Rebuild an existing RSB after adding, replacing, deleting, renaming, or
  recompressing files in its RSG packets while preserving unknown metadata and
  rewriting the resource/RSG indexes.
- Add, remove, rename or replace RSG packets. Keep packet and pool indices
  independent, including when multiple packets share one AutoPool.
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
  with its separate alpha planes, PVRTC1 at 2 and 4 bpp, and separate A8
  planes for PVRTC1 RGB and BGRA8.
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
and differential modes with the same integer error metric. PVRTC1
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
grayscale plane. Preserve `extra_word_10` and `extra_word_14` as the raw
words at +0x10 and +0x14 when present. China v4 tables can store `(100, 0)`
for both ASTC and linear textures. Only interpret a field as an alpha length
when the source layout defines it that way.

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
            extra_word_10: None,
            extra_word_14: None,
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
If an edit grows a palette, update `extra_word_10` from the encoded alpha
length only on layouts that store that length. Preserve `extra_word_14`.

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

### Packet, group and pool indices

The path and packet dictionaries contain `PacketIndex` values. The composite
name dictionary contains `CompositeIndex` values. `RsgRecord::pool_index`
selects a pool, whose `slot_count` controls the number of runtime slots.
`CompositeMember::matches` applies two filters. Zero matches any value.

For extended iOS records the default readers use the texture count and first
index at +0xC4 and +0xC8 and the group member count at +0x480. Use
`TableLayout::EndRelative` with the explicit layout readers for variants
that place these fields at the end. Structural edits require standard strides.

`read_resource_index` reads just the outer dictionary. When it is absent
or empty, `read_directory_index(&packets, source_len)` recovers paths from
the RSG directories without decompressing the file data.

## Pack and unpack an RSG

```rust,no_run
use rsb_archive::{TextureEntryInfo, UnpackedFile, pack_rsg, unpack_rsg};
use std::io::Cursor;

fn main() -> rsb_archive::Result<()> {
    let files = vec![UnpackedFile {
        path: "IMAGES/EXAMPLE.PTX".into(),
        data: vec![0; 16],
        texture: Some(TextureEntryInfo {
            local_texture_index: 0,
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

`RsgHeader::PARSED_PREFIX_SIZE` is 80 bytes. The iOS v4 information area
needs at least 92 bytes. Use `directory_range` to locate the actual directory.

`pack_rsg` uses the standard two-bit compression flags. A compressed general
section includes a padded zlib stream even when empty. Empty texture sections
have no stream. RSG zlib uses level 9. The generic `compress_zlib` helper
continues to use level 6.

| Flag | General | Texture |
| --- | --- | --- |
| `0` | raw | raw |
| `1` | raw | zlib |
| `2` | zlib | raw |
| `3` | zlib | zlib |

### PvZ2 China v4

Resolve the profile once per archive. In `RsgProfile::China`, the general section is raw
and the entire flag selects texture storage. Values `0`, `1` and `2` mean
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
packets. Use `pack_rsg_with_profile` and `RsbArchiveEdit::prepare_indexed`
for writes. `rebuild_rsb` detects the source profile, and
`rebuild_rsb_with_profile` accepts an explicit choice.

## Preserve layout during edits

`rebuild_rsb` and `rebuild_rsb_with_profile` use the source directory’s case
and separator conventions for both dictionaries. To prepare edits separately,
use `RsbResourceKeys::new(&index)` and `RsbArchiveEdit::prepare_indexed`.
For empty dictionaries new names default to ASCII uppercase and new paths
use backslashes. New paths must fit in 1023 single-byte characters.
Standalone packers write the keys supplied by the caller.

Full unpacking returns files in physical order. Keep ordinary files in that
order and append new ones. Packing orders textures by local ID. The file
dictionary remains sorted by key. An archive edit copies untouched packets
directly, so they keep their original compressed bytes.

Use `PtxFormat::rsb_pitch(width, pitch)` after resolving the platform format.
Zero requests a default. Linear rows retain valid padding. For 64 pixels,
ASTC 5×5 uses 208, PVRTC1 2 bpp uses 16, PVRTC1 4 bpp uses 32 and iOS
codes 148 and 149 use 256. Code 30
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
path dictionaries, packet offsets, AutoPool capacities and PTX metadata.
This example replaces a general file in the first packet.

```rust,no_run
use rsb_archive::{
    Rsb, RsbArchiveEdit, RsbError, RsgHeader, RsgPacketEdit, rebuild_rsb_with_profile,
    unpack_rsg_bytes_with_profile,
};
use std::io::Cursor;

fn replace_first_file(source: &[u8]) -> rsb_archive::Result<Vec<u8>> {
    let mut archive = Rsb::open(Cursor::new(source))?;
    let rows = archive.read_rsg_info()?;
    let profile = archive.rsg_profile(&rows)?;
    let info = rows.first().ok_or_else(|| RsbError::Other("no packets".into()))?;
    let raw = archive.extract_packet(info)?;
    let header = RsgHeader::read_from(&mut &raw[..])?.with_profile(profile)?;
    let mut files = unpack_rsg_bytes_with_profile(&raw, profile)?;
    let original_paths = files.iter().map(|file| file.path.clone()).collect();
    let file = files.iter_mut().find(|f| f.texture.is_none())
        .ok_or_else(|| RsbError::Other("no general file".into()))?;
    file.data = b"replacement data".to_vec();

    rebuild_rsb_with_profile(
        source,
        &RsbArchiveEdit {
            packets: vec![RsgPacketEdit {
                packet_index: 0,
                original_paths,
                name: info.name.clone(),
                version: header.version,
                compression_flags: header.flags,
                files,
            }],
            ..Default::default()
        },
        profile,
    )
}
```

Use `RsgRecord::global_texture_index(local)` to resolve each texture within
its own packet. Validate incoming dimensions, pitch and bytes against
`RsbPtxInfo::validate_texture`. Supply a matching packet and the complete
`ptx_infos` table when changing a layout or adding textures. Local IDs must
be contiguous from zero. An unknown format can pass through unchanged.

Use `RsgPacketAddition` with an optional `RsgPacketGroup` to append a packet.
`removed_packets` contains original row numbers. Rebuilding remaps surviving
references and drops the removed packet's texture range. Shared pools keep
their names, slot counts and reserved capacities and can grow as needed.

### Plan a streaming save

Call `RsbHeader::validated_metadata_len` to validate the source prefix. Use
`RsbArchiveEdit::prepare_indexed` to encode edits once, or describe existing
packed bytes with `PackedRsgInfo::from_packet`. A `RsgPlanEdit` with
`payload: None` changes only the packet name. Pass the metadata prefix,
source length and edits to `RsbSavePlan::build`. Write the plan to a
separate destination using `write_to`. A browser can assemble the same
ranges and `payload_slot` values as Blob slices, including `padding()`.

When a nonempty source lacks a path table, pass the complete original
directory index as `RsbPlanEdit::directory_index` for content or structural
edits. The planner retains the `0xFFFFFFFF` omission marker or reconstructs
an ordinary empty table in full. For opaque textures, `TextureCopies::track`
and `annotate` identify verified copies across edits. `rebuild_rsb` handles
both cases automatically.

Validate names before editing. The dictionary stores one byte per
character and reserves zero as its terminator. `validate_dictionary_name`
rejects characters outside that range. `validate_packet_name` also checks
the derived AutoPool and optional simple group names. Feed pending changes
to `PacketNames::validate` with `Rsb::read_name_tables` for the same checks
as a save. Renames follow a matching one-member `_CompositeShell`. An
independent group or dictionary alias keeps its own name.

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
plane. Dimensions must be powers of two. The 4 bpp codec accepts dimensions
from 4×4. Use `encode_pvrtc_2bpp_rgba8` for 2 bpp, starting at 16×8.

| iOS code | Resolved format | Stored data |
| --- | --- | --- |
| 30 | `Pvrtc1Rgba4Bpp` | 4 bpp color with alpha |
| 31 | `Pvrtc1Rgba2Bpp` | 2 bpp color with alpha |
| 148 | `Pvrtc1Rgb4BppA8` | 4 bpp RGB followed by A8 |
| 149 | `Bgra8A8` | Tight BGRA8 followed by A8 |

For 149, the separate plane supplies opacity. Encoding a new image sets
the embedded alpha to 255. Region edits preserve the original embedded
bytes. Both 31 and 149 are based on client layout evidence and synthetic
tests. Code 150 remains unresolved because the clients disagree on its size.

The PvZ2 China PTX format codes follow Twinning's conversion map:

| PTX code | ASTC footprint |
| --- | --- |
| `160` | `4x4` |
| `161` | `5x5` |
| `162` | `6x6` |
| `163` | `8x8` |

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE).
