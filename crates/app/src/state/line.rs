use super::*;

impl AppState {
    pub(super) fn line_at(&self, line_start: usize) -> Option<String> {
        let end = self.document.len_bytes();
        if line_start >= end {
            return None;
        }
        let tail = self.document.slice_bytes(line_start..end);
        Some(match tail.find('\n') {
            Some(nl) => tail[..nl].to_owned(),
            None => tail,
        })
    }

    /// 行首的引用前缀长度：`>` 加其后至多一个空格，可重复。
    ///
    /// `> - 甲` 的缩进必须落在 `> ` 之后（`>   - 甲`），插在行首只会把整段引用
    /// 缩进去，列表层级一点没变。
    pub(super) fn quote_prefix_len(line: &str) -> usize {
        let mut len = 0usize;
        let mut rest = line;
        loop {
            let trimmed = rest.trim_start_matches([' ', '\t']);
            // 只有「空白 + `>`」才算引用前缀：普通行的行首空白属于缩进本身，
            // 不能算进来（否则 `  - 乙` 的 body 会被当成 `- 乙`，缩进量永远读成 0）
            let Some(after) = trimmed.strip_prefix('>') else {
                break;
            };
            len += (rest.len() - trimmed.len()) + 1;
            rest = after;
            if let Some(after) = rest.strip_prefix(' ') {
                len += 1;
                rest = after;
            }
        }
        len
    }

    /// 列表标记的宽度（`- ` = 2、`1. ` = 3、`10. ` = 4），不是列表行返回 None。
    ///
    /// 这个宽度就是「缩进一级」要补的空格数：`1. ` 只补两格时 pulldown 仍把下一行
    /// 当作同级项（层级 `[0,0]`），用户看到缩进了、结构却没变。
    pub(super) fn marker_width(body: &str) -> Option<usize> {
        let rest = body.trim_start_matches([' ', '\t']);
        if let Some(after) = rest.strip_prefix(['-', '*', '+'])
            && after.starts_with(' ')
        {
            return Some(2);
        }
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let delim = rest[digits..].chars().next()?;
        if delim != '.' && delim != ')' {
            return None;
        }
        rest[digits + 1..].starts_with(' ').then_some(digits + 2)
    }

    /// 这一行是不是表格里的行：表格行的行首缩进会把整行推出表格。
    pub(super) fn line_is_in_table(&self, line_start: usize) -> bool {
        self.source_map
            .block_at_byte(line_start)
            .and_then(|id| self.parsed.blocks.get(id.0))
            .is_some_and(|block| matches!(block.kind, BlockKind::Table))
    }

    /// 这一行在列表里的 (层级, 是否本块第一项)；不是列表项返回 None。
    ///
    /// 用 `Block::list` 而不是块类型判定：`> - 甲` 的块类型是引用，
    /// 列表信息挂在块上但块本身不是 `BlockKind::List`。
    pub(super) fn line_list_position(
        &self,
        line_start: usize,
        line_end: usize,
    ) -> Option<(usize, bool)> {
        let id = self.source_map.block_at_byte(line_start)?;
        let block = self.parsed.blocks.get(id.0)?;
        if block.list.as_ref()?.items.is_empty() {
            return None;
        }
        Some(self.list_position(id.0, line_start, line_end))
    }

    /// 当前行在列表里的「层级 / 是否本块第一项」。找不到时按顶层第一项处理。
    ///
    /// `ListItem.byte` 指向的是这一项的行内标记（`-` / `1.`），不是行首：
    /// 缩进过的列表项在行首之后还有空白，直接拿 `byte <= line_start` 比较会把
    /// 它认成上一项。这里先找「同一行上、位于行首之后」的那一项。
    pub(super) fn list_position(
        &self,
        block: usize,
        line_start: usize,
        line_end: usize,
    ) -> (usize, bool) {
        let Some(list) = self.parsed.blocks[block].list.as_ref() else {
            return (0, true);
        };
        self.list_item_index(block, line_start, line_end)
            .and_then(|i| list.items.get(i).map(|item| (item.depth, i == 0)))
            .unwrap_or((0, true))
    }

    /// 这一行是列表里的第几项（`ListItem` 的下标）。
    ///
    /// `ListItem.byte` 指向的是这一项的行内标记（`-` / `1.`），不是行首：
    /// 缩进过的列表项在行首之后还有空白，直接拿 `byte <= line_start` 比较会把
    /// 它认成上一项。这里先找「同一行上、位于行首之后」的那一项。
    pub(super) fn list_item_index(
        &self,
        block: usize,
        line_start: usize,
        line_end: usize,
    ) -> Option<usize> {
        let list = self.parsed.blocks.get(block)?.list.as_ref()?;
        list.items
            .iter()
            .position(|item| item.byte >= line_start && item.byte < line_end)
            .or_else(|| list.items.iter().rposition(|item| item.byte <= line_start))
    }

    /// 改链接 / 图片。`stop` 只需要落在目标内部，片段由内核自己找。
    ///
    /// 整段重写成 `[label](url)` / `![alt](url)`，而不是去改 URL 那几十个字节：
    /// 引用式链接、带标题的链接、含行内标记的 label 都能一次收敛成规范形式，
    /// 也不会因为括号/空格把语法拆坏。删除链接保留 label（文字还在），
    /// 删除图片则整段移除。
    pub(super) fn stop_at_char(&self, char_offset: usize) -> usize {
        let byte = self.document.char_to_byte(char_offset);
        self.layout
            .stop_at_byte(byte, Gravity::Upstream)
            .unwrap_or(0)
    }

    /// 光标所在行从行首到光标的源码前缀（识别列表 / 引用标记用）。
    pub(super) fn line_prefix(&self) -> Option<(usize, String)> {
        let byte = self.caret_byte()?;
        let mut width = 64usize;
        loop {
            let start = byte.saturating_sub(width);
            let aligned = self
                .document
                .char_to_byte(self.document.byte_to_char(start));
            let chunk = self.document.slice_bytes(aligned..byte);
            if let Some(pos) = chunk.rfind('\n') {
                let line_start = aligned + pos + 1;
                return Some((line_start, self.document.slice_bytes(line_start..byte)));
            }
            if aligned == 0 || width >= 8192 {
                return Some((aligned, chunk));
            }
            width = (width * 4).min(8192);
        }
    }

    // ---- 效果组装 -------------------------------------------------------

    /// 紧跟在这一行之后的连续空行有多少行。
    ///
    /// 退出列表时要靠它判断「删掉标记之后是不是已经有两行空行」：空段落
    /// 需要一头一尾各一行分隔，不够就得自己补。
    pub(super) fn blank_lines_after(&self, byte: usize) -> usize {
        let tail = self.document.slice_bytes(byte..self.document.len_bytes());
        let mut count = 0;
        // 第一段是本行剩下的部分，不算
        for line in tail.split_inclusive('\n').skip(1) {
            if !line.trim().is_empty() {
                break;
            }
            count += 1;
        }
        count
    }
}

impl AppState {
    pub(super) fn blank_row(cols: usize) -> String {
        Self::join_row(&vec!["  "; cols]).0
    }
}

pub(super) fn chars_before(text: &str, byte: usize) -> usize {
    text.get(..byte)
        .map_or_else(|| text.chars().count(), |head| head.chars().count())
}

/// 目标地址含空白或圆括号时用 `<>` 包起来，这是 CommonMark 的写法。
pub(super) fn escape_url(url: &str) -> String {
    if url
        .chars()
        .any(|c| c.is_whitespace() || c == '(' || c == ')')
    {
        format!("<{url}>")
    } else {
        url.to_owned()
    }
}

/// 行首块级标记的解析结果。

pub(super) struct LineInfo {
    /// 回车后应重复的前缀（引用 + 缩进 + 标记，有序列表序号已递增）
    pub(super) repeat: String,
    /// 标记之后还没有内容，回车应退出该层
    pub(super) empty_item: bool,
}

/// 从「行首到光标」的源码前缀里识别 `> `、缩进、`- ` / `1. ` 这类块级标记。
pub(super) fn analyze_line(prefix: &str) -> Option<LineInfo> {
    let mut rest = prefix;
    let mut quote = String::new();
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        let Some(after) = trimmed.strip_prefix('>') else {
            break;
        };
        let after = after.strip_prefix(' ').unwrap_or(after);
        quote.push_str("> ");
        rest = after;
    }

    let indent_len = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let indent = &rest[..indent_len];
    let body = &rest[indent_len..];

    let bullet = ['-', '*', '+']
        .into_iter()
        .find(|c| body.starts_with(*c) && body[c.len_utf8()..].starts_with(' '));

    let (marker, after_marker) = if let Some(c) = bullet {
        (
            format!("{c} "),
            body[c.len_utf8()..].trim_start_matches(' '),
        )
    } else {
        let digits = body.chars().take_while(|c| c.is_ascii_digit()).count();
        let delim = body[digits..].chars().next();
        match delim {
            Some(d) if digits > 0 && (d == '.' || d == ')') => {
                let after = &body[digits + d.len_utf8()..];
                if !after.starts_with(' ') {
                    return None;
                }
                let number: u64 = body[..digits].parse().unwrap_or(0);
                (format!("{}{d} ", number + 1), after.trim_start_matches(' '))
            }
            // 没有列表标记：引用块本身也要延续 `> `
            _ if !quote.is_empty() => {
                let empty = body.trim().is_empty();
                return Some(LineInfo {
                    repeat: format!("{quote}{indent}"),
                    empty_item: empty,
                });
            }
            _ => return None,
        }
    };

    Some(LineInfo {
        repeat: format!("{quote}{indent}{marker}"),
        empty_item: after_marker.trim().is_empty(),
    })
}
