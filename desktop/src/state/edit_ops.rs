use super::*;
use crate::edit;
use app::{Effect, InlineKind, InsertKind};

impl State {
    pub(crate) fn enter_key(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.insert_text("\n");
            return;
        }
        doc.send(Message::Newline);
        doc.clamp();
    }
    pub(crate) fn hard_break_key(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.insert_text("\n");
            return;
        }
        doc.send(Message::HardBreak);
        doc.clamp();
    }
    pub(crate) fn backspace_key(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.delete_backward();
        } else {
            doc.send(Message::Backspace);
            doc.clamp();
        }
    }
    pub(crate) fn delete_key(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.delete_forward();
        } else {
            doc.send(Message::DeleteForward);
            doc.clamp();
        }
    }
    pub(crate) fn tab_key(&mut self, shift: bool) {
        let width = self.prefs.tab_width.clamp(1, 8);
        let doc = self.doc_mut();
        if doc.source_active {
            let r = doc.selection();
            let (next, ns, ne) = edit::indent_lines(&doc.text, r.start, r.end, shift, width);
            if next != doc.text {
                doc.send(Message::ReplaceSource { text: next });
                doc.anchor = ns;
                doc.focus = ne;
                doc.clamp();
            }
            return;
        }
        let in_table = doc.app.parsed.blocks.iter().any(|b| {
            matches!(b.kind, markdown::BlockKind::Table)
                && doc.focus >= b.byte.start
                && doc.focus <= b.byte.end
        });
        if in_table {
            doc.send(Message::TableMoveCell {
                delta: if shift { -1 } else { 1 },
            });
        } else {
            doc.app.indent_width = width;
            doc.send(Message::Indent { outdent: shift });
        }
        doc.clamp();
        self.scroll_to_caret = true;
    }
    pub(crate) fn table_op(&mut self, action: &str) {
        let doc = self.doc_mut();
        if doc.source_active {
            let caret = doc.focus;
            let text = doc.text.clone();
            let result = match action {
                "tbl-row-add" => edit::table_insert_row(&text, caret),
                "tbl-row-del" => edit::table_delete_row(&text, caret),
                "tbl-col-add" => edit::table_insert_col(&text, caret),
                "tbl-col-del" => edit::table_delete_col(&text, caret),
                "tbl-sort-asc" => edit::table_sort(&text, caret, true),
                "tbl-sort-desc" => edit::table_sort(&text, caret, false),
                _ => None,
            };
            if let Some((next, new_caret)) = result {
                if next != doc.text {
                    doc.send(Message::ReplaceSource { text: next });
                    doc.anchor = new_caret;
                    doc.focus = new_caret;
                    doc.clamp();
                    self.scroll_to_caret = true;
                }
                return;
            }
            self.toast("当前光标不在表格可操作的位置");
            return;
        }
        let in_table = doc.app.parsed.blocks.iter().any(|b| {
            matches!(b.kind, markdown::BlockKind::Table)
                && doc.focus >= b.byte.start
                && doc.focus <= b.byte.end
        });
        if !in_table {
            self.toast("当前光标不在表格可操作的位置");
            return;
        }
        let msg = match action {
            "tbl-row-add" => Some(Message::TableInsertRow { after: true }),
            "tbl-row-del" => Some(Message::TableDeleteRow),
            "tbl-col-add" => Some(Message::TableInsertColumn { after: true }),
            "tbl-col-del" => Some(Message::TableDeleteColumn),
            "tbl-sort-asc" => Some(Message::TableSortColumn { descending: false }),
            "tbl-sort-desc" => Some(Message::TableSortColumn { descending: true }),
            _ => None,
        };
        if let Some(m) = msg {
            doc.send(m);
            doc.clamp();
            self.scroll_to_caret = true;
        }
    }
    /// 行内格式：交给 app 的 ToggleInline（包/摘/占位/跨块拒绝都在内核里）。
    pub(crate) fn toggle_inline(&mut self, kind: edit::MarkerKind) {
        let doc = self.doc_mut();
        if doc.source_active {
            let (prefix, suffix) = kind.markers();
            let placeholder = kind.placeholder();
            let range = doc.selection();
            let selected = doc.text[range.clone()].to_string();
            let inner = if selected.is_empty() {
                placeholder.to_string()
            } else {
                selected.clone()
            };
            let insert = format!("{prefix}{inner}{suffix}");
            let _ = doc.source_edit(range.clone(), &insert);
            let inner_start = range.start + prefix.len();
            doc.anchor = inner_start;
            doc.focus = inner_start + inner.len();
            doc.clamp();
            self.scroll_to_caret = true;
            return;
        }
        let ik = match kind {
            edit::MarkerKind::Strong => InlineKind::Strong,
            edit::MarkerKind::Em => InlineKind::Emphasis,
            edit::MarkerKind::Strike => InlineKind::Strike,
            edit::MarkerKind::Code => InlineKind::Code,
        };
        doc.send(Message::ToggleInline { kind: ik });
        doc.clamp();
        self.scroll_to_caret = true;
    }
    pub(crate) fn visual_line_edge(&self, end: bool) -> Option<usize> {
        let lay = self.layout.as_ref()?;
        let doc = self.doc();
        lay.visual_line_edge(doc.focus, end)
    }
    pub(crate) fn insert_link(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            let range = doc.selection();
            let selected = doc.text[range.clone()].to_string();
            let text = if selected.is_empty() {
                "链接文字".to_string()
            } else {
                selected
            };
            let insert = format!("[{text}](https://)");
            let _ = doc.source_edit(range.clone(), &insert);
            let inner = range.start + 1;
            doc.anchor = inner;
            doc.focus = inner + text.len();
            doc.clamp();
            self.scroll_to_caret = true;
            return;
        }
        doc.send(Message::InsertLink {
            url: "https://".into(),
            text: None,
        });
        doc.clamp();
        self.scroll_to_caret = true;
    }
    pub(crate) fn insert_at_selection(&mut self, snippet: &str) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.insert_text(snippet);
        } else {
            doc.send(Message::InsertText {
                text: snippet.to_string(),
            });
            doc.clamp();
        }
        self.scroll_to_caret = true;
    }
    /// 插入块级元素：交给 app 的 InsertBlock（空段落直接占用，否则另起一块）。
    pub(crate) fn insert_block_kind(&mut self, kind: InsertKind) {
        let doc = self.doc_mut();
        if doc.source_active {
            let snippet = match kind {
                InsertKind::Table { .. } => {
                    "| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |"
                }
                InsertKind::ThematicBreak => "---",
                InsertKind::CodeBlock => "```\n\n```",
                InsertKind::Quote => "> 引用",
                InsertKind::TaskList => "- [ ] 待办事项",
            };
            let range = doc.selection();
            let pos = doc.source_edit(range, snippet);
            doc.anchor = pos;
            doc.focus = pos;
            doc.clamp();
        } else {
            doc.send(Message::InsertBlock { kind });
            doc.clamp();
        }
        self.scroll_to_caret = true;
    }
    pub(crate) fn clipboard_copy(&mut self, cut: bool) {
        let doc = self.doc_mut();
        let range = doc.selection();
        if range.is_empty() {
            return;
        }
        if doc.source_active {
            let text = doc.text[range.clone()].to_string();
            copy_markdown_to_clipboard(&text);
            if cut {
                let pos = doc.source_edit(range, "");
                doc.anchor = pos;
                doc.focus = pos;
                doc.clamp();
            }
            return;
        }
        let effects = doc.dispatch(if cut { Message::Cut } else { Message::Copy });
        for e in effects {
            if let Effect::Clipboard { text } = e {
                copy_markdown_to_clipboard(&text);
            }
        }
        doc.clamp();
    }
    pub(crate) fn clipboard_paste(&mut self) {
        let Ok(mut cb) = arboard::Clipboard::new() else {
            self.toast("系统剪贴板不可用");
            return;
        };
        let plain = cb.get_text().ok();
        let html = cb.get().html().ok();
        if let Some(html) = html {
            let fragment = app::clipboard::clipboard_html_fragment(&html);
            if app::clipboard::looks_like_rich_html(&fragment, plain.as_deref().unwrap_or("")) {
                let rich = app::clipboard::html_to_markdown(&fragment);
                if !rich.is_empty() {
                    self.insert_at_selection(&rich);
                    return;
                }
            }
        }
        if let Some(text) = plain {
            let clean = text.replace("\r\n", "\n").replace('\r', "\n");
            self.insert_at_selection(&clean);
        }
    }
}

fn copy_markdown_to_clipboard(text: &str) {
    let Ok(mut cb) = arboard::Clipboard::new() else {
        return;
    };
    let html = app::clipboard::markdown_to_html(text);
    if cb.set_html(html, Some(text.to_owned())).is_err() {
        let _ = cb.set_text(text.to_owned());
    }
}
