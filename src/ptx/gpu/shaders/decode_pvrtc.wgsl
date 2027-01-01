struct Params {
    width: u32,
    height: u32,
    alpha_offset: u32,
    block_width: u32,
    blocks_x: u32,
    blocks_y: u32,
    output_stride_words: u32,
    alpha_mode: u32,
}

@group(0) @binding(0) var<storage, read> packets: array<vec2<u32>>;
@group(0) @binding(1) var<storage, read_write> output_pixels: array<u32>;
@group(0) @binding(2) var<uniform> params: Params;

fn read_byte(offset: u32) -> u32 {
    let packet = packets[offset >> 3u];
    let word = select(packet.x, packet.y, (offset & 4u) != 0u);
    return (word >> ((offset & 3u) * 8u)) & 0xffu;
}

// A checkerboard gets its missing weight from neighboring stored samples.
// Each neighbor can have a different mode, even across the texture seam.
fn stored_2bpp(x: u32, y: u32) -> i32 {
    let word = packets[morton_rect((x / 8u) & (params.blocks_x - 1u), (y / 4u) & (params.blocks_y - 1u))];
    let pos = (y & 3u) * 8u + (x & 7u);
    if ((word.y & 1u) == 0u) { return i32((word.x >> pos) & 1u) * 8; }
    let shift = pos & 30u;
    var code = (word.x >> shift) & 3u;
    if (shift == 0u || (shift == 20u && (word.x & 1u) != 0u)) {
        code = (code >> 1u) * 3u;
    }
    return vec4<i32>(0, 3, 5, 8)[code];
}

fn weight_2bpp(x: u32, y: u32, word: vec2<u32>) -> i32 {
    if ((word.y & 1u) == 0u || ((x ^ y) & 1u) == 0u) { return stored_2bpp(x, y); }
    let horizontal = stored_2bpp(x - 1u, y) + stored_2bpp(x + 1u, y);
    let vertical = stored_2bpp(x, y - 1u) + stored_2bpp(x, y + 1u);
    if ((word.x & 1u) == 0u) { return (horizontal + vertical + 2) / 4; }
    return (select(horizontal, vertical, (word.x & 0x100000u) != 0u) + 1) / 2;
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let block_x = gid.x / params.block_width;
    let block_y = gid.y / 4u;
    let local_x = gid.x & (params.block_width - 1u);
    let local_y = gid.y & 3u;
    let mask_x = params.blocks_x - 1u;
    let mask_y = params.blocks_y - 1u;
    let offset_x = select(0xffffffffu, 0u, local_x >= params.block_width / 2u);
    let offset_y = select(0xffffffffu, 0u, local_y >= 2u);
    let x0 = (block_x + offset_x) & mask_x;
    let y0 = (block_y + offset_y) & mask_y;
    let x1 = (x0 + 1u) & mask_x;
    let y1 = (y0 + 1u) & mask_y;
    let words = vec4<u32>(
        packets[morton_rect(x0, y0)].y, packets[morton_rect(x1, y0)].y,
        packets[morton_rect(x0, y1)].y, packets[morton_rect(x1, y1)].y,
    );
    let factors = bilinear_factors(local_x, local_y);
    let ca = interpolate(words, factors, true);
    let cb = interpolate(words >> vec4<u32>(16u), factors, false);

    let packet = packets[morton_rect(block_x, block_y)];
    var punch = false;
    var w = 0;
    if (params.block_width == 8u) {
        w = weight_2bpp(gid.x, gid.y, packet);
    } else {
        let modulation = (packet.x >> ((local_y * 4u + local_x) * 2u)) & 3u;
        let mode = (packet.y & 1u) != 0u;
        let weights = select(vec4<i32>(0, 3, 5, 8), vec4<i32>(0, 4, 4, 8), mode);
        w = weights[modulation];
        punch = mode && modulation == 2u;
    }
    let color = (ca * (8 - w) + cb * w) / 8;
    var alpha = select(color.a, 0, punch);
    if (params.alpha_mode == 1u) {
        alpha = i32(read_byte(params.alpha_offset + gid.y * params.width + gid.x));
    }
    output_pixels[gid.y * params.output_stride_words + gid.x] =
        u32(clamp(color.r, 0, 255))
        | (u32(clamp(color.g, 0, 255)) << 8u)
        | (u32(clamp(color.b, 0, 255)) << 16u)
        | (u32(clamp(alpha, 0, 255)) << 24u);
}
