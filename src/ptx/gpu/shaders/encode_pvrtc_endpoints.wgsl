struct Params {
    width: u32,
    height: u32,
    block_width: u32,
    block_height: u32,
    blocks_x: u32,
    blocks_y: u32,
    first_block_y: u32,
    flags: u32,
}

@group(0) @binding(0) var<storage, read> input_pixels: array<u32>;
@group(0) @binding(1) var<storage, read_write> packets: array<vec2<u32>>;
@group(0) @binding(2) var<uniform> params: Params;

fn unpack(pixel: u32) -> vec4<u32> {
    return vec4<u32>(pixel & 0xffu, (pixel >> 8u) & 0xffu, (pixel >> 16u) & 0xffu, pixel >> 24u);
}

fn quantize_floor(value: u32, bits: u32) -> u32 {
    return value * ((1u << bits) - 1u) / 255u;
}

fn quantize_ceil(value: u32, bits: u32) -> u32 {
    return (value * ((1u << bits) - 1u) + 254u) / 255u;
}

fn pack_a(color: vec4<u32>) -> u32 {
    let include_alpha = (params.flags & 1u) != 0u;
    let alpha = select(7u, quantize_floor(color.a, 3u), include_alpha);
    if (alpha == 7u) {
        let packed = (quantize_floor(color.r, 5u) << 9u)
            | (quantize_floor(color.g, 5u) << 4u)
            | quantize_floor(color.b, 4u);
        return (packed << 1u) | (1u << 15u);
    }
    let packed = (alpha << 11u) | (quantize_floor(color.r, 4u) << 7u)
        | (quantize_floor(color.g, 4u) << 3u) | quantize_floor(color.b, 3u);
    return packed << 1u;
}

fn pack_b(color: vec4<u32>) -> u32 {
    let include_alpha = (params.flags & 1u) != 0u;
    let alpha = select(7u, quantize_ceil(color.a, 3u), include_alpha);
    if (alpha == 7u) {
        let packed = (quantize_ceil(color.r, 5u) << 10u)
            | (quantize_ceil(color.g, 5u) << 5u)
            | quantize_ceil(color.b, 5u);
        return (packed << 16u) | (1u << 31u);
    }
    let packed = (alpha << 12u) | (quantize_ceil(color.r, 4u) << 8u)
        | (quantize_ceil(color.g, 4u) << 4u) | quantize_ceil(color.b, 4u);
    return packed << 16u;
}

fn texel(origin: u32, x: u32, y: u32) -> vec4<u32> {
    var pixel = unpack(input_pixels[origin + y * params.width + x]);
    if ((params.flags & 1u) == 0u) { pixel.a = 255u; }
    return pixel;
}

fn squared_difference(a: vec4<u32>, b: vec4<u32>) -> u32 {
    let diff = vec4<i32>(a) - vec4<i32>(b);
    let square = vec4<u32>(diff * diff);
    return square.r + square.g + square.b + square.a;
}

// Store the mode bit in the immutable endpoint word. The second pass owns
// only the low word, avoiding races with wrapped endpoint reads.
fn mode_2bpp(origin: u32, minimum: vec4<u32>, maximum: vec4<u32>) -> vec2<u32> {
    var error = 0u;
    var horizontal = 0u;
    var vertical = 0u;
    for (var y = 0u; y < 4u; y++) {
        for (var x = 0u; x < 8u; x++) {
            let c = texel(origin, x, y);
            error += min(squared_difference(c, minimum), squared_difference(c, maximum));
            if (x > 0u) { horizontal += squared_difference(c, texel(origin, x - 1u, y)); }
            if (y > 0u) { vertical += squared_difference(c, texel(origin, x, y - 1u)); }
        }
    }
    if (error <= squared_difference(minimum, maximum)) { return vec2<u32>(0u, 0u); }
    if (horizontal * 2u < vertical) { return vec2<u32>(1u, 1u); }
    if (vertical * 2u < horizontal) { return vec2<u32>(0x100001u, 1u); }
    return vec2<u32>(0u, 1u);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.blocks_x || gid.y >= params.height / 4u) { return; }
    let origin = (gid.y * 4u) * params.width + gid.x * params.block_width;
    var minimum = vec4<u32>(255u);
    var maximum = vec4<u32>(0u);
    for (var y = 0u; y < 4u; y++) {
        for (var x = 0u; x < params.block_width; x++) {
            let color = texel(origin, x, y);
            minimum = min(minimum, color);
            maximum = max(maximum, color);
        }
    }
    var word = vec2<u32>(0u, pack_a(minimum) | pack_b(maximum));
    if (params.block_width == 8u) { word |= mode_2bpp(origin, minimum, maximum); }
    packets[morton_rect(gid.x, params.first_block_y + gid.y)] = word;
}
