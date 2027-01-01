use bytemuck::Pod;
use wgpu::util::DeviceExt;

use super::pipelines::WORKGROUP_SIZE;

pub(super) fn create_uniform<T: Pod>(
    device: &wgpu::Device,
    value: &T,
    label: &'static str,
) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(value),
        usage: wgpu::BufferUsages::UNIFORM,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::ComputePipeline,
    input: &wgpu::Buffer,
    output: &wgpu::Buffer,
    uniform: &wgpu::Buffer,
    width: u32,
    height: u32,
    label: &'static str,
) {
    dispatch_groups(
        device,
        encoder,
        pipeline,
        &[
            input.as_entire_binding(),
            output.as_entire_binding(),
            uniform.as_entire_binding(),
        ],
        groups(width, height),
        label,
    );
}

pub(super) fn groups(width: u32, height: u32) -> [u32; 2] {
    [
        width.div_ceil(WORKGROUP_SIZE),
        height.div_ceil(WORKGROUP_SIZE),
    ]
}

pub(super) fn dispatch_groups(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::ComputePipeline,
    resources: &[wgpu::BindingResource<'_>],
    [x, y]: [u32; 2],
    label: &str,
) {
    let entries = resources
        .iter()
        .enumerate()
        .map(|(i, r)| wgpu::BindGroupEntry {
            binding: i as u32,
            resource: r.clone(),
        })
        .collect::<Vec<_>>();
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    });
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some(label),
        timestamp_writes: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &bind_group, &[]);
    pass.dispatch_workgroups(x, y, 1);
}
