// Same layout and pixel codes as decode_packed.wgsl. Both row pitches are
// in bytes. One invocation owns an entire output word, including padding.
struct Params {
    width: u32, height: u32, pitch: u32, bpp: u32,
    format: u32, bgra: u32, tiled: u32, stride: u32,
}

@group(0) @binding(0) var<storage, read> pixels: array<u32>;
@group(0) @binding(1) var<storage, read_write> bytes: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;

fn pack_pixel(x: u32, y: u32) -> u32 {
    if (x >= p.width || y >= p.height) { return 0u; }
    let offset = y * p.stride + 4u * x;
    let shift = (offset & 3u) * 8u;
    var v = pixels[offset >> 2u] >> shift;
    if (shift != 0u) {
        v |= pixels[(offset >> 2u) + 1u] << (32u - shift);
    }
    let r = v & 255u;
    let g = (v >> 8u) & 255u;
    let b = (v >> 16u) & 255u;
    let a = v >> 24u;
    let l = (r + g + b) / 3u;
    switch p.format {
        case 149u: { return b | (g << 8u) | (r << 16u) | 0xff000000u; }
        case 0u, 208u: {
            let bgra = (v & 0xff00ff00u) | b | (r << 16u);
            return select(v, bgra, p.bgra != 0u || p.format == 208u);
        }
        case 1u: { return ((r >> 4u) << 12u) | ((g >> 4u) << 8u) | ((b >> 4u) << 4u) | (a >> 4u); }
        case 2u: { return ((r >> 3u) << 11u) | ((g >> 2u) << 5u) | (b >> 3u); }
        case 3u: { return ((r >> 3u) << 11u) | ((g >> 3u) << 6u) | ((b >> 3u) << 1u) | (a >> 7u); }
        case 200u: { return a; }
        case 201u: { return l; }
        case 202u: { return l | (a << 8u); }
        case 203u: { return a | (l << 8u); }
        case 204u: { return (a & 240u) | (l >> 4u); }
        case 205u: { return (l & 240u) | (a >> 4u); }
        case 206u: { return (r & 224u) | ((g >> 3u) & 28u) | (b >> 6u); }
        case 207u: { return v & 0xffffffu; }
        case 209u: { return ((a >> 4u) << 12u) | ((r >> 4u) << 8u) | ((g >> 4u) << 4u) | (b >> 4u); }
        case 210u: { return ((a >> 7u) << 15u) | ((r >> 3u) << 10u) | ((g >> 3u) << 5u) | (b >> 3u); }
        default: { return 0u; }
    }
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    // Dispatch rows schedule consecutive words. The pixel rows themselves
    // can start in the middle of a word.
    let words_per_row = (p.pitch - 1u) / 4u + 1u;
    if (gid.x >= words_per_row || gid.y > (arrayLength(&bytes) - 1u) / words_per_row) { return; }
    let word = gid.y * words_per_row + gid.x;
    if (word >= arrayLength(&bytes) || (p.format == 149u && word >= p.width * p.height)) { return; }

    if (p.tiled != 0u) {
        // Each 32x32 tile contains 512 pairs of little-endian u16 values.
        let tile = word / 512u;
        let columns = (p.width + 31u) / 32u;
        let x = (tile % columns) * 32u + (word % 16u) * 2u;
        let y = (tile / columns) * 32u + (word / 16u) % 32u;
        bytes[word] = pack_pixel(x, y) | (pack_pixel(x + 1u, y) << 16u);
        return;
    }
    let base = word * 4u;
    if (p.pitch % 4u == 0u && p.bpp != 3u) {
        let x = (base % p.pitch) / p.bpp;
        let y = base / p.pitch;
        var result = pack_pixel(x, y);
        if (p.bpp == 2u) { result |= pack_pixel(x + 1u, y) << 16u; }
        if (p.bpp == 1u) {
            result |= (pack_pixel(x + 1u, y) << 8u) | (pack_pixel(x + 2u, y) << 16u)
                | (pack_pixel(x + 3u, y) << 24u);
        }
        bytes[word] = result;
        return;
    }
    // A word can cross several pixels or even rows (odd pitch, RGB888).
    var result = 0u;
    for (var i = 0u; i < 4u; i++) {
        let offset = base + i;
        let column = offset % p.pitch;
        let v = pack_pixel(column / p.bpp, offset / p.pitch);
        let byte = (v >> (8u * (column % p.bpp))) & 255u;
        result |= byte << (8u * i);
    }
    bytes[word] = result;
}
