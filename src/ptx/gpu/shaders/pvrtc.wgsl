fn spread_bits(value: u32) -> u32 {
    var result = value & 0x0000ffffu;
    result = (result | (result << 8u)) & 0x00ff00ffu;
    result = (result | (result << 4u)) & 0x0f0f0f0fu;
    result = (result | (result << 2u)) & 0x33333333u;
    result = (result | (result << 1u)) & 0x55555555u;
    return result;
}

fn morton_rect(x: u32, y: u32) -> u32 {
    let minimum = min(params.blocks_x, params.blocks_y);
    let mask = minimum - 1u;
    let low = (spread_bits(x & mask) << 1u) | spread_bits(y & mask);
    var bits = 0u;
    var extent = minimum;
    loop {
        if (extent <= 1u) { break; }
        extent >>= 1u;
        bits += 1u;
    }
    let high = select(y >> bits, x >> bits, params.blocks_x > params.blocks_y);
    return low | (high << (bits * 2u));
}

// The packet centers sit two texels inside each 4x4 tile. The four
// bilinear contributions are integers with a common denominator of 16.
fn bilinear_factors(local_x: u32, local_y: u32) -> vec4<i32> {
    let x = i32((local_x + 2u) & 3u);
    let y = i32((local_y + 2u) & 3u);
    return vec4<i32>(4 - x, x, 4 - x, x) * vec4<i32>(4 - y, 4 - y, y, y);
}
