use crate::ptx::{ASTC_BLOCK_SIZES, codec::astc};
use std::sync::OnceLock;
use wgpu::util::DeviceExt;

pub(super) const WORKGROUP_SIZE: u32 = 8;

/// Compile only the paths the device actually uses. In particular a preview
/// worker needs neither the block encoders nor all fourteen ASTC tables.
#[derive(Default)]
pub(super) struct Pipelines {
    encoders: OnceLock<EncoderPipelines>,
    etc: OnceLock<wgpu::ComputePipeline>,
    pvrtc: OnceLock<wgpu::ComputePipeline>,
    packed: OnceLock<wgpu::ComputePipeline>,
    astc: OnceLock<wgpu::ComputePipeline>,
    sample: OnceLock<wgpu::ComputePipeline>,
    resize: OnceLock<wgpu::ComputePipeline>,
    tables: [OnceLock<AstcTable>; ASTC_BLOCK_SIZES.len()],
}

pub(super) struct AstcTable {
    pub data: wgpu::Buffer,
    pub partitions: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kernel {
    Etc,
    Pvrtc,
    Packed,
    Astc,
    Sample,
    Resize,
}

impl Pipelines {
    pub fn encoders(&self, device: &wgpu::Device) -> &EncoderPipelines {
        self.encoders.get_or_init(|| EncoderPipelines::new(device))
    }

    pub fn decoder(&self, device: &wgpu::Device, kernel: Kernel) -> &wgpu::ComputePipeline {
        let (slot, label, source) = match kernel {
            Kernel::Etc => (
                &self.etc,
                "PTX ETC1 decode",
                concat!(
                    include_str!("shaders/etc1.wgsl"),
                    include_str!("shaders/decode_etc1.wgsl")
                ),
            ),
            Kernel::Pvrtc => (
                &self.pvrtc,
                "PTX PVRTC decode",
                concat!(
                    include_str!("shaders/pvrtc.wgsl"),
                    include_str!("shaders/decode_pvrtc.wgsl")
                ),
            ),
            Kernel::Packed => (
                &self.packed,
                "PTX packed decode",
                include_str!("shaders/decode_packed.wgsl"),
            ),
            Kernel::Astc => (
                &self.astc,
                "PTX ASTC decode",
                include_str!("shaders/decode_astc.wgsl"),
            ),
            Kernel::Sample => (
                &self.sample,
                "PTX hardware readback",
                concat!(
                    include_str!("shaders/sample_texture.wgsl"),
                    "\n",
                    include_str!("shaders/resize.wgsl")
                ),
            ),
            Kernel::Resize => (
                &self.resize,
                "PTX preview resize",
                concat!(
                    include_str!("shaders/sample_buffer.wgsl"),
                    "\n",
                    include_str!("shaders/resize.wgsl")
                ),
            ),
        };
        slot.get_or_init(|| create_pipeline(device, label, source))
    }

    pub fn astc_table(&self, device: &wgpu::Device, bw: u32, bh: u32) -> &AstcTable {
        let i = ASTC_BLOCK_SIZES
            .iter()
            .position(|&size| size == (bw, bh))
            .expect("validated ASTC footprint");
        self.tables[i].get_or_init(|| {
            let (words, partitions) = astc::gpu::tables(bw, bh);
            let data = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("PTX ASTC decode tables"),
                contents: bytemuck::cast_slice(&words),
                usage: wgpu::BufferUsages::STORAGE,
            });
            AstcTable { data, partitions }
        })
    }
}

pub(super) struct EncoderPipelines {
    pub encode_astc: wgpu::ComputePipeline,
    pub encode_alpha: wgpu::ComputePipeline,
    pub encode_etc1: wgpu::ComputePipeline,
    pub encode_pvrtc_endpoints: wgpu::ComputePipeline,
    pub encode_pvrtc_modulation: wgpu::ComputePipeline,
}

impl EncoderPipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            encode_astc: create_pipeline(
                device,
                "rsb-archive ASTC fast compute encoder",
                include_str!("shaders/encode_astc.wgsl"),
            ),
            encode_alpha: create_pipeline(
                device,
                "rsb-archive alpha plane compute encoder",
                include_str!("shaders/encode_alpha.wgsl"),
            ),
            encode_etc1: create_pipeline(
                device,
                "rsb-archive ETC1 fast compute encoder",
                concat!(
                    include_str!("shaders/etc1.wgsl"),
                    include_str!("shaders/encode_etc1.wgsl")
                ),
            ),
            encode_pvrtc_endpoints: create_pipeline(
                device,
                "rsb-archive PVRTC endpoint compute encoder",
                concat!(
                    include_str!("shaders/pvrtc.wgsl"),
                    include_str!("shaders/encode_pvrtc_endpoints.wgsl")
                ),
            ),
            encode_pvrtc_modulation: create_pipeline(
                device,
                "rsb-archive PVRTC modulation compute encoder",
                concat!(
                    include_str!("shaders/pvrtc.wgsl"),
                    include_str!("shaders/encode_pvrtc_modulation.wgsl")
                ),
            ),
        }
    }
}

pub(super) const fn supports_compute_limits(limits: &wgpu::Limits) -> bool {
    limits.max_compute_workgroup_size_x >= WORKGROUP_SIZE
        && limits.max_compute_workgroup_size_y >= WORKGROUP_SIZE
        && limits.max_compute_workgroup_size_z >= 1
        && limits.max_compute_invocations_per_workgroup >= WORKGROUP_SIZE * WORKGROUP_SIZE
        && limits.max_compute_workgroups_per_dimension > 0
        && limits.max_storage_buffers_per_shader_stage >= 2
        && limits.max_bind_groups > 0
        && limits.max_bindings_per_bind_group >= 3
        && limits.max_uniform_buffers_per_shader_stage > 0
        && limits.max_uniform_buffer_binding_size >= 32
}

fn create_pipeline(
    device: &wgpu::Device,
    label: &'static str,
    source: &'static str,
) -> wgpu::ComputePipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}
