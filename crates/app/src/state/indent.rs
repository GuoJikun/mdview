use super::*;

/// 一行的缩进编辑：在 `at` 处删掉 `remove` 个字节、写入 `insert`。
///
/// 多行缩进先收集这些编辑，再从后往前打进文本——行首是升序的，倒着改，
/// 前面那些编辑的偏移就不会被后面的插入/删除带跑。
pub(super) struct LineEdit {
    at: usize,
    remove: usize,
    insert: String,
    /// 这次编辑顺带改写成的有序序号（没有改写就是 None）。
    number: Option<u64>,
}

/// 普通行（以及 `- ` 这类两字符标记）缩进一级的宽度。
pub(super) const INDENT_WIDTH: usize = 2;

/// 选区端点在一串行首编辑之后的新位置（byte，基于**新**文本）。
pub(super) fn shift_by_edits(pos: usize, edits: &[LineEdit]) -> usize {
    let mut out = pos as isize;
    for edit in edits {
        if edit.at + edit.remove <= pos {
            // 编辑整体在端点之前：端点整体平移
            out += edit.insert.len() as isize - edit.remove as isize;
        } else if edit.at <= pos {
            // 端点落在被删掉的空白里：贴到编辑后的位置
            out = (edit.at + edit.insert.len()) as isize;
        }
    }
    out.max(0) as usize
}

impl AppState {
    pub(super) fn indent(&mut self, outdent: bool) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        if self.selection_chars().is_some() {
            return self.indent_selection(outdent);
        }
        let Some(byte) = self.caret_byte() else {
            return Vec::new();
        };
        let Some((line_start, _)) = self.line_prefix() else {
            return Vec::new();
        };
        let Some(line) = self.line_at(line_start) else {
            return Vec::new();
        };
        // 表格行不参与缩进：行首插空格会把整行推出表格（表格的层级本来也不靠缩进）
        if self.line_is_in_table(line_start) {
            return Vec::new();
        }
        let line_end = line_start + line.len();
        // 正文里 Tab 就是在光标处插缩进（与 VSCode 一致）；列表项与反缩进走「行」的规则
        if !outdent && self.line_list_position(line_start, line_end).is_none() {
            let at = self.caret_char_offset();
            return self.apply(at..at, &" ".repeat(self.indent_width));
        }
        let src = self.document.text();
        let Some(edit) = self.line_indent_edit(&src, line_start, line_end, outdent, None) else {
            return Vec::new();
        };
        // 光标落点：行首之前的字符数 + 写入的字符数 + 被删区间之后到光标的那几个字符
        // （行首缩进全是 ASCII，字节差就是字符差）
        let tail_start = (edit.at + edit.remove).min(byte);
        let tail = if tail_start < byte {
            self.document.slice_bytes(tail_start..byte).chars().count()
        } else {
            0
        };
        let caret = self.document.byte_to_char(edit.at) + edit.insert.chars().count() + tail;
        let start = self.document.byte_to_char(edit.at);
        let end = self.document.byte_to_char(edit.at + edit.remove);
        self.apply_with_caret(start..end, &edit.insert, Some(caret))
    }

    /// 有选区时的缩进：把选区覆盖到的每一行都按行首缩进一级（或减一级）。
    ///
    /// 三件事必须一起做，否则就会出「Tab 吃掉选区」那类事故：
    ///
    /// 1. 内容一个字都不动，只在行首插/删空白；
    /// 2. 所有行一次事务写完（一次撤销）；
    /// 3. 选区两端按「自己之前插入了多少字节」平移，重新吸附回停靠点。
    pub(super) fn indent_selection(&mut self, outdent: bool) -> Vec<Effect> {
        let (lo_stop, hi_stop) = self.selection.normalized();
        let (Some(lo), Some(hi)) = (self.layout.byte(lo_stop), self.layout.byte(hi_stop)) else {
            return Vec::new();
        };
        let src = self.document.text();
        let edits = self.line_indent_edits(&src, lo..hi, outdent);
        if edits.is_empty() {
            return Vec::new();
        }
        // 选区方向要保住：anchor 与 head 分别平移，不能拿归一化后的两端重建
        let anchor_byte = self.layout.byte(self.selection.anchor).unwrap_or(lo);
        let head_byte = self.layout.byte(self.selection.head).unwrap_or(hi);
        // 从后往前改：每行的编辑点都是行首，后面的先改，前面的字节偏移就不会被打乱
        let mut text = src;
        for edit in edits.iter().rev() {
            text.replace_range(edit.at..edit.at + edit.remove, &edit.insert);
        }
        // 选区端点在**新**文本里的位置：加上它之前所有编辑的长度差
        let anchor = shift_by_edits(anchor_byte, &edits);
        let head = shift_by_edits(head_byte, &edits);
        let anchor = text[..anchor].chars().count();
        let head = text[..head].chars().count();
        let len = self.document.len_chars();
        // 整篇替换是一步事务；增量帧由 diff_frames 求，只有真正变的块会重绘
        self.apply_with_selection(0..len, &text, anchor, head)
    }

    /// 选区覆盖到的行的缩进编辑（byte 偏移，按行首升序）。
    ///
    /// 规则与单光标路径一致：空行跳过、表格行跳过、顶层第一项列表跳过、
    /// 引用块里的缩进落在 `> ` 之后、列表按标记宽度缩进。
    pub(super) fn line_indent_edits(
        &self,
        src: &str,
        range: Range<usize>,
        outdent: bool,
    ) -> Vec<LineEdit> {
        let mut edits = Vec::new();
        // 上一行刚被改写过的序号：连续缩进的有序项要接着数（1、2、3），
        // 而不是每行都写成 1
        let mut renumbered: Option<(usize, u64)> = None;
        let mut line_start = src
            .get(..range.start.min(src.len()))
            .and_then(|head| head.rfind('\n'))
            .map_or(0, |nl| nl + 1);
        // 选区终点落在行首时那一行不算（与 VSCode 一致，避免多缩进一行）
        while line_start < range.end && line_start < src.len() {
            let line_end = src[line_start..]
                .find('\n')
                .map_or(src.len(), |nl| line_start + nl);
            let next = match renumbered {
                Some((prev, number)) if self.same_block(prev, line_start) => Some(number + 1),
                _ => None,
            };
            match self.line_indent_edit(src, line_start, line_end, outdent, next) {
                Some(edit) => {
                    renumbered = edit.number.map(|number| (line_start, number));
                    edits.push(edit);
                }
                // 空行不断开同一段列表（松散列表的项之间就隔着空行）
                None => {
                    if !src[line_start..line_end].trim().is_empty() {
                        renumbered = None;
                    }
                }
            }
            line_start = line_end + 1;
        }
        edits
    }

    /// 两个行首是不是同一块（同一个列表被空行切成多块时，序号各自从头算）。
    pub(super) fn same_block(&self, a: usize, b: usize) -> bool {
        match (
            self.source_map.block_at_byte(a),
            self.source_map.block_at_byte(b),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    pub(super) fn line_indent_edit(
        &self,
        src: &str,
        line_start: usize,
        line_end: usize,
        outdent: bool,
        next_number: Option<u64>,
    ) -> Option<LineEdit> {
        if self.line_is_in_table(line_start) {
            return None;
        }
        let line = &src[line_start..line_end];
        let anchor = line_start + Self::quote_prefix_len(line);
        let body = &src[anchor..line_end];
        // 空行不缩进：否则按一次 Tab 会留下一整片「只有空格」的行
        if body.trim().is_empty() {
            return None;
        }
        let lead = body.len() - body.trim_start_matches([' ', '\t']).len();
        let unit = Self::marker_width(body).unwrap_or(self.indent_width);
        if outdent {
            let list = self.line_list_position(line_start, line_end);
            if lead == 0 || matches!(list, Some((0, _))) {
                return None;
            }
            let ws = if body.starts_with('\t') {
                1
            } else {
                lead.min(unit)
            };
            let mut remove = ws;
            let mut insert = " ".repeat(lead - ws);
            let mut number = None;
            // 序号还原：Tab 把「父级首个子项」改写成了 1，反缩进时按上一项 +1 补回来，
            // 这样 Tab / Shift+Tab 才是真正互逆的。同一批里上一行刚改过就接着数；
            // 否则只补我们自己写进去的 `1`，用户自己写的数字一律不动。
            if let Some((digits, current)) = Self::number_at(src, line_start) {
                let restored = next_number.or_else(|| {
                    (current == 1)
                        .then(|| self.outdent_number(src, line_start, line_end))
                        .flatten()
                });
                if let Some(value) = restored {
                    remove = lead + digits;
                    insert.push_str(&value.to_string());
                    number = Some(value);
                }
            }
            return Some(LineEdit {
                at: anchor,
                remove,
                insert,
                number,
            });
        }
        if matches!(
            self.line_list_position(line_start, line_end),
            Some((0, true))
        ) {
            return None;
        }
        let mut remove = 0;
        let mut insert = " ".repeat(unit);
        let mut number = None;
        // 有序项缩进成父级的第一个子项时必须改写成 `1`：`   2. 乙` 打断不了上一项
        // 的段落，pulldown 会把它当成续行——用户看到缩进，层级一点没变。
        // 同一批里连续缩进的兄弟项接着数（1、2、3），不是每行都写成 1。
        if let Some(digits) = self.first_child_number_len(src, line_start, line_end) {
            let value = next_number.unwrap_or(1);
            remove = lead + digits;
            insert.push_str(&value.to_string());
            number = Some(value);
        }
        Some(LineEdit {
            at: anchor,
            remove,
            insert,
            number,
        })
    }

    /// 这一行缩进后会成为「父级的第一个子项」且序号不是 1 时，返回数字的字节长度。
    ///
    /// CommonMark 只允许以 `1` 开头的列表打断段落，所以嵌套列表的第一项必须是 1，
    /// 否则整行退化成上一项的续行。前一项已经是同一层的兄弟时保持原序号。
    pub(super) fn first_child_number_len(
        &self,
        src: &str,
        line_start: usize,
        line_end: usize,
    ) -> Option<usize> {
        let id = self.source_map.block_at_byte(line_start)?;
        let items = self
            .parsed
            .blocks
            .get(id.0)?
            .list
            .as_ref()?
            .items
            .as_slice();
        let index = self.list_item_index(id.0, line_start, line_end)?;
        let item = items.get(index)?;
        if !item.ordered {
            return None;
        }
        if index > 0 && items[index - 1].depth == item.depth + 1 {
            return None;
        }
        let line = &src[line_start..line_end];
        let body = &line[Self::quote_prefix_len(line)..];
        let body = body.trim_start_matches([' ', '\t']);
        let digits = body.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || &body[..digits] == "1" {
            return None;
        }
        // 数字后面必须紧跟 `.` 或 `)`，再跟一个空白，才是列表标记。
        // 只数前导数字会把 `2026 年` 这种续行也当成有序项，缩进时把年份改成 `1`。
        let marker = &body[digits..];
        let rest = marker
            .strip_prefix('.')
            .or_else(|| marker.strip_prefix(')'))?;
        if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
            return None;
        }
        Some(digits)
    }

    /// 反缩进时要补回的序号（上一项 / 父项的序号 + 1）。
    ///
    /// 只在「本项是有序项、且缩进过」时给出；是否真的改写由调用方按
    /// 「当前是不是 1」或「同一批里刚改过」决定。
    pub(super) fn outdent_number(
        &self,
        src: &str,
        line_start: usize,
        line_end: usize,
    ) -> Option<u64> {
        let id = self.source_map.block_at_byte(line_start)?;
        let items = self
            .parsed
            .blocks
            .get(id.0)?
            .list
            .as_ref()?
            .items
            .as_slice();
        let index = self.list_item_index(id.0, line_start, line_end)?;
        let item = items.get(index)?;
        if !item.ordered || item.depth == 0 {
            return None;
        }
        let prev = items[..index]
            .iter()
            .rev()
            .find(|other| other.depth == item.depth)
            .or_else(|| {
                // 它是父级的第一个子项：按父项的序号 +1 接上
                items[..index]
                    .iter()
                    .rev()
                    .find(|other| other.depth < item.depth)
            })?;
        let (_, prev_number) = Self::number_at(src, prev.byte)?;
        Some(prev_number + 1)
    }

    /// 某一行（或某一项的标记处）的有序序号：`(数字字节数, 值)`。
    ///
    /// 只借源文本、不切字符串：整篇选区里每行都要问一次，按 `slice_bytes` 实现
    /// 会退化成「每行复制一遍剩余文档」。
    pub(super) fn number_at(src: &str, byte: usize) -> Option<(usize, u64)> {
        let tail = src.get(byte..)?;
        let body = tail.trim_start_matches([' ', '\t']);
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        // 标记后面必须跟分隔符，否则只是恰好以数字开头的正文
        let delim = body.as_bytes().get(digits).copied()?;
        if delim != b'.' && delim != b')' {
            return None;
        }
        Some((digits, body[..digits].parse().ok()?))
    }
}
