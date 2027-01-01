use crate::ptx::{ASTC_BLOCK_SIZES, codec::astc};
use std::sync::OnceLock;
use wgpu::util::DeviceExt;

pub(super) const WORKGROUP_SIZE: u32 = 8;

/// Compile only the paths the device actually uses. In particular a preview
/// worker needs neither the block encoders nor all fourteen ASTC tables.
#[derive(Default)]
pub(super) struct Pipelines {
    encode_packed: OnceLock<wgpu::ComputePipeline>,
    encode_etc1: OnceLock<wgpu::ComputePipeline>,
    encode_alpha: OnceLock<wgpu::ComputePipeline>,
    encode_pvrtc_endpoints: OnceLock<wgpu::ComputePipeline>,
    encode_pvrtc_modulation: OnceLock<wgpu::ComputePipeline>,
    encode_astc: OnceLock<wgpu::ComputePipeline>,
    search_astc: OnceLock<wgpu::ComputePipeline>,
    etc: OnceLock<wgpu::ComputePipeline>,
    pvrtc: OnceLock<wgpu::ComputePipeline>,
    packed: OnceLock<wgpu::ComputePipeline>,
    astc: OnceLock<wgpu::ComputePipeline>,
    sample: OnceLock<wgpu::ComputePipeline>,
    resize: OnceLock<wgpu::ComputePipeline>,
    tables: [OnceLock<AstcTable>; ASTC_BLOCK_SIZES.len()],
    search_tables: [OnceLock<wgpu::Buffer>; ASTC_BLOCK_SIZES.len()],
}

pub(super) struct AstcTable {
    pub data: wgpu::Buffer,
    pub partitions: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kernel {
    EncodePacked,
    EncodeEtc1,
    EncodeAlpha,
    EncodePvrtcEndpoints,
    EncodePvrtcModulation,
    EncodeAstc,
    SearchAstc { bw: u32, bh: u32 },

    Etc,
    Pvrtc,
    Packed,
    Astc,
    Sample,
    Resize,
}

impl Pipelines {
    pub fn pipeline(&self, device: &wgpu::Device, kernel: Kernel) -> &wgpu::ComputePipeline {
        let (slot, label, source) = match kernel {
            Kernel::EncodePacked => (
                &self.encode_packed,
                "PTX packed encode",
                include_str!("shaders/encode_packed.wgsl"),
            ),
            Kernel::EncodeEtc1 => (
                &self.encode_etc1,
                "PTX etc1 encode",
                concat!(
                    include_str!("shaders/etc1.wgsl"),
                    include_str!("shaders/encode_etc1.wgsl")
                ),
            ),
            Kernel::EncodeAlpha => (
                &self.encode_alpha,
                "PTX alpha encode",
                include_str!("shaders/encode_alpha.wgsl"),
            ),
            Kernel::EncodePvrtcEndpoints => (
                &self.encode_pvrtc_endpoints,
                "PTX pvrtc endpoints encode",
                concat!(
                    include_str!("shaders/pvrtc.wgsl"),
                    include_str!("shaders/encode_pvrtc_endpoints.wgsl")
                ),
            ),
            Kernel::EncodePvrtcModulation => (
                &self.encode_pvrtc_modulation,
                "PTX pvrtc modulation encode",
                concat!(
                    include_str!("shaders/pvrtc.wgsl"),
                    include_str!("shaders/encode_pvrtc_modulation.wgsl")
                ),
            ),
            Kernel::EncodeAstc => (
                &self.encode_astc,
                "PTX astc encode",
                include_str!("shaders/encode_astc.wgsl"),
            ),
            Kernel::SearchAstc { .. } => (
                &self.search_astc,
                "PTX ASTC endpoint and grid search",
                include_str!("shaders/search_astc.wgsl"),
            ),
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

    fn footprint(bw: u32, bh: u32) -> usize {
        ASTC_BLOCK_SIZES
            .iter()
            .position(|&size| size == (bw, bh))
            .expect("validated ASTC footprint")
    }

    pub fn search_table(&self, device: &wgpu::Device, bw: u32, bh: u32) -> &wgpu::Buffer {
        self.search_tables[Self::footprint(bw, bh)].get_or_init(|| {
            let words = astc::gpu::search::tables(bw, bh);
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("PTX ASTC search tables"),
                contents: bytemuck::cast_slice(&words),
                usage: wgpu::BufferUsages::STORAGE,
            })
        })
    }

    pub fn astc_table(&self, device: &wgpu::Device, bw: u32, bh: u32) -> &AstcTable {
        self.tables[Self::footprint(bw, bh)].get_or_init(|| {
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
