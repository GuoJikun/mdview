//! mdview × Rune：用 Rune 原生 GPU UI 复刻 mdview 桌面端界面。
//!
//! 界面按 mdview Web 前端（Vue 外壳 + app.css）复刻：
//! - 30px 自绘标题栏：Logo、文件/编辑/插入/选择/视图/转到/帮助菜单、居中标题、窗口按钮
//! - 多标签栏（只在多标签时出现）
//! - 左侧 232px 大纲侧栏（打开工作区时上方叠加文件树与工作区搜索）
//! - 纯白 / GitHub 深色正文区：所见即所得（Markdown 渲染）、阅读、源码三种视图
//! - 底部 29px 等宽状态栏（仅所见即所得视图）：块 / 字数 / 停靠点 / 列 / 修订 / 表格工具
//! - 右上角浮动查找替换栏（Ctrl+F / Ctrl+H），支持大小写、全词、正则、保留大小写、选区查找
//! - 空文档卡片、Toast、偏好设置 / 快捷键 / 关于弹窗
//! - 文件读写：UTF-8 / UTF-8 BOM / GB18030，原子保存，单文件 HTML 导出

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use encoding_rs::GB18030;
use regex::RegexBuilder;
use rune::{
    AppSpec, Color, Cx, El, Family, FileDialogOptions, Key, KeyEvent, ScrollSpec, TextEdit,
    TextStyle, Tx, col, el, row, text, text_input,
};
use rune_kit::markdown::{Highlight, ListMarker, MarkdownStyle};
use rune_kit::{Kit, Markdown, Palette, Radius, TextArea, TextAreaMetrics, Type};

const APP_NAME: &str = "mdview";
const MAX_WORKSPACE_FILES: usize = 500;
const TITLE_H: f32 = 30.0;
const TAB_H: f32 = 34.0;
const OUTLINE_W: f32 = 232.0;
const BAR_H: f32 = 29.0;

// ---- 状态类型 --------------------------------------------------------------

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
enum Skin {
    Macos,
    Hyperos,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FontChoice {
    System,
    Serif,
    Mono,
}

impl FontChoice {
    fn label(self) -> &'static str {
        match self {
            FontChoice::System => "系统无衬线",
            FontChoice::Serif => "衬线（宋体类）",
            FontChoice::Mono => "等宽",
        }
    }
}

#[derive(Clone, Copy)]
struct Prefs {
    font: FontChoice,
    font_size: f32,
    width: f32,
    indent: usize,
    startup_view: Mode,
    auto_save: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            font: FontChoice::System,
            font_size: 14.0,
            width: 780.0,
            indent: 2,
            startup_view: Mode::Wysiwyg,
            auto_save: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogKind {
    Settings,
    Shortcuts,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuId {
    File,
    Edit,
    Insert,
    Selection,
    View,
    Go,
    Help,
}

const MENU_ORDER: [MenuId; 7] = [
    MenuId::File,
    MenuId::Edit,
    MenuId::Insert,
    MenuId::Selection,
    MenuId::View,
    MenuId::Go,
    MenuId::Help,
];

struct Doc {
    id: u64,
    path: Option<PathBuf>,
    edit: TextEdit,
    saved: String,
    encoding: Enc,
}

impl Doc {
    fn untitled(id: u64) -> Self {
        Self {
            id,
            path: None,
            edit: TextEdit::default(),
            saved: String::new(),
            encoding: Enc::Utf8,
        }
    }

    fn from_text(id: u64, path: Option<PathBuf>, content: String, encoding: Enc) -> Self {
        let mut edit = TextEdit::default();
        edit.replace_text(content.clone());
        edit.set_caret(0);
        Self {
            id,
            path,
            edit,
            saved: content,
            encoding,
        }
    }

    fn dirty(&self) -> bool {
        self.edit.text != self.saved
    }

    fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名".to_string())
    }

    fn pristine(&self) -> bool {
        self.path.is_none() && !self.dirty() && self.edit.text.is_empty()
    }
}

#[derive(Clone)]
struct Heading {
    level: u8,
    title: String,
    byte: usize,
    key: String,
}

struct TreeEntry {
    path: PathBuf,
    name: String,
    depth: usize,
    is_dir: bool,
    expanded: bool,
}

struct Hit {
    path: PathBuf,
    line: usize,
    text: String,
}

struct State {
    docs: Vec<Doc>,
    active: usize,
    next_id: u64,
    mode: Mode,
    theme: ThemeMode,
    skin: Skin,
    prefs: Prefs,

    menu_open: Option<MenuId>,
    sub_open: Option<usize>,
    dialog: Option<DialogKind>,

    find_open: bool,
    replace_open: bool,
    find_menu_open: bool,
    find: TextEdit,
    replace: TextEdit,
    case_sensitive: bool,
    whole_word: bool,
    regex_mode: bool,
    preserve_case: bool,
    in_selection: bool,
    find_scope: Option<Range<usize>>,
    match_cursor: usize,

    workspace: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    tree: Vec<TreeEntry>,
    ws_search: TextEdit,
    ws_case: bool,
    ws_hits: Vec<Hit>,

    outline: Vec<Heading>,
    outline_active: usize,

    recent: Vec<PathBuf>,
    toast: String,
    revision: u64,
    auto_update: bool,
}

impl Default for State {
    fn default() -> Self {
        let mut state = Self {
            docs: Vec::new(),
            active: 0,
            next_id: 1,
            mode: Mode::Wysiwyg,
            theme: ThemeMode::System,
            skin: Skin::Macos,
            prefs: Prefs::default(),
            menu_open: None,
            sub_open: None,
            dialog: None,
            find_open: false,
            replace_open: false,
            find_menu_open: false,
            find: TextEdit::default(),
            replace: TextEdit::default(),
            case_sensitive: false,
            whole_word: false,
            regex_mode: false,
            preserve_case: false,
            in_selection: false,
            find_scope: None,
            match_cursor: 0,
            workspace: None,
            expanded: HashSet::new(),
            tree: Vec::new(),
            ws_search: TextEdit::default(),
            ws_case: false,
            ws_hits: Vec::new(),
            outline: Vec::new(),
            outline_active: 0,
            recent: Vec::new(),
            toast: String::new(),
            revision: 0,
            auto_update: false,
        };
        let id = state.alloc_id();
        state.docs.push(Doc::untitled(id));
        state
    }
}

fn base_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

impl State {
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn active_index(&self) -> usize {
        self.active.min(self.docs.len().saturating_sub(1))
    }

    fn active_doc(&self) -> &Doc {
        &self.docs[self.active_index()]
    }

    fn active_doc_mut(&mut self) -> &mut Doc {
        let i = self.active_index();
        &mut self.docs[i]
    }

    fn window_title(&self) -> String {
        let doc = self.active_doc();
        let mark = if doc.dirty() { " ●" } else { "" };
        format!("{}{} — {}", doc.name(), mark, APP_NAME)
    }

    fn set_native_title(&self, tx: &mut Tx) {
        tx.set_title(self.window_title());
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = msg.into();
    }

    fn sync_outline(&mut self) {
        self.outline = parse_outline(&self.active_doc().edit.text);
        if self.outline_active >= self.outline.len() {
            self.outline_active = 0;
        }
    }

    fn doc_changed(&mut self, tx: &mut Tx) {
        self.revision = self.revision.saturating_add(1);
        self.sync_outline();
        self.set_native_title(tx);
    }

    fn push_recent(&mut self, path: &Path) {
        self.recent.retain(|p| !same_path(p, path));
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(10);
    }

    fn open_path(&mut self, path: PathBuf, tx: &mut Tx) {
        let abs = std::path::absolute(&path).unwrap_or(path);
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| d.path.as_deref().is_some_and(|p| same_path(p, &abs)))
        {
            self.active = i;
            self.match_cursor = 0;
            self.sync_outline();
            self.outline_active = 0;
            self.set_native_title(tx);
            self.toast(format!("已打开：{}", base_name(&abs)));
            return;
        }
        match read_file(&abs) {
            Ok((content, enc)) => {
                let id = self.alloc_id();
                let doc = Doc::from_text(id, Some(abs.clone()), content, enc);
                if self.active_doc().pristine() {
                    let ai = self.active_index();
                    self.docs[ai] = doc;
                } else {
                    self.docs.push(doc);
                    self.active = self.docs.len() - 1;
                }
                self.match_cursor = 0;
                self.outline_active = 0;
                self.revision = 0;
                self.sync_outline();
                self.set_native_title(tx);
                self.push_recent(&abs);
                self.toast("已打开文件");
                if let Some(ws) = &self.workspace {
                    if abs.starts_with(ws) {
                        self.refresh_tree();
                    }
                }
            }
            Err(err) => self.toast(format!("打开文件失败：{err}")),
        }
    }

    fn open_dialog(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "打开 Markdown 文件".to_string(),
            ..Default::default()
        }
        .filter("Markdown", &["md", "markdown", "txt"]);
        tx.open_file(options, |s: &mut State, result, tx| match result {
            Ok(Some(path)) => s.open_path(path, tx),
            Ok(None) => {}
            Err(err) => s.toast(format!("打开文件失败：{err}")),
        });
    }

    fn open_folder_dialog(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "打开文件夹（作为工作区）".to_string(),
            ..Default::default()
        };
        tx.open_folder(options, |s: &mut State, result, tx| match result {
            Ok(Some(dir)) => {
                s.workspace = Some(dir.clone());
                s.expanded.clear();
                s.ws_hits.clear();
                s.refresh_tree();
                s.toast(format!("已打开：{}", dir.display()));
                s.set_native_title(tx);
            }
            Ok(None) => {}
            Err(err) => s.toast(format!("打不开目录：{err}")),
        });
    }

    fn refresh_tree(&mut self) {
        let Some(root) = self.workspace.clone() else {
            self.tree.clear();
            return;
        };
        let mut out = Vec::new();
        walk_tree(&root, 0, &self.expanded, &mut out);
        self.tree = out;
        self.refresh_ws_hits();
    }

    fn refresh_ws_hits(&mut self) {
        let query = self.ws_search.text.trim().to_string();
        self.ws_hits.clear();
        if query.is_empty() {
            return;
        }
        let Some(root) = self.workspace.clone() else {
            return;
        };
        let mut files = Vec::new();
        collect_markdown(&root, &mut files, 0);
        files.sort();
        let needle = if self.ws_case {
            query.clone()
        } else {
            query.to_lowercase()
        };
        'files: for path in files {
            let Ok((content, _)) = read_file(&path) else {
                continue;
            };
            for (i, line) in content.lines().enumerate() {
                let hay = if self.ws_case {
                    line.to_string()
                } else {
                    line.to_lowercase()
                };
                if hay.contains(&needle) {
                    self.ws_hits.push(Hit {
                        path: path.clone(),
                        line: i,
                        text: line.trim().chars().take(120).collect(),
                    });
                    if self.ws_hits.len() >= 120 {
                        break 'files;
                    }
                }
            }
        }
    }

    fn open_hit(&mut self, index: usize, tx: &mut Tx) {
        let Some((path, line)) = self
            .ws_hits
            .get(index)
            .map(|h| (h.path.clone(), h.line))
        else {
            return;
        };
        self.open_path(path, tx);
        let text = self.active_doc().edit.text.clone();
        let mut offset = 0usize;
        for (i, raw) in text.split_inclusive('\n').enumerate() {
            if i == line {
                break;
            }
            offset += raw.len();
        }
        let doc = self.active_doc_mut();
        doc.edit.set_caret(offset.min(doc.edit.text.len()));
    }

    fn new_doc(&mut self, tx: &mut Tx) {
        if self.active_doc().pristine() {
            self.toast("已新建文档");
            return;
        }
        let id = self.alloc_id();
        self.docs.push(Doc::untitled(id));
        self.active = self.docs.len() - 1;
        self.match_cursor = 0;
        self.revision = 0;
        self.outline.clear();
        self.outline_active = 0;
        self.set_native_title(tx);
        self.toast("已新建文档");
    }

    fn switch_doc(&mut self, index: usize, tx: &mut Tx) {
        if index >= self.docs.len() || index == self.active {
            return;
        }
        self.active = index;
        self.match_cursor = 0;
        self.outline_active = 0;
        self.sync_outline();
        self.set_native_title(tx);
    }

    fn close_doc(&mut self, index: usize, tx: &mut Tx) {
        if index >= self.docs.len() {
            return;
        }
        if self.docs[index].dirty() {
            self.toast("有未保存的改动");
            return;
        }
        if self.docs.len() == 1 {
            let id = self.alloc_id();
            self.docs[0] = Doc::untitled(id);
            self.active = 0;
            self.outline.clear();
            self.outline_active = 0;
            self.match_cursor = 0;
            self.revision = 0;
            self.set_native_title(tx);
            return;
        }
        self.docs.remove(index);
        if self.active >= self.docs.len() {
            self.active = self.docs.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
        self.match_cursor = 0;
        self.sync_outline();
        self.set_native_title(tx);
    }

    fn close_active(&mut self, tx: &mut Tx) {
        let i = self.active_index();
        self.close_doc(i, tx);
    }

    fn save(&mut self, tx: &mut Tx) {
        let Some(path) = self.active_doc().path.clone() else {
            self.save_as(tx);
            return;
        };
        self.write_active_to(path, tx);
    }

    fn save_as(&mut self, tx: &mut Tx) {
        let doc = self.active_doc();
        let suggested = doc
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名.md".to_string());
        let mut options = FileDialogOptions {
            title: "保存 Markdown 文件".to_string(),
            file_name: Some(suggested),
            ..Default::default()
        }
        .filter("Markdown", &["md", "markdown"]);
        if let Some(dir) = doc.path.as_ref().and_then(|p| p.parent()) {
            options.directory = Some(dir.to_path_buf());
        } else if let Some(ws) = &self.workspace {
            options.directory = Some(ws.clone());
        }
        tx.save_file(options, |s: &mut State, result, tx| match result {
            Ok(Some(path)) => s.write_active_to(path, tx),
            Ok(None) => {}
            Err(err) => s.toast(format!("保存对话框打不开：{err}")),
        });
    }

    fn new_file_dialog(&mut self, tx: &mut Tx) {
        let mut options = FileDialogOptions {
            title: "新建 Markdown 文件".to_string(),
            file_name: Some("未命名.md".to_string()),
            ..Default::default()
        }
        .filter("Markdown", &["md", "markdown"]);
        if let Some(ws) = &self.workspace {
            options.directory = Some(ws.clone());
        }
        tx.save_file(options, |s: &mut State, result, tx| match result {
            Ok(Some(path)) => match write_file(&path, "", Enc::Utf8) {
                Ok(()) => {
                    s.refresh_tree();
                    s.open_path(path, tx);
                }
                Err(err) => s.toast(format!("新建失败：{err}")),
            },
            Ok(None) => {}
            Err(err) => s.toast(format!("新建失败：{err}")),
        });
    }

    fn write_active_to(&mut self, path: PathBuf, tx: &mut Tx) {
        let abs = std::path::absolute(&path).unwrap_or(path);
        let text = self.active_doc().edit.text.clone();
        let encoding = self.active_doc().encoding;
        match write_file(&abs, &text, encoding) {
            Ok(()) => {
                let doc = self.active_doc_mut();
                doc.path = Some(abs.clone());
                doc.saved = text;
                self.push_recent(&abs);
                self.set_native_title(tx);
                self.toast("已保存");
                if self.workspace.is_some() {
                    self.refresh_tree();
                }
            }
            Err(err) => self.toast(format!("保存失败：{err}")),
        }
    }

    fn reload_active(&mut self, tx: &mut Tx) {
        let Some(path) = self.active_doc().path.clone() else {
            self.toast("当前文档尚未保存");
            return;
        };
        match read_file(&path) {
            Ok((text, enc)) => {
                let id = self.active_doc().id;
                let doc = Doc::from_text(id, Some(path), text, enc);
                let i = self.active_index();
                self.docs[i] = doc;
                self.revision = 0;
                self.match_cursor = 0;
                self.sync_outline();
                self.set_native_title(tx);
                self.toast("已重新加载");
            }
            Err(err) => self.toast(format!("重新加载失败：{err}")),
        }
    }

    fn export_html(&mut self, tx: &mut Tx) {
        let doc = self.active_doc();
        let stem = doc
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名".to_string());
        let dir = doc.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
        let mut options = FileDialogOptions {
            title: "导出 HTML".to_string(),
            file_name: Some(format!("{stem}.html")),
            ..Default::default()
        }
        .filter("HTML", &["html"]);
        if let Some(dir) = dir {
            options.directory = Some(dir);
        }
        tx.save_file(options, |s: &mut State, result, _tx| match result {
            Ok(Some(path)) => {
                let title = s.active_doc().name();
                let html = export_page(&title, &s.active_doc().edit.text);
                match write_file(&path, &html, Enc::Utf8) {
                    Ok(()) => s.toast(format!("已导出：{}", path.display())),
                    Err(err) => s.toast(format!("导出失败：{err}")),
                }
            }
            Ok(None) => {}
            Err(err) => s.toast(format!("导出失败：{err}")),
        });
    }

    // ---- 编辑操作 ----

    fn wrap_selection(&mut self, prefix: &str, suffix: &str, placeholder: &str, tx: &mut Tx) {
        let doc = self.active_doc_mut();
        let (a, b) = doc.edit.range();
        let selected = doc.edit.text.get(a..b).unwrap_or("").to_string();
        let was_empty = selected.is_empty();
        let inner = if was_empty {
            placeholder.to_string()
        } else {
            selected
        };
        let replacement_len = prefix.len() + inner.len() + suffix.len();
        doc.edit.set_selection(a, b);
        doc.edit.insert(&format!("{prefix}{inner}{suffix}"));
        let start = a + prefix.len();
        if was_empty {
            doc.edit.set_selection(start, start + inner.len());
        } else {
            doc.edit.set_caret(a + replacement_len);
        }
        self.doc_changed(tx);
    }

    fn insert_at_caret(&mut self, snippet: &str, tx: &mut Tx) {
        let doc = self.active_doc_mut();
        let (a, b) = doc.edit.range();
        doc.edit.set_selection(a, b);
        doc.edit.insert(snippet);
        self.doc_changed(tx);
    }

    fn insert_block(&mut self, block: &str, tx: &mut Tx) {
        let doc = self.active_doc_mut();
        let text = doc.edit.text.clone();
        let (_, b) = doc.edit.range();
        let needs_lead = b > 0 && !text[..b.min(text.len())].ends_with("\n\n");
        let needs_tail = b < text.len() && !text[b..].starts_with('\n');
        let insert = format!(
            "{}{}{}",
            if needs_lead { "\n\n" } else { "" },
            block,
            if needs_tail { "\n" } else { "" }
        );
        doc.edit.set_selection(b, b);
        doc.edit.insert(&insert);
        let caret = b + insert.len();
        doc.edit.set_caret(caret);
        self.doc_changed(tx);
    }

    fn insert_image_dialog(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "插入图片".to_string(),
            ..Default::default()
        }
        .filter("图片", &["png", "jpg", "jpeg", "gif", "webp"]);
        tx.open_file(options, |s: &mut State, result, tx| match result {
            Ok(Some(path)) => s.insert_image_path(path, tx),
            Ok(None) => {}
            Err(err) => s.toast(format!("插入图片失败：{err}")),
        });
    }

    fn insert_image_path(&mut self, src: PathBuf, tx: &mut Tx) {
        let doc = self.active_doc();
        let alt = src
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "图片".to_string());
        let target = if let Some(parent) = doc.path.as_ref().and_then(|p| p.parent()) {
            let assets = parent.join("assets");
            let _ = fs::create_dir_all(&assets);
            let name = unique_asset_name(&assets, &src);
            let dst = assets.join(&name);
            match fs::copy(&src, &dst) {
                Ok(_) => format!("assets/{name}"),
                Err(_) => src.to_string_lossy().replace('\\', "/"),
            }
        } else {
            src.to_string_lossy().replace('\\', "/")
        };
        let snippet = format!("![{alt}]({target})");
        self.insert_at_caret(&snippet, tx);
    }

    fn selected_text(&self) -> String {
        let doc = self.active_doc();
        let (a, b) = doc.edit.range();
        doc.edit.text.get(a..b).unwrap_or("").to_string()
    }

    fn cut_selection(&mut self, tx: &mut Tx) {
        let (a, b) = self.active_doc().edit.range();
        if a == b {
            return;
        }
        let text = self.selected_text();
        tx.copy(text);
        let doc = self.active_doc_mut();
        doc.edit.set_selection(a, b);
        doc.edit.insert("");
        self.doc_changed(tx);
    }

    fn copy_selection(&mut self, tx: &mut Tx) {
        let text = self.selected_text();
        if !text.is_empty() {
            tx.copy(text);
            self.toast("已复制");
        } else {
            self.toast("请先在源码视图里选中文字");
        }
    }

    fn select_all(&mut self, tx: &mut Tx) {
        let doc = self.active_doc_mut();
        let len = doc.edit.text.len();
        doc.edit.set_selection(0, len);
        self.toast("已全选");
        let _ = tx;
    }

    fn line_home(&mut self, tx: &mut Tx) {
        let doc = self.active_doc_mut();
        let caret = doc.edit.range().0;
        let before = &doc.edit.text[..caret.min(doc.edit.text.len())];
        let start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
        doc.edit.set_caret(start);
        let _ = tx;
    }

    fn line_end(&mut self, tx: &mut Tx) {
        let doc = self.active_doc_mut();
        let caret = doc.edit.range().0.min(doc.edit.text.len());
        let after = &doc.edit.text[caret..];
        let end = after.find('\n').map(|i| caret + i).unwrap_or(doc.edit.text.len());
        doc.edit.set_caret(end);
        let _ = tx;
    }

    // ---- 查找替换 ----

    fn find_ranges(&self) -> Result<Vec<Range<usize>>, ()> {
        let query = self.find.text.as_str();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let text = &self.active_doc().edit.text;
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

    fn open_find(&mut self, replace: bool, tx: &mut Tx) {
        self.find_open = true;
        self.replace_open = replace;
        self.find_menu_open = false;
        self.dialog = None;
        self.menu_open = None;
        tx.focus_when_shown("find-input", false);
    }

    fn close_find(&mut self) {
        self.find_open = false;
        self.replace_open = false;
        self.find_menu_open = false;
        self.find_scope = None;
    }

    fn jump_match(&mut self, forward: bool, tx: &mut Tx) {
        let ranges = match self.find_ranges() {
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
            let doc = self.active_doc_mut();
            doc.edit.set_selection(range.start, range.end);
        } else {
            tx.scroll_into_view(Markdown::highlight_key(i));
        }
        let _ = &ranges;
        self.toast(format!("匹配 {}/{}", i + 1, n));
    }

    fn replace_one(&mut self, tx: &mut Tx) {
        let ranges = match self.find_ranges() {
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
        let matched = self
            .active_doc()
            .edit
            .text
            .get(range.clone())
            .unwrap_or("")
            .to_string();
        let final_text = if self.preserve_case {
            preserve_case(&replacement, &matched)
        } else {
            replacement
        };
        let doc = self.active_doc_mut();
        let mut next = String::with_capacity(doc.edit.text.len() + final_text.len());
        next.push_str(&doc.edit.text[..range.start]);
        next.push_str(&final_text);
        next.push_str(&doc.edit.text[range.end..]);
        doc.edit.replace_text_recorded(next);
        self.doc_changed(tx);
        self.toast("已替换");
    }

    fn replace_all(&mut self, tx: &mut Tx) {
        let ranges = match self.find_ranges() {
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
        let doc = self.active_doc_mut();
        let src = doc.edit.text.clone();
        let mut next = String::with_capacity(src.len());
        let mut last = 0usize;
        for range in &ranges {
            if range.start < last || range.end > src.len() {
                continue;
            }
            next.push_str(&src[last..range.start]);
            let matched = src.get(range.clone()).unwrap_or("");
            if preserve {
                next.push_str(&preserve_case(&replacement, matched));
            } else {
                next.push_str(&replacement);
            }
            last = range.end;
        }
        next.push_str(&src[last..]);
        let count = ranges.len();
        doc.edit.replace_text_recorded(next);
        self.match_cursor = 0;
        self.doc_changed(tx);
        self.toast(format!("已替换 {count} 处"));
    }

    fn toggle_in_selection(&mut self) {
        if self.in_selection {
            self.in_selection = false;
            self.find_scope = None;
            return;
        }
        let (a, b) = self.active_doc().edit.range();
        if a == b {
            self.toast("先在正文里选中一段，才能只在选区内查找");
            return;
        }
        self.in_selection = true;
        self.find_scope = Some(a..b);
        self.match_cursor = 0;
    }

    fn effective_dark(&self, system_dark: bool) -> bool {
        match self.theme {
            ThemeMode::System => system_dark,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    }

}

// ---- 菜单数据 --------------------------------------------------------------

#[derive(Clone, Copy)]
enum Mark {
    None,
    Dot(fn(&State) -> bool),
    Check(fn(&State) -> bool),
}

#[derive(Clone, Copy)]
enum SubKind {
    Recent,
    Skin,
    Theme,
}

#[derive(Clone, Copy)]
struct MenuItem {
    label: &'static str,
    acc: &'static str,
    action: &'static str,
    mark: Mark,
    danger: bool,
    sub: Option<SubKind>,
    sep: bool,
}

const fn item(label: &'static str, acc: &'static str, action: &'static str) -> MenuItem {
    MenuItem {
        label,
        acc,
        action,
        mark: Mark::None,
        danger: false,
        sub: None,
        sep: false,
    }
}

const SEP: MenuItem = MenuItem {
    label: "",
    acc: "",
    action: "",
    mark: Mark::None,
    danger: false,
    sub: None,
    sep: true,
};

fn menu_label(menu: MenuId) -> &'static str {
    match menu {
        MenuId::File => "文件",
        MenuId::Edit => "编辑",
        MenuId::Insert => "插入",
        MenuId::Selection => "选择",
        MenuId::View => "视图",
        MenuId::Go => "转到",
        MenuId::Help => "帮助",
    }
}

fn menu_items(menu: MenuId) -> Vec<MenuItem> {
    match menu {
        MenuId::File => vec![
            item("新建", "Ctrl+N", "new-file"),
            item("新建标签页", "Ctrl+T", "new-tab"),
            item("新建窗口", "Ctrl+Shift+N", "new-window"),
            item("打开文件…", "Ctrl+O", "open-file"),
            item("打开文件夹…", "Ctrl+Shift+O", "open-folder"),
            MenuItem {
                sub: Some(SubKind::Recent),
                ..item("最近打开", "", "")
            },
            SEP,
            item("重新加载", "Ctrl+R", "reload-file"),
            SEP,
            item("保存", "Ctrl+S", "save"),
            item("另存为…", "Ctrl+Shift+S", "save-as"),
            item("导出 HTML…", "", "export-html"),
            SEP,
            item("偏好设置…", "Ctrl+,", "settings"),
            SEP,
            item("关闭标签页", "Ctrl+W", "close-tab"),
            MenuItem {
                danger: true,
                ..item("关闭窗口", "Alt+F4", "close-window")
            },
        ],
        MenuId::Edit => vec![
            item("撤销", "Ctrl+Z", "undo"),
            item("重做", "Ctrl+Y", "redo"),
            SEP,
            item("加粗", "Ctrl+B", "bold"),
            item("斜体", "Ctrl+I", "italic"),
            item("删除线", "Ctrl+Shift+X", "strike"),
            item("行内代码", "Ctrl+E", "inline-code"),
            SEP,
            item("剪切", "Ctrl+X", "cut"),
            item("复制", "Ctrl+C", "copy"),
            item("粘贴", "Ctrl+V", "paste"),
            SEP,
            item("全选", "Ctrl+A", "select-all"),
            SEP,
            item("查找…", "Ctrl+F", "find"),
            item("替换…", "Ctrl+H", "replace"),
        ],
        MenuId::Insert => vec![
            item("图片…", "Ctrl+Shift+I", "insert-image"),
            item("链接…", "Ctrl+K", "insert-link"),
            SEP,
            item("表格", "", "insert-table"),
            item("分隔线", "", "insert-hr"),
            SEP,
            item("代码块", "", "insert-code"),
            item("引用", "", "insert-quote"),
            item("任务列表", "", "insert-task"),
        ],
        MenuId::Selection => vec![
            item("全选", "Ctrl+A", "select-all"),
            SEP,
            item("行首", "Home", "line-home"),
            item("行尾", "End", "line-end"),
        ],
        MenuId::View => vec![
            MenuItem {
                sub: Some(SubKind::Skin),
                ..item("外观", "", "")
            },
            MenuItem {
                sub: Some(SubKind::Theme),
                ..item("主题", "", "")
            },
            SEP,
            MenuItem {
                mark: Mark::Dot(|s| s.mode == Mode::Wysiwyg),
                ..item("所见即所得", "Ctrl+1", "mode-wysiwyg")
            },
            MenuItem {
                mark: Mark::Dot(|s| s.mode == Mode::Reading),
                ..item("阅读视图", "Ctrl+2", "mode-reading")
            },
            MenuItem {
                mark: Mark::Dot(|s| s.mode == Mode::Source),
                ..item("源码视图", "Ctrl+3", "mode-source")
            },
        ],
        MenuId::Go => vec![
            item("上一个标题", "", "outline-prev"),
            item("下一个标题", "", "outline-next"),
            SEP,
            item("文档开头", "Ctrl+Home", "doc-start"),
            item("文档结尾", "Ctrl+End", "doc-end"),
            SEP,
            item("上一个标签页", "Ctrl+Shift+Tab", "prev-tab"),
            item("下一个标签页", "Ctrl+Tab", "next-tab"),
        ],
        MenuId::Help => vec![
            item("键盘快捷键", "Ctrl+/", "shortcuts"),
            SEP,
            item("打开日志目录", "", "open-logs"),
            item("打开备份目录", "", "open-backups"),
            SEP,
            item("检查更新…", "", "update"),
            MenuItem {
                mark: Mark::Check(|s| s.auto_update),
                ..item("启动时检查更新", "", "auto-update")
            },
            SEP,
            item("关于", "", "about"),
        ],
    }
}

fn menu_anchor_x(menu: MenuId) -> f32 {
    let idx = MENU_ORDER.iter().position(|m| *m == menu).unwrap_or(0) as f32;
    36.0 + idx * 42.0
}

struct SubMenuItem {
    label: String,
    action: String,
    mark: Option<char>,
    checked: bool,
    sep: bool,
    danger: bool,
}

fn submenu_items(kind: SubKind, s: &State) -> Vec<SubMenuItem> {
    let plain = |label: &str, action: &str| SubMenuItem {
        label: label.to_string(),
        action: action.to_string(),
        mark: None,
        checked: false,
        sep: false,
        danger: false,
    };
    let marked = |label: &str, action: &str, checked: bool| SubMenuItem {
        label: label.to_string(),
        action: action.to_string(),
        mark: Some('●'),
        checked,
        sep: false,
        danger: false,
    };
    match kind {
        SubKind::Recent => {
            let mut out = Vec::new();
            if s.recent.is_empty() {
                out.push(plain("（暂无）", ""));
            } else {
                for (i, path) in s.recent.iter().enumerate() {
                    out.push(plain(&base_name(path), &format!("recent:{i}")));
                }
                out.push(SubMenuItem {
                    label: String::new(),
                    action: String::new(),
                    mark: None,
                    checked: false,
                    sep: true,
                    danger: false,
                });
                out.push(plain("清除记录", "recent-clear"));
            }
            out
        }
        SubKind::Skin => vec![
            marked("HyperOS 4.0", "skin-hyperos", s.skin == Skin::Hyperos),
            marked("macOS · Mica", "skin-macos", s.skin == Skin::Macos),
        ],
        SubKind::Theme => vec![
            marked("跟随系统", "theme-system", s.theme == ThemeMode::System),
            marked("亮色", "theme-light", s.theme == ThemeMode::Light),
            marked("暗色", "theme-dark", s.theme == ThemeMode::Dark),
        ],
    }
}

// ---- 主题色板 --------------------------------------------------------------

#[derive(Clone, Copy)]
struct Ui {
    dark: bool,
    bg: Color,
    fg: Color,
    muted: Color,
    faint: Color,
    border: Color,
    code_bg: Color,
    inline_code_bg: Color,
    quote_border: Color,
    link: Color,
    rule: Color,
    sel: Color,
    bar_bg: Color,
    toast_bg: Color,
    toast_fg: Color,
    outline_bg: Color,
    outline_hover: Color,
    outline_active_bg: Color,
    outline_active_fg: Color,
    outline_border: Color,
    chrome: Color,
    hairline: Color,
    control: Color,
    text: Color,
    text2: Color,
    text3: Color,
    icon: Color,
    accent: Color,
    accent_soft: Color,
    hover: Color,
    press: Color,
    danger: Color,
    tile_border: Color,
    tb_close_hover: Color,
    find_hit: Color,
    find_current: Color,
    shadow: Color,
}

fn rgb(hex: u32) -> Color {
    Color::srgb(hex)
}

fn rgba(hex: u32, a: f32) -> Color {
    Color::srgb(hex).alpha(a)
}

fn ui_theme(dark: bool, _skin: Skin) -> Ui {
    if dark {
        Ui {
            dark,
            bg: rgb(0x0d1117),
            fg: rgb(0xe6edf3),
            muted: rgb(0x8b949e),
            faint: rgb(0x6e7681),
            border: rgb(0x30363d),
            code_bg: rgb(0x161b22),
            inline_code_bg: rgb(0x21262d),
            quote_border: rgb(0x3d444d),
            link: rgb(0x58a6ff),
            rule: rgb(0x484f58),
            sel: rgba(0x58a6ff, 0.25),
            bar_bg: rgb(0x0d1117).alpha(0.94),
            toast_bg: rgb(0x30363d).alpha(0.95),
            toast_fg: rgb(0xe6edf3),
            outline_bg: rgb(0x161b22),
            outline_hover: rgb(0x21262d),
            outline_active_bg: rgba(0x1f6feb, 0.20),
            outline_active_fg: rgb(0x58a6ff),
            outline_border: rgb(0x30363d),
            chrome: rgb(0x2a2a2d),
            hairline: rgb(0x3a3a3d),
            control: rgb(0x3a3a3d),
            text: rgb(0xf5f5f7),
            text2: rgb(0xa1a1a6),
            text3: rgb(0x7c7c82),
            icon: rgb(0xd3d3d9),
            accent: rgb(0x0a84ff),
            accent_soft: rgba(0x0a84ff, 0.20),
            hover: rgba(0xffffff, 0.07),
            press: rgba(0xffffff, 0.13),
            danger: rgb(0xff6961),
            tile_border: rgba(0xffffff, 0.07),
            tb_close_hover: rgb(0xc42b1c),
            find_hit: rgba(0xd29922, 0.38),
            find_current: rgba(0xffa657, 0.55),
            shadow: rgba(0x000000, 0.45),
        }
    } else {
        Ui {
            dark,
            bg: rgb(0xffffff),
            fg: rgb(0x1f2328),
            muted: rgb(0x57606a),
            faint: rgb(0x8b949e),
            border: rgb(0xeaecef),
            code_bg: rgb(0xf6f8fa),
            inline_code_bg: rgb(0xeff1f3),
            quote_border: rgb(0xdfe2e5),
            link: rgb(0x0969da),
            rule: rgb(0xd0d7de),
            sel: rgba(0x2563eb, 0.18),
            bar_bg: rgb(0xffffff).alpha(0.94),
            toast_bg: rgb(0x1f2328).alpha(0.90),
            toast_fg: rgb(0xffffff),
            outline_bg: rgb(0xf6f8fa),
            outline_hover: rgb(0xeaeef2),
            outline_active_bg: rgb(0xddf4ff),
            outline_active_fg: rgb(0x0969da),
            outline_border: rgb(0xd0d7de),
            chrome: rgb(0xf6f6f7),
            hairline: rgb(0xe4e4e7),
            control: rgb(0xffffff),
            text: rgb(0x1d1d1f),
            text2: rgb(0x6e6e73),
            text3: rgb(0x98989d),
            icon: rgb(0x48484c),
            accent: rgb(0x0a7cff),
            accent_soft: rgba(0x0a7cff, 0.13),
            hover: rgba(0x000000, 0.055),
            press: rgba(0x000000, 0.10),
            danger: rgb(0xe5484d),
            tile_border: rgba(0x000000, 0.07),
            tb_close_hover: rgb(0xc42b1c),
            find_hit: rgba(0xffc400, 0.35),
            find_current: rgba(0xff8c00, 0.55),
            shadow: rgba(0x000000, 0.18),
        }
    }
}

fn base_family(font: FontChoice) -> Family {
    match font {
        FontChoice::System => Family::Sans,
        FontChoice::Serif => Family::Named("Georgia, SimSun"),
        FontChoice::Mono => Family::Mono,
    }
}

fn editor_kit(ui: &Ui) -> Kit {
    let base = Kit::neutral(ui.dark);
    let mut c: Palette = base.c;
    c.page = ui.bg;
    c.bg_base = ui.bg;
    c.bg_deep = ui.bg;
    c.layer_01 = ui.bg;
    c.layer_02 = ui.code_bg;
    c.layer_03 = ui.code_bg;
    c.layer_04 = ui.code_bg;
    c.text_base = ui.fg;
    c.text_muted = ui.muted;
    c.text_faint = ui.faint;
    c.text_inverse = rgb(0xffffff);
    c.text_contrast = rgb(0xffffff);
    c.text_accent = ui.accent;
    c.icon_base = ui.icon;
    c.icon_muted = ui.muted;
    c.icon_faint = ui.faint;
    c.border_muted = ui.border;
    c.border_base = ui.border;
    c.border_strong = ui.border;
    c.border_focus = ui.accent;
    c.hover = ui.hover;
    c.pressed = ui.press;
    c.bg_accent = ui.accent;
    c.submit_fg = rgb(0xffffff);
    c.surface_base = ui.bg;
    c.surface_weak = ui.code_bg;
    c.surface_hover = ui.code_bg;
    c.surface_raised = ui.bg;
    c.surface_raised_base = ui.bg;
    c.surface_raised_hover = ui.code_bg;
    c.surface_float = ui.control;
    c.border_weak = ui.border;
    c.border_hover = ui.border;
    c.std_text = ui.fg;
    c.std_border = ui.border;
    c.std_icon = ui.icon;
    let mono = TextStyle::new(13.0, 400.0).mono().lh(22.1);
    let ty = Type {
        ui: mono,
        ui_medium: TextStyle { weight: 500.0, ..mono },
        ui_compact: mono,
        small: TextStyle::new(11.5, 400.0).lh(16.0),
        small_medium: TextStyle::new(11.5, 500.0).lh(16.0),
        body: TextStyle::new(14.0, 400.0).lh(25.9),
        body_medium: TextStyle::new(14.0, 500.0).lh(25.9),
        text_small: TextStyle::new(13.0, 400.0).lh(20.0),
        text_small_medium: TextStyle::new(13.0, 500.0).lh(20.0),
        text_xsmall: TextStyle::new(12.0, 400.0).lh(18.0),
        text_xsmall_medium: TextStyle::new(12.0, 500.0).lh(18.0),
        mono,
    };
    let mut metrics = base.metrics.clone();
    metrics.text_area = Some(TextAreaMetrics {
        style: mono,
        padding: 0.0,
    });
    Kit {
        c,
        ty,
        radius: Radius {
            xs: 3.0,
            sm: 5.0,
            md: 6.0,
            lg: 8.0,
            xl: 10.0,
        },
        metrics,
        blend_over: None,
        ..base
    }
}

fn doc_style(ui: &Ui, s: &State, reading: bool, inner_width: f32) -> MarkdownStyle {
    let size = s.prefs.font_size + if reading { 1.0 } else { 0.0 };
    let lh = if reading { size * 1.95 } else { size * 1.85 };
    let family = base_family(s.prefs.font);
    let body = TextStyle::new(size, 400.0).lh(lh).family(family);
    let em = |e: f32| {
        let sz = size * e;
        TextStyle::new(sz, 650.0).lh(sz * 1.35).family(family)
    };
    let mut style = MarkdownStyle::neutral(ui.dark)
        .text(ui.fg)
        .muted(ui.muted)
        .link(ui.link)
        .body_font(body)
        .inline_code_bg(ui.inline_code_bg)
        .inline_code_text(ui.fg)
        .inline_code_font(0.9, 400.0)
        .code_block(ui.code_bg, ui.border)
        .code_blocks_font(size)
        .code_block_radius(6.0)
        .quote(ui.quote_border, 3.0, 14.0, ui.muted)
        .rule(ui.rule)
        .list(21.0, 4.0)
        .list_markers_outside(true)
        .list_marker_shapes([ListMarker::Disc, ListMarker::Circle, ListMarker::Square])
        .list_bullet_color(ui.faint)
        .list_number_color(ui.faint)
        .strong_weight(650.0)
        .lead_heading_margin(true)
        .paragraph_margin(0.0, size * 1.1)
        .list_margin(0.0, size * 1.1)
        .quote_margin(0.0, size * 1.1)
        .rule_margin(size * 0.8, size * 0.8)
        .code_margin(0.0, size * 1.1)
        .image_margin(0.0, size * 1.1)
        .table_radius(4.0)
        .selection(ui.sel)
        .highlight_bg(ui.find_hit)
        .highlight_current_bg(ui.find_current)
        .text_width(inner_width.max(120.0))
        .heading_color(ui.fg);
    let sizes = [1.9, 1.55, 1.3, 1.12, 1.0, 1.0];
    for (i, emv) in sizes.iter().enumerate() {
        let level = (i + 1) as u8;
        let hs = size * emv;
        style = style
            .heading_font(level, em(*emv))
            .heading_margin(level, hs * 1.5, hs * 0.6);
    }
    style
}

trait StyleExt {
    fn code_blocks_font(self, body_size: f32) -> Self;
}

impl StyleExt for MarkdownStyle {
    fn code_blocks_font(self, body_size: f32) -> Self {
        self.code_block_font(
            TextStyle::new(body_size * 0.92, 400.0)
                .mono()
                .lh(body_size * 0.92 * 1.6),
        )
        .code_block_padding(14.0, 12.6)
    }
}

// ---- 小部件 ----------------------------------------------------------------

fn tstyle(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).lh(size * 1.35)
}

fn label(text_value: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(text_value.into()).font(tstyle(size, weight)).color(color)
}

fn icon_glyph(glyph: &str, size: f32, color: Color) -> El {
    text(glyph.to_string())
        .font(tstyle(size, 400.0))
        .color(color)
}

fn flat_button(
    ui: &Ui,
    key: impl Into<String>,
    glyph: &str,
    size: f32,
    w: f32,
    h: f32,
    color: Color,
) -> El {
    row()
        .key(key.into())
        .role("button")
        .focusable(true)
        .size(w, h)
        .center()
        .radius(5.0)
        .hover_fill(ui.hover)
        .child(icon_glyph(glyph, size, color))
}

fn primary_button(
    ui: &Ui,
    key: &'static str,
    label_text: &'static str,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .h(28.0)
        .px(14.0)
        .center()
        .radius(6.0)
        .fill(ui.accent)
        .hover_fill(ui.accent.mix(Color::WHITE, 0.08))
        .child(text(label_text).font(tstyle(12.0, 500.0)).color(rgb(0xffffff)))
        .on_press(move |s: &mut State, tx: &mut Tx| on_press(s, tx))
}

fn plain_button(
    ui: &Ui,
    key: &'static str,
    label_text: &'static str,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .h(28.0)
        .px(14.0)
        .center()
        .radius(6.0)
        .fill(ui.control)
        .border(1.0, ui.hairline)
        .hover_fill(ui.hover)
        .child(text(label_text).font(tstyle(12.0, 400.0)).color(ui.text))
        .on_press(move |s: &mut State, tx: &mut Tx| on_press(s, tx))
}

fn kbd_chip(ui: &Ui, keys: &str, primary: bool) -> El {
    let border = if primary {
        rgba(0xffffff, 0.35)
    } else {
        ui.border
    };
    let fg = if primary { rgb(0xffffff) } else { ui.muted };
    row()
        .px(6.0)
        .py(1.0)
        .radius(4.0)
        .border(1.0, border)
        .child(
            text(keys.to_string())
                .font(TextStyle::new(11.0, 400.0).mono().lh(16.0))
                .color(fg),
        )
}

// ---- 标题栏 / 标签栏 --------------------------------------------------------

fn titlebar(s: &State, ui: &Ui) -> El {
    let logo = row()
        .ml(10.0)
        .mr(4.0)
        .h_full()
        .center()
        .child(
            row()
                .size(16.0, 16.0)
                .radius(4.0)
                .fill(rgb(0x4f7df7))
                .center()
                .child(
                    text("M".to_string())
                        .font(tstyle(10.0, 700.0))
                        .color(rgb(0xffffff)),
                ),
        );

    let mut menus = row().h_full().center_y().gap(2.0);
    for menu in MENU_ORDER {
        let open = s.menu_open == Some(menu);
        let btn = row()
            .key(format!("menu-{:?}", menu))
            .role("button")
            .focusable(true)
            .h(26.0)
            .px(8.0)
            .center()
            .radius(4.0)
            .fill(if open { ui.accent_soft } else { Color::TRANSPARENT })
            .hover_fill(if open { ui.accent_soft } else { ui.hover })
            .child(
                text(menu_label(menu).to_string())
                    .font(tstyle(12.0, 400.0))
                    .color(if open { ui.accent } else { ui.text }),
            )
            .on_press(move |s: &mut State, _tx: &mut Tx| {
                if s.menu_open == Some(menu) {
                    s.menu_open = None;
                } else {
                    s.menu_open = Some(menu);
                }
                s.sub_open = None;
                s.find_menu_open = false;
            });
        menus = menus.child(btn);
    }

    let left = row().h_full().center_y().child(logo).child(menus);
    let center = row()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .center()
        .child(
            text(s.window_title())
                .font(tstyle(14.0, 600.0))
                .color(ui.text)
                .truncate(),
        );

    let min_btn = flat_button(ui, "tb-min", "—", 12.0, 46.0, TITLE_H, ui.text)
        .on_press(|_s: &mut State, tx: &mut Tx| tx.minimize());
    let max_btn = flat_button(ui, "tb-max", "▢", 12.0, 46.0, TITLE_H, ui.text)
        .on_press(|_s: &mut State, tx: &mut Tx| tx.toggle_maximized());
    let close_btn = flat_button(ui, "tb-close", "✕", 12.0, 46.0, TITLE_H, ui.text)
        .hover_fill(ui.tb_close_hover)
        .on_press(|_s: &mut State, tx: &mut Tx| tx.close_window());
    let right = row().h_full().child(min_btn).child(max_btn).child(close_btn);

    row()
        .key("titlebar")
        .w_full()
        .h(TITLE_H)
        .center_y()
        .window_drag()
        .fill(ui.chrome)
        .border_sides([0.0, 0.0, 1.0, 0.0], ui.hairline)
        .child(left)
        .child(center)
        .child(right)
}

fn tabbar(s: &State, ui: &Ui) -> El {
    let mut bar = row()
        .key("tabbar")
        .w_full()
        .h(TAB_H)
        .px(6.0)
        .fill(ui.chrome)
        .border_sides([0.0, 0.0, 1.0, 0.0], ui.hairline);

    for (i, doc) in s.docs.iter().enumerate() {
        let active = i == s.active;
        let mut tab = row()
            .key(format!("tab-{}", doc.id))
            .role("tab")
            .focusable(true)
            .h(TAB_H)
            .pl(12.0)
            .pr(8.0)
            .gap(6.0)
            .center_y()
            .shrink()
            .max_w(200.0)
            .border_sides([0.0, 1.0, 0.0, 0.0], ui.hairline)
            .fill(if active { ui.bg } else { Color::TRANSPARENT })
            .hover_fill(if active { ui.bg } else { ui.hover })
            .child(
                text(doc.name())
                    .font(tstyle(12.5, 400.0))
                    .color(if active { ui.text } else { ui.text2 })
                    .truncate(),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| s.switch_doc(i, tx));
        if doc.dirty() {
            tab = tab.child(el().size(6.0, 6.0).radius(3.0).fill(ui.accent));
        }
        if active {
            let idx = i;
            tab = tab.child(
                row()
                    .key(format!("tab-close-{}", doc.id))
                    .role("button")
                    .focusable(true)
                    .size(18.0, 18.0)
                    .center()
                    .radius(4.0)
                    .hover_fill(ui.hover)
                    .child(icon_glyph("×", 11.0, ui.text3))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.close_doc(idx, tx)),
            );
            tab = tab.child(el().absolute(0.0, TAB_H - 2.0).w_full().h(2.0).fill(ui.accent));
        }
        bar = bar.child(tab);
    }

    let new_btn = row()
        .key("tab-new")
        .role("button")
        .focusable(true)
        .size(26.0, 26.0)
        .ml(4.0)
        .self_center()
        .center()
        .radius(5.0)
        .hover_fill(ui.hover)
        .child(icon_glyph("+", 15.0, ui.text2))
        .on_press(|s: &mut State, tx: &mut Tx| s.new_doc(tx));
    bar.child(new_btn)
}

// ---- 侧栏 ------------------------------------------------------------------

fn sidebar(s: &State, ui: &Ui, win_h: f32) -> El {
    let mut side = col()
        .key("sidebar")
        .w(OUTLINE_W)
        .h_full()
        .shrink()
        .fill(ui.outline_bg);

    let mut outline_h = win_h - TITLE_H;
    if s.mode == Mode::Source {
        return side;
    }
    let has_tabs = s.docs.len() > 1;
    if has_tabs {
        outline_h -= TAB_H;
    }
    if s.mode == Mode::Wysiwyg {
        outline_h -= BAR_H;
    }
    if s.workspace.is_some() {
        let files_h = (win_h * 0.38).clamp(140.0, 320.0);
        side = side.child(files_panel(s, ui, files_h));
        outline_h = (outline_h - files_h).max(80.0);
    }
    side = side.child(outline_panel(s, ui, outline_h));
    side
}

fn files_panel(s: &State, ui: &Ui, height: f32) -> El {
    let Some(root) = s.workspace.as_ref() else {
        return el();
    };
    let root_name = base_name(root);
    let mut head = row().w_full().center_y().gap(4.0).px(4.0).pb(8.0);
    head = head
        .child(
            text(root_name)
                .font(tstyle(13.0, 600.0))
                .color(ui.muted)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            flat_button(ui, "ft-new-file", "+", 13.0, 18.0, 18.0, ui.faint)
                .hover_fill(ui.outline_hover)
                .on_press(|s: &mut State, tx: &mut Tx| s.new_file_dialog(tx)),
        )
        .child(
            flat_button(ui, "ft-new-folder", "▱", 13.0, 18.0, 18.0, ui.faint)
                .hover_fill(ui.outline_hover)
                .on_press(|s: &mut State, _tx: &mut Tx| s.toast("新建文件夹请在系统里操作")),
        )
        .child(
            flat_button(ui, "ft-refresh", "↻", 12.0, 18.0, 18.0, ui.faint)
                .hover_fill(ui.outline_hover)
                .on_press(|s: &mut State, _tx: &mut Tx| {
                    s.refresh_tree();
                    s.toast("已刷新文件列表");
                }),
        )
        .child(
            flat_button(ui, "ft-reveal", "↗", 12.0, 18.0, 18.0, ui.faint)
                .hover_fill(ui.outline_hover)
                .on_press(|s: &mut State, _tx: &mut Tx| s.toast("请在资源管理器中查看工作区")),
        )
        .child(
            flat_button(ui, "ft-close", "×", 12.0, 18.0, 18.0, ui.faint)
                .hover_fill(ui.outline_hover)
                .on_press(|s: &mut State, _tx: &mut Tx| {
                    s.workspace = None;
                    s.tree.clear();
                    s.ws_hits.clear();
                    s.ws_search.replace_text("");
                }),
        );

    let search_input = text_input(&s.ws_search, TextStyle::new(12.5, 400.0).lh(16.0))
        .key("ws-search")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .h(20.0)
        .color(ui.fg)
        .placeholder("搜索工作区…", ui.faint)
        .on_edit(|s: &mut State| &mut s.ws_search)
        .on_input_change(|s: &mut State, _tx: &mut Tx| s.refresh_ws_hits());
    let search_row = row()
        .w_full()
        .center_y()
        .gap(3.0)
        .px(4.0)
        .pb(8.0)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .h(24.0)
                .px(7.0)
                .center_y()
                .fill(ui.bg)
                .border(1.0, ui.outline_border)
                .radius(5.0)
                .child(search_input),
        )
        .child(
            row()
                .key("ws-case")
                .role("button")
                .focusable(true)
                .size(24.0, 22.0)
                .center()
                .radius(4.0)
                .fill(if s.ws_case { ui.accent } else { Color::TRANSPARENT })
                .hover_fill(if s.ws_case {
                    ui.accent
                } else {
                    ui.outline_hover
                })
                .child(
                    text("Aa".to_string())
                        .font(tstyle(11.0, 600.0))
                        .color(if s.ws_case { rgb(0xffffff) } else { ui.muted }),
                )
                .on_press(|s: &mut State, _tx: &mut Tx| {
                    s.ws_case = !s.ws_case;
                    s.refresh_ws_hits();
                }),
        );

    let mut list = col().w_full().gap(1.0).pt(2.0);
    if !s.ws_search.text.trim().is_empty() {
        if s.ws_hits.is_empty() {
            list = list.child(
                row()
                    .px(8.0)
                    .py(2.0)
                    .child(label("（没有匹配的文件）", 13.0, 400.0, ui.faint)),
            );
        }
        for (i, hit) in s.ws_hits.iter().enumerate() {
            let rel = hit
                .path
                .strip_prefix(root)
                .unwrap_or(&hit.path)
                .to_string_lossy()
                .replace('\\', "/");
            let loc = format!("{rel}:{}", hit.line + 1);
            let preview = hit.text.clone();
            list = list.child(
                col()
                    .key(format!("ws-hit-{i}"))
                    .role("button")
                    .focusable(true)
                    .w_full()
                    .gap(1.0)
                    .px(6.0)
                    .py(4.0)
                    .radius(4.0)
                    .hover_fill(ui.outline_hover)
                    .child(
                        text(loc)
                            .font(tstyle(12.0, 600.0))
                            .color(ui.outline_active_fg)
                            .truncate(),
                    )
                    .child(
                        text(preview)
                            .font(tstyle(12.0, 400.0))
                            .color(ui.muted)
                            .truncate(),
                    )
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_hit(i, tx)),
            );
        }
    } else {
        if s.tree.is_empty() {
            list = list.child(
                row()
                    .px(8.0)
                    .py(2.0)
                    .child(label("（这个文件夹里没有 Markdown 文件）", 13.0, 400.0, ui.faint)),
            );
        }
        for (i, entry) in s.tree.iter().enumerate() {
            let active = !entry.is_dir
                && s.active_doc()
                    .path
                    .as_deref()
                    .is_some_and(|p| same_path(p, &entry.path));
            let indent = 8.0 + entry.depth as f32 * 12.0;
            let mut row_el = row()
                .key(format!("ft-row-{i}"))
                .role("button")
                .focusable(true)
                .w_full()
                .h(26.0)
                .center_y()
                .gap(4.0)
                .pl(indent)
                .pr(8.0)
                .radius(4.0)
                .fill(if active {
                    ui.outline_active_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(if active {
                    ui.outline_active_bg
                } else {
                    ui.outline_hover
                });
            if entry.is_dir {
                let caret = if entry.expanded { "▾" } else { "▸" };
                row_el = row_el
                    .child(
                        row()
                            .w(12.0)
                            .center()
                            .child(icon_glyph(caret, 10.0, ui.muted)),
                    )
                    .child(
                        text(entry.name.clone())
                            .font(tstyle(13.0, 400.0))
                            .color(ui.muted)
                            .truncate(),
                    );
                let path = entry.path.clone();
                row_el = row_el.on_press(move |s: &mut State, _tx: &mut Tx| {
                    if !s.expanded.remove(&path) {
                        s.expanded.insert(path.clone());
                    }
                    s.refresh_tree();
                });
            } else {
                let mut name_row = row().grow(1.0).min_w(0.0);
                name_row = name_row.child(
                    text(entry.name.clone())
                        .font(tstyle(13.0, if active { 600.0 } else { 400.0 }))
                        .color(if active {
                            ui.outline_active_fg
                        } else {
                            ui.muted
                        })
                        .truncate(),
                );
                let path = entry.path.clone();
                row_el = row_el
                    .child(el().w(12.0))
                    .child(name_row)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_path(path.clone(), tx));
            }
            list = list.child(row_el);
        }
    }

    col()
        .key("files-panel")
        .w_full()
        .h(height)
        .shrink()
        .fill(ui.outline_bg)
        .border_sides([0.0, 1.0, 0.0, 0.0], ui.outline_border)
        .px(8.0)
        .pt(8.0)
        .pb(12.0)
        .child(head)
        .child(search_row)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(list),
        )
}

fn outline_panel(s: &State, ui: &Ui, height: f32) -> El {
    let mut list = col()
        .key("outline-panel")
        .w_full()
        .h(height)
        .min_h(0.0)
        .grow(1.0)
        .fill(ui.outline_bg)
        .border_sides([0.0, 1.0, 0.0, 0.0], ui.outline_border)
        .px(12.0)
        .pt(20.0)
        .pb(80.0);

    let mut inner = col()
        .w_full()
        .gap(1.0)
        .child(
            row().px(8.0).pb(10.0).child(
                text("大纲".to_string())
                    .font(TextStyle::new(13.0, 600.0).lh(19.5))
                    .color(ui.muted),
            ),
        );
    if s.outline.is_empty() {
        inner = inner.child(
            row()
                .px(8.0)
                .child(label("（无标题）", 13.0, 400.0, ui.faint)),
        );
    }
    for (i, hd) in s.outline.iter().enumerate() {
        let active = i == s.outline_active;
        let pad_left = match hd.level {
            1 => 8.0,
            2 => 18.0,
            3 => 30.0,
            4 => 42.0,
            _ => 54.0,
        };
        let weight = if hd.level == 1 { 600.0 } else { 400.0 };
        let key = hd.key.clone();
        let idx = i;
        inner = inner.child(
            row()
                .key(format!("outline-item-{i}"))
                .role("button")
                .focusable(true)
                .w_full()
                .h(27.0)
                .center_y()
                .pl(pad_left)
                .pr(8.0)
                .radius(4.0)
                .fill(if active {
                    ui.outline_active_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(if active {
                    ui.outline_active_bg
                } else {
                    ui.outline_hover
                })
                .child(
                    text(hd.title.clone())
                        .font(TextStyle::new(13.0, weight).lh(19.5))
                        .color(if active {
                            ui.outline_active_fg
                        } else {
                            ui.muted
                        })
                        .truncate(),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.outline_active = idx;
                    tx.scroll_into_view(key.clone());
                }),
        );
    }
    list = list.child(inner);
    list
}

// ---- 文档视图 --------------------------------------------------------------

fn doc_view(s: &State, cx: &mut Cx<State>, ui: &Ui, win_h: f32) -> El {
    if s.mode == Mode::Source {
        return source_view(s, ui, win_h);
    }
    let reading = s.mode == Mode::Reading;
    let show_empty = s.active_doc().pristine();
    if show_empty {
        return empty_state(s, ui);
    }

    let win_w = cx.window_size().0;
    let avail = (win_w - OUTLINE_W).max(200.0);
    let max_w = if reading {
        (s.prefs.width - 60.0).max(320.0)
    } else {
        s.prefs.width.max(360.0)
    };
    let col_w = max_w.min(avail);
    let inner_w = (col_w - 64.0).max(120.0);
    let style = doc_style(ui, s, reading, inner_w);
    let src = s.active_doc().edit.text.clone();

    let mut md = Markdown::new(src.clone())
        .key("mdview-doc")
        .selectable(true)
        .copy_source(true)
        .on_link_tx(|_s: &mut State, url: &str, tx: &mut Tx| {
            let _ = tx.open_url(url);
        });

    let find_ranges = if s.find_open {
        s.find_ranges().unwrap_or_default()
    } else {
        Vec::new()
    };
    if !find_ranges.is_empty() {
        let current = s.match_cursor.min(find_ranges.len().saturating_sub(1));
        let highlights: Vec<(Range<usize>, Highlight)> = find_ranges
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let base = if i == current {
                    Highlight::current()
                } else {
                    Highlight::new()
                };
                (r.clone(), base)
            })
            .collect();
        md = md.highlights(highlights);
    }
    if !s.outline.is_empty() {
        let keys: Vec<(usize, String)> = s
            .outline
            .iter()
            .map(|h| (h.byte, h.key.clone()))
            .collect();
        md = md.block_keys(keys);
    }

    let doc_el = md.render(&style);
    let top_pad = if reading { 72.0 } else { 56.0 };
    let doc_col = col()
        .key("doc-col")
        .w(col_w)
        .px(32.0)
        .pt(top_pad)
        .pb(win_h * 0.45)
        .child(doc_el);

    let mut scroll = col()
        .key("doc-scroll")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .items_center()
        .scroll(ScrollSpec { stick_bottom: false })
        .child(doc_col);
    scroll = scroll.on_press(|s: &mut State, _tx: &mut Tx| {
        s.menu_open = None;
        s.sub_open = None;
    });
    scroll
}

fn empty_state(_s: &State, ui: &Ui) -> El {
    let card = col()
        .key("empty-card")
        .w(420.0)
        .px(28.0)
        .pt(26.0)
        .pb(22.0)
        .radius(12.0)
        .fill(ui.control)
        .border(1.0, ui.border)
        .shadow(18.0, 48.0, rgba(0x000000, 0.16))
        .on_press(|_s: &mut State, _tx: &mut Tx| {})
        .child(
            row().pb(6.0).child(
                text(APP_NAME.to_string())
                    .font(tstyle(20.0, 650.0))
                    .color(ui.text),
            ),
        )
        .child(
            row().pb(16.0).child(
                text("Rust 内核的 Markdown 编辑器。写点什么，或者打开已有的稿子。".to_string())
                    .font(TextStyle::new(13.0, 400.0).lh(21.5))
                    .color(ui.text2)
                    .wrap(),
            ),
        )
        .child(empty_action(
            ui,
            "empty-new",
            "新建文档",
            "Ctrl+N",
            true,
            |s, tx| s.new_doc(tx),
        ))
        .child(empty_action(
            ui,
            "empty-open",
            "打开文件…",
            "Ctrl+O",
            false,
            |s, tx| s.open_dialog(tx),
        ))
        .child(empty_action(
            ui,
            "empty-folder",
            "打开文件夹…",
            "Ctrl+Shift+O",
            false,
            |s, tx| s.open_folder_dialog(tx),
        ))
        .child(
            row()
                .w_full()
                .pt(16.0)
                .wrap()
                .child(
                    text("把文件拖进窗口也行。全部快捷键见 ".to_string())
                        .font(tstyle(12.0, 400.0))
                        .color(ui.faint),
                )
                .child(kbd_chip(ui, "Ctrl+/", false)),
        );

    row()
        .key("empty-state")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .center()
        .fill(ui.bg)
        .padding(24.0)
        .child(card)
}

fn empty_action(
    ui: &Ui,
    key: &'static str,
    label_text: &'static str,
    acc: &'static str,
    primary: bool,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let fg = if primary { rgb(0xffffff) } else { ui.text };
    let bg = if primary { ui.accent } else { Color::TRANSPARENT };
    let border = if primary { ui.accent } else { ui.border };
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .w_full()
        .h(32.0)
        .mb(6.0)
        .px(12.0)
        .center_y()
        .justify_between()
        .gap(12.0)
        .radius(7.0)
        .fill(bg)
        .border(1.0, border)
        .hover_fill(if primary {
            ui.accent.mix(Color::WHITE, 0.08)
        } else {
            ui.outline_hover
        })
        .child(text(label_text).font(tstyle(13.0, 400.0)).color(fg))
        .child(kbd_chip(ui, acc, primary))
        .on_press(move |s: &mut State, tx: &mut Tx| on_press(s, tx))
}

fn source_view(s: &State, ui: &Ui, win_h: f32) -> El {
    let doc = s.active_doc();
    let kit = editor_kit(ui);
    let editor = TextArea::new(&doc.edit)
        .label("Markdown 源码")
        .plain()
        .width(None)
        .auto_grow(100, 100000)
        .return_inserts_newline(true)
        .indent_with_tab(true)
        .on_edit(|s: &mut State| &mut s.active_doc_mut().edit)
        .on_change(|s: &mut State, tx: &mut Tx| s.doc_changed(tx))
        .build(&kit);
    col()
        .key("source-scroll")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(ui.bg)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(
            col()
                .w_full()
                .px(32.0)
                .pt(56.0)
                .pb(win_h * 0.45)
                .child(editor),
        )
}

// ---- 状态栏 ----------------------------------------------------------------

fn block_stats(text: &str, caret: usize) -> (usize, usize) {
    let mut blocks = 0usize;
    let mut caret_block = 0usize;
    let mut in_block = false;
    let mut offset = 0usize;
    let mut found_caret = false;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let empty = line.trim().is_empty();
        if !empty {
            if !in_block {
                blocks += 1;
                in_block = true;
            }
            if !found_caret && caret <= offset + raw.len() {
                caret_block = blocks.saturating_sub(1);
                found_caret = true;
            }
        } else {
            in_block = false;
        }
        offset += raw.len();
    }
    if !found_caret {
        caret_block = blocks.saturating_sub(1);
    }
    (blocks, caret_block)
}

fn in_table(text: &str, caret: usize) -> bool {
    let caret = caret.min(text.len());
    let line_start = text[..caret].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = text[caret..]
        .find('\n')
        .map(|i| caret + i)
        .unwrap_or(text.len());
    let line = text[line_start..line_end].trim();
    if !line.contains('|') {
        return false;
    }
    let looks_sep = |s: &str| {
        let t = s.trim().trim_matches('|').trim();
        !t.is_empty()
            && t.chars()
                .all(|c| matches!(c, '-' | ':' | '|' | ' ' | '\t'))
    };
    if looks_sep(line) {
        return true;
    }
    // 前后相邻行里有没有分隔行
    let mut lines: Vec<&str> = Vec::new();
    let mut off = 0usize;
    for raw in text.split_inclusive('\n') {
        let start = off;
        let end = off + raw.len();
        if start <= caret && caret <= end {
            lines.push(raw.trim_end_matches(['\r', '\n']));
        }
        off += raw.len();
    }
    // 简化：检查当前行的前一行或后一行
    let before = &text[..line_start];
    let prev = before
        .trim_end_matches('\n')
        .rsplit('\n')
        .next()
        .unwrap_or("");
    let after = &text[line_end..].trim_start_matches('\n');
    let next = after.split('\n').next().unwrap_or("");
    looks_sep(prev) || looks_sep(next)
}

fn status_bar(s: &State, ui: &Ui) -> El {
    let doc = s.active_doc();
    let src = &doc.edit.text;
    let (blocks, caret_block) = block_stats(src, doc.edit.range().0);
    let block_text = if blocks == 0 {
        "-".to_string()
    } else {
        format!("{}/{}", caret_block + 1, blocks)
    };
    let words = src.chars().filter(|c| !c.is_whitespace()).count();
    let caret = doc.edit.range().0;
    let stops = src[..caret.min(src.len())].chars().count();
    let line_start = src[..caret.min(src.len())]
        .rfind('\n')
        .map(|i| i + 1)
        .unwrap_or(0);
    let col = src[line_start..caret.min(src.len())].chars().count() + 1;
    let mono = TextStyle::new(12.0, 400.0).mono().lh(16.0);
    let mono_b = TextStyle::new(12.0, 600.0).mono().lh(16.0);

    let stat = |label_text: &str, value: String| -> El {
        row()
            .gap(4.0)
            .center_y()
            .child(text(label_text.to_string()).font(mono).color(ui.muted))
            .child(text(value).font(mono_b).color(ui.fg))
    };

    let mut bar = row()
        .key("statusbar")
        .w_full()
        .h(BAR_H)
        .center_y()
        .gap(18.0)
        .px(18.0)
        .fill(ui.bar_bg)
        .border_sides([1.0, 0.0, 0.0, 0.0], ui.border)
        .child(stat("块", block_text))
        .child(stat("字数", words.to_string()))
        .child(stat("停靠点", stops.to_string()))
        .child(stat("列", col.to_string()))
        .child(
            row()
                .gap(0.0)
                .center_y()
                .child(text("r".to_string()).font(mono).color(ui.muted))
                .child(
                    text(s.revision.to_string())
                        .font(mono_b)
                        .color(ui.fg),
                ),
        );

    if doc.encoding != Enc::Utf8 {
        let chip_text = doc.encoding.display();
        bar = bar.child(
            row()
                .px(6.0)
                .py(1.0)
                .radius(4.0)
                .fill(ui.outline_active_bg)
                .child(
                    text(chip_text.to_string())
                        .font(tstyle(12.0, 600.0))
                        .color(ui.outline_active_fg),
                ),
        );
    }

    if in_table(src, caret) {
        let mut tools = row().gap(4.0).center_y();
        for (glyph, title) in [
            ("行+", "在下方插入行"),
            ("行−", "删除当前行"),
            ("列+", "在右侧插入列"),
            ("列−", "删除当前列"),
            ("↑", "按本列升序排列"),
            ("↓", "按本列降序排列"),
        ] {
            tools = tools.child(
                row()
                    .role("button")
                    .focusable(true)
                    .h(18.0)
                    .px(7.0)
                    .center()
                    .radius(4.0)
                    .border(1.0, ui.border)
                    .hover_fill(ui.outline_hover)
                    .child(text(glyph.to_string()).font(mono).color(ui.muted))
                    .on_press(move |s: &mut State, _tx: &mut Tx| {
                        s.toast(format!("表格操作：{title}"));
                    }),
            );
        }
        bar = bar.child(tools);
    }

    bar = bar
        .child(el().grow(1.0))
        .child(
            text("← → 移动 · Shift 扩选 · Enter 分段 · Tab 跨格 · Ctrl+S 保存".to_string())
                .font(mono)
                .color(ui.faint),
        );
    bar
}

// ---- 查找栏 ----------------------------------------------------------------

fn find_inline_toggle(
    ui: &Ui,
    key: &'static str,
    glyph: &'static str,
    on: bool,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .h(20.0)
        .min_w(22.0)
        .px(3.0)
        .center()
        .radius(4.0)
        .fill(if on { ui.accent } else { Color::TRANSPARENT })
        .hover_fill(if on { ui.accent } else { ui.hover })
        .child(
            text(glyph.to_string())
                .font(TextStyle::new(11.0, 600.0).lh(14.0))
                .color(if on { rgb(0xffffff) } else { ui.text2 }),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| on_press(s, tx))
}

fn findbar(s: &State, ui: &Ui, win_w: f32, show_tabs: bool) -> El {
    let top = 42.0 + if show_tabs { TAB_H } else { 0.0 };
    let left = (win_w - 28.0 - 372.0).max(4.0);

    let result = s.find_ranges();
    let (count_text, count_bad) = if s.find.text.is_empty() {
        (String::new(), false)
    } else {
        match &result {
            Err(()) => ("无效正则".to_string(), true),
            Ok(ranges) if ranges.is_empty() => ("无结果".to_string(), false),
            Ok(ranges) => {
                let idx = s.match_cursor.min(ranges.len().saturating_sub(1)) + 1;
                (format!("{idx}/{}", ranges.len()), false)
            }
        }
    };

    let find_input = text_input(&s.find, TextStyle::new(12.0, 400.0).lh(16.0))
        .key("find-input")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .h(22.0)
        .color(ui.fg)
        .placeholder("查找", ui.faint)
        .on_edit(|s: &mut State| &mut s.find)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.match_cursor = 0;
        });

    let expand = row()
        .key("find-expand")
        .role("button")
        .focusable(true)
        .size(24.0, 24.0)
        .center()
        .radius(5.0)
        .hover_fill(ui.hover)
        .child(icon_glyph(if s.replace_open { "▾" } else { "▸" }, 12.0, ui.icon))
        .on_press(|s: &mut State, _tx: &mut Tx| s.replace_open = !s.replace_open);

    let find_field = row()
        .grow(1.0)
        .min_w(0.0)
        .h(26.0)
        .center_y()
        .gap(1.0)
        .pl(8.0)
        .pr(2.0)
        .fill(ui.bg)
        .border(1.0, ui.hairline)
        .radius(5.0)
        .child(find_input)
        .child(find_inline_toggle(
            ui,
            "find-case",
            "Aa",
            s.case_sensitive,
            |s, _| {
                s.case_sensitive = !s.case_sensitive;
                s.match_cursor = 0;
            },
        ))
        .child(find_inline_toggle(
            ui,
            "find-word",
            "ab",
            s.whole_word,
            |s, _| {
                s.whole_word = !s.whole_word;
                s.match_cursor = 0;
            },
        ))
        .child(find_inline_toggle(
            ui,
            "find-regex",
            ".*",
            s.regex_mode,
            |s, _| {
                s.regex_mode = !s.regex_mode;
                s.match_cursor = 0;
            },
        ));

    let row1 = row()
        .w_full()
        .center_y()
        .gap(2.0)
        .child(expand)
        .child(find_field)
        .child(
            row().min_w(54.0).px(4.0).justify_end().child(
                text(count_text)
                    .font(TextStyle::new(12.0, 400.0).lh(16.0))
                    .color(if count_bad { ui.danger } else { ui.text2 }),
            ),
        )
        .child(
            flat_button(ui, "find-prev", "↑", 14.0, 24.0, 24.0, ui.icon)
                .hover_fill(ui.hover)
                .on_press(|s: &mut State, tx: &mut Tx| s.jump_match(false, tx)),
        )
        .child(
            flat_button(ui, "find-next", "↓", 14.0, 24.0, 24.0, ui.icon)
                .hover_fill(ui.hover)
                .on_press(|s: &mut State, tx: &mut Tx| s.jump_match(true, tx)),
        )
        .child(
            flat_button(ui, "find-more", "⋯", 14.0, 24.0, 24.0, ui.icon)
                .hover_fill(ui.hover)
                .on_press(|s: &mut State, _tx: &mut Tx| s.find_menu_open = !s.find_menu_open),
        )
        .child(
            flat_button(ui, "find-close", "✕", 12.0, 24.0, 24.0, ui.icon)
                .hover_fill(ui.hover)
                .on_press(|s: &mut State, _tx: &mut Tx| s.close_find()),
        );

    let mut bar = col()
        .key("findbar")
        .absolute(left, top)
        .w(372.0)
        .padding(6.0)
        .gap(4.0)
        .fill(ui.control)
        .border(1.0, ui.tile_border)
        .radius(8.0)
        .shadow(8.0, 24.0, ui.shadow)
        .on_press(|_s: &mut State, _tx: &mut Tx| {})
        .child(row1);

    if s.replace_open {
        let replace_input = text_input(&s.replace, TextStyle::new(12.0, 400.0).lh(16.0))
            .key("replace-input")
            .single_line()
            .grow(1.0)
            .min_w(0.0)
            .h(22.0)
            .color(ui.fg)
            .placeholder("替换", ui.faint)
            .on_edit(|s: &mut State| &mut s.replace)
            .on_input_change(|s: &mut State, _tx: &mut Tx| {
                s.match_cursor = 0;
            });
        let replace_field = row()
            .grow(1.0)
            .min_w(0.0)
            .h(26.0)
            .center_y()
            .gap(1.0)
            .pl(8.0)
            .pr(2.0)
            .fill(ui.bg)
            .border(1.0, ui.hairline)
            .radius(5.0)
            .child(replace_input)
            .child(find_inline_toggle(
                ui,
                "find-preserve",
                "AB",
                s.preserve_case,
                |s, _| s.preserve_case = !s.preserve_case,
            ));
        let row2 = row()
            .w_full()
            .pl(26.0)
            .center_y()
            .gap(2.0)
            .child(replace_field)
            .child(
                flat_button(ui, "replace-one", "⇄", 14.0, 24.0, 24.0, ui.icon)
                    .hover_fill(ui.hover)
                    .on_press(|s: &mut State, tx: &mut Tx| s.replace_one(tx)),
            )
            .child(
                flat_button(ui, "replace-all", "⇉", 14.0, 24.0, 24.0, ui.icon)
                    .hover_fill(ui.hover)
                    .on_press(|s: &mut State, tx: &mut Tx| s.replace_all(tx)),
            );
        bar = bar.child(row2);
    }

    if s.find_menu_open {
        let tick = if s.in_selection { "✓" } else { "" };
        let menu = col()
            .key("find-menu")
            .absolute(154.0, 32.0)
            .w(168.0)
            .padding(4.0)
            .fill(ui.control)
            .border(1.0, ui.tile_border)
            .radius(6.0)
            .shadow(8.0, 24.0, ui.shadow)
            .child(
                row()
                    .key("find-in-selection")
                    .role("button")
                    .focusable(true)
                    .w_full()
                    .h(26.0)
                    .center_y()
                    .gap(6.0)
                    .px(8.0)
                    .radius(4.0)
                    .hover_fill(ui.hover)
                    .child(
                        row()
                            .w(12.0)
                            .center()
                            .child(icon_glyph(tick, 11.0, ui.accent)),
                    )
                    .child(label("仅在选区内查找", 12.0, 400.0, ui.text))
                    .on_press(|s: &mut State, _tx: &mut Tx| {
                        s.toggle_in_selection();
                        s.find_menu_open = false;
                    }),
            );
        bar = bar.child(menu);
    }

    bar
}

// ---- 菜单弹层 --------------------------------------------------------------

fn menu_sep_row(ui: &Ui) -> El {
    row()
        .w_full()
        .h(9.0)
        .center_y()
        .pl(22.0)
        .pr(4.0)
        .child(el().w_full().h(1.0).fill(ui.hairline))
}

fn menu_row_base(ui: &Ui, key: String, active: bool) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .w_full()
        .h(26.0)
        .center_y()
        .pr(8.0)
        .radius(4.0)
        .fill(if active { ui.accent } else { Color::TRANSPARENT })
        .hover_fill(if active { ui.accent } else { ui.hover })
}

fn menu_popup(s: &State, ui: &Ui) -> El {
    let Some(menu) = s.menu_open else {
        return el();
    };
    let items = menu_items(menu);
    let mut popup = col()
        .key("menu-popup")
        .absolute(menu_anchor_x(menu), TITLE_H)
        .w(252.0)
        .padding(4.0)
        .fill(ui.control)
        .border(1.0, ui.tile_border)
        .radius(6.0)
        .shadow(8.0, 24.0, ui.shadow)
        .on_press(|_s: &mut State, _tx: &mut Tx| {});

    let mut cursor = 4.0f32;
    let mut sub_info: Option<(f32, SubKind)> = None;
    for (idx, item) in items.iter().enumerate() {
        if item.sep {
            popup = popup.child(menu_sep_row(ui));
            cursor += 9.0;
            continue;
        }
        let row_top = cursor;
        cursor += 26.0;
        let is_active = item.sub.is_some() && s.sub_open == Some(idx);
        let fg = if is_active {
            rgb(0xffffff)
        } else if item.danger {
            ui.danger
        } else {
            ui.text
        };

        let mark_text = match item.mark {
            Mark::None => "",
            Mark::Dot(f) => {
                if f(s) {
                    "●"
                } else {
                    ""
                }
            }
            Mark::Check(f) => {
                if f(s) {
                    "✓"
                } else {
                    ""
                }
            }
        };
        let gutter_color = if is_active {
            rgba(0xffffff, 0.9)
        } else {
            ui.text2
        };
        let mut row_el = menu_row_base(ui, format!("menu-item-{idx}"), is_active)
            .child(
                row().w(22.0).center().child(
                    text(mark_text.to_string())
                        .font(tstyle(10.0, 400.0))
                        .color(gutter_color),
                ),
            )
            .child(
                text(item.label.to_string())
                    .font(tstyle(14.0, 400.0))
                    .color(fg)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
        if let Some(kind) = item.sub {
            if is_active {
                sub_info = Some((row_top, kind));
            }
            let idx_c = idx;
            row_el = row_el
                .child(
                    icon_glyph("›", 15.0, if is_active {
                        rgba(0xffffff, 0.9)
                    } else {
                        ui.text3
                    }),
                )
                .on_press(move |s: &mut State, _tx: &mut Tx| {
                    s.sub_open = if s.sub_open == Some(idx_c) {
                        None
                    } else {
                        Some(idx_c)
                    };
                });
        } else {
            let action = item.action;
            row_el = row_el.on_press(move |s: &mut State, tx: &mut Tx| {
                s.menu_open = None;
                s.sub_open = None;
                run_action(s, action, tx);
            });
        }
        if !item.acc.is_empty() {
            row_el = row_el.child(
                row().pl(24.0).child(
                    text(item.acc.to_string())
                        .font(tstyle(12.0, 400.0))
                        .color(if is_active {
                            rgba(0xffffff, 0.85)
                        } else {
                            ui.text3
                        }),
                ),
            );
        }
        popup = popup.child(row_el);
    }

    if let Some((row_top, kind)) = sub_info {
        let sub_items = submenu_items(kind, s);
        let mut sub = col()
            .key("submenu")
            .absolute(255.0, (row_top - 4.0).max(4.0))
            .w(184.0)
            .padding(4.0)
            .fill(ui.control)
            .border(1.0, ui.tile_border)
            .radius(6.0)
            .shadow(8.0, 24.0, ui.shadow)
            .on_press(|_s: &mut State, _tx: &mut Tx| {});
        for it in sub_items {
            if it.sep {
                sub = sub.child(menu_sep_row(ui));
                continue;
            }
            let mark = if it.checked { "●" } else { "" };
            let mark_char = it.mark.map(|_| mark).unwrap_or("");
            let label_color = if it.danger { ui.danger } else { ui.text };
            let action = it.action.clone();
            let clickable = !action.is_empty();
            let mut r = menu_row_base(ui, format!("submenu-item-{}", action), false)
                .child(
                    row().w(22.0).center().child(
                        text(mark_char.to_string())
                            .font(tstyle(10.0, 400.0))
                            .color(ui.text2),
                    ),
                )
                .child(
                    text(it.label)
                        .font(tstyle(14.0, 400.0))
                        .color(label_color)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                );
            if clickable {
                r = r.on_press(move |s: &mut State, tx: &mut Tx| {
                    s.menu_open = None;
                    s.sub_open = None;
                    run_action(s, &action, tx);
                });
            }
            sub = sub.child(r);
        }
        popup = popup.child(sub);
    }

    popup
}

// ---- 弹窗 ------------------------------------------------------------------

fn dialog_button(
    ui: &Ui,
    key: &'static str,
    label_text: &'static str,
    primary: bool,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    if primary {
        primary_button(ui, key, label_text, on_press)
    } else {
        plain_button(ui, key, label_text, on_press)
    }
}

fn dialog_view(s: &State, ui: &Ui, kind: DialogKind) -> El {
    let (w, title) = match kind {
        DialogKind::Settings => (440.0, "偏好设置"),
        DialogKind::Shortcuts => (720.0, "键盘快捷键"),
        DialogKind::About => (420.0, "关于 mdview"),
    };
    let mut card = col()
        .key("dialog-card")
        .w(w)
        .radius(10.0)
        .fill(ui.control)
        .border(1.0, ui.tile_border)
        .shadow(24.0, 64.0, rgba(0x000000, 0.28))
        .on_press(|_s: &mut State, _tx: &mut Tx| {})
        .child(
            row().px(16.0).pt(16.0).child(
                text(title.to_string())
                    .font(tstyle(15.0, 600.0))
                    .color(ui.text),
            ),
        );

    match kind {
        DialogKind::Settings => {
            card = card.child(settings_body(s, ui));
        }
        DialogKind::Shortcuts => {
            card = card.child(shortcuts_body(ui));
        }
        DialogKind::About => {
            card = card.child(about_body(ui));
        }
    }

    let action = if kind == DialogKind::About {
        "关闭"
    } else {
        "完成"
    };
    let mut footer = row().w_full().justify_end().gap(8.0).px(16.0).pb(16.0);
    if kind == DialogKind::Shortcuts {
        footer = footer
            .child(
                row().grow(1.0).center_y().child(
                    text("macOS 上 Ctrl 换成 ⌘ · Esc 关闭".to_string())
                        .font(tstyle(12.0, 400.0))
                        .color(ui.faint),
                ),
            );
    } else if kind == DialogKind::Settings {
        footer = footer.child(dialog_button(ui, "settings-reset", "恢复默认", false, |s, _| {
            s.prefs = Prefs::default();
            s.toast("已恢复默认设置");
        }));
    }
    footer = footer.child(dialog_button(ui, "dialog-ok", action, true, |s, _| {
        s.dialog = None;
    }));
    if kind == DialogKind::Shortcuts {
        footer = row()
            .w_full()
            .gap(8.0)
            .px(16.0)
            .pb(16.0)
            .center_y()
            .child(
                row().grow(1.0).child(
                    text("macOS 上 Ctrl 换成 ⌘ · Esc 关闭".to_string())
                        .font(tstyle(12.0, 400.0))
                        .color(ui.faint),
                ),
            )
            .child(dialog_button(ui, "dialog-ok", "知道了", true, |s, _| {
                s.dialog = None;
            }));
    }
    card = card.child(footer);

    el()
        .key("dialog-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .padding(24.0)
        .fill(rgba(0x000000, 0.32))
        .on_press(|_s: &mut State, _tx: &mut Tx| {})
        .child(card)
}

fn settings_row(ui: &Ui, label_text: &str, control: El) -> El {
    row()
        .w_full()
        .center_y()
        .gap(10.0)
        .py(7.0)
        .child(
            row()
                .w(76.0)
                .shrink()
                .child(label(label_text.to_string(), 12.0, 400.0, ui.text2)),
        )
        .child(control)
}

fn small_step_button(
    ui: &Ui,
    key: &'static str,
    glyph: &'static str,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .size(26.0, 26.0)
        .center()
        .radius(5.0)
        .fill(ui.control)
        .border(1.0, ui.hairline)
        .hover_fill(ui.hover)
        .child(icon_glyph(glyph, 12.0, ui.text))
        .on_press(move |s: &mut State, tx: &mut Tx| on_press(s, tx))
}

fn settings_body(s: &State, ui: &Ui) -> El {
    let value_style = TextStyle::new(12.0, 400.0).lh(16.0);
    let font_btn = |s: &State| {
        row()
            .key("pref-font")
            .role("button")
            .focusable(true)
            .grow(1.0)
            .min_w(0.0)
            .h(26.0)
            .px(8.0)
            .center_y()
            .radius(5.0)
            .fill(ui.control)
            .border(1.0, ui.border)
            .hover_fill(ui.hover)
            .child(
                text(s.prefs.font.label().to_string())
                    .font(tstyle(12.0, 400.0))
                    .color(ui.text),
            )
            .on_press(|s: &mut State, _tx: &mut Tx| {
                s.prefs.font = match s.prefs.font {
                    FontChoice::System => FontChoice::Serif,
                    FontChoice::Serif => FontChoice::Mono,
                    FontChoice::Mono => FontChoice::System,
                };
            })
    };

    let size_row = row()
        .grow(1.0)
        .center_y()
        .gap(8.0)
        .child(small_step_button(ui, "pref-size-dec", "−", |s, _| {
            s.prefs.font_size = (s.prefs.font_size - 1.0).clamp(11.0, 24.0);
        }))
        .child(
            row().grow(1.0).h(4.0).radius(2.0).fill(ui.border).child(
                row()
                    .w(((s.prefs.font_size - 11.0) / 13.0 * 100.0).clamp(0.0, 100.0))
                    .h(4.0)
                    .radius(2.0)
                    .fill(ui.accent),
            ),
        )
        .child(
            text(format!("{:.0} px", s.prefs.font_size))
                .font(value_style)
                .color(ui.text3),
        )
        .child(small_step_button(ui, "pref-size-inc", "+", |s, _| {
            s.prefs.font_size = (s.prefs.font_size + 1.0).clamp(11.0, 24.0);
        }));

    let width_row = row()
        .grow(1.0)
        .center_y()
        .gap(8.0)
        .child(small_step_button(ui, "pref-width-dec", "−", |s, _| {
            s.prefs.width = (s.prefs.width - 20.0).clamp(520.0, 1100.0);
        }))
        .child(
            row().grow(1.0).h(4.0).radius(2.0).fill(ui.border).child(
                row()
                    .w(((s.prefs.width - 520.0) / 580.0 * 100.0).clamp(0.0, 100.0))
                    .h(4.0)
                    .radius(2.0)
                    .fill(ui.accent),
            ),
        )
        .child(
            text(format!("{:.0} px", s.prefs.width))
                .font(value_style)
                .color(ui.text3),
        )
        .child(small_step_button(ui, "pref-width-inc", "+", |s, _| {
            s.prefs.width = (s.prefs.width + 20.0).clamp(520.0, 1100.0);
        }));

    let indent_row = row()
        .grow(1.0)
        .center_y()
        .gap(8.0)
        .child(small_step_button(ui, "pref-indent-dec", "−", |s, _| {
            s.prefs.indent = s.prefs.indent.saturating_sub(1).max(1);
        }))
        .child(
            row().grow(1.0).h(4.0).radius(2.0).fill(ui.border).child(
                row()
                    .w((s.prefs.indent.saturating_sub(1) as f32 / 7.0 * 100.0).clamp(0.0, 100.0))
                    .h(4.0)
                    .radius(2.0)
                    .fill(ui.accent),
            ),
        )
        .child(
            text(format!("{} 空格", s.prefs.indent))
                .font(value_style)
                .color(ui.text3),
        )
        .child(small_step_button(ui, "pref-indent-inc", "+", |s, _| {
            s.prefs.indent = (s.prefs.indent + 1).min(8);
        }));

    let view_name = match s.prefs.startup_view {
        Mode::Wysiwyg => "所见即所得",
        Mode::Reading => "阅读视图",
        Mode::Source => "源码视图",
    };
    let view_row = row()
        .key("pref-view")
        .role("button")
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .h(26.0)
        .px(8.0)
        .center_y()
        .radius(5.0)
        .fill(ui.control)
        .border(1.0, ui.border)
        .hover_fill(ui.hover)
        .child(text(view_name.to_string()).font(tstyle(12.0, 400.0)).color(ui.text))
        .on_press(|s: &mut State, _tx: &mut Tx| {
            s.prefs.startup_view = match s.prefs.startup_view {
                Mode::Wysiwyg => Mode::Reading,
                Mode::Reading => Mode::Source,
                Mode::Source => Mode::Wysiwyg,
            };
        });

    let check_box = row()
        .key("pref-autosave")
        .role("button")
        .focusable(true)
        .size(16.0, 16.0)
        .center()
        .radius(3.0)
        .fill(if s.prefs.auto_save {
            ui.accent
        } else {
            ui.control
        })
        .border(1.0, if s.prefs.auto_save { ui.accent } else { ui.border })
        .child(if s.prefs.auto_save {
            icon_glyph("✓", 11.0, rgb(0xffffff))
        } else {
            el()
        })
        .on_press(|s: &mut State, _tx: &mut Tx| s.prefs.auto_save = !s.prefs.auto_save);

    let mut body = col()
        .key("settings-body")
        .w_full()
        .px(16.0)
        .pt(12.0)
        .pb(16.0)
        .gap(0.0)
        .child(settings_row(ui, "正文字体", font_btn(s)))
        .child(settings_row(ui, "字号", size_row))
        .child(settings_row(ui, "正文宽度", width_row))
        .child(settings_row(ui, "Tab 缩进", indent_row))
        .child(settings_row(ui, "启动视图", view_row))
        .child(
            settings_row(
                ui,
                "自动保存",
                row()
                    .grow(1.0)
                    .center_y()
                    .gap(8.0)
                    .child(check_box)
                    .child(
                        text("有改动时静默写回原文件".to_string())
                            .font(TextStyle::new(12.0, 400.0).lh(16.0))
                            .color(ui.text3),
                    ),
            ),
        )
        .child(
            col()
                .w_full()
                .pt(10.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], ui.border)
                .child(
                    text("偏好存在本机，重启后保留。列表的缩进仍按标记宽度（- 两格、1. 三格）——改这里不会把子项推进标记中间。".to_string())
                        .font(TextStyle::new(11.5, 400.0).lh(18.4))
                        .color(ui.text3)
                        .wrap(),
                ),
        )
        .child(
            col().w_full().pt(8.0).child(
                text("无论是否开启自动保存，未保存的改动都会每 5 秒备份到配置目录：崩溃或强制结束后重启，会问你要不要恢复。".to_string())
                    .font(TextStyle::new(11.5, 400.0).lh(18.4))
                    .color(ui.text3)
                    .wrap(),
            ),
        );
    body = body.on_press(|_s: &mut State, _tx: &mut Tx| {});
    body
}

#[derive(Clone)]
struct ShortcutEntry {
    keys: &'static str,
    label: &'static str,
}

fn shortcut_groups() -> Vec<(&'static str, Vec<ShortcutEntry>)> {
    vec![
        (
            "文件",
            vec![
                ShortcutEntry { keys: "Ctrl+N", label: "新建" },
                ShortcutEntry { keys: "Ctrl+T", label: "新建标签页" },
                ShortcutEntry { keys: "Ctrl+O", label: "打开文件…" },
                ShortcutEntry { keys: "Ctrl+Shift+O", label: "打开文件夹…" },
                ShortcutEntry { keys: "Ctrl+S", label: "保存" },
                ShortcutEntry { keys: "Ctrl+Shift+S", label: "另存为…" },
                ShortcutEntry { keys: "Ctrl+W", label: "关闭标签页" },
            ],
        ),
        (
            "编辑",
            vec![
                ShortcutEntry { keys: "Ctrl+Z", label: "撤销" },
                ShortcutEntry { keys: "Ctrl+Y", label: "重做" },
                ShortcutEntry { keys: "Ctrl+B", label: "加粗" },
                ShortcutEntry { keys: "Ctrl+I", label: "斜体" },
                ShortcutEntry { keys: "Ctrl+Shift+X", label: "删除线" },
                ShortcutEntry { keys: "Ctrl+E", label: "行内代码" },
                ShortcutEntry { keys: "Ctrl+K", label: "链接…" },
                ShortcutEntry { keys: "Ctrl+A", label: "全选" },
            ],
        ),
        (
            "插入",
            vec![
                ShortcutEntry { keys: "Ctrl+Shift+I", label: "图片…" },
                ShortcutEntry { keys: "Ctrl+K", label: "链接…" },
            ],
        ),
        (
            "视图",
            vec![
                ShortcutEntry { keys: "Ctrl+1", label: "所见即所得" },
                ShortcutEntry { keys: "Ctrl+2", label: "阅读视图" },
                ShortcutEntry { keys: "Ctrl+3", label: "源码视图" },
                ShortcutEntry { keys: "Ctrl+,", label: "偏好设置…" },
                ShortcutEntry { keys: "Ctrl+/", label: "键盘快捷键" },
            ],
        ),
        (
            "转到",
            vec![
                ShortcutEntry { keys: "Ctrl+Home", label: "文档开头" },
                ShortcutEntry { keys: "Ctrl+End", label: "文档结尾" },
                ShortcutEntry { keys: "Ctrl+Tab", label: "下一个标签页" },
                ShortcutEntry { keys: "Ctrl+Shift+Tab", label: "上一个标签页" },
            ],
        ),
        (
            "查找栏",
            vec![
                ShortcutEntry { keys: "Ctrl+F", label: "查找…" },
                ShortcutEntry { keys: "Ctrl+H", label: "替换…" },
                ShortcutEntry { keys: "Enter", label: "下一个" },
                ShortcutEntry { keys: "Shift+Enter", label: "上一个" },
                ShortcutEntry { keys: "Alt+C", label: "区分大小写" },
                ShortcutEntry { keys: "Alt+W", label: "全词匹配" },
                ShortcutEntry { keys: "Alt+R", label: "正则表达式" },
                ShortcutEntry { keys: "Esc", label: "关闭查找栏" },
            ],
        ),
        (
            "编辑区",
            vec![
                ShortcutEntry { keys: "Tab", label: "缩进（表格里跳到下一格）" },
                ShortcutEntry { keys: "Shift+Tab", label: "反缩进（表格里跳到上一格）" },
                ShortcutEntry { keys: "Esc", label: "取消选区 ／ 关闭弹层" },
                ShortcutEntry { keys: "Ctrl+Click", label: "在浏览器里打开链接" },
            ],
        ),
    ]
}

fn shortcut_group_col(ui: &Ui, groups: &[(&'static str, Vec<ShortcutEntry>)]) -> El {
    let mut col_el = col().grow(1.0).min_w(0.0).gap(0.0);
    for (title, items) in groups {
        let mut g = col().w_full().child(
            row().pt(10.0).pb(6.0).child(
                text((*title).to_string())
                    .font(tstyle(12.0, 600.0))
                    .color(ui.muted),
            ),
        );
        for it in items {
            let kbd = row()
                .px(6.0)
                .py(1.0)
                .radius(4.0)
                .border(1.0, ui.border)
                .fill(ui.control)
                .child(
                    text(it.keys.to_string())
                        .font(TextStyle::new(11.0, 400.0).mono().lh(17.0))
                        .color(ui.text),
                );
            g = g.child(
                row()
                    .w_full()
                    .py(2.5)
                    .gap(12.0)
                    .center_y()
                    .child(row().w(118.0).shrink().child(kbd))
                    .child(
                        text(it.label.to_string())
                            .font(tstyle(13.0, 400.0))
                            .color(ui.text2)
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap(),
                    ),
            );
        }
        col_el = col_el.child(g);
    }
    col_el
}

fn shortcuts_body(ui: &Ui) -> El {
    let groups = shortcut_groups();
    let half = groups.len() / 2 + 1;
    let left = groups[..half].to_vec();
    let right = groups[half..].to_vec();
    let body = row()
        .key("shortcuts-body")
        .w_full()
        .gap(28.0)
        .items_start()
        .px(16.0)
        .pt(12.0)
        .pb(16.0)
        .child(shortcut_group_col(ui, &left))
        .child(shortcut_group_col(ui, &right));
    body.on_press(|_s: &mut State, _tx: &mut Tx| {})
}

fn about_body(ui: &Ui) -> El {
    let mark = row()
        .size(44.0, 44.0)
        .radius(12.0)
        .fill(ui.accent_soft)
        .center()
        .child(
            text("M↓".to_string())
                .font(tstyle(17.0, 700.0))
                .color(ui.accent),
        );

    let meta_row = |k: &'static str, v: &'static str| -> El {
        row()
            .w_full()
            .gap(10.0)
            .child(row().w(32.0).shrink().child(label(k, 12.0, 400.0, ui.text3)))
            .child(
                text(v.to_string())
                    .font(tstyle(12.0, 400.0))
                    .color(ui.text2)
                    .wrap(),
            )
    };

    let mut body = col()
        .key("about-body")
        .w_full()
        .px(16.0)
        .pt(12.0)
        .pb(16.0)
        .gap(0.0)
        .child(
            row()
                .gap(12.0)
                .center_y()
                .child(mark)
                .child(
                    col()
                        .gap(2.0)
                        .child(
                            text(APP_NAME.to_string())
                                .font(tstyle(15.0, 600.0))
                                .color(ui.text),
                        )
                        .child(
                            text("版本 0.3.0".to_string())
                                .font(tstyle(12.0, 400.0))
                                .color(ui.text3),
                        ),
                ),
        )
        .child(
            col().w_full().pt(12.0).child(
                text("一个用 Rust 写内核的 Markdown 编辑器：文本、解析与排版都在 Rust 侧完成，窗口与界面交给 Rune 原生 GPU UI。".to_string())
                    .font(TextStyle::new(12.0, 400.0).lh(19.8))
                    .color(ui.text2)
                    .wrap(),
            ),
        )
        .child(
            col()
                .w_full()
                .mt(14.0)
                .padding(10.0)
                .gap(6.0)
                .radius(6.0)
                .fill(ui.code_bg)
                .border(1.0, ui.border)
                .child(meta_row("内核", "Rust — rune · Markdown"))
                .child(meta_row("外壳", "Rune 原生 GPU UI"))
                .child(meta_row("许可", "MIT OR Apache-2.0"))
                .child(meta_row("项目", "github.com/GuoJikun/mdview")),
        );
    body = body.on_press(|_s: &mut State, _tx: &mut Tx| {});
    body
}

// ---- Toast / 根视图 --------------------------------------------------------

fn toast_view(s: &State, ui: &Ui, win_w: f32, win_h: f32) -> El {
    let chars = s.toast.chars().count() as f32;
    let width = (chars * 13.0 + 30.0).max(80.0).min(win_w - 32.0);
    let left = ((win_w - width) * 0.5).max(16.0);
    let top = (win_h - 64.0 - 30.0).max(TITLE_H);
    row()
        .key("toast")
        .absolute(left, top)
        .w(width)
        .py(6.0)
        .px(14.0)
        .center()
        .radius(6.0)
        .fill(ui.toast_bg)
        .child(
            text(s.toast.clone())
                .font(tstyle(13.0, 400.0))
                .color(ui.toast_fg)
                .truncate(),
        )
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = s.effective_dark(cx.system_dark());
    let ui = ui_theme(dark, s.skin);
    let (win_w, win_h) = cx.window_size();
    let show_tabs = s.docs.len() > 1;

    let mut root = col().key("root").w_full().h_full().fill(ui.bg);
    root = root.child(titlebar(s, &ui));
    if show_tabs {
        root = root.child(tabbar(s, &ui));
    }

    let body = if s.mode == Mode::Source {
        source_view(s, &ui, win_h)
    } else {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .min_w(0.0)
            .child(sidebar(s, &ui, win_h))
            .child(
                el()
                    .h_full()
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(0.0)
                    .child(doc_view(s, cx, &ui, win_h)),
            )
    };
    root = root.child(body);
    if s.mode == Mode::Wysiwyg {
        root = root.child(status_bar(s, &ui));
    }

    if s.find_open {
        root = root.child(findbar(s, &ui, win_w, show_tabs));
    }
    if s.menu_open.is_some() {
        root = root.child(menu_popup(s, &ui));
    }
    if let Some(dialog) = s.dialog {
        root = root.child(dialog_view(s, &ui, dialog));
    }
    if !s.toast.is_empty() {
        root = root.child(toast_view(s, &ui, win_w, win_h));
    }
    root.on_key_preview(on_key)
}

// ---- 动作 ------------------------------------------------------------------

fn run_action(s: &mut State, action: &str, tx: &mut Tx) {
    s.toast.clear();
    match action {
        "new-file" => s.new_doc(tx),
        "new-tab" => {
            let id = s.alloc_id();
            s.docs.push(Doc::untitled(id));
            s.active = s.docs.len() - 1;
            s.outline.clear();
            s.outline_active = 0;
            s.revision = 0;
            s.match_cursor = 0;
            s.set_native_title(tx);
            s.toast("已新建文档");
        }
        "new-window" => s.toast("当前版本只支持单窗口"),
        "open-file" => s.open_dialog(tx),
        "open-folder" => s.open_folder_dialog(tx),
        "reload-file" => s.reload_active(tx),
        "save" => s.save(tx),
        "save-as" => s.save_as(tx),
        "export-html" => s.export_html(tx),
        "settings" => {
            s.dialog = Some(DialogKind::Settings);
        }
        "close-tab" => s.close_active(tx),
        "close-window" => tx.close_window(),
        "undo" => {
            s.active_doc_mut().edit.undo();
            s.doc_changed(tx);
        }
        "redo" => {
            s.active_doc_mut().edit.redo();
            s.doc_changed(tx);
        }
        "bold" => s.wrap_selection("**", "**", "粗体文字", tx),
        "italic" => s.wrap_selection("*", "*", "斜体文字", tx),
        "strike" => s.wrap_selection("~~", "~~", "删除线文字", tx),
        "inline-code" => s.wrap_selection("`", "`", "代码", tx),
        "cut" => s.cut_selection(tx),
        "copy" => s.copy_selection(tx),
        "paste" => s.toast("请按 Ctrl+V 粘贴"),
        "select-all" => s.select_all(tx),
        "find" => s.open_find(false, tx),
        "replace" => s.open_find(true, tx),
        "insert-image" => s.insert_image_dialog(tx),
        "insert-link" => s.wrap_selection("[", "](https://)", "链接文字", tx),
        "insert-table" => s.insert_block(
            "| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |",
            tx,
        ),
        "insert-hr" => s.insert_block("---", tx),
        "insert-code" => s.insert_block("```\n\n```", tx),
        "insert-quote" => s.insert_block("> 引用", tx),
        "insert-task" => s.insert_block("- [ ] 待办事项", tx),
        "line-home" => s.line_home(tx),
        "line-end" => s.line_end(tx),
        "skin-hyperos" => {
            s.skin = Skin::Hyperos;
            s.toast("外观：HyperOS 4.0");
        }
        "skin-macos" => {
            s.skin = Skin::Macos;
            s.toast("外观：macOS · Mica");
        }
        "theme-system" => {
            s.theme = ThemeMode::System;
            s.toast("主题：跟随系统");
        }
        "theme-light" => {
            s.theme = ThemeMode::Light;
            s.toast("主题：亮色");
        }
        "theme-dark" => {
            s.theme = ThemeMode::Dark;
            s.toast("主题：暗色");
        }
        "mode-wysiwyg" => {
            s.mode = Mode::Wysiwyg;
            s.toast("已切到所见即所得视图");
        }
        "mode-reading" => {
            s.mode = Mode::Reading;
            s.toast("已切到阅读视图，此视图不可编辑");
        }
        "mode-source" => {
            s.mode = Mode::Source;
            s.toast("已切到源码视图，可逐字朗读与编辑");
        }
        "outline-prev" | "outline-next" => {
            if s.outline.is_empty() {
                s.toast("文档没有标题");
            } else {
                let n = s.outline.len();
                let step: isize = if action == "outline-next" { 1 } else { -1 };
                let cur = s.outline_active as isize;
                let next = (cur + step).rem_euclid(n as isize) as usize;
                s.outline_active = next;
                if let Some(h) = s.outline.get(next) {
                    tx.scroll_into_view(h.key.clone());
                }
            }
        }
        "doc-start" => {
            s.active_doc_mut().edit.set_caret(0);
        }
        "doc-end" => {
            let len = s.active_doc().edit.text.len();
            s.active_doc_mut().edit.set_caret(len);
        }
        "prev-tab" | "next-tab" => {
            if s.docs.len() > 1 {
                let n = s.docs.len();
                let next = if action == "next-tab" {
                    (s.active + 1) % n
                } else {
                    (s.active + n - 1) % n
                };
                s.switch_doc(next, tx);
            }
        }
        "shortcuts" => {
            s.dialog = Some(DialogKind::Shortcuts);
        }
        "open-logs" => s.toast("日志目录：%APPDATA%/mdview/logs"),
        "open-backups" => s.toast("备份目录：%APPDATA%/mdview/backups"),
        "update" => s.toast("当前已是最新版本。"),
        "auto-update" => {
            s.auto_update = !s.auto_update;
            s.toast(if s.auto_update {
                "已开启启动时检查更新"
            } else {
                "已关闭启动时检查更新"
            });
        }
        "about" => {
            s.dialog = Some(DialogKind::About);
        }
        other => {
            if let Some(rest) = other.strip_prefix("recent:") {
                if let Ok(i) = rest.parse::<usize>() {
                    if let Some(path) = s.recent.get(i).cloned() {
                        s.open_path(path, tx);
                    }
                }
            } else if other == "recent-clear" {
                s.recent.clear();
                s.toast("已清除最近记录");
            }
        }
    }
}

// ---- 键盘 ------------------------------------------------------------------

fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    s.toast.clear();
    if s.dialog.is_some() {
        if ev.key == Key::Escape {
            s.dialog = None;
            return true;
        }
        return false;
    }
    if s.menu_open.is_some() {
        if ev.key == Key::Escape {
            if s.sub_open.is_some() {
                s.sub_open = None;
            } else {
                s.menu_open = None;
            }
            return true;
        }
    }
    if ev.key == Key::Escape {
        if s.find_menu_open {
            s.find_menu_open = false;
            return true;
        }
        if s.find_open {
            s.close_find();
            return true;
        }
        s.menu_open = None;
        s.sub_open = None;
        return false;
    }
    if ev.key == Key::Enter && s.find_open {
        s.jump_match(!ev.mods.shift, tx);
        return true;
    }
    if ev.is_command('s') {
        if ev.mods.shift {
            s.save_as(tx);
        } else {
            s.save(tx);
        }
        return true;
    }
    if ev.is_command('o') {
        if ev.mods.shift {
            s.open_folder_dialog(tx);
        } else {
            s.open_dialog(tx);
        }
        return true;
    }
    if ev.is_command('n') {
        if ev.mods.shift {
            run_action(s, "new-window", tx);
        } else if ev.mods.ctrl || ev.mods.cmd {
            s.new_doc(tx);
        } else {
            s.new_doc(tx);
        }
        return true;
    }
    if ev.is_command('t') && !ev.mods.shift {
        run_action(s, "new-tab", tx);
        return true;
    }
    if ev.is_command('w') {
        s.close_active(tx);
        return true;
    }
    if ev.is_command('r') {
        s.reload_active(tx);
        return true;
    }
    if ev.is_command('f') {
        s.open_find(false, tx);
        return true;
    }
    if ev.is_command('h') {
        s.open_find(true, tx);
        return true;
    }
    if ev.is_command(',') {
        s.dialog = Some(DialogKind::Settings);
        return true;
    }
    if ev.is_command('/') {
        s.dialog = Some(DialogKind::Shortcuts);
        return true;
    }
    if ev.is_command('1') {
        s.mode = Mode::Wysiwyg;
        return true;
    }
    if ev.is_command('2') {
        s.mode = Mode::Reading;
        return true;
    }
    if ev.is_command('3') {
        s.mode = Mode::Source;
        return true;
    }
    if ev.is_command('b') {
        s.wrap_selection("**", "**", "粗体文字", tx);
        return true;
    }
    if ev.is_command('i') && !ev.mods.shift {
        s.wrap_selection("*", "*", "斜体文字", tx);
        return true;
    }
    if ev.is_command('x') && ev.mods.shift {
        s.wrap_selection("~~", "~~", "删除线文字", tx);
        return true;
    }
    if ev.is_command('e') {
        s.wrap_selection("`", "`", "代码", tx);
        return true;
    }
    if ev.is_command('k') {
        s.wrap_selection("[", "](https://)", "链接文字", tx);
        return true;
    }
    if ev.is_command('i') && ev.mods.shift {
        s.insert_image_dialog(tx);
        return true;
    }
    if ev.key == Key::Tab && ev.mods.ctrl {
        run_action(
            s,
            if ev.mods.shift {
                "prev-tab"
            } else {
                "next-tab"
            },
            tx,
        );
        return true;
    }
    false
}

// ---- 平台 / 文件工具 -------------------------------------------------------

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().replace('\\', "/").to_lowercase()
        == b.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn read_file(path: &Path) -> Result<(String, Enc), String> {
    let bytes = fs::read(path).map_err(|err| err.to_string())?;
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Ok((String::from_utf8_lossy(rest).into_owned(), Enc::Utf8Bom));
    }
    match String::from_utf8(bytes.clone()) {
        Ok(text) => Ok((text, Enc::Utf8)),
        Err(_) => {
            let (text, _, _) = GB18030.decode(&bytes);
            Ok((text.into_owned(), Enc::Gb18030))
        }
    }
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
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
    }
    let bytes = encode_text(text, enc);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = path.with_extension(format!("mdview-tmp-{stamp}"));
    let mut file = fs::File::create(&tmp).map_err(|err| err.to_string())?;
    file.write_all(&bytes).map_err(|err| err.to_string())?;
    file.sync_all().ok();
    drop(file);
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        fs::write(path, &bytes).map_err(|err2| format!("{err}; {err2}"))?;
    }
    Ok(())
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt"))
}

fn collect_markdown(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 || out.len() >= MAX_WORKSPACE_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for entry in items {
        if out.len() >= MAX_WORKSPACE_FILES {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            if matches!(
                name.as_str(),
                "node_modules" | "target" | "dist" | "build" | "out" | "vendor" | ".git"
            ) {
                continue;
            }
            collect_markdown(&path, out, depth + 1);
        } else if ft.is_file() && is_markdown(&path) {
            out.push(path);
        }
    }
}

fn walk_tree(dir: &Path, depth: usize, expanded: &HashSet<PathBuf>, out: &mut Vec<TreeEntry>) {
    if depth > 8 || out.len() >= MAX_WORKSPACE_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|e| {
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        ((!is_dir) as u8, e.file_name().to_string_lossy().to_lowercase())
    });
    for entry in items {
        if out.len() >= MAX_WORKSPACE_FILES {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            if matches!(
                name.as_str(),
                "node_modules" | "target" | "dist" | "build" | "out" | "vendor" | ".git"
            ) {
                continue;
            }
            let is_expanded = expanded.contains(&path);
            out.push(TreeEntry {
                path: path.clone(),
                name,
                depth,
                is_dir: true,
                expanded: is_expanded,
            });
            if is_expanded {
                walk_tree(&path, depth + 1, expanded, out);
            }
        } else if ft.is_file() && is_markdown(&path) {
            out.push(TreeEntry {
                path,
                name,
                depth,
                is_dir: false,
                expanded: false,
            });
        }
    }
}

fn unique_asset_name(dir: &Path, src: &Path) -> String {
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".to_string());
    let ext = src
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut n = 0usize;
    loop {
        let candidate = if n == 0 {
            format!("{stem}{ext}")
        } else {
            format!("{stem}-{n}{ext}")
        };
        if !dir.join(&candidate).exists() {
            return candidate;
        }
        n += 1;
    }
}

fn preserve_case(replacement: &str, matched: &str) -> String {
    let has_alpha = matched.chars().any(|c| c.is_alphabetic());
    if !has_alpha {
        return replacement.to_string();
    }
    let all_upper = matched
        .chars()
        .filter(|c| c.is_alphabetic())
        .all(|c| c.is_uppercase());
    let all_lower = matched
        .chars()
        .filter(|c| c.is_alphabetic())
        .all(|c| c.is_lowercase());
    if all_upper {
        return replacement.to_uppercase();
    }
    if all_lower {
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

fn parse_outline(text: &str) -> Vec<Heading> {
    let mut out: Vec<Heading> = Vec::new();
    let mut offset = 0usize;
    let mut in_fence = false;
    for raw in text.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            offset += raw.len();
            continue;
        }
        if !in_fence {
            let hashes = trimmed.chars().take_while(|&c| c == '#').count();
            if (1..=6).contains(&hashes) {
                let rest = &trimmed[hashes..];
                if rest.starts_with(' ') || rest.is_empty() {
                    let title = rest.trim().trim_end_matches('#').trim().to_string();
                    if !title.is_empty() {
                        let key = format!("h{}", out.len());
                        out.push(Heading {
                            level: hashes as u8,
                            title,
                            byte: offset,
                            key,
                        });
                    }
                }
            }
        }
        offset += raw.len();
    }
    out
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn markdown_to_html(src: &str) -> String {
    let mut out = String::new();
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_buf = String::new();
    let mut in_list = false;
    let mut in_quote = false;
    for raw in src.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            if in_code {
                out.push_str(&format!(
                    "<pre><code class=\"language-{}\">{}</code></pre>\n",
                    escape_html(&code_lang),
                    escape_html(&code_buf)
                ));
                code_buf.clear();
                code_lang.clear();
                in_code = false;
            } else {
                if in_list {
                    out.push_str("</ul>\n");
                    in_list = false;
                }
                if in_quote {
                    out.push_str("</blockquote>\n");
                    in_quote = false;
                }
                in_code = true;
                code_lang = trimmed.trim_start_matches('`').trim().to_string();
            }
            continue;
        }
        if in_code {
            code_buf.push_str(raw);
            code_buf.push('\n');
            continue;
        }
        if trimmed.is_empty() {
            if in_list {
                out.push_str("</ul>\n");
                in_list = false;
            }
            if in_quote {
                out.push_str("</blockquote>\n");
                in_quote = false;
            }
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            if !in_list {
                out.push_str("<ul>\n");
                in_list = true;
            }
            out.push_str(&format!("<li>{}</li>\n", escape_html(rest)));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("> ") {
            if !in_quote {
                out.push_str("<blockquote>\n");
                in_quote = true;
            }
            out.push_str(&format!("<p>{}</p>\n", escape_html(rest)));
            continue;
        }
        if let Some((hashes, rest)) = trimmed
            .split_once(' ')
            .filter(|(h, _)| h.chars().all(|c| c == '#'))
            .map(|(h, r)| (h.len().min(6), r))
        {
            if hashes > 0 {
                if in_list {
                    out.push_str("</ul>\n");
                    in_list = false;
                }
                out.push_str(&format!("<h{hashes}>{}</h{hashes}>\n", escape_html(rest.trim())));
                continue;
            }
        }
        if matches!(trimmed, "---" | "***" | "___") {
            out.push_str("<hr>\n");
            continue;
        }
        if in_list {
            out.push_str("</ul>\n");
            in_list = false;
        }
        if in_quote {
            out.push_str("</blockquote>\n");
            in_quote = false;
        }
        out.push_str(&format!("<p>{}</p>\n", escape_html(trimmed)));
    }
    if in_code {
        out.push_str(&format!("<pre><code>{}</code></pre>\n", escape_html(&code_buf)));
    }
    if in_list {
        out.push_str("</ul>\n");
    }
    if in_quote {
        out.push_str("</blockquote>\n");
    }
    out
}

fn export_page(title: &str, src: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>{title}</title>\n<style>\n\
body {{ max-width: 820px; margin: 40px auto; padding: 0 24px; \
font: 16px/1.8 -apple-system, \"Segoe UI\", \"Microsoft YaHei\", sans-serif; color: #1f2328; }}\n\
pre {{ background: #f6f8fa; padding: 12px 16px; border-radius: 6px; overflow: auto; }}\n\
code {{ font-family: Consolas, \"Cascadia Code\", monospace; }}\n\
blockquote {{ margin: 12px 0; padding: 4px 16px; border-left: 4px solid #d0d7de; color: #57606a; }}\n\
hr {{ border: 0; border-top: 1px solid #d0d7de; }}\n\
</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        title = escape_html(title),
        body = markdown_to_html(src)
    )
}

// ---- 场景与入口 ------------------------------------------------------------

fn load_fixture() -> (PathBuf, String) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../src-tauri/tests/fixtures/syntax-all.md");
    let path = std::path::absolute(&path).unwrap_or(path);
    let text = fs::read_to_string(&path).unwrap_or_else(|_| {
        "# mdview × Rune\n\n- 示例文档\n- 未能读取 syntax-all.md\n".to_string()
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
    s.tree.clear();
    s.workspace = None;
    s.revision = 0;
    s.match_cursor = 0;
    s.outline_active = 0;
    s.sync_outline();
    s.push_recent(&path);
    s.toast.clear();
}

fn scene_empty(s: &mut State) {
    *s = State::default();
    s.theme = ThemeMode::Light;
}

fn scene_demo(s: &mut State) {
    open_fixture(s);
}

fn scene_reading(s: &mut State) {
    open_fixture(s);
    s.mode = Mode::Reading;
}

fn scene_source(s: &mut State) {
    open_fixture(s);
    s.mode = Mode::Source;
}

fn scene_dark(s: &mut State) {
    open_fixture(s);
    s.theme = ThemeMode::Dark;
}

fn scene_find(s: &mut State) {
    open_fixture(s);
    s.find_open = true;
    s.replace_open = true;
    s.find.replace_text("Markdown");
    s.replace.replace_text("MDView");
    s.match_cursor = 0;
}

fn scene_menu(s: &mut State) {
    open_fixture(s);
    s.menu_open = Some(MenuId::File);
}

fn scene_submenu(s: &mut State) {
    open_fixture(s);
    s.menu_open = Some(MenuId::File);
    s.sub_open = Some(5);
}

fn scene_viewmenu(s: &mut State) {
    open_fixture(s);
    s.menu_open = Some(MenuId::View);
    s.sub_open = Some(1);
}

fn scene_workspace(s: &mut State) {
    open_fixture(s);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../src-tauri/tests/fixtures");
    let dir = std::path::absolute(&path).unwrap_or(path);
    s.workspace = Some(dir);
    s.refresh_tree();
}

fn scene_ws_search(s: &mut State) {
    scene_workspace(s);
    s.ws_search.replace_text("Markdown");
    s.refresh_ws_hits();
}

fn scene_tabs(s: &mut State) {
    open_fixture(s);
    let id = s.alloc_id();
    let mut doc = Doc::untitled(id);
    doc.edit.insert("# 草稿\n\n另一个标签页里的内容。");
    s.docs.push(doc);
    s.active = 0;
    s.sync_outline();
}

fn scene_settings(s: &mut State) {
    open_fixture(s);
    s.dialog = Some(DialogKind::Settings);
}

fn scene_shortcuts(s: &mut State) {
    open_fixture(s);
    s.dialog = Some(DialogKind::Shortcuts);
}

fn scene_about(s: &mut State) {
    open_fixture(s);
    s.dialog = Some(DialogKind::About);
}

fn init_state() -> State {
    let mut state = State::default();
    let cli_path = std::env::args()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .and_then(|a| {
            let p = PathBuf::from(a);
            if p.is_file() {
                Some(p)
            } else {
                None
            }
        });
    if let Some(path) = cli_path {
        let abs = std::path::absolute(&path).unwrap_or(path);
        if let Ok((text, enc)) = read_file(&abs) {
            let id = state.alloc_id();
            state.docs = vec![Doc::from_text(id, Some(abs.clone()), text, enc)];
            state.active = 0;
            state.sync_outline();
            state.push_recent(&abs);
        }
    }
    state.mode = state.prefs.startup_view;
    state
}

fn main() {
    let spec = AppSpec::<State> {
        scenes: &[
            ("empty", scene_empty),
            ("demo", scene_demo),
            ("reading", scene_reading),
            ("source", scene_source),
            ("dark", scene_dark),
            ("find", scene_find),
            ("menu", scene_menu),
            ("submenu", scene_submenu),
            ("viewmenu", scene_viewmenu),
            ("workspace", scene_workspace),
            ("wssearch", scene_ws_search),
            ("tabs", scene_tabs),
            ("settings", scene_settings),
            ("shortcuts", scene_shortcuts),
            ("about", scene_about),
        ],
        ..AppSpec::new(APP_NAME, (1200.0, 820.0), init_state, view)
    };
    // 自绘标题栏：替换原生标题栏（保留 Windows 缩放边缘 / Aero Snap / 系统菜单），
    // 自己画窗口按钮，避免出现两条标题栏。
    rune::App::new(spec)
        .titlebar(rune::Titlebar::new(TITLE_H).controls(false))
        .run();
}
