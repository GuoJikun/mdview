//! SVG 图标资源与 CPU 栅格化。
//!
//! 图标统一由 Lucide 提供（24×24 线性图标），编译期嵌入二进制；
//! 运行时按（图标、像素尺寸、颜色）栅格化为 RGBA 并复用图片图集缓存。

use ui::Icon;

use super::image::DecodedImage;

/// 取图标对应的 SVG 源码；`currentColor` 在渲染前替换为白色，再由 alpha 通道着色。
pub(super) fn icon_svg(icon: Icon) -> &'static str {
    match icon {
        Icon::Close => include_str!("../../assets/icons/x.svg"),
        Icon::Plus => include_str!("../../assets/icons/plus.svg"),
        Icon::Minus => include_str!("../../assets/icons/minus.svg"),
        Icon::Square => include_str!("../../assets/icons/square.svg"),
        Icon::ChevronRight => include_str!("../../assets/icons/chevron-right.svg"),
        Icon::ChevronDown => include_str!("../../assets/icons/chevron-down.svg"),
        Icon::ChevronUp => include_str!("../../assets/icons/chevron-up.svg"),
        Icon::ArrowUp => include_str!("../../assets/icons/arrow-up.svg"),
        Icon::ArrowDown => include_str!("../../assets/icons/arrow-down.svg"),
        Icon::Ellipsis => include_str!("../../assets/icons/ellipsis.svg"),
        Icon::Replace => include_str!("../../assets/icons/replace.svg"),
        Icon::ReplaceAll => include_str!("../../assets/icons/replace-all.svg"),
        Icon::FilePlus => include_str!("../../assets/icons/file-plus.svg"),
        Icon::FolderPlus => include_str!("../../assets/icons/folder-plus.svg"),
        Icon::FolderOpen => include_str!("../../assets/icons/folder-open.svg"),
        Icon::RefreshCw => include_str!("../../assets/icons/refresh-cw.svg"),
        Icon::Pencil => include_str!("../../assets/icons/pencil.svg"),
        Icon::Trash => include_str!("../../assets/icons/trash.svg"),
        Icon::Check => include_str!("../../assets/icons/check.svg"),
    }
}

fn linear_to_srgb_byte(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

/// 把图标栅格化成 `size_px × size_px` 的直通 alpha RGBA，并按脚本规定的颜色着色。
pub(super) fn rasterize_icon(icon: Icon, size_px: u32, color: [f32; 4]) -> Option<DecodedImage> {
    let size = size_px.max(1);
    let svg = icon_svg(icon).replace("currentColor", "#ffffff");
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    let scale_x = size as f32 / tree.size().width().max(1.0);
    let scale_y = size as f32 / tree.size().height().max(1.0);
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale_x, scale_y),
        &mut pixmap.as_mut(),
    );
    let src = pixmap.data();
    let r = linear_to_srgb_byte(color[0]);
    let g = linear_to_srgb_byte(color[1]);
    let b = linear_to_srgb_byte(color[2]);
    let color_a = color[3].clamp(0.0, 1.0);
    let unpadded = (size * 4) as usize;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    let padded = unpadded.div_ceil(align) * align;
    let mut data = Vec::with_capacity(padded * size as usize);
    for y in 0..size as usize {
        let mut row = Vec::with_capacity(padded);
        for x in 0..size as usize {
            let idx = (y * size as usize + x) * 4;
            let coverage = src[idx + 3] as f32 / 255.0;
            let alpha = (coverage * color_a * 255.0).round() as u8;
            row.extend_from_slice(&[r, g, b, alpha]);
        }
        row.resize(padded, 0);
        data.extend_from_slice(&row);
    }
    Some(DecodedImage {
        width: size,
        height: size,
        row_stride: padded as u32,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_icon_with_tint_and_alpha() {
        let img = rasterize_icon(Icon::Close, 24, [1.0, 0.0, 0.0, 1.0]).expect("rasterize");
        assert_eq!((img.width, img.height), (24, 24));
        assert!(img.row_stride as usize >= 24 * 4);
        let pixels: Vec<[u8; 4]> = img
            .data
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect();
        let painted: Vec<[u8; 4]> = pixels.iter().copied().filter(|p| p[3] > 0).collect();
        assert!(!painted.is_empty());
        assert!(
            painted
                .iter()
                .all(|p| p[0] == 255 && p[1] == 0 && p[2] == 0)
        );
    }

    #[test]
    fn svg_assets_exist_for_every_icon_variant() {
        for icon in [
            Icon::Close,
            Icon::Plus,
            Icon::Minus,
            Icon::Square,
            Icon::ChevronRight,
            Icon::ChevronDown,
            Icon::ChevronUp,
            Icon::ArrowUp,
            Icon::ArrowDown,
            Icon::Ellipsis,
            Icon::Replace,
            Icon::ReplaceAll,
            Icon::FilePlus,
            Icon::FolderPlus,
            Icon::FolderOpen,
            Icon::RefreshCw,
            Icon::Pencil,
            Icon::Trash,
            Icon::Check,
        ] {
            let svg = icon_svg(icon);
            assert!(svg.contains("<svg"), "{icon:?} 应有 SVG 内容");
            let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default())
                .expect("SVG 应能解析");
            assert!(tree.size().width() > 0.0 && tree.size().height() > 0.0);
        }
    }
}
