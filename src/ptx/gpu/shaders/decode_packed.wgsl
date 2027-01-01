// PackedPixelFormat identifies the pixel layout. Linear and 32x32 tiled
// copies of the same format share the exact same channel expansion.
struct Params {
    width: u32, height: u32, pitch: u32, bpp: u32,
    format: u32, bgra: u32, tiled: u32, stride: u32,
}

@group(0) @binding(0) var<storage, read> bytes: array<u32>;
@group(0) @binding(1) var<storage, read_write> pixels: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;

fn byte_at(offset: u32) -> u32 {
    return (bytes[offset >> 2u] >> ((offset & 3u) * 8u)) & 255u;
}

fn rgba(r: u32, g: u32, b: u32, a: u32) -> u32 {
    return r | (g << 8u) | (b << 16u) | (a << 24u);
}

fn expand3(u: u32) -> u32 {
    let n = u & 7u;
    return (n << 5u) | (n << 2u) | (n >> 1u);
}

fn expand4(u: u32) -> u32 {
    return (u & 15u) * 17u;
}

fn expand5(u: u32) -> u32 {
    let n = u & 31u;
    return (n << 3u) | (n >> 2u);
}

fn expand6(u: u32) -> u32 {
    let n = u & 63u;
    return (n << 2u) | (n >> 4u);
}

fn read_pixel(x: u32, y: u32) -> u32 {
    var offset = y * p.pitch + x * p.bpp;
    if (p.tiled != 0u) {
        let tile = (y >> 5u) * ((p.width + 31u) >> 5u) + (x >> 5u);
        offset = 2u * (tile * 1024u + (y & 31u) * 32u + (x & 31u));
    }
    let a = byte_at(offset);
    var b = 0u;
    if (p.bpp > 1u) { b = byte_at(offset + 1u); }
    let v = a | (b << 8u);
    switch p.format {
        case 0u, 208u: {
            let c = byte_at(offset + 2u);
            let d = byte_at(offset + 3u);
            return select(rgba(a, b, c, d), rgba(c, b, a, d), p.bgra != 0u || p.format == 208u);
        }
        case 149u: {
            let alpha = byte_at(p.width * p.height * 4u + y * p.width + x);
            return rgba(byte_at(offset + 2u), b, a, alpha);
        }
        case 1u: { return rgba(expand4(v >> 12u), expand4(v >> 8u), expand4(v >> 4u), expand4(v)); }
        case 2u: { return rgba(expand5(v >> 11u), expand6(v >> 5u), expand5(v), 255u); }
        case 3u: { return rgba(expand5(v >> 11u), expand5(v >> 6u), expand5(v >> 1u), 255u * (v & 1u)); }
        case 200u: { return rgba(255u, 255u, 255u, a); }
        case 201u: { return rgba(a, a, a, 255u); }
        case 202u: { return rgba(a, a, a, b); }
        case 203u: { return rgba(b, b, b, a); }
        case 204u: {
            let l = expand4(a);
            return rgba(l, l, l, expand4(a >> 4u));
        }
        case 205u: {
            let l = expand4(a >> 4u);
            return rgba(l, l, l, expand4(a));
        }
        case 206u: { return rgba(expand3(a >> 5u), expand3(a >> 2u), (a & 3u) * 85u, 255u); }
        case 207u: { return rgba(a, b, byte_at(offset + 2u), 255u); }
        case 209u: { return rgba(expand4(v >> 8u), expand4(v >> 4u), expand4(v), expand4(v >> 12u)); }
        case 210u: { return rgba(expand5(v >> 10u), expand5(v >> 5u), expand5(v), 255u * (v >> 15u)); }
        default: { return 0u; }
    }
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.width || id.y >= p.height) { return; }
    pixels[id.y * p.stride + id.x] = read_pixel(id.x, id.y);
}
