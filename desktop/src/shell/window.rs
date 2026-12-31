use super::*;

impl WindowApp {
    pub(crate) fn new(
        proxy: EventLoopProxy<AppEvent>,
        is_primary: bool,
        show_recovery: bool,
    ) -> Self {
        let mut state = State::new();
        state.event_proxy = Some(proxy);
        state.load_persisted();
        let mut saved_window = CachedWindowState::default();
        if is_primary {
            saved_window = window_state::load(&persist::config_dir());
            state.window_size = (saved_window.width, saved_window.height);
            state.window_pos = saved_window.x.zip(saved_window.y);
            state.window_maximized = saved_window.maximized;
        }
        let saved_cfg = state.stored_config();
        let saved_recent = state.recent.clone();
        if show_recovery {
            let recovered = persist::list_backups();
            if !recovered.is_empty() {
                state.confirm = Some(ConfirmState::recover(recovered.len()));
                state.pending_recovery = recovered;
            }
        }
        let now = Instant::now();
        Self {
            state,
            window: None,
            gpu: None,
            modifiers: ModifiersState::empty(),
            cursor: (0.0, 0.0),
            cursor_physical: (0.0, 0.0),
            should_exit: false,
            is_primary,
            last_title_click: None,
            scene_cache: None,
            ui_text_cache: Default::default(),
            needs_repaint: true,
            desired_x: None,
            last_watch: now,
            last_periodic: now,
            last_config_sync: now,
            saved_cfg,
            saved_recent,
            saved_window,
            backdrop_dark: None,
            accesskit: None,
            accesskit_dirty: true,
            last_title: String::new(),
            last_cursor: Some(CursorIcon::Default),
            last_ime_rect: None,
            next_frame: now,
        }
    }

    /// 创建系统窗口与 GPU 表面。`spawn` 为新窗口的级联位置与尺寸（逻辑像素）。
    pub(crate) fn create(
        event_loop: &ActiveEventLoop,
        initial_file: Option<PathBuf>,
        proxy: EventLoopProxy<AppEvent>,
        is_primary: bool,
        show_recovery: bool,
        spawn: Option<(f32, f32, f32, f32)>,
    ) -> Self {
        let mut app = Self::new(proxy, is_primary, show_recovery);
        if let Some((x, y, w, h)) = spawn {
            app.state.window_pos = Some((x, y));
            app.state.window_size = (w, h);
            if !is_primary {
                app.state.window_maximized = false;
            }
        } else if !is_primary {
            app.state.window_pos = None;
            app.state.window_maximized = false;
        }
        let (win_w, win_h) = app.state.window_size;
        let mut attrs = Window::default_attributes()
            .with_title(APP_NAME)
            .with_inner_size(LogicalSize::new(win_w, win_h))
            .with_min_inner_size(LogicalSize::new(
                window_state::MIN_WIDTH,
                window_state::MIN_HEIGHT,
            ))
            .with_decorations(false)
            .with_visible(false);
        if let Ok(icon_image) =
            image::load_from_memory(include_bytes!("../../../design/icons/export/64x64.png"))
        {
            let rgba = icon_image.to_rgba8();
            let (width, height) = rgba.dimensions();
            if let Ok(icon) = winit::window::Icon::from_rgba(rgba.into_raw(), width, height) {
                attrs = attrs.with_window_icon(Some(icon));
            }
        }
        if let Some((x, y)) = app.state.window_pos {
            attrs = attrs.with_position(LogicalPosition::new(x, y));
        }
        // 无边框窗口在支持的平台启用系统窗口阴影：
        // Windows 用 DWM 的 undecorated shadow，macOS 用 NSWindow.hasShadow。
        // 其余平台（X11 / Wayland）由窗口管理器 / 合成器决定是否给阴影。
        // Windows 用无重定向位图的透明窗口 + DirectComposition 交换链承载 Mica：
        // 有 GDI 重定向表面垫在下面会把系统底材盖成一块白板。macOS 的透明窗口
        // 让 NSVisualEffectView 透出来。
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs
                .with_undecorated_shadow(true)
                .with_transparent(true)
                .with_no_redirection_bitmap(true);
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs = attrs.with_has_shadow(true).with_transparent(true);
        }
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        let ak_proxy = app
            .state
            .event_proxy
            .clone()
            .expect("event loop proxy missing before window creation");
        let adapter =
            accesskit_winit::Adapter::with_event_loop_proxy(event_loop, &window, ak_proxy);
        app.accesskit = Some(adapter);
        window.set_ime_allowed(true);
        let scale = window.scale_factor() as f32;
        if let Some(theme) = window.theme() {
            app.state.system_dark = theme == winit::window::Theme::Dark;
        }
        // 底材要在首帧绘制前挂上，避免第一帧按纯色画出来再闪一下。
        app.sync_backdrop(&window);
        let size = window.inner_size();
        app.state.scale = scale;
        let actual = (size.width as f32 / scale, size.height as f32 / scale);
        if !app.state.window_maximized {
            app.state.window_size = actual;
        }
        if app.state.window_pos.is_none() {
            if let Ok(pos) = window.outer_position() {
                app.state.window_pos = Some((pos.x as f32 / scale, pos.y as f32 / scale));
            }
        }
        app.state.event_window = Some(window.id());
        if app.state.window_maximized {
            window.set_maximized(true);
        }
        if let Some(path) = initial_file {
            app.state.open_path(path);
        }
        let gpu = create_window_gpu(window.clone());
        app.gpu = Some(gpu);
        if let (Some(proxy), Some(gpu)) = (app.state.event_proxy.clone(), app.gpu.as_mut()) {
            let wid = window.id();
            gpu.gpu.set_image_wake(Arc::new(move || {
                let _ = proxy.send_event(AppEvent::ImageReady { window: wid });
            }));
        }
        app.window = Some(window.clone());
        window.set_visible(true);
        app.needs_repaint = true;
        app.request_redraw();
        app.next_frame = Instant::now() + Duration::from_millis(15);
        app
    }

    pub(crate) fn update_accessibility(&mut self) {
        let Some(adapter) = self.accesskit.as_mut() else {
            return;
        };
        let state = &self.state;
        adapter.update_if_active(|| crate::accessibility::build_tree_update(state, &state.hits));
        self.accesskit_dirty = false;
    }

    pub(crate) fn handle_accesskit_event(&mut self, event: accesskit_winit::WindowEvent) {
        match event {
            accesskit_winit::WindowEvent::InitialTreeRequested => {
                self.accesskit_dirty = true;
                self.invalidate();
            }
            accesskit_winit::WindowEvent::AccessibilityDeactivated => {}
            accesskit_winit::WindowEvent::ActionRequested(request) => {
                if let Some(action) =
                    crate::accessibility::action_for_request(&self.state, &request)
                {
                    self.run_access_action(action);
                }
            }
        }
    }

    fn run_access_action(&mut self, action: crate::accessibility::AccessAction) {
        use crate::accessibility::AccessAction as A;
        match action {
            A::Minimize => {
                if let Some(window) = &self.window {
                    window.set_minimized(true);
                }
            }
            A::Maximize => {
                if let Some(window) = &self.window {
                    window.set_maximized(!window.is_maximized());
                }
            }
            A::CloseWindow => self.request_close(),
            A::MenuButton(idx) => {
                if let Some(menu) = crate::menu::MENU_ORDER.get(idx).copied() {
                    if self.state.menu_open == Some(menu) {
                        self.close_menu_state();
                    } else {
                        self.open_menu_with_focus(menu);
                    }
                }
            }
            A::MenuRow(idx) => {
                let Some(menu) = self.state.menu_open else {
                    return;
                };
                let items = crate::menu::menu_items(&self.state, menu);
                let Some(item) = items.get(idx) else {
                    return;
                };
                if let Some(kind) = item.sub {
                    let subs = crate::menu::submenu_items(&self.state, kind);
                    self.state.sub_open = Some(idx);
                    self.state.sub_focus = subs.iter().position(|s| !s.action.is_empty());
                    self.state.menu_focus = Some(idx);
                } else if !item.action.is_empty() {
                    let action = item.action.to_string();
                    self.close_menu_state();
                    self.run_action(&action);
                }
            }
            A::SubRow(idx) => {
                let Some(menu) = self.state.menu_open else {
                    return;
                };
                let Some(parent) = self.state.sub_open else {
                    return;
                };
                let Some(kind) = crate::menu::menu_items(&self.state, menu)
                    .get(parent)
                    .and_then(|item| item.sub)
                else {
                    return;
                };
                let subs = crate::menu::submenu_items(&self.state, kind);
                if let Some(item) = subs.get(idx) {
                    let action = item.action.clone();
                    if !action.is_empty() {
                        self.close_menu_state();
                        self.run_action(&action);
                    }
                }
            }
            A::Dialog(name) => {
                if name == "ok" {
                    self.state.dialog = None;
                    self.state.close_select_menu();
                } else if name == "reset" {
                    self.state.prefs = Prefs::default();
                    self.state.close_select_menu();
                } else {
                    self.dialog_button(&name);
                }
            }
            A::Confirm(name) => self.handle_confirm(&name),
            A::Tab(idx) => self.state.switch_doc(idx),
            A::Outline(idx) => {
                self.state.outline_active = idx;
                if let Some(y) = self
                    .state
                    .layout
                    .as_ref()
                    .and_then(|l| l.outline.get(idx))
                    .map(|h| h.y)
                {
                    let max = self.state.max_scroll();
                    self.state.doc_mut().scroll_y = (y - 80.0).clamp(0.0, max);
                }
            }
        }
        self.invalidate();
        self.accesskit_dirty = true;
    }

    /// 把本窗口相对上次快照改过的共享偏好字段覆盖到最新磁盘配置上。
    pub(crate) fn merge_save_config(&self, local: &persist::StoredConfig) {
        let base = &self.saved_cfg;
        let mut next = persist::load_config();
        let mut changed = false;
        if local.theme != base.theme {
            next.theme = local.theme.clone();
            changed = true;
        }
        if local.font != base.font {
            next.font = local.font.clone();
            changed = true;
        }
        if local.font_size != base.font_size {
            next.font_size = local.font_size;
            changed = true;
        }
        if local.width != base.width {
            next.width = local.width;
            changed = true;
        }
        if local.tab_width != base.tab_width {
            next.tab_width = local.tab_width;
            changed = true;
        }
        if local.startup_view != base.startup_view {
            next.startup_view = local.startup_view.clone();
            changed = true;
        }
        if local.autosave != base.autosave {
            next.autosave = local.autosave;
            changed = true;
        }
        if local.workspace != base.workspace {
            next.workspace = local.workspace.clone();
            changed = true;
        }
        if changed {
            let _ = persist::save_config(&next);
        }
    }

    /// 当前窗口几何快照，交给 `plugins::window_state` 缓存。
    pub(crate) fn window_state_snapshot(&self) -> CachedWindowState {
        CachedWindowState {
            width: self.state.window_size.0,
            height: self.state.window_size.1,
            x: self.state.window_pos.map(|p| p.0),
            y: self.state.window_pos.map(|p| p.1),
            maximized: self.state.window_maximized,
        }
    }

    /// 只由主窗口写几何缓存；几何没变就不落盘。
    pub(crate) fn sync_window_state(&mut self) {
        if !self.is_primary {
            return;
        }
        let current = self.window_state_snapshot();
        if current != self.saved_window {
            let _ = window_state::save(&persist::config_dir(), &current);
            self.saved_window = current;
        }
    }

    /// 同步共享配置、窗口几何与最近打开：只写本窗口改动的字段，最近打开与磁盘合并。
    pub(crate) fn sync_persisted(&mut self) {
        let local = self.state.stored_config();
        self.merge_save_config(&local);
        self.saved_cfg = local;
        self.sync_window_state();
        let disk = persist::load_recent();
        if self.state.recent != self.saved_recent {
            let mut merged = self.state.recent.clone();
            for p in disk {
                if !merged.iter().any(|x| same_path(x, &p)) {
                    merged.push(p);
                }
            }
            merged.truncate(10);
            let _ = persist::save_recent(&merged);
            self.state.recent = merged.clone();
            self.saved_recent = merged;
        } else if disk != self.saved_recent {
            self.state.recent = disk.clone();
            self.saved_recent = disk;
        }
    }

    /// 窗口关闭时立即落盘。
    pub(crate) fn save_persisted(&mut self) {
        let local = self.state.stored_config();
        self.merge_save_config(&local);
        self.saved_cfg = local;
        self.sync_window_state();
        let mut merged = self.state.recent.clone();
        for p in persist::load_recent() {
            if !merged.iter().any(|x| same_path(x, &p)) {
                merged.push(p);
            }
        }
        merged.truncate(10);
        let _ = persist::save_recent(&merged);
        self.state.recent = merged.clone();
        self.saved_recent = merged;
    }

    /// 请求事件循环新建一个独立窗口（可选携带要打开的文件）。
    pub(crate) fn open_new_window(&mut self, initial_file: Option<PathBuf>) {
        self.save_persisted();
        if let Some(proxy) = &self.state.event_proxy {
            let _ = proxy.send_event(AppEvent::NewWindow { initial_file });
        }
    }

    /// 周期巡检：外部修改（400ms）、配置落盘（1s）、自动保存与崩溃备份（5s）。
    pub(crate) fn tick(&mut self) {
        let now = Instant::now();
        if self.state.expire_toast(now) {
            self.invalidate();
        }
        // 拖动滚动条期间推迟磁盘维护 / 外部文件探测 / 备份，避免周期性卡顿；
        // 松手后的下一次 tick 会立即补做。
        if self.state.scrollbar_drag.is_some() {
            return;
        }
        if let Some(at) = self.state.ws_search_pending {
            if now.duration_since(at) >= Duration::from_millis(180) {
                self.state.ws_search_pending = None;
                self.state.run_ws_search();
                self.invalidate();
            }
        }
        if now.duration_since(self.last_watch) >= Duration::from_millis(400) {
            self.last_watch = now;
            if self.state.check_external() {
                self.invalidate();
            }
        }
        if now.duration_since(self.last_config_sync) >= Duration::from_millis(1000) {
            self.last_config_sync = now;
            self.sync_persisted();
        }
        if now.duration_since(self.last_periodic) >= Duration::from_secs(5) {
            self.last_periodic = now;
            if self.state.auto_save_and_backup() {
                self.invalidate();
            }
        }
    }

    /// 拖选到正文可视区上下边缘时自动滚动（指针不动也持续滚），并把选区落到指针处。
    pub(crate) fn drag_autoscroll(&mut self) -> bool {
        if !self.state.mouse_selecting || self.state.mode == Mode::Reading {
            return false;
        }
        let g = self.state.geom();
        let (x, y) = self.cursor;
        if x < g.sidebar_w {
            return false;
        }
        let edge = 48.0f32;
        let speed = if y > g.body_bottom - edge {
            let depth = (y - (g.body_bottom - edge)).clamp(0.0, edge) / edge;
            24.0 * depth
        } else if y < g.body_top + edge {
            let depth = ((g.body_top + edge) - y).clamp(0.0, edge) / edge;
            -24.0 * depth
        } else {
            return false;
        };
        self.state.scroll_by(speed);
        let py = y.clamp(g.body_top + 1.0, g.body_bottom - 1.0);
        if let Some(src) = hit_doc(&self.state, (x, py)) {
            let doc = self.state.doc_mut();
            doc.click_byte(src, true);
            doc.clamp();
        }
        self.state.scroll_to_caret = false;
        self.invalidate();
        true
    }

    pub(crate) fn request_redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// 状态变化：标记需要重新排版 / 重画场景
    pub(crate) fn invalidate(&mut self) {
        self.needs_repaint = true;
    }

    /// 把原生底材同步到当前主题的明暗；系统底材未变化时不重复调用。
    pub(crate) fn sync_backdrop(&mut self, window: &Window) {
        let dark = self.state.effective_dark();
        if self.backdrop_dark == Some(dark) {
            return;
        }
        self.backdrop_dark = Some(dark);
        let active = backdrop::apply(window, dark);
        if active != self.state.native_backdrop {
            self.state.native_backdrop = active;
            self.needs_repaint = true;
        }
    }

    pub(crate) fn redraw(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        self.sync_backdrop(&window);
        if self.state.expire_toast(Instant::now()) {
            self.needs_repaint = true;
        }
        let rebuilt = if self.needs_repaint || self.scene_cache.is_none() {
            let Some(gpu) = self.gpu.as_mut() else { return };
            let fs = &mut gpu.gpu.font_system;
            self.state.ensure_layout(fs);
            if self.state.scroll_to_caret {
                ensure_caret_visible(&mut self.state);
                self.state.scroll_to_caret = false;
            }
            let (scene, hits) = paint_scene(&self.state, fs, &mut self.ui_text_cache);
            self.state.hits = hits;
            self.scene_cache = Some(scene);
            self.needs_repaint = false;
            self.accesskit_dirty = true;
            true
        } else {
            false
        };
        if (self.accesskit_dirty || rebuilt) && self.state.scrollbar_drag.is_none() {
            self.update_accessibility();
        }
        let Some(scene) = self.scene_cache.as_ref() else {
            return;
        };
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        if let Err(e) = gpu.render(scene, rebuilt) {
            if e == "surface lost" {
                self.gpu = Some(create_window_gpu(window.clone()));
            }
            return;
        }
        let title = self.state.window_title();
        if self.last_title != title {
            window.set_title(&title);
            self.last_title = title;
        }
        self.update_ime_cursor(&window);
        self.update_cursor_icon(&window);
    }

    pub(crate) fn update_ime_cursor(&mut self, window: &Window) {
        // 拖动滚动条时跳过 IME 位置更新（每帧调用 ImmSetCompositionWindow 会造成卡顿），
        // 松手后的重绘会补一次最终位置。
        if self.state.scrollbar_drag.is_some() {
            return;
        }
        let g = self.state.geom();
        let rect = self
            .state
            .layout
            .as_ref()
            .and_then(|l| l.caret_rect(&self.state.doc().text, self.state.doc().focus))
            .map(|cr| {
                (
                    g.doc_x + cr[0],
                    g.doc_top + cr[1] - self.state.doc().scroll_y,
                    cr[2].max(2.0),
                    cr[3].max(12.0),
                )
            })
            .unwrap_or((g.doc_x, g.doc_top, 2.0, 16.0));
        if self.last_ime_rect == Some(rect) {
            return;
        }
        self.last_ime_rect = Some(rect);
        window.set_ime_cursor_area(
            LogicalPosition::new(rect.0, rect.1),
            LogicalSize::new(rect.2, rect.3),
        );
    }

    pub(crate) fn update_cursor_icon(&mut self, window: &Window) {
        let g = self.state.geom();
        let (x, y) = self.cursor;
        let edge = 6.0f32;
        let left = x <= edge;
        let right = x >= g.w - edge;
        let top = y <= edge;
        let bottom = y >= g.h - edge;
        let icon = match (left, right, top, bottom) {
            (true, _, true, _) => Some(CursorIcon::NwResize),
            (_, true, _, true) => Some(CursorIcon::SeResize),
            (_, true, true, _) => Some(CursorIcon::NeResize),
            (true, _, _, true) => Some(CursorIcon::SwResize),
            (true, _, _, _) | (_, true, _, _) => Some(CursorIcon::EwResize),
            (_, _, true, _) | (_, _, _, true) => Some(CursorIcon::NsResize),
            _ => None,
        };
        let over_find_input = self.state.find_open
            && (self.state.hits.find.field.hit(self.cursor)
                || self.state.hits.find.replace_field.hit(self.cursor));
        let over_findbar = self.state.find_open && self.state.hits.find.bar.hit(self.cursor);
        // 菜单、右键菜单、弹窗、查找栏下拉菜单等浮层都使用默认箭头光标，
        // 不跟随正文区域显示文字输入光标。
        let overlay_open = self.state.menu_open.is_some()
            || self.state.sub_open.is_some()
            || self.state.ws_context.is_some()
            || self.state.dialog.is_some()
            || self.state.confirm.is_some()
            || self.state.find_menu_open;
        let icon = if let Some(ic) = icon {
            ic
        } else if self.state.scrollbar_drag.is_some()
            || scrollbar_geom(&self.state).is_some_and(|sb| sb.track.hit(self.cursor))
        {
            CursorIcon::Default
        } else if overlay_open {
            CursorIcon::Default
        } else if over_findbar {
            if over_find_input {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            }
        } else if y >= g.body_top && y <= g.body_bottom && x >= g.sidebar_w {
            if self.state.mode == Mode::Reading {
                CursorIcon::Default
            } else {
                CursorIcon::Text
            }
        } else {
            CursorIcon::Default
        };
        if self.last_cursor == Some(icon) {
            return;
        }
        self.last_cursor = Some(icon);
        window.set_cursor(icon);
    }

    pub(crate) fn resize_edge(&self) -> Option<ResizeDirection> {
        let g = self.state.geom();
        let (x, y) = self.cursor;
        let e = 5.0f32;
        let left = x <= e;
        let right = x >= g.w - e;
        let top = y <= e;
        let bottom = y >= g.h - e;
        match (left, right, top, bottom) {
            (true, _, true, _) => Some(ResizeDirection::NorthWest),
            (_, true, true, _) => Some(ResizeDirection::NorthEast),
            (true, _, _, true) => Some(ResizeDirection::SouthWest),
            (_, true, _, true) => Some(ResizeDirection::SouthEast),
            (true, _, _, _) => Some(ResizeDirection::West),
            (_, true, _, _) => Some(ResizeDirection::East),
            (_, _, true, _) => Some(ResizeDirection::North),
            (_, _, _, true) => Some(ResizeDirection::South),
            _ => None,
        }
    }

    pub(crate) fn run_ws_row_action(&mut self, action: &str, path: &str, is_dir: bool) {
        self.state.focus_field = FocusField::Doc;
        match action {
            "open" => {
                self.state.open_path(PathBuf::from(path));
                return;
            }
            "new-file" | "new-folder" => {
                let expanded = self
                    .state
                    .ws_rows_cached()
                    .iter()
                    .find(|row| workspace::same_path(&row.path, path))
                    .map(|row| row.expanded)
                    .unwrap_or(false);
                if !expanded {
                    self.state.toggle_ws_node(path);
                }
                let kind = if action == "new-file" {
                    WsInlineKind::NewFile
                } else {
                    WsInlineKind::NewFolder
                };
                self.state
                    .start_ws_inline(kind, path.to_owned(), None, true, String::new());
            }
            "rename" => {
                let name = Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.state.start_ws_inline(
                    WsInlineKind::Rename,
                    path.to_owned(),
                    Some(path.to_owned()),
                    is_dir,
                    name,
                );
            }
            "reveal" => {
                if !reveal_path(Path::new(path)) {
                    self.state.toast("无法在文件管理器中显示");
                }
            }
            "delete" => {
                let name = Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_owned());
                self.state.request_delete_ws(path.to_owned(), name, is_dir);
            }
            _ => {}
        }
        self.invalidate();
    }

    pub(crate) fn dialog_button(&mut self, name: &str) {
        match name {
            "font" => self.state.toggle_select_menu(SelectBinding::Font),
            "size-dec" => {
                self.state.prefs.font_size = (self.state.prefs.font_size - 1.0).clamp(11.0, 24.0)
            }
            "size-inc" => {
                self.state.prefs.font_size = (self.state.prefs.font_size + 1.0).clamp(11.0, 24.0)
            }
            "width-dec" => {
                self.state.prefs.width = (self.state.prefs.width - 20.0).clamp(520.0, 1100.0)
            }
            "width-inc" => {
                self.state.prefs.width = (self.state.prefs.width + 20.0).clamp(520.0, 1100.0)
            }
            "tab-dec" => {
                self.state.prefs.tab_width = self.state.prefs.tab_width.saturating_sub(1).max(1)
            }
            "tab-inc" => self.state.prefs.tab_width = (self.state.prefs.tab_width + 1).min(8),
            "startup-view" => self.state.toggle_select_menu(SelectBinding::StartupView),
            "autosave" => self.state.prefs.autosave = !self.state.prefs.autosave,
            _ => {}
        }
    }

    /// 关闭窗口入口：有未保存改动先确认，否则直接退出。
    pub(crate) fn request_close(&mut self) {
        let dirty = self.state.docs.iter().filter(|d| d.dirty()).count();
        if dirty == 0 {
            self.should_exit = true;
            return;
        }
        self.state.confirm = Some(ConfirmState::close_window(dirty));
        self.invalidate();
    }

    /// 确认框按钮处理。
    pub(crate) fn handle_confirm(&mut self, action: &str) {
        let Some(confirm) = self.state.confirm.clone() else {
            return;
        };
        match action {
            "confirm-cancel" => {
                self.state.confirm = None;
            }
            "confirm-primary" => {
                self.state.confirm = None;
                match confirm.kind {
                    ConfirmKind::CloseWindow => {
                        let ok = self.save_dirty_all();
                        if ok {
                            self.save_persisted();
                            self.should_exit = true;
                        }
                    }
                    ConfirmKind::CloseTab(i) => {
                        if self.state.docs.get(i).is_some_and(|d| d.dirty()) {
                            if self.state.save_doc(i, false) {
                                self.state.close_doc_now(i);
                            }
                        } else {
                            self.state.close_doc_now(i);
                        }
                    }
                    ConfirmKind::Reload => self.state.reload_now(),
                    ConfirmKind::RecoverBackups => self.state.apply_recovery(),
                    ConfirmKind::DeleteWorkspace { path, name, .. } => {
                        match workspace::delete_entry(Path::new(&path)) {
                            Ok(()) => {
                                log::info!("删除工作区条目：{path}");
                                self.state.refresh_workspace();
                                self.state.toast(format!("已删除：{name}"));
                            }
                            Err(e) => {
                                log::warn!("删除工作区条目失败：{path}：{e}");
                                self.state.toast(e);
                            }
                        }
                    }
                }
            }
            "confirm-secondary" => {
                self.state.confirm = None;
                match confirm.kind {
                    ConfirmKind::CloseWindow => {
                        for d in &self.state.docs {
                            persist::remove_backup(d.path.as_deref(), d.id);
                        }
                        self.save_persisted();
                        self.should_exit = true;
                    }
                    ConfirmKind::CloseTab(i) => self.state.close_doc_now(i),
                    ConfirmKind::RecoverBackups => self.state.discard_recovery(),
                    ConfirmKind::Reload | ConfirmKind::DeleteWorkspace { .. } => {}
                }
            }
            _ => {}
        }
        self.invalidate();
    }

    /// 逐个保存所有脏文档；任一取消或失败则中止并返回 false。
    pub(crate) fn save_dirty_all(&mut self) -> bool {
        for i in 0..self.state.docs.len() {
            if self.state.docs[i].dirty() && !self.state.save_doc(i, false) {
                return false;
            }
        }
        true
    }

    pub(crate) fn run_action(&mut self, action: &str) {
        match action {
            "new-file" => self.state.new_file(),
            "new-tab" => self.state.new_tab(),
            "new-window" => self.open_new_window(None),
            "open-file" => self.state.open_file_dialog(),
            "open-folder" => self.state.open_folder_dialog(),
            "save" => self.state.save_active(false),
            "save-as" => self.state.save_active(true),
            "export-html" => self.state.export_html_dialog(),
            "reload-file" => self.state.reload_active(),
            "close-tab" => {
                let i = self.state.active_index();
                self.state.request_close_doc(i);
            }
            "close-window" => self.request_close(),
            "settings" => {
                self.state.close_select_menu();
                self.state.dialog = Some(DialogKind::Settings);
            }
            "shortcuts" => {
                self.state.close_select_menu();
                self.state.dialog = Some(DialogKind::Shortcuts);
            }
            "about" => {
                self.state.close_select_menu();
                self.state.dialog = Some(DialogKind::About);
            }
            "undo" => {
                self.state.doc_mut().undo();
                self.state.scroll_to_caret = true;
            }
            "redo" => {
                self.state.doc_mut().redo();
                self.state.scroll_to_caret = true;
            }
            "bold" => self.state.toggle_inline(edit::MarkerKind::Strong),
            "italic" => self.state.toggle_inline(edit::MarkerKind::Em),
            "strike" => self.state.toggle_inline(edit::MarkerKind::Strike),
            "inline-code" => self.state.toggle_inline(edit::MarkerKind::Code),
            "insert-image" => self.state.insert_image_dialog(),
            "open-config-dir" => {
                if !open_dir(&persist::config_dir()) {
                    self.state.toast("无法打开配置目录");
                }
            }
            "open-logs-dir" => match current_log_dir() {
                Some(dir) => {
                    if !open_dir(&dir) {
                        self.state.toast("无法打开日志目录");
                    }
                }
                None => self.state.toast("日志目录不可用"),
            },
            "open-backups-dir" => {
                if !open_dir(&persist::backups_dir()) {
                    self.state.toast("无法打开备份目录");
                }
            }
            "cut" => self.state.clipboard_copy(true),
            "copy" => self.state.clipboard_copy(false),
            "paste" => self.state.clipboard_paste(),
            "select-all" => self.state.doc_mut().select_all(),
            "find" => self.state.open_find(false),
            "replace" => self.state.open_find(true),
            "insert-link" => self.state.insert_link(),
            "insert-table" => self
                .state
                .insert_block_kind(InsertKind::Table { rows: 2, cols: 3 }),
            "insert-hr" => self.state.insert_block_kind(InsertKind::ThematicBreak),
            "insert-code" => self.state.insert_block_kind(InsertKind::CodeBlock),
            "insert-quote" => self.state.insert_block_kind(InsertKind::Quote),
            "insert-task" => self.state.insert_block_kind(InsertKind::TaskList),
            "theme-system" => self.state.theme = ThemeMode::System,
            "theme-light" => self.state.theme = ThemeMode::Light,
            "theme-dark" => self.state.theme = ThemeMode::Dark,
            "mode-wysiwyg" => self.state.set_mode(Mode::Wysiwyg),
            "mode-reading" => self.state.set_mode(Mode::Reading),
            "mode-source" => self.state.set_mode(Mode::Source),
            "outline-prev" | "outline-next" => {
                let Some(lay) = &self.state.layout else {
                    return;
                };
                let n = lay.outline.len();
                if n == 0 {
                    self.state.toast("文档没有标题");
                    return;
                }
                let step: isize = if action == "outline-next" { 1 } else { -1 };
                let cur = self.state.outline_active as isize;
                let next = (cur + step).rem_euclid(n as isize) as usize;
                self.state.outline_active = next;
                if let Some(h) = self.state.layout.as_ref().and_then(|l| l.outline.get(next)) {
                    let y = h.y;
                    let g = self.state.geom();
                    let view_h = (g.body_bottom - g.body_top).max(1.0);
                    let max = self.state.max_scroll();
                    let _ = view_h;
                    self.state.doc_mut().scroll_y = (y - 80.0).clamp(0.0, max);
                }
                self.state.ensure_outline_visible();
            }
            "doc-start" => {
                let d = self.state.doc_mut();
                d.select_bytes(0, 0);
                d.clamp();
                d.scroll_y = 0.0;
            }
            "doc-end" => {
                let len = self.state.doc().text.len();
                let d = self.state.doc_mut();
                d.select_bytes(len, len);
                d.clamp();
                self.state.scroll_to_caret = true;
            }
            "prev-tab" | "next-tab" => {
                let n = self.state.docs.len();
                if n > 1 {
                    let next = if action == "next-tab" {
                        (self.state.active + 1) % n
                    } else {
                        (self.state.active + n - 1) % n
                    };
                    self.state.switch_doc(next);
                }
            }
            other => {
                if let Some(rest) = other.strip_prefix("recent:") {
                    if let Ok(i) = rest.parse::<usize>() {
                        if let Some(p) = self.state.recent.get(i).cloned() {
                            self.state.open_path(p);
                        }
                    }
                } else if other == "recent-clear" {
                    self.state.recent.clear();
                }
            }
        }
    }

    pub(crate) fn handle_find_click(&mut self, p: (f32, f32)) -> bool {
        let hits = self.state.hits.find.clone();
        if !hits.bar.hit(p) {
            if self.state.find_menu_open {
                self.state.find_menu_open = false;
                return true;
            }
            return false;
        }
        if hits.expand.hit(p) {
            self.state.replace_open = !self.state.replace_open;
        } else if hits.field.hit(p) {
            self.state.focus_field = FocusField::Find;
        } else if hits.case.hit(p) {
            self.state.case_sensitive = !self.state.case_sensitive;
            self.state.match_cursor = 0;
        } else if hits.word.hit(p) {
            self.state.whole_word = !self.state.whole_word;
            self.state.match_cursor = 0;
        } else if hits.regex.hit(p) {
            self.state.regex_mode = !self.state.regex_mode;
            self.state.match_cursor = 0;
        } else if hits.prev.hit(p) {
            self.state.jump_match(false);
        } else if hits.next.hit(p) {
            self.state.jump_match(true);
        } else if hits.more.hit(p) {
            self.state.find_menu_open = !self.state.find_menu_open;
            self.state.find_menu_hover = false;
        } else if hits.close.hit(p) {
            self.state.close_find();
        } else if hits.replace_field.hit(p) && self.state.replace_open {
            self.state.focus_field = FocusField::Replace;
        } else if hits.preserve.hit(p) {
            self.state.preserve_case = !self.state.preserve_case;
        } else if hits.replace_one.hit(p) {
            self.state.replace_one();
        } else if hits.replace_all.hit(p) {
            self.state.replace_all();
        } else if self.state.hits.find_menu_item.hit(p) {
            self.state.toggle_find_scope();
            self.state.find_menu_open = false;
            self.state.find_menu_hover = false;
        }
        true
    }
}
