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

/// 规范化远程图片地址：`http(s)` 或协议相对 `//`。
pub fn remote_url(raw: &str) -> Option<String> {
    let mut src = raw.trim();
    if src.starts_with('<') && src.ends_with('>') && src.len() > 2 {
        src = &src[1..src.len() - 1];
    }
    if src.starts_with("//") {
        return Some(format!("https:{src}"));
    }
    if src.starts_with("http://") || src.starts_with("https://") {
        return Some(src.to_owned());
    }
    None
}

fn fnv1a(text: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn remote_cache_key(raw: &str) -> String {
    let normalized = remote_url(raw).unwrap_or_else(|| raw.trim().to_owned());
    format!("{:016x}", fnv1a(&normalized))
}

pub fn remote_cache_path(cache_dir: &Path, raw: &str) -> PathBuf {
    cache_dir.join(format!("{}.img", remote_cache_key(raw)))
}

/// 把 Markdown 图片地址解析成可读的本地文件路径。
///
/// 本地图片仍限制在文档目录内；远程 `http(s)` 图片只读取下载缓存目录中已经存在的
/// 文件（下载与缓存由桌面端 `State::prefetch_remote_images` 负责，避免排版路径阻塞）。
pub fn resolve(base_dir: Option<&Path>, cache_dir: Option<&Path>, src: &str) -> Option<PathBuf> {
    if let Some(url) = remote_url(src) {
        let dir = cache_dir?;
        let path = remote_cache_path(dir, &url);
        return path.is_file().then_some(path);
    }
    let mut src = src.trim();
    // 去掉 markdown 的 <...> 包裹
    if src.starts_with('<') && src.ends_with('>') && src.len() > 2 {
        src = &src[1..src.len() - 1];
    }
    if src.is_empty() || src.starts_with("data:") {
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

/// 只读文件头拿图片像素尺寸（不整图解码）。按内容嗅探格式，
/// 兼容远程图片缓存的 `.img` 这类无扩展名格式文件。
pub fn dims(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
        .filter(|(w, h)| *w > 0 && *h > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_cache_key_is_stable_and_normalizes_scheme_relative() {
        let a = remote_cache_key("https://example.com/a.png");
        assert_eq!(a, remote_cache_key("<https://example.com/a.png>"));
        assert_eq!(
            remote_cache_key("//example.com/a.png"),
            remote_cache_key("https://example.com/a.png")
        );
        assert_ne!(a, remote_cache_key("https://example.com/b.png"));
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn resolve_remote_only_hits_existing_cache() {
        let dir = std::env::temp_dir().join(format!(
            "mdview-img-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let url = "https://example.com/remote.png";
        assert!(resolve(None, Some(&dir), url).is_none());
        let path = remote_cache_path(&dir, url);
        std::fs::write(&path, b"x").unwrap();
        assert_eq!(resolve(None, Some(&dir), url), Some(path));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dims_sniffs_content_for_remote_img_extension() {
        let dir = std::env::temp_dir().join(format!(
            "mdview-img-dims-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("remote.img");
        let rgba = vec![255u8; 2 * 3 * 4];
        image::save_buffer_with_format(
            &path,
            &rgba,
            2,
            3,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .unwrap();
        assert_eq!(dims(&path), Some((2, 3)));
        let _ = std::fs::remove_dir_all(dir);
    }
}
