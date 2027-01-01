struct Params {
    width: u32,
    height: u32,
    block_width: u32,
    block_height: u32,
    blocks_x: u32,
    blocks_y: u32,
    output_offset_words: u32,
    flags: u32,
}

@group(0) @binding(0) var<storage, read> input_pixels: array<u32>;
@group(0) @binding(1) var<storage, read_write> output_blocks: array<vec4<u32>>;
@group(0) @binding(2) var<uniform> params: Params;

fn unpack(pixel: u32) -> vec4<u32> {
    return vec4<u32>(pixel & 0xffu, (pixel >> 8u) & 0xffu, (pixel >> 16u) & 0xffu, pixel >> 24u);
}

fn source(origin: vec2<u32>, x: u32, y: u32) -> vec4<u32> {
    let pos = min(origin + vec2<u32>(x, y), vec2<u32>(params.width, params.height) - 1u);
    return unpack(input_pixels[pos.y * params.width + pos.x]);
}

fn distance_sq(a: vec4<u32>, b: vec4<u32>) -> f32 {
    let diff = vec4<f32>(a) - vec4<f32>(b);
    return dot(diff, diff);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.blocks_x || gid.y >= params.blocks_y) {
        return;
    }
    let index = gid.y * params.blocks_x + gid.x;
    let size = vec2<u32>(params.block_width, params.block_height);
    let origin = gid.xy * size;
    let first = source(origin, 0u, 0u);
    var high = first;
    var low = first;
    var span = 0.0;
    var binary = true;
    var changes_x = 0u;
    var changes_y = 0u;
    for (var y = 0u; y < size.y; y++) {
        var previous = source(origin, 0u, y);
        for (var x = 0u; x < size.x; x++) {
            let pixel = source(origin, x, y);
            let d = distance_sq(first, pixel);
            if (d > 0.0 && span > 0.0 && any(high != pixel)) {
                binary = false;
            }
            if (d > span) {
                span = d;
                high = pixel;
            }
            changes_x += u32(any(pixel != previous));
            if (y > 0u) {
                changes_y += u32(any(pixel != source(origin, x, y - 1u)));
            }
            previous = pixel;
        }
    }
    if (span == 0.0) {
        let c = first * 0x101u;
        output_blocks[index] = vec4<u32>(0xfffffdfcu, 0xffffffffu,
            c.r | (c.g << 16u), c.b | (c.a << 16u));
        return;
    }

    // Use actual samples for both endpoints. Independent per-channel extrema
    // would lose colors when one component rises as another falls.
    var mode = 0x42u;
    var grid = vec2<u32>(4u);
    var weight_bits = 2u;
    if (binary) {
        let along_x = changes_x >= changes_y;
        let descriptor = select(params.flags >> 16u, params.flags, along_x);
        mode = descriptor & 2047u;
        let secondary = (descriptor >> 11u) & 15u;
        weight_bits = 1u + ((descriptor >> 15u) & 1u);
        grid = select(vec2<u32>(secondary, size.y), vec2<u32>(size.x, secondary), along_x);
    } else {
        for (var y = 0u; y < size.y; y++) {
            for (var x = 0u; x < size.x; x++) {
                let pixel = source(origin, x, y);
                let d = distance_sq(high, pixel);
                if (d > span) {
                    span = d;
                    low = pixel;
                }
            }
        }
    }
    if (high.r + high.g + high.b < low.r + low.g + low.b) {
        let swap = low;
        low = high;
        high = swap;
    }
    let axis = vec4<f32>(high) - vec4<f32>(low);
    let max_code = f32((1u << weight_bits) - 1u);
    var weights = vec2<u32>(0u);
    for (var i = 0u; i < grid.x * grid.y; i++) {
        let node = vec2<u32>(i % grid.x, i / grid.x);
        let p = (node * (size - 1u) + (grid - 1u) / 2u) / (grid - 1u);
        let delta = vec4<f32>(source(origin, p.x, p.y)) - vec4<f32>(low);
        let t = clamp(dot(delta, axis) / span, 0.0, 1.0);
        let bit = i * weight_bits;
        weights[bit >> 5u] |= u32(round(t * max_code)) << (bit & 31u);
    }

    // One partition, direct RGBA (CEM 12). Forward endpoint bytes start at
    // bit 17, with at most 47 bits of weights growing from the opposite end.
    output_blocks[index] = vec4<u32>(
        mode | (12u << 13u) | (low.r << 17u) | (high.r << 25u),
        (high.r >> 7u) | (low.g << 1u) | (high.g << 9u) | (low.b << 17u) | (high.b << 25u),
        (high.b >> 7u) | (low.a << 1u) | (high.a << 9u) | reverseBits(weights.y),
        reverseBits(weights.x)
    );
}
