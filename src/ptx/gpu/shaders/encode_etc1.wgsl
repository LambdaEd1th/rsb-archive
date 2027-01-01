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
// Keep each packed row in a register and replicate the final edge pixel.
var<private> row0: vec4<u32>;
var<private> row1: vec4<u32>;
var<private> row2: vec4<u32>;
var<private> row3: vec4<u32>;

fn load_row(x: u32, y: u32) -> vec4<u32> {
    let start = min(y, params.height - 1u) * params.width;
    let last = params.width - 1u;
    return vec4<u32>(
        input_pixels[start + x],
        input_pixels[start + min(x + 1u, last)],
        input_pixels[start + min(x + 2u, last)],
        input_pixels[start + min(x + 3u, last)],
    );
}

fn pixel_at(index: u32) -> vec3<i32> {
    let upper = select(row0, row1, (index & 4u) != 0u);
    let lower = select(row2, row3, (index & 4u) != 0u);
    return unpack(select(upper, lower, index >= 8u)[index & 3u]);
}

struct Fit {
    header: u32,
    selectors: u32,
    error: u32,
}

fn pixel_index(flip: bool, side: u32, i: u32) -> u32 {
    return select(4u * (i / 2u) + 2u * side + i % 2u, i + 8u * side, flip);
}

fn fit_half(flip: bool, side: u32, base: vec3<i32>) -> Fit {
    var best = vec2<u32>(0u);
    var best_error = 0xffffffffu;
    for (var table = 0u; table < 8u; table += 1u) {
        var error = 0u;
        var bits = 0u;
        let modifiers = etc_modifiers(table);
        for (var i = 0u; i < 8u; i += 1u) {
            let idx = pixel_index(flip, side, i);
            let pixel = pixel_at(idx);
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
            if (error >= best_error) { break; }
            let offset = (idx % 4u) * 4u + idx / 4u;
            bits |= ((choice & 1u) | ((choice >> 1u) << 16u)) << offset;
        }
        if (error < best_error) {
            best = vec2<u32>(table << (5u - side * 3u), bits);
            best_error = error;
            if (error == 0u) { break; }
        }
    }
    return Fit(best.x, best.y, best_error);
}

fn fit_split(flip: bool) -> Fit {
    var a = vec3<i32>(0);
    var b = vec3<i32>(0);
    for (var i = 0u; i < 8u; i += 1u) {
        a += pixel_at(pixel_index(flip, 0u, i));
        b += pixel_at(pixel_index(flip, 1u, i));
    }
    var best = vec2<u32>(0u);
    var best_error = 0xffffffffu;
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
        if (left.error >= best_error) { continue; }
        let right = fit_half(flip, 1u, base_b);
        let error = left.error + right.error;
        if (error < best_error) {
            best = vec2<u32>(header | left.header | right.header, left.selectors | right.selectors);
            best_error = error;
            if (error == 0u) { break; }
        }
    }
    return Fit(best.x, best.y, best_error);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.blocks_x || gid.y >= params.blocks_y) { return; }
    let origin = gid.xy * 4u;
    row0 = load_row(origin.x, origin.y);
    row1 = load_row(origin.x, origin.y + 1u);
    row2 = load_row(origin.x, origin.y + 2u);
    row3 = load_row(origin.x, origin.y + 3u);
    let first = fit_split(false);
    var best = vec2<u32>(first.header, first.selectors);
    if (first.error != 0u) {
        let other = fit_split(true);
        if (other.error < first.error) { best = vec2<u32>(other.header, other.selectors); }
    }
    let index = params.output_offset_words / 2u + gid.y * params.blocks_x + gid.x;
    output_blocks[index] = vec2<u32>(byte_swap(best.x), byte_swap(best.y));
}
