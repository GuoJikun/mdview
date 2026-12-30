//! mdview 桌面端（完全自绘 GPU 窗口）
//!
//! 技术栈：winit 0.30 + wgpu 30 + cosmic-text 0.19 / glyphon 0.12。
//! - 窗口、标题栏、菜单、侧栏、状态栏、弹窗全部由 GPU 自绘，不嵌入 WebView
//! - 正文区是自研的所见即所得 Markdown 编辑器：
//!   * 源码是唯一真值；整篇解析产出 `spans + hidden`，隐藏标记始终不进入显示文本，
//!     光标按停靠点表跨过它们
//!   * 基于 cosmic-text 排版，维护源码 byte ↔ 显示 glyph 的映射
//!   * 支持点击定位、拖选、键盘编辑、输入法提交、撤销/重做、查找高亮

#![forbid(unsafe_code)]

mod doc;
mod edit;
mod images;
mod persist;
mod plugins;
mod render;
mod span_layout;
mod theme;
mod workspace;

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use app::{AppState, Effect, FileStore, InlineKind, InsertKind, Message, ViewMode};
use doc::{
    BlockKind, DocLayout, FontKind, hit_buffer_disp, map_disp_range_to_src, map_disp_to_src,
};
use encoding_rs::GB18030;
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight, Wrap};
use plugins::window_state::{self as window_state, WindowState as CachedWindowState};
use regex::RegexBuilder;
use render::{
    LAYER_BASE, LAYER_MODAL, LAYER_POPUP, Scene, TextDraw, WindowGpu, create_headless_gpu,
    create_window_gpu, render_offscreen, save_png,
};
use theme::{Palette, Rgba, gc, hex, hexa, white};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

/// 事件循环的自定义事件：Toast 定时器、新建窗口请求都经代理投递回主循环。
#[derive(Clone, Debug)]
enum AppEvent {
    ToastExpired { window: WindowId, token: u64 },
    NewWindow { initial_file: Option<PathBuf> },
}

/// 进程内全局递增的文档 id：多窗口下未命名文档的崩溃备份键依赖它保持唯一。
static NEXT_DOC_ID: AtomicU64 = AtomicU64::new(1);

/// 本次运行实际生效的日志目录（初始化失败时为 None）。
static LOG_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// 初始化运行日志落盘（同级 `logs/`，不可写时回落到用户目录）。
fn init_logging() -> Option<PathBuf> {
    let dir = support::init_logging_default().ok();
    let _ = LOG_DIR.set(dir.clone());
    dir
}

fn current_log_dir() -> Option<PathBuf> {
    LOG_DIR.get().cloned().flatten()
}

/// 用系统默认程序打开外链；只放行 http(s) / mailto，避免 `javascript:` 之类被系统当命令执行。
fn open_url(url: &str) -> bool {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:")) {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(url).spawn().is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .is_ok()
    }
}

/// 在系统文件管理器里打开目录。
fn open_dir(path: &Path) -> bool {
    let _ = fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(path).spawn().is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .is_ok()
    }
}

/// 在系统文件管理器里定位文件或目录（目录直接打开，文件尽量选中）。
fn reveal_path(path: &Path) -> bool {
    if path.is_dir() {
        return open_dir(path);
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let parent = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open")
            .arg(parent)
            .spawn()
            .is_ok()
    }
}

const APP_NAME: &str = "mdview";
const TITLE_H: f32 = 30.0;
const TAB_H: f32 = 34.0;
const OUTLINE_W: f32 = 232.0;
const BAR_H: f32 = 29.0;
const EDITOR_DEFAULT_FONT: f32 = 14.0;

// ---- 基础状态 --------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Enc {
    Utf8,
    Utf8Bom,
    Gb18030,
}

impl Enc {
    fn display(self) -> &'static str {
        match self {
            Enc::Utf8 => "UTF-8",
            Enc::Utf8Bom => "UTF-8 BOM",
            Enc::Gb18030 => "GB18030",
        }
    }
    fn tag(self) -> &'static str {
        match self {
            Enc::Utf8 => "utf8",
            Enc::Utf8Bom => "utf8bom",
            Enc::Gb18030 => "gb18030",
        }
    }
    fn from_tag(tag: &str) -> Self {
        match tag {
            "utf8bom" => Enc::Utf8Bom,
            "gb18030" => Enc::Gb18030,
            _ => Enc::Utf8,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Wysiwyg,
    Reading,
    Source,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeMode {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogKind {
    Settings,
    Shortcuts,
    About,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum ConfirmKind {
    CloseWindow,
    CloseTab(usize),
    Reload,
    RecoverBackups,
    DeleteWorkspace {
        path: String,
        name: String,
        dir: bool,
    },
}

/// 需要用户做决定的确认框：关窗 / 关标签 / 重新加载 / 启动时恢复崩溃副本。
#[derive(Clone)]
struct ConfirmState {
    kind: ConfirmKind,
    title: String,
    message: String,
}

impl ConfirmState {
    fn close_window(count: usize) -> Self {
        Self {
            kind: ConfirmKind::CloseWindow,
            title: "关闭窗口".into(),
            message: format!("有 {count} 篇文档尚未保存，关闭窗口将丢失这些改动。"),
        }
    }
    fn close_tab(index: usize, name: &str) -> Self {
        Self {
            kind: ConfirmKind::CloseTab(index),
            title: "关闭标签页".into(),
            message: format!("「{name}」有未保存的改动，关闭后将丢失。"),
        }
    }
    fn reload(name: &str) -> Self {
        Self {
            kind: ConfirmKind::Reload,
            title: "重新加载".into(),
            message: format!("重新加载「{name}」会丢失当前未保存的改动。"),
        }
    }
    fn recover(count: usize) -> Self {
        Self {
            kind: ConfirmKind::RecoverBackups,
            title: "恢复未保存的副本".into(),
            message: format!("上次退出时有 {count} 篇文档未保存，是否恢复？"),
        }
    }
    fn delete_workspace(path: String, name: String, dir: bool) -> Self {
        let what = if dir {
            format!("删除文件夹「{name}」及其中所有内容？")
        } else {
            format!("删除文件「{name}」？")
        };
        Self {
            kind: ConfirmKind::DeleteWorkspace { path, name, dir },
            title: "删除".into(),
            message: format!("{what}\n\n此操作不可撤销。"),
        }
    }
    /// (主按钮, 次按钮, 是否带取消)
    fn buttons(&self) -> (&'static str, Option<&'static str>, bool) {
        match &self.kind {
            ConfirmKind::CloseWindow | ConfirmKind::CloseTab(_) => {
                ("保存并关闭", Some("不保存"), true)
            }
            ConfirmKind::Reload => ("重新加载", None, true),
            ConfirmKind::RecoverBackups => ("恢复", Some("丢弃"), false),
            ConfirmKind::DeleteWorkspace { .. } => ("删除", None, true),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FocusField {
    Doc,
    Find,
    Replace,
    WorkspaceSearch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WsInlineKind {
    NewFile,
    NewFolder,
    Rename,
}

#[derive(Clone)]
struct WsInline {
    kind: WsInlineKind,
    /// 新建时是父目录，重命名时是被改项自身路径
    dir: String,
    /// 重命名目标路径
    target: Option<String>,
    value: String,
}

/// 磁盘指纹：mtime 纳秒 + 文件长度，用来发现外部修改并挡掉自己保存触发的事件。
type Fingerprint = (u128, u64);

fn file_fingerprint(path: &Path) -> Option<Fingerprint> {
    let md = fs::metadata(path).ok()?;
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((mtime, md.len()))
}

struct NoopStore;

impl FileStore for NoopStore {
    fn load(&self, _path: &Path) -> Result<String, app::AppError> {
        Err(app::AppError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "noop store",
        )))
    }
    fn save(&self, _path: &Path, _content: &str) -> Result<(), app::AppError> {
        Err(app::AppError::Io(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "noop store",
        )))
    }
    fn fingerprint(&self, _path: &Path) -> Result<app::Fingerprint, app::AppError> {
        Err(app::AppError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "noop store",
        )))
    }
}

static NOOP_STORE: NoopStore = NoopStore;

fn view_mode_of(mode: Mode) -> ViewMode {
    match mode {
        Mode::Wysiwyg => ViewMode::Wysiwyg,
        Mode::Reading => ViewMode::Reading,
        Mode::Source => ViewMode::Source,
    }
}

struct Doc {
    id: u64,
    app: AppState,
    path: Option<PathBuf>,
    text: String,
    saved: String,
    encoding: Enc,
    anchor: usize,
    focus: usize,
    scroll_y: f32,
    revision: u64,
    fingerprint: Option<Fingerprint>,
    external_changed: bool,
    crlf: bool,
    source_active: bool,
}

impl Doc {
    fn untitled(id: u64) -> Self {
        Self::from_text(id, None, String::new(), Enc::Utf8)
    }
    fn from_text(id: u64, path: Option<PathBuf>, text: String, enc: Enc) -> Self {
        let fingerprint = path.as_deref().and_then(file_fingerprint);
        let app = AppState::open(&text, path.clone(), &NOOP_STORE);
        let mut doc = Self {
            id,
            app,
            path,
            text,
            saved: String::new(),
            encoding: enc,
            anchor: 0,
            focus: 0,
            scroll_y: 0.0,
            revision: 0,
            fingerprint,
            external_changed: false,
            crlf: false,
            source_active: false,
        };
        doc.saved = doc.text.clone();
        doc.sync_from_app();
        doc
    }
    fn selection_bytes_of_app(&self) -> (usize, usize) {
        let sel = self.app.selection;
        let last = self.app.layout.stops().saturating_sub(1);
        let byte_of = |stop: usize| -> usize {
            self.app
                .layout
                .byte(stop.min(last))
                .unwrap_or_else(|| self.text.len())
        };
        (byte_of(sel.anchor), byte_of(sel.head))
    }
    fn sync_from_app(&mut self) {
        self.text = self.app.document.text();
        self.revision = self.app.document.revision().0;
        if !self.source_active {
            let (a, h) = self.selection_bytes_of_app();
            self.anchor = a;
            self.focus = h;
        } else {
            self.anchor = clamp_char_boundary(&self.text, self.anchor.min(self.text.len()));
            self.focus = clamp_char_boundary(&self.text, self.focus.min(self.text.len()));
        }
    }
    fn dispatch(&mut self, msg: Message) -> Vec<Effect> {
        let effects = self.app.update(msg, &NOOP_STORE);
        self.sync_from_app();
        effects
    }
    fn send(&mut self, msg: Message) {
        let _ = self.dispatch(msg);
    }
    /// 把选区按源码 byte 设置：WYSIWYG 交给停靠点表吸附，源码视图直接落 byte。
    fn focus_byte_with(&mut self, byte: usize, extend: bool, gravity: markdown::Gravity) {
        if self.source_active {
            if extend {
                self.focus = clamp_char_boundary(&self.text, byte.min(self.text.len()));
            } else {
                self.set_caret_bytes(byte);
            }
            return;
        }
        if let Some(stop) = self.app.layout.stop_at_byte(byte, gravity) {
            self.send(Message::SetCaret { stop, extend });
        }
    }
    fn select_bytes(&mut self, anchor: usize, head: usize) {
        if self.source_active {
            self.anchor = clamp_char_boundary(&self.text, anchor.min(self.text.len()));
            self.focus = clamp_char_boundary(&self.text, head.min(self.text.len()));
            return;
        }
        self.send(Message::Select { anchor, head });
    }
    fn set_caret_bytes(&mut self, byte: usize) {
        self.select_bytes(byte, byte);
    }
    fn click_byte(&mut self, byte: usize, extend: bool) {
        if self.source_active {
            if extend {
                self.focus = clamp_char_boundary(&self.text, byte.min(self.text.len()));
            } else {
                self.set_caret_bytes(byte);
            }
            return;
        }
        if extend {
            if let Some(stop) = self
                .app
                .layout
                .stop_at_byte(byte, markdown::Gravity::Upstream)
            {
                self.send(Message::SetCaret { stop, extend: true });
            }
        } else {
            self.send(Message::Click { byte_offset: byte });
        }
    }
    fn select_all(&mut self) {
        if self.source_active {
            self.anchor = 0;
            self.focus = self.text.len();
            return;
        }
        self.send(Message::SelectAll);
    }
    /// 写盘成功后同步已保存快照与磁盘指纹。
    fn mark_saved(&mut self) {
        self.saved = self.text.clone();
        self.fingerprint = self.path.as_deref().and_then(file_fingerprint);
        self.external_changed = false;
        self.app.dirty = false;
    }
    fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名".to_string())
    }
    fn dirty(&self) -> bool {
        self.text != self.saved
    }
    fn pristine(&self) -> bool {
        self.path.is_none() && !self.dirty() && self.text.is_empty()
    }
    fn selection(&self) -> Range<usize> {
        if self.anchor <= self.focus {
            self.anchor..self.focus
        } else {
            self.focus..self.anchor
        }
    }
    fn has_selection(&self) -> bool {
        self.anchor != self.focus
    }
    fn clamp(&mut self) {
        let len = self.text.len();
        self.anchor = clamp_char_boundary(&self.text, self.anchor.min(len));
        self.focus = clamp_char_boundary(&self.text, self.focus.min(len));
    }
    fn source_edit(&mut self, range: Range<usize>, insert: &str) -> usize {
        let len = self.text.len();
        let s = clamp_char_boundary(&self.text, range.start.min(len));
        let e = clamp_char_boundary(&self.text, range.end.max(s).min(len));
        let cs = self.app.document.byte_to_char(s);
        let ce = self.app.document.byte_to_char(e);
        self.send(Message::Edit {
            span: cs..ce,
            insert: insert.to_string(),
        });
        clamp_char_boundary(&self.text, s + insert.len())
    }
    fn insert_text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if self.source_active {
            let range = self.selection();
            let pos = self.source_edit(range, s);
            self.anchor = pos;
            self.focus = pos;
            return;
        }
        self.send(Message::InsertText {
            text: s.to_string(),
        });
    }
    fn delete_backward(&mut self) {
        if self.source_active {
            if self.has_selection() {
                let range = self.selection();
                let pos = self.source_edit(range, "");
                self.anchor = pos;
                self.focus = pos;
            } else if self.focus > 0 {
                let prev = prev_char_boundary(&self.text, self.focus);
                let pos = self.source_edit(prev..self.focus, "");
                self.anchor = pos;
                self.focus = pos;
            }
            return;
        }
        self.send(Message::Backspace);
        self.clamp();
    }
    fn delete_forward(&mut self) {
        if self.source_active {
            if self.has_selection() {
                self.delete_backward();
            } else if self.focus < self.text.len() {
                let next = next_char_boundary(&self.text, self.focus);
                let pos = self.source_edit(self.focus..next, "");
                self.anchor = pos;
                self.focus = pos;
            }
            return;
        }
        self.send(Message::DeleteForward);
        self.clamp();
    }
    fn undo(&mut self) {
        self.send(Message::Undo);
        self.clamp();
    }
    fn redo(&mut self) {
        self.send(Message::Redo);
        self.clamp();
    }
    fn set_view_mode(&mut self, mode: Mode) {
        let entering_source = mode == Mode::Source && !self.source_active;
        let leaving_source = mode != Mode::Source && self.source_active;
        if leaving_source {
            self.source_active = false;
            let (a, h) = (self.anchor, self.focus);
            self.select_bytes(a, h);
        }
        self.app.mode = view_mode_of(mode);
        if entering_source {
            self.source_active = true;
        } else if !leaving_source {
            self.sync_from_app();
        }
    }
}
fn clamp_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}
fn prev_char_boundary(s: &str, i: usize) -> usize {
    let mut p = i.saturating_sub(1).min(s.len());
    while p > 0 && !s.is_char_boundary(p) {
        p -= 1;
    }
    p
}
fn next_char_boundary(s: &str, i: usize) -> usize {
    let mut n = (i + 1).min(s.len());
    while n < s.len() && !s.is_char_boundary(n) {
        n += 1;
    }
    n
}

#[derive(Clone)]
struct InputField {
    text: String,
}

impl InputField {
    fn new() -> Self {
        Self {
            text: String::new(),
        }
    }
}

#[derive(Clone)]
struct Prefs {
    font_size: f32,
    width: f32,
    font: FontKind,
    tab_width: usize,
    startup_view: Mode,
    autosave: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            font_size: EDITOR_DEFAULT_FONT,
            width: 780.0,
            font: FontKind::Sans,
            tab_width: 2,
            startup_view: Mode::Wysiwyg,
            autosave: false,
        }
    }
}

fn mode_tag(m: Mode) -> &'static str {
    match m {
        Mode::Wysiwyg => "wysiwyg",
        Mode::Reading => "reading",
        Mode::Source => "source",
    }
}

fn mode_label(m: Mode) -> &'static str {
    match m {
        Mode::Wysiwyg => "所见即所得",
        Mode::Reading => "阅读视图",
        Mode::Source => "源码视图",
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuId {
    File,
    Edit,
    Insert,
    View,
    Go,
    Help,
}

const MENU_ORDER: [MenuId; 6] = [
    MenuId::File,
    MenuId::Edit,
    MenuId::Insert,
    MenuId::View,
    MenuId::Go,
    MenuId::Help,
];

fn menu_label(m: MenuId) -> &'static str {
    match m {
        MenuId::File => "文件",
        MenuId::Edit => "编辑",
        MenuId::Insert => "插入",
        MenuId::View => "视图",
        MenuId::Go => "转到",
        MenuId::Help => "帮助",
    }
}

fn menu_anchor_x(m: MenuId) -> f32 {
    let idx = MENU_ORDER.iter().position(|x| *x == m).unwrap_or(0) as f32;
    36.0 + idx * 42.0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubKind {
    Recent,
    Theme,
}

#[derive(Clone, Copy)]
struct MenuItem {
    label: &'static str,
    acc: &'static str,
    action: &'static str,
    checked: bool,
    danger: bool,
    sub: Option<SubKind>,
    sep: bool,
}

fn mi(label: &'static str, acc: &'static str, action: &'static str) -> MenuItem {
    MenuItem {
        label,
        acc,
        action,
        checked: false,
        danger: false,
        sub: None,
        sep: false,
    }
}

const SEP: MenuItem = MenuItem {
    label: "",
    acc: "",
    action: "",
    checked: false,
    danger: false,
    sub: None,
    sep: true,
};

fn menu_items(s: &State, menu: MenuId) -> Vec<MenuItem> {
    match menu {
        MenuId::File => vec![
            mi("新建", "Ctrl+N", "new-file"),
            mi("新建标签页", "Ctrl+T", "new-tab"),
            mi("新建窗口", "Ctrl+Shift+N", "new-window"),
            mi("打开文件…", "Ctrl+O", "open-file"),
            mi("打开文件夹…", "Ctrl+Shift+O", "open-folder"),
            MenuItem {
                sub: Some(SubKind::Recent),
                ..mi("最近打开", "", "")
            },
            SEP,
            mi("重新加载", "Ctrl+R", "reload-file"),
            SEP,
            mi("保存", "Ctrl+S", "save"),
            mi("另存为…", "Ctrl+Shift+S", "save-as"),
            mi("导出 HTML…", "", "export-html"),
            SEP,
            mi("偏好设置…", "Ctrl+,", "settings"),
            SEP,
            mi("关闭标签页", "Ctrl+W", "close-tab"),
            MenuItem {
                danger: true,
                ..mi("关闭窗口", "Alt+F4", "close-window")
            },
        ],
        MenuId::Edit => vec![
            mi("撤销", "Ctrl+Z", "undo"),
            mi("重做", "Ctrl+Y", "redo"),
            SEP,
            mi("加粗", "Ctrl+B", "bold"),
            mi("斜体", "Ctrl+I", "italic"),
            mi("删除线", "Ctrl+Shift+X", "strike"),
            mi("行内代码", "Ctrl+E", "inline-code"),
            SEP,
            mi("剪切", "Ctrl+X", "cut"),
            mi("复制", "Ctrl+C", "copy"),
            mi("粘贴", "Ctrl+V", "paste"),
            SEP,
            mi("全选", "Ctrl+A", "select-all"),
            SEP,
            mi("查找…", "Ctrl+F", "find"),
            mi("替换…", "Ctrl+H", "replace"),
        ],
        MenuId::Insert => vec![
            mi("图片…", "Ctrl+Shift+I", "insert-image"),
            mi("链接…", "Ctrl+K", "insert-link"),
            mi("表格", "", "insert-table"),
            mi("分隔线", "", "insert-hr"),
            SEP,
            mi("代码块", "", "insert-code"),
            mi("引用", "", "insert-quote"),
            mi("任务列表", "", "insert-task"),
        ],
        MenuId::View => vec![
            MenuItem {
                sub: Some(SubKind::Theme),
                ..mi("主题", "", "")
            },
            SEP,
            MenuItem {
                checked: s.mode == Mode::Wysiwyg,
                ..mi("所见即所得", "Ctrl+1", "mode-wysiwyg")
            },
            MenuItem {
                checked: s.mode == Mode::Reading,
                ..mi("阅读视图", "Ctrl+2", "mode-reading")
            },
            MenuItem {
                checked: s.mode == Mode::Source,
                ..mi("源码视图", "Ctrl+3", "mode-source")
            },
        ],
        MenuId::Go => vec![
            mi("上一个标题", "", "outline-prev"),
            mi("下一个标题", "", "outline-next"),
            SEP,
            mi("文档开头", "Ctrl+Home", "doc-start"),
            mi("文档结尾", "Ctrl+End", "doc-end"),
            SEP,
            mi("上一个标签页", "Ctrl+Shift+Tab", "prev-tab"),
            mi("下一个标签页", "Ctrl+Tab", "next-tab"),
        ],
        MenuId::Help => vec![
            mi("键盘快捷键", "Ctrl+/", "shortcuts"),
            SEP,
            mi("打开日志目录", "", "open-logs-dir"),
            mi("打开备份目录", "", "open-backups-dir"),
            mi("打开配置目录", "", "open-config-dir"),
            SEP,
            mi("关于", "", "about"),
        ],
    }
}

#[derive(Clone, Default)]
struct FindHits {
    bar: Rect,
    expand: Rect,
    field: Rect,
    case: Rect,
    word: Rect,
    regex: Rect,
    prev: Rect,
    next: Rect,
    more: Rect,
    close: Rect,
    replace_field: Rect,
    preserve: Rect,
    replace_one: Rect,
    replace_all: Rect,
}

#[derive(Clone, Copy, Default)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    fn hit(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 <= self.x + self.w && p.1 >= self.y && p.1 <= self.y + self.h
    }
}

#[derive(Clone)]
struct MenuRowHit {
    rect: Rect,
    action: String,
    sub: Option<SubKind>,
    idx: usize,
}

#[derive(Clone, Default)]
struct DialogHits {
    ok: Rect,
    reset: Rect,
    card: Rect,
}

#[derive(Clone, Default)]
struct UiHits {
    menu_buttons: Vec<(MenuId, Rect)>,
    tb_min: Rect,
    tb_max: Rect,
    tb_close: Rect,
    tabs: Vec<(usize, Rect, Rect)>,
    tab_new: Rect,
    outline: Vec<(usize, Rect, f32)>,
    ws_head_buttons: Vec<(String, Rect)>,
    ws_search: Rect,
    ws_search_case: Rect,
    ws_rows: Vec<(workspace::Row, Rect)>,
    ws_row_actions: Vec<(String, String, bool, Rect)>,
    ws_hits: Vec<(usize, Rect)>,
    ws_inline_input: Rect,
    empty_new: Rect,
    empty_open: Rect,
    empty_folder: Rect,
    find: FindHits,
    menu_popup: Rect,
    menu_rows: Vec<MenuRowHit>,
    submenu: Rect,
    submenu_rows: Vec<MenuRowHit>,
    dialog: DialogHits,
    dialog_buttons: Vec<(String, Rect)>,
    find_menu_item: Rect,
    confirm_buttons: Vec<(String, Rect)>,
    table_buttons: Vec<(String, Rect)>,
}

struct State {
    docs: Vec<Doc>,
    active: usize,
    mode: Mode,
    theme: ThemeMode,
    system_dark: bool,
    prefs: Prefs,
    menu_open: Option<MenuId>,
    sub_open: Option<usize>,
    dialog: Option<DialogKind>,
    confirm: Option<ConfirmState>,
    pending_recovery: Vec<persist::RecoveredBackup>,
    drag_hover: bool,
    find_open: bool,
    replace_open: bool,
    find_menu_open: bool,
    find: InputField,
    replace: InputField,
    case_sensitive: bool,
    whole_word: bool,
    regex_mode: bool,
    preserve_case: bool,
    find_scope: Option<Range<usize>>,
    match_cursor: usize,
    focus_field: FocusField,
    ws_root: Option<workspace::Node>,
    ws_scroll: usize,
    ws_truncated: bool,
    ws_inline: Option<WsInline>,
    ws_search: String,
    ws_search_case: bool,
    ws_search_hits: Vec<workspace::SearchHit>,
    ws_search_truncated: bool,
    ws_search_pending: Option<Instant>,
    recent: Vec<PathBuf>,
    toast: String,
    toast_until: Option<Instant>,
    toast_gen: u64,
    event_proxy: Option<EventLoopProxy<AppEvent>>,
    event_window: Option<WindowId>,
    outline_active: usize,
    layout: Option<DocLayout>,
    preedit: String,
    ime_enabled: bool,
    mouse_selecting: bool,
    last_click: Option<(Instant, usize)>,
    scroll_to_caret: bool,
    hits: UiHits,
    window_size: (f32, f32),
    window_pos: Option<(f32, f32)>,
    window_maximized: bool,
    scale: f32,
}

impl State {
    fn new() -> Self {
        let mut state = Self {
            docs: Vec::new(),
            active: 0,
            mode: Mode::Wysiwyg,
            theme: ThemeMode::System,
            system_dark: false,
            prefs: Prefs::default(),
            menu_open: None,
            sub_open: None,
            dialog: None,
            confirm: None,
            pending_recovery: Vec::new(),
            drag_hover: false,
            find_open: false,
            replace_open: false,
            find_menu_open: false,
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
            ws_search_hits: Vec::new(),
            ws_search_truncated: false,
            ws_search_pending: None,
            recent: Vec::new(),
            toast: String::new(),
            toast_until: None,
            toast_gen: 0,
            event_proxy: None,
            event_window: None,
            outline_active: 0,
            layout: None,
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

    fn alloc_id(&mut self) -> u64 {
        NEXT_DOC_ID.fetch_add(1, Ordering::Relaxed)
    }
    fn active_index(&self) -> usize {
        self.active.min(self.docs.len().saturating_sub(1))
    }
    fn doc(&self) -> &Doc {
        &self.docs[self.active_index()]
    }
    fn doc_mut(&mut self) -> &mut Doc {
        let i = self.active_index();
        &mut self.docs[i]
    }
    fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        let idx = self.active_index();
        if let Some(doc) = self.docs.get_mut(idx) {
            doc.set_view_mode(mode);
        }
    }
    fn effective_dark(&self) -> bool {
        match self.theme {
            ThemeMode::System => self.system_dark,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    }
    fn window_title(&self) -> String {
        let d = self.doc();
        format!(
            "{}{} — {}",
            d.name(),
            if d.dirty() { " ●" } else { "" },
            APP_NAME
        )
    }
    fn geom(&self) -> Geom {
        geom(self, self.window_size.0, self.window_size.1)
    }
    fn rebuild_layout(&mut self, fs: &mut FontSystem) {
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
        let cfg = span_layout::Config {
            content_width: g.content_w.max(120.0),
            font_size: self.prefs.font_size,
            reading,
            source_mode,
            palette: &pal,
            font_kind: self.prefs.font,
            base_dir: base_dir.as_deref(),
        };
        let layout = {
            let doc = self.doc();
            span_layout::build_layout(&doc.text, &doc.app.parsed, fs, &cfg)
        };
        self.layout = Some(layout);
    }
    /// Toast 提示：显示 3 秒后自动收起。
    fn toast(&mut self, s: impl Into<String>) {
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
    fn expire_toast(&mut self, now: Instant) -> bool {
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
    fn push_recent(&mut self, path: &Path) {
        self.recent.retain(|p| !same_path(p, path));
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(10);
    }
    fn stored_config(&self) -> persist::StoredConfig {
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
    fn load_persisted(&mut self) {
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
    fn check_external(&mut self) -> bool {
        let mut msgs: Vec<String> = Vec::new();
        for d in &mut self.docs {
            let Some(path) = d.path.clone() else {
                continue;
            };
            let fp = file_fingerprint(&path);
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
    fn auto_save_and_backup(&mut self) -> bool {
        let autosave = self.prefs.autosave;
        let mut errors: Vec<String> = Vec::new();
        for i in 0..self.docs.len() {
            if autosave && self.docs[i].dirty() {
                if let Some(path) = self.docs[i].path.clone() {
                    let text = self.docs[i].text.clone();
                    let enc = self.docs[i].encoding;
                    let crlf = self.docs[i].crlf;
                    match write_file(&path, &text, enc, crlf) {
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
    fn apply_recovery(&mut self) {
        let items = std::mem::take(&mut self.pending_recovery);
        log::info!("恢复崩溃备份：{} 篇", items.len());
        for item in items {
            persist::remove_backup_file(&item.file);
            let enc = Enc::from_tag(&item.enc);
            let disk = item.path.as_deref().and_then(|p| read_file(p).ok());
            let (saved, disk_enc, crlf) = match disk {
                Some((t, e, c)) => (t, e, c),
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
        self.scroll_to_caret = true;
    }
    fn discard_recovery(&mut self) {
        let mut count = 0usize;
        for item in std::mem::take(&mut self.pending_recovery) {
            persist::remove_backup_file(&item.file);
            count += 1;
        }
        log::info!("丢弃崩溃备份：{count} 篇");
    }
    fn build_find_regex(&self) -> Result<regex::Regex, ()> {
        let query = self.find.text.as_str();
        if query.is_empty() {
            return Err(());
        }
        let base = if self.regex_mode {
            query.to_string()
        } else {
            regex::escape(query)
        };
        let pattern = if self.whole_word {
            format!(r"\b(?:{base})\b")
        } else {
            base
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.case_sensitive)
            .multi_line(true)
            .build()
            .map_err(|_| ())
    }
    fn find_ranges_on(&self, text: &str) -> Result<Vec<Range<usize>>, ()> {
        if self.find.text.is_empty() {
            return Ok(Vec::new());
        }
        let re = self.build_find_regex()?;
        let mut ranges: Vec<Range<usize>> = re
            .find_iter(text)
            .map(|m| m.start()..m.end())
            .filter(|r| r.start < r.end)
            .collect();
        if let Some(scope) = &self.find_scope {
            ranges.retain(|r| r.start >= scope.start && r.end <= scope.end);
        }
        Ok(ranges)
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().replace('\\', "/").to_lowercase()
        == b.to_string_lossy().replace('\\', "/").to_lowercase()
}

#[derive(Clone, Copy)]
struct Geom {
    w: f32,
    h: f32,
    title_h: f32,
    tabs_h: f32,
    body_top: f32,
    body_bottom: f32,
    sidebar_w: f32,
    doc_x: f32,
    doc_top: f32,
    content_w: f32,
    show_tabs: bool,
    show_sidebar: bool,
}

fn geom(s: &State, w: f32, h: f32) -> Geom {
    let show_tabs = s.docs.len() > 1;
    let tabs_h = if show_tabs { TAB_H } else { 0.0 };
    let status_h = if s.mode == Mode::Wysiwyg { BAR_H } else { 0.0 };
    let body_top = TITLE_H + tabs_h;
    let body_bottom = (h - status_h).max(body_top + 10.0);
    let show_sidebar = s.mode != Mode::Source;
    let sidebar_w = if show_sidebar { OUTLINE_W } else { 0.0 };
    let avail_w = (w - sidebar_w).max(120.0);
    let max_w = if s.mode == Mode::Reading {
        (s.prefs.width - 60.0).max(320.0)
    } else if s.mode == Mode::Source {
        w.max(320.0)
    } else {
        s.prefs.width.max(360.0)
    };
    let col_w = max_w.min(if s.mode == Mode::Source { w } else { avail_w });
    let (doc_x, doc_top, content_w) = if s.mode == Mode::Source {
        (32.0, body_top + 56.0, (w - 64.0).max(120.0))
    } else {
        let doc_x = sidebar_w + (avail_w - col_w) / 2.0 + 32.0;
        let top_pad = if s.mode == Mode::Reading { 72.0 } else { 56.0 };
        (doc_x, body_top + top_pad, (col_w - 64.0).max(120.0))
    };
    Geom {
        w,
        h,
        title_h: TITLE_H,
        tabs_h,
        body_top,
        body_bottom,
        sidebar_w,
        doc_x,
        doc_top,
        content_w,
        show_tabs,
        show_sidebar,
    }
}

// ---- 文件工具 --------------------------------------------------------------

fn read_file(path: &Path) -> Result<(String, Enc, bool), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let t = String::from_utf8_lossy(rest).into_owned();
        let crlf = t.contains("\r\n");
        return Ok((normalize_newlines(t), Enc::Utf8Bom, crlf));
    }
    let (t, enc) = match String::from_utf8(bytes.clone()) {
        Ok(t) => (t, Enc::Utf8),
        Err(_) => {
            let (t, _, _) = GB18030.decode(&bytes);
            (t.into_owned(), Enc::Gb18030)
        }
    };
    let crlf = t.contains("\r\n");
    Ok((normalize_newlines(t), enc, crlf))
}

fn normalize_newlines(s: String) -> String {
    if !s.contains('\r') {
        return s;
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn encode_text(text: &str, enc: Enc) -> Vec<u8> {
    match enc {
        Enc::Utf8 => text.as_bytes().to_vec(),
        Enc::Utf8Bom => {
            let mut out = vec![0xEF, 0xBB, 0xBF];
            out.extend_from_slice(text.as_bytes());
            out
        }
        Enc::Gb18030 => {
            let (bytes, _, _) = GB18030.encode(text);
            bytes.into_owned()
        }
    }
}

fn write_file(path: &Path, text: &str, enc: Enc, crlf: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let payload = if crlf {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    };
    let bytes = encode_text(&payload, enc);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = path.with_extension(format!("mdview-tmp-{stamp}"));
    let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(&bytes).map_err(|e| e.to_string())?;
    f.sync_all().ok();
    drop(f);
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        fs::write(path, &bytes).map_err(|e2| format!("{err}; {e2}"))?;
    }
    Ok(())
}

// ---- 导出 HTML -------------------------------------------------------------

const EXPORT_CSS: &str = r#"
:root { color-scheme: light dark; }
body { margin: 0; background: #ffffff; color: #1f2328; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif; line-height: 1.7; }
article { max-width: 780px; margin: 0 auto; padding: 48px 32px; }
h1, h2, h3, h4, h5, h6 { line-height: 1.3; margin: 1.6em 0 0.6em; }
h1 { font-size: 2em; border-bottom: 1px solid #d0d7de; padding-bottom: 0.3em; }
h2 { font-size: 1.5em; border-bottom: 1px solid #d0d7de; padding-bottom: 0.3em; }
code { font-family: ui-monospace, SFMono-Regular, Consolas, monospace; background: #f6f8fa; padding: 0.15em 0.35em; border-radius: 4px; font-size: 0.9em; }
pre { background: #f6f8fa; padding: 14px 16px; border-radius: 6px; overflow: auto; }
pre code { background: none; padding: 0; }
blockquote { margin: 1em 0; padding: 0.2em 1em; border-left: 4px solid #d0d7de; color: #57606a; }
table { border-collapse: collapse; margin: 1em 0; }
th, td { border: 1px solid #d0d7de; padding: 6px 12px; }
th { background: #f6f8fa; }
img { max-width: 100%; }
hr { border: none; border-top: 1px solid #d0d7de; margin: 2em 0; }
a { color: #0969da; }
@media (prefers-color-scheme: dark) {
  body { background: #0d1117; color: #e6edf3; }
  a { color: #58a6ff; }
  code, pre, th { background: #161b22; }
  blockquote { color: #8b949e; border-left-color: #30363d; }
  h1, h2, th, td, hr { border-color: #30363d; }
}
"#;

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// 把相对路径的 `<img src="...">` 就地内联成 data URL；超过 32 MiB 或读不到就保留原路径。
fn inline_images(html: &str, base_dir: Option<&Path>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(pos) = rest.find("<img ") {
        let (head, tail) = rest.split_at(pos);
        out.push_str(head);
        let Some(end_rel) = tail.find('>') else {
            out.push_str(tail);
            return out;
        };
        out.push_str(&inline_one_img(&tail[..=end_rel], base_dir));
        rest = &tail[end_rel + 1..];
    }
    out.push_str(rest);
    out
}

fn inline_one_img(tag: &str, base_dir: Option<&Path>) -> String {
    let Some(si) = tag.find("src=\"") else {
        return tag.to_string();
    };
    let start = si + 5;
    let Some(rel_len) = tag[start..].find('"') else {
        return tag.to_string();
    };
    let src = &tag[start..start + rel_len];
    if src.is_empty()
        || src.starts_with("http://")
        || src.starts_with("https://")
        || src.starts_with("data:")
    {
        return tag.to_string();
    }
    let Some(base) = base_dir else {
        return tag.to_string();
    };
    let p = Path::new(src);
    let path = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    let Ok(md) = fs::metadata(&path) else {
        return tag.to_string();
    };
    if md.len() > 32 * 1024 * 1024 {
        return tag.to_string();
    }
    let Ok(bytes) = fs::read(&path) else {
        return tag.to_string();
    };
    let data = format!("data:{};base64,{}", mime_for(&path), base64_encode(&bytes));
    format!("{}{}{}", &tag[..start], data, &tag[start + rel_len..])
}

fn render_markdown_html(text: &str, base_dir: Option<&Path>, title: &str) -> String {
    use pulldown_cmark::{Options, Parser};
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_MATH);
    let parser = Parser::new_ext(text, opts);
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, parser);
    let body = inline_images(&body, base_dir);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>{}</style>\n</head>\n<body>\n<article class=\"markdown-body\">\n{}\n</article>\n</body>\n</html>\n",
        html_escape(title),
        EXPORT_CSS,
        body
    )
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt"))
}

struct Painter<'a> {
    scene: Scene,
    fs: &'a mut FontSystem,
    pal: Palette,
}

impl<'a> Painter<'a> {
    fn new(scene: Scene, fs: &'a mut FontSystem, pal: Palette) -> Self {
        Self { scene, fs, pal }
    }

    fn rect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        self.scene.rect(layer, x, y, w, h, c.to_array());
    }
    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, layer: usize, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, c: Rgba) {
        self.scene.line(layer, x1, y1, x2, y2, width, c.to_array());
    }
    fn rrect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Rgba) {
        self.scene
            .rounded_rect(layer, x, y, w, h, radius, c.to_array());
    }
    fn border_rect(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        bw: f32,
        border: Rgba,
        fill: Rgba,
    ) {
        self.scene.border_rect(
            layer,
            x,
            y,
            w,
            h,
            radius,
            bw,
            border.to_array(),
            fill.to_array(),
        );
    }

    fn ui_font(
        &self,
        size: f32,
        weight: Weight,
        family: Family<'static>,
    ) -> (Metrics, Attrs<'static>) {
        let lh = (size * 1.38).max(size + 2.0);
        (
            Metrics::new(size, lh),
            Attrs::new().family(family).weight(weight),
        )
    }

    /// 单行 UI 文本；返回逻辑宽度。y 是文本行顶部。
    #[allow(clippy::too_many_arguments)]
    fn text_at(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        family: Family<'static>,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let (metrics, attrs) = self.ui_font(size, weight, family);
        let mut buf = Buffer::new(self.fs, metrics);
        buf.set_wrap(Wrap::None);
        buf.set_text(text, &attrs.color(gc(color)), Shaping::Advanced, None);
        buf.shape_until_scroll(self.fs, false);
        let mut width = 0.0f32;
        for run in buf.layout_runs() {
            width = width.max(run.line_w);
        }
        self.scene.text(
            layer,
            TextDraw {
                buffer: buf,
                left: x,
                top: y,
                clip,
                color: gc(color),
            },
        );
        width
    }

    fn text(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        self.text_at(
            layer,
            text,
            x,
            y,
            size,
            weight,
            color,
            Family::SansSerif,
            clip,
        )
    }

    fn measure(&mut self, text: &str, size: f32, weight: Weight, family: Family<'static>) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let (metrics, attrs) = self.ui_font(size, weight, family);
        let mut buf = Buffer::new(self.fs, metrics);
        buf.set_wrap(Wrap::None);
        buf.set_text(text, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(self.fs, false);
        let mut width = 0.0f32;
        for run in buf.layout_runs() {
            width = width.max(run.line_w);
        }
        width
    }

    fn line_h(size: f32) -> f32 {
        (size * 1.38).max(size + 2.0)
    }

    fn text_center_y(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        cy: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        family: Family<'static>,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        let top = cy - Self::line_h(size) * 0.5;
        self.text_at(layer, text, x, top, size, weight, color, family, clip)
    }

    fn chip(&mut self, layer: usize, x: f32, y: f32, text: &str, primary: bool) -> f32 {
        let (size, weight) = (11.0, Weight::NORMAL);
        let w = self.measure(text, size, weight, Family::Monospace);
        let box_w = w + 12.0;
        let h = 19.0;
        let border = if primary {
            white().with_a(0.35)
        } else {
            self.pal.border
        };
        let fg = if primary { white() } else { self.pal.muted };
        self.rrect(layer, x, y, box_w, h, 4.0, Rgba::new(0.0, 0.0, 0.0, 0.0));
        self.scene.rounded_rect(
            layer,
            x,
            y,
            box_w,
            h,
            4.0,
            Rgba::new(0.0, 0.0, 0.0, 0.0).to_array(),
        );
        // 细边框：外框 + 内填充
        let fill = if primary {
            self.pal.accent
        } else {
            self.pal.control
        };
        self.border_rect(layer, x, y, box_w, h, 4.0, 1.0, border, fill);
        self.text_center_y(
            layer,
            text,
            x + 6.0,
            y + h * 0.5,
            size,
            weight,
            fg,
            Family::Monospace,
            None,
        );
        box_w
    }
}

// ---- 场景构建 --------------------------------------------------------------

fn paint_scene(s: &State, fs: &mut FontSystem) -> (Scene, UiHits) {
    let dark = s.effective_dark();
    let pal = Palette::new(dark);
    let g = s.geom();
    let mut hits = UiHits::default();
    let mut p = Painter::new(Scene::new(g.w, g.h, s.scale, pal.bg.to_array()), fs, pal);
    // 标题栏
    p.rect(LAYER_BASE, 0.0, 0.0, g.w, g.title_h, p.pal.chrome.clone());
    p.rect(LAYER_BASE, 0.0, g.title_h - 1.0, g.w, 1.0, p.pal.hairline);
    // Logo
    p.rrect(LAYER_BASE, 10.0, 7.0, 16.0, 16.0, 4.0, hex(0x4f7df7));
    p.text_center_y(
        LAYER_BASE,
        "M",
        13.5,
        15.0,
        10.0,
        Weight::BOLD,
        white(),
        Family::SansSerif,
        None,
    );
    for menu in MENU_ORDER {
        let ax = menu_anchor_x(menu);
        let r = Rect::new(ax, 2.0, 40.0, 26.0);
        if s.menu_open == Some(menu) {
            p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.accent_soft);
        }
        let color = if s.menu_open == Some(menu) {
            p.pal.accent
        } else {
            p.pal.text
        };
        p.text_center_y(
            LAYER_BASE,
            menu_label(menu),
            ax + 8.0,
            15.0,
            12.0,
            Weight::NORMAL,
            color,
            Family::SansSerif,
            None,
        );
        hits.menu_buttons.push((menu, r));
    }

    // 居中标题
    let title = s.window_title();
    let title_w = p.measure(&title, 14.0, Weight::SEMIBOLD, Family::SansSerif);
    let left_w = 36.0 + MENU_ORDER.len() as f32 * 42.0;
    let center_x = left_w + (g.w - left_w - 138.0 - title_w) * 0.5;
    p.text_center_y(
        LAYER_BASE,
        &title,
        center_x.max(left_w + 8.0),
        15.0,
        14.0,
        Weight::SEMIBOLD,
        p.pal.text,
        Family::SansSerif,
        Some([left_w, 0.0, (g.w - left_w - 138.0).max(40.0), TITLE_H]),
    );

    // 窗口按钮
    let ctl_y = 0.0;
    let ctl_x = g.w - 138.0;
    let min_r = Rect::new(ctl_x, ctl_y, 46.0, TITLE_H);
    let max_r = Rect::new(ctl_x + 46.0, ctl_y, 46.0, TITLE_H);
    let close_r = Rect::new(ctl_x + 92.0, ctl_y, 46.0, TITLE_H);
    p.rrect(LAYER_BASE, min_r.x + 16.0, 15.0, 13.0, 1.4, 0.7, p.pal.text);
    p.border_rect(
        LAYER_BASE,
        max_r.x + 16.0,
        8.5,
        13.0,
        13.0,
        0.0,
        1.2,
        p.pal.text,
        p.pal.chrome,
    );
    // close X：与最小化 / 最大化同尺寸的 13×13 线条图标，不再用字号偏大的文字字形
    let cx = close_r.x + 16.0 + 6.5;
    let cy = 15.0;
    let xcol = p.pal.text;
    let half = 6.5;
    p.line(
        LAYER_BASE,
        cx - half,
        cy - half,
        cx + half,
        cy + half,
        1.4,
        xcol,
    );
    p.line(
        LAYER_BASE,
        cx - half,
        cy + half,
        cx + half,
        cy - half,
        1.4,
        xcol,
    );
    hits.tb_min = min_r;
    hits.tb_max = max_r;
    hits.tb_close = close_r;

    // 标签栏
    if g.show_tabs {
        let y0 = g.title_h;
        p.rect(LAYER_BASE, 0.0, y0, g.w, g.tabs_h, p.pal.chrome);
        p.rect(
            LAYER_BASE,
            0.0,
            y0 + g.tabs_h - 1.0,
            g.w,
            1.0,
            p.pal.hairline,
        );
        let mut tx = 6.0f32;
        for (i, doc) in s.docs.iter().enumerate() {
            let active = i == s.active;
            let name = doc.name();
            let tw = p
                .measure(&name, 12.5, Weight::NORMAL, Family::SansSerif)
                .min(150.0);
            let w = (12.0 + tw + 6.0 + if doc.dirty() { 6.0 } else { 0.0 } + 8.0 + 18.0 + 4.0)
                .max(80.0)
                .min(200.0);
            let r = Rect::new(tx, y0, w, g.tabs_h);
            if active {
                p.rect(LAYER_BASE, tx, y0, w, g.tabs_h, p.pal.bg);
                p.rect(LAYER_BASE, tx, y0 + g.tabs_h - 2.0, w, 2.0, p.pal.accent);
            }
            p.rect(LAYER_BASE, tx + w - 1.0, y0, 1.0, g.tabs_h, p.pal.hairline);
            let fg = if active { p.pal.text } else { p.pal.text2 };
            p.text_center_y(
                LAYER_BASE,
                &name,
                tx + 12.0,
                y0 + g.tabs_h * 0.5,
                12.5,
                Weight::NORMAL,
                fg,
                Family::SansSerif,
                Some([tx, y0, (w - 40.0).max(10.0), g.tabs_h]),
            );
            let dx = tx + 12.0 + tw + 6.0;
            if doc.dirty() {
                p.rrect(LAYER_BASE, dx, y0 + 14.0, 6.0, 6.0, 3.0, p.pal.accent);
            }
            let close_r = Rect::new(tx + w - 24.0, y0 + 8.0, 18.0, 18.0);
            if active {
                p.text_center_y(
                    LAYER_BASE,
                    "×",
                    close_r.x + 5.0,
                    y0 + g.tabs_h * 0.5,
                    13.0,
                    Weight::NORMAL,
                    p.pal.text3,
                    Family::SansSerif,
                    None,
                );
            }
            hits.tabs.push((i, r, close_r));
            tx += w;
        }
        let new_r = Rect::new(tx + 4.0, y0 + 4.0, 26.0, 26.0);
        p.text_center_y(
            LAYER_BASE,
            "+",
            new_r.x + 8.0,
            y0 + g.tabs_h * 0.5,
            16.0,
            Weight::NORMAL,
            p.pal.text2,
            Family::SansSerif,
            None,
        );
        hits.tab_new = new_r;
    }

    // 侧栏
    let layout = s.layout.as_ref();
    let mut outline_start_y = g.body_top;
    if g.show_sidebar {
        let side_h = g.body_bottom - g.body_top;
        p.rect(
            LAYER_BASE,
            0.0,
            g.body_top,
            g.sidebar_w,
            side_h,
            p.pal.outline_bg,
        );
        p.rect(
            LAYER_BASE,
            g.sidebar_w - 1.0,
            g.body_top,
            1.0,
            side_h,
            p.pal.outline_border,
        );
        // 工作区文件侧栏：头部操作 + 搜索框 + 懒加载目录树 / 搜索结果
        if s.ws_root.is_some() {
            let (files_h, _) = s.ws_layout(&g);
            let top = g.body_top;
            let root = s.ws_root.as_ref().unwrap();
            let clip_side = [0.0, top, OUTLINE_W, files_h];
            p.text(
                LAYER_BASE,
                &root.name,
                10.0,
                top + 8.0,
                13.0,
                Weight::SEMIBOLD,
                p.pal.muted,
                Some([8.0, top, 126.0, 26.0]),
            );
            let head_actions = [
                ("new-file", "＋"),
                ("new-folder", "夹"),
                ("refresh", "刷"),
                ("reveal-root", "显"),
                ("close", "×"),
            ];
            let mut bx = g.sidebar_w - 4.0 - head_actions.len() as f32 * 18.0;
            for (action, label) in head_actions {
                let r = Rect::new(bx, top + 4.0, 18.0, 20.0);
                p.text_center_y(
                    LAYER_BASE,
                    label,
                    bx + 3.0,
                    top + 14.0,
                    12.0,
                    Weight::NORMAL,
                    p.pal.text2,
                    Family::SansSerif,
                    Some(clip_side),
                );
                hits.ws_head_buttons.push((action.to_string(), r));
                bx += 18.0;
            }
            // 搜索框 + Aa
            let search_r = Rect::new(8.0, top + 31.0, g.sidebar_w - 8.0 - 28.0 - 4.0, 24.0);
            p.border_rect(
                LAYER_BASE,
                search_r.x,
                search_r.y,
                search_r.w,
                search_r.h,
                5.0,
                1.0,
                if s.focus_field == FocusField::WorkspaceSearch {
                    p.pal.accent
                } else {
                    p.pal.border
                },
                p.pal.control,
            );
            let query_shown = if s.ws_search.is_empty() {
                "搜索工作区"
            } else {
                s.ws_search.as_str()
            };
            p.text(
                LAYER_BASE,
                query_shown,
                search_r.x + 7.0,
                search_r.y + 5.0,
                12.0,
                Weight::NORMAL,
                if s.ws_search.is_empty() {
                    p.pal.faint
                } else {
                    p.pal.text
                },
                Some([search_r.x + 4.0, search_r.y, search_r.w - 8.0, search_r.h]),
            );
            hits.ws_search = search_r;
            let case_r = Rect::new(g.sidebar_w - 28.0, top + 31.0, 22.0, 24.0);
            p.border_rect(
                LAYER_BASE,
                case_r.x,
                case_r.y,
                case_r.w,
                case_r.h,
                5.0,
                1.0,
                if s.ws_search_case {
                    p.pal.accent
                } else {
                    p.pal.hairline
                },
                if s.ws_search_case {
                    p.pal.accent_soft
                } else {
                    p.pal.control
                },
            );
            p.text_center_y(
                LAYER_BASE,
                "Aa",
                case_r.x + 3.0,
                case_r.y + 12.0,
                11.0,
                Weight::NORMAL,
                if s.ws_search_case {
                    p.pal.accent
                } else {
                    p.pal.text2
                },
                Family::Monospace,
                None,
            );
            hits.ws_search_case = case_r;

            let rows_y = top + 62.0;
            let mut rows_h = (files_h - 64.0).max(20.0);
            let mut y = rows_y;
            if let Some(inline) = &s.ws_inline {
                let input_r = Rect::new(8.0, y + 1.0, OUTLINE_W - 16.0, 24.0);
                p.border_rect(
                    LAYER_BASE,
                    input_r.x,
                    input_r.y,
                    input_r.w,
                    input_r.h,
                    4.0,
                    1.0,
                    p.pal.accent,
                    p.pal.control,
                );
                let placeholder = match inline.kind {
                    WsInlineKind::Rename => "重命名",
                    WsInlineKind::NewFolder => "文件夹名…",
                    WsInlineKind::NewFile => "文件名…",
                };
                let (shown, color) = if inline.value.is_empty() {
                    (placeholder, p.pal.faint)
                } else {
                    (inline.value.as_str(), p.pal.text)
                };
                p.text(
                    LAYER_BASE,
                    shown,
                    input_r.x + 6.0,
                    input_r.y + 5.0,
                    12.0,
                    Weight::NORMAL,
                    color,
                    Some([input_r.x + 3.0, input_r.y, input_r.w - 6.0, input_r.h]),
                );
                // 输入光标
                let tw = p.measure(&inline.value, 12.0, Weight::NORMAL, Family::SansSerif);
                let cx = (input_r.x + 6.0 + tw).min(input_r.x + input_r.w - 4.0);
                p.rect(LAYER_BASE, cx, input_r.y + 5.0, 1.2, 14.0, p.pal.accent);
                hits.ws_inline_input = input_r;
                y += 26.0;
                rows_h = (rows_h - 26.0).max(12.0);
            }
            let clip_rows = [0.0, y, OUTLINE_W, rows_h];
            let visible = ((rows_h / 26.0).floor() as usize).max(1);
            let query = s.ws_search.trim().to_string();
            if !query.is_empty() {
                if s.ws_search_hits.is_empty() {
                    p.text(
                        LAYER_BASE,
                        "没有匹配",
                        12.0,
                        y + 6.0,
                        12.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
                let start = s
                    .ws_scroll
                    .min(s.ws_search_hits.len().saturating_sub(visible));
                let mut ry = y;
                for (idx, hit) in s
                    .ws_search_hits
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(visible)
                {
                    let r = Rect::new(4.0, ry, OUTLINE_W - 8.0, 25.0);
                    let active = s
                        .doc()
                        .path
                        .as_deref()
                        .is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&hit.path));
                    if active {
                        p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.outline_active_bg);
                    }
                    let loc = format!("{}:{}", hit.name, hit.line);
                    let lw = p
                        .measure(&loc, 11.0, Weight::MEDIUM, Family::SansSerif)
                        .min(110.0);
                    p.text(
                        LAYER_BASE,
                        &loc,
                        8.0,
                        ry + 5.0,
                        11.0,
                        Weight::MEDIUM,
                        p.pal.text2,
                        Some([6.0, ry, 116.0, 25.0]),
                    );
                    p.text(
                        LAYER_BASE,
                        &hit.preview,
                        8.0 + lw + 6.0,
                        ry + 5.0,
                        11.5,
                        Weight::NORMAL,
                        p.pal.muted,
                        Some([4.0 + lw, ry, OUTLINE_W - 8.0, 25.0]),
                    );
                    hits.ws_hits.push((idx, r));
                    ry += 26.0;
                }
                if s.ws_search_truncated {
                    p.text(
                        LAYER_BASE,
                        "结果过多，已截断",
                        10.0,
                        ry + 6.0,
                        11.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
            } else {
                let rows = s.ws_rows();
                if rows.is_empty() {
                    p.text(
                        LAYER_BASE,
                        "（空目录）",
                        12.0,
                        y + 6.0,
                        12.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
                let start = s.ws_scroll.min(rows.len().saturating_sub(visible));
                let mut ry = y;
                let mut shown_count = 0usize;
                for row in rows.iter().skip(start) {
                    if shown_count >= visible {
                        break;
                    }
                    let r = Rect::new(4.0, ry, OUTLINE_W - 8.0, 25.0);
                    let active = !row.dir
                        && s.doc()
                            .path
                            .as_deref()
                            .is_some_and(|p| workspace::same_path(&p.to_string_lossy(), &row.path));
                    if active {
                        p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.outline_active_bg);
                    }
                    let indent = 8.0 + row.depth.min(6) as f32 * 12.0;
                    if row.dir {
                        p.text(
                            LAYER_BASE,
                            if row.expanded { "▾" } else { "▸" },
                            indent,
                            ry + 4.0,
                            12.0,
                            Weight::NORMAL,
                            p.pal.faint,
                            Some(clip_rows),
                        );
                    }
                    let actions: &[(&str, &str)] = if row.dir {
                        &[
                            ("new-file", "新"),
                            ("new-folder", "夹"),
                            ("rename", "改"),
                            ("reveal", "显"),
                            ("delete", "删"),
                        ]
                    } else {
                        &[("rename", "改"), ("reveal", "显"), ("delete", "删")]
                    };
                    let action_w = 15.0;
                    let actions_x = OUTLINE_W - 4.0 - actions.len() as f32 * action_w;
                    let name_x = indent + 13.0;
                    let name_clip_w = (actions_x - name_x - 2.0).max(20.0);
                    p.text(
                        LAYER_BASE,
                        &row.name,
                        name_x,
                        ry + 4.0,
                        13.0,
                        if row.dir {
                            Weight::MEDIUM
                        } else {
                            Weight::NORMAL
                        },
                        if active {
                            p.pal.outline_active_fg
                        } else if row.dir {
                            p.pal.text2
                        } else {
                            p.pal.muted
                        },
                        Some([name_x - 2.0, ry, name_clip_w, 25.0]),
                    );
                    let mut ax = actions_x;
                    for (action, label) in actions {
                        let ar = Rect::new(ax, ry + 4.0, action_w, 18.0);
                        p.text_center_y(
                            LAYER_BASE,
                            label,
                            ax + 1.0,
                            ry + 13.0,
                            10.5,
                            Weight::NORMAL,
                            p.pal.faint,
                            Family::SansSerif,
                            Some(clip_rows),
                        );
                        hits.ws_row_actions.push((
                            action.to_string(),
                            row.path.clone(),
                            row.dir,
                            ar,
                        ));
                        ax += action_w;
                    }
                    hits.ws_rows.push((row.clone(), r));
                    ry += 26.0;
                    shown_count += 1;
                }
                if s.ws_truncated {
                    p.text(
                        LAYER_BASE,
                        "目录项过多，已截断",
                        10.0,
                        ry + 4.0,
                        11.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
            }
            p.rect(
                LAYER_BASE,
                0.0,
                g.body_top + files_h,
                g.sidebar_w,
                1.0,
                p.pal.hairline,
            );
            outline_start_y = g.body_top + files_h + 1.0;
        }
        let outline = layout.map(|l| l.outline.as_slice()).unwrap_or(&[]);
        p.text(
            LAYER_BASE,
            "大纲",
            20.0,
            outline_start_y + 20.0,
            13.0,
            Weight::SEMIBOLD,
            p.pal.muted,
            None,
        );
        if outline.is_empty() {
            p.text(
                LAYER_BASE,
                "（无标题）",
                20.0,
                outline_start_y + 44.0,
                13.0,
                Weight::NORMAL,
                p.pal.faint,
                None,
            );
        }
        let avail = (g.body_bottom - 20.0 - (outline_start_y + 46.0)).max(0.0);
        let visible_rows = (avail / 28.0).floor() as usize;
        let outline_start = if visible_rows > 0 && s.outline_active >= visible_rows {
            (s.outline_active + 1 - visible_rows).min(outline.len().saturating_sub(1))
        } else {
            0
        };
        let mut oy = outline_start_y + 46.0;
        for (i, h) in outline.iter().enumerate().skip(outline_start) {
            if oy > g.body_bottom - 20.0 {
                break;
            }
            let active = i == s.outline_active;
            let r = Rect::new(12.0, oy, OUTLINE_W - 24.0, 27.0);
            if active {
                p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.outline_active_bg);
            }
            let indent = match h.level {
                1 => 8.0,
                2 => 18.0,
                3 => 30.0,
                4 => 42.0,
                _ => 54.0,
            };
            p.text(
                LAYER_BASE,
                &h.title,
                12.0 + indent,
                oy + 4.0,
                13.0,
                if h.level == 1 {
                    Weight::SEMIBOLD
                } else {
                    Weight::NORMAL
                },
                if active {
                    p.pal.outline_active_fg
                } else {
                    p.pal.muted
                },
                Some([12.0, oy, OUTLINE_W - 24.0, 27.0]),
            );
            hits.outline.push((i, r, h.y));
            oy += 28.0;
        }
    }

    // 文档区
    let doc_clip = [
        g.sidebar_w,
        g.body_top,
        g.w - g.sidebar_w,
        g.body_bottom - g.body_top,
    ];
    let doc = s.doc();
    let show_empty =
        doc.pristine() && s.mode != Mode::Source && layout.map(|l| l.empty).unwrap_or(true);
    if let Some(lay) = layout {
        let scroll = doc.scroll_y;
        let origin_y = g.doc_top - scroll;
        // 独立成段的图片：交给 GPU 纹理管线按真实文件绘制
        for img in &lay.images {
            let ix = g.doc_x + img.x;
            let iy = origin_y + img.y;
            if rect_intersects([ix, iy, img.w, img.h], doc_clip) {
                p.scene
                    .image(LAYER_BASE, img.path.clone(), ix, iy, img.w, img.h, doc_clip);
                // 光标落在图片块里时画一圈聚焦描边（图片块是原子，不展开源码）
                let focused = s.mode == Mode::Wysiwyg
                    && doc.focus >= img.block_start
                    && doc.focus <= img.block_end;
                if focused {
                    let c = p.pal.accent;
                    let t = 2.0;
                    p.rect(LAYER_BASE, ix - t, iy - t, img.w + t * 2.0, t, c);
                    p.rect(LAYER_BASE, ix - t, iy + img.h, img.w + t * 2.0, t, c);
                    p.rect(LAYER_BASE, ix - t, iy, t, img.h, c);
                    p.rect(LAYER_BASE, ix + img.w, iy, t, img.h, c);
                }
            }
        }
        let sel = doc.selection();
        let find_ranges = if s.find_open {
            s.find_ranges_on(&doc.text).unwrap_or_default()
        } else {
            Vec::new()
        };
        let cursor_idx = s.match_cursor.min(find_ranges.len().saturating_sub(1));

        // block decorations + selection/find/caret
        for block in &lay.blocks {
            let sy = origin_y + block.y;
            let sx = g.doc_x + block.x;
            if !rect_intersects([sx, sy, block.width, block.height], doc_clip) {
                continue;
            }
            let code_c = p.pal.code_bg;
            let border_c = p.pal.border;
            let quote_c = p.pal.quote_border;
            let rule_c = p.pal.rule;
            let faint_c = p.pal.faint;
            match &block.decor {
                doc::BlockDecor::Code { lang } => {
                    push_clipped_rrect(
                        &mut p,
                        LAYER_BASE,
                        [sx, sy, block.width, block.height],
                        doc_clip,
                        6.0,
                        code_c,
                    );
                    push_clipped_rrect(
                        &mut p,
                        LAYER_BASE,
                        [sx, sy, block.width, 1.0],
                        doc_clip,
                        0.0,
                        border_c,
                    );
                    if !lang.is_empty() {
                        let lw = p.measure(lang, 11.0, Weight::MEDIUM, Family::SansSerif);
                        p.text(
                            LAYER_BASE,
                            lang,
                            sx + block.width - lw - 12.0,
                            sy + 8.0,
                            11.0,
                            Weight::MEDIUM,
                            faint_c,
                            Some(doc_clip),
                        );
                    }
                }
                doc::BlockDecor::Quote => {
                    push_clipped_rrect(
                        &mut p,
                        LAYER_BASE,
                        [sx, sy, 3.0, block.height],
                        doc_clip,
                        0.0,
                        quote_c,
                    );
                }
                doc::BlockDecor::Hr => {
                    push_clipped_rrect(
                        &mut p,
                        LAYER_BASE,
                        [sx, sy + 10.0, block.width, 1.0],
                        doc_clip,
                        0.0,
                        rule_c,
                    );
                }
                doc::BlockDecor::Table {
                    rows,
                    cols,
                    cell_rects,
                    header_rows,
                } => {
                    if !cell_rects.is_empty() {
                        let mut max_x = 0.0f32;
                        let mut max_y = 0.0f32;
                        for (idx, cr) in cell_rects.iter().enumerate() {
                            let cx = g.doc_x + cr[0];
                            let cyy = origin_y + cr[1];
                            max_x = max_x.max(cr[0] + cr[2]);
                            max_y = max_y.max(cr[1] + cr[3]);
                            let r_idx = idx / (*cols).max(1);
                            if r_idx < *header_rows {
                                push_clipped_rrect(
                                    &mut p,
                                    LAYER_BASE,
                                    [cx, cyy, cr[2], cr[3]],
                                    doc_clip,
                                    0.0,
                                    code_c,
                                );
                            }
                        }
                        // 外框与网格线
                        push_clipped_rrect(
                            &mut p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y, max_x, 1.0],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            &mut p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y + max_y - block.y, max_x, 1.0],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            &mut p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y, 1.0, max_y - block.y],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            &mut p,
                            LAYER_BASE,
                            [
                                g.doc_x + max_x - 1.0,
                                origin_y + block.y,
                                1.0,
                                max_y - block.y,
                            ],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        // 列线 & 行线
                        if let Some(first_row) = cell_rects.get(0) {
                            for c in 0..*cols {
                                if let Some(cr) = cell_rects.get(c) {
                                    let x = g.doc_x + cr[0] + cr[2] - 1.0;
                                    push_clipped_rrect(
                                        &mut p,
                                        LAYER_BASE,
                                        [x, origin_y + block.y, 1.0, max_y - block.y],
                                        doc_clip,
                                        0.0,
                                        rule_c,
                                    );
                                }
                            }
                            let _ = first_row;
                        }
                        for r_idx in 0..*rows {
                            if let Some(cr) = cell_rects.get(r_idx * *cols) {
                                if r_idx > 0 {
                                    let y = origin_y + cr[1];
                                    push_clipped_rrect(
                                        &mut p,
                                        LAYER_BASE,
                                        [g.doc_x, y, max_x, 1.0],
                                        doc_clip,
                                        0.0,
                                        rule_c,
                                    );
                                }
                            }
                        }
                    }
                }
                doc::BlockDecor::None => {}
            }

            // 文本项：选区、查找高亮与文本
            for ti in block.texts.clone() {
                if let Some(t) = lay.texts.get(ti) {
                    if let Some(buf) = lay.buffers.get(t.buf) {
                        let base_x = g.doc_x + t.x;
                        let base_y = origin_y + t.y;
                        if rect_intersects(
                            [base_x, base_y, t.width.max(10.0), t.height.max(10.0)],
                            doc_clip,
                        ) {
                            // 语法高亮底色（diff 的新增 / 删除行），画在选区与文字之下
                            if !t.bgs.is_empty() {
                                for run in buf.layout_runs() {
                                    let line_start =
                                        t.line_starts.get(run.line_i).copied().unwrap_or(0);
                                    let gy = base_y + run.line_top;
                                    if gy + run.line_height < doc_clip[1]
                                        || gy > doc_clip[1] + doc_clip[3]
                                    {
                                        continue;
                                    }
                                    for gph in run.glyphs {
                                        let ds = line_start + gph.start;
                                        let de = line_start + gph.end;
                                        let Some((_, bg)) =
                                            t.bgs.iter().find(|(r, _)| ds < r.end && de > r.start)
                                        else {
                                            continue;
                                        };
                                        let rect = [
                                            base_x + gph.x,
                                            gy,
                                            gph.w.max(1.0),
                                            run.line_height.max(4.0),
                                        ];
                                        push_clipped_rrect(
                                            &mut p, LAYER_BASE, rect, doc_clip, 0.0, *bg,
                                        );
                                    }
                                }
                            }
                            // 选区/查找高亮
                            if !sel.is_empty() || !find_ranges.is_empty() {
                                for run in buf.layout_runs() {
                                    let line_start =
                                        t.line_starts.get(run.line_i).copied().unwrap_or(0);
                                    let gy = base_y + run.line_top;
                                    if gy + run.line_height < doc_clip[1]
                                        || gy > doc_clip[1] + doc_clip[3]
                                    {
                                        continue;
                                    }
                                    for gph in run.glyphs {
                                        let ds = line_start + gph.start;
                                        let de = line_start + gph.end;
                                        let Some((ss, se)) = map_disp_range_to_src(&t.map, ds, de)
                                        else {
                                            continue;
                                        };
                                        if se <= ss {
                                            continue;
                                        }
                                        let mut color: Option<Rgba> = None;
                                        if !sel.is_empty() && ss < sel.end && se > sel.start {
                                            color = Some(p.pal.sel);
                                        }
                                        for (fi, fr) in find_ranges.iter().enumerate() {
                                            if ss < fr.end && se > fr.start {
                                                color = Some(if fi == cursor_idx {
                                                    p.pal.find_current
                                                } else {
                                                    p.pal.find_hit
                                                });
                                                break;
                                            }
                                        }
                                        if let Some(c) = color {
                                            let rect = [
                                                base_x + gph.x,
                                                gy,
                                                gph.w.max(1.0),
                                                run.line_height.max(4.0),
                                            ];
                                            push_clipped_rrect(
                                                &mut p, LAYER_BASE, rect, doc_clip, 2.0, c,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 文档文字（只绘制可见块；glyphon 内部也按 bounds 裁剪）
        for block in &lay.blocks {
            let screen_y = origin_y + block.y;
            if screen_y + block.height < g.body_top || screen_y > g.body_bottom {
                continue;
            }
            for ti in block.texts.clone() {
                if let Some(t) = lay.texts.get(ti) {
                    if let Some(buf) = lay.buffers.get(t.buf) {
                        let sx = g.doc_x + t.x;
                        let sy = origin_y + t.y;
                        if !rect_intersects([sx, sy, t.width.max(8.0), t.height.max(8.0)], doc_clip)
                        {
                            continue;
                        }
                        p.scene.text(
                            LAYER_BASE,
                            TextDraw {
                                buffer: buf.clone(),
                                left: sx,
                                top: sy,
                                clip: Some(doc_clip),
                                color: gc(p.pal.fg),
                            },
                        );
                    }
                }
            }
        }

        // 光标
        if s.mode != Mode::Reading && s.focus_field == FocusField::Doc {
            if let Some(cr) = lay.caret_rect(doc.focus) {
                let rect = [g.doc_x + cr[0] - 1.0, origin_y + cr[1], cr[2], cr[3]];
                if let Some(clipped) = intersect_rect(rect, doc_clip) {
                    p.rrect(
                        LAYER_POPUP,
                        clipped[0],
                        clipped[1],
                        clipped[2],
                        clipped[3],
                        1.0,
                        p.pal.link,
                    );
                }
            }
        }
        // IME 预编辑串
        if s.mode != Mode::Reading && !s.preedit.is_empty() {
            if let Some(cr) = lay.caret_rect(doc.focus) {
                let x = g.doc_x + cr[0];
                let y = origin_y + cr[1];
                let size = s.prefs.font_size;
                let pw = p.measure(&s.preedit, size, Weight::NORMAL, Family::SansSerif);
                p.rrect(LAYER_POPUP, x - 1.0, y, pw + 4.0, cr[3], 2.0, p.pal.bg);
                p.text(
                    LAYER_POPUP,
                    &s.preedit,
                    x + 1.0,
                    y + 1.0,
                    size,
                    Weight::NORMAL,
                    p.pal.fg,
                    Some(doc_clip),
                );
                p.rect(LAYER_POPUP, x, y + cr[3] - 2.0, pw, 1.5, p.pal.link);
            }
        }

        // 滚动条
        let view_h = (g.body_bottom - g.body_top).max(1.0);
        if lay.total_height > view_h {
            let max_scroll = (lay.total_height - view_h).max(1.0);
            let thumb_h = (view_h * view_h / lay.total_height).clamp(28.0, view_h);
            let t = (doc.scroll_y / max_scroll).clamp(0.0, 1.0);
            let ty = g.body_top + t * (view_h - thumb_h);
            p.rrect(
                LAYER_BASE,
                g.w - 9.0,
                ty,
                6.0,
                thumb_h,
                3.0,
                p.pal.faint.with_a(0.35),
            );
        }
    }

    if show_empty {
        paint_empty_state(&mut p, &g, &mut hits);
    }

    // 状态栏
    if s.mode == Mode::Wysiwyg {
        let y = g.h - BAR_H;
        p.rect(LAYER_BASE, 0.0, y, g.w, BAR_H, p.pal.bar_bg);
        p.rect(LAYER_BASE, 0.0, y, g.w, 1.0, p.pal.border);
        let block_total = doc.app.parsed.blocks.len();
        let cur_stop = doc
            .app
            .layout
            .stop_at_byte(doc.focus, markdown::Gravity::Upstream)
            .unwrap_or(0);
        let cur_block = doc
            .app
            .layout
            .locate(cur_stop)
            .map(|(id, _)| id.0 + 1)
            .unwrap_or(1)
            .min(block_total.max(1));
        let stats = if block_total == 0 {
            "-".to_string()
        } else {
            format!("{cur_block}/{block_total}")
        };
        let mono = Family::Monospace;
        let mut x = 18.0f32;
        let label_c = p.pal.muted;
        let val_c = p.pal.fg;
        let items: [(&str, String); 4] = [
            ("块", stats),
            ("字数", doc.app.word_count().to_string()),
            ("停靠点", doc.app.layout.stops().to_string()),
            ("列", column_at(&doc.text, doc.focus).to_string()),
        ];
        for (label, val) in items {
            let w1 = p.text_center_y(
                LAYER_BASE,
                label,
                x,
                y + BAR_H * 0.5,
                12.0,
                Weight::NORMAL,
                label_c,
                mono,
                None,
            );
            x += w1 + 4.0;
            let w2 = p.text_center_y(
                LAYER_BASE,
                &val,
                x,
                y + BAR_H * 0.5,
                12.0,
                Weight::SEMIBOLD,
                val_c,
                mono,
                None,
            );
            x += w2 + 18.0;
        }
        // r 修订号
        let w1 = p.text_center_y(
            LAYER_BASE,
            "r",
            x,
            y + BAR_H * 0.5,
            12.0,
            Weight::NORMAL,
            label_c,
            mono,
            None,
        );
        x += w1;
        p.text_center_y(
            LAYER_BASE,
            &doc.revision.to_string(),
            x,
            y + BAR_H * 0.5,
            12.0,
            Weight::SEMIBOLD,
            val_c,
            mono,
            None,
        );
        if doc.encoding != Enc::Utf8 {
            let label = doc.encoding.display();
            let cw = p.measure(label, 12.0, Weight::SEMIBOLD, Family::SansSerif);
            p.rrect(
                LAYER_BASE,
                x + 18.0,
                y + 6.0,
                cw + 12.0,
                17.0,
                4.0,
                p.pal.outline_active_bg,
            );
            p.text_center_y(
                LAYER_BASE,
                label,
                x + 24.0,
                y + BAR_H * 0.5,
                12.0,
                Weight::SEMIBOLD,
                p.pal.outline_active_fg,
                Family::SansSerif,
                None,
            );
        }
        // 表格工具条：光标在表格里时出现在状态栏
        if edit::table_ctx(&doc.text, doc.focus).is_some() {
            let labels: [(&str, &str); 6] = [
                ("行+", "tbl-row-add"),
                ("行−", "tbl-row-del"),
                ("列+", "tbl-col-add"),
                ("列−", "tbl-col-del"),
                ("↑", "tbl-sort-asc"),
                ("↓", "tbl-sort-desc"),
            ];
            let mut bx = (x + 46.0).max(g.w * 0.42).min((g.w - 320.0).max(20.0));
            for (label, action) in labels {
                let bw = p.measure(label, 12.0, Weight::NORMAL, Family::SansSerif) + 16.0;
                let r = Rect::new(bx, y + 4.0, bw, 21.0);
                p.border_rect(
                    LAYER_BASE,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    4.0,
                    1.0,
                    p.pal.border,
                    p.pal.control,
                );
                p.text_center_y(
                    LAYER_BASE,
                    label,
                    bx + 8.0,
                    y + BAR_H * 0.5,
                    12.0,
                    Weight::NORMAL,
                    p.pal.text,
                    Family::SansSerif,
                    None,
                );
                hits.table_buttons.push((action.to_string(), r));
                bx += bw + 5.0;
            }
        }
        let hint = "← → 移动 · Shift 扩选 · Enter 分段 · Tab 跨格 · Ctrl+S 保存";
        let hw = p.measure(hint, 12.0, Weight::NORMAL, mono);
        p.text_center_y(
            LAYER_BASE,
            hint,
            (g.w - hw - 18.0).max(x + 20.0),
            y + BAR_H * 0.5,
            12.0,
            Weight::NORMAL,
            p.pal.faint,
            mono,
            None,
        );
    }

    // 拖入文件时的落点提示
    if s.drag_hover {
        let r = Rect::new(
            g.sidebar_w + 16.0,
            g.body_top + 16.0,
            (g.w - g.sidebar_w - 32.0).max(40.0),
            (g.body_bottom - g.body_top - 32.0).max(40.0),
        );
        p.border_rect(
            LAYER_POPUP,
            r.x,
            r.y,
            r.w,
            r.h,
            10.0,
            2.0,
            p.pal.accent,
            p.pal.accent.with_a(0.06),
        );
        let label = "松开以打开文件或文件夹";
        let lw = p.measure(label, 14.0, Weight::MEDIUM, Family::SansSerif);
        p.rrect(
            LAYER_POPUP,
            (g.w - lw) * 0.5 - 16.0,
            g.body_top + 28.0,
            lw + 32.0,
            32.0,
            8.0,
            p.pal.toast_bg,
        );
        p.text_center_y(
            LAYER_POPUP,
            label,
            (g.w - lw) * 0.5,
            g.body_top + 44.0,
            14.0,
            Weight::MEDIUM,
            p.pal.toast_fg,
            Family::SansSerif,
            None,
        );
    }

    // 查找栏
    if s.find_open {
        paint_findbar(&mut p, s, &g, &mut hits);
    }

    // 菜单弹层
    if let Some(menu) = s.menu_open {
        paint_menu(&mut p, s, menu, &mut hits);
    }

    // 弹窗
    if let Some(kind) = s.dialog {
        paint_dialog(&mut p, s, &g, kind, &mut hits);
    }

    // 确认框
    if let Some(confirm) = &s.confirm {
        paint_confirm(&mut p, confirm, &g, &mut hits);
    }

    // Toast
    if !s.toast.is_empty() {
        let tw = p.measure(&s.toast, 13.0, Weight::NORMAL, Family::SansSerif);
        let w = (tw + 28.0).max(80.0).min(g.w - 32.0);
        let x = (g.w - w) * 0.5;
        let y = (g.h - 64.0 - 30.0).max(TITLE_H);
        p.rrect(LAYER_POPUP, x, y, w, 30.0, 6.0, p.pal.toast_bg);
        p.text_center_y(
            LAYER_POPUP,
            &s.toast,
            x + 14.0,
            y + 15.0,
            13.0,
            Weight::NORMAL,
            p.pal.toast_fg,
            Family::SansSerif,
            Some([x, y, w, 30.0]),
        );
    }

    (p.scene, hits)
}

fn push_clipped_rrect(
    p: &mut Painter<'_>,
    layer: usize,
    rect: [f32; 4],
    clip: [f32; 4],
    radius: f32,
    color: Rgba,
) {
    if let Some(c) = intersect_rect(rect, clip) {
        let r = if (c[0] - rect[0]).abs() < 0.01
            && (c[1] - rect[1]).abs() < 0.01
            && (c[2] - rect[2]).abs() < 0.01
            && (c[3] - rect[3]).abs() < 0.01
        {
            radius
        } else {
            0.0
        };
        p.rrect(layer, c[0], c[1], c[2], c[3], r, color);
    }
}

fn intersect_rect(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    if x1 > x0 && y1 > y0 {
        Some([x0, y0, x1 - x0, y1 - y0])
    } else {
        None
    }
}

fn rect_intersects(a: [f32; 4], b: [f32; 4]) -> bool {
    intersect_rect(a, b).is_some()
}

fn paint_empty_state(p: &mut Painter<'_>, g: &Geom, hits: &mut UiHits) {
    let card_w = 420.0f32;
    let card_h = 246.0f32;
    let x = g.sidebar_w + (g.w - g.sidebar_w - card_w) * 0.5;
    let y = g.body_top + (g.body_bottom - g.body_top - card_h) * 0.5;
    // 阴影近似
    p.rrect(
        LAYER_BASE,
        x - 10.0,
        y + 10.0,
        card_w + 20.0,
        card_h + 6.0,
        18.0,
        hexa(0x000000, 0.06),
    );
    p.border_rect(
        LAYER_BASE,
        x,
        y,
        card_w,
        card_h,
        12.0,
        1.0,
        p.pal.border,
        p.pal.control,
    );
    p.text(
        LAYER_BASE,
        APP_NAME,
        x + 28.0,
        y + 24.0,
        20.0,
        Weight::BOLD,
        p.pal.text,
        None,
    );
    p.text(
        LAYER_BASE,
        "Rust 内核的 Markdown 编辑器。写点什么，或者打开已有的稿子。",
        x + 28.0,
        y + 54.0,
        13.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let btn_x = x + 28.0;
    let btn_w = card_w - 56.0;
    let mut by = y + 84.0;
    let actions: [(&str, &str, bool); 3] = [
        ("新建文档", "Ctrl+N", true),
        ("打开文件…", "Ctrl+O", false),
        ("打开文件夹…", "Ctrl+Shift+O", false),
    ];
    for (label, acc, primary) in actions {
        let r = Rect::new(btn_x, by, btn_w, 32.0);
        if primary {
            p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 7.0, p.pal.accent);
        } else {
            p.border_rect(
                LAYER_BASE,
                r.x,
                r.y,
                r.w,
                r.h,
                7.0,
                1.0,
                p.pal.border,
                p.pal.control,
            );
        }
        p.text_center_y(
            LAYER_BASE,
            label,
            r.x + 12.0,
            r.y + 16.0,
            13.0,
            Weight::NORMAL,
            if primary { white() } else { p.pal.text },
            Family::SansSerif,
            Some([r.x, r.y, r.w, r.h]),
        );
        let kw = p.measure(acc, 11.0, Weight::NORMAL, Family::Monospace) + 12.0;
        p.chip(LAYER_BASE, r.x + r.w - kw - 8.0, r.y + 6.5, acc, primary);
        match label {
            "新建文档" => hits.empty_new = r,
            "打开文件…" => hits.empty_open = r,
            _ => hits.empty_folder = r,
        }
        by += 38.0;
    }
    p.text(
        LAYER_BASE,
        "把文件拖进窗口也行。全部快捷键见",
        x + 28.0,
        y + 206.0,
        12.0,
        Weight::NORMAL,
        p.pal.faint,
        None,
    );
    let tw = p.measure(
        "把文件拖进窗口也行。全部快捷键见",
        12.0,
        Weight::NORMAL,
        Family::SansSerif,
    );
    p.chip(LAYER_BASE, x + 28.0 + tw + 6.0, y + 205.0, "Ctrl+/", false);
}

struct ColorClear;
impl ColorClear {
    #[allow(dead_code)]
    fn clear() -> Rgba {
        Rgba::new(0.0, 0.0, 0.0, 0.0)
    }
}

fn paint_findbar(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) {
    let w = 372.0f32;
    let top = 42.0 + g.tabs_h;
    let left = (g.w - 28.0 - w).max(4.0);
    let h = if s.replace_open { 68.0 } else { 38.0 };
    p.rrect(
        LAYER_POPUP,
        left - 4.0,
        top + 6.0,
        w + 8.0,
        h,
        12.0,
        hexa(0x000000, 0.06),
    );
    p.border_rect(
        LAYER_POPUP,
        left,
        top,
        w,
        h,
        8.0,
        1.0,
        p.pal.tile_border,
        p.pal.control,
    );
    let pad = 6.0;
    let row1_y = top + pad;
    let field_y = row1_y;
    let field_h = 26.0;
    let fw = 174.0f32;
    hits.find.bar = Rect::new(left, top, w, h);
    hits.find.field = Rect::new(left + 32.0, field_y, fw, field_h);
    // expand
    let ex_r = Rect::new(left + pad, row1_y + 1.0, 24.0, 24.0);
    hits.find.expand = ex_r;
    p.text_center_y(
        LAYER_POPUP,
        if s.replace_open { "▾" } else { "▸" },
        ex_r.x + 7.0,
        ex_r.y + 12.0,
        12.0,
        Weight::NORMAL,
        p.pal.icon,
        Family::SansSerif,
        None,
    );
    // find field
    let fx = left + 32.0;
    p.border_rect(
        LAYER_POPUP,
        fx,
        field_y,
        fw,
        field_h,
        5.0,
        1.0,
        if s.focus_field == FocusField::Find {
            p.pal.accent
        } else {
            p.pal.hairline
        },
        p.pal.bg,
    );
    let query = &s.find.text;
    let shown = if query.is_empty() {
        "查找"
    } else {
        query.as_str()
    };
    p.text_center_y(
        LAYER_POPUP,
        shown,
        fx + 8.0,
        field_y + 13.0,
        12.0,
        Weight::NORMAL,
        if query.is_empty() {
            p.pal.faint
        } else {
            p.pal.fg
        },
        Family::SansSerif,
        Some([fx + 4.0, field_y, fw - 76.0, field_h]),
    );
    if s.focus_field == FocusField::Find {
        let tw = p.measure(query, 12.0, Weight::NORMAL, Family::SansSerif);
        p.rect(
            LAYER_POPUP,
            fx + 8.0 + tw,
            field_y + 5.0,
            1.5,
            16.0,
            p.pal.fg,
        );
    }
    // inline toggles
    let toggle_labels = ["Aa", "ab", ".*"];
    let toggle_on = [s.case_sensitive, s.whole_word, s.regex_mode];
    let mut tx = fx + fw - 74.0;
    for i in 0..3 {
        let r = Rect::new(tx, field_y + 3.0, 22.0, 20.0);
        if toggle_on[i] {
            p.rrect(LAYER_POPUP, r.x, r.y, r.w, r.h, 4.0, p.pal.accent);
        }
        p.text_center_y(
            LAYER_POPUP,
            toggle_labels[i],
            r.x + 4.0,
            r.y + 10.0,
            11.0,
            Weight::SEMIBOLD,
            if toggle_on[i] { white() } else { p.pal.text2 },
            Family::SansSerif,
            None,
        );
        match i {
            0 => hits.find.case = r,
            1 => hits.find.word = r,
            _ => hits.find.regex = r,
        }
        tx += 24.0;
    }
    // count
    let ranges = if s.find.text.is_empty() {
        Ok(Vec::new())
    } else {
        s.find_ranges_on(&s.doc().text)
    };
    let (count_text, bad) = match &ranges {
        Err(()) => ("无效正则".to_string(), true),
        Ok(r) if r.is_empty() && !s.find.text.is_empty() => ("无结果".to_string(), false),
        Ok(r) if r.is_empty() => (String::new(), false),
        Ok(r) => {
            let cur = s.match_cursor.min(r.len() - 1) + 1;
            (format!("{cur}/{}", r.len()), false)
        }
    };
    p.text_center_y(
        LAYER_POPUP,
        &count_text,
        left + 210.0,
        field_y + 13.0,
        12.0,
        Weight::NORMAL,
        if bad { p.pal.danger } else { p.pal.text2 },
        Family::SansSerif,
        Some([left + 208.0, field_y, 54.0, field_h]),
    );
    // buttons prev next more close
    let bx = left + 264.0;
    let glyphs = ["↑", "↓", "⋯", "×"];
    let rects = [
        Rect::new(bx, row1_y + 1.0, 24.0, 24.0),
        Rect::new(bx + 24.0, row1_y + 1.0, 24.0, 24.0),
        Rect::new(bx + 48.0, row1_y + 1.0, 24.0, 24.0),
        Rect::new(bx + 72.0, row1_y + 1.0, 24.0, 24.0),
    ];
    hits.find.prev = rects[0];
    hits.find.next = rects[1];
    hits.find.more = rects[2];
    hits.find.close = rects[3];
    for (i, glyph) in glyphs.iter().enumerate() {
        p.text_center_y(
            LAYER_POPUP,
            glyph,
            rects[i].x + 6.0,
            rects[i].y + 12.0,
            if i == 3 { 12.0 } else { 14.0 },
            Weight::NORMAL,
            p.pal.icon,
            Family::SansSerif,
            None,
        );
    }

    if s.replace_open {
        let ry = top + pad + 30.0;
        let rx = left + 32.0;
        let rw = 280.0;
        hits.find.replace_field = Rect::new(rx, ry, rw, 26.0);
        p.border_rect(
            LAYER_POPUP,
            rx,
            ry,
            rw,
            26.0,
            5.0,
            1.0,
            if s.focus_field == FocusField::Replace {
                p.pal.accent
            } else {
                p.pal.hairline
            },
            p.pal.bg,
        );
        let rep = &s.replace.text;
        p.text_center_y(
            LAYER_POPUP,
            if rep.is_empty() {
                "替换"
            } else {
                rep.as_str()
            },
            rx + 8.0,
            ry + 13.0,
            12.0,
            Weight::NORMAL,
            if rep.is_empty() {
                p.pal.faint
            } else {
                p.pal.fg
            },
            Family::SansSerif,
            Some([rx + 4.0, ry, rw - 36.0, 26.0]),
        );
        let pr = Rect::new(rx + rw - 26.0, ry + 3.0, 22.0, 20.0);
        hits.find.preserve = pr;
        if s.preserve_case {
            p.rrect(LAYER_POPUP, pr.x, pr.y, pr.w, pr.h, 4.0, p.pal.accent);
        }
        p.text_center_y(
            LAYER_POPUP,
            "AB",
            pr.x + 3.0,
            pr.y + 10.0,
            11.0,
            Weight::SEMIBOLD,
            if s.preserve_case {
                white()
            } else {
                p.pal.text2
            },
            Family::SansSerif,
            None,
        );
        let r1 = Rect::new(left + 316.0, ry + 1.0, 24.0, 24.0);
        let r2 = Rect::new(left + 340.0, ry + 1.0, 24.0, 24.0);
        hits.find.replace_one = r1;
        hits.find.replace_all = r2;
        for (r, glyph) in [(r1, "⇄"), (r2, "⇉")] {
            p.text_center_y(
                LAYER_POPUP,
                glyph,
                r.x + 5.0,
                r.y + 12.0,
                14.0,
                Weight::NORMAL,
                p.pal.icon,
                Family::SansSerif,
                None,
            );
        }
    }

    if s.find_menu_open {
        let mx = left + w - 44.0 - 168.0;
        let my = top + 32.0;
        hits.find_menu_item = Rect::new(mx + 4.0, my + 4.0, 160.0, 26.0);
        p.border_rect(
            LAYER_POPUP,
            mx,
            my,
            168.0,
            34.0,
            6.0,
            1.0,
            p.pal.tile_border,
            p.pal.control,
        );
        p.text_center_y(
            LAYER_POPUP,
            if s.find_scope.is_some() { "✓" } else { "" },
            mx + 10.0,
            my + 17.0,
            11.0,
            Weight::NORMAL,
            p.pal.accent,
            Family::SansSerif,
            None,
        );
        p.text_center_y(
            LAYER_POPUP,
            "仅在选区内查找",
            mx + 28.0,
            my + 17.0,
            12.0,
            Weight::NORMAL,
            p.pal.text,
            Family::SansSerif,
            None,
        );
    }
}

fn paint_menu(p: &mut Painter<'_>, s: &State, menu: MenuId, hits: &mut UiHits) {
    let items = menu_items(s, menu);
    let mx = menu_anchor_x(menu);
    let my = TITLE_H;
    let width = 252.0f32;
    let mut total_h = 8.0f32;
    for it in &items {
        total_h += if it.sep { 9.0 } else { 26.0 };
    }
    p.rrect(
        LAYER_POPUP,
        mx - 2.0,
        my + 6.0,
        width + 4.0,
        total_h,
        10.0,
        hexa(0x000000, 0.10),
    );
    p.border_rect(
        LAYER_POPUP,
        mx,
        my,
        width,
        total_h,
        6.0,
        1.0,
        p.pal.tile_border,
        p.pal.control,
    );
    hits.menu_popup = Rect::new(mx, my, width, total_h);
    let mut y = my + 4.0;
    for (idx, it) in items.iter().enumerate() {
        if it.sep {
            p.rect(
                LAYER_POPUP,
                mx + 22.0,
                y + 4.0,
                width - 30.0,
                1.0,
                p.pal.hairline,
            );
            y += 9.0;
            continue;
        }
        let is_sub_active = it.sub.is_some() && s.sub_open == Some(idx);
        if is_sub_active {
            p.rrect(
                LAYER_POPUP,
                mx + 4.0,
                y,
                width - 8.0,
                26.0,
                4.0,
                p.pal.accent,
            );
        }
        let fg = if is_sub_active {
            white()
        } else if it.danger {
            p.pal.danger
        } else {
            p.pal.text
        };
        if it.checked {
            p.text_center_y(
                LAYER_POPUP,
                "●",
                mx + 10.0,
                y + 13.0,
                9.0,
                Weight::NORMAL,
                if is_sub_active { white() } else { p.pal.text2 },
                Family::SansSerif,
                None,
            );
        }
        p.text_center_y(
            LAYER_POPUP,
            it.label,
            mx + 30.0,
            y + 13.0,
            14.0,
            Weight::NORMAL,
            fg,
            Family::SansSerif,
            None,
        );
        if let Some(_) = it.sub {
            p.text_center_y(
                LAYER_POPUP,
                "›",
                mx + width - 22.0,
                y + 13.0,
                15.0,
                Weight::NORMAL,
                if is_sub_active { white() } else { p.pal.text3 },
                Family::SansSerif,
                None,
            );
        } else if !it.acc.is_empty() {
            let aw = p.measure(it.acc, 12.0, Weight::NORMAL, Family::SansSerif);
            p.text_center_y(
                LAYER_POPUP,
                it.acc,
                mx + width - aw - 12.0,
                y + 13.0,
                12.0,
                Weight::NORMAL,
                if is_sub_active {
                    white().with_a(0.85)
                } else {
                    p.pal.text3
                },
                Family::SansSerif,
                None,
            );
        }
        hits.menu_rows.push(MenuRowHit {
            rect: Rect::new(mx + 4.0, y, width - 8.0, 26.0),
            action: it.action.to_string(),
            sub: it.sub,
            idx,
        });
        y += 26.0;
    }

    // 子菜单
    if let Some(idx) = s.sub_open {
        if let Some(it) = items.get(idx) {
            if let Some(kind) = it.sub {
                let sub_y = my
                    + 4.0
                    + items[..idx]
                        .iter()
                        .map(|x| if x.sep { 9.0 } else { 26.0 })
                        .sum::<f32>()
                    - 4.0;
                let sx = mx + 255.0;
                let sub_items: Vec<(String, String, bool, bool)> = match kind {
                    SubKind::Recent => {
                        if s.recent.is_empty() {
                            vec![("（暂无）".into(), String::new(), false, false)]
                        } else {
                            let mut v: Vec<(String, String, bool, bool)> = s
                                .recent
                                .iter()
                                .enumerate()
                                .map(|(i, path)| {
                                    let name = path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| path.display().to_string());
                                    (name, format!("recent:{i}"), false, false)
                                })
                                .collect();
                            v.push(("清除记录".into(), "recent-clear".into(), false, true));
                            v
                        }
                    }
                    SubKind::Theme => vec![
                        (
                            "跟随系统".into(),
                            "theme-system".into(),
                            s.theme == ThemeMode::System,
                            false,
                        ),
                        (
                            "亮色".into(),
                            "theme-light".into(),
                            s.theme == ThemeMode::Light,
                            false,
                        ),
                        (
                            "暗色".into(),
                            "theme-dark".into(),
                            s.theme == ThemeMode::Dark,
                            false,
                        ),
                    ],
                };
                let has_sep = kind == SubKind::Recent && !s.recent.is_empty();
                let sub_h = 8.0 + sub_items.len() as f32 * 26.0 + if has_sep { 9.0 } else { 0.0 };
                p.rrect(
                    LAYER_POPUP,
                    sx - 2.0,
                    sub_y + 6.0,
                    188.0,
                    sub_h,
                    10.0,
                    hexa(0x000000, 0.10),
                );
                p.border_rect(
                    LAYER_POPUP,
                    sx,
                    sub_y,
                    184.0,
                    sub_h,
                    6.0,
                    1.0,
                    p.pal.tile_border,
                    p.pal.control,
                );
                hits.submenu = Rect::new(sx, sub_y, 184.0, sub_h);
                let mut sy = sub_y + 4.0;
                for (i, (label, action, checked, sep_before)) in sub_items.into_iter().enumerate() {
                    if has_sep && kind == SubKind::Recent && i == sub_items_len_recent(s) - 1 {
                        p.rect(LAYER_POPUP, sx + 22.0, sy + 4.0, 154.0, 1.0, p.pal.hairline);
                        sy += 9.0;
                    }
                    let _ = sep_before;
                    if checked {
                        p.text_center_y(
                            LAYER_POPUP,
                            "●",
                            sx + 10.0,
                            sy + 13.0,
                            9.0,
                            Weight::NORMAL,
                            p.pal.text2,
                            Family::SansSerif,
                            None,
                        );
                    }
                    p.text_center_y(
                        LAYER_POPUP,
                        &label,
                        sx + 30.0,
                        sy + 13.0,
                        14.0,
                        Weight::NORMAL,
                        p.pal.text,
                        Family::SansSerif,
                        Some([sx, sy, 184.0, 26.0]),
                    );
                    if action.is_empty() {
                        // 不可点击的占位
                        hits.submenu_rows.push(MenuRowHit {
                            rect: Rect::new(sx + 4.0, sy, 176.0, 26.0),
                            action: String::new(),
                            sub: None,
                            idx: i,
                        });
                        sy += 26.0;
                        continue;
                    }
                    hits.submenu_rows.push(MenuRowHit {
                        rect: Rect::new(sx + 4.0, sy, 176.0, 26.0),
                        action: action.clone(),
                        sub: None,
                        idx: i,
                    });
                    sy += 26.0;
                }
            }
        }
    }
}

fn sub_items_len_recent(s: &State) -> usize {
    if s.recent.is_empty() {
        1
    } else {
        s.recent.len() + 1
    }
}

fn paint_confirm(p: &mut Painter<'_>, c: &ConfirmState, g: &Geom, hits: &mut UiHits) {
    p.rect(LAYER_MODAL, 0.0, 0.0, g.w, g.h, hexa(0x000000, 0.32));
    let w = 460.0;
    let h = 184.0;
    let x = (g.w - w) * 0.5;
    let y = (g.h - h) * 0.5;
    p.rrect(
        LAYER_MODAL,
        x - 6.0,
        y + 10.0,
        w + 12.0,
        h,
        14.0,
        hexa(0x000000, 0.08),
    );
    p.border_rect(
        LAYER_MODAL,
        x,
        y,
        w,
        h,
        10.0,
        1.0,
        p.pal.tile_border,
        p.pal.control,
    );
    p.text(
        LAYER_MODAL,
        &c.title,
        x + 18.0,
        y + 16.0,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    p.text(
        LAYER_MODAL,
        &c.message,
        x + 18.0,
        y + 56.0,
        13.0,
        Weight::NORMAL,
        p.pal.text2,
        Some([x + 18.0, y + 46.0, w - 36.0, 70.0]),
    );
    let (primary, secondary, cancel) = c.buttons();
    let by = y + h - 44.0;
    let mut rx = x + w - 16.0;
    let pw = (p.measure(primary, 12.0, Weight::MEDIUM, Family::SansSerif) + 28.0).max(64.0);
    rx -= pw;
    let pr = Rect::new(rx, by, pw, 28.0);
    p.rrect(LAYER_MODAL, rx, by, pw, 28.0, 6.0, p.pal.accent);
    p.text_center_y(
        LAYER_MODAL,
        primary,
        rx + 14.0,
        by + 14.0,
        12.0,
        Weight::MEDIUM,
        white(),
        Family::SansSerif,
        None,
    );
    hits.confirm_buttons.push(("confirm-primary".into(), pr));
    if let Some(sec) = secondary {
        let sw = (p.measure(sec, 12.0, Weight::NORMAL, Family::SansSerif) + 28.0).max(64.0);
        rx -= 10.0 + sw;
        let sr = Rect::new(rx, by, sw, 28.0);
        p.border_rect(
            LAYER_MODAL,
            rx,
            by,
            sw,
            28.0,
            6.0,
            1.0,
            p.pal.hairline,
            p.pal.control,
        );
        p.text_center_y(
            LAYER_MODAL,
            sec,
            rx + 14.0,
            by + 14.0,
            12.0,
            Weight::NORMAL,
            p.pal.text,
            Family::SansSerif,
            None,
        );
        hits.confirm_buttons.push(("confirm-secondary".into(), sr));
    }
    if cancel {
        let cw = (p.measure("取消", 12.0, Weight::NORMAL, Family::SansSerif) + 28.0).max(64.0);
        rx -= 10.0 + cw;
        let cr = Rect::new(rx, by, cw, 28.0);
        p.border_rect(
            LAYER_MODAL,
            rx,
            by,
            cw,
            28.0,
            6.0,
            1.0,
            p.pal.hairline,
            p.pal.control,
        );
        p.text_center_y(
            LAYER_MODAL,
            "取消",
            rx + 14.0,
            by + 14.0,
            12.0,
            Weight::NORMAL,
            p.pal.text,
            Family::SansSerif,
            None,
        );
        hits.confirm_buttons.push(("confirm-cancel".into(), cr));
    }
}

fn paint_dialog(p: &mut Painter<'_>, s: &State, g: &Geom, kind: DialogKind, hits: &mut UiHits) {
    p.rect(LAYER_MODAL, 0.0, 0.0, g.w, g.h, hexa(0x000000, 0.32));
    let (w, h, title) = match kind {
        DialogKind::Settings => (440.0, 404.0, "偏好设置"),
        DialogKind::Shortcuts => (720.0, 500.0, "键盘快捷键"),
        DialogKind::About => (420.0, 230.0, "关于 mdview"),
    };
    let x = (g.w - w) * 0.5;
    let y = (g.h - h) * 0.5;
    hits.dialog.card = Rect::new(x, y, w, h);
    p.rrect(
        LAYER_MODAL,
        x - 6.0,
        y + 10.0,
        w + 12.0,
        h,
        14.0,
        hexa(0x000000, 0.08),
    );
    p.border_rect(
        LAYER_MODAL,
        x,
        y,
        w,
        h,
        10.0,
        1.0,
        p.pal.tile_border,
        p.pal.control,
    );
    p.text(
        LAYER_MODAL,
        title,
        x + 16.0,
        y + 16.0,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    match kind {
        DialogKind::Settings => {
            let mut ry = y + 58.0;
            p.text(
                LAYER_MODAL,
                "正文字体",
                x + 16.0,
                ry + 4.0,
                12.0,
                Weight::NORMAL,
                p.pal.text2,
                None,
            );
            p.border_rect(
                LAYER_MODAL,
                x + 102.0,
                ry,
                w - 118.0,
                26.0,
                5.0,
                1.0,
                p.pal.border,
                p.pal.control,
            );
            let font_label = match s.prefs.font {
                FontKind::Sans => "系统无衬线",
                FontKind::Serif => "衬线（宋体类）",
                FontKind::Mono => "等宽",
            };
            p.text(
                LAYER_MODAL,
                font_label,
                x + 110.0,
                ry + 5.0,
                12.0,
                Weight::NORMAL,
                p.pal.text,
                None,
            );
            ry += 44.0;
            p.text(
                LAYER_MODAL,
                "字号",
                x + 16.0,
                ry + 4.0,
                12.0,
                Weight::NORMAL,
                p.pal.text2,
                None,
            );
            let minus = Rect::new(x + 102.0, ry, 26.0, 26.0);
            let plus = Rect::new(x + w - 42.0, ry, 26.0, 26.0);
            p.border_rect(
                LAYER_MODAL,
                minus.x,
                minus.y,
                26.0,
                26.0,
                5.0,
                1.0,
                p.pal.hairline,
                p.pal.control,
            );
            p.text_center_y(
                LAYER_MODAL,
                "−",
                minus.x + 8.0,
                minus.y + 13.0,
                13.0,
                Weight::NORMAL,
                p.pal.text,
                Family::SansSerif,
                None,
            );
            p.border_rect(
                LAYER_MODAL,
                plus.x,
                plus.y,
                26.0,
                26.0,
                5.0,
                1.0,
                p.pal.hairline,
                p.pal.control,
            );
            p.text_center_y(
                LAYER_MODAL,
                "+",
                plus.x + 8.0,
                plus.y + 12.0,
                14.0,
                Weight::NORMAL,
                p.pal.text,
                Family::SansSerif,
                None,
            );
            p.rect(
                LAYER_MODAL,
                x + 138.0,
                ry + 11.0,
                w - 190.0,
                4.0,
                p.pal.border,
            );
            p.text(
                LAYER_MODAL,
                &format!("{:.0} px", s.prefs.font_size),
                x + w - 150.0,
                ry + 5.0,
                12.0,
                Weight::NORMAL,
                p.pal.text3,
                None,
            );
            hits.dialog_buttons.push((
                "font".into(),
                Rect::new(x + 102.0, ry - 44.0, w - 118.0, 26.0),
            ));
            hits.dialog_buttons.push(("size-dec".into(), minus));
            hits.dialog_buttons.push(("size-inc".into(), plus));
            ry += 44.0;
            p.text(
                LAYER_MODAL,
                "正文宽度",
                x + 16.0,
                ry + 4.0,
                12.0,
                Weight::NORMAL,
                p.pal.text2,
                None,
            );
            let minus2 = Rect::new(x + 102.0, ry, 26.0, 26.0);
            let plus2 = Rect::new(x + w - 42.0, ry, 26.0, 26.0);
            p.border_rect(
                LAYER_MODAL,
                minus2.x,
                minus2.y,
                26.0,
                26.0,
                5.0,
                1.0,
                p.pal.hairline,
                p.pal.control,
            );
            p.text_center_y(
                LAYER_MODAL,
                "−",
                minus2.x + 8.0,
                minus2.y + 13.0,
                13.0,
                Weight::NORMAL,
                p.pal.text,
                Family::SansSerif,
                None,
            );
            p.border_rect(
                LAYER_MODAL,
                plus2.x,
                plus2.y,
                26.0,
                26.0,
                5.0,
                1.0,
                p.pal.hairline,
                p.pal.control,
            );
            p.text_center_y(
                LAYER_MODAL,
                "+",
                plus2.x + 8.0,
                plus2.y + 12.0,
                14.0,
                Weight::NORMAL,
                p.pal.text,
                Family::SansSerif,
                None,
            );
            p.rect(
                LAYER_MODAL,
                x + 138.0,
                ry + 11.0,
                (w - 190.0) * ((s.prefs.width - 520.0) / 580.0).clamp(0.0, 1.0),
                4.0,
                p.pal.accent,
            );
            p.rect(
                LAYER_MODAL,
                x + 138.0,
                ry + 11.0,
                w - 190.0,
                4.0,
                p.pal.border.with_a(0.0),
            );
            p.text(
                LAYER_MODAL,
                &format!("{:.0} px", s.prefs.width),
                x + w - 150.0,
                ry + 5.0,
                12.0,
                Weight::NORMAL,
                p.pal.text3,
                None,
            );
            hits.dialog_buttons.push(("width-dec".into(), minus2));
            hits.dialog_buttons.push(("width-inc".into(), plus2));
            ry += 46.0;
            p.text(
                LAYER_MODAL,
                "自动保存",
                x + 16.0,
                ry + 4.0,
                12.0,
                Weight::NORMAL,
                p.pal.text2,
                None,
            );
            let cb = Rect::new(x + 102.0, ry, 20.0, 20.0);
            p.border_rect(
                LAYER_MODAL,
                cb.x,
                cb.y,
                20.0,
                20.0,
                4.0,
                1.0,
                p.pal.border,
                if s.prefs.autosave {
                    p.pal.accent
                } else {
                    p.pal.control
                },
            );
            if s.prefs.autosave {
                p.text_center_y(
                    LAYER_MODAL,
                    "✓",
                    cb.x + 5.0,
                    cb.y + 10.0,
                    12.0,
                    Weight::BOLD,
                    white(),
                    Family::SansSerif,
                    None,
                );
            }
            p.text(
                LAYER_MODAL,
                "每 5 秒静默写回原文件；未命名文档走崩溃备份",
                x + 132.0,
                ry + 4.0,
                11.5,
                Weight::NORMAL,
                p.pal.text3,
                None,
            );
            hits.dialog_buttons.push((
                "autosave".into(),
                Rect::new(x + 102.0, ry - 4.0, w - 118.0, 28.0),
            ));
            ry += 36.0;
            p.text(
                LAYER_MODAL,
                "Tab 宽度",
                x + 16.0,
                ry + 4.0,
                12.0,
                Weight::NORMAL,
                p.pal.text2,
                None,
            );
            let tab_minus = Rect::new(x + 102.0, ry, 26.0, 26.0);
            let tab_plus = Rect::new(x + w - 42.0, ry, 26.0, 26.0);
            p.border_rect(
                LAYER_MODAL,
                tab_minus.x,
                tab_minus.y,
                26.0,
                26.0,
                5.0,
                1.0,
                p.pal.hairline,
                p.pal.control,
            );
            p.text_center_y(
                LAYER_MODAL,
                "−",
                tab_minus.x + 8.0,
                tab_minus.y + 13.0,
                13.0,
                Weight::NORMAL,
                p.pal.text,
                Family::SansSerif,
                None,
            );
            p.border_rect(
                LAYER_MODAL,
                tab_plus.x,
                tab_plus.y,
                26.0,
                26.0,
                5.0,
                1.0,
                p.pal.hairline,
                p.pal.control,
            );
            p.text_center_y(
                LAYER_MODAL,
                "+",
                tab_plus.x + 8.0,
                tab_plus.y + 12.0,
                14.0,
                Weight::NORMAL,
                p.pal.text,
                Family::SansSerif,
                None,
            );
            p.text(
                LAYER_MODAL,
                &format!("{} 空格", s.prefs.tab_width),
                x + 140.0,
                ry + 5.0,
                12.0,
                Weight::NORMAL,
                p.pal.text,
                None,
            );
            hits.dialog_buttons.push(("tab-dec".into(), tab_minus));
            hits.dialog_buttons.push(("tab-inc".into(), tab_plus));
            ry += 40.0;
            p.text(
                LAYER_MODAL,
                "启动视图",
                x + 16.0,
                ry + 4.0,
                12.0,
                Weight::NORMAL,
                p.pal.text2,
                None,
            );
            p.border_rect(
                LAYER_MODAL,
                x + 102.0,
                ry,
                w - 118.0,
                26.0,
                5.0,
                1.0,
                p.pal.border,
                p.pal.control,
            );
            p.text(
                LAYER_MODAL,
                mode_label(s.prefs.startup_view),
                x + 110.0,
                ry + 5.0,
                12.0,
                Weight::NORMAL,
                p.pal.text,
                None,
            );
            hits.dialog_buttons.push((
                "startup-view".into(),
                Rect::new(x + 102.0, ry, w - 118.0, 26.0),
            ));
            ry += 38.0;
            p.text(
                LAYER_MODAL,
                "偏好存在本机，重启后保留。",
                x + 16.0,
                ry,
                11.5,
                Weight::NORMAL,
                p.pal.text3,
                None,
            );
            let ok = Rect::new(x + w - 80.0, y + h - 44.0, 64.0, 28.0);
            let reset = Rect::new(x + w - 152.0, y + h - 44.0, 64.0, 28.0);
            hits.dialog.ok = ok;
            hits.dialog.reset = reset;
            p.rrect(LAYER_MODAL, ok.x, ok.y, ok.w, ok.h, 6.0, p.pal.accent);
            p.text_center_y(
                LAYER_MODAL,
                "完成",
                ok.x + 16.0,
                ok.y + 14.0,
                12.0,
                Weight::MEDIUM,
                white(),
                Family::SansSerif,
                None,
            );
            p.border_rect(
                LAYER_MODAL,
                reset.x,
                reset.y,
                reset.w,
                reset.h,
                6.0,
                1.0,
                p.pal.hairline,
                p.pal.control,
            );
            p.text_center_y(
                LAYER_MODAL,
                "恢复默认",
                reset.x + 6.0,
                reset.y + 14.0,
                12.0,
                Weight::NORMAL,
                p.pal.text,
                Family::SansSerif,
                None,
            );
        }
        DialogKind::Shortcuts => {
            let groups: [(&str, &[(&str, &str)]); 4] = [
                (
                    "文件",
                    &[
                        ("Ctrl+N", "新建"),
                        ("Ctrl+Shift+N", "新建窗口"),
                        ("Ctrl+O", "打开文件…"),
                        ("Ctrl+S", "保存"),
                        ("Ctrl+Shift+S", "另存为…"),
                        ("Ctrl+W", "关闭标签页"),
                    ],
                ),
                (
                    "编辑",
                    &[
                        ("Ctrl+Z", "撤销"),
                        ("Ctrl+Y", "重做"),
                        ("Ctrl+B", "加粗"),
                        ("Ctrl+I", "斜体"),
                        ("Ctrl+E", "行内代码"),
                    ],
                ),
                (
                    "视图",
                    &[
                        ("Ctrl+1", "所见即所得"),
                        ("Ctrl+2", "阅读视图"),
                        ("Ctrl+3", "源码视图"),
                        ("Ctrl+F", "查找…"),
                        ("Ctrl+H", "替换…"),
                    ],
                ),
                (
                    "编辑区",
                    &[
                        ("Tab", "缩进"),
                        ("Shift+Tab", "反缩进"),
                        ("Esc", "关闭查找栏"),
                        ("Ctrl+Tab", "下一个标签页"),
                        ("Ctrl+/", "键盘快捷键"),
                    ],
                ),
            ];
            let mut col_x = [x + 16.0, x + w * 0.5 + 10.0];
            for (gi, (gname, items)) in groups.iter().enumerate() {
                let cx = col_x[gi % 2];
                let mut gy = y + 54.0 + (gi / 2) as f32 * 220.0;
                p.text(
                    LAYER_MODAL,
                    gname,
                    cx,
                    gy,
                    12.0,
                    Weight::SEMIBOLD,
                    p.pal.muted,
                    None,
                );
                gy += 24.0;
                for (keys, label) in items.iter() {
                    let kw = p.measure(keys, 11.0, Weight::NORMAL, Family::Monospace) + 12.0;
                    p.border_rect(
                        LAYER_MODAL,
                        cx,
                        gy,
                        kw,
                        20.0,
                        4.0,
                        1.0,
                        p.pal.border,
                        p.pal.control,
                    );
                    p.text_center_y(
                        LAYER_MODAL,
                        keys,
                        cx + 6.0,
                        gy + 10.0,
                        11.0,
                        Weight::NORMAL,
                        p.pal.text,
                        Family::Monospace,
                        None,
                    );
                    p.text_center_y(
                        LAYER_MODAL,
                        label,
                        cx + 140.0,
                        gy + 10.0,
                        13.0,
                        Weight::NORMAL,
                        p.pal.text2,
                        Family::SansSerif,
                        None,
                    );
                    gy += 28.0;
                }
            }
            let ok = Rect::new(x + w - 80.0, y + h - 44.0, 64.0, 28.0);
            hits.dialog.ok = ok;
            p.rrect(LAYER_MODAL, ok.x, ok.y, ok.w, ok.h, 6.0, p.pal.accent);
            p.text_center_y(
                LAYER_MODAL,
                "知道了",
                ok.x + 10.0,
                ok.y + 14.0,
                12.0,
                Weight::MEDIUM,
                white(),
                Family::SansSerif,
                None,
            );
            let _ = &mut col_x;
        }
        DialogKind::About => {
            p.rrect(
                LAYER_MODAL,
                x + 16.0,
                y + 54.0,
                44.0,
                44.0,
                12.0,
                p.pal.accent_soft,
            );
            p.text_center_y(
                LAYER_MODAL,
                "M↓",
                x + 25.0,
                y + 76.0,
                16.0,
                Weight::BOLD,
                p.pal.accent,
                Family::SansSerif,
                None,
            );
            p.text(
                LAYER_MODAL,
                APP_NAME,
                x + 72.0,
                y + 58.0,
                15.0,
                Weight::SEMIBOLD,
                p.pal.text,
                None,
            );
            p.text(
                LAYER_MODAL,
                "版本 0.3.0",
                x + 72.0,
                y + 80.0,
                12.0,
                Weight::NORMAL,
                p.pal.text3,
                None,
            );
            p.text(
                LAYER_MODAL,
                "一个用 Rust 写内核的 Markdown 编辑器：",
                x + 16.0,
                y + 112.0,
                12.0,
                Weight::NORMAL,
                p.pal.text2,
                None,
            );
            p.text(
                LAYER_MODAL,
                "文本、解析与排版都在 Rust 侧完成，窗口全部自绘。",
                x + 16.0,
                y + 132.0,
                12.0,
                Weight::NORMAL,
                p.pal.text2,
                None,
            );
            let ok = Rect::new(x + w - 76.0, y + h - 44.0, 60.0, 28.0);
            hits.dialog.ok = ok;
            p.rrect(LAYER_MODAL, ok.x, ok.y, ok.w, ok.h, 6.0, p.pal.accent);
            p.text_center_y(
                LAYER_MODAL,
                "关闭",
                ok.x + 16.0,
                ok.y + 14.0,
                12.0,
                Weight::MEDIUM,
                white(),
                Family::SansSerif,
                None,
            );
        }
    }
}

fn column_at(text: &str, caret: usize) -> usize {
    let caret = caret.min(text.len());
    let line_start = text[..caret].rfind('\n').map(|i| i + 1).unwrap_or(0);
    text[line_start..caret].chars().count() + 1
}

// ---- 场景与入口 ------------------------------------------------------------

fn load_fixture() -> (PathBuf, String) {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src-tauri/tests/fixtures/syntax-all.md");
    let path = std::path::absolute(&path).unwrap_or(path);
    let text = fs::read_to_string(&path)
        .map(normalize_newlines)
        .unwrap_or_else(|_| "# mdview × GPU\n\n- 示例文档\n- 未能读取 syntax-all.md\n".to_string());
    (path, text)
}

fn open_fixture(s: &mut State) {
    let (path, text) = load_fixture();
    let id = s.alloc_id();
    s.docs = vec![Doc::from_text(id, Some(path.clone()), text, Enc::Utf8)];
    s.active = 0;
    s.mode = Mode::Wysiwyg;
    s.theme = ThemeMode::Light;
    s.ws_root = None;
    s.ws_scroll = 0;
    s.ws_truncated = false;
    s.ws_inline = None;
    s.ws_search.clear();
    s.ws_search_hits.clear();
    s.ws_search_truncated = false;
    s.ws_search_pending = None;
    s.recent.clear();
    s.push_recent(&path);
    s.outline_active = 0;
    s.toast.clear();
    s.toast_until = None;
}

fn apply_scene(s: &mut State, name: &str) {
    match name {
        "empty" => {
            *s = State::new();
            s.theme = ThemeMode::Light;
        }
        "table" => open_fixture(s),
        "demo" => open_fixture(s),
        "mid" => {
            open_fixture(s);
            s.doc_mut().scroll_y = 1600.0;
        }
        "low" => {
            open_fixture(s);
            s.doc_mut().scroll_y = 3200.0;
        }
        "dark" => {
            open_fixture(s);
            s.theme = ThemeMode::Dark;
        }
        "reading" => {
            open_fixture(s);
            s.mode = Mode::Reading;
        }
        "source" => {
            open_fixture(s);
            s.mode = Mode::Source;
        }
        "menu" => {
            open_fixture(s);
            s.menu_open = Some(MenuId::File);
        }
        "submenu" => {
            open_fixture(s);
            s.menu_open = Some(MenuId::File);
            s.sub_open = Some(4);
        }
        "find" => {
            open_fixture(s);
            s.find_open = true;
            s.replace_open = true;
            s.find.text = "Markdown".into();
            s.replace.text = "MDView".into();
        }
        "settings" => {
            open_fixture(s);
            s.dialog = Some(DialogKind::Settings);
        }
        "shortcuts" => {
            open_fixture(s);
            s.dialog = Some(DialogKind::Shortcuts);
        }
        "about" => {
            open_fixture(s);
            s.dialog = Some(DialogKind::About);
        }
        "tabs" => {
            open_fixture(s);
            let id = s.alloc_id();
            let mut d = Doc::untitled(id);
            d.text = "# 草稿\n\n另一个标签页里的内容。".into();
            s.docs.push(d);
            s.active = 0;
        }
        "workspace" => {
            open_fixture(s);
            let root =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src-tauri/tests/fixtures");
            let root = std::path::absolute(&root).unwrap_or(root);
            let _ = s.open_workspace_dir(root);
        }
        _ => open_fixture(s),
    }
}

impl State {
    fn open_find(&mut self, replace: bool) {
        self.find_open = true;
        self.replace_open = replace;
        self.find_menu_open = false;
        self.focus_field = FocusField::Find;
        self.dialog = None;
        self.menu_open = None;
        self.sub_open = None;
    }
    fn close_find(&mut self) {
        self.find_open = false;
        self.replace_open = false;
        self.find_menu_open = false;
        self.find_scope = None;
        if self.focus_field != FocusField::Doc {
            self.focus_field = FocusField::Doc;
        }
    }
    fn open_path(&mut self, path: PathBuf) {
        let abs = std::path::absolute(&path).unwrap_or(path);
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| d.path.as_deref().is_some_and(|p| same_path(p, &abs)))
        {
            self.active = i;
            self.focus_field = FocusField::Doc;
            self.outline_active = 0;
            self.toast(format!(
                "已打开：{}",
                abs.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ));
            return;
        }
        match read_file(&abs) {
            Ok((text, enc, crlf)) => {
                let bytes = text.len();
                let id = self.alloc_id();
                let mut doc = Doc::from_text(id, Some(abs.clone()), text, enc);
                doc.crlf = crlf;
                log::info!(
                    "打开文件：{}（{} 字节，编码={}，CRLF={}）",
                    abs.display(),
                    bytes,
                    enc.display(),
                    crlf
                );
                if self.doc().pristine() {
                    let ai = self.active_index();
                    self.docs[ai] = doc;
                } else {
                    self.docs.push(doc);
                    self.active = self.docs.len() - 1;
                }
                self.focus_field = FocusField::Doc;
                self.outline_active = 0;
                self.push_recent(&abs);
                let inside_ws = self
                    .ws_root
                    .as_ref()
                    .is_some_and(|r| workspace::within_root(Path::new(&r.path), &abs));
                if inside_ws {
                    self.refresh_workspace();
                }
                self.toast("已打开文件");
            }
            Err(e) => {
                log::warn!("打开文件失败：{}：{e}", abs.display());
                self.toast(format!("打开文件失败：{e}"));
            }
        }
    }
    fn workspace_path(&self) -> Option<PathBuf> {
        self.ws_root.as_ref().map(|r| PathBuf::from(&r.path))
    }
    fn open_workspace_dir(&mut self, dir: PathBuf) -> Result<(), String> {
        let listing = workspace::read_dir(&dir)?;
        let ws_path = listing.path.clone();
        self.ws_root = Some(workspace::Node {
            name: listing.name,
            path: listing.path,
            dir: true,
            expanded: true,
            children: Some(workspace::from_entries(listing.entries)),
        });
        self.ws_truncated = listing.truncated;
        self.ws_scroll = 0;
        self.ws_inline = None;
        self.ws_search.clear();
        self.ws_search_hits.clear();
        self.ws_search_truncated = false;
        self.ws_search_pending = None;
        log::info!("打开工作区：{ws_path}");
        Ok(())
    }
    /// 重新读取根目录与所有已展开的子目录，保留展开状态。
    fn refresh_workspace(&mut self) {
        let Some(root_path) = self.ws_root.as_ref().map(|r| r.path.clone()) else {
            return;
        };
        let mut expanded = Vec::new();
        if let Some(root) = &self.ws_root {
            if let Some(children) = &root.children {
                workspace::collect_expanded(children, &mut expanded);
            }
        }
        let Ok(listing) = workspace::read_dir(Path::new(&root_path)) else {
            return;
        };
        let mut root = workspace::Node {
            name: listing.name,
            path: listing.path,
            dir: true,
            expanded: true,
            children: Some(workspace::from_entries(listing.entries)),
        };
        let mut truncated = listing.truncated;
        expanded.sort_by_key(|p| p.matches(['\\', '/']).count());
        for dir in expanded {
            let Ok(sub) = workspace::read_dir(Path::new(&dir)) else {
                continue;
            };
            if let Some(children) = root.children.as_mut() {
                if workspace::attach_children(children, &dir, sub.entries) {
                    if let Some(node) = workspace::find_node(children, &dir) {
                        node.expanded = true;
                    }
                }
            }
            truncated |= sub.truncated;
        }
        self.ws_root = Some(root);
        self.ws_truncated = truncated;
        let len = self.ws_row_count();
        let visible = self.ws_visible_rows().max(1);
        self.ws_scroll = self.ws_scroll.min(len.saturating_sub(visible));
        if !self.ws_search.trim().is_empty() {
            self.ws_search_pending = Some(Instant::now() - Duration::from_secs(1));
        }
    }
    fn ws_rows(&self) -> Vec<workspace::Row> {
        let mut out = Vec::new();
        if let Some(root) = &self.ws_root {
            if let Some(children) = &root.children {
                workspace::flatten(children, 0, &mut out);
            }
        }
        out
    }
    fn ws_row_count(&self) -> usize {
        if !self.ws_search.trim().is_empty() {
            self.ws_search_hits.len() + usize::from(self.ws_search_truncated)
        } else {
            self.ws_rows().len()
        }
    }
    fn ws_visible_rows(&self) -> usize {
        let g = self.geom();
        let uses_ws = self.ws_root.is_some();
        if !uses_ws {
            return 1;
        }
        let (_, rows_rect) = self.ws_layout(&g);
        ((rows_rect.h / 26.0).floor() as usize).max(1)
    }
    fn ws_layout(&self, g: &Geom) -> (f32, Rect) {
        let side_h = g.body_bottom - g.body_top;
        let files_h = (g.h * 0.44).clamp(150.0, 360.0).min(side_h * 0.6);
        let rows_rect = Rect::new(
            0.0,
            g.body_top + 62.0,
            g.sidebar_w,
            (files_h - 64.0).max(20.0),
        );
        (files_h, rows_rect)
    }
    fn run_ws_search(&mut self) {
        let Some(root) = self.ws_root.as_ref().map(|r| r.path.clone()) else {
            self.ws_search_hits.clear();
            self.ws_search_truncated = false;
            return;
        };
        let query = self.ws_search.trim().to_string();
        if query.is_empty() {
            self.ws_search_hits.clear();
            self.ws_search_truncated = false;
            return;
        }
        match workspace::search(Path::new(&root), &query, self.ws_search_case) {
            Ok(res) => {
                self.ws_search_hits = res.hits;
                self.ws_search_truncated = res.truncated;
            }
            Err(e) => {
                self.ws_search_hits.clear();
                self.ws_search_truncated = false;
                self.toast(format!("搜索失败：{e}"));
            }
        }
        self.ws_scroll = 0;
    }
    fn toggle_ws_node(&mut self, path: &str) {
        let expanded = self
            .ws_root
            .as_mut()
            .and_then(|root| root.children.as_mut())
            .and_then(|children| workspace::find_node(children, path))
            .map(|node| node.expanded)
            .unwrap_or(false);
        if expanded {
            if let Some(root) = self.ws_root.as_mut() {
                if let Some(children) = root.children.as_mut() {
                    if let Some(node) = workspace::find_node(children, path) {
                        node.expanded = false;
                    }
                }
            }
            return;
        }
        match workspace::read_dir(Path::new(path)) {
            Ok(listing) => {
                if listing.truncated {
                    self.ws_truncated = true;
                }
                if let Some(root) = self.ws_root.as_mut() {
                    if let Some(children) = root.children.as_mut() {
                        if let Some(node) = workspace::find_node(children, path) {
                            node.children = Some(workspace::from_entries(listing.entries));
                            node.expanded = true;
                        }
                    }
                }
            }
            Err(e) => self.toast(format!("读不到目录：{e}")),
        }
    }
    fn start_ws_inline(
        &mut self,
        kind: WsInlineKind,
        dir: String,
        target: Option<String>,
        _is_dir: bool,
        value: String,
    ) {
        self.ws_inline = Some(WsInline {
            kind,
            dir,
            target,
            value,
        });
    }
    fn commit_ws_inline(&mut self) {
        let Some(inline) = self.ws_inline.clone() else {
            return;
        };
        let Some(root_path) = self.ws_root.as_ref().map(|r| r.path.clone()) else {
            self.ws_inline = None;
            return;
        };
        let value = inline.value.trim().to_string();
        if value.is_empty() {
            self.ws_inline = None;
            return;
        }
        match inline.kind {
            WsInlineKind::NewFile => {
                if !workspace::within_root(Path::new(&root_path), Path::new(&inline.dir)) {
                    self.toast("只能在当前工作区内新建文件");
                    return;
                }
                match workspace::create_file(Path::new(&inline.dir), &value) {
                    Ok(entry) => {
                        log::info!("工作区新建文件：{}", entry.path);
                        self.ws_inline = None;
                        self.refresh_workspace();
                        self.open_path(PathBuf::from(&entry.path));
                        self.toast(format!("已新建：{}", entry.name));
                    }
                    Err(e) => {
                        log::warn!("工作区新建文件失败：{e}");
                        self.toast(e);
                    }
                }
            }
            WsInlineKind::NewFolder => {
                if !workspace::within_root(Path::new(&root_path), Path::new(&inline.dir)) {
                    self.toast("只能在当前工作区内新建文件夹");
                    return;
                }
                match workspace::create_folder(Path::new(&inline.dir), &value) {
                    Ok(entry) => {
                        log::info!("工作区新建文件夹：{}", entry.path);
                        self.ws_inline = None;
                        self.refresh_workspace();
                        self.toast(format!("已新建：{}", entry.name));
                    }
                    Err(e) => {
                        log::warn!("工作区新建文件夹失败：{e}");
                        self.toast(e);
                    }
                }
            }
            WsInlineKind::Rename => {
                let Some(old) = inline.target.clone() else {
                    self.ws_inline = None;
                    return;
                };
                if !workspace::inside_root(Path::new(&root_path), Path::new(&old)) {
                    self.toast("只能重命名当前工作区里的项目");
                    return;
                }
                match workspace::rename_entry(Path::new(&old), &value) {
                    Ok(entry) => {
                        log::info!("工作区重命名：{} → {}", old, entry.path);
                        self.rebind_after_rename(Path::new(&old), Path::new(&entry.path));
                        self.ws_inline = None;
                        self.refresh_workspace();
                        self.toast(format!("已重命名：{}", entry.name));
                    }
                    Err(e) => {
                        log::warn!("工作区重命名失败：{e}");
                        self.toast(e);
                    }
                }
            }
        }
    }
    fn rebind_after_rename(&mut self, old: &Path, new: &Path) {
        for doc in &mut self.docs {
            let Some(current) = doc.path.clone() else {
                continue;
            };
            if let Some(target) = workspace::rebased(old, new, &current) {
                let id = doc.id;
                doc.path = Some(target.clone());
                doc.app.path = Some(target.clone());
                doc.fingerprint = file_fingerprint(&target);
                persist::remove_backup(Some(&current), id);
            }
        }
        let mut recent = std::mem::take(&mut self.recent);
        for p in &mut recent {
            if let Some(target) = workspace::rebased(old, new, p) {
                *p = target;
            }
        }
        self.recent = recent;
    }
    fn request_delete_ws(&mut self, path: String, name: String, dir: bool) {
        let target = Path::new(&path);
        for doc in &self.docs {
            if doc.dirty() {
                if let Some(current) = doc.path.as_deref() {
                    if workspace::rebased(target, target, current).is_some() {
                        self.toast(format!(
                            "「{}」还有未保存的修改，请先保存或关闭对应标签再删除",
                            doc.name()
                        ));
                        return;
                    }
                }
            }
        }
        self.confirm = Some(ConfirmState::delete_workspace(path, name, dir));
    }
    fn open_file_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("打开 Markdown 文件")
            .add_filter("Markdown", &["md", "markdown", "txt"])
            .pick_file()
        {
            self.open_path(path);
        }
    }
    fn open_folder(&mut self, dir: PathBuf) {
        match self.open_workspace_dir(dir.clone()) {
            Ok(()) => self.toast(format!("已打开：{}", dir.display())),
            Err(e) => self.toast(e),
        }
    }
    fn open_folder_dialog(&mut self) {
        if let Some(dir) = rfd::FileDialog::new()
            .set_title("打开文件夹（作为工作区）")
            .pick_folder()
        {
            self.open_folder(dir);
        }
    }
    /// 保存指定标签页；返回 false 表示用户取消另存为或写盘失败。
    fn save_doc(&mut self, index: usize, save_as: bool) -> bool {
        if index >= self.docs.len() {
            return false;
        }
        let ws_fallback = self.workspace_path();
        let doc = &self.docs[index];
        let existing = if save_as { None } else { doc.path.clone() };
        let path = if let Some(p) = existing {
            Some(p)
        } else {
            let suggested = doc
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名.md".to_string());
            let mut dlg = rfd::FileDialog::new()
                .set_title("保存 Markdown 文件")
                .add_filter("Markdown", &["md", "markdown"])
                .set_file_name(suggested);
            if let Some(dir) = doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .or(ws_fallback.as_deref())
            {
                dlg = dlg.set_directory(dir);
            }
            dlg.save_file()
        };
        let Some(path) = path else { return false };
        let abs = std::path::absolute(&path).unwrap_or(path);
        let text = self.docs[index].text.clone();
        let enc = self.docs[index].encoding;
        let crlf = self.docs[index].crlf;
        match write_file(&abs, &text, enc, crlf) {
            Ok(()) => {
                log::info!("保存文件：{}", abs.display());
                let old_path = self.docs[index].path.clone();
                let id = self.docs[index].id;
                let doc = &mut self.docs[index];
                doc.path = Some(abs.clone());
                doc.app.path = Some(abs.clone());
                doc.mark_saved();
                persist::remove_backup(old_path.as_deref(), id);
                persist::remove_backup(Some(&abs), id);
                let p = abs.clone();
                self.push_recent(&p);
                if self.ws_root.is_some() {
                    self.refresh_workspace();
                }
                true
            }
            Err(e) => {
                log::error!("保存文件失败：{}：{e}", abs.display());
                self.toast(format!("保存失败：{e}"));
                false
            }
        }
    }
    fn save_active(&mut self, save_as: bool) {
        let i = self.active_index();
        if self.save_doc(i, save_as) {
            self.toast("已保存");
        }
    }
    /// 导出为自带样式的单文件 HTML，相对路径图片就地内联为 data URL。
    fn export_html_dialog(&mut self) {
        let (suggested, base_dir, title, text) = {
            let doc = self.doc();
            let suggested = doc
                .path
                .as_ref()
                .map(|p| {
                    p.with_extension("html")
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "未命名.html".into())
                })
                .unwrap_or_else(|| "未命名.html".into());
            let base_dir = doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .or_else(|| self.workspace_path());
            let title = doc
                .path
                .as_ref()
                .and_then(|p| p.file_stem())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名".into());
            (suggested, base_dir, title, doc.text.clone())
        };
        let mut dlg = rfd::FileDialog::new()
            .set_title("导出 HTML")
            .add_filter("HTML", &["html"])
            .set_file_name(suggested);
        if let Some(dir) = base_dir.as_deref() {
            dlg = dlg.set_directory(dir);
        }
        let Some(path) = dlg.save_file() else {
            return;
        };
        let html = render_markdown_html(&text, base_dir.as_deref(), &title);
        match fs::write(&path, html) {
            Ok(()) => {
                log::info!("导出 HTML：{}", path.display());
                self.toast(format!("已导出：{}", path.display()));
            }
            Err(e) => {
                log::error!("导出 HTML 失败：{}：{e}", path.display());
                self.toast(format!("导出失败：{e}"));
            }
        }
    }
    /// 重新加载入口：脏文档先确认，未命名文档直接提示。
    fn reload_active(&mut self) {
        let Some(_) = self.doc().path.clone() else {
            self.toast("当前文档尚未保存");
            return;
        };
        if self.doc().dirty() {
            let name = self.doc().name();
            self.confirm = Some(ConfirmState::reload(&name));
            return;
        }
        self.reload_now();
    }
    fn reload_now(&mut self) {
        let Some(path) = self.doc().path.clone() else {
            self.toast("当前文档尚未保存");
            return;
        };
        match read_file(&path) {
            Ok((text, enc, crlf)) => {
                log::info!("重新加载：{}", path.display());
                let id = self.doc().id;
                let mut doc = Doc::from_text(id, Some(path), text, enc);
                doc.crlf = crlf;
                let i = self.active_index();
                persist::remove_backup(self.docs[i].path.as_deref(), self.docs[i].id);
                self.docs[i] = doc;
                self.toast("已重新加载");
            }
            Err(e) => {
                log::warn!("重新加载失败：{}：{e}", path.display());
                self.toast(format!("重新加载失败：{e}"));
            }
        }
    }
    fn new_tab(&mut self) {
        let id = self.alloc_id();
        self.docs.push(Doc::untitled(id));
        self.active = self.docs.len() - 1;
        self.focus_field = FocusField::Doc;
        self.outline_active = 0;
        self.toast("已新建文档");
    }
    fn new_file(&mut self) {
        if self.doc().pristine() {
            self.toast("已新建文档");
        } else {
            self.new_tab();
        }
    }
    fn switch_doc(&mut self, i: usize) {
        if i < self.docs.len() {
            self.active = i;
            self.focus_field = FocusField::Doc;
            self.outline_active = 0;
        }
    }
    /// 请求关闭标签页：脏文档先弹确认，干净文档直接关闭。
    fn request_close_doc(&mut self, i: usize) {
        if i >= self.docs.len() {
            return;
        }
        if self.docs[i].dirty() {
            let name = self.docs[i].name();
            self.confirm = Some(ConfirmState::close_tab(i, &name));
            return;
        }
        self.close_doc_now(i);
    }
    fn close_doc_now(&mut self, i: usize) {
        if i >= self.docs.len() {
            return;
        }
        persist::remove_backup(self.docs[i].path.as_deref(), self.docs[i].id);
        if self.docs.len() == 1 {
            let id = self.alloc_id();
            self.docs[0] = Doc::untitled(id);
            self.active = 0;
        } else {
            self.docs.remove(i);
            if self.active >= self.docs.len() {
                self.active = self.docs.len() - 1;
            } else if i < self.active {
                self.active -= 1;
            }
        }
        self.outline_active = 0;
    }
    fn enter_key(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.insert_text("\n");
            return;
        }
        doc.send(Message::Newline);
        doc.clamp();
    }
    fn hard_break_key(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.insert_text("\n");
            return;
        }
        doc.send(Message::HardBreak);
        doc.clamp();
    }
    fn backspace_key(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.delete_backward();
        } else {
            doc.send(Message::Backspace);
            doc.clamp();
        }
    }
    fn delete_key(&mut self) {
        let doc = self.doc_mut();
        if doc.source_active {
            doc.delete_forward();
        } else {
            doc.send(Message::DeleteForward);
            doc.clamp();
        }
    }
    fn tab_key(&mut self, shift: bool) {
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
    fn table_op(&mut self, action: &str) {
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
    fn toggle_inline(&mut self, kind: edit::MarkerKind) {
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
    fn visual_line_edge(&self, end: bool) -> Option<usize> {
        let lay = self.layout.as_ref()?;
        let doc = self.doc();
        lay.visual_line_edge(doc.focus, end)
    }
    fn insert_link(&mut self) {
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
    fn insert_at_selection(&mut self, snippet: &str) {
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
    /// 插入图片：选中的图片复制到文档同级 `assets/` 再写相对路径；重名自动改名，未保存的文档退回绝对路径。
    fn insert_image_dialog(&mut self) {
        let Some(src) = rfd::FileDialog::new()
            .set_title("插入图片")
            .add_filter("图片", &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"])
            .pick_file()
        else {
            return;
        };
        let doc_path = self.doc().path.clone();
        let alt = src
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "图片".into());
        let target = if let Some(dir) = doc_path.as_deref().and_then(|p| p.parent()) {
            let assets = dir.join("assets");
            if let Err(e) = fs::create_dir_all(&assets) {
                log::error!("创建 assets 目录失败：{}：{e}", assets.display());
                self.toast(format!("创建 assets 目录失败：{e}"));
                return;
            }
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image.png".into());
            let mut candidate = assets.join(&name);
            if candidate.exists() {
                let stem = Path::new(&name)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "图".into());
                let ext = Path::new(&name)
                    .extension()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let mut k = 1usize;
                loop {
                    let fname = if ext.is_empty() {
                        format!("{stem}-{k}")
                    } else {
                        format!("{stem}-{k}.{ext}")
                    };
                    candidate = assets.join(fname);
                    if !candidate.exists() {
                        break;
                    }
                    k += 1;
                }
            }
            if let Err(e) = fs::copy(&src, &candidate) {
                log::error!(
                    "复制图片失败：{} → {}：{e}",
                    src.display(),
                    candidate.display()
                );
                self.toast(format!("复制图片失败：{e}"));
                return;
            }
            log::info!("插入图片：{} → {}", src.display(), candidate.display());
            candidate
                .strip_prefix(dir)
                .unwrap_or(&candidate)
                .to_string_lossy()
                .replace('\\', "/")
        } else {
            log::info!("插入图片（文档未保存，绝对路径）：{}", src.display());
            self.toast("文档尚未保存，插入的是绝对路径");
            src.to_string_lossy().replace('\\', "/")
        };
        let doc = self.doc_mut();
        if doc.source_active {
            let range = doc.selection();
            let snippet = format!("![{alt}]({target})");
            let pos = doc.source_edit(range, &snippet);
            doc.anchor = pos;
            doc.focus = pos;
            doc.clamp();
        } else {
            doc.send(Message::InsertImage {
                src: target,
                alt: Some(alt),
            });
            doc.clamp();
        }
        self.scroll_to_caret = true;
    }
    /// 插入块级元素：交给 app 的 InsertBlock（空段落直接占用，否则另起一块）。
    fn insert_block_kind(&mut self, kind: InsertKind) {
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
    fn clipboard_copy(&mut self, cut: bool) {
        let doc = self.doc_mut();
        let range = doc.selection();
        if range.is_empty() {
            return;
        }
        if doc.source_active {
            let text = doc.text[range.clone()].to_string();
            if let Ok(mut cb) = arboard::Clipboard::new() {
                let _ = cb.set_text(text);
            }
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
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(text);
                }
            }
        }
        doc.clamp();
    }
    fn clipboard_paste(&mut self) {
        let Ok(mut cb) = arboard::Clipboard::new() else {
            self.toast("系统剪贴板不可用");
            return;
        };
        if let Ok(text) = cb.get_text() {
            let clean = text.replace("\r\n", "\n").replace('\r', "\n");
            self.insert_at_selection(&clean);
        }
    }
    fn jump_match(&mut self, forward: bool) {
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
    fn scroll_to_source(&mut self, src: usize) {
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
    fn replace_one(&mut self) {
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
        let mut replacement = self.replace.text.clone();
        // 正则模式下支持 $1 / ${name} 捕获组展开；普通查找按字面量替换
        if self.regex_mode {
            if let Ok(re) = self.build_find_regex() {
                if let Some(caps) = re.captures_at(&self.doc().text, range.start) {
                    if caps.get(0).map(|m| m.range()) == Some(range.clone()) {
                        let mut expanded = String::new();
                        caps.expand(&replacement, &mut expanded);
                        replacement = expanded;
                    }
                }
            }
        }
        let matched = self.doc().text[range.clone()].to_string();
        let final_text = if self.preserve_case {
            preserve_case(&replacement, &matched)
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
    fn replace_all(&mut self) {
        let re = match self.build_find_regex() {
            Ok(r) => r,
            Err(()) => {
                self.toast("无效正则");
                return;
            }
        };
        let src = self.doc().text.clone();
        let scope = self.find_scope.clone();
        let preserve = self.preserve_case;
        let template = self.replace.text.clone();
        let regex_mode = self.regex_mode;
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        let mut last = 0usize;
        for caps in re.captures_iter(&src) {
            let Some(m) = caps.get(0) else { continue };
            let range = m.start()..m.end();
            if range.start == range.end || range.start < last {
                continue;
            }
            if let Some(sc) = &scope {
                if range.start < sc.start || range.end > sc.end {
                    continue;
                }
            }
            let matched = &src[range.clone()];
            let replacement = if regex_mode {
                let mut expanded = String::new();
                caps.expand(&template, &mut expanded);
                expanded
            } else {
                template.clone()
            };
            let final_text = if preserve {
                preserve_case(&replacement, matched)
            } else {
                replacement
            };
            last = range.end;
            edits.push((range, final_text));
        }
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
    fn toggle_find_scope(&mut self) {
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
    fn max_scroll(&self) -> f32 {
        let g = self.geom();
        let view_h = (g.body_bottom - g.body_top).max(1.0);
        let total = self.layout.as_ref().map(|l| l.total_height).unwrap_or(0.0);
        (total - view_h + 120.0).max(0.0)
    }
    fn scroll_by(&mut self, dy: f32) {
        let max = self.max_scroll();
        let d = self.doc_mut();
        d.scroll_y = (d.scroll_y + dy).clamp(0.0, max);
        self.sync_outline();
    }
    /// 按真实标题坐标同步当前大纲项（基准线在正文顶部下方 80px，不用滚动百分比）。
    fn sync_outline(&mut self) {
        let Some(lay) = &self.layout else {
            return;
        };
        if lay.outline.is_empty() {
            self.outline_active = 0;
            return;
        }
        let baseline = self.doc().scroll_y + 80.0;
        let mut active = 0usize;
        for (i, h) in lay.outline.iter().enumerate() {
            if h.y <= baseline {
                active = i;
            } else {
                break;
            }
        }
        self.outline_active = active;
    }
}

fn preserve_case(replacement: &str, matched: &str) -> String {
    let has_alpha = matched.chars().any(|c| c.is_alphabetic());
    if !has_alpha {
        return replacement.to_string();
    }
    let letters: Vec<char> = matched.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.iter().all(|c| c.is_uppercase()) {
        return replacement.to_uppercase();
    }
    if letters.iter().all(|c| c.is_lowercase()) {
        return replacement.to_lowercase();
    }
    let mut chars = replacement.chars();
    match chars.next() {
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(&chars.as_str().to_lowercase());
            out
        }
        None => String::new(),
    }
}

fn hit_doc(state: &State, p: (f32, f32)) -> Option<usize> {
    let g = state.geom();
    let lay = state.layout.as_ref()?;
    let doc = state.doc();
    let origin_y = g.doc_top - doc.scroll_y;
    let mut best: Option<(f32, usize)> = None;
    for (bi, block) in lay.blocks.iter().enumerate() {
        let sy = origin_y + block.y;
        let dist = if p.1 < sy {
            sy - p.1
        } else if p.1 > sy + block.height {
            p.1 - (sy + block.height)
        } else {
            0.0
        };
        if best.map_or(true, |(d, _)| dist < d) {
            best = Some((dist, bi));
        }
    }
    let bi = best?.1;
    let block = lay.blocks.get(bi)?;
    let mut best_t: Option<(f32, usize)> = None;
    for ti in block.texts.clone() {
        let Some(t) = lay.texts.get(ti) else { continue };
        let sx = g.doc_x + t.x;
        let sy = origin_y + t.y;
        let dx = if p.0 < sx {
            sx - p.0
        } else if p.0 > sx + t.width {
            p.0 - (sx + t.width)
        } else {
            0.0
        };
        let dy = if p.1 < sy {
            sy - p.1
        } else if p.1 > sy + t.height {
            p.1 - (sy + t.height)
        } else {
            0.0
        };
        let d = dx + dy;
        if best_t.map_or(true, |(bd, _)| d < bd) {
            best_t = Some((d, ti));
        }
    }
    let Some((_, ti)) = best_t else {
        return Some(block.start.min(doc.text.len()));
    };
    let t = lay.texts.get(ti)?;
    let buf = lay.buffers.get(t.buf)?;
    let local_x = p.0 - (g.doc_x + t.x);
    let local_y = p.1 - (origin_y + t.y);
    let disp = hit_buffer_disp(buf, t, local_x, local_y);
    let src = map_disp_to_src(&t.map, disp).unwrap_or(block.start);
    Some(clamp_char_boundary(&doc.text, src.min(doc.text.len())))
}

fn word_range(text: &str, pos: usize) -> (usize, usize) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut a = pos.min(text.len());
    while a > 0 {
        let prev = prev_char_boundary(text, a);
        let c = text[prev..a].chars().next().unwrap_or(' ');
        if is_word(c) {
            a = prev;
        } else {
            break;
        }
    }
    let mut b = pos.min(text.len());
    while b < text.len() {
        let n = next_char_boundary(text, b);
        let c = text[b..n].chars().next().unwrap_or(' ');
        if is_word(c) {
            b = n;
        } else {
            break;
        }
    }
    if a == b {
        (pos.min(text.len()), pos.min(text.len()))
    } else {
        (a, b)
    }
}

fn ensure_caret_visible(state: &mut State) {
    let g = state.geom();
    let Some(cr) = state
        .layout
        .as_ref()
        .and_then(|l| l.caret_rect(state.doc().focus))
    else {
        return;
    };
    let view_top = g.body_top + 12.0;
    let view_bottom = g.body_bottom - 12.0;
    let caret_top = g.doc_top + cr[1] - state.doc().scroll_y;
    let caret_bottom = caret_top + cr[3];
    let mut delta = 0.0;
    if caret_top < view_top {
        delta = caret_top - view_top;
    } else if caret_bottom > view_bottom {
        delta = caret_bottom - view_bottom;
    }
    if delta != 0.0 {
        let max = state.max_scroll();
        let d = state.doc_mut();
        d.scroll_y = (d.scroll_y + delta).clamp(0.0, max);
        state.sync_outline();
    }
}

// ---- 交互事件 --------------------------------------------------------------

struct WindowApp {
    state: State,
    window: Option<Arc<Window>>,
    gpu: Option<WindowGpu>,
    modifiers: ModifiersState,
    cursor: (f32, f32),
    cursor_physical: (f64, f64),
    /// 本窗口应当关闭（由根 ApplicationHandler 移除窗口；最后一个关闭时退出进程）。
    should_exit: bool,
    /// 首个窗口：负责把窗口几何写入配置，其余窗口只写共享偏好。
    is_primary: bool,
    last_title_click: Option<Instant>,
    scene_cache: Option<Scene>,
    needs_repaint: bool,
    desired_x: Option<f32>,
    last_watch: Instant,
    last_periodic: Instant,
    last_config_sync: Instant,
    saved_cfg: persist::StoredConfig,
    saved_recent: Vec<PathBuf>,
    saved_window: CachedWindowState,
}

impl WindowApp {
    /// 初始化单个窗口的状态机。`show_recovery` 只在首个窗口为真，
    /// 避免新开窗口时重复弹「恢复未保存副本」。
    fn new(proxy: EventLoopProxy<AppEvent>, is_primary: bool, show_recovery: bool) -> Self {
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
            needs_repaint: true,
            desired_x: None,
            last_watch: now,
            last_periodic: now,
            last_config_sync: now,
            saved_cfg,
            saved_recent,
            saved_window,
        }
    }

    /// 创建系统窗口与 GPU 表面。`spawn` 为新窗口的级联位置与尺寸（逻辑像素）。
    fn create(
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
            .with_decorations(false);
        if let Some((x, y)) = app.state.window_pos {
            attrs = attrs.with_position(LogicalPosition::new(x, y));
        }
        // 无边框窗口在支持的平台启用系统窗口阴影：
        // Windows 用 DWM 的 undecorated shadow，macOS 用 NSWindow.hasShadow。
        // 其余平台（X11 / Wayland）由窗口管理器 / 合成器决定是否给阴影。
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_undecorated_shadow(true);
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs = attrs.with_has_shadow(true);
        }
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        window.set_ime_allowed(true);
        let scale = window.scale_factor() as f32;
        if let Some(theme) = window.theme() {
            app.state.system_dark = theme == winit::window::Theme::Dark;
        }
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
        app.window = Some(window);
        app.needs_repaint = true;
        app.request_redraw();
        app
    }

    /// 把本窗口相对上次快照改过的共享偏好字段覆盖到最新磁盘配置上。
    fn merge_save_config(&self, local: &persist::StoredConfig) {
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
    fn window_state_snapshot(&self) -> CachedWindowState {
        CachedWindowState {
            width: self.state.window_size.0,
            height: self.state.window_size.1,
            x: self.state.window_pos.map(|p| p.0),
            y: self.state.window_pos.map(|p| p.1),
            maximized: self.state.window_maximized,
        }
    }

    /// 只由主窗口写几何缓存；几何没变就不落盘。
    fn sync_window_state(&mut self) {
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
    fn sync_persisted(&mut self) {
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
    fn save_persisted(&mut self) {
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
    fn open_new_window(&mut self, initial_file: Option<PathBuf>) {
        self.save_persisted();
        if let Some(proxy) = &self.state.event_proxy {
            let _ = proxy.send_event(AppEvent::NewWindow { initial_file });
        }
    }

    /// 周期巡检：外部修改（400ms）、配置落盘（1s）、自动保存与崩溃备份（5s）。
    fn tick(&mut self) {
        let now = Instant::now();
        if self.state.expire_toast(now) {
            self.invalidate();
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
    fn drag_autoscroll(&mut self) -> bool {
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

    fn request_redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// 状态变化：标记需要重新排版 / 重画场景
    fn invalidate(&mut self) {
        self.needs_repaint = true;
        self.request_redraw();
    }

    fn redraw(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if self.state.expire_toast(Instant::now()) {
            self.needs_repaint = true;
        }
        let rebuilt = if self.needs_repaint || self.scene_cache.is_none() {
            let Some(gpu) = self.gpu.as_mut() else { return };
            let fs = &mut gpu.gpu.font_system;
            self.state.rebuild_layout(fs);
            if self.state.scroll_to_caret {
                ensure_caret_visible(&mut self.state);
                self.state.scroll_to_caret = false;
            }
            let (scene, hits) = paint_scene(&self.state, fs);
            self.state.hits = hits;
            self.scene_cache = Some(scene);
            self.needs_repaint = false;
            true
        } else {
            false
        };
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
        window.set_title(&title);
        self.update_ime_cursor(&window);
    }

    fn update_ime_cursor(&self, window: &Window) {
        let g = self.state.geom();
        let rect = self
            .state
            .layout
            .as_ref()
            .and_then(|l| l.caret_rect(self.state.doc().focus))
            .map(|cr| {
                (
                    g.doc_x + cr[0],
                    g.doc_top + cr[1] - self.state.doc().scroll_y,
                    cr[2].max(2.0),
                    cr[3].max(12.0),
                )
            })
            .unwrap_or((g.doc_x, g.doc_top, 2.0, 16.0));
        window.set_ime_cursor_area(
            LogicalPosition::new(rect.0, rect.1),
            LogicalSize::new(rect.2, rect.3),
        );
    }

    fn update_cursor_icon(&self, window: &Window) {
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
        if let Some(ic) = icon {
            window.set_cursor(ic);
            return;
        }
        if y >= g.body_top && y <= g.body_bottom && x >= g.sidebar_w {
            if self.state.mode == Mode::Reading {
                window.set_cursor(CursorIcon::Default);
            } else {
                window.set_cursor(CursorIcon::Text);
            }
        } else {
            window.set_cursor(CursorIcon::Default);
        }
    }

    fn resize_edge(&self) -> Option<ResizeDirection> {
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

    fn dialog_button(&mut self, name: &str) {
        match name {
            "font" => {
                self.state.prefs.font = match self.state.prefs.font {
                    FontKind::Sans => FontKind::Serif,
                    FontKind::Serif => FontKind::Mono,
                    FontKind::Mono => FontKind::Sans,
                };
            }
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
            "startup-view" => {
                self.state.prefs.startup_view = match self.state.prefs.startup_view {
                    Mode::Wysiwyg => Mode::Reading,
                    Mode::Reading => Mode::Source,
                    Mode::Source => Mode::Wysiwyg,
                }
            }
            "autosave" => self.state.prefs.autosave = !self.state.prefs.autosave,
            _ => {}
        }
    }

    /// 关闭窗口入口：有未保存改动先确认，否则直接退出。
    fn request_close(&mut self) {
        let dirty = self.state.docs.iter().filter(|d| d.dirty()).count();
        if dirty == 0 {
            self.should_exit = true;
            return;
        }
        self.state.confirm = Some(ConfirmState::close_window(dirty));
        self.invalidate();
    }

    /// 确认框按钮处理。
    fn handle_confirm(&mut self, action: &str) {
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
    fn save_dirty_all(&mut self) -> bool {
        for i in 0..self.state.docs.len() {
            if self.state.docs[i].dirty() && !self.state.save_doc(i, false) {
                return false;
            }
        }
        true
    }

    fn run_action(&mut self, action: &str) {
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
            "settings" => self.state.dialog = Some(DialogKind::Settings),
            "shortcuts" => self.state.dialog = Some(DialogKind::Shortcuts),
            "about" => self.state.dialog = Some(DialogKind::About),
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

    fn handle_find_click(&mut self, p: (f32, f32)) -> bool {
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
        }
        true
    }

    fn handle_mouse_press(&mut self, window: &Arc<Window>, p: (f32, f32)) {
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
            for (name, r) in &hits.dialog_buttons {
                if r.hit(p) {
                    self.dialog_button(name);
                    return;
                }
            }
            if hits.dialog.ok.hit(p) {
                self.state.dialog = None;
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
                        self.state.menu_open = None;
                        self.state.sub_open = None;
                        self.run_action(&a);
                    }
                    return;
                }
            }
            for r in &hits.menu_rows {
                if r.rect.hit(p) {
                    if let Some(_) = r.sub {
                        let idx = r.idx;
                        self.state.sub_open = if self.state.sub_open == Some(idx) {
                            None
                        } else {
                            Some(idx)
                        };
                    } else if !r.action.is_empty() {
                        let a = r.action.clone();
                        self.state.menu_open = None;
                        self.state.sub_open = None;
                        self.run_action(&a);
                    }
                    return;
                }
            }
            let on_menu_button = hits.menu_buttons.iter().any(|(_, r)| r.hit(p));
            if !hits.menu_popup.hit(p) && !hits.submenu.hit(p) && !on_menu_button {
                self.state.menu_open = None;
                self.state.sub_open = None;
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
                    self.state.menu_open = None;
                } else {
                    self.state.menu_open = Some(menu);
                }
                self.state.sub_open = None;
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
                            self.state.ws_search.clear();
                            self.state.ws_search_hits.clear();
                            self.state.ws_search_truncated = false;
                            self.state.ws_search_pending = None;
                            self.state.ws_scroll = 0;
                            self.state.focus_field = FocusField::Doc;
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
                    self.state.focus_field = FocusField::Doc;
                    match action.as_str() {
                        "new-file" | "new-folder" => {
                            let expanded = self
                                .state
                                .ws_rows()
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
                            self.state.start_ws_inline(
                                kind,
                                path.clone(),
                                None,
                                true,
                                String::new(),
                            );
                        }
                        "rename" => {
                            let name = Path::new(path)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            self.state.start_ws_inline(
                                WsInlineKind::Rename,
                                path.clone(),
                                Some(path.clone()),
                                *is_dir,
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
                                .unwrap_or_else(|| path.clone());
                            self.state.request_delete_ws(path.clone(), name, *is_dir);
                        }
                        _ => {}
                    }
                    self.invalidate();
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

    fn handle_key(&mut self, ev: &KeyEvent) {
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

    fn move_caret_horizontal(&mut self, dir: isize, extend: bool) {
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

    fn move_caret_vertical(&mut self, dir: isize, extend: bool) {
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

    fn caret_to_line_edge(&mut self, end: bool, extend: bool) {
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

    fn handle_ime(&mut self, ime: Ime) {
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

    fn handle_wheel(&mut self, delta: MouseScrollDelta, p: (f32, f32)) {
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
            if self.state.ws_root.is_some() {
                let query = self.state.ws_search.trim().to_string();
                let n = if query.is_empty() {
                    self.state.ws_rows().len()
                } else {
                    self.state.ws_search_hits.len()
                };
                if n > 0 {
                    let visible = self.state.ws_visible_rows().max(1);
                    let max = n.saturating_sub(visible) as isize;
                    let dir = if step < 0.0 {
                        1
                    } else if step > 0.0 {
                        -1
                    } else {
                        0
                    };
                    let cur = self.state.ws_scroll as isize;
                    self.state.ws_scroll = (cur + dir).clamp(0, max) as usize;
                }
            }
        }
    }
}

impl WindowApp {
    fn handle_window_event(&mut self, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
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
                if self.state.mouse_selecting && self.state.mode != Mode::Reading {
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
                if button != MouseButton::Left {
                    return;
                }
                match state {
                    ElementState::Pressed => {
                        let p = self.cursor;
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

/// 进程主应用：持有所有独立窗口，并把系统事件分发到对应窗口。
struct App {
    windows: HashMap<WindowId, WindowApp>,
    order: Vec<WindowId>,
    active: Option<WindowId>,
    primary_window: Option<WindowId>,
    proxy: EventLoopProxy<AppEvent>,
    initial_file: Option<PathBuf>,
    started: bool,
    config_dir: PathBuf,
    spawn_count: u32,
    /// 持有单实例文件锁直到进程退出（drop 时释放）。
    _single: Option<plugins::single_instance::Primary>,
}

impl App {
    fn new(
        proxy: EventLoopProxy<AppEvent>,
        initial_file: Option<PathBuf>,
        primary: plugins::single_instance::Primary,
        config_dir: PathBuf,
    ) -> Self {
        Self {
            windows: HashMap::new(),
            order: Vec::new(),
            active: None,
            primary_window: None,
            proxy,
            initial_file,
            started: false,
            config_dir,
            spawn_count: 0,
            _single: Some(primary),
        }
    }

    /// 计算新窗口的级联位置与尺寸（相对当前活动窗口右下偏移 28px）。
    fn cascade_spawn(&mut self) -> Option<(f32, f32, f32, f32)> {
        let id = self
            .active
            .filter(|id| self.windows.contains_key(id))
            .or_else(|| self.order.last().copied())?;
        let app = self.windows.get(&id)?;
        let w = app.state.window_size.0.max(760.0);
        let h = app.state.window_size.1.max(480.0);
        let (x, y) = app
            .state
            .window_pos
            .or_else(|| {
                app.window.as_ref().and_then(|window| {
                    let scale = window.scale_factor() as f32;
                    window
                        .outer_position()
                        .ok()
                        .map(|p| (p.x as f32 / scale, p.y as f32 / scale))
                })
            })
            .unwrap_or((80.0, 80.0));
        let step = 28.0 * ((self.spawn_count % 8) as f32 + 1.0);
        self.spawn_count = self.spawn_count.wrapping_add(1);
        Some((x + step, y + step, w, h))
    }

    fn spawn_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        initial_file: Option<PathBuf>,
        is_primary: bool,
    ) {
        let spawn = if is_primary {
            None
        } else {
            self.cascade_spawn()
        };
        log::info!(
            "创建窗口：主窗口={} 文件={:?} 位置尺寸={:?}",
            is_primary,
            initial_file.as_deref().map(|p| p.display().to_string()),
            spawn
        );
        let app = WindowApp::create(
            event_loop,
            initial_file,
            self.proxy.clone(),
            is_primary,
            is_primary,
            spawn,
        );
        let Some(id) = app.window.as_ref().map(|w| w.id()) else {
            log::error!("创建窗口失败：未拿到 WindowId");
            return;
        };
        log::info!(
            "窗口已创建：id={id:?} 当前窗口数={}",
            self.windows.len() + 1
        );
        self.order.push(id);
        self.windows.insert(id, app);
        self.active = Some(id);
        if is_primary {
            self.primary_window = Some(id);
        }
        if let Some(app) = self.windows.get(&id) {
            if let Some(window) = &app.window {
                window.focus_window();
            }
        }
    }

    fn focus_active(&self) {
        let id = self
            .active
            .filter(|id| self.windows.contains_key(id))
            .or_else(|| self.order.last().copied());
        if let Some(id) = id {
            if let Some(app) = self.windows.get(&id) {
                if let Some(window) = &app.window {
                    window.set_minimized(false);
                    window.focus_window();
                }
            }
        }
    }

    /// 移除已请求关闭的窗口；最后一个窗口关闭时退出事件循环。
    fn reap_closed(&mut self, event_loop: &ActiveEventLoop) {
        let closed: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, app)| app.should_exit)
            .map(|(id, _)| *id)
            .collect();
        for id in closed {
            if let Some(mut app) = self.windows.remove(&id) {
                app.save_persisted();
            }
            log::info!("关闭窗口：id={id:?} 剩余窗口数={}", self.windows.len());
            self.order.retain(|x| *x != id);
            if self.active == Some(id) {
                self.active = self.order.last().copied();
            }
            if self.primary_window == Some(id) {
                let next = self.order.first().copied();
                self.primary_window = next;
                if let Some(next_id) = next {
                    if let Some(app) = self.windows.get_mut(&next_id) {
                        app.is_primary = true;
                        // 以磁盘里上一任主窗口的几何作为基线，让本窗口下一拍
                        // 把自己的真实位置 / 尺寸 / 最大化状态写进缓存。
                        app.saved_window = window_state::load(&persist::config_dir());
                    }
                }
            }
        }
        if self.windows.is_empty() {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.started {
            return;
        }
        self.started = true;
        let file = self.initial_file.take();
        self.spawn_window(event_loop, file, true);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::ToastExpired { window, token } => {
                if let Some(app) = self.windows.get_mut(&window) {
                    if token == app.state.toast_gen && !app.state.toast.is_empty() {
                        app.state.toast.clear();
                        app.state.toast_until = None;
                        app.invalidate();
                    }
                }
            }
            AppEvent::NewWindow { initial_file } => {
                self.spawn_window(event_loop, initial_file, false);
            }
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if let WindowEvent::Focused(true) = &event {
            self.active = Some(window_id);
        }
        let Some(app) = self.windows.get_mut(&window_id) else {
            return;
        };
        app.handle_window_event(event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        for request in plugins::single_instance::take_requests(&self.config_dir) {
            match request {
                Some(path) => {
                    log::info!("第二实例请求打开：{}", path.display());
                    self.spawn_window(event_loop, Some(path), false);
                }
                None => {
                    log::info!("第二实例请求聚焦现有窗口");
                    self.focus_active();
                }
            }
        }
        let mut wait = Duration::from_millis(250);
        for app in self.windows.values_mut() {
            app.tick();
            let scrolling = app.drag_autoscroll();
            if app.should_exit {
                continue;
            }
            let mut window_wait = if scrolling {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(250)
            };
            // 有 Toast 在显示时把下一次唤醒卡到截止时间，保证 3 秒准时收起
            if let Some(until) = app.state.toast_until {
                let rem = until.saturating_duration_since(Instant::now());
                if rem < window_wait {
                    window_wait = rem;
                }
            }
            if window_wait < wait {
                wait = window_wait;
            }
        }
        self.reap_closed(event_loop);
        if self.windows.is_empty() {
            return;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + wait));
    }
}

fn run_application(initial_file: Option<PathBuf>) -> Result<(), String> {
    let config_dir = persist::config_dir();
    let primary = match plugins::single_instance::acquire(&config_dir).map_err(|e| e.to_string())? {
        Some(primary) => primary,
        None => {
            // 已有实例在运行：把绝对路径发给它，后启动的进程直接退出。
            // 路径必须按本进程的工作目录转绝对，否则主进程会按自己的 cwd 解析。
            let abs = initial_file.map(|p| std::path::absolute(&p).unwrap_or(p));
            log::info!("检测到已有实例，转发请求：文件={:?}", abs);
            plugins::single_instance::send_request(&config_dir, abs.as_deref())
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
    };
    log::info!("单实例锁已获取，准备进入事件循环");
    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let mut app = App::new(proxy, initial_file, primary, config_dir);
    event_loop.run_app(&mut app).map_err(|e| e.to_string())
}

fn parse_size(s: &str) -> Option<(f32, f32)> {
    let (a, b) = s.split_once('x').or_else(|| s.split_once('X'))?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn run_snapshot(
    scene_name: &str,
    size: (f32, f32),
    scale: f32,
    out: &str,
    file: Option<PathBuf>,
) -> Result<(), String> {
    let mut gpu = create_headless_gpu();
    let mut state = State::new();
    match file {
        Some(path) => state.open_path(path),
        None => apply_scene(&mut state, scene_name),
    }
    state.window_size = size;
    state.scale = scale;
    state.rebuild_layout(&mut gpu.font_system);
    if scene_name == "table" {
        if let Some(y) = state.layout.as_ref().and_then(|l| {
            l.outline
                .iter()
                .find(|h| h.title.contains("表格"))
                .map(|h| h.y)
        }) {
            state.doc_mut().scroll_y = (y - 80.0).max(0.0);
        }
    }
    if scene_name == "code" {
        if let Some(y) = state.layout.as_ref().and_then(|l| {
            l.outline
                .iter()
                .find(|h| h.title.contains("围栏代码块"))
                .map(|h| h.y)
        }) {
            state.doc_mut().scroll_y = (y - 80.0).max(0.0);
        }
    }
    let (scene, hits) = paint_scene(&state, &mut gpu.font_system);
    state.hits = hits;
    let pixels = render_offscreen(&mut gpu, &scene);
    let w = (size.0 * scale).round().max(1.0) as u32;
    let h = (size.1 * scale).round().max(1.0) as u32;
    save_png(out, &pixels, w, h)?;
    Ok(())
}

fn run_selftest() -> Result<(), String> {
    match current_log_dir() {
        Some(dir) => {
            if !dir.join("mdview.log").is_file() || !dir.join("error.log").is_file() {
                return Err(format!("日志文件缺失：{}", dir.display()).into());
            }
            log::info!("自检：日志落盘目录 {}", dir.display());
        }
        None => return Err("日志目录初始化失败".into()),
    }
    let mut gpu = create_headless_gpu();
    let mut s = State::new();
    apply_scene(&mut s, "demo");
    s.window_size = (1200.0, 820.0);
    s.scale = 1.0;
    s.rebuild_layout(&mut gpu.font_system);
    let g = s.geom();
    let layout = s.layout.as_ref().ok_or("no layout")?;
    // 1) 命中测试任意块：选第 3 个标题块
    let target_bi = layout
        .blocks
        .iter()
        .position(|b| matches!(b.kind, BlockKind::Heading(_)) && b.start > 100)
        .ok_or("no target block")?;
    let target = &layout.blocks[target_bi];
    let t = layout.texts.get(target.texts.start).ok_or("no text item")?;
    let px = g.doc_x + t.x + 24.0;
    let py = g.doc_top + target.y - s.doc().scroll_y + 10.0;
    let hit = hit_doc(&s, (px, py)).ok_or("hit_doc none")?;
    if hit < target.start || hit > target.end {
        return Err(format!(
            "hit source {hit} not in block {}..{}",
            target.start, target.end
        ));
    }
    // 1b) 字符级折叠：隐藏标记不进入显示文本，但停靠点表里保留标记内的停靠点
    {
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.docs[0] = Doc::from_text(1, None, "前 **粗体** 后".into(), Enc::Utf8);
        st.rebuild_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().ok_or("fold layout none")?;
        let mut shown = String::new();
        for t in &lay.texts {
            if let Some(buf) = lay.buffers.get(t.buf) {
                for run in buf.layout_runs() {
                    shown.push_str(run.text);
                }
            }
        }
        if shown.contains('*') || !shown.contains("粗体") {
            return Err(format!("folded view wrong: {shown:?}").into());
        }
        let l0 = st.docs[0]
            .app
            .layout
            .layout(markdown::BlockId(0))
            .ok_or("block layout none")?;
        let stops = l0.stops();
        let same_visual = stops
            .windows(2)
            .any(|w| w[0].visual == w[1].visual && w[0].byte != w[1].byte);
        if !same_visual {
            return Err("hidden marker stops missing".into());
        }
        // 回车按内核语义：列表续写标记
        let mut st2 = State::new();
        st2.docs[0] = Doc::from_text(1, None, "- 甲".into(), Enc::Utf8);
        st2.docs[0].select_bytes(5, 5);
        st2.enter_key();
        if st2.docs[0].text != "- 甲\n- " {
            return Err(format!("kernel list newline failed: {:?}", st2.docs[0].text).into());
        }
    }
    // 2) 点击后光标吸附到停靠点，并能求出 caret 像素位置
    s.mode = Mode::Wysiwyg;
    s.doc_mut().select_bytes(hit, hit);
    s.rebuild_layout(&mut gpu.font_system);
    if s.doc().focus != hit {
        return Err(format!("click snap failed: hit={hit} focus={}", s.doc().focus).into());
    }
    if s.layout.as_ref().and_then(|l| l.caret_rect(hit)).is_none() {
        return Err("caret rect missing".into());
    }
    // 3) 编辑 / 撤销
    let before = s.doc().text.clone();
    s.doc_mut().insert_text("XYZ");
    if s.doc().text.len() != before.len() + 3 {
        return Err("insert failed".into());
    }
    s.doc_mut().undo();
    if s.doc().text != before {
        return Err("undo failed".into());
    }
    // 4) 查找替换
    s.find.text = "Markdown".into();
    let ranges = s.find_ranges_on(&s.doc().text).map_err(|_| "regex")?;
    if ranges.is_empty() {
        return Err("find failed".into());
    }
    s.replace.text = "MD".into();
    s.replace_all();
    if s.doc().text.contains("Markdown") {
        return Err("replace_all failed".into());
    }
    // 5) 源码模式布局
    s.set_mode(Mode::Source);
    s.rebuild_layout(&mut gpu.font_system);
    if s.layout.as_ref().map(|l| l.blocks.len()).unwrap_or(0) != 1 {
        return Err("source layout should have 1 block".into());
    }

    // 6) 持久化、自动保存、崩溃备份、外部修改、未保存确认
    let tmp = std::env::temp_dir().join(format!("mdview-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    persist::set_config_dir(Some(tmp.join("cfg")));
    let cfg = persist::StoredConfig {
        theme: "dark".into(),
        font: "serif".into(),
        font_size: 16.0,
        width: 860.0,
        autosave: true,
        tab_width: 4,
        startup_view: "reading".into(),
        workspace: Some("C:\\work\\docs".into()),
    };
    persist::save_config(&cfg).map_err(|e| e.to_string())?;
    if persist::load_config() != cfg {
        return Err("config roundtrip failed".into());
    }
    persist::save_recent(&[PathBuf::from("C:\\a\\1.md"), PathBuf::from("C:\\b\\2.md")])
        .map_err(|e| e.to_string())?;
    if persist::load_recent().len() != 2 {
        return Err("recent roundtrip failed".into());
    }
    // 崩溃备份往返
    let bf = persist::write_backup(
        Some(Path::new("C:\\a\\1.md")),
        "gb18030",
        "# 标题\n\n正文",
        7,
    )
    .map_err(|e| e.to_string())?;
    let backs = persist::list_backups();
    if backs.len() != 1
        || backs[0].text != "# 标题\n\n正文"
        || backs[0].enc != "gb18030"
        || backs[0].path.as_deref() != Some(Path::new("C:\\a\\1.md"))
    {
        return Err("backup roundtrip failed".into());
    }
    persist::remove_backup_file(&bf);
    if !persist::list_backups().is_empty() {
        return Err("backup remove failed".into());
    }
    // 外部修改检测：变了只提示一次，不自动重载
    let doc_path = tmp.join("ext.md");
    std::fs::write(&doc_path, "hello").map_err(|e| e.to_string())?;
    let mut st = State::new();
    let id = st.alloc_id();
    st.docs[0] = Doc::from_text(id, Some(doc_path.clone()), "hello".into(), Enc::Utf8);
    if st.check_external() {
        return Err("external false positive".into());
    }
    std::fs::write(&doc_path, "hello world").map_err(|e| e.to_string())?;
    if !st.check_external() || !st.docs[0].external_changed {
        return Err("external change not detected".into());
    }
    if st.check_external() {
        return Err("external change should notify only once".into());
    }
    // 自动保存：脏文档写回原文件后不再脏
    let auto_path = tmp.join("auto.md");
    std::fs::write(&auto_path, "old").map_err(|e| e.to_string())?;
    let mut st = State::new();
    let id = st.alloc_id();
    let mut d = Doc::from_text(id, Some(auto_path.clone()), "old".into(), Enc::Utf8);
    let len = d.app.document.len_chars();
    d.send(Message::Edit {
        span: 0..len,
        insert: "new".into(),
    });
    st.docs[0] = d;
    st.prefs.autosave = true;
    st.auto_save_and_backup();
    if st.docs[0].dirty()
        || std::fs::read_to_string(&auto_path).map_err(|e| e.to_string())? != "new"
    {
        return Err("autosave failed".into());
    }
    // 未命名脏文档进入崩溃备份，并能恢复成脏文档
    let mut st = State::new();
    st.docs[0].insert_text("未保存草稿");
    st.auto_save_and_backup();
    if !persist::list_backups()
        .iter()
        .any(|b| b.text == "未保存草稿" && b.path.is_none())
    {
        return Err("untitled backup missing".into());
    }
    st.docs = vec![Doc::untitled(99)];
    st.active = 0;
    st.pending_recovery = persist::list_backups();
    st.apply_recovery();
    if st.docs.len() != 1
        || st.docs[0].text != "未保存草稿"
        || !st.docs[0].dirty()
        || !persist::list_backups().is_empty()
    {
        return Err("recovery failed".into());
    }
    // 脏标签关闭先弹确认；确认放弃后真正关闭
    let mut st = State::new();
    st.docs[0].insert_text("dirty");
    st.request_close_doc(0);
    if st.confirm.is_none() {
        return Err("dirty tab close should ask".into());
    }
    st.close_doc_now(0);
    if st.docs.len() != 1 || !st.docs[0].pristine() {
        return Err("close dirty tab failed".into());
    }
    // 重新加载脏文档先确认，确认后以磁盘内容替换
    let rel_path = tmp.join("reload.md");
    std::fs::write(&rel_path, "disk").map_err(|e| e.to_string())?;
    let mut st = State::new();
    let id = st.alloc_id();
    let mut d = Doc::from_text(id, Some(rel_path.clone()), "disk".into(), Enc::Utf8);
    let len = d.app.document.len_chars();
    d.send(Message::Edit {
        span: 0..len,
        insert: "edited".into(),
    });
    st.docs[0] = d;
    st.reload_active();
    if st.confirm.is_none() {
        return Err("reload dirty should ask".into());
    }
    st.reload_now();
    if st.docs[0].text != "disk" || st.docs[0].dirty() {
        return Err("reload failed".into());
    }
    // CRLF 文档打开转 LF、写回仍保留 CRLF
    let crlf_path = tmp.join("crlf.md");
    std::fs::write(&crlf_path, "# 标题\r\n\r\n正文\r\n").map_err(|e| e.to_string())?;
    let (t, enc, crlf) = read_file(&crlf_path).map_err(|e| e.to_string())?;
    if !crlf || t.contains('\r') {
        return Err("crlf read failed".into());
    }
    write_file(&crlf_path, "甲\n乙\n", enc, crlf).map_err(|e| e.to_string())?;
    let raw = std::fs::read_to_string(&crlf_path).map_err(|e| e.to_string())?;
    if raw != "甲\r\n乙\r\n" {
        return Err("crlf write failed".into());
    }
    // 导出 HTML：Markdown 转 HTML + 相对路径图片内联成 data URL
    std::fs::write(tmp.join("pic.png"), [0x89u8, 0x50, 0x4e, 0x47]).map_err(|e| e.to_string())?;
    let html = render_markdown_html("# 标题\n\n**粗体**\n\n![图](pic.png)\n", Some(&tmp), "测试");
    if !html.contains("<h1>标题</h1>")
        || !html.contains("<strong>粗体</strong>")
        || !html.contains("data:image/png;base64,")
    {
        return Err("export html failed".into());
    }
    // 7) 编辑语义：智能回车 / 整对删标记 / 段末接段 / Tab 缩进 / 行内格式 toggle
    {
        let (t, c) = edit::enter_edit("- 甲", 5);
        if t != "- 甲\n- " || c != t.len() {
            return Err("list enter failed".into());
        }
        let (t, _) = edit::enter_edit("1. 甲", 6);
        if !t.starts_with("1. 甲\n2. ") {
            return Err("ordered list enter failed".into());
        }
        let (t, c) = edit::enter_edit("- 甲\n- ", 8);
        if t != "- 甲\n" || c != 6 {
            return Err("empty list exit failed".into());
        }
        let (t, _) = edit::enter_edit("> 引", 5);
        if !t.starts_with("> 引\n> ") {
            return Err("quote enter failed".into());
        }
        let (t, c) = edit::enter_edit("> ", 2);
        if !t.is_empty() || c != 0 {
            return Err("empty quote exit failed".into());
        }
        let (t, c) = edit::enter_edit("甲", 3);
        if t != "甲\n\n" || c != 5 {
            return Err("paragraph enter failed".into());
        }
        let tbl = "| a | b |\n| --- | --- |\n| 1 | 2 |";
        let (t, _) = edit::enter_edit(tbl, 3);
        if !t.contains("| --- | --- |\n|  |  |\n| 1 | 2 |") {
            return Err("table enter failed".into());
        }
        // 整对删标记
        let (t, c) = edit::smart_backspace("**粗体**", 2).ok_or("backspace marker none")?;
        if t != "粗体" || c != 0 {
            return Err("backspace strong failed".into());
        }
        let (t, c) = edit::smart_backspace("**粗体**", 1).ok_or("backspace open none")?;
        if t != "粗体" || c != 0 {
            return Err("backspace open marker failed".into());
        }
        let (t, c) = edit::smart_backspace("**粗体**", 9).ok_or("backspace close none")?;
        if t != "粗体" || c != 6 {
            return Err("backspace close marker failed".into());
        }
        let (t, c) = edit::smart_backspace("**粗**", 5).ok_or("backspace collapse none")?;
        if !t.is_empty() || c != 0 {
            return Err("backspace collapse failed".into());
        }
        if edit::smart_backspace("abc", 2).is_some() {
            return Err("plain backspace should be default".into());
        }
        // Delete 落在标记里 + 段末接段
        let (t, c) = edit::smart_delete_forward("**x**", 0).ok_or("delete marker none")?;
        if t != "x" || c != 0 {
            return Err("delete marker failed".into());
        }
        let (t, c) = edit::smart_delete_forward("甲\n\n乙", 3).ok_or("merge none")?;
        if t != "甲乙" || c != 3 {
            return Err("merge paragraph failed".into());
        }
        if edit::smart_delete_forward("甲\n\n```\nx\n```", 3).is_some() {
            return Err("merge into code should be rejected".into());
        }
        // 行级缩进 / 反缩进
        let (t, s, e) = edit::indent_lines("- 甲\n- 乙\n", 0, 11, false, 2);
        if t != "  - 甲\n  - 乙\n" || s != 2 || e != 15 {
            return Err("indent selection failed".into());
        }
        let (t, s, e) = edit::indent_lines("  - 甲\n  - 乙\n", 2, 15, true, 2);
        if t != "- 甲\n- 乙\n" || s != 0 || e != 11 {
            return Err("unindent selection failed".into());
        }
        let (t, _, _) = edit::indent_lines("| a |\n| b |", 0, 11, false, 2);
        if t != "| a |\n| b |" {
            return Err("table indent should be skipped".into());
        }
        // 偏好里的 Tab 宽度作用于普通段落插入
        let mut st = State::new();
        st.prefs.tab_width = 4;
        st.docs[0] = Doc::from_text(1, None, "ab".into(), Enc::Utf8);
        st.docs[0].select_bytes(2, 2);
        st.tab_key(false);
        if st.docs[0].text != "ab    " || st.docs[0].focus != 6 {
            return Err(format!(
                "tab width pref failed: text={:?} focus={}",
                st.docs[0].text, st.docs[0].focus
            )
            .into());
        }
        // 停靠点表：粗体块里左右移动按停靠点跨过隐藏标记
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, "x **粗体** y".into(), Enc::Utf8);
        st.docs[0].select_bytes(0, 0);
        let before = st.docs[0].focus;
        for _ in 0..3 {
            st.docs[0].send(Message::MoveCaret {
                delta: 1,
                extend: false,
            });
        }
        if st.docs[0].focus <= before {
            return Err("stop-table move failed".into());
        }
        // 标记扫描与包裹判定
        let spans = edit::marker_spans("**粗** 与 *斜* 和 `代码` 及 ~~删~~");
        let kinds: Vec<_> = spans.iter().map(|s| s.kind).collect();
        if kinds
            != vec![
                edit::MarkerKind::Strong,
                edit::MarkerKind::Em,
                edit::MarkerKind::Code,
                edit::MarkerKind::Strike,
            ]
        {
            return Err("marker scan failed".into());
        }
        if !edit::is_wrapped("**", "**", "**", "**") || edit::is_wrapped("**", "**", "*", "*") {
            return Err("wrap detection failed".into());
        }
        // 行内格式（走停靠点内核）：包选區 / 一次撤销 / 嵌套样式拒绝 / 无选区占位
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, "*斜*".into(), Enc::Utf8);
        st.docs[0].select_bytes(2, 2);
        st.toggle_inline(edit::MarkerKind::Strong);
        if st.docs[0].text != "*斜*" {
            return Err("inline should reject nested style".into());
        }
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, "abc".into(), Enc::Utf8);
        st.docs[0].select_bytes(0, 3);
        st.toggle_inline(edit::MarkerKind::Strong);
        if st.docs[0].text != "**abc**" {
            return Err(format!("wrap selection inline failed: {}", st.docs[0].text).into());
        }
        st.docs[0].undo();
        if st.docs[0].text != "abc" {
            return Err("inline undo failed".into());
        }
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, String::new(), Enc::Utf8);
        st.toggle_inline(edit::MarkerKind::Em);
        if !st.docs[0].text.starts_with('*') || !st.docs[0].has_selection() {
            return Err(format!("placeholder inline failed: {}", st.docs[0].text).into());
        }
        // 链接识别：点击链接文字命中 URL，图片返回 is_image
        let ht = "看 [示例](https://example.com/a) 与 ![图](pic.png)";
        let link_pos = ht.find("示例").unwrap() + 1;
        match doc::link_at(ht, link_pos) {
            Some(l) if l.url == "https://example.com/a" && !l.is_image => {}
            _ => return Err("link_at link failed".into()),
        }
        let img_pos = ht.find("图").unwrap();
        match doc::link_at(ht, img_pos) {
            Some(l) if l.url == "pic.png" && l.is_image => {}
            _ => return Err("link_at image failed".into()),
        }
        if !open_url("javascript:alert(1)") {
            // 白名单以外必须拒绝；返回 false 即拒绝
        } else {
            return Err("non-whitelisted url should be rejected".into());
        }
        // 正则替换支持 $1 捕获组
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, "foo bar foo".into(), Enc::Utf8);
        st.find.text = r"(f\w+)".into();
        st.regex_mode = true;
        st.replace.text = "[$1]".into();
        st.replace_all();
        if st.docs[0].text != "[foo] bar [foo]" {
            return Err(format!("regex capture replace failed: {}", st.docs[0].text).into());
        }
        // Toast：3 秒后自动收起
        {
            let mut st = State::new();
            st.toast("提示");
            let remaining = st
                .toast_until
                .map(|t| t.saturating_duration_since(Instant::now()))
                .unwrap_or_default();
            if remaining > Duration::from_secs(3) || remaining < Duration::from_millis(2500) {
                return Err("toast duration should be about 3s".into());
            }
            if st.expire_toast(Instant::now() + Duration::from_millis(2900)) || st.toast.is_empty()
            {
                return Err("toast expired too early".into());
            }
            if !st.expire_toast(Instant::now() + Duration::from_millis(3100))
                || !st.toast.is_empty()
            {
                return Err("toast did not expire after 3s".into());
            }
        }
        // 表格：单元格上下文 / Tab 跨格 / 增删行列 / 按列排序
        let tbl = "| 名 | 数 |\n| --- | ---: |\n| b | 10 |\n| a | 2 |";
        let ctx = edit::table_ctx(tbl, tbl.find('b').unwrap()).ok_or("table ctx none")?;
        if ctx.row_line != 2 || ctx.col != 0 || ctx.cols != 2 {
            return Err(format!(
                "table ctx failed: row={} col={} cols={}",
                ctx.row_line, ctx.col, ctx.cols
            )
            .into());
        }
        let (s, e) =
            edit::table_tab(tbl, tbl.find('名').unwrap() + 1, false).ok_or("table tab none")?;
        if &tbl[s..e] != "数" {
            return Err(format!("table tab failed: {:?}", &tbl[s..e]).into());
        }
        let (sorted, _) =
            edit::table_sort(tbl, tbl.find("10").unwrap(), true).ok_or("table sort none")?;
        if sorted != "| 名 | 数 |\n| --- | ---: |\n| a | 2 |\n| b | 10 |" {
            return Err(format!("table sort failed: {sorted}").into());
        }
        let (added, _) =
            edit::table_insert_row(tbl, tbl.find('a').unwrap()).ok_or("table add row none")?;
        if added.lines().count() != 5 || !added.contains("|  |  |") {
            return Err("table insert row failed".into());
        }
        if edit::table_delete_row(tbl, tbl.find('名').unwrap()).is_some() {
            return Err("table delete header row should be rejected".into());
        }
        let (deleted, _) =
            edit::table_delete_col(tbl, tbl.find('名').unwrap()).ok_or("table del col none")?;
        if deleted != "| 数 |\n| ---: |\n| 10 |\n| 2 |" {
            return Err(format!("table delete col failed: {deleted}").into());
        }
        let (added_col, _) =
            edit::table_insert_col(tbl, tbl.find('名').unwrap()).ok_or("table add col none")?;
        if !added_col
            .lines()
            .nth(1)
            .unwrap_or("")
            .contains("| --- | --- | ---: |")
        {
            return Err(format!("table insert col failed: {added_col}").into());
        }
        // 代码块着色：token 来自 markdown，未知语言无 token
        let mut st = State::new();
        st.docs[0] = Doc::from_text(
            1,
            None,
            "```rust\nfn main() { let x = \"s\"; // c\n 1 }\n```".into(),
            Enc::Utf8,
        );
        let toks: Vec<_> = st.docs[0]
            .app
            .parsed
            .blocks
            .iter()
            .flat_map(|b| b.tokens.iter())
            .collect();
        if toks.len() < 4 {
            return Err("code highlight failed".into());
        }
        let mut st2 = State::new();
        st2.docs[0] = Doc::from_text(
            1,
            None,
            "```unknown-lang\nplain text\n```".into(),
            Enc::Utf8,
        );
        if st2.docs[0]
            .app
            .parsed
            .blocks
            .iter()
            .any(|b| !b.tokens.is_empty())
        {
            return Err("unknown lang should not highlight".into());
        }
        // 独立成段的图片：布局占位 + GPU 纹理绘制（离屏渲染后采样像素应为红色）
        let img_path = tmp.join("red.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([255, 0, 0, 255]))
            .save(&img_path)
            .map_err(|e| e.to_string())?;
        let mut s_img = State::new();
        s_img.window_size = (800.0, 600.0);
        let id = s_img.alloc_id();
        let d = Doc::from_text(
            id,
            Some(tmp.join("imgdoc.md")),
            "# 图片\n\n![红图](red.png)\n".into(),
            Enc::Utf8,
        );
        s_img.docs[0] = d;
        s_img.rebuild_layout(&mut gpu.font_system);
        let (placed, images_len) = match s_img.layout.as_ref() {
            Some(l) => (l.images.first().cloned(), l.images.len()),
            None => (None, 0),
        };
        let placed = placed.ok_or("image layout none")?;
        if images_len != 1 {
            return Err(format!("image layout count {images_len}").into());
        }
        if (placed.w - 8.0).abs() > 0.01 || (placed.h - 4.0).abs() > 0.01 {
            return Err(format!("image size {}x{}", placed.w, placed.h).into());
        }
        let (scene, _hits) = paint_scene(&s_img, &mut gpu.font_system);
        if scene.layers[LAYER_BASE].images.len() != 1 {
            return Err("scene image missing".into());
        }
        let px = render_offscreen(&mut gpu, &scene);
        let g2 = s_img.geom();
        let sx = (g2.doc_x + placed.x + 3.0).round() as usize;
        let sy = (g2.doc_top - s_img.doc().scroll_y + placed.y + 2.0).round() as usize;
        let w_px = (s_img.window_size.0 * s_img.scale).round() as usize;
        let idx = (sy * w_px + sx) * 4;
        if idx + 3 >= px.len() || px[idx] < 200 || px[idx + 1] > 60 || px[idx + 2] > 60 {
            return Err(format!("image pixel color wrong: {:?}", px.get(idx..idx + 4)).into());
        }
        // 只有一段图片的文档：图片块仍是图片（不因光标在块内而展开成源码）
        let mut s_only = State::new();
        s_only.window_size = (800.0, 600.0);
        let only_id = s_only.alloc_id();
        s_only.docs[0] = Doc::from_text(
            only_id,
            Some(tmp.join("imgonly.md")),
            "![红图](red.png)".into(),
            Enc::Utf8,
        );
        s_only.rebuild_layout(&mut gpu.font_system);
        if s_only.layout.as_ref().map(|l| l.images.len()).unwrap_or(0) != 1 {
            return Err("image-only block should still render".into());
        }
        // 图片块按原子删除；在图片块里打字不会写进隐藏源码
        let (next, c) =
            edit::delete_image_block("![红图](red.png)", 2).ok_or("delete image none")?;
        if !next.is_empty() || c != 0 {
            return Err("delete image block failed".into());
        }
        // 图片原子在停靠点表里是一个不可进入的停靠点
        let img_atom = Doc::from_text(
            1,
            Some(tmp.join("imgonly.md")),
            "![红图](red.png)".into(),
            Enc::Utf8,
        );
        if img_atom.app.layout.stops() < 2 {
            return Err("image atom stops missing".into());
        }
        // 视觉行首尾（软换行的长段落里 Home/End 不再跳到整段两端）
        let mut s2 = State::new();
        s2.window_size = (800.0, 600.0);
        s2.prefs.width = 380.0;
        s2.docs[0] = Doc::from_text(1, None, "甲".repeat(120), Enc::Utf8);
        s2.docs[0].select_bytes(120, 120);
        s2.rebuild_layout(&mut gpu.font_system);
        match (s2.visual_line_edge(false), s2.visual_line_edge(true)) {
            (Some(ls), Some(le)) => {
                if !(ls > 0 && ls < 120 && le >= 120 && le < s2.docs[0].text.len()) {
                    return Err(format!("visual line edge failed: {ls}..{le}").into());
                }
            }
            _ => return Err("visual line edge missing".into()),
        }
    }
    // 8) 工作区管理：目录树懒加载、新建 / 重命名 / 删除、全文搜索与改绑
    {
        let ws_dir = tmp.join("ws");
        std::fs::create_dir_all(ws_dir.join("sub")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(ws_dir.join("node_modules")).map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("a.md"), "# A\n\nneedle one\n").map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("b.txt"), "second needle line\n").map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("sub/c.md"), "deep needle\n").map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join(".hidden.md"), "needle hidden\n").map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("node_modules/x.md"), "needle node_modules\n")
            .map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("pic.png"), [1u8, 2, 3]).map_err(|e| e.to_string())?;
        let listing = workspace::read_dir(&ws_dir)?;
        let names: Vec<(String, bool)> = listing
            .entries
            .iter()
            .map(|e| (e.name.clone(), e.dir))
            .collect();
        if names
            != vec![
                ("sub".to_string(), true),
                ("a.md".to_string(), false),
                ("b.txt".to_string(), false),
            ]
        {
            return Err(format!("workspace listing wrong: {names:?}").into());
        }
        let sub_path = listing.entries[0].path.clone();
        let mut nodes = workspace::from_entries(listing.entries.clone());
        let sub_listing = workspace::read_dir(Path::new(&sub_path))?;
        if !workspace::attach_children(&mut nodes, &sub_path, sub_listing.entries) {
            return Err("attach children failed".into());
        }
        if let Some(node) = workspace::find_node(&mut nodes, &sub_path) {
            node.expanded = true;
        }
        let mut rows = Vec::new();
        workspace::flatten(&nodes, 0, &mut rows);
        if rows.len() != 4 || rows[1].name != "c.md" || rows[1].depth != 1 {
            return Err(format!("workspace flatten wrong: len={}", rows.len()).into());
        }
        let created = workspace::create_file(&ws_dir, "new")?;
        if created.name != "new.md" {
            return Err(format!("create_file name wrong: {}", created.name).into());
        }
        if workspace::create_file(&ws_dir, "new.md").is_ok() {
            return Err("duplicate create should fail".into());
        }
        let folder = workspace::create_folder(&ws_dir, "notes")?;
        let renamed = workspace::rename_entry(Path::new(&created.path), "renamed")?;
        if renamed.name != "renamed.md" {
            return Err(format!("rename wrong: {}", renamed.name).into());
        }
        let rebased = workspace::rebased(
            Path::new(&created.path),
            Path::new(&renamed.path),
            Path::new(&created.path),
        )
        .ok_or("rebase none")?;
        if rebased != PathBuf::from(&renamed.path) {
            return Err("rebase target wrong".into());
        }
        workspace::delete_entry(Path::new(&renamed.path))?;
        workspace::delete_entry(Path::new(&folder.path))?;
        let res = workspace::search(&ws_dir, "NEEDLE", false)?;
        if res.hits.len() != 3 || !res.hits.iter().any(|h| h.name == "a.md" && h.line == 3) {
            return Err(format!("workspace search wrong: {} hits", res.hits.len()).into());
        }
        if !workspace::search(&ws_dir, "NEEDLE", true)?.hits.is_empty() {
            return Err("case-sensitive search should miss".into());
        }
        // 状态层：新建并打开、重命名改绑、搜索
        let mut st = State::new();
        st.open_workspace_dir(ws_dir.clone())?;
        let ws_root_str = ws_dir.to_string_lossy().into_owned();
        st.start_ws_inline(
            WsInlineKind::NewFile,
            ws_root_str,
            None,
            false,
            "via_ui".into(),
        );
        st.commit_ws_inline();
        let old_path = ws_dir.join("via_ui.md");
        if !old_path.is_file() {
            return Err("inline new file failed".into());
        }
        st.docs[0].path = Some(old_path.clone());
        st.docs[0].app.path = Some(old_path.clone());
        let ren = workspace::rename_entry(&old_path, "renamed_ui")?;
        st.rebind_after_rename(&old_path, Path::new(&ren.path));
        if !st
            .doc()
            .path
            .as_ref()
            .is_some_and(|p| p.ends_with("renamed_ui.md"))
        {
            return Err("rename rebind failed".into());
        }
        st.ws_search = "needle".into();
        st.run_ws_search();
        if st.ws_search_hits.len() != 3 {
            return Err(format!("state search hits {}", st.ws_search_hits.len()).into());
        }
    }
    // 9) 多窗口与单实例：文档 id 跨窗口唯一、窗口几何持久化、文件锁与请求队列
    {
        let a = State::new();
        let b = State::new();
        if a.docs[0].id == b.docs[0].id {
            return Err("doc ids must be unique across windows".into());
        }
        let wdir = tmp.join("window-state");
        let cached = CachedWindowState {
            width: 1000.0,
            height: 700.0,
            x: Some(120.0),
            y: Some(80.0),
            maximized: true,
        };
        window_state::save(&wdir, &cached).map_err(|e| e.to_string())?;
        if window_state::load(&wdir) != cached {
            return Err("window state cache roundtrip failed".into());
        }
        let clamped = CachedWindowState {
            width: 10.0,
            height: 10.0,
            x: Some(f32::NAN),
            y: Some(50.0),
            maximized: false,
        };
        window_state::save(&wdir, &clamped).map_err(|e| e.to_string())?;
        let loaded = window_state::load(&wdir);
        if loaded.width != window_state::MIN_WIDTH
            || loaded.height != window_state::MIN_HEIGHT
            || loaded.x.is_some()
            || loaded.y.is_some()
        {
            return Err(format!("window state cache clamp wrong: {loaded:?}").into());
        }
        if window_state::load(&tmp.join("no-such-window-state")) != CachedWindowState::default() {
            return Err("window state cache default wrong".into());
        }
        let inst_dir = tmp.join("instance");
        let primary = plugins::single_instance::acquire(&inst_dir)
            .map_err(|e| e.to_string())?
            .ok_or("first instance should acquire lock")?;
        if plugins::single_instance::acquire(&inst_dir)
            .map_err(|e| e.to_string())?
            .is_some()
        {
            return Err("second instance should be blocked by lock".into());
        }
        let fpath = tmp.join("second.md");
        plugins::single_instance::send_request(&inst_dir, Some(&fpath))
            .map_err(|e| e.to_string())?;
        plugins::single_instance::send_request(&inst_dir, None).map_err(|e| e.to_string())?;
        let reqs = plugins::single_instance::take_requests(&inst_dir);
        if reqs.len() != 2
            || !reqs.iter().any(|r| r.as_deref() == Some(fpath.as_path()))
            || !reqs.iter().any(|r| r.is_none())
        {
            return Err(format!("single instance requests wrong: {reqs:?}").into());
        }
        drop(primary);
        let primary2 = plugins::single_instance::acquire(&inst_dir)
            .map_err(|e| e.to_string())?
            .ok_or("lock should be reacquirable after drop")?;
        drop(primary2);
        let req_dir = inst_dir.join("instance-requests");
        std::fs::create_dir_all(&req_dir).map_err(|e| e.to_string())?;
        std::fs::write(req_dir.join("stale.req"), "stale").map_err(|e| e.to_string())?;
        let primary3 = plugins::single_instance::acquire(&inst_dir)
            .map_err(|e| e.to_string())?
            .ok_or("third acquire failed")?;
        if !plugins::single_instance::take_requests(&inst_dir).is_empty() {
            return Err("stale requests should be cleared on acquire".into());
        }
        drop(primary3);
    }
    persist::set_config_dir(None);
    let _ = std::fs::remove_dir_all(&tmp);

    println!(
        "selftest ok: hit={hit} block={target_bi} find={} ",
        ranges.len()
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut snap: Option<String> = None;
    let mut selftest = false;
    let mut scene = "empty".to_string();
    let mut size = (1200.0f32, 820.0f32);
    let mut scale = 1.0f32;
    let mut file: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--snap" => {
                if i + 1 < args.len() {
                    snap = Some(args[i + 1].clone());
                    i += 1;
                }
            }
            "--selftest" => selftest = true,
            "--scene" => {
                if i + 1 < args.len() {
                    scene = args[i + 1].clone();
                    i += 1;
                }
            }
            "--size" => {
                if i + 1 < args.len() {
                    if let Some(s) = parse_size(&args[i + 1]) {
                        size = s;
                    }
                    i += 1;
                }
            }
            "--scale" => {
                if i + 1 < args.len() {
                    if let Ok(v) = args[i + 1].parse::<f32>() {
                        scale = v;
                    }
                    i += 1;
                }
            }
            arg if !arg.starts_with("--") => {
                let p = PathBuf::from(arg);
                if p.is_file() {
                    file = Some(p);
                }
            }
            _ => {}
        }
        i += 1;
    }
    let log_dir = init_logging();
    log::info!(
        "启动 mdview-gpu v{} 日志目录={}{}",
        env!("CARGO_PKG_VERSION"),
        log_dir
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|| "<不可用>".into()),
        if selftest {
            "（自检模式）"
        } else if snap.is_some() {
            "（截图模式）"
        } else {
            ""
        }
    );
    if selftest {
        log::info!("自检开始");
        if let Err(e) = run_selftest() {
            log::error!("自检失败：{e}");
            eprintln!("selftest failed: {e}");
            std::process::exit(1);
        }
        log::info!("自检通过");
        return;
    }
    if let Some(out) = snap {
        log::info!("无头截图：scene={scene} size={size:?} out={out}");
        if let Err(e) = run_snapshot(&scene, size, scale, &out, file.clone()) {
            log::error!("无头截图失败：{e}");
            eprintln!("snapshot failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = run_application(file) {
        log::error!("窗口启动失败：{e}");
        eprintln!("window failed: {e}");
        std::process::exit(1);
    }
}
