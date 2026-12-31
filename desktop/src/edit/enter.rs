use super::*;

use crate::doc::{Block, BlockKind};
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

pub(crate) fn table_enter(
    text: &str,
    block: &Block,
    line_start: usize,
    line_end: usize,
) -> (String, usize) {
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
