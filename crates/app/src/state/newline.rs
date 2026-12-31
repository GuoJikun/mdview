use super::line::*;
use super::*;

impl AppState {
    pub(super) fn insert_text(&mut self, text: &str) -> Vec<Effect> {
        if self.composing || text.is_empty() {
            return Vec::new();
        }
        match self.selection_chars() {
            Some(sel) => self.apply_selection_edit(sel, text),
            None => {
                let at = self.caret_char_offset();
                self.apply(at..at, text)
            }
        }
    }

    /// 行尾插入点：光标停在视觉行尾时可能位于隐藏闭合标记之前（`**`、`` ` ``、
    /// `](url)`），插入换行前先越过这一行末尾的隐藏标记，保持行内容完整并真的在当前行下方开新行。
    pub(super) fn line_end_insert_byte(&self) -> usize {
        let len = self.document.len_bytes();
        let mut byte = self.caret_byte().unwrap_or(len);
        let Some((id, _)) = self.layout.locate(self.selection.head) else {
            return byte;
        };
        let Some(block) = self.parsed.blocks.get(id.0) else {
            return byte;
        };
        loop {
            let Some(range) = block
                .hidden
                .iter()
                .find(|r| r.start <= byte && byte < r.end)
            else {
                break;
            };
            let at_line_end = range.end == block.byte.end
                || range.end >= len
                || (range.end < len && self.document.slice_bytes(range.end..range.end + 1) == "\n");
            if !at_line_end {
                break;
            }
            byte = range.end;
        }
        byte
    }

    /// 文本类块：Delete 在块尾时可以把下一块接上来。
    ///
    /// 代码块、表格、分隔线、HTML 块不参与——在它们两侧吞掉空行会把语法弄坏。
    pub(super) fn hard_break(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        // 表格里没有「段内换行」这种东西：写进单元格的裸换行会把这一行劈成两行
        // 不完整的行，整张表立刻不再是表格。宁可没反应，也不能悄悄拆表。
        if self.caret_table_cell().is_some() {
            return Vec::new();
        }
        if let Some(sel) = self.selection_chars() {
            return self.apply_selection_edit(sel, "\\\n");
        }
        let at = self.caret_char_offset();
        self.apply(at..at, "\\\n")
    }

    /// 回车。分隔符取决于光标所在块的类型：
    ///
    /// - 段落 / 标题：`\n\n`，因为 Markdown 的段落边界就是空行；
    /// - 代码块 / 表格 / HTML：`\n`，插空行会把块一分为二；
    /// - 列表 / 引用：`\n` + 重复本行标记，且有序列表序号递增；
    /// - 标记之后尚无内容（空项）：删掉标记本身，回车即退出该层。
    pub(super) fn newline(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        let Some((id, _)) = self.layout.locate(self.selection.head) else {
            return Vec::new();
        };
        let kind = self.parsed.blocks[id.0].kind.clone();
        if let Some(sel) = self.selection_chars() {
            // 表格里没有「分段」这回事：跨格选区上插换行会把整张表拆掉，
            // 只能退化成「删掉选中内容」——与单格内退格同一个结果。
            if matches!(kind, BlockKind::Table) {
                if self.table_locked_selection(&sel) {
                    return Vec::new();
                }
                return self.apply(sel, "");
            }
            // 有选区时回车等价于「删掉选区 + 分段」，一次事务完成，只需撤销一次
            return self.apply_selection_edit(sel, "\n\n");
        }
        match kind {
            BlockKind::CodeBlock { .. } | BlockKind::Html => {
                let at = self.document.byte_to_char(self.line_end_insert_byte());
                self.apply(at..at, "\n")
            }
            // 表格的换行是**结构**分隔符，不是内容：插一个裸换行等于把这一行劈成
            // 两行不完整的行，整张表立刻失效。回车在这里的语义取「加一行」。
            BlockKind::Table => self.table_newline(),
            BlockKind::List { .. } | BlockKind::BlockQuote => {
                let Some((line_start, prefix)) = self.line_prefix() else {
                    return self.split_paragraph();
                };
                match analyze_line(&prefix) {
                    Some(info) if !info.empty_item => {
                        let at = self.document.byte_to_char(self.line_end_insert_byte());
                        self.apply(at..at, &format!("\n{}", info.repeat))
                    }
                    Some(_) => {
                        let end = self.caret_byte().unwrap_or(line_start + prefix.len());
                        let start = self.document.byte_to_char(line_start);
                        let at = self.document.byte_to_char(end);
                        // 空项回车 = 退出这一层。删掉标记之后这一行就成了空行，
                        // 而空行不属于任何块（见 `split_blocks`），所以必须顺手把它
                        // 变成**空段落**，否则光标无处可停，只能吸附到下一块的行首——
                        // 用户看到的是「回车没换行，光标跳到了下一行的开头」。
                        let rest = self.document.slice_bytes(end..self.document.len_bytes());
                        if rest.is_empty() {
                            // 空项就是文档最后一行，连行尾换行都没有：整篇只剩列表
                            // 本身，没有块能承接光标，`stop_at_byte` 只能把它退回上一行
                            // 的末尾——而且再也离不开列表（下一次回车又造出一个空项）。
                            return self.apply_with_caret(start..at, "\n", Some(start + 1));
                        }
                        if rest.trim().is_empty() {
                            // 后面只剩空行（文档就这样结尾）：末尾空段落本来就接得住
                            // 光标，把标记删掉就行，不必再堆空行
                            return self.apply_with_caret(start..at, "", None);
                        }
                        // 后面还有内容：空段落要两头都被空行夹住，首尾两行留给两侧的
                        // 分隔，中间那行才是空段落。少一头的话，敲下第一个字就把内容
                        // 粘到隔壁块上（`- 乙\nX` 是列表项的懒续行），事后再补也补不回来。
                        let extra = 2usize.saturating_sub(self.blank_lines_after(end));
                        let insert = "\n".repeat(extra);
                        let caret = self.document.byte_to_char(line_start + 1);
                        self.apply_with_caret(start..at, &insert, Some(caret))
                    }
                    None => self.split_paragraph(),
                }
            }
            _ => self.split_paragraph(),
        }
    }

    /// 段落内回车：切出一个新段落，光标落到下一段。
    ///
    /// 正常段落要插两个换行——Markdown 的段落边界就是空行。但光标本来就在
    /// **空段落**里时，它下面已经有一行分隔了，再插两个换行会一次多出两行
    /// 空行（连按回车像在「跳行」）。
    ///
    /// 末尾那个零长块（`start == len`）也算：它是「文档以空行收尾」时给光标
    /// 留的落点，光标已经在空行上了，回车只该多一个换行。漏掉它的话
    /// `abc` 连按两次回车会得到 `abc\n\n\n\n`——空了一整行。
    pub(super) fn split_paragraph(&mut self) -> Vec<Effect> {
        let byte = self.line_end_insert_byte();
        let at = self.document.byte_to_char(byte);
        let in_empty_paragraph = self
            .layout
            .locate(self.selection.head)
            .and_then(|(id, _)| self.parsed.blocks.get(id.0))
            .is_some_and(|b| b.byte.is_empty());
        if in_empty_paragraph {
            return self.apply(at..at, "\n");
        }
        // 在块内软换行的行尾按回车：后面只紧跟一个 `\n` + 下一行内容。
        // 直接插两个换行只有 3 个 `\n`，解析器会把它当成分隔而不是空段落，
        // 光标随即被吸附到下一块；这里补到 4 个 `\n` 并把光标放进中间空段落。
        let len = self.document.len_bytes();
        let mut next = byte;
        let mut run = 0usize;
        while next < len && self.document.slice_bytes(next..next + 1) == "\n" {
            run += 1;
            next += 1;
        }
        if run > 0 && next < len {
            let insert = if run == 1 { "\n\n\n" } else { "\n\n" };
            return self.apply_with_caret(at..at, insert, Some(at + 2));
        }
        self.apply(at..at, "\n\n")
    }
}
