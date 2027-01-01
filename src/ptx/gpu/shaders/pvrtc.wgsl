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

// Adjacent word centers are four rows and either four or eight columns apart.
fn bilinear_factors(local_x: u32, local_y: u32) -> vec4<i32> {
    let width = i32(params.block_width);
    let x = i32((local_x + params.block_width / 2u) & (params.block_width - 1u));
    let y = i32((local_y + 2u) & 3u);
    return vec4<i32>(width - x, x, width - x, x) * vec4<i32>(4 - y, 4 - y, y, y);
}

// Keep RGB555 and A4 precision until the four neighbors have been filtered.
fn endpoint(word: u32, is_a: bool) -> vec4<i32> {
    if ((word & 0x8000u) != 0u) {
        let blue = select(word & 31u, (word & 30u) | ((word >> 4u) & 1u), is_a);
        return vec4<i32>(i32((word >> 10u) & 31u), i32((word >> 5u) & 31u), i32(blue), 15);
    }
    let rgb = vec3<u32>(word >> 8u, word >> 4u, word) & vec3<u32>(15u);
    let expanded = rgb * 2u + rgb / 8u;
    let blue = select(expanded.b, ((word & 14u) << 1u) | ((word >> 2u) & 3u), is_a);
    return vec4<i32>(i32(expanded.r), i32(expanded.g), i32(blue), i32((word >> 11u) & 14u));
}

fn interpolate(words: vec4<u32>, weights: vec4<i32>, is_a: bool) -> vec4<i32> {
    let sum = endpoint(words.x, is_a) * weights.x + endpoint(words.y, is_a) * weights.y
        + endpoint(words.z, is_a) * weights.z + endpoint(words.w, is_a) * weights.w;
    if (params.block_width == 8u) {
        return vec4<i32>(sum.rgb / 4 + sum.rgb / 128, sum.a / 2 + sum.a / 32);
    }
    return vec4<i32>(sum.rgb / 2 + sum.rgb / 64, sum.a + sum.a / 16);
}
