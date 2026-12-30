//! 图片地址解析与尺寸查询。
//! 只接受本地路径：相对路径限制在文档所在目录内（防目录穿越），
//! 远程 URL / data URL / 不存在的文件都返回 None（调用方退回 alt 文本显示）。

use std::path::{Path, PathBuf};

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 把 Markdown 图片地址解析成本地文件路径。
pub fn resolve(base_dir: Option<&Path>, src: &str) -> Option<PathBuf> {
    let mut src = src.trim();
    // 去掉 markdown 的 <...> 包裹
    if src.starts_with('<') && src.ends_with('>') && src.len() > 2 {
        src = &src[1..src.len() - 1];
    }
    if src.is_empty()
        || src.starts_with("http://")
        || src.starts_with("https://")
        || src.starts_with("data:")
        || src.starts_with("//")
    {
        return None;
    }
    // 去掉可选的 query / fragment
    let src = src.split(['?', '#']).next().unwrap_or(src);
    let decoded = percent_decode(src);
    let lower = decoded.to_ascii_lowercase();
    let file_url = lower.starts_with("file://");
    let raw = if file_url { &decoded[7..] } else { &decoded };
    // Windows 的 file:///C:/x 去掉 file:// 后是 /C:/x，要丢掉前导斜杠
    #[cfg(target_os = "windows")]
    let raw = {
        let b = raw.as_bytes();
        if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
            &raw[1..]
        } else {
            raw
        }
    };
    let p = Path::new(raw);
    if file_url || p.is_absolute() {
        return if p.is_absolute() && p.is_file() {
            Some(p.to_path_buf())
        } else {
            None
        };
    }
    let base = base_dir?;
    let base_canon = std::fs::canonicalize(base).ok()?;
    let cand = base_canon.join(p);
    let cand_canon = std::fs::canonicalize(&cand).ok()?;
    if !cand_canon.starts_with(&base_canon) || !cand_canon.is_file() {
        return None;
    }
    Some(cand_canon)
}

/// 只读文件头拿图片像素尺寸（不整图解码）。
pub fn dims(path: &Path) -> Option<(u32, u32)> {
    image::image_dimensions(path)
        .ok()
        .filter(|(w, h)| *w > 0 && *h > 0)
}
