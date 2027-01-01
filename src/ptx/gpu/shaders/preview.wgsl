struct PreviewUniform {
    scale: vec2<f32>,
    logical_size: vec2<f32>,
}

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var<uniform> preview: PreviewUniform;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    // Two triangles with shared top-left and bottom-right corners.
    let u = select(0.0, 1.0, index == 1u || index >= 4u);
    let v = select(0.0, 1.0, index < 2u || index == 4u);
    let xy = vec2<f32>(2.0 * u - 1.0, 1.0 - 2.0 * v) * preview.scale;
    return VertexOutput(vec4<f32>(xy, 0.0, 1.0), vec2<f32>(u, v));
}

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // Sample only the logical rectangle, even if the last compressed block
    // contains padding. Clamp at pixel centers to avoid filtering in padding.
    let size = preview.logical_size;
    let pixel = clamp(input.uv * size, vec2<f32>(0.5), size - 0.5);
    return textureSample(source_texture, source_sampler, pixel / vec2<f32>(textureDimensions(source_texture)));
}
