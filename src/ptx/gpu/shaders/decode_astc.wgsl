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

// One invocation writes each column. Naga 31 gives workgroup arrays an
// ArrayStride that violates VUID-StandaloneSpirv-None-10684. All stored
// values are integers in 0..255, exactly representable in f32. Decoding
// and interpolation still use integer arithmetic.
var<workgroup> colors0: mat4x4f;
var<workgroup> colors1: mat2x4f;
var<workgroup> weights0: mat4x4f;
var<workgroup> weights1: mat4x4f;
var<workgroup> weights2: mat4x4f;
var<workgroup> weights3: mat4x4f;
var<workgroup> lo: mat4x4f;
var<workgroup> hi: mat4x4f;

fn bits(v: vec4<u32>, pos: u32, n: u32) -> u32 {
    let i = min(3u, pos >> 5u);
    let r = pos & 31u;
    let x = v[i] >> r;
    let y = select(0u, v[min(i + 1u, 3u)] << ((32u - r) & 31u), r != 0u);
    return (x | y) & select((1u << (n & 31u)) - 1u, 0xffffffffu, n == 32u);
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
        // Starting after the first integer's low bits, the remainder of
        // a group fits in one word (4 * 6 + 8 bits for 192 levels).
        let group = bounded(v, first + n, 4u * n + 8u, end);
        let t = (group & 3u) | ((group >> n) & 12u) | ((group >> (2u * n)) & 16u)
            | ((group >> (3u * n)) & 96u) | ((group >> (4u * n)) & 128u);
        digit = (tables.trits[t] >> (m * 2u)) & 3u;
        pos = first + n * m + (m * 8u + 4u) / 5u;
    } else if (kind == 2u) {
        let m = k % 3u;
        let first = start + (k / 3u) * (n * 3u + 7u);
        let group = bounded(v, first + n, 2u * n + 7u, end);
        let t = (group & 7u) | ((group >> n) & 24u) | ((group >> (2u * n)) & 96u);
        digit = (tables.quints[t] >> (m * 3u)) & 7u;
        pos = first + n * m + (m * 7u + 2u) / 3u;
    }
    let code = bits(v, pos, n) | (digit << n);
    return tables.tail[(q >> 8u) + code];
}

// Four adjacent integers share a column. Pad the last column so a
// partition can read its endpoints in pairs regardless of the mode.
fn column(v: vec4<u32>, start: u32, end: u32, q: u32, first: u32, count: u32) -> vec4f {
    var result = vec4f(0.0);
    for (var i = 0u; i < 4u && first + i < count; i++) {
        result[i] = f32(sequence(v, start, end, q, first + i));
    }
    return result;
}

fn color_pair(i: u32) -> vec2<i32> {
    var c: vec4f;
    if (i < 16u) { c = colors0[i >> 2u]; }
    else { c = colors1[(i - 16u) >> 2u]; }
    return vec2<i32>(select(c.xy, c.zw, (i & 2u) != 0u));
}

fn weight(i: u32) -> u32 {
    let col = (i >> 2u) & 3u;
    let row = i & 3u;
    switch i >> 4u {
        case 0u: { return u32(weights0[col][row]); }
        case 1u: { return u32(weights1[col][row]); }
        case 2u: { return u32(weights2[col][row]); }
        case 3u: { return u32(weights3[col][row]); }
        default: { return 0u; }
    }
}

fn contract(a: vec4<i32>) -> vec4<i32> {
    return vec4<i32>((a.x + a.z) >> 1u, (a.y + a.z) >> 1u, a.z, a.w);
}

fn pair(base: i32, delta: i32) -> vec2<i32> {
    return vec2<i32>((base >> 1u) | (delta & 128), ((delta >> 1u) & 31) - ((delta >> 1u) & 32));
}

fn endpoints(id: u32, offset: u32, fmt: u32) {
    let p0 = color_pair(offset);
    let p1 = color_pair(offset + 2u);
    let p2 = color_pair(offset + 4u);
    let p3 = color_pair(offset + 6u);
    var a = vec4<i32>(255, 0, 255, 255);
    var b = a;
    switch fmt {
        case 0u, 4u: {
            a = vec4<i32>(p0.x, p0.x, p0.x, select(255, p1.x, fmt == 4u));
            b = vec4<i32>(p0.y, p0.y, p0.y, select(255, p1.y, fmt == 4u));
        }
        case 1u: {
            let l = (p0.x >> 2u) | (p0.y & 192);
            let h = l + (p0.y & 63);
            a = vec4<i32>(l, l, l, 255);
            b = vec4<i32>(h, h, h, 255);
        }
        case 5u: {
            let l = pair(p0.x, p0.y);
            let alpha = pair(p1.x, p1.y);
            a = vec4<i32>(l.x, l.x, l.x, alpha.x);
            b = a + vec4<i32>(l.y, l.y, l.y, alpha.y);
        }
        case 6u, 10u: {
            let rgb = vec3<i32>(p0, p1.x);
            let scaled = (rgb * p1.y) >> vec3<u32>(8u);
            a = vec4<i32>(scaled, select(255, p2.x, fmt == 10u));
            b = vec4<i32>(rgb, select(255, p2.y, fmt == 10u));
        }
        case 8u, 9u, 12u, 13u: {
            a = vec4<i32>(p0.x, p1.x, p2.x, select(255, p3.x, fmt >= 12u));
            b = vec4<i32>(p0.y, p1.y, p2.y, select(255, p3.y, fmt >= 12u));
            if ((fmt & 1u) == 1u) {
                let r = pair(p0.x, p0.y);
                let g = pair(p1.x, p1.y);
                let bl = pair(p2.x, p2.y);
                let al = pair(p3.x, p3.y);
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
    lo[id] = vec4f(clamp(a, vec4<i32>(0), vec4<i32>(255)));
    hi[id] = vec4f(clamp(b, vec4<i32>(0), vec4<i32>(255)));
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
    let sum = weight(i) * a + weight(i + step) * (fx - d)
        + weight(i + gx * step) * (fy - d)
        + weight(i + (gx + 1u) * step) * d;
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
        // Lanes 0..15 expand up to 64 weights. Lanes 16..20 expand
        // up to 18 endpoint values from the opposite end of the block.
        let weight_lane = lane < 16u;
        let first = (lane & 15u) * 4u;
        let length = select(count, weight_count, weight_lane);
        if (first < length) {
            let color_q = tables.colors[(count / 2u) * 128u + end - start];
            let weight_q = tables.weights[mode >> 16u];
            let v = column(select(block, reverseBits(block.wzyx), weight_lane),
                select(start, 0u, weight_lane), select(end, weight_bits, weight_lane),
                select(color_q, weight_q, weight_lane), first, length);
            let col = lane & 3u;
            switch lane >> 2u {
                case 0u: { weights0[col] = v; }
                case 1u: { weights1[col] = v; }
                case 2u: { weights2[col] = v; }
                case 3u: { weights3[col] = v; }
                case 4u: { colors0[col] = v; }
                default: { colors1[0] = v; }
            }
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
            let sum = vec4<u32>(lo[part]) * (vec4<u32>(64u) - w) + vec4<u32>(hi[part]) * w;
            let c = (sum * 257u + vec4<u32>(32u)) >> vec4<u32>(14u);
            result = c.x | (c.y << 8u) | (c.z << 16u) | (c.w << 24u);
        }
        pixels[coord.y * p.stride + coord.x] = result;
    }
}
