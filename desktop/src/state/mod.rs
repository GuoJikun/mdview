use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use app::Message;
use app::workspace;
use glyphon::FontSystem;
use winit::event_loop::EventLoopProxy;
use winit::window::WindowId;

use crate::doc::{DocLayout, FontKind};
use crate::geometry::{Geom, Rect, geom};
use crate::menu::MenuId;
use crate::model::*;
use crate::persist;
use crate::span_layout;
use crate::theme::Palette;
use crate::ui::UiHits;
use support::TextEncoding;

mod edit_ops;
mod files;
mod find;
pub(crate) mod view;
mod workspace_ops;

/// 影响排版结果的输入快照；只做滚动、选区、悬停等重绘时键不变，复用已有排版。
#[derive(Clone, PartialEq)]
struct LayoutStyleKey {
    source_active: bool,
    mode: Mode,
    dark: bool,
    font: FontKind,
    font_size: u32,
    width: u32,
    content_width: u32,
}

#[derive(Clone, PartialEq)]
struct LayoutKey {
    doc_id: u64,
    revision: u64,
    style: LayoutStyleKey,
    path: Option<PathBuf>,
    /// 当前正在编辑的数学公式源码区间（Typora 式聚焦切源码）
    active_math: Option<(usize, usize)>,
}

pub(crate) struct State {
    pub(crate) docs: Vec<Doc>,
    pub(crate) active: usize,
    pub(crate) mode: Mode,
    pub(crate) theme: ThemeMode,
    pub(crate) system_dark: bool,
    /// 当前窗口是否成功挂上原生半透明底材（Mica / vibrancy）。
    pub(crate) native_backdrop: bool,
    /// 当前悬停的标题栏窗口按钮（关闭 / 最大化 / 最小化）。
    pub(crate) hover_title: Option<TitleButton>,
    pub(crate) prefs: Prefs,
    pub(crate) menu_open: Option<MenuId>,
    pub(crate) sub_open: Option<usize>,
    pub(crate) menu_focus: Option<usize>,
    pub(crate) sub_focus: Option<usize>,
    pub(crate) dialog: Option<DialogKind>,
    pub(crate) confirm: Option<ConfirmState>,
    pub(crate) open_select: Option<OpenSelect>,
    pub(crate) dialog_focus: usize,
    pub(crate) confirm_focus: usize,
    pub(crate) pending_recovery: Vec<persist::RecoveredBackup>,
    pub(crate) drag_hover: bool,
    pub(crate) find_open: bool,
    pub(crate) replace_open: bool,
    pub(crate) find_menu_open: bool,
    pub(crate) find_menu_hover: bool,
    pub(crate) find: InputField,
    pub(crate) replace: InputField,
    pub(crate) case_sensitive: bool,
    pub(crate) whole_word: bool,
    pub(crate) regex_mode: bool,
    pub(crate) preserve_case: bool,
    pub(crate) find_scope: Option<Range<usize>>,
    pub(crate) match_cursor: usize,
    pub(crate) focus_field: FocusField,
    pub(crate) ws_root: Option<workspace::Node>,
    pub(crate) ws_scroll: usize,
    pub(crate) ws_truncated: bool,
    pub(crate) ws_inline: Option<WsInline>,
    pub(crate) ws_search: String,
    pub(crate) ws_search_case: bool,
    pub(crate) ws_filter_tree: bool,
    pub(crate) ws_search_hits: Vec<workspace::SearchHit>,
    pub(crate) ws_search_truncated: bool,
    pub(crate) ws_search_pending: Option<Instant>,
    pub(crate) ws_context: Option<WsContextMenu>,
    pub(crate) ws_context_hover: Option<usize>,
    ws_rows_cache: RefCell<Option<Vec<workspace::Row>>>,
    remote_pending: HashSet<String>,
    /// 本次会话下载失败过的远程图片 URL，避免失败后反复重试导致滚动时持续重排。
    remote_failed: HashSet<String>,
    pub(crate) hover_tip: Option<(String, Rect)>,
    pub(crate) recent: Vec<PathBuf>,
    pub(crate) toast: String,
    pub(crate) toast_until: Option<Instant>,
    pub(crate) toast_gen: u64,
    pub(crate) event_proxy: Option<EventLoopProxy<AppEvent>>,
    pub(crate) event_window: Option<WindowId>,
    pub(crate) outline_active: usize,
    /// 大纲列表当前顶部行索引（滚轮手动滚动，随当前标题自动跟随）
    pub(crate) outline_scroll: usize,
    pub(crate) layout: Option<DocLayout>,
    layout_key: Option<LayoutKey>,
    block_cache: span_layout::BlockCache,
    /// 鼠标悬停在文档滚动条轨道 / 滑块上。
    pub(crate) scrollbar_hover: bool,
    /// 正在拖动滚动条时，按下点相对滑块顶部的偏移。
    pub(crate) scrollbar_drag: Option<f32>,
    pub(crate) preedit: String,
    pub(crate) ime_enabled: bool,
    pub(crate) mouse_selecting: bool,
    pub(crate) last_click: Option<(Instant, usize)>,
    pub(crate) scroll_to_caret: bool,
    pub(crate) hits: UiHits,
    pub(crate) window_size: (f32, f32),
    pub(crate) window_pos: Option<(f32, f32)>,
    pub(crate) window_maximized: bool,
    pub(crate) scale: f32,
}

impl State {
    pub(crate) fn new() -> Self {
        let mut state = Self {
            docs: Vec::new(),
            active: 0,
            mode: Mode::Wysiwyg,
            theme: ThemeMode::System,
            system_dark: false,
            native_backdrop: false,
            hover_title: None,
            prefs: Prefs::default(),
            menu_open: None,
            sub_open: None,
            menu_focus: None,
            sub_focus: None,
            dialog: None,
            confirm: None,
            open_select: None,
            dialog_focus: 0,
            confirm_focus: 0,
            pending_recovery: Vec::new(),
            drag_hover: false,
            find_open: false,
            replace_open: false,
            find_menu_open: false,
            find_menu_hover: false,
            find: InputField::new(),
            replace: InputField::new(),
            case_sensitive: false,
            whole_word: false,
            regex_mode: false,
            preserve_case: false,
            find_scope: None,
            match_cursor: 0,
            focus_field: FocusField::Doc,
            ws_root: None,
            ws_scroll: 0,
            ws_truncated: false,
            ws_inline: None,
            ws_search: String::new(),
            ws_search_case: false,
            ws_filter_tree: false,
            ws_search_hits: Vec::new(),
            ws_search_truncated: false,
            ws_search_pending: None,
            ws_context: None,
            ws_context_hover: None,
            ws_rows_cache: RefCell::new(None),
            remote_pending: HashSet::new(),
            remote_failed: HashSet::new(),
            hover_tip: None,
            recent: Vec::new(),
            toast: String::new(),
            toast_until: None,
            toast_gen: 0,
            event_proxy: None,
            event_window: None,
            outline_active: 0,
            outline_scroll: 0,
            layout: None,
            layout_key: None,
            block_cache: Default::default(),
            scrollbar_hover: false,
            scrollbar_drag: None,
            preedit: String::new(),
            ime_enabled: false,
            mouse_selecting: false,
            last_click: None,
            scroll_to_caret: false,
            hits: UiHits::default(),
            window_size: (1200.0, 820.0),
            window_pos: None,
            window_maximized: false,
            scale: 1.0,
        };
        let id = state.alloc_id();
        state.docs.push(Doc::untitled(id));
        state
    }

    pub(crate) fn alloc_id(&mut self) -> u64 {
        NEXT_DOC_ID.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn open_select_menu(&mut self, binding: SelectBinding) {
        let selected = binding.selected_index(&self.prefs);
        let visible = ui::select_list_visible_rows(binding.options().len());
        let scroll = if selected >= visible {
            selected + 1 - visible
        } else {
            0
        };
        self.open_select = Some(OpenSelect {
            binding,
            highlighted: selected,
            scroll,
        });
    }

    pub(crate) fn toggle_select_menu(&mut self, binding: SelectBinding) {
        if self
            .open_select
            .as_ref()
            .is_some_and(|open| open.binding == binding)
        {
            self.open_select = None;
        } else {
            self.open_select_menu(binding);
        }
    }

    pub(crate) fn close_select_menu(&mut self) {
        self.open_select = None;
    }

    pub(crate) fn move_select_highlight(&mut self, delta: isize) {
        let Some(open) = self.open_select.as_mut() else {
            return;
        };
        let count = open.binding.options().len();
        if count == 0 {
            return;
        }
        open.highlighted =
            (open.highlighted.min(count - 1) as isize + delta).rem_euclid(count as isize) as usize;
        let visible = ui::select_list_visible_rows(count);
        if open.highlighted < open.scroll {
            open.scroll = open.highlighted;
        } else if open.highlighted >= open.scroll + visible {
            open.scroll = open.highlighted + 1 - visible;
        }
    }

    pub(crate) fn select_edge(&mut self, end: bool) {
        let Some(open) = self.open_select.as_mut() else {
            return;
        };
        let count = open.binding.options().len();
        if count == 0 {
            return;
        }
        open.highlighted = if end { count - 1 } else { 0 };
        let visible = ui::select_list_visible_rows(count);
        open.scroll = if end {
            count.saturating_sub(visible)
        } else {
            0
        };
    }

    pub(crate) fn scroll_select_menu(&mut self, delta: isize) {
        let Some(open) = self.open_select.as_mut() else {
            return;
        };
        let count = open.binding.options().len();
        let visible = ui::select_list_visible_rows(count);
        let max = count.saturating_sub(visible) as isize;
        open.scroll = (open.scroll as isize + delta).clamp(0, max) as usize;
    }

    pub(crate) fn choose_select(&mut self, index: Option<usize>) {
        let Some(open) = self.open_select.take() else {
            return;
        };
        let options = open.binding.options();
        let idx = index.unwrap_or(open.highlighted);
        if let Some((value, _)) = options.get(idx) {
            open.binding.apply(&mut self.prefs, value);
        }
    }
    pub(crate) fn active_index(&self) -> usize {
        self.active.min(self.docs.len().saturating_sub(1))
    }
    pub(crate) fn doc(&self) -> &Doc {
        &self.docs[self.active_index()]
    }
    pub(crate) fn doc_mut(&mut self) -> &mut Doc {
        let i = self.active_index();
        &mut self.docs[i]
    }
    pub(crate) fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        let idx = self.active_index();
        if let Some(doc) = self.docs.get_mut(idx) {
            doc.set_view_mode(mode);
        }
    }
    pub(crate) fn effective_dark(&self) -> bool {
        match self.theme {
            ThemeMode::System => self.system_dark,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    }
    pub(crate) fn window_title(&self) -> String {
        let d = self.doc();
        format!(
            "{}{} — {}",
            d.name(),
            if d.dirty() { " ●" } else { "" },
            APP_NAME
        )
    }
    pub(crate) fn geom(&self) -> Geom {
        geom(self, self.window_size.0, self.window_size.1)
    }
    fn active_math_range(&self) -> Option<(usize, usize)> {
        if self.mode != Mode::Wysiwyg {
            return None;
        }
        let doc = self.doc();
        if doc.source_active {
            return None;
        }
        let focus = doc.focus.min(doc.text.len());
        for block in &doc.app.parsed.blocks {
            for span in &block.spans {
                if matches!(span.kind, markdown::SpanKind::Math { .. })
                    && focus >= span.byte.start
                    && focus <= span.byte.end
                {
                    return Some((span.byte.start, span.byte.end));
                }
            }
        }
        None
    }
    fn layout_key(&self) -> LayoutKey {
        let g = self.geom();
        let doc = self.doc();
        LayoutKey {
            doc_id: doc.id,
            revision: doc.revision,
            style: LayoutStyleKey {
                source_active: doc.source_active,
                mode: self.mode,
                dark: self.effective_dark(),
                font: self.prefs.font,
                font_size: self.prefs.font_size.to_bits(),
                width: self.prefs.width.to_bits(),
                content_width: g.content_w.to_bits(),
            },
            path: doc.path.clone(),
            active_math: self.active_math_range(),
        }
    }
    /// 只有排版输入变化时才重新解析排版；滚动 / 选区 / 悬停只重画场景。
    pub(crate) fn ensure_layout(&mut self, fs: &mut FontSystem) {
        let key = self.layout_key();
        if self.layout.is_some() && self.layout_key.as_ref() == Some(&key) {
            return;
        }
        self.rebuild_layout(fs);
    }
    pub(crate) fn rebuild_layout(&mut self, fs: &mut FontSystem) {
        self.prefetch_remote_images();
        let key = self.layout_key();
        if self
            .layout_key
            .as_ref()
            .is_none_or(|old| old.style != key.style)
        {
            self.block_cache.clear();
        }
        let g = self.geom();
        let pal = Palette::new(self.effective_dark());
        let reading = self.mode == Mode::Reading;
        let source_mode = self.mode == Mode::Source;
        // 未保存的文档退到进程当前目录解析相对图片路径
        let base_dir = self
            .doc()
            .path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .or_else(|| std::env::current_dir().ok());
        let cache_dir = persist::config_dir().join("images");
        let cfg = span_layout::Config {
            content_width: g.content_w.max(120.0),
            font_size: self.prefs.font_size,
            reading,
            source_mode,
            palette: &pal,
            font_kind: self.prefs.font,
            base_dir: base_dir.as_deref(),
            image_cache_dir: Some(cache_dir.as_path()),
            active_math: key.active_math,
        };
        let layout = {
            let active = self.active.min(self.docs.len().saturating_sub(1));
            let doc = &self.docs[active];
            span_layout::build_layout(&doc.text, &doc.app.parsed, fs, &cfg, &mut self.block_cache)
        };
        self.layout = Some(layout);
        self.layout_key = Some(key);
    }
    /// 排版前扫描文档里的远程图片：缓存命中直接显示；未命中则后台用系统 curl
    /// 下载到配置目录的 `images/` 缓存（URL 做 FNV 哈希命名、临时文件原子改名），
    /// 完成后投递 `RemoteImage` 事件触发重排。同一 URL 下载中不会重复发起请求。
    fn prefetch_remote_images(&mut self) {
        let urls: Vec<String> = self
            .doc()
            .app
            .parsed
            .blocks
            .iter()
            .flat_map(|block| block.spans.iter())
            .filter(|span| matches!(span.kind, markdown::SpanKind::Image))
            .filter_map(|span| span.style.link.as_deref())
            .filter_map(crate::images::remote_url)
            .collect();
        if urls.is_empty() {
            return;
        }
        let Some(proxy) = self.event_proxy.clone() else {
            return;
        };
        let Some(window) = self.event_window else {
            return;
        };
        let cache_dir = persist::config_dir().join("images");
        if std::fs::create_dir_all(&cache_dir).is_err() {
            return;
        }
        for url in urls {
            let path = crate::images::remote_cache_path(&cache_dir, &url);
            if path.is_file()
                || self.remote_failed.contains(&url)
                || !self.remote_pending.insert(url.clone())
            {
                continue;
            }
            let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                let ok = std::process::Command::new("curl")
                    .arg("-L")
                    .arg("--fail")
                    .arg("--silent")
                    .arg("--show-error")
                    .arg("--max-time")
                    .arg("15")
                    .arg("-o")
                    .arg(&tmp)
                    .arg(&url)
                    .status()
                    .is_ok_and(|status| status.success())
                    && std::fs::rename(&tmp, &path).is_ok();
                if !ok {
                    let _ = std::fs::remove_file(&tmp);
                }
                let _ = proxy.send_event(AppEvent::RemoteImage { window, url, ok });
            });
        }
    }

    /// 后台远程图片请求结束：成功才触发布局重建；失败记入当前会话黑名单，
    /// 不再反复发起下载，避免失效 URL 让滚动期间每帧都重排。
    pub(crate) fn remote_image_finished(&mut self, url: &str, ok: bool) {
        self.remote_pending.remove(url);
        if ok {
            self.layout_key = None;
        } else {
            self.remote_failed.insert(url.to_owned());
        }
    }

    /// Toast 提示：显示 3 秒后自动收起。
    pub(crate) fn toast(&mut self, s: impl Into<String>) {
        self.toast = s.into();
        self.toast_until = Some(Instant::now() + Duration::from_secs(3));
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let token = self.toast_gen;
        if let (Some(proxy), Some(window)) = (&self.event_proxy, self.event_window) {
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                let _ = proxy.send_event(AppEvent::ToastExpired { window, token });
            });
        }
    }
    /// 到了截止时间就收起 Toast；返回是否真的收起了。
    pub(crate) fn expire_toast(&mut self, now: Instant) -> bool {
        if self.toast.is_empty() {
            return false;
        }
        if self.toast_until.is_none_or(|until| now >= until) {
            self.toast.clear();
            self.toast_until = None;
            return true;
        }
        false
    }
    pub(crate) fn push_recent(&mut self, path: &Path) {
        self.recent.retain(|p| !same_path(p, path));
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(10);
    }
    pub(crate) fn stored_config(&self) -> persist::StoredConfig {
        persist::StoredConfig {
            theme: match self.theme {
                ThemeMode::System => "system",
                ThemeMode::Light => "light",
                ThemeMode::Dark => "dark",
            }
            .into(),
            font: match self.prefs.font {
                FontKind::Sans => "sans",
                FontKind::Serif => "serif",
                FontKind::Mono => "mono",
            }
            .into(),
            font_size: self.prefs.font_size,
            width: self.prefs.width,
            tab_width: self.prefs.tab_width,
            startup_view: mode_tag(self.prefs.startup_view).into(),
            autosave: self.prefs.autosave,
            workspace: self.ws_root.as_ref().map(|r| r.path.clone()),
        }
    }
    /// 启动时读取本机配置（偏好 / 主题 / 最近打开 / 工作区）。窗口几何由
    /// `plugins::window_state` 单独缓存，不混在共享配置里。
    pub(crate) fn load_persisted(&mut self) {
        let cfg = persist::load_config();
        self.theme = match cfg.theme.as_str() {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => ThemeMode::System,
        };
        self.prefs.font = match cfg.font.as_str() {
            "serif" => FontKind::Serif,
            "mono" => FontKind::Mono,
            _ => FontKind::Sans,
        };
        self.prefs.font_size = cfg.font_size.clamp(11.0, 24.0);
        self.prefs.width = cfg.width.clamp(520.0, 1100.0);
        self.prefs.tab_width = cfg.tab_width.clamp(1, 8);
        self.prefs.startup_view = match cfg.startup_view.as_str() {
            "reading" => Mode::Reading,
            "source" => Mode::Source,
            _ => Mode::Wysiwyg,
        };
        let startup = self.prefs.startup_view;
        self.set_mode(startup);
        self.prefs.autosave = cfg.autosave;
        if let Some(ws) = cfg.workspace {
            let p = PathBuf::from(&ws);
            if p.is_dir() {
                let _ = self.open_workspace_dir(p);
            }
        }
        self.recent = persist::load_recent()
            .into_iter()
            .filter(|p| p.is_file())
            .collect();
    }
    /// 外部修改检测：对比磁盘指纹，变了只提示一次、不自动重载。
    pub(crate) fn check_external(&mut self) -> bool {
        let mut msgs: Vec<String> = Vec::new();
        for d in &mut self.docs {
            let Some(path) = d.path.clone() else {
                continue;
            };
            let fp = support::fingerprint(&path);
            match (d.fingerprint, fp) {
                (Some(old), Some(new)) if old != new => {
                    if !d.external_changed {
                        d.external_changed = true;
                        msgs.push(format!("{} 已被外部修改", d.name()));
                    }
                }
                (Some(_), None) => {
                    if !d.external_changed {
                        d.external_changed = true;
                        msgs.push(format!("{} 已被删除或移动", d.name()));
                    }
                }
                (Some(_), Some(_)) => d.external_changed = false,
                (None, Some(new)) => d.fingerprint = Some(new),
                _ => {}
            }
        }
        for m in &msgs {
            log::warn!("外部修改：{m}");
        }
        if let Some(m) = msgs.last() {
            self.toast(m.clone());
            true
        } else {
            false
        }
    }
    /// 5 秒一次的自动保存 + 崩溃备份。自动保存只写已有路径的文件；
    /// 未命名或写盘失败的脏文档继续留在备份目录里。
    pub(crate) fn auto_save_and_backup(&mut self) -> bool {
        let autosave = self.prefs.autosave;
        let mut errors: Vec<String> = Vec::new();
        for i in 0..self.docs.len() {
            if autosave && self.docs[i].dirty() {
                if let Some(path) = self.docs[i].path.clone() {
                    let text = self.docs[i].text.clone();
                    let enc = self.docs[i].encoding;
                    let crlf = self.docs[i].crlf;
                    match support::write_text_file(&path, &text, enc, crlf) {
                        Ok(()) => self.docs[i].mark_saved(),
                        Err(e) => errors.push(format!("自动保存失败：{e}")),
                    }
                }
            }
            let doc = &self.docs[i];
            if doc.dirty() {
                if let Err(e) = persist::write_backup(
                    doc.path.as_deref(),
                    doc.encoding.tag(),
                    &doc.text,
                    doc.id,
                ) {
                    errors.push(format!("备份失败：{e}"));
                }
            } else {
                persist::remove_backup(doc.path.as_deref(), doc.id);
            }
        }
        if let Some(m) = errors.last() {
            log::error!("自动保存 / 备份：{m}");
            self.toast(m.clone());
            true
        } else {
            false
        }
    }
    /// 把崩溃备份还原成脏文档（保留原路径与原编码）。
    pub(crate) fn apply_recovery(&mut self) {
        let items = std::mem::take(&mut self.pending_recovery);
        log::info!("恢复崩溃备份：{} 篇", items.len());
        for item in items {
            persist::remove_backup_file(&item.file);
            let enc = TextEncoding::from_tag(&item.enc);
            let disk = item
                .path
                .as_deref()
                .and_then(|p| support::read_text_file(p).ok());
            let (saved, disk_enc, crlf) = match disk {
                Some(file) => (file.text, file.encoding, file.crlf),
                None => (String::new(), enc, false),
            };
            let id = self.alloc_id();
            let mut doc = Doc::from_text(id, item.path.clone(), item.text, disk_enc);
            doc.saved = saved;
            doc.crlf = crlf;
            doc.external_changed = false;
            let pristine = self.docs.len() == 1 && self.docs[0].pristine();
            if pristine {
                self.docs[0] = doc;
                self.active = 0;
            } else {
                self.docs.push(doc);
                self.active = self.docs.len() - 1;
            }
        }
        self.focus_field = FocusField::Doc;
        self.outline_active = 0;
        self.outline_scroll = 0;
        self.scroll_to_caret = true;
    }
    pub(crate) fn discard_recovery(&mut self) {
        let mut count = 0usize;
        for item in std::mem::take(&mut self.pending_recovery) {
            persist::remove_backup_file(&item.file);
            count += 1;
        }
        log::info!("丢弃崩溃备份：{count} 篇");
    }
    pub(crate) fn find_ranges_on(&self, text: &str) -> Result<Vec<Range<usize>>, ()> {
        app::find::find_ranges(
            text,
            &self.find.text,
            self.case_sensitive,
            self.whole_word,
            self.regex_mode,
            self.find_scope.as_ref(),
        )
    }
}
