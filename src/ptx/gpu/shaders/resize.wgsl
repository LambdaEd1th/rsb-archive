// Shared by native texture sampling and decoded RGBA buffers. Only the
// requested logical pixels are included, even for a padded source texture.
struct Params {
    width: u32, height: u32, src_w: u32, src_h: u32,
}

@group(0) @binding(1) var<storage, read_write> pixels: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;

fn weight(center: f32, i: i32, scale: f32) -> f32 {
    return max(0.0, 1.0 - abs((f32(i) - (center - 0.5)) / scale));
}

fn sample_pixel(xy: vec2<u32>) -> vec4<f32> {
    let src = vec2<u32>(p.src_w, p.src_h);
    let dst = vec2<u32>(p.width, p.height);
    if (all(src == dst)) { return read_pixel(i32(xy.x), i32(xy.y)); }

    // Match the CPU triangle filter. Normalize at each edge and accumulate
    // vertical contributions before horizontal ones, including alpha.
    let scale = vec2<f32>(src) / vec2<f32>(dst);
    let pos = (vec2<f32>(xy) + 0.5) * scale;
    let left = max(vec2<i32>(0), vec2<i32>(floor(pos - scale)));
    let right = min(vec2<i32>(src), vec2<i32>(ceil(pos + scale)));
    var sum_x = 0.0;
    var sum_y = 0.0;
    for (var x = left.x; x < right.x; x++) { sum_x += weight(pos.x, x, scale.x); }
    for (var y = left.y; y < right.y; y++) { sum_y += weight(pos.y, y, scale.y); }
    var pixel = vec4<f32>(0.0);
    for (var x = left.x; x < right.x; x++) {
        var column = vec4<f32>(0.0);
        for (var y = left.y; y < right.y; y++) {
            column += read_pixel(x, y) * (weight(pos.y, y, scale.y) / sum_y);
        }
        pixel += column * (weight(pos.x, x, scale.x) / sum_x);
    }
    return pixel;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.width || id.y >= p.height) { return; }
    let v = vec4<u32>(min(floor(sample_pixel(id.xy) + 0.5), vec4<f32>(255.0)));
    pixels[id.y * p.width + id.x] = v.x | (v.y << 8u) | (v.z << 16u) | (v.w << 24u);
}
