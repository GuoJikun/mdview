use super::*;

impl WindowApp {
    pub(crate) fn handle_key(&mut self, ev: &KeyEvent) {
        if self.state.confirm.is_some() {
            if ev.logical_key == Key::Named(NamedKey::Escape) {
                self.state.confirm = None;
            }
            return;
        }
        if self.state.dialog.is_some() {
            if ev.logical_key == Key::Named(NamedKey::Escape) {
                self.state.dialog = None;
            }
            return;
        }
        // 工作区内联输入（新建 / 重命名）优先承接键盘
        if self.state.ws_inline.is_some() {
            match &ev.logical_key {
                Key::Named(NamedKey::Escape) => self.state.ws_inline = None,
                Key::Named(NamedKey::Enter) => self.state.commit_ws_inline(),
                Key::Named(NamedKey::Backspace) => {
                    if let Some(inl) = self.state.ws_inline.as_mut() {
                        inl.value.pop();
                    }
                }
                Key::Named(NamedKey::Tab) => {}
                _ => {
                    if let Some(text) = ev.text.as_deref() {
                        if !text.is_empty() && !text.chars().any(|c| c.is_control()) {
                            if let Some(inl) = self.state.ws_inline.as_mut() {
                                inl.value.push_str(text);
                            }
                        }
                    }
                }
            }
            self.invalidate();
            return;
        }
        if ev.logical_key == Key::Named(NamedKey::F1) {
            self.run_action("shortcuts");
            return;
        }
        let ctrl = self.modifiers.control_key() || self.modifiers.super_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        let key = &ev.logical_key;
        let vertical = matches!(
            key,
            Key::Named(NamedKey::ArrowUp) | Key::Named(NamedKey::ArrowDown)
        );
        if !vertical {
            self.desired_x = None;
        }
        if ctrl {
            let ch = match key {
                Key::Character(s) => Some(s.to_lowercase()),
                Key::Named(NamedKey::Tab) => {
                    let a = if shift { "prev-tab" } else { "next-tab" };
                    self.run_action(a);
                    return;
                }
                Key::Named(NamedKey::Home) => {
                    self.run_action("doc-start");
                    return;
                }
                Key::Named(NamedKey::End) => {
                    self.run_action("doc-end");
                    return;
                }
                _ => None,
            };
            if let Some(ch) = ch {
                match ch.as_str() {
                    "s" => self.run_action(if shift { "save-as" } else { "save" }),
                    "o" => self.run_action(if shift { "open-folder" } else { "open-file" }),
                    "n" => self.run_action(if shift { "new-window" } else { "new-file" }),
                    "t" => self.run_action("new-tab"),
                    "w" => self.run_action("close-tab"),
                    "r" => self.run_action("reload-file"),
                    "f" => self.run_action("find"),
                    "h" => self.run_action("replace"),
                    "," => self.run_action("settings"),
                    "/" => self.run_action("shortcuts"),
                    "1" => self.run_action("mode-wysiwyg"),
                    "2" => self.run_action("mode-reading"),
                    "3" => self.run_action("mode-source"),
                    "z" => self.run_action("undo"),
                    "y" => self.run_action("redo"),
                    "a" => self.run_action("select-all"),
                    "b" => self.run_action("bold"),
                    "i" => self.run_action(if shift { "insert-image" } else { "italic" }),
                    "e" => self.run_action("inline-code"),
                    "k" => self.run_action("insert-link"),
                    "x" => {
                        if shift {
                            self.run_action("strike")
                        } else {
                            self.run_action("cut")
                        }
                    }
                    "c" => self.run_action("copy"),
                    "v" => self.run_action("paste"),
                    _ => {}
                }
            }
            return;
        }
        if *key == Key::Named(NamedKey::Escape) {
            if self.state.focus_field == FocusField::WorkspaceSearch {
                self.state.ws_search.clear();
                self.state.ws_search_hits.clear();
                self.state.ws_search_truncated = false;
                self.state.ws_search_pending = None;
                self.state.ws_scroll = 0;
                self.state.focus_field = FocusField::Doc;
                return;
            }
            if self.state.find_menu_open {
                self.state.find_menu_open = false;
            } else if self.state.find_open {
                self.state.close_find();
            } else {
                self.state.menu_open = None;
                self.state.sub_open = None;
            }
            return;
        }
        if self.state.focus_field == FocusField::WorkspaceSearch && self.state.ws_root.is_some() {
            match key {
                Key::Named(NamedKey::Backspace) => {
                    self.state.ws_search.pop();
                    self.state.ws_search_pending = Some(Instant::now());
                }
                Key::Named(NamedKey::Enter) => {
                    self.state.ws_search_pending = None;
                    self.state.run_ws_search();
                }
                Key::Named(NamedKey::Tab) => {}
                _ => {
                    if let Some(text) = ev.text.as_deref() {
                        if !text.is_empty() && !text.chars().any(|c| c.is_control()) {
                            self.state.ws_search.push_str(text);
                            self.state.ws_search_pending = Some(Instant::now());
                        }
                    }
                }
            }
            self.invalidate();
            return;
        }
        if self.state.find_open && self.state.focus_field != FocusField::Doc {
            let field = if self.state.focus_field == FocusField::Find {
                &mut self.state.find
            } else {
                &mut self.state.replace
            };
            match key {
                Key::Named(NamedKey::Backspace) => {
                    field.text.pop();
                    self.state.match_cursor = 0;
                }
                Key::Named(NamedKey::Enter) => {
                    if self.state.focus_field == FocusField::Find {
                        self.state.jump_match(!shift);
                    } else {
                        self.state.replace_one();
                    }
                }
                Key::Named(NamedKey::Tab) if self.state.replace_open => {
                    self.state.focus_field = if self.state.focus_field == FocusField::Find {
                        FocusField::Replace
                    } else {
                        FocusField::Find
                    };
                }
                _ => {
                    if let Some(text) = ev.text.as_deref() {
                        if !text.is_empty() && !text.chars().any(|c| c.is_control()) {
                            field.text.push_str(text);
                            self.state.match_cursor = 0;
                        }
                    }
                }
            }
            return;
        }
        if self.state.mode == Mode::Reading {
            match key {
                Key::Named(NamedKey::PageUp) => self.state.scroll_by(-500.0),
                Key::Named(NamedKey::PageDown) => self.state.scroll_by(500.0),
                Key::Named(NamedKey::ArrowUp) => self.state.scroll_by(-60.0),
                Key::Named(NamedKey::ArrowDown) => self.state.scroll_by(60.0),
                _ => {}
            }
            return;
        }
        if !self.state.preedit.is_empty() {
            return;
        }
        let extend = shift;
        match key {
            Key::Named(NamedKey::ArrowLeft) => self.move_caret_horizontal(-1, extend),
            Key::Named(NamedKey::ArrowRight) => self.move_caret_horizontal(1, extend),
            Key::Named(NamedKey::ArrowUp) => self.move_caret_vertical(-1, extend),
            Key::Named(NamedKey::ArrowDown) => self.move_caret_vertical(1, extend),
            Key::Named(NamedKey::Home) => self.caret_to_line_edge(false, extend),
            Key::Named(NamedKey::End) => self.caret_to_line_edge(true, extend),
            Key::Named(NamedKey::Backspace) => {
                self.state.backspace_key();
                self.state.scroll_to_caret = true;
            }
            Key::Named(NamedKey::Delete) => {
                self.state.delete_key();
                self.state.scroll_to_caret = true;
            }
            Key::Named(NamedKey::Enter) => {
                if shift {
                    self.state.hard_break_key();
                } else {
                    self.state.enter_key();
                }
                self.state.scroll_to_caret = true;
            }
            Key::Named(NamedKey::Tab) => {
                self.state.tab_key(shift);
                self.state.scroll_to_caret = true;
            }
            Key::Named(NamedKey::PageUp) => self.state.scroll_by(-500.0),
            Key::Named(NamedKey::PageDown) => self.state.scroll_by(500.0),
            _ => {
                if !alt {
                    if let Some(text) = ev.text.as_deref() {
                        if !text.is_empty() && !text.chars().any(|c| c.is_control()) {
                            self.state.insert_at_selection(text);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn move_caret_horizontal(&mut self, dir: isize, extend: bool) {
        let doc = self.state.doc_mut();
        if !doc.source_active {
            doc.send(Message::MoveCaret {
                delta: if dir < 0 { -1 } else { 1 },
                extend,
            });
            doc.clamp();
            self.state.scroll_to_caret = true;
            return;
        }
        if doc.has_selection() && !extend {
            let r = doc.selection();
            let pos = if dir < 0 { r.start } else { r.end };
            doc.anchor = pos;
            doc.focus = pos;
            return;
        }
        let cur = doc.focus;
        let pos = if dir < 0 {
            prev_char_boundary(&doc.text, cur)
        } else {
            next_char_boundary(&doc.text, cur)
        };
        if extend {
            doc.focus = pos;
        } else {
            doc.anchor = pos;
            doc.focus = pos;
        }
        doc.clamp();
        self.state.scroll_to_caret = true;
    }

    pub(crate) fn move_caret_vertical(&mut self, dir: isize, extend: bool) {
        let g = self.state.geom();
        let doc = self.state.doc();
        let Some(cr) = self
            .state
            .layout
            .as_ref()
            .and_then(|l| l.caret_rect(doc.focus))
        else {
            return;
        };
        // 上下移动保持期望列（经过短行不缩水），直到水平移动 / 点击 / 编辑
        let x = self.desired_x.unwrap_or(cr[0]);
        let screen_x = g.doc_x + x + 1.0;
        let screen_y = g.doc_top + cr[1] - doc.scroll_y + if dir < 0 { -4.0 } else { cr[3] + 4.0 };
        if let Some(src) = hit_doc(&self.state, (screen_x, screen_y)) {
            let doc = self.state.doc_mut();
            doc.click_byte(src, extend);
            doc.clamp();
            self.state.scroll_to_caret = true;
            self.desired_x = Some(x);
        }
    }

    pub(crate) fn caret_to_line_edge(&mut self, end: bool, extend: bool) {
        // 优先按视觉行（软换行后的行首/行尾）；拿不到时退回逻辑行
        if let Some(pos) = self.state.visual_line_edge(end) {
            let doc = self.state.doc_mut();
            doc.focus_byte_with(
                pos,
                extend,
                if end {
                    markdown::Gravity::Downstream
                } else {
                    markdown::Gravity::Upstream
                },
            );
            doc.clamp();
            self.state.scroll_to_caret = true;
            return;
        }
        let doc = self.state.doc_mut();
        let pos = if end {
            doc.text[doc.focus.min(doc.text.len())..]
                .find('\n')
                .map(|i| doc.focus.min(doc.text.len()) + i)
                .unwrap_or(doc.text.len())
        } else {
            doc.text[..doc.focus.min(doc.text.len())]
                .rfind('\n')
                .map(|i| i + 1)
                .unwrap_or(0)
        };
        doc.focus_byte_with(
            pos,
            extend,
            if end {
                markdown::Gravity::Downstream
            } else {
                markdown::Gravity::Upstream
            },
        );
        doc.clamp();
        self.state.scroll_to_caret = true;
    }
}
