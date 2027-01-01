//! Temporary buffer leases. Callers keep storage until submission and
//! return staging buffers only after a successful map and unmap.
use std::sync::Mutex;
use wgpu::{Buffer, BufferUsages as Usage, Device};

const CACHE_BYTES: u64 = 64 * 1024 * 1024;
pub(super) const STORAGE: Usage = Usage::STORAGE.union(Usage::COPY_SRC);
pub(super) const INPUT: Usage = Usage::STORAGE.union(Usage::COPY_DST);
pub(super) const STAGING: Usage = Usage::MAP_READ.union(Usage::COPY_DST);

#[derive(Default)]
pub(super) struct Buffers(Mutex<Vec<Buffer>>);

impl Buffers {
    pub(super) fn take(&self, device: &Device, size: u64, usage: Usage) -> Buffer {
        // Exact sizes keep the shader's runtime array length and the mapped
        // readback length independent of whichever request ran last.
        if let Ok(mut cached) = self.0.lock()
            && let Some(i) = cached
                .iter()
                .position(|b| b.size() == size && b.usage() == usage)
        {
            return cached.swap_remove(i);
        }
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("PTX codec scratch"),
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    pub(super) fn recycle(&self, buffer: Buffer) {
        if buffer.size() > CACHE_BYTES {
            return;
        }
        if let Ok(mut cached) = self.0.lock() {
            while cached.len() >= 4
                || buffer.size() + cached.iter().map(Buffer::size).sum::<u64>() > CACHE_BYTES
            {
                cached.remove(0);
            }
            cached.push(buffer);
        }
    }
}
