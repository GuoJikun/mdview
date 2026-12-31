pub(super) fn image_file_fp(path: &std::path::Path) -> (u64, u128) {
    let Ok(md) = std::fs::metadata(path) else {
        return (0, 0);
    };
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (md.len(), mtime)
}

/// 后台线程解码完成的 RGBA 图像（按 wgpu 256 字节行对齐打包）。
pub(super) struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub row_stride: u32,
    pub data: Vec<u8>,
}

/// 只做 CPU 解码与行对齐，可在后台线程调用。
pub(super) fn decode_image_file(path: &std::path::Path) -> Option<DecodedImage> {
    let decoded = image::open(path).ok()?.to_rgba8();
    let (w, h) = decoded.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    // write_texture 要求每行按 256 字节对齐，窄图要手工补齐。
    let unpadded = (w * 4) as usize;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    let padded = ((unpadded + align - 1) / align) * align;
    let raw = decoded.as_raw();
    let data: Vec<u8> = if padded == unpadded {
        raw.clone()
    } else {
        let mut d = Vec::with_capacity(padded * h as usize);
        for row in raw.chunks(unpadded) {
            d.extend_from_slice(row);
            d.resize(d.len() + (padded - unpadded), 0);
        }
        d
    };
    Some(DecodedImage {
        width: w,
        height: h,
        row_stride: padded as u32,
        data,
    })
}

/// 在主线程创建纹理并上传已解码像素，开销很小。
pub(super) fn create_image_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    img: &DecodedImage,
) -> wgpu::BindGroup {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mdview image texture"),
        size: wgpu::Extent3d {
            width: img.width,
            height: img.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &img.data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(img.row_stride),
            rows_per_image: Some(img.height),
        },
        wgpu::Extent3d {
            width: img.width,
            height: img.height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mdview image bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// 同步解码本地图片并上传到 GPU；失败返回 None（调用方会缓存失败结果避免每帧重试）。
pub(super) fn decode_image_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    path: &std::path::Path,
) -> Option<wgpu::BindGroup> {
    let img = decode_image_file(path)?;
    Some(create_image_bind_group(
        device, queue, layout, sampler, &img,
    ))
}
