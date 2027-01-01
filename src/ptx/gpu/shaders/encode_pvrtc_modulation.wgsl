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
@group(0) @binding(1) var<storage, read_write> packets: array<u32>;
@group(0) @binding(2) var<uniform> params: Params;

fn unpack(pixel: u32) -> vec4<i32> {
    return vec4<i32>(i32(pixel & 0xffu), i32((pixel >> 8u) & 0xffu), i32((pixel >> 16u) & 0xffu), i32(pixel >> 24u));
}

// The endpoint pass initialized every odd word. Read only those words
// while neighboring invocations write their own even modulation words.
fn endpoints(x: u32, y: u32) -> u32 {
    return packets[2u * morton_rect(x, y) + 1u];
}

fn color_a(packet: u32) -> vec4<i32> {
    let color = (packet >> 1u) & 0x3fffu;
    if (((packet >> 15u) & 1u) != 0u) {
        let r = i32(color >> 9u); let g = i32((color >> 4u) & 0x1fu); let b = i32(color & 0xfu);
        return vec4<i32>((r << 3) | (r >> 2), (g << 3) | (g >> 2), (b << 4) | b, 255);
    }
    let a = i32((color >> 11u) & 7u); let r = i32((color >> 7u) & 0xfu);
    let g = i32((color >> 3u) & 0xfu); let b = i32(color & 7u);
    return vec4<i32>((r << 4) | r, (g << 4) | g, (b << 5) | (b << 2) | (b >> 1), (a << 5) | (a << 2) | (a >> 1));
}

fn color_b(packet: u32) -> vec4<i32> {
    let color = (packet >> 16u) & 0x7fffu;
    if (((packet >> 31u) & 1u) != 0u) {
        let r = i32(color >> 10u); let g = i32((color >> 5u) & 0x1fu); let b = i32(color & 0x1fu);
        return vec4<i32>((r << 3) | (r >> 2), (g << 3) | (g >> 2), (b << 3) | (b >> 2), 255);
    }
    let a = i32((color >> 12u) & 7u); let r = i32((color >> 8u) & 0xfu);
    let g = i32((color >> 4u) & 0xfu); let b = i32(color & 0xfu);
    return vec4<i32>((r << 4) | r, (g << 4) | g, (b << 4) | b, (a << 5) | (a << 2) | (a >> 1));
}

fn dot4(a: vec4<i32>, b: vec4<i32>) -> i32 {
    return a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.blocks_x || gid.y >= params.height / 4u) {
        return;
    }
    let mask_x = params.blocks_x - 1u;
    let mask_y = params.blocks_y - 1u;
    let index = morton_rect(gid.x, params.first_block_y + gid.y);
    let two = params.block_width == 8u;
    let checker = two && (packets[2u * index + 1u] & 1u) != 0u;
    var modulation_data = packets[2u * index];
    for (var py = 0u; py < 4u; py += 1u) {
        let y0 = (params.first_block_y + gid.y + select(0xffffffffu, 0u, py >= 2u)) & mask_y;
        let y1 = (y0 + 1u) & mask_y;
        for (var px = 0u; px < params.block_width; px += 1u) {
            if (checker && ((px ^ py) & 1u) != 0u) { continue; }
            let x0 = (gid.x + select(0xffffffffu, 0u, px >= params.block_width / 2u)) & mask_x;
            let x1 = (x0 + 1u) & mask_x;
            let factor = bilinear_factors(px, py);
            let p0 = endpoints(x0, y0);
            let p1 = endpoints(x1, y0);
            let p2 = endpoints(x0, y1);
            let p3 = endpoints(x1, y1);
            var ca: vec4<i32>;
            var cb: vec4<i32>;
            var source = unpack(input_pixels[(gid.y * 4u + py) * params.width + gid.x * params.block_width + px]);
            if ((params.flags & 1u) == 0u) { source.a = 255; }
            if (two) {
                let words = vec4<u32>(p0, p1, p2, p3);
                ca = interpolate(words, factor, true);
                cb = interpolate(words >> vec4<u32>(16u), factor, false);
            } else {
                ca = color_a(p0) * factor.x + color_a(p1) * factor.y
                    + color_a(p2) * factor.z + color_a(p3) * factor.w;
                cb = color_b(p0) * factor.x + color_b(p1) * factor.y
                    + color_b(p2) * factor.z + color_b(p3) * factor.w;
                source *= 16;
            }
            let direction = cb - ca;
            let relative = source - ca;
            let projection = dot4(relative, direction) * 16;
            let length_squared = dot4(direction, direction);
            var shift = (py * 4u + px) * 2u;
            if (two) {
                let pos = py * 8u + px;
                let high = u32(projection > 8 * length_squared);
                if (!checker) {
                    modulation_data |= high << pos;
                    continue;
                }
                shift = pos & 30u;
                if (shift == 0u || (shift == 20u && (modulation_data & 1u) != 0u)) {
                    modulation_data |= high << (shift + 1u);
                    continue;
                }
            }
            var modulation = 0u;
            if (projection > 3 * length_squared) { modulation += 1u; }
            if (projection > 8 * length_squared) { modulation += 1u; }
            if (projection > 13 * length_squared) { modulation += 1u; }
            modulation_data |= modulation << shift;
        }
    }
    packets[2u * index] = modulation_data;
}
