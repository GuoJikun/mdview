use super::line::*;
use super::*;

impl AppState {
    pub(super) fn edit_link(
        &mut self,
        stop: usize,
        url: Option<String>,
        text: Option<String>,
        remove: bool,
    ) -> Vec<Effect> {
        let Some(byte) = self.layout.byte(stop) else {
            return Vec::new();
        };
        let Some((id, _)) = self.layout.locate(stop) else {
            return Vec::new();
        };
        let Some(block) = self.parsed.blocks.get(id.0) else {
            return Vec::new();
        };
        // 链接的每个字符各成片段，但只有 Link / Image 片段的 byte 覆盖整段语法。
        // 允许 `byte == span.end`：光标停在图片右侧端点时也算点中了它。
        let Some(span) = block.spans.iter().find(|span| {
            matches!(span.kind, SpanKind::Link | SpanKind::Image)
                && span.byte.start <= byte
                && byte <= span.byte.end
        }) else {
            return Vec::new();
        };
        let image = matches!(span.kind, SpanKind::Image);
        let src = self.document.text();
        // Link 片段只覆盖 label 文本，方括号与 `](url)` 在标记表里；要整段重写，
        // 得把这一对标记一起圈进来。图片是原子片段，本身就覆盖 `![alt](url)`。
        let pair = if image {
            None
        } else {
            block
                .markers
                .iter()
                .filter(|pair| {
                    pair.open.end <= span.byte.start && span.byte.end <= pair.close.start
                })
                .min_by_key(|pair| pair.close.start - pair.open.start)
        };
        let (range, old_text) = match pair {
            Some(pair) => (
                pair.open.start..pair.close.end,
                src.get(pair.open.end..pair.close.start)
                    .unwrap_or(&span.text)
                    .to_owned(),
            ),
            None => (span.byte.clone(), span.text.clone()),
        };
        let old_url = span.style.link.clone().unwrap_or_default();
        let label = text.unwrap_or(old_text);
        let url = url.unwrap_or(old_url);
        let replacement = if remove {
            if image { String::new() } else { label }
        } else if image {
            format!("![{}]({})", escape_label(&label), escape_url(&url))
        } else {
            format!("[{}]({})", escape_label(&label), escape_url(&url))
        };
        let start = self.document.byte_to_char(range.start);
        let end = self.document.byte_to_char(range.end);
        self.apply_with_caret(start..end, &replacement, Some(start))
    }

    // ---- 插入 -----------------------------------------------------------

    /// 插入点的 (char 区间, byte 区间)。有选区时是整段选区，否则是收起的
    /// 光标。光标落在折叠标记内部时返回 None——`**` 的两个星之间插进一对
    /// 标记，两对会成为共用定界符，结构当场歪掉（与 `ToggleInline` 同源）。
    pub(super) fn insert_span(&self) -> Option<(Range<usize>, Range<usize>)> {
        if let Some(chars) = self.selection_chars() {
            let start = self.document.char_to_byte(chars.start);
            let end = self.document.char_to_byte(chars.end);
            // 跨块选区：`[甲\n\n乙](url)` 会把两段并进一个链接，语义直接变了。
            // 表格跨格同理，方括号套住竖线会把表拆开（与 `ToggleInline` 一套判定）。
            let block = self.block_covering(start, end)?;
            if matches!(self.parsed.blocks[block].kind, BlockKind::Table)
                && self.table_locked_selection(&chars)
            {
                return None;
            }
            return Some((chars, start..end));
        }
        let byte = self.caret_byte()?;
        if self.block_covering(byte, byte).is_some_and(|block| {
            let block = &self.parsed.blocks[block];
            block.marker_pair_at(byte).is_some() || block.hidden_range_at(byte).is_some()
        }) {
            return None;
        }
        let at = self.document.byte_to_char(byte);
        Some((at..at, byte..byte))
    }

    /// 插入链接 `[文字](地址)`。有选区时把选中的文字搬进 label，
    /// 光标落到链接之后（接着打字不会掉进方括号里）。
    pub(super) fn insert_link(&mut self, url: &str, text: Option<String>) -> Vec<Effect> {
        if self.composing || url.trim().is_empty() {
            return Vec::new();
        }
        let Some((span, bytes)) = self.insert_span() else {
            return Vec::new();
        };
        let selected = if bytes.is_empty() {
            String::new()
        } else {
            self.document.slice_bytes(bytes)
        };
        let label = text
            .filter(|value| !value.is_empty())
            .or_else(|| (!selected.is_empty()).then_some(selected))
            .unwrap_or_else(|| url.to_owned());
        let source = format!("[{}]({})", escape_label(&label), escape_url(url));
        let caret = span.start + source.chars().count();
        self.apply_with_caret(span, &source, Some(caret))
    }

    /// 插入图片 `![alt](src)`。`src` 是宿主已经定好的地址（见 `Message::InsertImage`）。
    pub(super) fn insert_image(&mut self, src: &str, alt: Option<String>) -> Vec<Effect> {
        if self.composing || src.trim().is_empty() {
            return Vec::new();
        }
        let Some((span, bytes)) = self.insert_span() else {
            return Vec::new();
        };
        let selected = if bytes.is_empty() {
            String::new()
        } else {
            self.document.slice_bytes(bytes)
        };
        let label = alt
            .filter(|value| !value.is_empty())
            .or_else(|| (!selected.is_empty()).then_some(selected))
            .unwrap_or_default();
        let source = format!("![{}]({})", escape_label(&label), escape_url(src));
        let caret = span.start + source.chars().count();
        self.apply_with_caret(span, &source, Some(caret))
    }

    /// 块级插入。三条规则：
    ///
    /// 1. 当前块是空段落 → 直接把它改成新块（用户在空行上按插入，不该再多一行）；
    /// 2. 否则在当前块**之后**另起一块，中间补一个空行——列表与引用的延迟续行
    ///    只有空行才断得干净，否则表格会被吸进列表项里；
    /// 3. 文档还没有任何块 → 直接写进空文档。
    pub(super) fn insert_block(&mut self, kind: InsertKind) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        let src = self.document.text();
        let byte = self.caret_byte().unwrap_or(src.len());
        let block = self.block_covering(byte, byte);
        // 新块沿用**文档整体**的行尾符：当前块可能只有一行文字，块范围里
        // 根本没有换行，按块判定会把 CRLF 文件的新块写成 LF。
        let line_break = Self::document_line_break(&src);

        // 规则 1：空段落直接换掉，不留多余空行
        if let Some(id) = block {
            let range = self.parsed.blocks[id].byte.clone();
            if src
                .get(range.clone())
                .is_some_and(|text| text.trim().is_empty())
            {
                let (text, anchor, head) = Self::block_source(kind, line_break);
                let start = self.document.byte_to_char(range.start);
                let end = self.document.byte_to_char(range.end);
                return self.apply_with_selection(
                    start..end,
                    &text,
                    start + chars_before(&text, anchor),
                    start + chars_before(&text, head),
                );
            }
        }

        // 规则 2 / 3：块后另起一块
        let at = block
            .map(|id| self.parsed.blocks[id].byte.end)
            .unwrap_or_default();
        let (text, anchor, head) = Self::block_source(kind, line_break);
        // 插入点两侧都要有一个空行：前面紧贴文字时 `---` 会被读成 setext 标题，
        // 后面若有内容则会被吸进新块里。做法是「吃掉」原文这里已有的换行
        // （最多两个），再统一写成两个——原文只有一个换行时不至于叠出多余空行。
        let rest = &src[at..];
        let mut consumed = 0;
        let mut breaks = 0;
        while breaks < 2 {
            if rest[consumed..].starts_with("\r\n") {
                consumed += 2;
            } else if rest[consumed..].starts_with('\n') {
                consumed += 1;
            } else {
                break;
            }
            breaks += 1;
        }
        let mut insert = String::new();
        if !src.is_empty() {
            insert.push_str(line_break);
            insert.push_str(line_break);
        }
        let lead = insert.len();
        insert.push_str(&text);
        let start = self.document.byte_to_char(at);
        let end = self.document.byte_to_char(at + consumed);
        self.apply_with_selection(
            start..end,
            &insert,
            start + chars_before(&insert, lead + anchor),
            start + chars_before(&insert, lead + head),
        )
    }

    /// 一种块级插入的源码，以及光标落点（byte，相对该源码）。
    ///
    /// 落点返回 `anchor..head`：相等表示收起的光标，不等表示插入后整段选中
    /// 占位文字（`> 引用` / `- [ ] 任务` 这种「裸标记不成形」的块）。
    pub(super) fn block_source(kind: InsertKind, line_break: &str) -> (String, usize, usize) {
        let lb = line_break;
        match kind {
            // 分隔线是原子块，光标必须落到它**之后**的一行，否则没有可落的位置
            InsertKind::ThematicBreak => {
                let text = format!("---{lb}");
                let at = text.len();
                (text, at, at)
            }
            // 空围栏是合法代码块，光标停在中间那行，直接打字就是代码内容
            InsertKind::CodeBlock => {
                let text = format!("```{lb}{lb}```");
                let at = format!("```{lb}").len();
                (text, at, at)
            }
            InsertKind::Quote => {
                let text = "> 引用".to_owned();
                (text, 2, "> 引用".len())
            }
            InsertKind::TaskList => {
                let text = "- [ ] 任务".to_owned();
                (text, 6, "- [ ] 任务".len())
            }
            InsertKind::Table { rows, cols } => {
                let cols = cols.max(1);
                let rows = rows.max(2);
                let blank = Self::blank_row(cols);
                let divider = Self::join_row(&vec![" --- "; cols]).0;
                let mut text = String::with_capacity((blank.len() + lb.len()) * rows);
                text.push_str(&blank);
                text.push_str(lb);
                text.push_str(&divider);
                for _ in 2..rows {
                    text.push_str(lb);
                    text.push_str(&blank);
                }
                // 表头第一格内：与 `cell_caret` 的规则一致，空单元格退回格内首个位置
                (text, 1, 1)
            }
        }
    }

    // ---- 行内格式 -------------------------------------------------------

    /// 切换行内格式（`Ctrl+B` / `Ctrl+I` / `Ctrl+Shift+X` / `Ctrl+E`）。
    ///
    /// 三条规则，全部走「一次事务、一步撤销」：
    /// 1. 有选区且已被同格式的标记包住 → 去掉那一对，内容原样留下；
    /// 2. 有选区但没被包住 → 两端各插一个标记，选区跟着内容平移；
    /// 3. 没有选区 → 插「标记 + 占位文字 + 标记」并选中占位，用户接着打字即替换。
    ///
    /// 第 3 条不插空容器（`****`）是硬要求：`****` 单独成段会被 pulldown 判成
    /// 分隔线，插入的一瞬间块类型就变了，光标无处可落。占位文字顺带给了
    /// 「这里要填东西」的视觉提示。
    pub(super) fn toggle_inline(&mut self, kind: InlineKind) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        let marker = kind.marker();
        // char 区间给事务用，byte 区间给标记查找用；收起的光标两头相等。
        let (sel, start, end) = match self.selection_chars() {
            Some(chars) => {
                let start = self.document.char_to_byte(chars.start);
                let end = self.document.char_to_byte(chars.end);
                (chars, start, end)
            }
            None => {
                let byte = self.caret_byte().unwrap_or(0);
                let at = self.document.byte_to_char(byte);
                (at..at, byte, byte)
            }
        };
        let Some(block) = self.block_covering(start, end) else {
            return Vec::new();
        };
        // 光标若落在折叠标记内部（`**` 的两个星之间），插进去只会得到 `****粗**`。
        // 停靠点模型理论上不会给出这种位置，这条是兜底。
        if start == end
            && (self.parsed.blocks[block].marker_pair_at(start).is_some()
                || self.parsed.blocks[block].hidden_range_at(start).is_some())
        {
            return Vec::new();
        }
        // 表格跨格：`**` 落在竖线两侧会把整张表拆成两段非表格文本
        if start != end
            && matches!(self.parsed.blocks[block].kind, BlockKind::Table)
            && self.table_locked_selection(&sel)
        {
            return Vec::new();
        }

        if start == end {
            // 「再按一次取消」：光标确实停在带该样式的片段上，才去摘标记
            if let Some((open, close)) = self.caret_inline_pair(block, start, kind) {
                return self.unwrap_markers(open, close);
            }
            // 光标停在**任何**行内样式里但没找到可摘的标记（`*斜*` 的词首插
            // `**粗体**` 会得到 `***粗体**斜*`——开头三个星被 pulldown 当成
            // strong+em 共用的定界符，结构当场就歪了）。要嵌套请先选中文字。
            if self.caret_in_any_inline(block, start) {
                return Vec::new();
            }
            let text = kind.placeholder();
            let insert = format!("{marker}{text}{marker}");
            let anchor = sel.start + marker.chars().count();
            let head = anchor + text.chars().count();
            return self.apply_with_selection(sel.start..sel.start, &insert, anchor, head);
        }

        if let Some((open, close)) = self.inline_pair_around(block, start, end, marker) {
            return self.unwrap_markers(open, close);
        }
        let text = self.document.slice_bytes(start..end);
        let insert = format!("{marker}{text}{marker}");
        let anchor = sel.start + marker.chars().count();
        let head = anchor + text.chars().count();
        self.apply_with_selection(sel, &insert, anchor, head)
    }

    /// 抽出成对的标记，中间内容原样留下；选覆盖整段内容。
    pub(super) fn unwrap_markers(
        &mut self,
        open: Range<usize>,
        close: Range<usize>,
    ) -> Vec<Effect> {
        let keep = self.document.slice_bytes(open.end..close.start);
        let span = self.document.byte_to_char(open.start)..self.document.byte_to_char(close.end);
        let start = self.document.byte_to_char(open.start);
        let head = start + keep.chars().count();
        self.apply_with_selection(span, &keep, start, head)
    }

    /// 同时覆盖 `start..end` 的块索引。`end` 是排他端，判定时退一格。
    pub(super) fn block_covering(&self, start: usize, end: usize) -> Option<usize> {
        let last = end.saturating_sub(1).max(start);
        self.parsed.blocks.iter().position(|block| {
            block.byte.start <= start && start <= block.byte.end && last <= block.byte.end
        })
    }

    /// 块内找「把 `start..end` 整段包住、且标记串恰好等于 `marker`」的一对标记。
    /// 嵌套时取最内层（区间最短），先摘紧贴内容的这一层。
    pub(super) fn inline_pair_around(
        &self,
        block: usize,
        start: usize,
        end: usize,
        marker: &str,
    ) -> Option<(Range<usize>, Range<usize>)> {
        let src = self.document.text();
        self.parsed
            .blocks
            .get(block)?
            .markers
            .iter()
            .filter(|pair| {
                pair.open.end <= start
                    && end <= pair.close.start
                    && src.get(pair.open.clone()) == Some(marker)
                    && src.get(pair.close.clone()) == Some(marker)
            })
            .min_by_key(|pair| pair.close.start.saturating_sub(pair.open.start))
            .map(|pair| (pair.open.clone(), pair.close.clone()))
    }

    /// 光标处的「取消该格式」目标：先确认光标停在一个带此样式的片段上，
    /// 再由片段反查包住它的那一对标记。
    pub(super) fn caret_inline_pair(
        &self,
        block: usize,
        byte: usize,
        kind: InlineKind,
    ) -> Option<(Range<usize>, Range<usize>)> {
        let span = self.parsed.blocks.get(block)?.spans.iter().find(|span| {
            span.byte.start <= byte && byte <= span.byte.end && kind.matches_style(&span.style)
        })?;
        self.inline_pair_around(block, span.byte.start, span.byte.end, kind.marker())
    }

    /// 光标是否落在某个带行内格式的片段上（四种之一，链接不算——
    /// `[**粗**](url)` 是合法嵌套）。用于「不插占位、不破坏已有结构」的兜底。
    pub(super) fn caret_in_any_inline(&self, block: usize, byte: usize) -> bool {
        let Some(block) = self.parsed.blocks.get(block) else {
            return false;
        };
        block
            .spans
            .iter()
            .find(|span| span.byte.start <= byte && byte <= span.byte.end)
            .is_some_and(|span| {
                span.style.strong
                    || span.style.emphasis
                    || span.style.strikethrough
                    || span.style.code
            })
    }
}

pub(super) fn escape_label(label: &str) -> String {
    label.replace(']', "\\]")
}
