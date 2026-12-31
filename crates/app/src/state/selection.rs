use super::*;

impl AppState {
    pub(super) fn move_caret(&mut self, delta: isize, extend: bool) -> Vec<Effect> {
        let Some((id, local)) = self.layout.locate(self.selection.head) else {
            return Vec::new();
        };
        let mut caret = Caret {
            block: id,
            stop: local,
        };
        for _ in 0..delta.unsigned_abs() {
            let next = if delta > 0 {
                caret.next(&self.layout)
            } else {
                caret.prev(&self.layout)
            };
            let Some(next) = next else { break };
            caret = next;
        }
        let Some(global) = caret.to_global(&self.layout) else {
            return Vec::new();
        };
        if extend {
            self.selection.head = global;
        } else {
            self.selection = Selection::caret(global);
        }
        let mut effects = vec![self.cursor_effect()];
        if let Some(sel) = self.selection_effect() {
            effects.push(sel);
        }
        effects
    }

    // ---- 坐标换算 -------------------------------------------------------

    /// 光标所在的 byte。停靠点保证落在字符边界，因此可直接用作源码下标。
    pub(super) fn caret_byte(&self) -> Option<usize> {
        self.layout.byte(self.selection.head)
    }

    pub(super) fn caret_char_offset(&self) -> usize {
        self.caret_byte()
            .map(|byte| self.document.byte_to_char(byte))
            .unwrap_or_else(|| self.document.len_chars())
    }

    /// 非折叠选区 → char 区间（跨块时含块间空行）。
    pub(super) fn selection_chars(&self) -> Option<Range<usize>> {
        if self.selection.is_collapsed() {
            return None;
        }
        // 全选就是整篇。停靠点区间不含块首的折叠标记（`# `、`- `）与文末换行，
        // 照它替换/删除会剩下半个标记——`# 标题` 全选后退格得到 `# `。
        // 所有「有选区就替换」的入口（输入、退格、删除、回车、硬换行）共用这里，
        // 单在某一个入口打补丁必然会漏掉其余几个。
        if self.selects_whole_document() {
            return Some(0..self.document.len_chars());
        }
        let byte = self.selection.byte_range(&self.layout)?;
        Some(self.document.byte_to_char(byte.start)..self.document.byte_to_char(byte.end))
    }

    /// 选区是否覆盖了整篇：首尾两个停靠点都贴到文档两端。
    ///
    /// 拖选到头也会命中——它不是「按过 Ctrl+A」才有的状态，而是「停靠点一个不落」。
    /// 这件事只影响复制：块首的折叠标记（`# `、`- `）左边没有停靠点（硬约束 13），
    /// 所以按停靠点取源码会漏掉第一行的标记；全选时补回来，粘贴出去才是完整文件。
    pub(super) fn selects_whole_document(&self) -> bool {
        if self.selection.is_collapsed() {
            return false;
        }
        let (lo, hi) = self.selection.normalized();
        lo == 0 && hi + 1 == self.layout.stops()
    }

    /// 选区的源码文本。收起的光标返回 `None`：没有选区就没有可复制的东西。
    ///
    /// 取的是**源码**而不是可见文本：视图里 `**`、`# ` 是折叠的，
    /// 但复制出去必须是能重新解析回同样结构的文本，否则粘贴一次格式就丢了。
    /// 整篇选中时直接取文件本身——停靠点模型拿不到首块之前的那几个标记。
    pub(super) fn selection_text(&self) -> Option<String> {
        if self.selects_whole_document() {
            return Some(self.document.text());
        }
        let byte = self.selection.byte_range(&self.layout)?;
        (byte.start < byte.end).then(|| self.document.slice_bytes(byte))
    }

    /// 剪切 = 复制选区 + 删掉它。
    ///
    /// 剪贴板里放的是**用户选中的那一段**（源码形态），删除却走 `expand_deletion`
    /// ——和退格同一条路：选区正好掏空了 `**粗**` 这样的容器时，光删字会留下
    /// 一段字面的 `****`，而重解析之后配对信息已经没了，事后补不回来。
    /// 「删得比复制多一点」在这里是对的：被删掉的是空壳，不是内容。
    pub(super) fn cut(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        let whole = self.selects_whole_document();
        let Some(range) = self.selection_chars() else {
            return Vec::new();
        };
        let Some(text) = self.selection_text() else {
            return Vec::new();
        };
        // 全选时删的就是整篇，不该再走「扩到语法边界」那套
        let mut effects = if whole {
            self.apply(0..self.document.len_chars(), "")
        } else {
            self.apply_selection_edit(range, "")
        };
        if effects.is_empty() {
            return Vec::new();
        }
        effects.push(Effect::Clipboard { text });
        effects
    }

    /// char 位置 → 停靠点。
    ///
    /// 用 `Upstream`：刚打的字右侧若紧跟闭合标记（`**粗**` 的尾部），光标必须留在
    /// 标记**之前**，否则下一次输入就落到样式外面。`Upstream` 贴住左词末尾正是这个语义。
    pub(super) fn cursor_effect(&self) -> Effect {
        let global = self.selection.head;
        let (block, visual) = match self.layout.locate(global) {
            Some((id, local)) => (
                Some(id.0),
                self.layout.layout(id).and_then(|l| l.visual(local)),
            ),
            None => (None, None),
        };
        Effect::MoveCursor {
            stop: global,
            char_offset: self.caret_char_offset(),
            block,
            visual,
        }
    }

    pub(super) fn selection_effect(&self) -> Option<Effect> {
        if self.selection.is_collapsed() {
            return None;
        }
        let byte = self.selection.byte_range(&self.layout)?;
        let blocks = self
            .selection
            .blocks(&self.layout)
            .into_iter()
            .map(|id| id.0)
            .collect();
        Some(Effect::Selection { byte, blocks })
    }

    pub(super) fn clamp_selection(&mut self) {
        let last = self.layout.stops().saturating_sub(1);
        let anchor = self.selection.anchor.min(last);
        let head = self.selection.head.min(last);
        self.selection = Selection::new(anchor, head);
    }
}
