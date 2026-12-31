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
    // 按文件内容嗅探格式，避免远程缓存 `.img` 等扩展名导致解码失败。
    let decoded = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?
        .to_rgba8();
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
