use super::{PtxGpuError, Result};
use futures_channel::oneshot;

impl super::PtxGpuCodec {
    /// Submit the copy in the same command buffer as the compute passes.
    /// The storage lease ends at submission, the staging lease after unmapping.
    pub(super) fn submit_readback(
        &self,
        mut encoder: wgpu::CommandEncoder,
        output: wgpu::Buffer,
    ) -> wgpu::Buffer {
        let staging = self
            .buffers
            .take(&self.device, output.size(), super::buffers::STAGING);
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, output.size());
        self.queue.submit(Some(encoder.finish()));
        self.buffers.recycle(output);
        staging
    }
}

pub(crate) async fn map_buffer(_device: &wgpu::Device, buffer: &wgpu::Buffer) -> Result<Vec<u8>> {
    let slice = buffer.slice(..);
    let (sender, receiver) = oneshot::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    #[cfg(not(target_arch = "wasm32"))]
    _device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|error| PtxGpuError::BufferAccess(error.to_string()))?;
    receiver.await.map_err(|_| PtxGpuError::CallbackDropped)??;
    let mapped = slice
        .get_mapped_range()
        .map_err(|error| PtxGpuError::BufferAccess(error.to_string()))?;
    let result = mapped.to_vec();
    drop(mapped);
    buffer.unmap();
    Ok(result)
}
