//! mdview on GPU（路线 A：完全自绘窗口）
//!
//! 技术栈：winit 0.30 + wgpu 30 + cosmic-text 0.19 / glyphon 0.12。
//! - 窗口、标题栏、菜单、侧栏、状态栏、弹窗全部由 GPU 自绘（无 Rune / 无 WebView）
//! - 正文区是自研的所见即所得 Markdown 编辑器：
//!   * 源码是唯一真值；每个顶层块在光标进入时展开为原始源码，离开时折叠成渲染样式
//!   * 基于 cosmic-text 排版，维护源码 byte ↔ 显示 glyph 的映射
//!   * 支持点击定位、拖选、键盘编辑、输入法提交、撤销/重做、查找高亮

#![forbid(unsafe_code)]

mod doc;
mod render;
mod theme;

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use doc::{
    build_layout, hit_buffer_disp, map_disp_range_to_src, map_disp_to_src, parse_blocks,
    render_inline, BlockKind, DocLayout, FontKind, InlineStyle, LayoutConfig,
};
use encoding_rs::GB18030;
use glyphon::{
    Attrs, Buffer, Color as GColor, Family, FontSystem, Metrics, Shaping, Style, Weight, Wrap,
};
use regex::RegexBuilder;
use render::{
    create_headless_gpu, create_window_gpu, render_offscreen, save_png, Gpu, Scene, TextDraw,
    WindowGpu, LAYER_BASE, LAYER_MODAL, LAYER_POPUP,
};
use theme::{gc, hex, hexa, white, Palette, Rgba};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FocusField {
    Doc,
    Find,
    Replace,
}

#[derive(Clone)]
struct Snapshot {
    text: String,
    anchor: usize,
    focus: usize,
}

struct Doc {
    id: u64,
    path: Option<PathBuf>,
    text: String,
    saved: String,
    encoding: Enc,
    anchor: usize,
    focus: usize,
    scroll_y: f32,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    revision: u64,
}

impl Doc {
    fn untitled(id: u64) -> Self {
        Self {
            id,
            path: None,
            text: String::new(),
            saved: String::new(),
            encoding: Enc::Utf8,
            anchor: 0,
            focus: 0,
            scroll_y: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
        }
    }
    fn from_text(id: u64, path: Option<PathBuf>, text: String, enc: Enc) -> Self {
        Self {
            id,
            path,
            saved: text.clone(),
            text,
            encoding: enc,
            anchor: 0,
            focus: 0,
            scroll_y: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
        }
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
    fn push_undo(&mut self) {
        self.undo.push(Snapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            focus: self.focus,
        });
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    fn insert_text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.push_undo();
        let range = self.selection();
        self.text.replace_range(range.clone(), s);
        let pos = range.start + s.len();
        self.anchor = pos;
        self.focus = pos;
        self.revision = self.revision.saturating_add(1);
    }
    fn delete_backward(&mut self) {
        if self.has_selection() {
            self.push_undo();
            let range = self.selection();
            self.text.replace_range(range.clone(), "");
            self.anchor = range.start;
            self.focus = range.start;
            self.revision = self.revision.saturating_add(1);
            return;
        }
        if self.focus == 0 {
            return;
        }
        let prev = prev_char_boundary(&self.text, self.focus);
        self.push_undo();
        self.text.replace_range(prev..self.focus, "");
        self.anchor = prev;
        self.focus = prev;
        self.revision = self.revision.saturating_add(1);
    }
    fn delete_forward(&mut self) {
        if self.has_selection() {
            self.delete_backward();
            return;
        }
        if self.focus >= self.text.len() {
            return;
        }
        let next = next_char_boundary(&self.text, self.focus);
        self.push_undo();
        self.text.replace_range(self.focus..next, "");
        self.revision = self.revision.saturating_add(1);
    }
    fn undo(&mut self) {
        if let Some(snap) = self.undo.pop() {
            self.redo.push(Snapshot {
                text: self.text.clone(),
                anchor: self.anchor,
                focus: self.focus,
            });
            self.text = snap.text;
            self.anchor = snap.anchor;
            self.focus = snap.focus;
            self.clamp();
            self.revision = self.revision.saturating_add(1);
        }
    }
    fn redo(&mut self) {
        if let Some(snap) = self.redo.pop() {
            self.undo.push(Snapshot {
                text: self.text.clone(),
                anchor: self.anchor,
                focus: self.focus,
            });
            self.text = snap.text;
            self.anchor = snap.anchor;
            self.focus = snap.focus;
            self.clamp();
            self.revision = self.revision.saturating_add(1);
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
        Self { text: String::new() }
    }
}

#[derive(Clone)]
struct Prefs {
    font_size: f32,
    width: f32,
    font: FontKind,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            font_size: EDITOR_DEFAULT_FONT,
            width: 780.0,
            font: FontKind::Sans,
        }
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
            mi("打开文件…", "Ctrl+O", "open-file"),
            mi("打开文件夹…", "Ctrl+Shift+O", "open-folder"),
            MenuItem { sub: Some(SubKind::Recent), ..mi("最近打开", "", "") },
            SEP,
            mi("重新加载", "Ctrl+R", "reload-file"),
            SEP,
            mi("保存", "Ctrl+S", "save"),
            mi("另存为…", "Ctrl+Shift+S", "save-as"),
            SEP,
            mi("偏好设置…", "Ctrl+,", "settings"),
            SEP,
            mi("关闭标签页", "Ctrl+W", "close-tab"),
            MenuItem { danger: true, ..mi("关闭窗口", "Alt+F4", "close-window") },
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
            mi("链接…", "Ctrl+K", "insert-link"),
            mi("表格", "", "insert-table"),
            mi("分隔线", "", "insert-hr"),
            SEP,
            mi("代码块", "", "insert-code"),
            mi("引用", "", "insert-quote"),
            mi("任务列表", "", "insert-task"),
        ],
        MenuId::View => vec![
            MenuItem { sub: Some(SubKind::Theme), ..mi("主题", "", "") },
            SEP,
            MenuItem { checked: s.mode == Mode::Wysiwyg, ..mi("所见即所得", "Ctrl+1", "mode-wysiwyg") },
            MenuItem { checked: s.mode == Mode::Reading, ..mi("阅读视图", "Ctrl+2", "mode-reading") },
            MenuItem { checked: s.mode == Mode::Source, ..mi("源码视图", "Ctrl+3", "mode-source") },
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
    workspace_files: Vec<(usize, Rect)>,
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
}

struct State {
    docs: Vec<Doc>,
    active: usize,
    next_id: u64,
    mode: Mode,
    theme: ThemeMode,
    system_dark: bool,
    prefs: Prefs,
    menu_open: Option<MenuId>,
    sub_open: Option<usize>,
    dialog: Option<DialogKind>,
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
    workspace: Option<PathBuf>,
    workspace_files: Vec<PathBuf>,
    recent: Vec<PathBuf>,
    toast: String,
    outline_active: usize,
    layout: Option<DocLayout>,
    preedit: String,
    ime_enabled: bool,
    mouse_selecting: bool,
    last_click: Option<(Instant, usize)>,
    scroll_to_caret: bool,
    hits: UiHits,
    window_size: (f32, f32),
    scale: f32,
}

impl State {
    fn new() -> Self {
        let mut state = Self {
            docs: Vec::new(),
            active: 0,
            next_id: 1,
            mode: Mode::Wysiwyg,
            theme: ThemeMode::System,
            system_dark: false,
            prefs: Prefs::default(),
            menu_open: None,
            sub_open: None,
            dialog: None,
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
            workspace: None,
            workspace_files: Vec::new(),
            recent: Vec::new(),
            toast: String::new(),
            outline_active: 0,
            layout: None,
            preedit: String::new(),
            ime_enabled: false,
            mouse_selecting: false,
            last_click: None,
            scroll_to_caret: false,
            hits: UiHits::default(),
            window_size: (1200.0, 820.0),
            scale: 1.0,
        };
        let id = state.alloc_id();
        state.docs.push(Doc::untitled(id));
        state
    }

    fn alloc_id(&mut self) -> u64 {
        let next = self.next_id;
        self.next_id += 1;
        next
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
        let caret = self.doc().focus;
        let active_block = if self.mode == Mode::Wysiwyg {
            active_block_at(&self.doc().text, caret)
        } else {
            None
        };
        let cfg = LayoutConfig {
            content_width: g.content_w.max(120.0),
            font_size: self.prefs.font_size,
            reading,
            source_mode,
            active_block,
            palette: &pal,
            font_kind: self.prefs.font,
        };
        let layout = build_layout(&self.doc().text, fs, &cfg);
        self.layout = Some(layout);
    }
    fn toast(&mut self, s: impl Into<String>) {
        self.toast = s.into();
    }
    fn push_recent(&mut self, path: &Path) {
        self.recent.retain(|p| !same_path(p, path));
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(10);
    }
    fn find_ranges_on(&self, text: &str) -> Result<Vec<Range<usize>>, ()> {
        let query = self.find.text.as_str();
        if query.is_empty() {
            return Ok(Vec::new());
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
        let re = RegexBuilder::new(&pattern)
            .case_insensitive(!self.case_sensitive)
            .build()
            .map_err(|_| ())?;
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

fn active_block_at(text: &str, caret: usize) -> Option<usize> {
    let blocks = parse_blocks(text);
    blocks
        .iter()
        .position(|b| caret >= b.start && caret <= b.end)
        .or_else(|| blocks.len().checked_sub(1))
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
    status_h: f32,
    body_top: f32,
    body_bottom: f32,
    sidebar_w: f32,
    avail_w: f32,
    col_w: f32,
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
        status_h,
        body_top,
        body_bottom,
        sidebar_w,
        avail_w,
        col_w,
        doc_x,
        doc_top,
        content_w,
        show_tabs,
        show_sidebar,
    }
}

// ---- 文件工具 --------------------------------------------------------------

fn read_file(path: &Path) -> Result<(String, Enc), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Ok((String::from_utf8_lossy(rest).into_owned(), Enc::Utf8Bom));
    }
    match String::from_utf8(bytes.clone()) {
        Ok(t) => Ok((normalize_newlines(t), Enc::Utf8)),
        Err(_) => {
            let (t, _, _) = GB18030.decode(&bytes);
            Ok((normalize_newlines(t.into_owned()), Enc::Gb18030))
        }
    }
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

fn write_file(path: &Path, text: &str, enc: Enc) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let bytes = encode_text(text, enc);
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

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt"))
}

fn collect_markdown(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 4 || out.len() >= 300 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for entry in items {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            if matches!(name.as_str(), "node_modules" | "target" | "dist" | "build" | "vendor") {
                continue;
            }
            collect_markdown(&entry.path(), out, depth + 1);
        } else if ft.is_file() && is_markdown(&entry.path()) {
            out.push(entry.path());
        }
        if out.len() >= 300 {
            return;
        }
    }
}

// ---- 其余部分在下面的追加补丁里 ---------------------------------------------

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

    fn ui_font(&self, size: f32, weight: Weight, family: Family<'static>) -> (Metrics, Attrs<'static>) {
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
        buf.set_text(
            text,
            &attrs.color(gc(color)),
            Shaping::Advanced,
            None,
        );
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
        self.text_at(layer, text, x, y, size, weight, color, Family::SansSerif, clip)
    }

    fn mono(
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
        self.text_at(layer, text, x, y, size, weight, color, Family::Monospace, clip)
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
    let encode = |t: &str| -> String {
        // 简单把 & 等交给文本层即可，这里只处理纯文本
        t.to_string()
    };

    // 标题栏
    p.rect(LAYER_BASE, 0.0, 0.0, g.w, g.title_h, p.pal.chrome.clone());
    p.rect(
        LAYER_BASE,
        0.0,
        g.title_h - 1.0,
        g.w,
        1.0,
        p.pal.hairline,
    );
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
    // close X
    let cx = close_r.x + 23.0;
    let cy = 15.0;
    let xcol = p.pal.text;
    p.text_center_y(
        LAYER_BASE,
        "×",
        cx - 4.5,
        cy - 2.0,
        18.0,
        Weight::NORMAL,
        xcol,
        Family::SansSerif,
        None,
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
            p.rect(
                LAYER_BASE,
                tx + w - 1.0,
                y0,
                1.0,
                g.tabs_h,
                p.pal.hairline,
            );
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
            let mut dx = tx + 12.0 + tw + 6.0;
            if doc.dirty() {
                p.rrect(LAYER_BASE, dx, y0 + 14.0, 6.0, 6.0, 3.0, p.pal.accent);
                dx += 6.0;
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
        // 工作区文件侧栏（简化平铺列表）
        if s.workspace.is_some() {
            let files_h = (g.h * 0.38).clamp(120.0, 320.0).min(side_h * 0.6);
            let root = s.workspace.as_ref().unwrap();
            let root_name = root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.display().to_string());
            p.text(
                LAYER_BASE,
                &root_name,
                18.0,
                g.body_top + 10.0,
                13.0,
                Weight::SEMIBOLD,
                p.pal.muted,
                None,
            );
            let mut fy = g.body_top + 34.0;
            for (i, path) in s.workspace_files.iter().take(12).enumerate() {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let active = s
                    .doc()
                    .path
                    .as_deref()
                    .is_some_and(|p| same_path(p, path));
                let r = Rect::new(8.0, fy, OUTLINE_W - 16.0, 25.0);
                if active {
                    p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.outline_active_bg);
                }
                p.text(
                    LAYER_BASE,
                    &encode(&rel),
                    16.0,
                    fy + 4.0,
                    13.0,
                    Weight::NORMAL,
                    if active {
                        p.pal.outline_active_fg
                    } else {
                        p.pal.muted
                    },
                    Some([8.0, fy, OUTLINE_W - 16.0, 25.0]),
                );
                hits.workspace_files.push((i, r));
                fy += 26.0;
                if fy > g.body_top + files_h - 16.0 {
                    break;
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
        let mut oy = outline_start_y + 46.0;
        for (i, h) in outline.iter().enumerate() {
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
    let doc_clip = [g.sidebar_w, g.body_top, g.w - g.sidebar_w, g.body_bottom - g.body_top];
    let doc = s.doc();
    let show_empty = doc.pristine() && s.mode != Mode::Source && layout.map(|l| l.empty).unwrap_or(true);
    if let Some(lay) = layout {
        let scroll = doc.scroll_y;
        let origin_y = g.doc_top - scroll;
        let sel = doc.selection();
        let find_ranges = if s.find_open {
            s.find_ranges_on(&doc.text).unwrap_or_default()
        } else {
            Vec::new()
        };
        let cursor_idx = s.match_cursor.min(find_ranges.len().saturating_sub(1));

        // block decorations + selection/find/caret
        for (bi, block) in lay.blocks.iter().enumerate() {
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
                            [g.doc_x + max_x - 1.0, origin_y + block.y, 1.0, max_y - block.y],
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
                            // 选区/查找高亮
                            if !sel.is_empty() || !find_ranges.is_empty() {
                                for run in buf.layout_runs() {
                                    let line_start = t.line_starts.get(run.line_i).copied().unwrap_or(0);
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
                                                &mut p,
                                                LAYER_BASE,
                                                rect,
                                                doc_clip,
                                                2.0,
                                                c,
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
                        if !rect_intersects([sx, sy, t.width.max(8.0), t.height.max(8.0)], doc_clip) {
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
                let rect = [
                    g.doc_x + cr[0] - 1.0,
                    origin_y + cr[1],
                    cr[2],
                    cr[3],
                ];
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
                p.rrect(
                    LAYER_POPUP,
                    x - 1.0,
                    y,
                    pw + 4.0,
                    cr[3],
                    2.0,
                    p.pal.bg,
                );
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
        let stats = block_stats(&doc.text, doc.focus);
        let mono = Family::Monospace;
        let mut x = 18.0f32;
        let label_c = p.pal.muted;
        let val_c = p.pal.fg;
        let items: [(&str, String); 4] = [
            ("块", stats.0),
            ("字数", doc.text.chars().filter(|c| !c.is_whitespace()).count().to_string()),
            ("停靠点", doc.text[..doc.focus.min(doc.text.len())].chars().count().to_string()),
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
    p.rrect(LAYER_POPUP, left - 4.0, top + 6.0, w + 8.0, h, 12.0, hexa(0x000000, 0.06));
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
    let shown = if query.is_empty() { "查找" } else { query.as_str() };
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
            if rep.is_empty() { "替换" } else { rep.as_str() },
            rx + 8.0,
            ry + 13.0,
            12.0,
            Weight::NORMAL,
            if rep.is_empty() { p.pal.faint } else { p.pal.fg },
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
            if s.preserve_case { white() } else { p.pal.text2 },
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
    p.rrect(LAYER_POPUP, mx - 2.0, my + 6.0, width + 4.0, total_h, 10.0, hexa(0x000000, 0.10));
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
            p.rect(LAYER_POPUP, mx + 22.0, y + 4.0, width - 30.0, 1.0, p.pal.hairline);
            y += 9.0;
            continue;
        }
        let is_sub_active = it.sub.is_some() && s.sub_open == Some(idx);
        if is_sub_active {
            p.rrect(LAYER_POPUP, mx + 4.0, y, width - 8.0, 26.0, 4.0, p.pal.accent);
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
                let sub_y = my + 4.0 + items[..idx].iter().map(|x| if x.sep { 9.0 } else { 26.0 }).sum::<f32>() - 4.0;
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
                        ("跟随系统".into(), "theme-system".into(), s.theme == ThemeMode::System, false),
                        ("亮色".into(), "theme-light".into(), s.theme == ThemeMode::Light, false),
                        ("暗色".into(), "theme-dark".into(), s.theme == ThemeMode::Dark, false),
                    ],
                };
                let has_sep = kind == SubKind::Recent && !s.recent.is_empty();
                let sub_h = 8.0 + sub_items.len() as f32 * 26.0 + if has_sep { 9.0 } else { 0.0 };
                p.rrect(LAYER_POPUP, sx - 2.0, sub_y + 6.0, 188.0, sub_h, 10.0, hexa(0x000000, 0.10));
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

fn paint_dialog(p: &mut Painter<'_>, s: &State, g: &Geom, kind: DialogKind, hits: &mut UiHits) {
    p.rect(
        LAYER_MODAL,
        0.0,
        0.0,
        g.w,
        g.h,
        hexa(0x000000, 0.32),
    );
    let (w, h, title) = match kind {
        DialogKind::Settings => (440.0, 280.0, "偏好设置"),
        DialogKind::Shortcuts => (720.0, 500.0, "键盘快捷键"),
        DialogKind::About => (420.0, 230.0, "关于 mdview"),
    };
    let x = (g.w - w) * 0.5;
    let y = (g.h - h) * 0.5;
    hits.dialog.card = Rect::new(x, y, w, h);
    p.rrect(LAYER_MODAL, x - 6.0, y + 10.0, w + 12.0, h, 14.0, hexa(0x000000, 0.08));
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
            p.text(LAYER_MODAL, "正文字体", x + 16.0, ry + 4.0, 12.0, Weight::NORMAL, p.pal.text2, None);
            p.border_rect(LAYER_MODAL, x + 102.0, ry, w - 118.0, 26.0, 5.0, 1.0, p.pal.border, p.pal.control);
            let font_label = match s.prefs.font {
                FontKind::Sans => "系统无衬线",
                FontKind::Serif => "衬线（宋体类）",
                FontKind::Mono => "等宽",
            };
            p.text(LAYER_MODAL, font_label, x + 110.0, ry + 5.0, 12.0, Weight::NORMAL, p.pal.text, None);
            ry += 44.0;
            p.text(LAYER_MODAL, "字号", x + 16.0, ry + 4.0, 12.0, Weight::NORMAL, p.pal.text2, None);
            let minus = Rect::new(x + 102.0, ry, 26.0, 26.0);
            let plus = Rect::new(x + w - 42.0, ry, 26.0, 26.0);
            p.border_rect(LAYER_MODAL, minus.x, minus.y, 26.0, 26.0, 5.0, 1.0, p.pal.hairline, p.pal.control);
            p.text_center_y(LAYER_MODAL, "−", minus.x + 8.0, minus.y + 13.0, 13.0, Weight::NORMAL, p.pal.text, Family::SansSerif, None);
            p.border_rect(LAYER_MODAL, plus.x, plus.y, 26.0, 26.0, 5.0, 1.0, p.pal.hairline, p.pal.control);
            p.text_center_y(LAYER_MODAL, "+", plus.x + 8.0, plus.y + 12.0, 14.0, Weight::NORMAL, p.pal.text, Family::SansSerif, None);
            p.rect(LAYER_MODAL, x + 138.0, ry + 11.0, w - 190.0, 4.0, p.pal.border);
            p.text(LAYER_MODAL, &format!("{:.0} px", s.prefs.font_size), x + w - 150.0, ry + 5.0, 12.0, Weight::NORMAL, p.pal.text3, None);
            hits.dialog_buttons.push(("font".into(), Rect::new(x + 102.0, ry - 44.0, w - 118.0, 26.0)));
            hits.dialog_buttons.push(("size-dec".into(), minus));
            hits.dialog_buttons.push(("size-inc".into(), plus));
            ry += 44.0;
            p.text(LAYER_MODAL, "正文宽度", x + 16.0, ry + 4.0, 12.0, Weight::NORMAL, p.pal.text2, None);
            let minus2 = Rect::new(x + 102.0, ry, 26.0, 26.0);
            let plus2 = Rect::new(x + w - 42.0, ry, 26.0, 26.0);
            p.border_rect(LAYER_MODAL, minus2.x, minus2.y, 26.0, 26.0, 5.0, 1.0, p.pal.hairline, p.pal.control);
            p.text_center_y(LAYER_MODAL, "−", minus2.x + 8.0, minus2.y + 13.0, 13.0, Weight::NORMAL, p.pal.text, Family::SansSerif, None);
            p.border_rect(LAYER_MODAL, plus2.x, plus2.y, 26.0, 26.0, 5.0, 1.0, p.pal.hairline, p.pal.control);
            p.text_center_y(LAYER_MODAL, "+", plus2.x + 8.0, plus2.y + 12.0, 14.0, Weight::NORMAL, p.pal.text, Family::SansSerif, None);
            p.rect(LAYER_MODAL, x + 138.0, ry + 11.0, (w - 190.0) * ((s.prefs.width - 520.0) / 580.0).clamp(0.0, 1.0), 4.0, p.pal.accent);
            p.rect(LAYER_MODAL, x + 138.0, ry + 11.0, w - 190.0, 4.0, p.pal.border.with_a(0.0));
            p.text(LAYER_MODAL, &format!("{:.0} px", s.prefs.width), x + w - 150.0, ry + 5.0, 12.0, Weight::NORMAL, p.pal.text3, None);
            hits.dialog_buttons.push(("width-dec".into(), minus2));
            hits.dialog_buttons.push(("width-inc".into(), plus2));
            ry += 46.0;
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
            p.text_center_y(LAYER_MODAL, "完成", ok.x + 16.0, ok.y + 14.0, 12.0, Weight::MEDIUM, white(), Family::SansSerif, None);
            p.border_rect(LAYER_MODAL, reset.x, reset.y, reset.w, reset.h, 6.0, 1.0, p.pal.hairline, p.pal.control);
            p.text_center_y(LAYER_MODAL, "恢复默认", reset.x + 6.0, reset.y + 14.0, 12.0, Weight::NORMAL, p.pal.text, Family::SansSerif, None);
        }
        DialogKind::Shortcuts => {
            let groups: [(&str, &[(&str, &str)]); 4] = [
                (
                    "文件",
                    &[
                        ("Ctrl+N", "新建"),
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
                p.text(LAYER_MODAL, gname, cx, gy, 12.0, Weight::SEMIBOLD, p.pal.muted, None);
                gy += 24.0;
                for (keys, label) in items.iter() {
                    let kw = p.measure(keys, 11.0, Weight::NORMAL, Family::Monospace) + 12.0;
                    p.border_rect(LAYER_MODAL, cx, gy, kw, 20.0, 4.0, 1.0, p.pal.border, p.pal.control);
                    p.text_center_y(LAYER_MODAL, keys, cx + 6.0, gy + 10.0, 11.0, Weight::NORMAL, p.pal.text, Family::Monospace, None);
                    p.text_center_y(LAYER_MODAL, label, cx + 140.0, gy + 10.0, 13.0, Weight::NORMAL, p.pal.text2, Family::SansSerif, None);
                    gy += 28.0;
                }
            }
            let ok = Rect::new(x + w - 80.0, y + h - 44.0, 64.0, 28.0);
            hits.dialog.ok = ok;
            p.rrect(LAYER_MODAL, ok.x, ok.y, ok.w, ok.h, 6.0, p.pal.accent);
            p.text_center_y(LAYER_MODAL, "知道了", ok.x + 10.0, ok.y + 14.0, 12.0, Weight::MEDIUM, white(), Family::SansSerif, None);
            let _ = &mut col_x;
        }
        DialogKind::About => {
            p.rrect(LAYER_MODAL, x + 16.0, y + 54.0, 44.0, 44.0, 12.0, p.pal.accent_soft);
            p.text_center_y(LAYER_MODAL, "M↓", x + 25.0, y + 76.0, 16.0, Weight::BOLD, p.pal.accent, Family::SansSerif, None);
            p.text(LAYER_MODAL, APP_NAME, x + 72.0, y + 58.0, 15.0, Weight::SEMIBOLD, p.pal.text, None);
            p.text(LAYER_MODAL, "版本 0.3.0", x + 72.0, y + 80.0, 12.0, Weight::NORMAL, p.pal.text3, None);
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
            p.text_center_y(LAYER_MODAL, "关闭", ok.x + 16.0, ok.y + 14.0, 12.0, Weight::MEDIUM, white(), Family::SansSerif, None);
        }
    }
}

fn block_stats(text: &str, caret: usize) -> (String, ()) {
    let mut blocks = 0usize;
    let mut caret_block = 0usize;
    let mut in_block = false;
    let mut offset = 0usize;
    let mut found = false;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let empty = line.trim().is_empty();
        if !empty {
            if !in_block {
                blocks += 1;
                in_block = true;
            }
            if !found && caret <= offset + raw.len() {
                caret_block = blocks.saturating_sub(1);
                found = true;
            }
        } else {
            in_block = false;
        }
        offset += raw.len();
    }
    let s = if blocks == 0 {
        "-".to_string()
    } else {
        format!("{}/{}", caret_block.min(blocks - 1) + 1, blocks)
    };
    (s, ())
}

fn column_at(text: &str, caret: usize) -> usize {
    let caret = caret.min(text.len());
    let line_start = text[..caret].rfind('\n').map(|i| i + 1).unwrap_or(0);
    text[line_start..caret].chars().count() + 1
}

// ---- 场景与入口 ------------------------------------------------------------

fn load_fixture() -> (PathBuf, String) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../src-tauri/tests/fixtures/syntax-all.md");
    let path = std::path::absolute(&path).unwrap_or(path);
    let text = fs::read_to_string(&path)
        .map(normalize_newlines)
        .unwrap_or_else(|_| {
            "# mdview × GPU\n\n- 示例文档\n- 未能读取 syntax-all.md\n".to_string()
        });
    (path, text)
}

fn open_fixture(s: &mut State) {
    let (path, text) = load_fixture();
    let id = s.alloc_id();
    s.docs = vec![Doc::from_text(id, Some(path.clone()), text, Enc::Utf8)];
    s.active = 0;
    s.mode = Mode::Wysiwyg;
    s.theme = ThemeMode::Light;
    s.workspace = None;
    s.workspace_files.clear();
    s.recent.clear();
    s.push_recent(&path);
    s.outline_active = 0;
    s.toast.clear();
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
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../src-tauri/tests/fixtures");
            let root = std::path::absolute(&root).unwrap_or(root);
            let mut files = Vec::new();
            collect_markdown(&root, &mut files, 0);
            files.sort();
            s.workspace = Some(root);
            s.workspace_files = files;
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
            self.toast(format!("已打开：{}", abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
            return;
        }
        match read_file(&abs) {
            Ok((text, enc)) => {
                let id = self.alloc_id();
                let doc = Doc::from_text(id, Some(abs.clone()), text, enc);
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
                if let Some(ws) = &self.workspace {
                    if abs.starts_with(ws) {
                        self.refresh_workspace();
                    }
                }
                self.toast("已打开文件");
            }
            Err(e) => self.toast(format!("打开文件失败：{e}")),
        }
    }
    fn refresh_workspace(&mut self) {
        self.workspace_files.clear();
        if let Some(ws) = &self.workspace {
            let mut files = Vec::new();
            collect_markdown(ws, &mut files, 0);
            files.sort();
            self.workspace_files = files;
        }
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
    fn open_folder_dialog(&mut self) {
        if let Some(dir) = rfd::FileDialog::new()
            .set_title("打开文件夹（作为工作区）")
            .pick_folder()
        {
            self.workspace = Some(dir.clone());
            self.refresh_workspace();
            self.toast(format!("已打开：{}", dir.display()));
        }
    }
    fn save_active(&mut self, save_as: bool) {
        let doc = self.doc();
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
                .or(self.workspace.as_deref())
            {
                dlg = dlg.set_directory(dir);
            }
            dlg.save_file()
        };
        let Some(path) = path else { return };
        let abs = std::path::absolute(&path).unwrap_or(path);
        let text = self.doc().text.clone();
        let enc = self.doc().encoding;
        match write_file(&abs, &text, enc) {
            Ok(()) => {
                let doc = self.doc_mut();
                doc.path = Some(abs.clone());
                doc.saved = text;
                let p = abs.clone();
                self.push_recent(&p);
                if self.workspace.is_some() {
                    self.refresh_workspace();
                }
                self.toast("已保存");
            }
            Err(e) => self.toast(format!("保存失败：{e}")),
        }
    }
    fn reload_active(&mut self) {
        let Some(path) = self.doc().path.clone() else {
            self.toast("当前文档尚未保存");
            return;
        };
        match read_file(&path) {
            Ok((text, enc)) => {
                let id = self.doc().id;
                let doc = Doc::from_text(id, Some(path), text, enc);
                let i = self.active_index();
                self.docs[i] = doc;
                self.toast("已重新加载");
            }
            Err(e) => self.toast(format!("重新加载失败：{e}")),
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
    fn close_doc(&mut self, i: usize) {
        if i >= self.docs.len() {
            return;
        }
        if self.docs[i].dirty() {
            self.toast("有未保存的改动");
            return;
        }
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
    fn wrap_selection(&mut self, prefix: &str, suffix: &str, placeholder: &str) {
        let doc = self.doc_mut();
        doc.push_undo();
        let range = doc.selection();
        let selected = doc.text[range.clone()].to_string();
        if selected.is_empty() {
            let start = range.start;
            let inner_start = start + prefix.len();
            let inner_end = inner_start + placeholder.len();
            let insert = format!("{prefix}{placeholder}{suffix}");
            doc.text.replace_range(range, &insert);
            doc.anchor = inner_start;
            doc.focus = inner_end;
        } else {
            let insert = format!("{prefix}{selected}{suffix}");
            let range_len = insert.len();
            let start = range.start;
            doc.text.replace_range(range, &insert);
            doc.anchor = start;
            doc.focus = start + range_len;
        }
        doc.revision = doc.revision.saturating_add(1);
        self.scroll_to_caret = true;
    }
    fn insert_at_selection(&mut self, snippet: &str) {
        self.doc_mut().insert_text(snippet);
        self.scroll_to_caret = true;
    }
    fn insert_block_snippet(&mut self, block: &str) {
        let doc = self.doc_mut();
        doc.push_undo();
        let range = doc.selection();
        let start = range.start;
        let before = &doc.text[..start];
        let after = &doc.text[range.end..];
        let lead = if start > 0 && !before.ends_with("\n\n") {
            if before.ends_with('\n') { "\n" } else { "\n\n" }
        } else {
            ""
        };
        let tail = if after.is_empty() || after.starts_with('\n') {
            ""
        } else {
            "\n"
        };
        let insert = format!("{lead}{block}{tail}");
        doc.text.replace_range(range, &insert);
        let pos = start + insert.len();
        doc.anchor = pos;
        doc.focus = pos;
        doc.revision = doc.revision.saturating_add(1);
        self.scroll_to_caret = true;
    }
    fn clipboard_copy(&mut self, cut: bool) {
        let doc = self.doc();
        let range = doc.selection();
        if range.is_empty() {
            return;
        }
        let text = doc.text[range.clone()].to_string();
        if let Ok(mut cb) = arboard::Clipboard::new() {
            let _ = cb.set_text(text);
        }
        if cut {
            let doc = self.doc_mut();
            doc.push_undo();
            doc.text.replace_range(range.clone(), "");
            doc.anchor = range.start;
            doc.focus = range.start;
            doc.revision = doc.revision.saturating_add(1);
        }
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
        let replacement = self.replace.text.clone();
        let matched = self.doc().text[range.clone()].to_string();
        let final_text = if self.preserve_case {
            preserve_case(&replacement, &matched)
        } else {
            replacement
        };
        let doc = self.doc_mut();
        doc.push_undo();
        let start = range.start;
        doc.text.replace_range(range, &final_text);
        doc.anchor = start;
        doc.focus = start;
        doc.revision = doc.revision.saturating_add(1);
        self.toast("已替换");
    }
    fn replace_all(&mut self) {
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
        let replacement = self.replace.text.clone();
        let preserve = self.preserve_case;
        let doc = self.doc_mut();
        doc.push_undo();
        let src = doc.text.clone();
        let mut next = String::with_capacity(src.len());
        let mut last = 0usize;
        for range in &ranges {
            if range.start < last || range.end > src.len() {
                continue;
            }
            next.push_str(&src[last..range.start]);
            let matched = &src[range.clone()];
            if preserve {
                next.push_str(&preserve_case(&replacement, matched));
            } else {
                next.push_str(&replacement);
            }
            last = range.end;
        }
        next.push_str(&src[last..]);
        let count = ranges.len();
        doc.text = next;
        doc.anchor = 0;
        doc.focus = 0;
        doc.revision = doc.revision.saturating_add(1);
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
    let Some(cr) = state.layout.as_ref().and_then(|l| l.caret_rect(state.doc().focus)) else {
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
    should_exit: bool,
    last_title_click: Option<Instant>,
    initial_file: Option<PathBuf>,
    scene_cache: Option<Scene>,
    needs_repaint: bool,
}

impl WindowApp {
    fn new(initial_file: Option<PathBuf>) -> Self {
        Self {
            state: State::new(),
            window: None,
            gpu: None,
            modifiers: ModifiersState::empty(),
            cursor: (0.0, 0.0),
            cursor_physical: (0.0, 0.0),
            should_exit: false,
            last_title_click: None,
            initial_file,
            scene_cache: None,
            needs_repaint: true,
        }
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
            "size-dec" => self.state.prefs.font_size = (self.state.prefs.font_size - 1.0).clamp(11.0, 24.0),
            "size-inc" => self.state.prefs.font_size = (self.state.prefs.font_size + 1.0).clamp(11.0, 24.0),
            "width-dec" => self.state.prefs.width = (self.state.prefs.width - 20.0).clamp(520.0, 1100.0),
            "width-inc" => self.state.prefs.width = (self.state.prefs.width + 20.0).clamp(520.0, 1100.0),
            _ => {}
        }
    }

    fn run_action(&mut self, action: &str) {
        match action {
            "new-file" => self.state.new_file(),
            "new-tab" => self.state.new_tab(),
            "open-file" => self.state.open_file_dialog(),
            "open-folder" => self.state.open_folder_dialog(),
            "save" => self.state.save_active(false),
            "save-as" => self.state.save_active(true),
            "reload-file" => self.state.reload_active(),
            "close-tab" => {
                let i = self.state.active_index();
                self.state.close_doc(i);
            }
            "close-window" => self.should_exit = true,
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
            "bold" => self.state.wrap_selection("**", "**", "粗体文字"),
            "italic" => self.state.wrap_selection("*", "*", "斜体文字"),
            "strike" => self.state.wrap_selection("~~", "~~", "删除线文字"),
            "inline-code" => self.state.wrap_selection("`", "`", "代码"),
            "cut" => self.state.clipboard_copy(true),
            "copy" => self.state.clipboard_copy(false),
            "paste" => self.state.clipboard_paste(),
            "select-all" => {
                let d = self.state.doc_mut();
                d.anchor = 0;
                d.focus = d.text.len();
            }
            "find" => self.state.open_find(false),
            "replace" => self.state.open_find(true),
            "insert-link" => self.state.wrap_selection("[", "](https://)", "链接文字"),
            "insert-table" => self.state.insert_block_snippet("| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |"),
            "insert-hr" => self.state.insert_block_snippet("---"),
            "insert-code" => self.state.insert_block_snippet("```\n\n```"),
            "insert-quote" => self.state.insert_block_snippet("> 引用"),
            "insert-task" => self.state.insert_block_snippet("- [ ] 待办事项"),
            "theme-system" => self.state.theme = ThemeMode::System,
            "theme-light" => self.state.theme = ThemeMode::Light,
            "theme-dark" => self.state.theme = ThemeMode::Dark,
            "mode-wysiwyg" => self.state.mode = Mode::Wysiwyg,
            "mode-reading" => self.state.mode = Mode::Reading,
            "mode-source" => self.state.mode = Mode::Source,
            "outline-prev" | "outline-next" => {
                let Some(lay) = &self.state.layout else { return };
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
                d.anchor = 0;
                d.focus = 0;
                d.scroll_y = 0.0;
            }
            "doc-end" => {
                let len = self.state.doc().text.len();
                let d = self.state.doc_mut();
                d.anchor = len;
                d.focus = len;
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
            self.should_exit = true;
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
                self.state.close_doc(i);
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
        // 查找栏
        if self.state.find_open && self.handle_find_click(p) {
            return;
        }
        // 侧栏
        for (i, r, y) in self.state.hits.outline.clone() {
            if r.hit(p) {
                self.state.outline_active = i;
                let max = self.state.max_scroll();
                self.state.doc_mut().scroll_y = (y - 80.0).clamp(0.0, max);
                return;
            }
        }
        for (i, r) in self.state.hits.workspace_files.clone() {
            if r.hit(p) {
                if let Some(path) = self.state.workspace_files.get(i).cloned() {
                    self.state.open_path(path);
                }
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
        if doc_rect.hit(p) && self.state.mode != Mode::Reading {
            self.state.focus_field = FocusField::Doc;
            self.state.find_menu_open = false;
            if let Some(src) = hit_doc(&self.state, p) {
                let now = Instant::now();
                let double = self
                    .state
                    .last_click
                    .is_some_and(|(t, pos)| now.duration_since(t) < Duration::from_millis(400) && pos == src);
                let shift = self.modifiers.shift_key();
                let doc = self.state.doc_mut();
                if double {
                    let (a, b) = word_range(&doc.text, src);
                    doc.anchor = a;
                    doc.focus = b;
                    self.state.last_click = None;
                } else if shift {
                    doc.focus = src;
                    doc.clamp();
                } else {
                    doc.anchor = src;
                    doc.focus = src;
                }
                self.state.mouse_selecting = true;
            }
        }
    }

    fn handle_key(&mut self, ev: &KeyEvent) {
        if self.state.dialog.is_some() {
            if ev.logical_key == Key::Named(NamedKey::Escape) {
                self.state.dialog = None;
            }
            return;
        }
        let ctrl = self.modifiers.control_key() || self.modifiers.super_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        let key = &ev.logical_key;
        if ctrl {
            let ch = match key {
                Key::Character(s) => Some(s.to_lowercase()),
                Key::Named(NamedKey::Tab) => {
                    let a = if shift { "prev-tab" } else { "next-tab" };
                    self.run_action(a);
                    return;
                }
                _ => None,
            };
            if let Some(ch) = ch {
                match ch.as_str() {
                    "s" => self.run_action(if shift { "save-as" } else { "save" }),
                    "o" => self.run_action(if shift { "open-folder" } else { "open-file" }),
                    "n" => self.run_action("new-file"),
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
                    "i" => self.run_action("italic"),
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
                self.state.doc_mut().delete_backward();
                self.state.scroll_to_caret = true;
            }
            Key::Named(NamedKey::Delete) => {
                self.state.doc_mut().delete_forward();
                self.state.scroll_to_caret = true;
            }
            Key::Named(NamedKey::Enter) => {
                self.state.insert_at_selection("\n");
            }
            Key::Named(NamedKey::Tab) => {
                self.state.insert_at_selection("  ");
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
        let Some(cr) = self.state.layout.as_ref().and_then(|l| l.caret_rect(doc.focus)) else {
            return;
        };
        let screen_x = g.doc_x + cr[0] + 1.0;
        let screen_y = g.doc_top + cr[1] - doc.scroll_y + if dir < 0 { -4.0 } else { cr[3] + 4.0 };
        if let Some(src) = hit_doc(&self.state, (screen_x, screen_y)) {
            let doc = self.state.doc_mut();
            if extend {
                doc.focus = src;
            } else {
                doc.anchor = src;
                doc.focus = src;
            }
            doc.clamp();
            self.state.scroll_to_caret = true;
        }
    }

    fn caret_to_line_edge(&mut self, end: bool, extend: bool) {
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
        if extend {
            doc.focus = pos;
        } else {
            doc.anchor = pos;
            doc.focus = pos;
        }
        doc.clamp();
        self.state.scroll_to_caret = true;
    }

    fn handle_ime(&mut self, ime: Ime) {
        match ime {
            Ime::Enabled => self.state.ime_enabled = true,
            Ime::Disabled => {
                self.state.ime_enabled = false;
                self.state.preedit.clear();
            }
            Ime::Preedit(text, _) => {
                self.state.preedit = text;
            }
            Ime::Commit(text) => {
                self.state.preedit.clear();
                if self.state.dialog.is_some() {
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
                    self.state.insert_at_selection(&text);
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
        }
    }
}

impl ApplicationHandler for WindowApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let mut attrs = Window::default_attributes()
            .with_title(APP_NAME)
            .with_inner_size(LogicalSize::new(1200.0, 820.0))
            .with_min_inner_size(LogicalSize::new(760.0, 480.0))
            .with_decorations(false);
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
            self.state.system_dark = theme == winit::window::Theme::Dark;
        }
        let size = window.inner_size();
        self.state.scale = scale;
        self.state.window_size = (size.width as f32 / scale, size.height as f32 / scale);
        if let Some(path) = self.initial_file.take() {
            self.state.open_path(path);
        }
        let gpu = create_window_gpu(window.clone());
        self.gpu = Some(gpu);
        self.window = Some(window);
        self.needs_repaint = true;
        self.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.clone() else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                let scale = window.scale_factor() as f32;
                self.state.scale = scale;
                self.state.window_size = (size.width as f32 / scale, size.height as f32 / scale);
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.invalidate();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let scale = scale_factor as f32;
                self.state.scale = scale;
                let size = window.inner_size();
                self.state.window_size = (size.width as f32 / scale, size.height as f32 / scale);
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
                            doc.focus = src;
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

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.should_exit {
            event_loop.exit();
        }
        event_loop.set_control_flow(ControlFlow::Wait);
    }
}

fn run_window(initial_file: Option<PathBuf>) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    let mut app = WindowApp::new(initial_file);
    event_loop.run_app(&mut app).map_err(|e| e.to_string())
}

fn parse_size(s: &str) -> Option<(f32, f32)> {
    let (a, b) = s.split_once('x').or_else(|| s.split_once('X'))?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn run_snapshot(scene_name: &str, size: (f32, f32), scale: f32, out: &str) -> Result<(), String> {
    let mut gpu = create_headless_gpu();
    let mut state = State::new();
    apply_scene(&mut state, scene_name);
    state.window_size = size;
    state.scale = scale;
    state.rebuild_layout(&mut gpu.font_system);
    if scene_name == "table" {
        if let Some(y) = state
            .layout
            .as_ref()
            .and_then(|l| l.outline.iter().find(|h| h.title.contains("表格")).map(|h| h.y))
        {
            state.doc_mut().scroll_y = (y - 80.0).max(0.0);
        }
    }
    if scene_name == "code" {
        if let Some(y) = state
            .layout
            .as_ref()
            .and_then(|l| l.outline.iter().find(|h| h.title.contains("围栏代码块")).map(|h| h.y))
        {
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
    // 2) 点击后该块成为 active 并展开
    s.doc_mut().anchor = hit;
    s.doc_mut().focus = hit;
    s.rebuild_layout(&mut gpu.font_system);
    let active_bi = active_block_at(&s.doc().text, hit).unwrap_or(0);
    let active = s.layout.as_ref().and_then(|l| l.blocks.get(active_bi)).ok_or("no active block")?;
    if !active.active {
        return Err("active block not expanded".into());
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
    s.mode = Mode::Source;
    s.rebuild_layout(&mut gpu.font_system);
    if s.layout.as_ref().map(|l| l.blocks.len()).unwrap_or(0) != 1 {
        return Err("source layout should have 1 block".into());
    }
    println!("selftest ok: hit={hit} block={target_bi} find={} ", ranges.len());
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
    if selftest {
        if let Err(e) = run_selftest() {
            eprintln!("selftest failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(out) = snap {
        if let Err(e) = run_snapshot(&scene, size, scale, &out) {
            eprintln!("snapshot failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = run_window(file) {
        eprintln!("window failed: {e}");
        std::process::exit(1);
    }
}
