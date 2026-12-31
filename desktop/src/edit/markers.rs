use super::*;

use std::ops::Range;

use crate::doc::{BlockKind, parse_blocks};
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkerKind {
    Strong,
    Em,
    Strike,
    Code,
}

impl MarkerKind {
    pub fn markers(self) -> (&'static str, &'static str) {
        match self {
            MarkerKind::Strong => ("**", "**"),
            MarkerKind::Em => ("*", "*"),
            MarkerKind::Strike => ("~~", "~~"),
            MarkerKind::Code => ("`", "`"),
        }
    }
    pub fn placeholder(self) -> &'static str {
        match self {
            MarkerKind::Strong => "粗体文字",
            MarkerKind::Em => "斜体文字",
            MarkerKind::Strike => "删除线文字",
            MarkerKind::Code => "代码",
        }
    }
}

#[derive(Clone, Debug)]
pub struct MarkerSpan {
    pub kind: MarkerKind,
    pub open: Range<usize>,
    pub content: Range<usize>,
    pub close: Range<usize>,
}

/// 光标所在行：返回 (行首, 行尾)，行尾不含换行符。

pub fn marker_spans(text: &str) -> Vec<MarkerSpan> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    for block in parse_blocks(text) {
        let start = block.content_start.min(text.len());
        let end = block.content_end.min(text.len());
        if end <= start {
            continue;
        }
        let mut i = start;
        while i < end {
            if bytes[i] == b'\\' {
                i = (i + 2).min(end);
                continue;
            }
            if bytes[i] == b'`' {
                let mut run = 0usize;
                while i + run < end && bytes[i + run] == b'`' {
                    run += 1;
                }
                let open_end = i + run;
                let mut j = open_end;
                let mut found: Option<(usize, usize)> = None;
                while j < end {
                    if bytes[j] == b'`' {
                        let mut r2 = 0usize;
                        while j + r2 < end && bytes[j + r2] == b'`' {
                            r2 += 1;
                        }
                        if r2 == run {
                            found = Some((j, j + r2));
                            break;
                        }
                        j += r2;
                        continue;
                    }
                    j = next_char(text, j);
                }
                if let Some((cs, ce)) = found {
                    out.push(MarkerSpan {
                        kind: MarkerKind::Code,
                        open: i..open_end,
                        content: open_end..cs,
                        close: cs..ce,
                    });
                    i = ce;
                } else {
                    i = open_end;
                }
                continue;
            }
            let double = i + 1 < end
                && ((bytes[i] == b'*' && bytes[i + 1] == b'*')
                    || (bytes[i] == b'_' && bytes[i + 1] == b'_')
                    || (bytes[i] == b'~' && bytes[i + 1] == b'~'));
            if double && !is_escaped(bytes, i) {
                let ch = bytes[i];
                let kind = if ch == b'~' {
                    MarkerKind::Strike
                } else {
                    MarkerKind::Strong
                };
                let open_end = i + 2;
                let mut j = open_end;
                let mut found: Option<(usize, usize)> = None;
                while j + 1 < end {
                    if bytes[j] == b'\\' {
                        j = (j + 2).min(end);
                        continue;
                    }
                    if bytes[j] == ch && bytes[j + 1] == ch {
                        // 紧随更多同字符时（***x***），取这一段 run 的最后两个
                        let mut r = 0usize;
                        while j + r < end && bytes[j + r] == ch {
                            r += 1;
                        }
                        if j > open_end {
                            found = Some((j + r - 2, j + r));
                            break;
                        }
                        j += r;
                        continue;
                    }
                    j = next_char(text, j);
                }
                if let Some((cs, ce)) = found {
                    out.push(MarkerSpan {
                        kind,
                        open: i..open_end,
                        content: open_end..cs,
                        close: cs..ce,
                    });
                    i = ce;
                } else {
                    i = open_end;
                }
                continue;
            }
            if (bytes[i] == b'*' || bytes[i] == b'_') && !is_escaped(bytes, i) {
                let ch = bytes[i];
                let prev_same = i > start && bytes[i - 1] == ch;
                let next_same = i + 1 < end && bytes[i + 1] == ch;
                if !prev_same && !next_same {
                    let mut j = i + 1;
                    let mut found: Option<usize> = None;
                    while j < end {
                        if bytes[j] == b'\\' {
                            j = (j + 2).min(end);
                            continue;
                        }
                        if bytes[j] == ch {
                            let prev_same2 = bytes[j - 1] == ch;
                            let next_same2 = j + 1 < end && bytes[j + 1] == ch;
                            if !prev_same2 && !next_same2 && j > i + 1 {
                                found = Some(j);
                                break;
                            }
                        }
                        j = next_char(text, j);
                    }
                    if let Some(cs) = found {
                        out.push(MarkerSpan {
                            kind: MarkerKind::Em,
                            open: i..i + 1,
                            content: i + 1..cs,
                            close: cs..cs + 1,
                        });
                        i = cs + 1;
                        continue;
                    }
                }
            }
            i = next_char(text, i);
        }
    }
    out
}

pub(crate) fn remove_marker_pair(text: &str, s: &MarkerSpan, cursor: usize) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..s.open.start]);
    out.push_str(&text[s.open.end..s.close.start]);
    out.push_str(&text[s.close.end..]);
    let len = out.len();
    (out, cursor.min(len))
}

/// 退格：光标落在标记里时整对摘掉；删空容器内容时连标记一起收起。
/// 返回 None 表示走普通退格删一个字符。
pub fn smart_backspace(text: &str, caret: usize) -> Option<(String, usize)> {
    if caret == 0 || caret > text.len() {
        return None;
    }
    let spans = marker_spans(text);
    // 1) 落在开标记内 / 内容首紧贴开标记：整对摘标记
    for s in &spans {
        if caret > s.open.start && caret <= s.open.end {
            return Some(remove_marker_pair(text, s, s.open.start));
        }
        if caret > s.close.start && caret <= s.close.end {
            let cursor = s.open.start + (s.content.end - s.content.start);
            return Some(remove_marker_pair(text, s, cursor));
        }
    }
    // 2) 退格删掉的是容器唯一的内容字符：连标记一起收起
    for s in &spans {
        if caret == s.content.end && !s.content.is_empty() {
            let prev = prev_char(text, caret);
            if prev == s.content.start {
                let mut out = String::with_capacity(text.len());
                out.push_str(&text[..s.open.start]);
                out.push_str(&text[s.close.end..]);
                return Some((out, s.open.start));
            }
        }
    }
    None
}

/// 向前删除：落在标记里时整对摘掉；段末 Delete 接段（吞掉恰好一个空行）。
pub fn smart_delete_forward(text: &str, caret: usize) -> Option<(String, usize)> {
    if caret >= text.len() {
        return None;
    }
    let spans = marker_spans(text);
    for s in &spans {
        if caret >= s.open.start && caret < s.open.end {
            return Some(remove_marker_pair(text, s, s.open.start));
        }
        if caret >= s.close.start && caret < s.close.end {
            let cursor = s.open.start + (s.content.end - s.content.start);
            return Some(remove_marker_pair(text, s, cursor));
        }
    }
    merge_next_block(text, caret)
}

pub(crate) fn merge_next_block(text: &str, caret: usize) -> Option<(String, usize)> {
    let blocks = parse_blocks(text);
    let bi = blocks
        .iter()
        .position(|b| caret >= b.start && caret <= b.end)?;
    let cur = &blocks[bi];
    if !matches!(
        cur.kind,
        BlockKind::Paragraph | BlockKind::Heading(_) | BlockKind::Quote | BlockKind::List
    ) {
        return None;
    }
    if caret != cur.content_end {
        return None;
    }
    let next = blocks.get(bi + 1)?;
    if !matches!(
        next.kind,
        BlockKind::Paragraph | BlockKind::Heading(_) | BlockKind::Quote | BlockKind::List
    ) {
        return None;
    }
    let gap_end = next.content_start.min(text.len());
    let gap = &text[caret..gap_end];
    if gap == "\n\n" {
        let mut out = String::with_capacity(text.len() - 2);
        out.push_str(&text[..caret]);
        out.push_str(&text[caret + 2..]);
        Some((out, caret))
    } else if gap.starts_with("\n\n") {
        // 中间多出来的空行：只删一个换行字符
        let mut out = String::with_capacity(text.len() - 1);
        out.push_str(&text[..caret]);
        out.push_str(&text[caret + 1..]);
        Some((out, caret))
    } else {
        None
    }
}
