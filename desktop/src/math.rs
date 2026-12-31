//! 数学公式排版与栅格化：基于 RaTeX 纯 Rust 引擎生成透明 PNG。
//!
//! RaTeX 负责 TeX 解析、度量与排版并输出 DisplayList；这里用 `ratex-render`
//!（内嵌 KaTeX 字体）将 DisplayList 渲染为高分辨率透明 PNG，并按
//!「公式源码 + 字号 + 颜色 + 显示模式」计算 FNV 缓存键，写入配置目录复用。
//! 解析或渲染失败时返回 `None`，调用方回退到源码文本显示。

use std::path::{Path, PathBuf};

use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
use ratex_render::{RenderOptions, render_to_png};
use ratex_types::color::Color;
use ratex_types::math_style::MathStyle;

use crate::theme::Rgba;

/// 公式栅格化倍率：逻辑像素按 2x 渲染，缩放窗口 / 高分屏下仍保持清晰。
const SUPERSAMPLE: f32 = 2.0;

#[derive(Clone, Debug)]
pub(crate) struct MathImage {
    pub(crate) path: PathBuf,
    /// 逻辑尺寸（字号对应的像素）
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// 基线到图像顶部的距离（逻辑像素）
    pub(crate) ascent: f32,
}

pub(crate) fn render(
    src: &str,
    display: bool,
    font_size: f32,
    color: Rgba,
    cache_dir: Option<&Path>,
) -> Option<MathImage> {
    if src.trim().is_empty() || !font_size.is_finite() || font_size <= 0.0 {
        return None;
    }
    let fallback_dir = std::env::temp_dir().join("mdview-math-cache");
    let dir = cache_dir.unwrap_or(&fallback_dir);
    let _ = std::fs::create_dir_all(dir);

    let srgb = linear_to_srgb(color);
    let layout_color = Color::new(srgb[0], srgb[1], srgb[2], 1.0);
    let style = if display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let opts = LayoutOptions {
        style,
        color: layout_color,
        ..Default::default()
    };

    // 不可信输入可能触发第三方解析器内部异常，兜底回退源码显示。
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let nodes = ratex_parser::parse(src).ok()?;
        let tree = layout(&nodes, &opts);
        validate_layout(&tree).ok()?;
        let list = to_display_list(&tree);
        let (width, height, depth) = (list.width, list.height, list.depth);
        if !width.is_finite()
            || !height.is_finite()
            || !depth.is_finite()
            || width < 0.0
            || height + depth <= 0.0
        {
            return None;
        }
        let logical_w = (width * font_size as f64) as f32;
        let logical_h = ((height + depth) * font_size as f64) as f32;
        let ascent = (height * font_size as f64) as f32;
        if !logical_w.is_finite() || !logical_h.is_finite() || logical_h <= 0.0 {
            return None;
        }

        let key = cache_key(src, display, font_size, &srgb);
        let path = dir.join(format!("math-{key}.png"));
        if !path.is_file() {
            let bytes = render_to_png(
                &list,
                &RenderOptions {
                    font_size,
                    padding: 0.0,
                    background_color: Color::new(0.0, 0.0, 0.0, 0.0),
                    font_dir: String::new(),
                    device_pixel_ratio: SUPERSAMPLE,
                },
            )
            .ok()?;
            if write_atomic(&path, &bytes).is_err() {
                return None;
            }
        }
        Some(MathImage {
            path,
            width: logical_w.max(1.0),
            height: logical_h,
            ascent,
        })
    }));
    result.ok().flatten()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            if path.is_file() { Ok(()) } else { Err(err) }
        }
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn cache_key(src: &str, display: bool, font_size: f32, srgb: &[f32; 3]) -> String {
    let mut buf = Vec::with_capacity(src.len() + 32);
    buf.extend_from_slice(src.as_bytes());
    buf.push(if display { 1 } else { 0 });
    buf.extend_from_slice(&font_size.to_bits().to_le_bytes());
    for c in srgb {
        buf.extend_from_slice(&c.to_bits().to_le_bytes());
    }
    format!("{:016x}", fnv1a(&buf))
}

fn linear_to_srgb(c: Rgba) -> [f32; 3] {
    fn enc(v: f32) -> f32 {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    }
    [enc(c.r), enc(c.g), enc(c.b)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::hex;

    #[test]
    fn renders_formula_png_and_reuses_cache() {
        let dir = std::env::temp_dir().join(format!(
            "mdview-math-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let img = render(
            r"\frac{a}{b} + \sqrt{x^2 + y^2}",
            false,
            16.0,
            hex(0x1f2328),
            Some(&dir),
        )
        .expect("formula should render");
        assert!(img.path.is_file());
        assert!(img.width > 10.0 && img.height > 10.0);
        assert!(img.ascent > 0.0 && img.ascent <= img.height);
        let decoded = image::open(&img.path).unwrap().to_rgba8();
        let opaque = decoded.pixels().filter(|p| p[3] > 0).count();
        let transparent = decoded.pixels().filter(|p| p[3] == 0).count();
        assert!(opaque > 20, "公式图片应包含绘制像素");
        assert!(transparent > 20, "公式图片背景应保持透明");
        let first = std::fs::read(&img.path).unwrap();
        let again = render(
            r"\frac{a}{b} + \sqrt{x^2 + y^2}",
            false,
            16.0,
            hex(0x1f2328),
            Some(&dir),
        )
        .unwrap();
        assert_eq!(first, std::fs::read(&again.path).unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_formula_returns_none_for_source_fallback() {
        let dir = std::env::temp_dir().join(format!("mdview-math-bad-{}", std::process::id()));
        assert!(render(r"\frac{a}{", false, 16.0, hex(0x1f2328), Some(&dir)).is_none());
    }
}
