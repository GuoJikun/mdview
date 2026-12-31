use super::*;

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
