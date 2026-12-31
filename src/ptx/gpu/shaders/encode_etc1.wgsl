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
@group(0) @binding(1) var<storage, read_write> output_blocks: array<vec2<u32>>;
@group(0) @binding(2) var<uniform> params: Params;

fn unpack(pixel: u32) -> vec3<i32> {
    if (params.flags == 2u) {
        let alpha = i32((pixel >> 24u) & 0xffu);
        return vec3<i32>(alpha);
    }
    return vec3<i32>(i32(pixel & 0xffu), i32((pixel >> 8u) & 0xffu), i32((pixel >> 16u) & 0xffu));
}

// Row-major input and column-major selectors, matching codec/etc1/fit.rs.
var<private> pixels: array<vec3<i32>, 16>;
struct Fit {
    header: u32,
    selectors: u32,
    error: u32,
}

fn pixel_index(flip: bool, side: u32, i: u32) -> u32 {
    return select(4u * (i / 2u) + 2u * side + i % 2u, i + 8u * side, flip);
}

fn fit_half(flip: bool, side: u32, base: vec3<i32>) -> Fit {
    var best = Fit(0u, 0u, 0xffffffffu);
    for (var table = 0u; table < 8u; table += 1u) {
        var error = 0u;
        var bits = 0u;
        let modifiers = MODIFIERS[table];
        for (var i = 0u; i < 8u; i += 1u) {
            let idx = pixel_index(flip, side, i);
            let pixel = pixels[idx];
            var minimum = 0xffffffffu;
            var choice = 0u;
            for (var s = 0u; s < 4u; s += 1u) {
                let magnitude = modifiers[s & 1u];
                let delta = select(magnitude, -magnitude, s >= 2u);
                let candidate = clamp(base + vec3<i32>(delta), vec3<i32>(0), vec3<i32>(255));
                let d = pixel - candidate;
                let distance = u32(dot(d, d));
                if (distance < minimum) {
                    minimum = distance;
                    choice = s;
                }
            }
            error += minimum;
            if (error >= best.error) { break; }
            let offset = (idx % 4u) * 4u + idx / 4u;
            bits |= ((choice & 1u) | ((choice >> 1u) << 16u)) << offset;
        }
        if (error < best.error) {
            best = Fit(table << (5u - side * 3u), bits, error);
            if (error == 0u) { break; }
        }
    }
    return best;
}

fn fit_split(flip: bool) -> Fit {
    var a = vec3<i32>(0);
    var b = vec3<i32>(0);
    for (var i = 0u; i < 8u; i += 1u) {
        a += pixels[pixel_index(flip, 0u, i)];
        b += pixels[pixel_index(flip, 1u, i)];
    }
    var best = Fit(0u, 0u, 0xffffffffu);
    for (var mode = 0u; mode < 2u; mode += 1u) {
        let differential = mode == 0u;
        let levels = select(15, 31, differential);
        let first = (a * levels + vec3<i32>(1020)) / 2040;
        let second = (b * levels + vec3<i32>(1020)) / 2040;
        let delta = second - first;
        if (differential && (any(delta < vec3<i32>(-4)) || any(delta > vec3<i32>(3)))) {
            continue;
        }
        let field = vec3<u32>(select(first * 16 + second, first * 8 + (delta & vec3<i32>(7)), differential));
        let header = (field.r << 24u) | (field.g << 16u) | (field.b << 8u)
            | select(0u, 2u, differential) | select(0u, 1u, flip);
        let base_a = select(first * 17, first * 8 + first / 4, differential);
        let base_b = select(second * 17, second * 8 + second / 4, differential);
        let left = fit_half(flip, 0u, base_a);
        if (left.error >= best.error) { continue; }
        let right = fit_half(flip, 1u, base_b);
        let error = left.error + right.error;
        if (error < best.error) {
            best = Fit(header | left.header | right.header, left.selectors | right.selectors, error);
            if (error == 0u) { break; }
        }
    }
    return best;
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.blocks_x || gid.y >= params.blocks_y) { return; }
    for (var i = 0u; i < 16u; i += 1u) {
        let x = min(gid.x * 4u + i % 4u, params.width - 1u);
        let y = min(gid.y * 4u + i / 4u, params.height - 1u);
        pixels[i] = unpack(input_pixels[y * params.width + x]);
    }
    var best = fit_split(false);
    if (best.error != 0u) {
        let other = fit_split(true);
        if (other.error < best.error) { best = other; }
    }
    let index = params.output_offset_words / 2u + gid.y * params.blocks_x + gid.x;
    output_blocks[index] = vec2<u32>(byte_swap(best.header), byte_swap(best.selectors));
}
