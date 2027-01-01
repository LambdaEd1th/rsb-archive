@group(0) @binding(0) var source: texture_2d<f32>;

fn read_pixel(x: i32, y: i32) -> vec4<f32> {
    // Sample a linear UNORM view. Truncate the expanded ASTC color to its
    // high byte. For 8-bit inputs this also recovers the original bytes.
    let c = textureLoad(source, vec2<i32>(x, y), 0);
    return min(floor(c * 256.0), vec4<f32>(255.0));
}
