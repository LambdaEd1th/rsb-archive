use super::decode::buffers::Buffers;
use super::pipelines::{Pipelines, supports_compute_limits};

/// Reusable PTX codec and renderer resources bound to one WGPU device.
pub struct PtxGpuCodec {
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) limits: wgpu::Limits,
    pub(super) buffers: Buffers,
    pub(super) pipelines: Option<Pipelines>,
}

impl PtxGpuCodec {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let limits = device.limits();
        let pipelines = supports_compute_limits(&limits).then(Pipelines::default);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            limits,
            buffers: Buffers::default(),
            pipelines,
        }
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub const fn supports_compute(&self) -> bool {
        self.pipelines.is_some()
    }

    pub(super) fn fits_storage(&self, bytes: u64) -> bool {
        // Shaders use 32-bit byte offsets. BufferInit rounds up to whole words.
        bytes <= u64::from(u32::MAX)
            && bytes.next_multiple_of(4)
                <= self
                    .limits
                    .max_storage_buffer_binding_size
                    .min(self.limits.max_buffer_size)
    }

    pub(super) fn fits_dispatch(&self, groups: [u32; 2]) -> bool {
        groups
            .into_iter()
            .all(|n| n <= self.limits.max_compute_workgroups_per_dimension)
    }
}
