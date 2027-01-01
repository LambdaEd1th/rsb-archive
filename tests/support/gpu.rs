use rsb_archive::{PtxGpuCodec, supported_optional_features};

pub async fn codec(hardware: bool, limits: wgpu::Limits) -> Option<PtxGpuCodec> {
    let adapter = wgpu::Instance::default()
        .request_adapter(&wgpu::RequestAdapterOptions::default())
        .await
        .ok()?;
    let features = if hardware {
        supported_optional_features(&adapter)
    } else {
        wgpu::Features::empty()
    };
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            required_features: features,
            required_limits: limits,
            ..Default::default()
        })
        .await
        .ok()?;
    Some(PtxGpuCodec::new(&device, &queue))
}
