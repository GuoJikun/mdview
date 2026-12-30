//! mdview on Rune：用 Rune 原生 GPU UI 重新实现 mdview 的主要功能。
//!
//! 当前实现：
//! - 多标签文档（新建 / 打开 / 另存 / 关闭 / 切换，脏标记）
//! - 三种视图：分栏（源码 + 预览）、阅读、源码
//! - 基于 rune-kit Markdown 的渲染（GFM 表格、代码高亮、可选中复制、链接）
//! - 源码编辑器（Rune TextEdit / TextArea：IME、撤销、多行、选区、粘贴）
//! - 文件侧栏（工作区 Markdown 列表）与大纲侧栏（点击跳转）
//! - 查找 / 替换 / 大小写 / 全部替换 / 命中高亮
//! - 行内格式与块插入工具条（粗体/斜体/代码/标题/引用/列表/表格/链接/分隔线）
//! - UTF-8 / UTF-8 BOM / GB18030 读写，原子保存，导出单文件 HTML
//! - 快捷键：Ctrl+S、Ctrl+Shift+S、Ctrl+O、Ctrl+N、Ctrl+W、Ctrl+F、Ctrl+1/2/3
//!
//! 说明：mdview 原始内核（停靠点投影 / 折叠标记 / 字节区间事务）尚未接入；
//! 当前用「源码编辑 + 实时 Markdown 预览」替代原 WYSIWYG 投影，其余外壳与
//! 文件能力在 Rune 上重新实现。

#![forbid(unsafe_code)]

use std::fs;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use encoding_rs::GB18030;
use rune::tok::type_;
use rune::{
    AppSpec, Cx, El, FileDialogOptions, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text,
    text_input,
};
use rune_kit::{Kit, Markdown, TextArea};

const APP_NAME: &str = "mdview (Rune)";
const MAX_WORKSPACE_FILES: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Enc {
    Utf8,
    Utf8Bom,
    Gb18030,
}

impl Enc {
    fn label(self) -> &'static str {
        match self {
            Enc::Utf8 => "UTF-8",
            Enc::Utf8Bom => "UTF-8 BOM",
            Enc::Gb18030 => "GB18030",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Split,
    Reading,
    Source,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeMode {
    System,
    Light,
    Dark,
}

struct Doc {
    id: u64,
    #[allow(dead_code)]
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
}

#[derive(Clone)]
struct Heading {
    level: u8,
    title: String,
    byte: usize,
    key: String,
}

struct State {
    docs: Vec<Doc>,
    active: usize,
    next_id: u64,
    mode: ViewMode,
    theme: ThemeMode,
    workspace: Option<PathBuf>,
    files: Vec<PathBuf>,
    outline: Vec<Heading>,
    find: TextEdit,
    replace: TextEdit,
    show_replace: bool,
    case_sensitive: bool,
    match_cursor: usize,
    status: String,
}

impl Default for State {
    fn default() -> Self {
        let mut state = Self {
            docs: Vec::new(),
            active: 0,
            next_id: 1,
            mode: ViewMode::Split,
            theme: ThemeMode::System,
            workspace: None,
            files: Vec::new(),
            outline: Vec::new(),
            find: TextEdit::default(),
            replace: TextEdit::default(),
            show_replace: false,
            case_sensitive: false,
            match_cursor: 0,
            status: "就绪".to_string(),
        };
        let id = state.alloc_id();
        state.docs.push(Doc::untitled(id));
        state
    }
}

impl State {
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn active_doc(&self) -> &Doc {
        &self.docs[self.active.min(self.docs.len().saturating_sub(1))]
    }

    fn active_doc_mut(&mut self) -> &mut Doc {
        let i = self.active.min(self.docs.len().saturating_sub(1));
        &mut self.docs[i]
    }

    fn window_title(&self) -> String {
        let doc = self.active_doc();
        let mark = if doc.dirty() { " ●" } else { "" };
        format!("{}{} — {}", doc.name(), mark, APP_NAME)
    }

    fn sync_title_and_outline(&mut self, tx: &mut Tx) {
        self.outline = parse_outline(&self.active_doc().edit.text);
        tx.set_title(self.window_title());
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
            self.sync_title_and_outline(tx);
            self.status = format!("已切换到：{}", self.active_doc().name());
            return;
        }
        match read_file(&abs) {
            Ok((text, enc)) => {
                let id = self.alloc_id();
                self.docs
                    .push(Doc::from_text(id, Some(abs.clone()), text, enc));
                self.active = self.docs.len() - 1;
                self.match_cursor = 0;
                self.sync_title_and_outline(tx);
                self.status = format!("已打开：{}（{}）", self.active_doc().name(), enc.label());
                if let Some(ws) = &self.workspace {
                    if !abs.starts_with(ws) {
                        self.workspace = abs.parent().map(Path::to_path_buf);
                        self.refresh_files();
                    }
                }
            }
            Err(err) => self.status = format!("打开失败：{err}"),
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
            Err(err) => s.status = format!("打开对话框失败：{err}"),
        });
    }

    fn open_folder_dialog(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "打开文件夹（作为工作区）".to_string(),
            ..Default::default()
        };
        tx.open_folder(options, |s: &mut State, result, tx| match result {
            Ok(Some(dir)) => {
                s.workspace = Some(dir);
                s.refresh_files();
                s.status = format!(
                    "工作区：{}（{} 个 Markdown 文件）",
                    s.workspace
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    s.files.len()
                );
                tx.set_title(s.window_title());
            }
            Ok(None) => {}
            Err(err) => s.status = format!("打开文件夹失败：{err}"),
        });
    }

    fn refresh_files(&mut self) {
        let Some(root) = self.workspace.clone() else {
            self.files.clear();
            return;
        };
        let mut files = Vec::new();
        collect_markdown(&root, &mut files, 0);
        files.sort_by(|a, b| {
            a.to_string_lossy()
                .to_lowercase()
                .cmp(&b.to_string_lossy().to_lowercase())
        });
        files.truncate(MAX_WORKSPACE_FILES);
        self.files = files;
    }

    fn new_doc(&mut self, tx: &mut Tx) {
        let pristine = {
            let d = self.active_doc();
            d.path.is_none() && !d.dirty() && d.edit.text.trim().is_empty()
        };
        if pristine {
            self.status = "当前已经是空白未命名文档".to_string();
            tx.set_title(self.window_title());
            return;
        }
        let id = self.alloc_id();
        self.docs.push(Doc::untitled(id));
        self.active = self.docs.len() - 1;
        self.match_cursor = 0;
        self.sync_title_and_outline(tx);
        self.status = "已新建未命名文档".to_string();
    }

    fn switch_doc(&mut self, index: usize, tx: &mut Tx) {
        if index >= self.docs.len() || index == self.active {
            return;
        }
        self.active = index;
        self.match_cursor = 0;
        self.sync_title_and_outline(tx);
        self.status = format!("切换到：{}", self.active_doc().name());
    }

    fn close_active(&mut self, tx: &mut Tx) {
        if self.docs.len() == 1 {
            if self.active_doc().dirty() {
                self.status = "有未保存的改动，先保存再关闭".to_string();
                return;
            }
            let id = self.alloc_id();
            self.docs[0] = Doc::untitled(id);
            self.active = 0;
            self.match_cursor = 0;
            self.sync_title_and_outline(tx);
            self.status = "已重置为未命名文档".to_string();
            return;
        }
        if self.active_doc().dirty() {
            self.status = "有未保存的改动，先保存再关闭标签".to_string();
            return;
        }
        self.docs.remove(self.active);
        if self.active >= self.docs.len() {
            self.active = self.docs.len() - 1;
        }
        self.match_cursor = 0;
        self.sync_title_and_outline(tx);
        self.status = format!("已切换到：{}", self.active_doc().name());
        self.refresh_files();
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
        }
        tx.save_file(options, |s: &mut State, result, tx| match result {
            Ok(Some(path)) => s.write_active_to(path, tx),
            Ok(None) => {}
            Err(err) => s.status = format!("保存对话框失败：{err}"),
        });
    }

    fn write_active_to(&mut self, path: PathBuf, tx: &mut Tx) {
        let abs = std::path::absolute(&path).unwrap_or(path);
        let doc = self.active_doc_mut();
        match write_file(&abs, &doc.edit.text, doc.encoding) {
            Ok(()) => {
                doc.path = Some(abs.clone());
                doc.saved = doc.edit.text.clone();
                self.status = format!("已保存：{}", abs.display());
                self.sync_title_and_outline(tx);
                self.refresh_files();
            }
            Err(err) => self.status = format!("保存失败：{err}"),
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
            title: "导出单文件 HTML".to_string(),
            file_name: Some(format!("{stem}.html")),
            ..Default::default()
        }
        .filter("HTML", &["html"]);
        if let Some(dir) = dir {
            options.directory = Some(dir);
        }
        tx.save_file(options, |s: &mut State, result, _tx| match result {
            Ok(Some(path)) => {
                let html = export_page(&s.active_doc().name(), &s.active_doc().edit.text);
                match write_file(&path, &html, Enc::Utf8) {
                    Ok(()) => s.status = format!("已导出：{}", path.display()),
                    Err(err) => s.status = format!("导出失败：{err}"),
                }
            }
            Ok(None) => {}
            Err(err) => s.status = format!("导出失败：{err}"),
        });
    }

    fn apply_source_edit(&mut self, tx: &mut Tx) {
        self.match_cursor = 0;
        self.outline = parse_outline(&self.active_doc().edit.text);
        tx.set_title(self.window_title());
    }

    fn wrap_selection(&mut self, prefix: &str, suffix: &str, placeholder: &str) {
        let doc = self.active_doc_mut();
        let (a, b) = doc.edit.range();
        let selected = doc.edit.text.get(a..b).unwrap_or("").to_string();
        let inner = if selected.is_empty() {
            placeholder.to_string()
        } else {
            selected.clone()
        };
        let replacement_len = prefix.len() + inner.len() + suffix.len();
        doc.edit.set_selection(a, b);
        doc.edit.insert(&format!("{prefix}{inner}{suffix}"));
        let start = a + prefix.len();
        if selected.is_empty() {
            doc.edit.set_selection(start, start + inner.len());
        } else {
            doc.edit.set_caret(a + replacement_len);
        }
    }

    fn insert_at_caret(&mut self, text_to_insert: &str) {
        let doc = self.active_doc_mut();
        let (a, b) = doc.edit.range();
        doc.edit.set_selection(a, b);
        doc.edit.insert(text_to_insert);
    }

    fn insert_block(&mut self, block: &str) {
        let doc = self.active_doc_mut();
        let text = &doc.edit.text;
        let (_, b) = doc.edit.range();
        let needs_lead = b > 0 && !text[..b].ends_with("\n\n");
        let needs_tail = b < text.len() && !text[b..].starts_with('\n');
        let insert = format!(
            "{}{}{}{}",
            if needs_lead { "\n\n" } else { "" },
            block,
            if needs_tail { "\n" } else { "" },
            ""
        );
        doc.edit.set_selection(b, b);
        doc.edit.insert(&insert);
        let caret = b + insert.len();
        doc.edit.set_caret(caret);
    }

    fn find_ranges(&self) -> Vec<Range<usize>> {
        search_ranges(
            &self.active_doc().edit.text,
            &self.find.text,
            self.case_sensitive,
        )
    }

    fn jump_match(&mut self, forward: bool, tx: &mut Tx) {
        let ranges = self.find_ranges();
        if ranges.is_empty() {
            self.status = "没有匹配".to_string();
            return;
        }
        let n = ranges.len();
        if forward {
            self.match_cursor = (self.match_cursor + 1) % n;
        } else {
            self.match_cursor = (self.match_cursor + n - 1) % n;
        }
        let i = self.match_cursor.min(n - 1);
        self.status = format!("匹配 {}/{}", i + 1, n);
        if self.mode != ViewMode::Source {
            tx.scroll_into_view(Markdown::highlight_key(i));
        } else {
            let range = ranges[i].clone();
            let doc = self.active_doc_mut();
            doc.edit.set_selection(range.start, range.end);
        }
    }

    fn replace_one(&mut self, tx: &mut Tx) {
        let ranges = self.find_ranges();
        if ranges.is_empty() {
            self.status = "没有可替换的匹配".to_string();
            return;
        }
        let range = ranges[self.match_cursor.min(ranges.len() - 1)].clone();
        let replacement = self.replace.text.clone();
        let doc = self.active_doc_mut();
        let mut next = String::with_capacity(doc.edit.text.len() + replacement.len());
        next.push_str(&doc.edit.text[..range.start]);
        next.push_str(&replacement);
        next.push_str(&doc.edit.text[range.end..]);
        doc.edit.replace_text_recorded(next);
        self.apply_source_edit(tx);
        self.status = "已替换".to_string();
    }

    fn replace_all(&mut self, tx: &mut Tx) {
        let ranges = self.find_ranges();
        if ranges.is_empty() {
            self.status = "没有可替换的匹配".to_string();
            return;
        }
        let replacement = self.replace.text.clone();
        let doc = self.active_doc_mut();
        let mut next = String::with_capacity(doc.edit.text.len());
        let mut last = 0usize;
        for range in &ranges {
            if range.start < last || range.end > doc.edit.text.len() {
                continue;
            }
            next.push_str(&doc.edit.text[last..range.start]);
            next.push_str(&replacement);
            last = range.end;
        }
        next.push_str(&doc.edit.text[last..]);
        let count = ranges.len();
        doc.edit.replace_text_recorded(next);
        self.apply_source_edit(tx);
        self.match_cursor = 0;
        self.status = format!("已替换 {count} 处");
    }

    fn cycle_theme(&mut self, tx: &mut Tx) {
        self.theme = match self.theme {
            ThemeMode::System => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::System,
        };
        tx.set_title(self.window_title());
    }

    fn preview_dark(&self, system_dark: bool) -> bool {
        match self.theme {
            ThemeMode::System => system_dark,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    }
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
        // Windows 某些文件系统上 rename 不能覆盖已有文件，退回到直接写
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

fn parse_outline(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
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

fn search_ranges(text: &str, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    if case_sensitive {
        return text.match_indices(query).map(|(i, m)| i..i + m.len()).collect();
    }
    let hay = text.to_lowercase();
    let needle = query.to_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = hay[from..].find(&needle) {
        let start = from + pos;
        let end = start + needle.len();
        if end <= text.len() {
            out.push(start..end);
        }
        from = (start + needle.len().max(1)).min(hay.len().max(1));
        if from >= hay.len() {
            break;
        }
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
        if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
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

// ---- UI --------------------------------------------------------------------

fn btn(
    k: &Kit,
    key: &str,
    label: impl Into<String>,
    active: bool,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    let fill = if active { k.c.bg_accent } else { k.c.layer_02 };
    let fg = if active { k.c.text_inverse } else { k.c.text_base };
    let border = if active { k.c.bg_accent } else { k.c.border_base };
    el()
        .key(key)
        .role("button")
        .label(label.clone())
        .focusable(true)
        .center()
        .h(28.0)
        .px(9.0)
        .radius(6.0)
        .fill(fill)
        .border(1.0, border)
        .hover_fill(k.c.layer_03)
        .child(text(label).font(type_::LABEL).color(fg))
        .on_press(move |s: &mut State, tx: &mut Tx| on_press(s, tx))
}

fn tab_view(s: &State, k: &Kit) -> El {
    let dark = k.dark;
    let mut tabs = row().gap(4.0).center_y();
    for (i, doc) in s.docs.iter().enumerate() {
        let active = i == s.active;
        let label = format!("{}{}", doc.name(), if doc.dirty() { " ●" } else { "" });
        let fill = if active { k.c.layer_02 } else { k.c.layer_01 };
        let fg = if active { k.c.text_base } else { k.c.text_muted };
        let tab_key = format!("tab-{}", doc.id);
        let mut tab = row()
            .key(tab_key)
            .role("tab")
            .label(label.clone())
            .focusable(true)
            .center()
            .h(28.0)
            .px(10.0)
            .gap(6.0)
            .radius(6.0)
            .fill(fill)
            .border(1.0, if active { k.c.border_strong } else { k.c.border_base })
            .child(text(label).font(type_::LABEL).color(fg))
            .on_press(move |s: &mut State, tx: &mut Tx| s.switch_doc(i, tx));
        if active && s.docs.len() > 1 {
            tab = tab.child(
                el()
                    .key(format!("tab-close-{}", doc.id))
                    .role("button")
                    .label("关闭标签")
                    .focusable(true)
                    .center()
                    .size(18.0, 18.0)
                    .radius(4.0)
                    .hover_fill(k.c.layer_03)
                    .child(text("×").font(type_::LABEL).color(k.c.text_muted))
                    .on_press(|s: &mut State, tx: &mut Tx| s.close_active(tx)),
            );
        }
        let _ = dark;
        tabs = tabs.child(tab);
    }
    tabs
}

fn sidebar(s: &State, k: &Kit) -> El {
    let dark = k.dark;
    let _ = dark;
    let mut left = col()
        .w(236.0)
        .h_full()
        .shrink()
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .radius(10.0)
        .clip_x()
        .clip_y();

    // 工作区
    let mut work = col().w_full().padding(10.0).gap(4.0);
    let ws_title = match &s.workspace {
        Some(ws) => format!("工作区 · {}", ws.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| ws.display().to_string())),
        None => "工作区（未打开）".to_string(),
    };
    work = work.child(
        row()
            .w_full()
            .center_y()
            .justify_between()
            .child(text(ws_title).font(type_::LABEL).color(k.c.text_muted))
            .child(btn(k, "open-folder-btn", "打开…", false, |s, tx| s.open_folder_dialog(tx))),
    );
    if s.workspace.is_some() {
        let root = s.workspace.clone().unwrap_or_default();
        let mut list = col().w_full().gap(1.0);
        if s.files.is_empty() {
            list = list.child(text("（没有 Markdown 文件）").font(type_::LABEL).color(k.c.text_faint));
        }
        for (i, path) in s.files.iter().enumerate() {
            let display = path
                .strip_prefix(&root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            let active = s
                .active_doc()
                .path
                .as_deref()
                .is_some_and(|p| same_path(p, path));
            let fill = if active { k.c.bg_accent.alpha(0.18) } else { k.c.layer_01 };
            let fg = if active { k.c.text_accent } else { k.c.text_base };
            let path_clone = path.clone();
            list = list.child(
                el()
                    .key(format!("ws-file-{i}"))
                    .role("button")
                    .label(display.clone())
                    .focusable(true)
                    .w_full()
                    .h(24.0)
                    .center_y()
                    .px(6.0)
                    .radius(5.0)
                    .fill(fill)
                    .hover_fill(k.c.layer_02)
                    .child(text(display).font(type_::LABEL).color(fg))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_path(path_clone.clone(), tx)),
            );
        }
        work = work.child(list.scroll(ScrollSpec { stick_bottom: false }).max_h(210.0));
    }
    left = left.child(work);

    left = left.child(el().w_full().h(1.0).fill(k.c.border_base));

    // 大纲
    let mut outline_col = col().key("outline-list").w_full().padding(10.0).gap(2.0);
    outline_col = outline_col.child(text(format!("大纲 · {}", s.outline.len())).font(type_::LABEL).color(k.c.text_muted));
    if s.outline.is_empty() {
        outline_col = outline_col.child(text("（无标题）").font(type_::LABEL).color(k.c.text_faint));
    }
    for (i, item) in s.outline.iter().enumerate() {
        let indent = (item.level.saturating_sub(1) as f32) * 10.0;
        let key = item.key.clone();
        outline_col = outline_col.child(
            el()
                .key(format!("outline-{i}"))
                .role("button")
                .label(item.title.clone())
                .focusable(true)
                .w_full()
                .h(24.0)
                .center_y()
                .pl(6.0 + indent)
                .pr(6.0)
                .radius(5.0)
                .hover_fill(k.c.layer_02)
                .child(text(item.title.clone()).font(type_::LABEL).color(k.c.text_base))
                .on_press(move |_s: &mut State, tx: &mut Tx| tx.scroll_into_view(key.clone())),
        );
    }
    left = left.child(
        outline_col
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false }),
    );
    left
}

fn find_bar(s: &State, k: &Kit) -> El {
    let ranges = s.find_ranges();
    let count_text = if s.find.text.trim().is_empty() {
        String::new()
    } else if ranges.is_empty() {
        "无结果".to_string()
    } else {
        format!("{}/{}", s.match_cursor.min(ranges.len().saturating_sub(1)) + 1, ranges.len())
    };
    let input = text_input(&s.find, type_::BODY)
        .key("find-input")
        .label("查找")
        .placeholder("查找", k.c.text_faint)
        .color(k.c.text_base)
        .w(220.0)
        .h(28.0)
        .px(8.0)
        .radius(6.0)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_base)
        .focus_border(k.c.border_focus)
        .on_edit(|s: &mut State| &mut s.find)
        .on_input_change(|s: &mut State, _tx: &mut Tx| {
            s.match_cursor = 0;
            s.status = "查找已更新".to_string();
        });
    let mut bar = row()
        .key("findbar")
        .w_full()
        .center_y()
        .gap(6.0)
        .px(14.0)
        .py(6.0)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .radius(8.0)
        .child(text("查找").font(type_::LABEL).color(k.c.text_muted))
        .child(input)
        .child(
            el()
                .key("find-prev")
                .role("button")
                .label("上一个")
                .focusable(true)
                .center()
                .size(28.0, 28.0)
                .radius(6.0)
                .border(1.0, k.c.border_base)
                .fill(k.c.layer_02)
                .hover_fill(k.c.layer_03)
                .child(text("↑").color(k.c.text_base))
                .on_press(|s: &mut State, tx: &mut Tx| s.jump_match(false, tx)),
        )
        .child(
            el()
                .key("find-next")
                .role("button")
                .label("下一个")
                .focusable(true)
                .center()
                .size(28.0, 28.0)
                .radius(6.0)
                .border(1.0, k.c.border_base)
                .fill(k.c.layer_02)
                .hover_fill(k.c.layer_03)
                .child(text("↓").color(k.c.text_base))
                .on_press(|s: &mut State, tx: &mut Tx| s.jump_match(true, tx)),
        )
        .child(text(count_text).font(type_::LABEL).color(k.c.text_muted))
        .child(btn(k, "find-case", "Aa", s.case_sensitive, |s, _| {
            s.case_sensitive = !s.case_sensitive;
            s.match_cursor = 0;
        }))
        .child(btn(k, "find-replace-toggle", if s.show_replace { "收起替换" } else { "替换" }, s.show_replace, |s, _| {
            s.show_replace = !s.show_replace;
        }));

    if s.show_replace {
        let repl = text_input(&s.replace, type_::BODY)
            .key("replace-input")
            .label("替换为")
            .placeholder("替换为", k.c.text_faint)
            .color(k.c.text_base)
            .w(220.0)
            .h(28.0)
            .px(8.0)
            .radius(6.0)
            .fill(k.c.bg_base)
            .border(1.0, k.c.border_base)
            .focus_border(k.c.border_focus)
            .on_edit(|s: &mut State| &mut s.replace)
            .on_input_change(|s: &mut State, _tx: &mut Tx| {
                s.status = "替换内容已更新".to_string();
            });
        bar = bar
            .child(repl)
            .child(btn(k, "replace-one", "替换", false, |s, tx| s.replace_one(tx)))
            .child(btn(k, "replace-all", "全部替换", false, |s, tx| s.replace_all(tx)));
    }
    bar
}

fn toolbar(s: &State, k: &Kit) -> El {
    let row1 = row()
        .w_full()
        .center_y()
        .gap(6.0)
        .child(text(APP_NAME).font(type_::LABEL).color(k.c.text_accent))
        .child(
            row()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .scroll_x()
                .child(tab_view(s, k)),
        )
        .child(btn(k, "new-btn", "新建", false, |s, tx| s.new_doc(tx)))
        .child(btn(k, "open-btn", "打开", false, |s, tx| s.open_dialog(tx)))
        .child(btn(k, "save-btn", "保存", false, |s, tx| s.save(tx)))
        .child(btn(k, "save-as-btn", "另存为", false, |s, tx| s.save_as(tx)))
        .child(btn(k, "export-btn", "导出 HTML", false, |s, tx| s.export_html(tx)))
        .child(btn(k, "theme-btn", "主题", false, |s, tx| s.cycle_theme(tx)))
        .child(btn(k, "close-btn", "关闭", false, |s, tx| s.close_active(tx)));

    let mode_bar = row()
        .w_full()
        .center_y()
        .gap(4.0)
        .child(text("视图").font(type_::LABEL).color(k.c.text_muted))
        .child(btn(k, "mode-split", "分栏 Ctrl+1", s.mode == ViewMode::Split, |s, _| s.mode = ViewMode::Split))
        .child(btn(k, "mode-reading", "阅读 Ctrl+2", s.mode == ViewMode::Reading, |s, _| s.mode = ViewMode::Reading))
        .child(btn(k, "mode-source", "源码 Ctrl+3", s.mode == ViewMode::Source, |s, _| s.mode = ViewMode::Source))
        .child(el().w(8.0))
        .child(text("格式").font(type_::LABEL).color(k.c.text_muted))
        .child(btn(k, "fmt-bold", "B", false, |s, _| s.wrap_selection("**", "**", "粗体")))
        .child(btn(k, "fmt-italic", "I", false, |s, _| s.wrap_selection("*", "*", "斜体")))
        .child(btn(k, "fmt-code", "`代码`", false, |s, _| s.wrap_selection("`", "`", "代码")))
        .child(btn(k, "fmt-h2", "H2", false, |s, _| s.insert_at_caret("\n## 标题\n")))
        .child(btn(k, "fmt-quote", "引用", false, |s, _| s.insert_at_caret("\n> 引用\n")))
        .child(btn(k, "fmt-ul", "列表", false, |s, _| s.insert_at_caret("\n- 列表项\n")))
        .child(btn(k, "fmt-link", "链接", false, |s, _| s.wrap_selection("[", "](https://)", "链接")))
        .child(btn(k, "fmt-table", "表格", false, |s, _| s.insert_block("| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |")))
        .child(btn(k, "fmt-hr", "分隔线", false, |s, _| s.insert_block("---")));

    col().w_full().gap(6.0).child(row1).child(mode_bar)
}

fn preview_view(s: &State, k: &Kit) -> El {
    let doc = s.active_doc();
    let src = doc.edit.text.clone();
    let ranges = s.find_ranges();
    let mut md = Markdown::new(src.clone())
        .key("mdview-preview")
        .selectable(true)
        .copy_source(true)
        .on_link_tx(|_s: &mut State, url: &str, tx: &mut Tx| {
            let _ = tx.open_url(url);
        });
    if !ranges.is_empty() {
        md = md.highlights(ranges);
    }
    if !s.outline.is_empty() {
        let keys: Vec<(usize, String)> = s
            .outline
            .iter()
            .map(|h| (h.byte, h.key.clone()))
            .collect();
        md = md.block_keys(keys);
    }
    let content = if src.trim().is_empty() {
        let doc = s.active_doc();
        if doc.path.is_none() {
            col()
                .w_full()
                .h_full()
                .center()
                .gap(12.0)
                .padding(40.0)
                .child(text("mdview × Rune").font(type_::TITLE).color(k.c.text_base))
                .child(
                    text("Rust 原生 GPU 渲染的 Markdown 编辑器。新建、打开文件，或打开文件夹作为工作区。")
                        .font(type_::BODY)
                        .color(k.c.text_muted)
                        .wrap(),
                )
                .child(
                    row()
                        .gap(8.0)
                        .child(btn(k, "empty-new", "新建", false, |s, tx| s.new_doc(tx)))
                        .child(btn(k, "empty-open", "打开文件", false, |s, tx| s.open_dialog(tx)))
                        .child(btn(k, "empty-folder", "打开文件夹", false, |s, tx| s.open_folder_dialog(tx))),
                )
        } else {
            col().w_full().padding(40.0).child(
                text("（空文档）")
                    .font(type_::BODY)
                    .color(k.c.text_faint),
            )
        }
    } else {
        col().w_full().padding(24.0).child(md.build(k))
    };
    col()
        .key("preview-scroll")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(k.c.page)
        .radius(10.0)
        .border(1.0, k.c.border_base)
        .clip_x()
        .clip_y()
        .child(
            col()
                .w_full()
                .h_full()
                .scroll(ScrollSpec { stick_bottom: false })
                .child(content),
        )
}

fn source_view(s: &State, k: &Kit) -> El {
    let doc = s.active_doc();
    let editor = TextArea::new(&doc.edit)
        .label("Markdown 源码")
        .width(None)
        .auto_grow(30, 100000)
        .return_inserts_newline(true)
        .indent_with_tab(true)
        .on_edit(|s: &mut State| &mut s.active_doc_mut().edit)
        .build(k);
    col()
        .key("source-scroll")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(k.c.page)
        .radius(10.0)
        .border(1.0, k.c.border_base)
        .clip_x()
        .clip_y()
        .child(
            col()
                .w_full()
                .h_full()
                .padding(10.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(editor),
        )
}

fn status_bar(s: &State, k: &Kit) -> El {
    let doc = s.active_doc();
    let src = &doc.edit.text;
    let words = src.chars().filter(|c| !c.is_whitespace()).count();
    let blocks = src
        .split("\n\n")
        .filter(|b| !b.trim().is_empty())
        .count()
        .max(if src.trim().is_empty() { 1 } else { 0 });
    let blocks = blocks.max(
        src.lines()
            .fold((0usize, false), |(count, in_block), line| {
                if line.trim().is_empty() {
                    (count, false)
                } else if in_block {
                    (count, true)
                } else {
                    (count + 1, true)
                }
            })
            .0,
    );
    let lines = src.lines().count();
    let mode = match s.mode {
        ViewMode::Split => "分栏",
        ViewMode::Reading => "阅读",
        ViewMode::Source => "源码",
    };
    let path = doc
        .path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "未命名".to_string());
    row()
        .key("statusbar")
        .w_full()
        .center_y()
        .gap(14.0)
        .px(14.0)
        .py(6.0)
        .radius(8.0)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(text(format!("{} 块", blocks)).font(type_::LABEL).color(k.c.text_muted))
        .child(text(format!("{} 字符", words)).font(type_::LABEL).color(k.c.text_muted))
        .child(text(format!("{} 行", lines)).font(type_::LABEL).color(k.c.text_muted))
        .child(text(format!("{} · {}", mode, doc.encoding.label())).font(type_::LABEL).color(k.c.text_muted))
        .child(
            text(s.status.clone())
                .font(type_::LABEL)
                .color(k.c.text_accent)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(text(path).font(type_::LABEL).color(k.c.text_faint))
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = s.preview_dark(cx.system_dark());
    let k = Kit::neutral(dark);

    let main_pane: El = match s.mode {
        ViewMode::Split => row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .min_w(0.0)
            .gap(10.0)
            .child(el().w_full().h_full().min_w(0.0).grow(1.0).flex_basis(0.0).child(source_view(s, &k)))
            .child(el().w_full().h_full().min_w(0.0).grow(1.0).flex_basis(0.0).child(preview_view(s, &k))),
        ViewMode::Reading => preview_view(s, &k),
        ViewMode::Source => source_view(s, &k),
    };

    let body = if s.mode == ViewMode::Reading {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .min_w(0.0)
            .gap(10.0)
            .child(sidebar(s, &k))
            .child(el().w_full().h_full().min_w(0.0).grow(1.0).flex_basis(0.0).child(main_pane))
    } else {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .min_w(0.0)
            .gap(10.0)
            .child(sidebar(s, &k))
            .child(el().w_full().h_full().min_w(0.0).grow(1.0).flex_basis(0.0).child(main_pane))
    };

    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(k.c.page)
        .padding(10.0)
        .gap(8.0)
        .child(toolbar(s, &k))
        .child(find_bar(s, &k))
        .child(body)
        .child(status_bar(s, &k))
        .on_key_preview(on_key)
}

fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('s') {
        if ev.mods.shift {
            s.save_as(tx);
        } else {
            s.save(tx);
        }
        return true;
    }
    if ev.is_command('o') {
        s.open_dialog(tx);
        return true;
    }
    if ev.is_command('n') {
        s.new_doc(tx);
        return true;
    }
    if ev.is_command('w') {
        s.close_active(tx);
        return true;
    }
    if ev.is_command('f') {
        tx.focus("find-input", true);
        return true;
    }
    if ev.is_command('1') {
        s.mode = ViewMode::Split;
        return true;
    }
    if ev.is_command('2') {
        s.mode = ViewMode::Reading;
        return true;
    }
    if ev.is_command('3') {
        s.mode = ViewMode::Source;
        return true;
    }
    if ev.key == Key::Tab && ev.mods.ctrl {
        let next = (s.active + 1) % s.docs.len();
        s.switch_doc(next, tx);
        return true;
    }
    false
}

fn scene_demo(s: &mut State) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../src-tauri/tests/fixtures/syntax-all.md");
    let path = std::path::absolute(&path).unwrap_or(path);
    let text = fs::read_to_string(&path).unwrap_or_else(|_| {
        "# mdview × Rune\n\n- 示例文档\n- 未能读取 syntax-all.md\n".to_string()
    });
    let id = s.alloc_id();
    s.docs = vec![Doc::from_text(id, Some(path.clone()), text, Enc::Utf8)];
    s.active = 0;
    s.workspace = path.parent().map(Path::to_path_buf);
    s.refresh_files();
    s.outline = parse_outline(&s.active_doc().edit.text);
    s.status = format!("demo 场景：{}", s.active_doc().name());
}

fn init_state() -> State {
    let mut state = State::default();
    let cli_path = std::env::args()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .map(PathBuf::from);
    if let Some(path) = cli_path {
        let abs = std::path::absolute(&path).unwrap_or(path);
        if let Ok((text, enc)) = read_file(&abs) {
            let id = state.alloc_id();
            state.docs = vec![Doc::from_text(id, Some(abs.clone()), text, enc)];
            state.active = 0;
            state.workspace = abs.parent().map(Path::to_path_buf);
            state.refresh_files();
            state.outline = parse_outline(&state.active_doc().edit.text);
            state.status = format!("已打开：{}", state.active_doc().name());
        }
    }
    state
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[("demo", scene_demo)],
        ..AppSpec::new("mdview × Rune", (1200.0, 820.0), init_state, view)
    });
}
