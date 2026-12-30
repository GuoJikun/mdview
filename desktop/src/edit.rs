//! 源码级编辑语义（纯函数，不碰 GPU / 窗口）：
//! - 块类型感知的回车（列表续号、引用延续、表格加行、空项退出）
//! - 退格 / Delete 落在行内标记上时整对摘掉，删空容器一起收起，段末 Delete 接段
//! - Tab / Shift+Tab 行级缩进与反缩进
//! - 行内标记扫描（粗体 / 斜体 / 删除线 / 行内代码）与格式 toggle 判定

use std::ops::Range;

use crate::doc::{Block, BlockKind, parse_blocks};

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
pub fn line_bounds(text: &str, pos: usize) -> (usize, usize) {
    let pos = pos.min(text.len());
    let start = text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = text[pos..]
        .find('\n')
        .map(|i| pos + i)
        .unwrap_or(text.len());
    (start, end)
}

fn prev_char(text: &str, i: usize) -> usize {
    let mut p = i.saturating_sub(1).min(text.len());
    while p > 0 && !text.is_char_boundary(p) {
        p -= 1;
    }
    p
}

fn next_char(text: &str, i: usize) -> usize {
    let mut n = (i + 1).min(text.len());
    while n < text.len() && !text.is_char_boundary(n) {
        n += 1;
    }
    n
}

fn insert_at(text: &str, pos: usize, s: &str) -> String {
    let mut out = String::with_capacity(text.len() + s.len());
    out.push_str(&text[..pos]);
    out.push_str(s);
    out.push_str(&text[pos..]);
    out
}

fn block_at(text: &str, pos: usize) -> Option<Block> {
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

/// 选区是否跨越了块边界。
pub fn crosses_block(text: &str, start: usize, end: usize) -> bool {
    if end <= start {
        return false;
    }
    let blocks = parse_blocks(text);
    let bi = |pos: usize| {
        blocks
            .iter()
            .position(|b| pos >= b.start && pos <= b.end)
            .unwrap_or(0)
    };
    bi(start) != bi(end - 1)
}

/// 选区是否跨表格单元格（表格内包含竖线或换行）。
pub fn selection_crosses_table(text: &str, start: usize, end: usize) -> bool {
    let Some(block) = block_at(text, start) else {
        return false;
    };
    if block.kind != BlockKind::Table {
        return false;
    }
    let slice = &text[start.min(text.len())..end.min(text.len())];
    slice.contains('\n') || slice.contains('|')
}

// ---- 列表 / 引用 / 表格行识别 ----------------------------------------------

#[derive(Clone, Copy, Debug)]
struct ListMarker {
    indent: usize,
    /// 有序列表的起始数字（无序为 None）
    number: Option<u64>,
    /// 有序列表的分隔符 `.` 或 `)`
    delim: char,
    /// 无序列表的项目符号 `-` / `*` / `+`
    bullet: char,
    /// 标记之后第一个内容字符在本行内的下标
    content_start: usize,
}

fn list_marker_info(line: &str) -> Option<ListMarker> {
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
fn quote_prefix_len(line: &str) -> Option<usize> {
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

fn table_cols(text: &str, block: &Block) -> usize {
    let body = &text[block.content_start.min(text.len())..block.content_end.min(text.len())];
    let first = body.lines().next().unwrap_or("");
    let t = first.trim();
    let stripped = t.strip_prefix('|').unwrap_or(t);
    let stripped = stripped.strip_suffix('|').unwrap_or(stripped);
    stripped.split('|').count().max(1)
}

// ---- 回车 ------------------------------------------------------------------

/// 块类型感知的回车（调用方保证当前没有选区）。返回 (新文本, 新光标)。
pub fn enter_edit(text: &str, caret: usize) -> (String, usize) {
    let caret = caret.min(text.len());
    let (line_start, line_end) = line_bounds(text, caret);
    let line = &text[line_start..line_end];
    let block = block_at(text, caret);

    if let Some(b) = &block {
        if b.kind == BlockKind::Table && caret >= b.content_start && caret <= b.content_end {
            return table_enter(text, b, line_start, line_end);
        }
        if b.kind == BlockKind::Code && caret >= b.content_start && caret < b.content_end {
            return (insert_at(text, caret, "\n"), caret + 1);
        }
        if b.kind == BlockKind::Quote {
            if let Some(cs) = quote_prefix_len(line) {
                let content = &line[cs..];
                if content.trim().is_empty() && caret >= line_start + cs {
                    // 空引用项回车：清空该行，退出该层引用
                    let mut out = String::with_capacity(text.len());
                    out.push_str(&text[..line_start]);
                    out.push_str(&text[line_end..]);
                    return (out, line_start);
                }
                let prefix = &line[..cs];
                let snippet = format!("\n{prefix}");
                let out = insert_at(text, caret, &snippet);
                return (out, caret + snippet.len());
            }
        }
        if b.kind == BlockKind::List {
            if let Some(m) = list_marker_info(line) {
                let content = &line[m.content_start..];
                if content.trim().is_empty() && caret >= line_start + m.content_start {
                    // 空列表项回车：清空该行为空段落，退出列表
                    let mut out = String::with_capacity(text.len());
                    out.push_str(&text[..line_start]);
                    out.push_str(&text[line_end..]);
                    return (out, line_start);
                }
                let new_marker = if let Some(n) = m.number {
                    format!("{}{}", n + 1, m.delim)
                } else {
                    m.bullet.to_string()
                };
                let snippet = format!("\n{}{} ", " ".repeat(m.indent), new_marker);
                let out = insert_at(text, caret, &snippet);
                return (out, caret + snippet.len());
            }
        }
        if matches!(b.kind, BlockKind::Heading(_)) {
            return (insert_at(text, caret, "\n"), caret + 1);
        }
    }

    if line.trim().is_empty() {
        // 空行上回车只往下走一行，不额外多出空行
        return (insert_at(text, caret, "\n"), caret + 1);
    }
    // 普通段落：回车拆新段（空行分隔）
    (insert_at(text, caret, "\n\n"), caret + 2)
}

fn table_enter(text: &str, block: &Block, line_start: usize, line_end: usize) -> (String, usize) {
    let body = &text[block.content_start.min(text.len())..block.content_end.min(text.len())];
    // 表格第二行是分隔行；表头行和分隔行都插到分隔行之后
    let mut sep_end = line_end;
    let mut cur_idx = 0usize;
    let mut off = block.content_start;
    for (i, raw) in body.split_inclusive('\n').enumerate() {
        let le = off + raw.trim_end_matches(['\r', '\n']).len();
        if off == line_start {
            cur_idx = i;
        }
        if i == 1 {
            sep_end = le;
        }
        off += raw.len();
    }
    let insert_pos = if cur_idx <= 1 { sep_end } else { line_end };
    let cols = table_cols(text, block);
    let row = format!("|{}", "  |".repeat(cols));
    let snippet = format!("\n{row}");
    let mut out = String::with_capacity(text.len() + snippet.len());
    out.push_str(&text[..insert_pos]);
    out.push_str(&snippet);
    out.push_str(&text[insert_pos..]);
    // 光标落在新行第一格内容起点（跳过 "| "）
    (out, insert_pos + 1 + 2)
}

// ---- 行内标记扫描 ----------------------------------------------------------

fn is_escaped(bytes: &[u8], i: usize) -> bool {
    let mut n = 0usize;
    let mut j = i;
    while j > 0 && bytes[j - 1] == b'\\' {
        n += 1;
        j -= 1;
    }
    n % 2 == 1
}

/// 扫描全文的行内标记对（规则简单直接：成对定界符、反引号串、不跨块）。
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

fn remove_marker_pair(text: &str, s: &MarkerSpan, cursor: usize) -> (String, usize) {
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

fn merge_next_block(text: &str, caret: usize) -> Option<(String, usize)> {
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

// ---- Tab 缩进 --------------------------------------------------------------

/// 行级缩进 / 反缩进。选区 [sel_start, sel_end]；空行与表格行跳过。
/// 返回 (新文本, 新选区起点, 新选区终点)。
pub fn indent_lines(
    text: &str,
    sel_start: usize,
    sel_end: usize,
    unindent: bool,
    width: usize,
) -> (String, usize, usize) {
    let width = width.max(1);
    let sel_start = sel_start.min(text.len());
    let sel_end = sel_end.min(text.len());
    let mut out = String::with_capacity(text.len() + 16);
    let mut new_start = sel_start;
    let mut new_end = sel_end;
    let mut i = 0usize;
    while i < text.len() {
        let (ls, le) = line_bounds(text, i);
        let line = &text[ls..le];
        let trimmed = line.trim();
        let is_table = trimmed.starts_with('|');
        let skip = trimmed.is_empty() || is_table;
        let (modified, delta_before_pos, delta_after): (String, usize, isize) = if skip {
            (line.to_string(), 0, 0)
        } else if unindent {
            if let Some(_rest) = line.strip_prefix('\t') {
                (line[1..].to_string(), 1, -1)
            } else {
                let n = line.bytes().take_while(|b| *b == b' ').count().min(width);
                (line[n..].to_string(), n, -(n as isize))
            }
        } else {
            // 引用行缩进落在 `> ` 之后；其余在行首插入 width 个空格
            if let Some(cs) = quote_prefix_len(line) {
                let pad = " ".repeat(width);
                let mut m = String::with_capacity(line.len() + width);
                m.push_str(&line[..cs]);
                m.push_str(&pad);
                m.push_str(&line[cs..]);
                (m, cs, width as isize)
            } else {
                (format!("{}{line}", " ".repeat(width)), 0, width as isize)
            }
        };
        let out_ls = out.len();
        out.push_str(&modified);
        let map_pos = |orig: usize| -> usize {
            let local = orig.saturating_sub(ls);
            if skip {
                return out_ls + local.min(modified.len());
            }
            let nl = if unindent {
                // 删除行首：delta_before_pos 是删掉的字节数
                local.saturating_sub(delta_before_pos)
            } else {
                // 插入：插入点在 delta_before_pos 之前
                if local >= delta_before_pos {
                    local + delta_after.max(0) as usize
                } else {
                    local
                }
            };
            out_ls + nl.min(modified.len())
        };
        if sel_start >= ls && sel_start <= le {
            new_start = map_pos(sel_start);
        }
        if sel_end >= ls && sel_end <= le {
            new_end = map_pos(sel_end);
        }
        i = le;
        if i < text.len() && text.as_bytes()[i] == b'\n' {
            out.push('\n');
            i += 1;
        }
    }
    let out_len = out.len();
    (out, new_start.min(out_len), new_end.min(out_len))
}

/// 判断选区是否正好被 prefix/suffix 包住（单字符定界符要求外侧不是同字符）。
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

/// 当前行是否含列表/引用前缀（无选区按 Tab 时决定缩进哪里）。
pub fn line_prefix_kind(line: &str) -> bool {
    list_marker_info(line).is_some() || quote_prefix_len(line).is_some()
}

// ---- 表格编辑 --------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct TableCtx {
    pub content_start: usize,
    pub content_end: usize,
    /// 表格块内每行的绝对范围（不含换行）
    pub lines: Vec<(usize, usize)>,
    /// 光标所在行索引（0 表头 / 1 分隔行 / 2+ 数据行）
    pub row_line: usize,
    /// 光标所在列
    pub col: usize,
    pub cols: usize,
}

/// 一行里的单元格内容范围（相对行首，已去掉前后空白与首尾竖线）。
fn table_line_cells_local(line: &str) -> Vec<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut start = 0usize;
    let mut end = line.len();
    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if start < end && bytes[start] == b'|' {
        start += 1;
    }
    if end > start && bytes[end - 1] == b'|' {
        end -= 1;
    }
    let mut cells = Vec::new();
    let mut seg = start;
    let mut i = start;
    while i <= end {
        if i == end || bytes[i] == b'|' {
            let mut a = seg;
            let mut b = i;
            while a < b && bytes[a].is_ascii_whitespace() {
                a += 1;
            }
            while b > a && bytes[b - 1].is_ascii_whitespace() {
                b -= 1;
            }
            cells.push((a, b));
            seg = i + 1;
        }
        i += 1;
    }
    cells
}

/// 光标是否位于「独立成段的图片」块里。
pub fn in_image_block(text: &str, pos: usize) -> bool {
    crate::doc::image_block_at(text, pos).is_some()
}

/// 原子删除整段图片（连同相邻的一个空行）；返回 (新文本, 新光标)。
pub fn delete_image_block(text: &str, pos: usize) -> Option<(String, usize)> {
    let range = crate::doc::image_block_at(text, pos)?;
    let mut start = range.start;
    let mut end = range.end;
    if end < text.len() && text.as_bytes()[end] == b'\n' {
        end += 1;
        if end < text.len() && text.as_bytes()[end] == b'\n' {
            end += 1;
        }
    } else if start > 0 && text.as_bytes()[start - 1] == b'\n' {
        start -= 1;
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..start]);
    out.push_str(&text[end..]);
    let len = out.len();
    Some((out, start.min(len)))
}

fn is_sep_text(line: &str) -> bool {
    let t = line.trim();
    t.contains('-') && t.chars().all(|c| matches!(c, '-' | ':' | '|' | ' ' | '\t'))
}

fn is_sep_line(text: &str, ctx: &TableCtx, i: usize) -> bool {
    let (ls, le) = ctx.lines[i];
    is_sep_text(&text[ls..le])
}

pub fn table_ctx(text: &str, caret: usize) -> Option<TableCtx> {
    let blocks = parse_blocks(text);
    let block = blocks.iter().find(|b| caret >= b.start && caret <= b.end)?;
    if block.kind != BlockKind::Table {
        return None;
    }
    let cs = block.content_start.min(text.len());
    let ce = block.content_end.min(text.len());
    if caret < cs || caret > ce || ce <= cs {
        return None;
    }
    let body = &text[cs..ce];
    let mut lines = Vec::new();
    let mut p = 0usize;
    while p <= body.len() {
        let nl = body[p..].find('\n').map(|i| p + i).unwrap_or(body.len());
        let le = if nl > p && body.as_bytes()[nl - 1] == b'\r' {
            nl - 1
        } else {
            nl
        };
        lines.push((cs + p, cs + le));
        if nl >= body.len() {
            break;
        }
        p = nl + 1;
    }
    if lines.is_empty() {
        return None;
    }
    let mut row_line = 0usize;
    for (i, (ls, le)) in lines.iter().enumerate() {
        if caret >= *ls && caret <= *le {
            row_line = i;
            break;
        }
        if caret >= *ls {
            row_line = i;
        }
    }
    let (ls, le) = lines[row_line];
    let cells = table_line_cells_local(&text[ls..le]);
    let mut col = 0usize;
    for (ci, (_, b)) in cells.iter().enumerate() {
        if caret <= ls + *b {
            col = ci;
            break;
        }
        col = ci;
    }
    let cols = lines
        .iter()
        .map(|(a, b)| table_line_cells_local(&text[*a..*b]).len())
        .max()
        .unwrap_or(1)
        .max(1);
    Some(TableCtx {
        content_start: cs,
        content_end: ce,
        lines,
        row_line,
        col,
        cols,
    })
}

fn cell_sel(text: &str, ctx: &TableCtx, row: usize, col: usize) -> Option<(usize, usize)> {
    let (ls, le) = ctx.lines[row];
    let cells = table_line_cells_local(&text[ls..le]);
    let (a, b) = cells.get(col)?;
    Some((ls + a, ls + b))
}

/// 表格内 Tab / Shift+Tab：跨到下一个 / 上一个单元格，并选中该格内容。
pub fn table_tab(text: &str, caret: usize, shift: bool) -> Option<(usize, usize)> {
    let ctx = table_ctx(text, caret)?;
    let cur = ctx.row_line;
    let cur_cells = table_line_cells_local(&text[ctx.lines[cur].0..ctx.lines[cur].1]).len();
    if shift {
        if ctx.col > 0 && cur_cells > 0 {
            return cell_sel(text, &ctx, cur, (ctx.col - 1).min(cur_cells - 1));
        }
        let mut r = cur;
        while r > 0 {
            r -= 1;
            if is_sep_line(text, &ctx, r) {
                continue;
            }
            let n = table_line_cells_local(&text[ctx.lines[r].0..ctx.lines[r].1]).len();
            if n > 0 {
                return cell_sel(text, &ctx, r, n - 1);
            }
        }
        None
    } else {
        if cur_cells > 0 && ctx.col + 1 < cur_cells {
            return cell_sel(text, &ctx, cur, ctx.col + 1);
        }
        let mut r = cur + 1;
        while r < ctx.lines.len() {
            if !is_sep_line(text, &ctx, r) {
                let n = table_line_cells_local(&text[ctx.lines[r].0..ctx.lines[r].1]).len();
                if n > 0 {
                    return cell_sel(text, &ctx, r, 0);
                }
            }
            r += 1;
        }
        None
    }
}

/// 在当前行之后插入一个空数据行（表头行与分隔行都插到分隔行之后）。
pub fn table_insert_row(text: &str, caret: usize) -> Option<(String, usize)> {
    let ctx = table_ctx(text, caret)?;
    let cur = ctx.row_line;
    let insert_line = if cur <= 1 {
        1.min(ctx.lines.len() - 1)
    } else {
        cur
    };
    let pos = ctx.lines[insert_line].1;
    let row = format!("|{}", "  |".repeat(ctx.cols));
    let snippet = format!("\n{row}");
    let out = insert_at(text, pos, &snippet);
    Some((out, pos + 1 + 2))
}

/// 删除光标所在的数据行（禁止删表头 / 分隔行，至少保留一行数据）。
pub fn table_delete_row(text: &str, caret: usize) -> Option<(String, usize)> {
    let ctx = table_ctx(text, caret)?;
    let cur = ctx.row_line;
    if cur <= 1 {
        return None;
    }
    let data_rows = ctx
        .lines
        .iter()
        .enumerate()
        .filter(|(i, _)| *i >= 2)
        .count();
    if data_rows <= 1 {
        return None;
    }
    let (ls, le) = ctx.lines[cur];
    let mut out = String::with_capacity(text.len());
    let new_caret;
    if le < text.len() && text.as_bytes()[le] == b'\n' {
        out.push_str(&text[..ls]);
        out.push_str(&text[le + 1..]);
        new_caret = caret.min(ls);
    } else if ls > 0 && text.as_bytes()[ls - 1] == b'\n' {
        out.push_str(&text[..ls - 1]);
        out.push_str(&text[le..]);
        new_caret = (ls - 1).min(out.len());
    } else {
        out.push_str(&text[..ls]);
        out.push_str(&text[le..]);
        new_caret = ls.min(out.len());
    }
    Some((out, new_caret))
}

/// 在光标所在列之后插入一列（分隔行补 `---`，其他行补空单元格）。
pub fn table_insert_col(text: &str, caret: usize) -> Option<(String, usize)> {
    let ctx = table_ctx(text, caret)?;
    let cur_line = ctx.row_line;
    let mut out = text.to_string();
    let mut new_caret = caret;
    for i in (0..ctx.lines.len()).rev() {
        let (ls, le) = ctx.lines[i];
        if le <= ls {
            continue;
        }
        let line = &text[ls..le];
        if !line.contains('|') {
            continue;
        }
        let cells = table_line_cells_local(line);
        if cells.is_empty() {
            continue;
        }
        let c = ctx.col.min(cells.len() - 1);
        let at = ls + cells[c].1;
        let ins = if i == 1 && is_sep_text(line) {
            " | ---"
        } else {
            " |  "
        };
        if i == cur_line && new_caret >= at {
            new_caret += ins.len();
        }
        out.insert_str(at, ins);
    }
    let out_len = out.len();
    Some((out, new_caret.min(out_len)))
}

/// 删除光标所在列（至少保留一列）。
pub fn table_delete_col(text: &str, caret: usize) -> Option<(String, usize)> {
    let ctx = table_ctx(text, caret)?;
    if ctx.cols <= 1 {
        return None;
    }
    let cur_line = ctx.row_line;
    let mut out = text.to_string();
    let mut new_caret = caret;
    for i in (0..ctx.lines.len()).rev() {
        let (ls, le) = ctx.lines[i];
        if le <= ls {
            continue;
        }
        let line = &text[ls..le];
        if !line.contains('|') {
            continue;
        }
        let cells = table_line_cells_local(line);
        if cells.len() <= 1 {
            continue;
        }
        let c = ctx.col.min(cells.len() - 1);
        let (del_s, del_e) = if c + 1 < cells.len() {
            (ls + cells[c].0, ls + cells[c + 1].0)
        } else {
            (ls + cells[c - 1].1, ls + cells[c].1)
        };
        let (s, e) = (del_s.min(out.len()), del_e.min(out.len()));
        out.replace_range(s..e, "");
        if i == cur_line {
            if new_caret >= del_e {
                new_caret -= del_e - del_s;
            } else if new_caret > del_s {
                new_caret = del_s;
            }
        } else if i > cur_line && new_caret >= del_e {
            new_caret -= del_e - del_s;
        }
    }
    let out_len = out.len();
    Some((out, new_caret.min(out_len)))
}

/// 按光标所在列给数据行排序（数字按数值，否则不区分大小写字典序；表头/分隔行不动）。
pub fn table_sort(text: &str, caret: usize, ascending: bool) -> Option<(String, usize)> {
    let ctx = table_ctx(text, caret)?;
    if ctx.lines.len() < 3 {
        return None;
    }
    let col = ctx.col;
    let mut order: Vec<usize> = (2..ctx.lines.len())
        .filter(|i| !is_sep_line(text, &ctx, *i))
        .collect();
    if order.len() < 2 {
        return None;
    }
    let key_of = |row: usize| -> f64 {
        let (ls, le) = ctx.lines[row];
        let cells = table_line_cells_local(&text[ls..le]);
        let cell = cells.get(col).copied().unwrap_or((0, 0));
        // 对单元格做一次简单的行内文本清洗：去掉强调符号与反引号
        let raw = text[ls + cell.0..ls + cell.1]
            .trim()
            .trim_matches(['*', '_', '`', '~'])
            .trim();
        raw.parse::<f64>().ok().unwrap_or(f64::NAN)
    };
    let keys: Vec<f64> = order.iter().map(|&r| key_of(r)).collect();
    let all_numeric = keys.iter().all(|k| k.is_finite());
    let cell_text = |row: usize| -> String {
        let (ls, le) = ctx.lines[row];
        let cells = table_line_cells_local(&text[ls..le]);
        let cell = cells.get(col).copied().unwrap_or((0, 0));
        text[ls + cell.0..ls + cell.1]
            .trim()
            .trim_matches(['*', '_', '`', '~'])
            .trim()
            .to_lowercase()
    };
    order.sort_by(|&a, &b| {
        let ord = if all_numeric {
            key_of(a)
                .partial_cmp(&key_of(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        } else {
            cell_text(a).cmp(&cell_text(b))
        };
        if ascending { ord } else { ord.reverse() }
    });
    let sort_start = ctx.lines[2].0;
    let sort_end = ctx.lines[ctx.lines.len() - 1].1;
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..sort_start]);
    let mut pos = sort_start;
    let mut new_caret = caret;
    for (k, &ri) in order.iter().enumerate() {
        if k > 0 {
            out.push('\n');
            pos += 1;
        }
        let (ls, le) = ctx.lines[ri];
        if ri == ctx.row_line {
            new_caret = pos + caret.saturating_sub(ls);
        }
        out.push_str(&text[ls..le]);
        pos += le - ls;
    }
    out.push_str(&text[sort_end..]);
    let out_len = out.len();
    Some((out, new_caret.min(out_len)))
}
