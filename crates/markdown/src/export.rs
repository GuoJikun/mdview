//! 单文件 HTML 导出：Markdown 源码 → 自带明暗样式的完整 HTML 文档。
//!
//! 相对路径图片在能读到文件时内联成 `data:` URL（超过 32 MiB 或缺失则保留原路径），
//! 远程 URL 与 `data:` 原样保留。桌面端、CLI 共用同一套导出结果。

use std::fs;
use std::path::Path;

use crate::asset::mime_for;

const EXPORT_CSS: &str = r#"
:root { color-scheme: light dark; }
body { margin: 0; background: #ffffff; color: #1f2328; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif; line-height: 1.7; }
article { max-width: 780px; margin: 0 auto; padding: 48px 32px; }
h1, h2, h3, h4, h5, h6 { line-height: 1.3; margin: 1.6em 0 0.6em; }
h1 { font-size: 2em; border-bottom: 1px solid #d0d7de; padding-bottom: 0.3em; }
h2 { font-size: 1.5em; border-bottom: 1px solid #d0d7de; padding-bottom: 0.3em; }
code { font-family: ui-monospace, SFMono-Regular, Consolas, monospace; background: #f6f8fa; padding: 0.15em 0.35em; border-radius: 4px; font-size: 0.9em; }
pre { background: #f6f8fa; padding: 14px 16px; border-radius: 6px; overflow: auto; }
pre code { background: none; padding: 0; }
blockquote { margin: 1em 0; padding: 0.2em 1em; border-left: 4px solid #d0d7de; color: #57606a; }
table { border-collapse: collapse; margin: 1em 0; }
th, td { border: 1px solid #d0d7de; padding: 6px 12px; }
th { background: #f6f8fa; }
img { max-width: 100%; }
hr { border: none; border-top: 1px solid #d0d7de; margin: 2em 0; }
a { color: #0969da; }
@media (prefers-color-scheme: dark) {
  body { background: #0d1117; color: #e6edf3; }
  a { color: #58a6ff; }
  code, pre, th { background: #161b22; }
  blockquote { color: #8b949e; border-left-color: #30363d; }
  h1, h2, th, td, hr { border-color: #30363d; }
}
"#;

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// 把相对路径的 `<img src="...">` 就地内联成 data URL；超过 32 MiB 或读不到就保留原路径。
fn inline_images(html: &str, base_dir: Option<&Path>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(pos) = rest.find("<img ") {
        let (head, tail) = rest.split_at(pos);
        out.push_str(head);
        let Some(end_rel) = tail.find('>') else {
            out.push_str(tail);
            return out;
        };
        out.push_str(&inline_one_img(&tail[..=end_rel], base_dir));
        rest = &tail[end_rel + 1..];
    }
    out.push_str(rest);
    out
}

fn inline_one_img(tag: &str, base_dir: Option<&Path>) -> String {
    let Some(si) = tag.find("src=\"") else {
        return tag.to_string();
    };
    let start = si + 5;
    let Some(rel_len) = tag[start..].find('"') else {
        return tag.to_string();
    };
    let src = &tag[start..start + rel_len];
    if src.is_empty()
        || src.starts_with("http://")
        || src.starts_with("https://")
        || src.starts_with("data:")
    {
        return tag.to_string();
    }
    let Some(base) = base_dir else {
        return tag.to_string();
    };
    let p = Path::new(src);
    let path = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    let Ok(md) = fs::metadata(&path) else {
        return tag.to_string();
    };
    if md.len() > 32 * 1024 * 1024 {
        return tag.to_string();
    }
    let Ok(bytes) = fs::read(&path) else {
        return tag.to_string();
    };
    let data = format!("data:{};base64,{}", mime_for(&path), base64_encode(&bytes));
    format!("{}{}{}", &tag[..start], data, &tag[start + rel_len..])
}

/// 渲染完整单文件 HTML 文档。`base_dir` 用于解析并内联相对路径图片。
pub fn export_html(src: &str, title: &str, base_dir: Option<&Path>) -> String {
    use pulldown_cmark::{Options, Parser};
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_MATH);
    let parser = Parser::new_ext(src, opts);
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, parser);
    let body = inline_images(&body, base_dir);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>{}</style>\n</head>\n<body>\n<article class=\"markdown-body\">\n{}\n</article>\n</body>\n</html>\n",
        html_escape(title),
        EXPORT_CSS,
        body
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_title_and_inlines_local_image() {
        let dir = std::env::temp_dir().join(format!("mdview-export-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.png"), [1u8, 2, 3]).unwrap();
        let html = export_html("![x](a.png)", "<title>", Some(&dir));
        assert!(html.contains("<title>&lt;title&gt;</title>"));
        assert!(html.contains("data:image/png;base64,AQID"));
        fs::remove_dir_all(&dir).ok();
    }
}
