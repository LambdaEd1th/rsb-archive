// One workgroup per 128-bit ASTC LDR block. Rust validates the headers and
// builds the tables once per footprint (codec/astc/gpu.rs).
struct Params {
    width: u32, height: u32, bw: u32, bh: u32,
    cols: u32, stride: u32, partitions: u32, ldr_endpoints: u32,
}

struct Tables {
    modes: array<u32, 2048>,
    colors: array<u32, 1280>,
    weights: array<u32, 12>,
    trits: array<u32, 256>,
    quints: array<u32, 128>,
    tail: array<u32>,
}

@group(0) @binding(0) var<storage, read> blocks: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> pixels: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;
@group(0) @binding(3) var<storage, read> tables: Tables;

// Up to 18 endpoint values. Zero padding permits an eight-value read for
// the last partition even when its endpoint mode uses fewer channels.
var<workgroup> values: array<i32, 24>;
var<workgroup> weights: array<u32, 64>;
var<workgroup> lo: array<vec4<u32>, 4>;
var<workgroup> hi: array<vec4<u32>, 4>;

fn bits(v: vec4<u32>, pos: u32, n: u32) -> u32 {
    let i = min(3u, pos >> 5u);
    let r = pos & 31u;
    let x = v[i] >> r;
    let y = select(0u, v[min(i + 1u, 3u)] << ((32u - r) & 31u), r != 0u);
    return (x | y) & ((1u << n) - 1u);
}

fn bounded(v: vec4<u32>, pos: u32, n: u32, end: u32) -> u32 {
    return bits(v, pos, min(n, end - min(pos, end)));
}

// Decode one bounded integer, including partial groups at the end. Each
// trit group interleaves 8 bits with 5 numbers, a quint group 7 with 3.
fn sequence(v: vec4<u32>, start: u32, end: u32, q: u32, k: u32) -> u32 {
    let n = q & 15u;
    let kind = (q >> 4u) & 3u;
    var digit = 0u;
    var pos = start + n * k;
    if (kind == 1u) {
        let m = k % 5u;
        let first = start + (k / 5u) * (n * 5u + 8u);
        let a = bounded(v, first + n, 2u, end);
        let b = bounded(v, first + n * 2u + 2u, 2u, end);
        let c = bounded(v, first + n * 3u + 4u, 1u, end);
        let d = bounded(v, first + n * 4u + 5u, 2u, end);
        let e = bounded(v, first + n * 5u + 7u, 1u, end);
        let t = a | (b << 2u) | (c << 4u) | (d << 5u) | (e << 7u);
        digit = (tables.trits[t] >> (m * 2u)) & 3u;
        pos = first + n * m + (m * 8u + 4u) / 5u;
    } else if (kind == 2u) {
        let m = k % 3u;
        let first = start + (k / 3u) * (n * 3u + 7u);
        let a = bounded(v, first + n, 3u, end);
        let b = bounded(v, first + n * 2u + 3u, 2u, end);
        let c = bounded(v, first + n * 3u + 5u, 2u, end);
        let t = a | (b << 3u) | (c << 5u);
        digit = (tables.quints[t] >> (m * 3u)) & 7u;
        pos = first + n * m + (m * 7u + 2u) / 3u;
    }
    let code = bits(v, pos, n) | (digit << n);
    return tables.tail[(q >> 8u) + code];
}

fn contract(a: vec4<i32>) -> vec4<i32> {
    return vec4<i32>((a.x + a.z) >> 1u, (a.y + a.z) >> 1u, a.z, a.w);
}

fn pair(base: i32, delta: i32) -> vec2<i32> {
    return vec2<i32>((base >> 1u) | (delta & 128), ((delta >> 1u) & 31) - ((delta >> 1u) & 32));
}

fn endpoints(id: u32, offset: u32, fmt: u32) {
    let v0 = values[offset];
    let v1 = values[offset + 1u];
    let v2 = values[offset + 2u];
    let v3 = values[offset + 3u];
    let v4 = values[offset + 4u];
    let v5 = values[offset + 5u];
    let v6 = values[offset + 6u];
    let v7 = values[offset + 7u];
    var a = vec4<i32>(255, 0, 255, 255);
    var b = a;
    switch fmt {
        case 0u, 4u: {
            a = vec4<i32>(v0, v0, v0, select(255, v2, fmt == 4u));
            b = vec4<i32>(v1, v1, v1, select(255, v3, fmt == 4u));
        }
        case 1u: {
            let l = (v0 >> 2u) | (v1 & 192);
            let h = l + (v1 & 63);
            a = vec4<i32>(l, l, l, 255);
            b = vec4<i32>(h, h, h, 255);
        }
        case 5u: {
            let l = pair(v0, v1);
            let alpha = pair(v2, v3);
            a = vec4<i32>(l.x, l.x, l.x, alpha.x);
            b = a + vec4<i32>(l.y, l.y, l.y, alpha.y);
        }
        case 6u, 10u: {
            a = vec4<i32>((v0 * v3) >> 8u, (v1 * v3) >> 8u, (v2 * v3) >> 8u, select(255, v4, fmt == 10u));
            b = vec4<i32>(v0, v1, v2, select(255, v5, fmt == 10u));
        }
        case 8u, 9u, 12u, 13u: {
            a = vec4<i32>(v0, v2, v4, select(255, v6, fmt >= 12u));
            b = vec4<i32>(v1, v3, v5, select(255, v7, fmt >= 12u));
            if ((fmt & 1u) == 1u) {
                let r = pair(v0, v1);
                let g = pair(v2, v3);
                let bl = pair(v4, v5);
                let al = pair(v6, v7);
                a = vec4<i32>(r.x, g.x, bl.x, select(255, al.x, fmt == 13u));
                b = a + vec4<i32>(r.y, g.y, bl.y, select(0, al.y, fmt == 13u));
            }
            if (a.x + a.y + a.z > b.x + b.y + b.z) {
                let prev = a;
                a = contract(b);
                b = contract(prev);
            }
        }
        // Match the CPU error color for HDR endpoints in an LDR texture.
        default: {}
    }
    lo[id] = vec4<u32>(clamp(a, vec4<i32>(0), vec4<i32>(255)));
    hi[id] = vec4<u32>(clamp(b, vec4<i32>(0), vec4<i32>(255)));
}

// Infill the sparse weight grid with the ASTC fixed-point rounding rules.
fn infill(gx: u32, gy: u32, x: u32, y: u32, step: u32, plane: u32) -> u32 {
    let sx = (1024u + p.bw / 2u) / (p.bw - 1u);
    let sy = (1024u + p.bh / 2u) / (p.bh - 1u);
    let u = (x * sx * (gx - 1u) + 32u) >> 6u;
    let v = (y * sy * (gy - 1u) + 32u) >> 6u;
    let i = ((u >> 4u) + (v >> 4u) * gx) * step + plane;
    let fx = u & 15u;
    let fy = v & 15u;
    let d = (fx * fy + 8u) >> 4u;
    let a = 16u + d - fx - fy;
    let sum = weights[min(i, 63u)] * a + weights[min(i + step, 63u)] * (fx - d)
        + weights[min(i + gx * step, 63u)] * (fy - d)
        + weights[min(i + (gx + 1u) * step, 63u)] * d;
    return (sum + 8u) >> 4u;
}

@compute @workgroup_size(32)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let block = blocks[group.y * p.cols + group.x];
    let mode = tables.modes[block.x & 2047u];
    let solid = (block.x & 4095u) == 0xdfcu;
    let gx = mode & 15u;
    let gy = (mode >> 4u) & 15u;
    let dual = (mode >> 8u) & 1u;
    let weight_count = gx * gy * (1u + dual);
    let weight_bits = (mode >> 9u) & 127u;

    // The low endpoint-mode bits follow the partition seed. The high bits
    // sit just before the reversed weight stream in mixed-mode blocks.
    let parts = 1u + ((block.x >> 11u) & 3u);
    let seed = (block.x >> 13u) & 1023u;
    let base = (block.x >> 23u) & 63u;
    let mixed = parts > 1u && (base & 3u) != 0u;
    let extra = select(0u, parts * 3u - 4u, mixed);
    let high = 128u - weight_bits - extra;
    let end = high - 2u * dual;
    let split = bits(block, end, 2u);
    let cem = (base >> 2u) | (bits(block, high, extra) << 4u);
    let start = select(29u, 17u, parts == 1u);
    var index = 0u;
    var fmt = 0u;
    var count = 0u;
    for (var j = 0u; j < parts; j++) {
        var c = select(base >> 2u, (block.x >> 13u) & 15u, parts == 1u);
        if (mixed) {
            let cl = (base & 3u) - 1u + ((cem >> j) & 1u);
            c = (cl << 2u) | ((cem >> (parts + 2u * j)) & 3u);
        }
        if (j == lane) { fmt = c; }
        let length = 2u + 2u * (c >> 2u);
        // The LDR decoder emits an error color for an HDR partition. That
        // mode contributes to quantization but consumes no endpoint values.
        if (j < lane && (p.ldr_endpoints & (1u << c)) != 0u) { index += length; }
        count += length;
    }
    if (!solid) {
        let q = tables.colors[(count / 2u) * 128u + end - start];
        if (lane < count) {
            values[lane] = i32(sequence(block, start, end, q, lane));
        }
        let rev = reverseBits(block.wzyx);
        let wq = tables.weights[mode >> 16u];
        for (var k = lane; k < weight_count; k += 32u) {
            weights[k] = sequence(rev, 0u, weight_bits, wq, k);
        }
    }
    workgroupBarrier();
    if (!solid && lane < parts) {
        endpoints(lane, index, fmt);
    }
    workgroupBarrier();

    let pixel_count = p.bw * p.bh;
    let words = (pixel_count + 15u) / 16u;
    for (var i = lane; i < pixel_count; i += 32u) {
        let x = i % p.bw;
        let y = i / p.bw;
        let coord = group.xy * vec2<u32>(p.bw, p.bh) + vec2<u32>(x, y);
        if (coord.x >= p.width || coord.y >= p.height) { continue; }
        var result: u32;
        if (solid) {
            result = ((block.z >> 8u) & 255u) | ((block.z >> 16u) & 0xff00u)
                | ((block.w << 8u) & 0xff0000u) | (block.w & 0xff000000u);
        } else {
            var part = 0u;
            if (parts > 1u) {
                let addr = p.partitions + ((parts - 2u) * 1024u + seed) * words + (i >> 4u);
                part = (tables.tail[addr] >> ((i & 15u) * 2u)) & 3u;
            }
            var w = vec4<u32>(infill(gx, gy, x, y, dual + 1u, 0u));
            if (dual == 1u) { w[split] = infill(gx, gy, x, y, 2u, 1u); }
            let qv = (lo[part] * (vec4<u32>(64u) - w) + hi[part] * w) * 257u + vec4<u32>(32u);
            let c = qv >> vec4<u32>(14u);
            result = c.x | (c.y << 8u) | (c.z << 16u) | (c.w << 24u);
        }
        pixels[coord.y * p.stride + coord.x] = result;
    }
}
