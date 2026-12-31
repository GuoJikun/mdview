use super::*;

/// 段末 Delete 的走向，见 `AppState::block_end_delete`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BlockEndDelete {
    /// 不是块尾（或块尾不是文本块）：按普通单字符删除。
    Plain,
    /// 块尾紧邻语法块：空行是分隔，Delete 不动。
    Hold,
    /// 把下一块接成同一行（char 区间）。
    Merge(Range<usize>),
}

/// 退格 / Delete 落在标记上时，「整体删掉什么」的两种目标。
///
/// 纯字节删除在这里必错：`**粗**` 少一个 `*` 就变成可见的 `*粗**`。
pub(super) enum MarkerEdit {
    /// 成对标记，两头一起抽掉
    Pair {
        open: Range<usize>,
        close: Range<usize>,
    },
    /// 独占区间：标题 / 列表 / 引用的前缀，或图片这类原子控件
    Run(Range<usize>),
}

impl MarkerEdit {
    /// 这次编辑在源码上盖住的 byte 区间，供「这段能不能删」的判断使用。
    pub(super) fn byte_range(&self) -> Range<usize> {
        match self {
            MarkerEdit::Pair { open, close } => open.start..close.end,
            MarkerEdit::Run(range) => range.clone(),
        }
    }
}

impl AppState {
    pub(super) fn is_text_block(kind: &BlockKind) -> bool {
        matches!(
            kind,
            BlockKind::Paragraph
                | BlockKind::Heading(_)
                | BlockKind::List { .. }
                | BlockKind::BlockQuote
                | BlockKind::FootnoteDefinition { .. }
        )
    }

    /// 表格里删除区间的合法性：只允许删**单元格内部**的字节。
    ///
    /// 表格的竖线、行尾换行与 `| --- |` 分隔行在投影里也是折叠区间 / 换行片段，
    /// 跟 `**` 前缀走的是同一套「整段抽掉」的规则——对 `**` 是对的（半个 `*` 会把
    /// 语法写坏），对表格却是灾难：抽掉两格之间的 `|` 会让两格粘成一格，抽掉行尾
    /// 换行会把分隔行一起吞掉，一张表一次退格就退化成普通段落。
    ///
    /// 非表格块、以及拿不到结构化投影的块一律放行（保持原来的删除语义）。
    pub(super) fn crlf_start(&self, at: usize) -> usize {
        if at < 2 {
            return at - 1;
        }
        let cr = self.document.char_to_byte(at - 2);
        let nl = self.document.char_to_byte(at - 1);
        let end = self.document.char_to_byte(at);
        if nl == cr + 1
            && self.document.slice_bytes(cr..nl) == "\r"
            && self.document.slice_bytes(nl..end) == "\n"
        {
            return at - 2;
        }
        at - 1
    }

    pub(super) fn delete_backward(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        if let Some(sel) = self.selection_chars() {
            // 选区跨格（跨过 `|`、行尾、分隔行）时按表格结构处理：宁可没反应，
            // 也不能一次退格把整张表退化成段落。
            if self.table_locked_selection(&sel) {
                return Vec::new();
            }
            return self.apply_selection_edit(sel, "");
        }
        let Some(byte) = self.caret_byte() else {
            return Vec::new();
        };
        let at = self.document.byte_to_char(byte);
        if at == 0 {
            return Vec::new();
        }
        // 前一个字符若落在折叠标记里，按整体删除，绝不啃单个字节
        let prev = self.document.char_to_byte(at - 1);
        if let Some(edit) = self.marker_edit_at(prev) {
            if !self.table_delete_allowed(&edit.byte_range()) {
                return Vec::new();
            }
            return self.delete_marker(edit);
        }
        let span = self.expand_deletion(self.crlf_start(at)..at);
        // 表格里贴到竖线/分隔行就算到头了，不能顺着折叠区间把结构吃掉
        if !self.table_delete_allowed(&self.span_bytes(&span)) {
            return Vec::new();
        }
        self.apply(span, "")
    }

    pub(super) fn delete_forward(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        if let Some(sel) = self.selection_chars() {
            if self.table_locked_selection(&sel) {
                return Vec::new();
            }
            return self.apply_selection_edit(sel, "");
        }
        let Some(byte) = self.caret_byte() else {
            return Vec::new();
        };
        let at = self.document.byte_to_char(byte);
        if at >= self.document.len_chars() {
            return Vec::new();
        }
        match self.block_end_delete(byte) {
            BlockEndDelete::Merge(range) => return self.apply_with_caret(range, "", None),
            // 语法块前的空行不能删：宁可没反应，也不能把围栏并进段落
            BlockEndDelete::Hold => return Vec::new(),
            BlockEndDelete::Plain => {}
        }
        if let Some(edit) = self.marker_edit_at(byte) {
            if !self.table_delete_allowed(&edit.byte_range()) {
                return Vec::new();
            }
            return self.delete_marker(edit);
        }
        let span = self.expand_deletion(at..at + 1);
        if !self.table_delete_allowed(&self.span_bytes(&span)) {
            return Vec::new();
        }
        self.apply(span, "")
    }

    /// 段末 Delete 的三种走向。
    ///
    /// 光标停在块尾时，删掉分隔空行有两种后果：文本块之间是「接成一行」，
    /// 语法块（围栏、表格）之前却会把两段并进同一个段落——`甲\n```\nx\n```"
    /// 解析出来的是一整段，代码块直接没了。所以语法块前宁可不动。
    pub(super) fn block_end_delete(&self, byte: usize) -> BlockEndDelete {
        let blocks = &self.parsed.blocks;
        let Some(index) = blocks
            .iter()
            .position(|block| block.byte.contains(&byte) || block.byte.end == byte)
        else {
            return BlockEndDelete::Plain;
        };
        let Some(block) = blocks.get(index) else {
            return BlockEndDelete::Plain;
        };
        if byte != block.byte.end || !Self::is_text_block(&block.kind) {
            return BlockEndDelete::Plain;
        }
        let Some(next) = blocks.get(index + 1) else {
            return BlockEndDelete::Plain;
        };
        if next.byte.start <= byte {
            return BlockEndDelete::Plain;
        }
        // 下一块是代码块/表格/分隔线：空行是语法分隔，删掉就并进段落了
        if !Self::is_text_block(&next.kind) {
            return BlockEndDelete::Hold;
        }
        let src = self.document.text();
        let gap = &src[byte..next.byte.start];
        let line_breaks = gap.chars().filter(|c| *c == '\n').count();
        let only_space = gap.chars().all(|c| matches!(c, '\n' | '\r' | ' ' | '\t'));
        // 多出来的空行（含空段落）说明用户留过结构，一次只删一个字符
        if line_breaks != 2 || !only_space || next.byte.start == next.byte.end {
            return BlockEndDelete::Plain;
        }
        BlockEndDelete::Merge(
            self.document.byte_to_char(byte)..self.document.byte_to_char(next.byte.start),
        )
    }

    /// 选区编辑：删除或替换跨块选区时，一并清掉被选区碰到 / 被删空的配对标记，
    /// 保留选区两侧未被选中的内容，避免留下孤立的 `**`、`` ` `` 或 `](url)`。
    ///
    /// 与单字符 `expand_deletion` 不同，这里允许选区跨越多个块：分别处理每个相交块
    /// 的折叠标记和配对标记，再把多个要删区间合并成一次事务（撤销仍是一步）。
    pub(super) fn apply_selection_edit(&mut self, sel: Range<usize>, insert: &str) -> Vec<Effect> {
        if sel.is_empty() {
            return if insert.is_empty() {
                Vec::new()
            } else {
                self.apply(sel, insert)
            };
        }
        if self.table_locked_selection(&sel) {
            return Vec::new();
        }
        let len = self.document.len_chars();
        if sel.start == 0 && sel.end == len {
            return self.apply(sel, insert);
        }
        let src = self.document.text();
        let mut start = self.document.char_to_byte(sel.start);
        let mut end = self.document.char_to_byte(sel.end);

        // 选区端点可能恰好落在隐藏闭合/起始标记之后（停靠点视觉上贴着文字），
        // 这种边界标记没有选中任何可见文字，不应跟着选区一起删掉。
        loop {
            let mut trimmed = false;
            for block in &self.parsed.blocks {
                if matches!(block.kind, BlockKind::Table) {
                    continue;
                }
                for hidden in &block.hidden {
                    if hidden.end == end && hidden.start >= start {
                        let is_pair = block
                            .markers
                            .iter()
                            .any(|p| p.open == *hidden || p.close == *hidden);
                        let is_prefix =
                            hidden.start == block.byte.start && hidden.end <= block.byte.end;
                        if is_pair || is_prefix {
                            end = hidden.start;
                            trimmed = true;
                            break;
                        }
                    }
                }
                if trimmed {
                    break;
                }
            }
            if !trimmed {
                break;
            }
        }
        loop {
            let mut trimmed = false;
            for block in &self.parsed.blocks {
                if matches!(block.kind, BlockKind::Table) {
                    continue;
                }
                for hidden in &block.hidden {
                    if hidden.start == start && hidden.end <= end {
                        let is_pair = block
                            .markers
                            .iter()
                            .any(|p| p.open == *hidden || p.close == *hidden);
                        if is_pair {
                            start = hidden.end;
                            trimmed = true;
                            break;
                        }
                    }
                }
                if trimmed {
                    break;
                }
            }
            if !trimmed {
                break;
            }
        }
        if start >= end {
            return if insert.is_empty() {
                Vec::new()
            } else {
                let at = self.document.byte_to_char(start);
                self.apply(at..at, insert)
            };
        }

        let mut removals: Vec<Range<usize>> = vec![start..end];
        for block in &self.parsed.blocks {
            if !(block.byte.start < end && start < block.byte.end) {
                continue;
            }
            if matches!(block.kind, BlockKind::Table) {
                continue;
            }
            for hidden in &block.hidden {
                if hidden.start < end && start < hidden.end {
                    removals.push(hidden.clone());
                }
            }
            for pair in &block.markers {
                let content = pair.open.end..pair.close.start;
                let touched_marker = pair.open.start < end && start < pair.open.end
                    || pair.close.start < end && start < pair.close.end;
                let content_gone =
                    insert.is_empty() && start <= content.start && content.end <= end;
                if touched_marker || content_gone {
                    removals.push(pair.open.clone());
                    removals.push(pair.close.clone());
                }
            }
            for span in &block.spans {
                if span.is_control() && span.byte.start < end && start < span.byte.end {
                    removals.push(span.byte.clone());
                }
            }
        }
        removals.retain(|r| r.start < r.end);
        removals.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in removals {
            if let Some(last) = merged.last_mut()
                && range.start <= last.end
            {
                last.end = last.end.max(range.end);
                continue;
            }
            merged.push(range);
        }
        let Some(first) = merged.first() else {
            return self.apply(sel, insert);
        };
        let outer_start = first.start;
        let outer_end = merged.last().map(|r| r.end).unwrap_or(end);
        let mut preserved = String::new();
        let mut insert_at = None;
        let mut cursor = outer_start;
        for range in &merged {
            if cursor < range.start {
                if insert_at.is_none() {
                    if start <= cursor {
                        insert_at = Some(preserved.len());
                    } else if start < range.start {
                        insert_at = Some(preserved.len() + (start - cursor));
                    }
                }
                preserved.push_str(&src[cursor..range.start]);
            }
            cursor = cursor.max(range.end);
        }
        if cursor < outer_end {
            if insert_at.is_none() {
                if start <= cursor {
                    insert_at = Some(preserved.len());
                } else if start < outer_end {
                    insert_at = Some(preserved.len() + (start - cursor));
                }
            }
            preserved.push_str(&src[cursor..outer_end]);
        }
        let at = insert_at.unwrap_or(preserved.len());
        let mut replacement = String::with_capacity(preserved.len() + insert.len());
        replacement.push_str(&preserved[..at]);
        replacement.push_str(insert);
        replacement.push_str(&preserved[at..]);
        let outer_start_char = self.document.byte_to_char(outer_start);
        let outer_end_char = self.document.byte_to_char(outer_end);
        let caret = outer_start_char + preserved[..at].chars().count() + insert.chars().count();
        self.apply_with_caret(outer_start_char..outer_end_char, &replacement, Some(caret))
    }

    /// 把删除区间扩到「整块语法单元」的边界。
    ///
    /// 两件事都必须在**同一次事务**里做完：
    ///
    /// 1. 与折叠标记相交就吃到标记边界。只删掉半个 `**` 会留下可见的 `*`，
    ///    选区恰好从标记中间起手时很容易踩到。
    /// 2. 容器内容被吃空就**连标记一起删**。删掉 `**粗**` 里的 `粗` 之后源码是
    ///    `****`，pulldown 已经不把它当容器，四个星号会变成可见文字——
    ///    这时再想补救也找不到配对了，所以只能在删的当下处理。
    pub(super) fn expand_deletion(&self, span: Range<usize>) -> Range<usize> {
        if span.is_empty() {
            return span;
        }
        let start = self.document.char_to_byte(span.start);
        let end = self.document.char_to_byte(span.end);
        // 跨块删除不在这里处理：块的边界本身就是语法边界
        let Some(block) = self
            .parsed
            .blocks
            .iter()
            .find(|b| b.byte.start <= start && start < b.byte.end)
        else {
            return span;
        };
        if end > block.byte.end {
            return span;
        }
        // 表格只按选区原样删：向两端吃折叠区间会把竖线、分隔行一起吞掉
        // （`| ab |` 就是这么来的）。结构改动走行列工具条，不走删除。
        if matches!(block.kind, BlockKind::Table) {
            return span;
        }

        let (mut lo, mut hi) = (start, end);
        for pair in &block.markers {
            for range in [&pair.open, &pair.close] {
                if range.start < hi && lo < range.end {
                    lo = lo.min(range.start);
                    hi = hi.max(range.end);
                }
            }
        }
        for range in &block.hidden {
            if range.start < hi && lo < range.end {
                lo = lo.min(range.start);
                hi = hi.max(range.end);
            }
        }

        // 内容全被吃掉就继续向外扩，嵌套容器（`**a *b* c**`）会连锁收起
        loop {
            let mut grown = false;
            for pair in &block.markers {
                let content = pair.open.end..pair.close.start;
                let swallowed = lo <= content.start && content.end <= hi;
                if swallowed && (lo > pair.open.start || hi < pair.close.end) {
                    lo = lo.min(pair.open.start);
                    hi = hi.max(pair.close.end);
                    grown = true;
                }
            }
            if !grown {
                break;
            }
        }

        self.document.byte_to_char(lo)..self.document.byte_to_char(hi)
    }

    /// 判断这个 byte 是否落在「不可按字节删」的位置。
    ///
    /// 三种情况：成对标记（`**`、`` ` ``、`[]()`）、独占的折叠区间（标题/列表前缀）、
    /// 原子控件（图片、分隔线）。删掉其中任意一个字节都会把语法写坏。
    pub(super) fn marker_edit_at(&self, byte: usize) -> Option<MarkerEdit> {
        let block = self.parsed.blocks.iter().find(|b| {
            (b.byte.start <= byte && byte < b.byte.end)
                    // 兜底：投影层已经保证片段不越出块（见 `clamp_to_block`），
                    // 这里仍按片段一起判定，避免将来出现「片段落点在块尾之后」
                    // 时又退化成删换行、把整块并进后一段。
                    || b.spans.iter().any(|s| s.byte.start <= byte && byte < s.byte.end)
        })?;
        if let Some(pair) = block.marker_pair_at(byte) {
            return Some(MarkerEdit::Pair {
                open: pair.open.clone(),
                close: pair.close.clone(),
            });
        }
        if let Some(run) = block.hidden_range_at(byte) {
            return Some(MarkerEdit::Run(run));
        }
        let span = block.control_span_at(byte)?;
        let mut range = span.byte.clone();
        // 分隔线是**整行**控件：块区间剔掉了行尾换行，只删 `---` 会在原地留下
        // 三行空行（中间凭空多出一个空段落）。连同那个换行一起删，块才整块消失。
        if matches!(span.kind, SpanKind::Rule) {
            range.end = self.trailing_newline_end(range.end);
        }
        Some(MarkerEdit::Run(range))
    }

    /// `end` 处若是换行，返回它之后的 byte（`\r\n` 算两字节）；否则原样返回。
    pub(super) fn trailing_newline_end(&self, end: usize) -> usize {
        let stop = (end + 2).min(self.document.len_bytes());
        let tail = self.document.slice_bytes(end..stop);
        if tail.starts_with("\r\n") {
            end + 2
        } else if tail.starts_with('\n') {
            end + 1
        } else {
            end
        }
    }

    pub(super) fn delete_marker(&mut self, edit: MarkerEdit) -> Vec<Effect> {
        match edit {
            // 一对标记：把中间的内容原样留下，只抽掉两头。
            // 一次事务完成，撤销一次即可恢复，不会出现「还原了一半标记」的中间态。
            MarkerEdit::Pair { open, close } => {
                let keep = self.document.slice_bytes(open.end..close.start);
                let span =
                    self.document.byte_to_char(open.start)..self.document.byte_to_char(close.end);
                let caret = self.document.byte_to_char(open.start);
                self.apply_with_caret(span, &keep, Some(caret))
            }
            MarkerEdit::Run(range) => {
                let span =
                    self.document.byte_to_char(range.start)..self.document.byte_to_char(range.end);
                let caret = self.document.byte_to_char(range.start);
                self.apply_with_caret(span, "", Some(caret))
            }
        }
    }
}
