use super::*;

impl WindowApp {
    fn workspace_hover_tip(&self) -> Option<(String, Rect)> {
        if self.state.ws_root.is_none()
            || self.state.dialog.is_some()
            || self.state.confirm.is_some()
            || self.state.menu_open.is_some()
        {
            return None;
        }
        let p = self.cursor;
        let hits = &self.state.hits;
        for (action, r) in &hits.ws_head_buttons {
            if r.hit(p) {
                let label = match action.as_str() {
                    "new-file" => "新建文件",
                    "new-folder" => "新建文件夹",
                    "refresh" => "刷新目录",
                    "reveal-root" => "在资源管理器中显示",
                    "close" => "关闭工作区",
                    _ => "",
                };
                if !label.is_empty() {
                    return Some((label.to_owned(), *r));
                }
            }
        }
        if hits.ws_search_case.hit(p) {
            return Some(("区分大小写".to_owned(), hits.ws_search_case));
        }
        if hits.ws_search_filter.hit(p) {
            return Some(("按文件名过滤目录树".to_owned(), hits.ws_search_filter));
        }
        for (action, path, _, r) in &hits.ws_row_actions {
            if r.hit(p) {
                let base = match action.as_str() {
                    "new-file" => "在此新建文件",
                    "new-folder" => "在此新建文件夹",
                    "rename" => "重命名",
                    "reveal" => "在资源管理器中显示",
                    "delete" => "删除",
                    _ => "",
                };
                if base.is_empty() {
                    continue;
                }
                let name = Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let label = if name.is_empty() {
                    base.to_owned()
                } else {
                    format!("{base}「{name}」")
                };
                return Some((label, *r));
            }
        }
        None
    }

    fn title_button_at(&self, p: (f32, f32)) -> Option<TitleButton> {
        if self.state.dialog.is_some() || self.state.confirm.is_some() {
            return None;
        }
        let hits = &self.state.hits;
        if hits.tb_close.hit(p) {
            Some(TitleButton::Close)
        } else if hits.tb_max.hit(p) {
            Some(TitleButton::Max)
        } else if hits.tb_min.hit(p) {
            Some(TitleButton::Min)
        } else {
            None
        }
    }

    pub(crate) fn handle_mouse_press(&mut self, window: &Arc<Window>, p: (f32, f32)) {
        // 边缘缩放
        if let Some(dir) = self.resize_edge() {
            let _ = window.drag_resize_window(dir);
            return;
        }
        // 确认框
        if self.state.confirm.is_some() {
            let hits = self.state.hits.clone();
            for (name, r) in &hits.confirm_buttons {
                if r.hit(p) {
                    let a = name.clone();
                    self.handle_confirm(&a);
                    return;
                }
            }
            return;
        }
        // 弹窗
        if self.state.dialog.is_some() {
            let hits = self.state.hits.clone();
            if self.state.open_select.is_some() {
                if let Some((idx, _)) = hits.select_rows.iter().find(|(_, r)| r.hit(p)) {
                    let idx = *idx;
                    self.state.choose_select(Some(idx));
                    return;
                }
                if let Some((name, _)) = hits
                    .dialog_buttons
                    .iter()
                    .find(|(name, r)| (name == "font" || name == "startup-view") && r.hit(p))
                {
                    let binding = if name == "font" {
                        SelectBinding::Font
                    } else {
                        SelectBinding::StartupView
                    };
                    self.state.toggle_select_menu(binding);
                    return;
                }
                if hits.select_panel.hit(p) {
                    return;
                }
                self.state.close_select_menu();
            }
            for (name, r) in &hits.dialog_buttons {
                if r.hit(p) {
                    self.dialog_button(name);
                    return;
                }
            }
            if hits.dialog.ok.hit(p) {
                self.state.dialog = None;
                self.state.close_select_menu();
                return;
            }
            if hits.dialog.reset.hit(p) {
                self.state.prefs = Prefs::default();
                return;
            }
            return;
        }
        // 菜单
        if self.state.menu_open.is_some() {
            let hits = self.state.hits.clone();
            for r in &hits.submenu_rows {
                if r.rect.hit(p) {
                    if !r.action.is_empty() {
                        let a = r.action.clone();
                        self.close_menu_state();
                        self.run_action(&a);
                    }
                    return;
                }
            }
            for r in &hits.menu_rows {
                if r.rect.hit(p) {
                    let idx = r.idx;
                    if let Some(_) = r.sub {
                        self.state.menu_focus = Some(idx);
                        self.state.sub_focus = None;
                        self.state.sub_open = if self.state.sub_open == Some(idx) {
                            None
                        } else {
                            Some(idx)
                        };
                    } else if !r.action.is_empty() {
                        let a = r.action.clone();
                        self.close_menu_state();
                        self.run_action(&a);
                    }
                    return;
                }
            }
            let on_menu_button = hits.menu_buttons.iter().any(|(_, r)| r.hit(p));
            if !hits.menu_popup.hit(p) && !hits.submenu.hit(p) && !on_menu_button {
                self.close_menu_state();
                return;
            }
        }
        // 标题栏按钮
        if self.state.hits.tb_min.hit(p) {
            window.set_minimized(true);
            return;
        }
        if self.state.hits.tb_max.hit(p) {
            window.set_maximized(!window.is_maximized());
            return;
        }
        if self.state.hits.tb_close.hit(p) {
            self.request_close();
            return;
        }
        for (menu, r) in self.state.hits.menu_buttons.clone() {
            if r.hit(p) {
                if self.state.menu_open == Some(menu) {
                    self.close_menu_state();
                } else {
                    self.state.menu_open = Some(menu);
                    self.state.sub_open = None;
                    self.state.menu_focus = None;
                    self.state.sub_focus = None;
                }
                self.state.find_menu_open = false;
                return;
            }
        }
        if p.1 < TITLE_H {
            let now = Instant::now();
            if let Some(t) = self.last_title_click {
                if now.duration_since(t) < Duration::from_millis(350) {
                    window.set_maximized(!window.is_maximized());
                    self.last_title_click = None;
                    return;
                }
            }
            self.last_title_click = Some(now);
            let _ = window.drag_window();
            return;
        }
        // 标签栏
        for (i, tab_r, close_r) in self.state.hits.tabs.clone() {
            if close_r.hit(p) {
                self.state.request_close_doc(i);
                return;
            }
            if tab_r.hit(p) {
                self.state.switch_doc(i);
                return;
            }
        }
        if self.state.hits.tab_new.hit(p) {
            self.state.new_tab();
            return;
        }
        // 表格工具条
        for (action, r) in self.state.hits.table_buttons.clone() {
            if r.hit(p) {
                let a = action.clone();
                self.state.table_op(&a);
                self.invalidate();
                return;
            }
        }
        // 查找栏
        if self.state.find_open && self.handle_find_click(p) {
            return;
        }
        // 侧栏：工作区头部 / 搜索 / 目录树 / 搜索结果
        if self.state.ws_root.is_some() {
            let hits = self.state.hits.clone();
            for (action, r) in &hits.ws_head_buttons {
                if r.hit(p) {
                    match action.as_str() {
                        "new-file" => {
                            self.state.focus_field = FocusField::Doc;
                            if let Some(root) = self.state.ws_root.as_ref().map(|r| r.path.clone())
                            {
                                self.state.start_ws_inline(
                                    WsInlineKind::NewFile,
                                    root,
                                    None,
                                    false,
                                    String::new(),
                                );
                            }
                        }
                        "new-folder" => {
                            self.state.focus_field = FocusField::Doc;
                            if let Some(root) = self.state.ws_root.as_ref().map(|r| r.path.clone())
                            {
                                self.state.start_ws_inline(
                                    WsInlineKind::NewFolder,
                                    root,
                                    None,
                                    false,
                                    String::new(),
                                );
                            }
                        }
                        "refresh" => self.state.refresh_workspace(),
                        "reveal-root" => {
                            if let Some(root) = self.state.ws_root.as_ref().map(|r| r.path.clone())
                            {
                                if !open_dir(Path::new(&root)) {
                                    self.state.toast("无法打开目录");
                                }
                            }
                        }
                        "close" => {
                            self.state.ws_root = None;
                            self.state.ws_inline = None;
                            self.state.ws_context = None;
                            self.state.ws_search.clear();
                            self.state.ws_search_hits.clear();
                            self.state.ws_search_truncated = false;
                            self.state.ws_search_pending = None;
                            self.state.ws_filter_tree = false;
                            self.state.ws_scroll = 0;
                            self.state.focus_field = FocusField::Doc;
                            self.state.invalidate_ws_rows();
                        }
                        _ => {}
                    }
                    self.invalidate();
                    return;
                }
            }
            if hits.ws_search.hit(p) {
                self.state.focus_field = FocusField::WorkspaceSearch;
                self.state.ws_inline = None;
                self.invalidate();
                return;
            }
            if hits.ws_search_case.hit(p) {
                self.state.ws_search_case = !self.state.ws_search_case;
                self.state.ws_scroll = 0;
                if !self.state.ws_search.trim().is_empty() {
                    self.state.ws_search_pending = Some(Instant::now() - Duration::from_secs(1));
                }
                self.invalidate();
                return;
            }
            if hits.ws_search_filter.hit(p) {
                self.state.ws_filter_tree = !self.state.ws_filter_tree;
                self.state.ws_scroll = 0;
                if !self.state.ws_search.trim().is_empty() {
                    self.state.ws_search_pending = Some(Instant::now() - Duration::from_secs(1));
                }
                self.invalidate();
                return;
            }
            if hits.ws_inline_input.hit(p) {
                return;
            }
            if self.state.ws_inline.is_some() {
                self.state.ws_inline = None;
            }
            for (action, path, is_dir, r) in &hits.ws_row_actions {
                if r.hit(p) {
                    self.run_ws_row_action(action, path, *is_dir);
                    return;
                }
            }
            for (idx, r) in &hits.ws_hits {
                if r.hit(p) {
                    if let Some(hit) = self.state.ws_search_hits.get(*idx).cloned() {
                        self.state.open_path(PathBuf::from(&hit.path));
                        let doc = self.state.doc_mut();
                        doc.select_bytes(hit.byte, hit.byte);
                        doc.clamp();
                        self.state.scroll_to_source(hit.byte);
                        self.state.scroll_to_caret = true;
                        self.state.focus_field = FocusField::Doc;
                    }
                    self.invalidate();
                    return;
                }
            }
            for (row, r) in &hits.ws_rows {
                if r.hit(p) {
                    self.state.focus_field = FocusField::Doc;
                    if row.dir {
                        self.state.toggle_ws_node(&row.path);
                    } else {
                        self.state.open_path(PathBuf::from(&row.path));
                    }
                    self.invalidate();
                    return;
                }
            }
        }
        // 侧栏大纲
        for (i, r, y) in self.state.hits.outline.clone() {
            if r.hit(p) {
                self.state.outline_active = i;
                let max = self.state.max_scroll();
                self.state.doc_mut().scroll_y = (y - 80.0).clamp(0.0, max);
                self.state.ensure_outline_visible();
                return;
            }
        }
        if self.state.hits.empty_new.hit(p) {
            self.run_action("new-file");
            return;
        }
        if self.state.hits.empty_open.hit(p) {
            self.run_action("open-file");
            return;
        }
        if self.state.hits.empty_folder.hit(p) {
            self.run_action("open-folder");
            return;
        }
        // 文档滚动条：点轨道任意处跳转并开始拖动，按住滑块拖动时保持抓取偏移。
        if let Some(sb) = scrollbar_geom(&self.state) {
            if sb.track.hit(p) {
                if sb.thumb.hit(p) {
                    self.state.scrollbar_drag = Some(p.1 - sb.thumb.y);
                } else {
                    let room = (sb.view_h - sb.thumb.h).max(1.0);
                    let ratio = ((p.1 - sb.track.y - sb.thumb.h * 0.5) / room).clamp(0.0, 1.0);
                    self.state.set_scroll_ratio(ratio);
                    self.state.scrollbar_drag = Some(sb.thumb.h * 0.5);
                }
                self.invalidate();
                return;
            }
        }
        // 文档区
        let g = self.state.geom();
        let doc_rect = Rect::new(
            g.sidebar_w,
            g.body_top,
            g.w - g.sidebar_w,
            g.body_bottom - g.body_top,
        );
        if doc_rect.hit(p) && self.state.mode == Mode::Reading {
            if let Some(src) = hit_doc(&self.state, p) {
                if let Some(link) = doc::link_at(&self.state.doc().text, src) {
                    if !link.is_image && !open_url(&link.url) {
                        self.state.toast("无法打开链接");
                        self.invalidate();
                    }
                }
            }
            return;
        }
        if doc_rect.hit(p) && self.state.mode != Mode::Reading {
            self.state.focus_field = FocusField::Doc;
            self.state.find_menu_open = false;
            self.desired_x = None;
            // 编辑态 Ctrl/Cmd+Click 打开外链（单击仍落光标）
            if self.modifiers.control_key() || self.modifiers.super_key() {
                if let Some(src) = hit_doc(&self.state, p) {
                    if let Some(link) = doc::link_at(&self.state.doc().text, src) {
                        if !link.is_image {
                            if !open_url(&link.url) {
                                self.state.toast("无法打开链接");
                                self.invalidate();
                            }
                            return;
                        }
                    }
                }
            }
            if let Some(src) = hit_doc(&self.state, p) {
                let now = Instant::now();
                let double = self.state.last_click.is_some_and(|(t, pos)| {
                    now.duration_since(t) < Duration::from_millis(400) && pos == src
                });
                let shift = self.modifiers.shift_key();
                let doc = self.state.doc_mut();
                if double {
                    let (a, b) = word_range(&doc.text, src);
                    doc.select_bytes(a, b);
                    doc.clamp();
                    self.state.last_click = None;
                } else {
                    doc.click_byte(src, shift);
                    doc.clamp();
                }
                self.state.mouse_selecting = true;
            }
        }
    }

    pub(crate) fn handle_ime(&mut self, ime: Ime) {
        match ime {
            Ime::Enabled => self.state.ime_enabled = true,
            Ime::Disabled => {
                self.state.ime_enabled = false;
                self.state.preedit.clear();
                let doc = self.state.doc_mut();
                if doc.app.composing {
                    doc.send(Message::CompositionCancel);
                }
            }
            Ime::Preedit(text, _) => {
                let editing_doc = self.state.mode != Mode::Reading
                    && self.state.focus_field == FocusField::Doc
                    && self.state.dialog.is_none();
                if editing_doc && !text.is_empty() {
                    let doc = self.state.doc_mut();
                    if !doc.source_active && !doc.app.composing {
                        doc.send(Message::CompositionStart);
                    }
                }
                self.state.preedit = text;
            }
            Ime::Commit(text) => {
                self.state.preedit.clear();
                self.desired_x = None;
                if self.state.dialog.is_some() {
                    return;
                }
                if let Some(inl) = self.state.ws_inline.as_mut() {
                    inl.value.push_str(&text);
                    self.invalidate();
                    return;
                }
                if self.state.focus_field == FocusField::WorkspaceSearch
                    && self.state.ws_root.is_some()
                {
                    self.state.ws_search.push_str(&text);
                    self.state.ws_search_pending = Some(Instant::now());
                    self.invalidate();
                    return;
                }
                if self.state.find_open && self.state.focus_field != FocusField::Doc {
                    let field = if self.state.focus_field == FocusField::Find {
                        &mut self.state.find
                    } else {
                        &mut self.state.replace
                    };
                    field.text.push_str(&text);
                    self.state.match_cursor = 0;
                } else if self.state.mode != Mode::Reading {
                    self.state.focus_field = FocusField::Doc;
                    let doc = self.state.doc_mut();
                    if doc.source_active {
                        doc.insert_text(&text);
                    } else if doc.app.composing {
                        doc.send(Message::CompositionCommit { text });
                        doc.clamp();
                    } else {
                        doc.send(Message::InsertText { text });
                        doc.clamp();
                    }
                    self.state.scroll_to_caret = true;
                }
            }
        }
    }

    pub(crate) fn handle_wheel(&mut self, delta: MouseScrollDelta, p: (f32, f32)) {
        if self.state.open_select.is_some() && self.state.hits.select_panel.hit(p) {
            let step = match delta {
                MouseScrollDelta::LineDelta(_, y) => -y.signum() as isize,
                MouseScrollDelta::PixelDelta(pos) => {
                    if pos.y > 0.0 {
                        -1
                    } else if pos.y < 0.0 {
                        1
                    } else {
                        0
                    }
                }
            };
            if step != 0 {
                self.state.scroll_select_menu(step);
            }
            return;
        }
        let g = self.state.geom();
        if p.0 >= g.sidebar_w && p.1 >= g.body_top && p.1 <= g.body_bottom {
            let dy = match delta {
                MouseScrollDelta::LineDelta(_, y) => -y * 48.0,
                MouseScrollDelta::PixelDelta(pos) => -pos.y as f32 / self.state.scale,
            };
            self.state.scroll_by(dy);
        } else if p.0 < g.sidebar_w && p.1 >= g.body_top && p.1 <= g.body_bottom {
            // 侧栏工作区文件列表滚动
            let step = match delta {
                MouseScrollDelta::LineDelta(_, y) => y,
                MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 40.0,
            };
            let dir = if step < 0.0 {
                1
            } else if step > 0.0 {
                -1
            } else {
                0
            };
            let outline_top = self.state.outline_layout(&g).0;
            if self.state.ws_root.is_none() || p.1 >= outline_top {
                self.state.scroll_outline_by(dir);
            } else if self.state.ws_root.is_some() {
                let query = self.state.ws_search.trim().to_string();
                let n = if query.is_empty() {
                    self.state.ws_rows().len()
                } else {
                    self.state.ws_search_hits.len()
                };
                if n > 0 {
                    let visible = self.state.ws_visible_rows().max(1);
                    let max = n.saturating_sub(visible) as isize;
                    let cur = self.state.ws_scroll as isize;
                    self.state.ws_scroll = (cur + dir).clamp(0, max) as usize;
                }
            }
        }
    }

    pub(crate) fn handle_window_event(&mut self, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if let Some(adapter) = self.accesskit.as_mut() {
            adapter.process_event(&window, &event);
        }
        match event {
            WindowEvent::CloseRequested => self.request_close(),
            WindowEvent::Resized(size) => {
                let scale = window.scale_factor() as f32;
                self.state.scale = scale;
                let maximized = window.is_maximized();
                if maximized {
                    self.state.window_maximized = true;
                } else {
                    self.state.window_maximized = false;
                    self.state.window_size =
                        (size.width as f32 / scale, size.height as f32 / scale);
                }
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.invalidate();
            }
            WindowEvent::Moved(pos) => {
                if !window.is_maximized() {
                    let scale = window.scale_factor() as f32;
                    self.state.window_pos = Some((pos.x as f32 / scale, pos.y as f32 / scale));
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let scale = scale_factor as f32;
                self.state.scale = scale;
                let size = window.inner_size();
                if !self.state.window_maximized && !window.is_maximized() {
                    self.state.window_size =
                        (size.width as f32 / scale, size.height as f32 / scale);
                }
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.invalidate();
            }
            WindowEvent::ThemeChanged(theme) => {
                self.state.system_dark = theme == winit::window::Theme::Dark;
                self.invalidate();
            }
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers = m.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_physical = (position.x, position.y);
                let sc = self.state.scale as f64;
                self.cursor = ((position.x / sc) as f32, (position.y / sc) as f32);
                let dragging = self.state.scrollbar_drag.is_some();
                if !dragging {
                    if let Some(idx) = self
                        .state
                        .hits
                        .select_rows
                        .iter()
                        .find(|(_, r)| r.hit(self.cursor))
                        .map(|(i, _)| *i)
                        && self
                            .state
                            .open_select
                            .as_ref()
                            .is_some_and(|open| open.highlighted != idx)
                    {
                        if let Some(open) = self.state.open_select.as_mut() {
                            open.highlighted = idx;
                        }
                        self.invalidate();
                    }
                    // 下拉菜单 / 子菜单 / 右键菜单 / 查找栏菜单的悬停高亮
                    if self.state.menu_open.is_some() {
                        let sub = self
                            .state
                            .hits
                            .submenu_rows
                            .iter()
                            .find(|r| r.rect.hit(self.cursor))
                            .map(|r| r.idx);
                        let main = if sub.is_some() {
                            self.state.menu_focus
                        } else {
                            self.state
                                .hits
                                .menu_rows
                                .iter()
                                .find(|r| r.rect.hit(self.cursor))
                                .map(|r| r.idx)
                        };
                        if main != self.state.menu_focus || sub != self.state.sub_focus {
                            self.state.menu_focus = main;
                            self.state.sub_focus = sub;
                            self.invalidate();
                        }
                    } else if self.state.menu_focus.is_some() || self.state.sub_focus.is_some() {
                        self.state.menu_focus = None;
                        self.state.sub_focus = None;
                        self.invalidate();
                    }
                    let ctx_hover = if self.state.ws_context.is_some() {
                        self.state
                            .hits
                            .ws_context_rows
                            .iter()
                            .position(|(_, r)| r.hit(self.cursor))
                    } else {
                        None
                    };
                    if ctx_hover != self.state.ws_context_hover {
                        self.state.ws_context_hover = ctx_hover;
                        self.invalidate();
                    }
                    let find_menu_hover = self.state.find_menu_open
                        && self.state.hits.find_menu_item.hit(self.cursor);
                    if find_menu_hover != self.state.find_menu_hover {
                        self.state.find_menu_hover = find_menu_hover;
                        self.invalidate();
                    }
                    let hover = self.title_button_at(self.cursor);
                    if hover != self.state.hover_title {
                        self.state.hover_title = hover;
                        self.invalidate();
                    }
                    let tip = self.workspace_hover_tip();
                    let tip_changed = self
                        .state
                        .hover_tip
                        .as_ref()
                        .map(|(text, rect)| Some((text.clone(), *rect)))
                        .unwrap_or(None)
                        != tip;
                    if tip_changed {
                        self.state.hover_tip = tip;
                        self.invalidate();
                    }
                }
                let hover_scroll = dragging
                    || scrollbar_geom(&self.state).is_some_and(|sb| sb.track.hit(self.cursor));
                if hover_scroll != self.state.scrollbar_hover {
                    self.state.scrollbar_hover = hover_scroll;
                    self.invalidate();
                }
                if let Some(offset) = self.state.scrollbar_drag {
                    let old_scroll = self.state.doc().scroll_y;
                    if let Some(sb) = scrollbar_geom(&self.state) {
                        let room = (sb.view_h - sb.thumb.h).max(1.0);
                        let top = (self.cursor.1 - offset).clamp(sb.track.y, sb.track.y + room);
                        self.state.set_scroll_ratio((top - sb.track.y) / room);
                    } else {
                        self.state.scrollbar_drag = None;
                    }
                    if (self.state.doc().scroll_y - old_scroll).abs() > 0.001 {
                        self.invalidate();
                    }
                } else if self.state.mouse_selecting && self.state.mode != Mode::Reading {
                    let p = self.cursor;
                    let g = self.state.geom();
                    if p.0 >= g.sidebar_w && p.1 >= g.body_top && p.1 <= g.body_bottom {
                        if let Some(src) = hit_doc(&self.state, p) {
                            let doc = self.state.doc_mut();
                            doc.click_byte(src, true);
                            doc.clamp();
                        }
                    }
                    self.invalidate();
                }
                self.update_cursor_icon(&window);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if button == MouseButton::Right {
                    if state == ElementState::Pressed {
                        let p = self.cursor;
                        self.state.hover_tip = None;
                        self.state.ws_context = if self.state.ws_root.is_some() {
                            self.state.hits.ws_rows.iter().find(|(_, r)| r.hit(p)).map(
                                |(row, _)| crate::model::WsContextMenu {
                                    x: p.0,
                                    y: p.1,
                                    path: row.path.clone(),
                                    dir: row.dir,
                                },
                            )
                        } else {
                            None
                        };
                        self.state.ws_context_hover = None;
                        self.invalidate();
                    }
                    return;
                }
                if button != MouseButton::Left {
                    return;
                }
                match state {
                    ElementState::Pressed => {
                        let p = self.cursor;
                        self.state.hover_tip = None;
                        if let Some(ctx) = self.state.ws_context.clone() {
                            let action = self
                                .state
                                .hits
                                .ws_context_rows
                                .iter()
                                .find(|(_, r)| r.hit(p))
                                .map(|(a, _)| a.clone());
                            self.state.ws_context = None;
                            self.state.ws_context_hover = None;
                            if let Some(action) = action {
                                self.run_ws_row_action(&action, &ctx.path, ctx.dir);
                            } else {
                                self.invalidate();
                            }
                            return;
                        }
                        // 空白标题栏区域开始拖动窗口：内容没有变化，不触发重新排版 / 重传 GPU 缓冲
                        let on_title_drag_area = p.1 < TITLE_H
                            && self.state.dialog.is_none()
                            && self.state.menu_open.is_none()
                            && !self.state.hits.tb_min.hit(p)
                            && !self.state.hits.tb_max.hit(p)
                            && !self.state.hits.tb_close.hit(p)
                            && !self.state.hits.menu_buttons.iter().any(|(_, r)| r.hit(p));
                        self.handle_mouse_press(&window, p);
                        if on_title_drag_area {
                            // drag_window 已交给系统；不要因为一次重绘阻塞拖动
                        } else {
                            self.invalidate();
                        }
                    }
                    ElementState::Released => {
                        self.state.mouse_selecting = false;
                        let was_dragging = self.state.scrollbar_drag.take().is_some();
                        self.state.scrollbar_hover =
                            scrollbar_geom(&self.state).is_some_and(|sb| sb.track.hit(self.cursor));
                        if was_dragging {
                            self.last_ime_rect = None;
                            self.invalidate();
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let p = self.cursor;
                self.handle_wheel(delta, p);
                self.invalidate();
            }
            WindowEvent::Focused(false) => {
                self.state.mouse_selecting = false;
                let mut changed = false;
                if self.state.scrollbar_drag.take().is_some() {
                    changed = true;
                }
                if self.state.scrollbar_hover {
                    self.state.scrollbar_hover = false;
                    changed = true;
                }
                if self.state.hover_title.take().is_some() {
                    changed = true;
                }
                if self.state.hover_tip.take().is_some() {
                    changed = true;
                }
                if changed {
                    self.invalidate();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                let mut changed = false;
                if self.state.scrollbar_drag.take().is_some() {
                    changed = true;
                }
                if self.state.scrollbar_hover {
                    self.state.scrollbar_hover = false;
                    changed = true;
                }
                if self.state.hover_title.take().is_some() {
                    changed = true;
                }
                if self.state.hover_tip.take().is_some() {
                    changed = true;
                }
                if changed {
                    self.invalidate();
                }
            }
            WindowEvent::HoveredFile(_) => {
                self.state.drag_hover = true;
                self.invalidate();
            }
            WindowEvent::HoveredFileCancelled => {
                self.state.drag_hover = false;
                self.invalidate();
            }
            WindowEvent::DroppedFile(path) => {
                self.state.drag_hover = false;
                if path.is_dir() {
                    self.state.open_folder(path);
                } else if is_markdown(&path) {
                    self.state.open_path(path);
                } else {
                    self.state.toast("只支持拖入 Markdown / 文本文件或文件夹");
                }
                self.invalidate();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    self.handle_key(&event);
                    self.invalidate();
                }
            }
            WindowEvent::Ime(ime) => {
                self.handle_ime(ime);
                self.invalidate();
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
            }
            _ => {}
        }
    }
}
