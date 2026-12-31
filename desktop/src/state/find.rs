use super::*;

impl State {
    pub(crate) fn open_find(&mut self, replace: bool) {
        self.find_open = true;
        self.replace_open = replace;
        self.find_menu_open = false;
        self.focus_field = FocusField::Find;
        self.dialog = None;
        self.open_select = None;
        self.menu_open = None;
        self.sub_open = None;
    }
    pub(crate) fn close_find(&mut self) {
        self.find_open = false;
        self.replace_open = false;
        self.find_menu_open = false;
        self.find_scope = None;
        if self.focus_field != FocusField::Doc {
            self.focus_field = FocusField::Doc;
        }
    }
    pub(crate) fn jump_match(&mut self, forward: bool) {
        let ranges = match self.find_ranges_on(&self.doc().text) {
            Ok(r) => r,
            Err(()) => {
                self.toast("无效正则");
                return;
            }
        };
        if ranges.is_empty() {
            self.toast("没有匹配");
            return;
        }
        let n = ranges.len();
        if forward {
            self.match_cursor = (self.match_cursor + 1) % n;
        } else {
            self.match_cursor = (self.match_cursor + n - 1) % n;
        }
        let i = self.match_cursor.min(n - 1);
        if self.mode == Mode::Source {
            let range = ranges[i].clone();
            let doc = self.doc_mut();
            doc.anchor = range.start;
            doc.focus = range.end;
        } else {
            self.scroll_to_source(ranges[i].start);
        }
    }
    pub(crate) fn scroll_to_source(&mut self, src: usize) {
        let Some(lay) = &self.layout else { return };
        let g = self.geom();
        let view_h = (g.body_bottom - g.body_top).max(1.0);
        let max_scroll = (lay.total_height - view_h + 120.0).max(0.0);
        let target = lay
            .blocks
            .iter()
            .find(|b| src >= b.start && src <= b.end)
            .map(|b| (b.y - 80.0).max(0.0))
            .unwrap_or(0.0);
        self.doc_mut().scroll_y = target.min(max_scroll);
        self.sync_outline();
    }
    pub(crate) fn replace_one(&mut self) {
        let ranges = match self.find_ranges_on(&self.doc().text) {
            Ok(r) => r,
            Err(()) => {
                self.toast("无效正则");
                return;
            }
        };
        if ranges.is_empty() {
            self.toast("没有可替换的匹配");
            return;
        }
        let range = ranges[self.match_cursor.min(ranges.len() - 1)].clone();
        let template = self.replace.text.clone();
        // 正则模式下支持 $1 / ${name} 捕获组展开；普通查找按字面量替换
        let replacement = app::find::expand_replacement(
            self.regex_mode,
            &template,
            &self.doc().text,
            &range,
            self.case_sensitive,
            self.whole_word,
            &self.find.text,
        )
        .unwrap_or(template);
        let matched = self.doc().text[range.clone()].to_string();
        let final_text = if self.preserve_case {
            app::find::preserve_case(&replacement, &matched)
        } else {
            replacement
        };
        let doc = self.doc_mut();
        let cs = doc.app.document.byte_to_char(range.start);
        let ce = doc.app.document.byte_to_char(range.end);
        doc.send(Message::Edit {
            span: cs..ce,
            insert: final_text,
        });
        doc.clamp();
        self.toast("已替换");
    }
    pub(crate) fn replace_all(&mut self) {
        let src = self.doc().text.clone();
        let edits = match app::find::replace_all_edits(
            &src,
            &self.find.text,
            self.case_sensitive,
            self.whole_word,
            self.regex_mode,
            self.find_scope.as_ref(),
            &self.replace.text,
            self.preserve_case,
        ) {
            Ok(edits) => edits,
            Err(()) => {
                self.toast("无效正则");
                return;
            }
        };
        if edits.is_empty() {
            self.toast("没有可替换的匹配");
            return;
        }
        let count = edits.len();
        let doc = self.doc_mut();
        let spans: Vec<(Range<usize>, String)> = edits
            .into_iter()
            .map(|(r, text)| {
                (
                    doc.app.document.byte_to_char(r.start)..doc.app.document.byte_to_char(r.end),
                    text,
                )
            })
            .collect();
        for (span, insert) in spans.into_iter().rev() {
            doc.send(Message::Edit { span, insert });
        }
        doc.select_bytes(0, 0);
        self.match_cursor = 0;
        self.toast(format!("已替换 {count} 处"));
    }
    pub(crate) fn toggle_find_scope(&mut self) {
        if self.find_scope.is_some() {
            self.find_scope = None;
            return;
        }
        let range = self.doc().selection();
        if range.is_empty() {
            self.toast("先在正文里选中一段，才能只在选区内查找");
        } else {
            self.find_scope = Some(range);
            self.match_cursor = 0;
        }
    }
}
