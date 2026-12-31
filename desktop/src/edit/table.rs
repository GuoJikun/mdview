use super::*;

use crate::doc::{BlockKind, parse_blocks};
pub struct TableCtx {
    /// 表格块内每行的绝对范围（不含换行）
    pub lines: Vec<(usize, usize)>,
    /// 光标所在行索引（0 表头 / 1 分隔行 / 2+ 数据行）
    pub row_line: usize,
    /// 光标所在列
    pub col: usize,
    pub cols: usize,
}

/// 一行里的单元格内容范围（相对行首，已去掉前后空白与首尾竖线）。
pub(crate) fn table_line_cells_local(line: &str) -> Vec<(usize, usize)> {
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

/// 原子删除整段图片（连同相邻的一个空行）；返回 (新文本, 新光标)。

pub(crate) fn is_sep_text(line: &str) -> bool {
    let t = line.trim();
    t.contains('-') && t.chars().all(|c| matches!(c, '-' | ':' | '|' | ' ' | '\t'))
}

pub(crate) fn is_sep_line(text: &str, ctx: &TableCtx, i: usize) -> bool {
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
        lines,
        row_line,
        col,
        cols,
    })
}

pub(crate) fn cell_sel(
    text: &str,
    ctx: &TableCtx,
    row: usize,
    col: usize,
) -> Option<(usize, usize)> {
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
