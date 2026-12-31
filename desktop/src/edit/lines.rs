use crate::doc::{Block, parse_blocks};
pub fn line_bounds(text: &str, pos: usize) -> (usize, usize) {
    let pos = pos.min(text.len());
    let start = text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = text[pos..]
        .find('\n')
        .map(|i| pos + i)
        .unwrap_or(text.len());
    (start, end)
}

pub(crate) fn prev_char(text: &str, i: usize) -> usize {
    let mut p = i.saturating_sub(1).min(text.len());
    while p > 0 && !text.is_char_boundary(p) {
        p -= 1;
    }
    p
}

pub(crate) fn next_char(text: &str, i: usize) -> usize {
    let mut n = (i + 1).min(text.len());
    while n < text.len() && !text.is_char_boundary(n) {
        n += 1;
    }
    n
}

pub(crate) fn insert_at(text: &str, pos: usize, s: &str) -> String {
    let mut out = String::with_capacity(text.len() + s.len());
    out.push_str(&text[..pos]);
    out.push_str(s);
    out.push_str(&text[pos..]);
    out
}

pub(crate) fn block_at(text: &str, pos: usize) -> Option<Block> {
    let blocks = parse_blocks(text);
    if blocks.is_empty() {
        return None;
    }
    blocks
        .iter()
        .find(|b| pos >= b.start && pos <= b.end)
        .cloned()
        .or_else(|| blocks.last().cloned())
}

// ---- 列表 / 引用 / 表格行识别 ----------------------------------------------

#[derive(Clone, Copy, Debug)]
pub(crate) struct ListMarker {
    pub(crate) indent: usize,
    /// 有序列表的起始数字（无序为 None）
    pub(crate) number: Option<u64>,
    /// 有序列表的分隔符 `.` 或 `)`
    pub(crate) delim: char,
    /// 无序列表的项目符号 `-` / `*` / `+`
    pub(crate) bullet: char,
    /// 标记之后第一个内容字符在本行内的下标
    pub(crate) content_start: usize,
}

pub(crate) fn list_marker_info(line: &str) -> Option<ListMarker> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let t = &line[indent..];
    let b = t.as_bytes();
    if b.len() >= 2 && matches!(b[0], b'-' | b'*' | b'+') && matches!(b[1], b' ' | b'\t') {
        let mut k = indent + 1;
        while k < line.len() && matches!(line.as_bytes()[k], b' ' | b'\t') {
            k += 1;
        }
        return Some(ListMarker {
            indent,
            number: None,
            delim: '.',
            bullet: b[0] as char,
            content_start: k,
        });
    }
    let mut digits = 0usize;
    while digits < t.len() && t.as_bytes()[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0 && digits < t.len() && matches!(t.as_bytes()[digits], b'.' | b')') {
        let delim = t.as_bytes()[digits] as char;
        let mut k = indent + digits + 1;
        if k < line.len() && matches!(line.as_bytes()[k], b' ' | b'\t') {
            while k < line.len() && matches!(line.as_bytes()[k], b' ' | b'\t') {
                k += 1;
            }
            let number = t[..digits].parse::<u64>().ok().unwrap_or(1);
            return Some(ListMarker {
                indent,
                number: Some(number),
                delim,
                bullet: ' ',
                content_start: k,
            });
        }
    }
    None
}

/// 引用行前缀：连续的 `>` 加可选空格，返回内容在本行的起始下标。
pub(crate) fn quote_prefix_len(line: &str) -> Option<usize> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let mut i = indent;
    let mut matched = false;
    let bytes = line.as_bytes();
    while i < bytes.len() && bytes[i] == b'>' {
        matched = true;
        i += 1;
        if i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        while i < bytes.len() && bytes[i] == b' ' {
            // 多级引用前缀里的空格：只在下一个是 '>' 时才吞
            if i < bytes.len() && bytes[i] == b' ' {
                let mut j = i;
                while j < bytes.len() && bytes[j] == b' ' {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'>' {
                    i = j;
                    continue;
                }
            }
            break;
        }
    }
    if matched { Some(i) } else { None }
}

pub(crate) fn table_cols(text: &str, block: &Block) -> usize {
    let body = &text[block.content_start.min(text.len())..block.content_end.min(text.len())];
    let first = body.lines().next().unwrap_or("");
    let t = first.trim();
    let stripped = t.strip_prefix('|').unwrap_or(t);
    let stripped = stripped.strip_suffix('|').unwrap_or(stripped);
    stripped.split('|').count().max(1)
}

// ---- 回车 ------------------------------------------------------------------

/// 块类型感知的回车（调用方保证当前没有选区）。返回 (新文本, 新光标)。

pub(crate) fn is_escaped(bytes: &[u8], i: usize) -> bool {
    let mut n = 0usize;
    let mut j = i;
    while j > 0 && bytes[j - 1] == b'\\' {
        n += 1;
        j -= 1;
    }
    n % 2 == 1
}

/// 扫描全文的行内标记对（规则简单直接：成对定界符、反引号串、不跨块）。

pub fn is_wrapped(before: &str, after: &str, prefix: &str, suffix: &str) -> bool {
    if !before.ends_with(prefix) || !after.starts_with(suffix) {
        return false;
    }
    if prefix.len() == 1 {
        let ch = prefix.as_bytes()[0];
        let bb = before.as_bytes();
        if bb.len() >= 2 && bb[bb.len() - 2] == ch {
            return false;
        }
        let ab = after.as_bytes();
        if ab.len() >= 2 && ab[1] == ch {
            return false;
        }
    }
    true
}
