use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use crate::doc::FontKind;
use app::{AppState, Effect, FileStore, Message, ViewMode};
use support::TextEncoding;
use support::text::{clamp_char_boundary, next_char_boundary, prev_char_boundary};
use winit::window::WindowId;

/// 事件循环的自定义事件：Toast 定时器、新建窗口请求都经代理投递回主循环。
#[derive(Debug)]
pub(crate) enum AppEvent {
    ToastExpired {
        window: WindowId,
        token: u64,
    },
    NewWindow {
        initial_file: Option<PathBuf>,
    },
    RemoteImage {
        window: WindowId,
        url: String,
        ok: bool,
    },
    ImageReady {
        window: WindowId,
    },
    AccessKit(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for AppEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::AccessKit(event)
    }
}

/// 进程内全局递增的文档 id：多窗口下未命名文档的崩溃备份键依赖它保持唯一。
pub(crate) static NEXT_DOC_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) const APP_NAME: &str = "mdview";
pub(crate) const TITLE_H: f32 = 30.0;
pub(crate) const TAB_H: f32 = 34.0;
pub(crate) const OUTLINE_W: f32 = 232.0;
pub(crate) const BAR_H: f32 = 29.0;
pub(crate) const EDITOR_DEFAULT_FONT: f32 = 14.0;

// ---- 基础状态 --------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Wysiwyg,
    Reading,
    Source,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThemeMode {
    System,
    Light,
    Dark,
}

/// 鼠标悬停在标题栏的最小化 / 最大化 / 关闭按钮上。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TitleButton {
    Min,
    Max,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DialogKind {
    Settings,
    Shortcuts,
    About,
}

/// 设置弹窗内下拉选择的绑定目标。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SelectBinding {
    Font,
    StartupView,
}

impl SelectBinding {
    pub(crate) fn id(self) -> &'static str {
        match self {
            SelectBinding::Font => "font",
            SelectBinding::StartupView => "startup-view",
        }
    }

    pub(crate) fn options(self) -> &'static [(&'static str, &'static str)] {
        match self {
            SelectBinding::Font => &[
                ("sans", "系统无衬线"),
                ("serif", "衬线（宋体类）"),
                ("mono", "等宽"),
            ],
            SelectBinding::StartupView => &[
                ("wysiwyg", "所见即所得"),
                ("reading", "阅读视图"),
                ("source", "源码视图"),
            ],
        }
    }

    pub(crate) fn selected_index(self, prefs: &Prefs) -> usize {
        match self {
            SelectBinding::Font => match prefs.font {
                FontKind::Sans => 0,
                FontKind::Serif => 1,
                FontKind::Mono => 2,
            },
            SelectBinding::StartupView => match prefs.startup_view {
                Mode::Wysiwyg => 0,
                Mode::Reading => 1,
                Mode::Source => 2,
            },
        }
    }

    pub(crate) fn selected_label(self, prefs: &Prefs) -> &'static str {
        let options = self.options();
        options
            .get(self.selected_index(prefs))
            .map(|(_, label)| *label)
            .unwrap_or("")
    }

    pub(crate) fn apply(self, prefs: &mut Prefs, value: &str) {
        match self {
            SelectBinding::Font => {
                prefs.font = match value {
                    "serif" => FontKind::Serif,
                    "mono" => FontKind::Mono,
                    _ => FontKind::Sans,
                };
            }
            SelectBinding::StartupView => {
                prefs.startup_view = match value {
                    "reading" => Mode::Reading,
                    "source" => Mode::Source,
                    _ => Mode::Wysiwyg,
                };
            }
        }
    }
}

/// 当前展开的下拉选择状态。
#[derive(Clone, Debug)]
pub(crate) struct OpenSelect {
    pub(crate) binding: SelectBinding,
    pub(crate) highlighted: usize,
    pub(crate) scroll: usize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ConfirmKind {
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
pub(crate) struct ConfirmState {
    pub(crate) kind: ConfirmKind,
    pub(crate) title: String,
    pub(crate) message: String,
}

impl ConfirmState {
    pub(crate) fn close_window(count: usize) -> Self {
        Self {
            kind: ConfirmKind::CloseWindow,
            title: "关闭窗口".into(),
            message: format!("有 {count} 篇文档尚未保存，关闭窗口将丢失这些改动。"),
        }
    }
    pub(crate) fn close_tab(index: usize, name: &str) -> Self {
        Self {
            kind: ConfirmKind::CloseTab(index),
            title: "关闭标签页".into(),
            message: format!("「{name}」有未保存的改动，关闭后将丢失。"),
        }
    }
    pub(crate) fn reload(name: &str) -> Self {
        Self {
            kind: ConfirmKind::Reload,
            title: "重新加载".into(),
            message: format!("重新加载「{name}」会丢失当前未保存的改动。"),
        }
    }
    pub(crate) fn recover(count: usize) -> Self {
        Self {
            kind: ConfirmKind::RecoverBackups,
            title: "恢复未保存的副本".into(),
            message: format!("上次退出时有 {count} 篇文档未保存，是否恢复？"),
        }
    }
    pub(crate) fn delete_workspace(path: String, name: String, dir: bool) -> Self {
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
    pub(crate) fn buttons(&self) -> (&'static str, Option<&'static str>, bool) {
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
pub(crate) enum FocusField {
    Doc,
    Find,
    Replace,
    WorkspaceSearch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WsInlineKind {
    NewFile,
    NewFolder,
    Rename,
}

#[derive(Clone)]
pub(crate) struct WsInline {
    pub(crate) kind: WsInlineKind,
    /// 新建时是父目录，重命名时是被改项自身路径
    pub(crate) dir: String,
    /// 重命名目标路径
    pub(crate) target: Option<String>,
    pub(crate) value: String,
}

/// 工作区文件树右键菜单：记录目标与弹出位置。
#[derive(Clone, Debug)]
pub(crate) struct WsContextMenu {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) path: String,
    pub(crate) dir: bool,
}

/// 磁盘指纹：mtime 纳秒 + 文件长度，用来发现外部修改并挡掉自己保存触发的事件。
pub(crate) type Fingerprint = (u128, u64);

pub(crate) struct NoopStore;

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

pub(crate) static NOOP_STORE: NoopStore = NoopStore;

pub(crate) fn view_mode_of(mode: Mode) -> ViewMode {
    match mode {
        Mode::Wysiwyg => ViewMode::Wysiwyg,
        Mode::Reading => ViewMode::Reading,
        Mode::Source => ViewMode::Source,
    }
}

pub(crate) struct Doc {
    pub(crate) id: u64,
    pub(crate) app: AppState,
    pub(crate) path: Option<PathBuf>,
    pub(crate) text: String,
    pub(crate) saved: String,
    pub(crate) encoding: TextEncoding,
    pub(crate) anchor: usize,
    pub(crate) focus: usize,
    pub(crate) scroll_y: f32,
    pub(crate) revision: u64,
    pub(crate) fingerprint: Option<Fingerprint>,
    pub(crate) external_changed: bool,
    pub(crate) crlf: bool,
    pub(crate) source_active: bool,
}

impl Doc {
    pub(crate) fn untitled(id: u64) -> Self {
        Self::from_text(id, None, String::new(), TextEncoding::Utf8)
    }
    pub(crate) fn from_text(
        id: u64,
        path: Option<PathBuf>,
        text: String,
        enc: TextEncoding,
    ) -> Self {
        let fingerprint = path.as_deref().and_then(support::fingerprint);
        let app = AppState::open_without_frames(&text, path.clone(), &NOOP_STORE);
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
    pub(crate) fn selection_bytes_of_app(&self) -> (usize, usize) {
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
    pub(crate) fn sync_from_app(&mut self) {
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
    pub(crate) fn dispatch(&mut self, msg: Message) -> Vec<Effect> {
        let effects = self.app.update(msg, &NOOP_STORE);
        self.sync_from_app();
        effects
    }
    pub(crate) fn send(&mut self, msg: Message) {
        let _ = self.dispatch(msg);
    }
    /// 把选区按源码 byte 设置：WYSIWYG 交给停靠点表吸附，源码视图直接落 byte。
    pub(crate) fn focus_byte_with(
        &mut self,
        byte: usize,
        extend: bool,
        gravity: markdown::Gravity,
    ) {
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
    pub(crate) fn select_bytes(&mut self, anchor: usize, head: usize) {
        if self.source_active {
            self.anchor = clamp_char_boundary(&self.text, anchor.min(self.text.len()));
            self.focus = clamp_char_boundary(&self.text, head.min(self.text.len()));
            return;
        }
        self.send(Message::Select { anchor, head });
    }
    pub(crate) fn set_caret_bytes(&mut self, byte: usize) {
        self.select_bytes(byte, byte);
    }
    pub(crate) fn click_byte(&mut self, byte: usize, extend: bool) {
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
    pub(crate) fn select_all(&mut self) {
        if self.source_active {
            self.anchor = 0;
            self.focus = self.text.len();
            return;
        }
        self.send(Message::SelectAll);
    }
    /// 写盘成功后同步已保存快照与磁盘指纹。
    pub(crate) fn mark_saved(&mut self) {
        self.saved = self.text.clone();
        self.fingerprint = self.path.as_deref().and_then(support::fingerprint);
        self.external_changed = false;
        self.app.dirty = false;
    }
    pub(crate) fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名".to_string())
    }
    pub(crate) fn dirty(&self) -> bool {
        self.text != self.saved
    }
    pub(crate) fn pristine(&self) -> bool {
        self.path.is_none() && !self.dirty() && self.text.is_empty()
    }
    pub(crate) fn selection(&self) -> Range<usize> {
        if self.anchor <= self.focus {
            self.anchor..self.focus
        } else {
            self.focus..self.anchor
        }
    }
    pub(crate) fn has_selection(&self) -> bool {
        self.anchor != self.focus
    }
    pub(crate) fn clamp(&mut self) {
        let len = self.text.len();
        self.anchor = clamp_char_boundary(&self.text, self.anchor.min(len));
        self.focus = clamp_char_boundary(&self.text, self.focus.min(len));
    }
    pub(crate) fn source_edit(&mut self, range: Range<usize>, insert: &str) -> usize {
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
    pub(crate) fn insert_text(&mut self, s: &str) {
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
    pub(crate) fn delete_backward(&mut self) {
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
    pub(crate) fn delete_forward(&mut self) {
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
    pub(crate) fn undo(&mut self) {
        self.send(Message::Undo);
        self.clamp();
    }
    pub(crate) fn redo(&mut self) {
        self.send(Message::Redo);
        self.clamp();
    }
    pub(crate) fn set_view_mode(&mut self, mode: Mode) {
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

#[derive(Clone)]
pub(crate) struct InputField {
    pub(crate) text: String,
}

impl InputField {
    pub(crate) fn new() -> Self {
        Self {
            text: String::new(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Prefs {
    pub(crate) font_size: f32,
    pub(crate) width: f32,
    pub(crate) font: FontKind,
    pub(crate) tab_width: usize,
    pub(crate) startup_view: Mode,
    pub(crate) autosave: bool,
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

pub(crate) fn mode_tag(m: Mode) -> &'static str {
    match m {
        Mode::Wysiwyg => "wysiwyg",
        Mode::Reading => "reading",
        Mode::Source => "source",
    }
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().replace('\\', "/").to_lowercase()
        == b.to_string_lossy().replace('\\', "/").to_lowercase()
}
