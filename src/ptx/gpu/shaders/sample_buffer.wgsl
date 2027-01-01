@group(0) @binding(0) var<storage, read> source: array<u32>;

fn read_pixel(x: i32, y: i32) -> vec4<f32> {
    let color = source[u32(y) * p.src_w + u32(x)];
    return vec4<f32>((vec4<u32>(color) >> vec4<u32>(0u, 8u, 16u, 24u)) & vec4<u32>(255u));
}
