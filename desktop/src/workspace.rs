//! 工作区文件管理：懒加载目录树、新建 / 重命名 / 删除、全文搜索。
//! 目录逻辑与 Tauri 版 `src-tauri/src/workspace.rs` 保持同一套规则（白名单过滤、
//! 排序、路径不越界、搜索上限）。

use std::path::{Component, Path, PathBuf};

pub const MAX_ENTRIES: usize = 1000;
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "vendor",
    "Library",
    "AppData",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub dir: bool,
}

#[derive(Debug, Clone)]
pub struct FolderListing {
    pub path: String,
    pub name: String,
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt"))
}

pub fn read_dir(dir: &Path) -> Result<FolderListing, String> {
    let meta = std::fs::metadata(dir).map_err(|err| format!("读不到目录：{err}"))?;
    if !meta.is_dir() {
        return Err("这个路径不是目录".to_string());
    }
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| dir.display().to_string());
    let iter = std::fs::read_dir(dir).map_err(|err| format!("读不到目录：{err}"))?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for item in iter {
        let Ok(item) = item else { continue };
        let path = item.path();
        let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        let Ok(ft) = item.file_type() else { continue };
        let is_dir = if ft.is_symlink() {
            std::fs::metadata(&path)
                .map(|m| m.is_dir())
                .unwrap_or(false)
        } else {
            ft.is_dir()
        };
        if file_name.starts_with('.') {
            continue;
        }
        if is_dir {
            if SKIP_DIRS.contains(&file_name.as_str()) {
                continue;
            }
        } else if !is_markdown(&path) {
            continue;
        }
        if entries.len() >= MAX_ENTRIES {
            truncated = true;
            break;
        }
        entries.push(Entry {
            name: file_name,
            path: path.to_string_lossy().to_string(),
            dir: is_dir,
        });
    }
    sort_entries(&mut entries);
    Ok(FolderListing {
        path: dir.to_string_lossy().to_string(),
        name,
        entries,
        truncated,
    })
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

pub fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn inside_root(root: &Path, path: &Path) -> bool {
    let root = normalize_lexical(&absolute(root));
    let path = normalize_lexical(&absolute(path));
    path != root && path.starts_with(&root)
}

pub fn within_root(root: &Path, path: &Path) -> bool {
    let root = normalize_lexical(&absolute(root));
    let path = normalize_lexical(&absolute(path));
    path.starts_with(&root)
}

fn clean_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("名称不能为空".to_string());
    }
    if name == "." || name == ".." {
        return Err("名称不可用".to_string());
    }
    if name.starts_with('.') {
        return Err("名称不能以 . 开头（隐藏项不会显示在侧栏）".to_string());
    }
    if name.contains(['/', '\\', '\0']) || name.chars().any(|c| c.is_control()) {
        return Err("名称里不能包含路径分隔符或控制字符".to_string());
    }
    Ok(name.to_string())
}

fn ensure_dir(dir: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(dir).map_err(|err| format!("读不到目录：{err}"))?;
    if !meta.is_dir() {
        return Err("这个路径不是目录".to_string());
    }
    Ok(())
}

fn entry_of(path: &Path, dir: bool) -> Entry {
    Entry {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: path.to_string_lossy().into_owned(),
        dir,
    }
}

pub fn create_file(dir: &Path, name: &str) -> Result<Entry, String> {
    let dir = absolute(dir);
    ensure_dir(&dir)?;
    let mut name = clean_name(name)?;
    if !is_markdown(Path::new(&name)) {
        if Path::new(&name).extension().is_none() {
            name.push_str(".md");
        } else {
            return Err("这里只管理 Markdown 文件（.md / .markdown / .txt）".to_string());
        }
    }
    let path = dir.join(&name);
    if path.exists() {
        return Err(format!("已存在同名项目：{name}"));
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::AlreadyExists => format!("已存在同名项目：{name}"),
            _ => format!("新建文件失败：{err}"),
        })?;
    Ok(entry_of(&path, false))
}

pub fn create_folder(dir: &Path, name: &str) -> Result<Entry, String> {
    let dir = absolute(dir);
    ensure_dir(&dir)?;
    let name = clean_name(name)?;
    let path = dir.join(&name);
    if path.exists() {
        return Err(format!("已存在同名项目：{name}"));
    }
    std::fs::create_dir(&path).map_err(|err| format!("新建文件夹失败：{err}"))?;
    Ok(entry_of(&path, true))
}

pub fn rename_entry(path: &Path, new_name: &str) -> Result<Entry, String> {
    let path = absolute(path);
    let meta = std::fs::metadata(&path).map_err(|err| format!("找不到要重命名的项目：{err}"))?;
    let is_dir = meta.is_dir();
    let old_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "这个路径没有文件名，无法重命名".to_string())?
        .to_string();
    let mut name = clean_name(new_name)?;
    if !is_dir && !is_markdown(Path::new(&name)) {
        if Path::new(&name).extension().is_none() {
            let ext = Path::new(&old_name)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("md");
            name = format!("{name}.{ext}");
        } else {
            return Err("这里只管理 Markdown 文件（.md / .markdown / .txt）".to_string());
        }
    }
    if name == old_name {
        return Ok(Entry {
            name,
            path: path.to_string_lossy().into_owned(),
            dir: is_dir,
        });
    }
    let parent = path
        .parent()
        .ok_or_else(|| "这个路径没有所在目录，无法重命名".to_string())?;
    let target = parent.join(&name);
    let case_only = old_name.to_lowercase() == name.to_lowercase();
    if target.exists() && !case_only {
        return Err(format!("已存在同名项目：{name}"));
    }
    std::fs::rename(&path, &target).map_err(|err| format!("重命名失败：{err}"))?;
    Ok(entry_of(&target, is_dir))
}

pub fn delete_entry(path: &Path) -> Result<(), String> {
    let path = absolute(path);
    let meta =
        std::fs::symlink_metadata(&path).map_err(|err| format!("找不到要删除的项目：{err}"))?;
    let kind = meta.file_type();
    let result = if kind.is_symlink() {
        std::fs::remove_file(&path)
    } else if kind.is_dir() {
        std::fs::remove_dir_all(&path)
    } else {
        std::fs::remove_file(&path)
    };
    result.map_err(|err| format!("删除失败：{err}"))
}

/// 路径重命名后的新位置映射（文件本身或其所在目录被改名）。
pub fn rebased(old: &Path, new: &Path, candidate: &Path) -> Option<PathBuf> {
    let old = normalize_lexical(&absolute(old));
    let new = normalize_lexical(&absolute(new));
    let candidate = normalize_lexical(&absolute(candidate));
    if candidate == old {
        return Some(new);
    }
    candidate.strip_prefix(&old).ok().map(|rel| new.join(rel))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub path: String,
    pub name: String,
    pub line: usize,
    pub column: usize,
    pub byte: usize,
    pub preview: String,
}

#[derive(Debug, Clone, Default)]
pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    pub truncated: bool,
    pub files_scanned: usize,
}

const SEARCH_MAX_HITS: usize = 200;
const SEARCH_MAX_FILES: usize = 2000;
const SEARCH_MAX_DEPTH: usize = 16;
const SEARCH_MAX_BYTES: u64 = 8 * 1024 * 1024;

fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => t.to_string(),
        Err(_) => {
            let (s, _, _) = encoding_rs::GB18030.decode(bytes);
            s.into_owned()
        }
    }
}

pub fn search(root: &Path, query: &str, case_sensitive: bool) -> Result<SearchResult, String> {
    let root = absolute(root);
    ensure_dir(&root)?;
    let query = query.trim();
    if query.is_empty() {
        return Ok(SearchResult::default());
    }
    let needle = if case_sensitive {
        query.to_string()
    } else {
        query.to_lowercase()
    };
    let mut result = SearchResult::default();
    let mut stopped = false;
    search_dir(&root, 0, &needle, case_sensitive, &mut result, &mut stopped);
    Ok(result)
}

fn search_dir(
    dir: &Path,
    depth: usize,
    needle: &str,
    case_sensitive: bool,
    result: &mut SearchResult,
    stopped: &mut bool,
) {
    if *stopped {
        return;
    }
    if depth > SEARCH_MAX_DEPTH {
        result.truncated = true;
        return;
    }
    let Ok(iter) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = iter.flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for entry in entries {
        if *stopped {
            return;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                search_dir(&path, depth + 1, needle, case_sensitive, result, stopped);
            }
            continue;
        }
        if !is_markdown(&path) {
            continue;
        }
        if result.files_scanned >= SEARCH_MAX_FILES {
            result.truncated = true;
            *stopped = true;
            return;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() > SEARCH_MAX_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let text = decode_text(&bytes);
        result.files_scanned += 1;
        let path_string = path.to_string_lossy().into_owned();
        let mut offset = 0usize;
        for (index, raw_line) in text.split_inclusive('\n').enumerate() {
            let line = raw_line.strip_suffix('\n').unwrap_or(raw_line);
            let line = line.strip_suffix('\r').unwrap_or(line);
            let matched = if case_sensitive {
                line.find(needle)
            } else {
                line.to_lowercase().find(needle)
            };
            if let Some(at) = matched {
                let lower = if case_sensitive {
                    None
                } else {
                    Some(line.to_lowercase())
                };
                let hay = lower.as_deref().unwrap_or(line);
                let column = hay
                    .get(..at)
                    .map(|prefix| prefix.chars().count() + 1)
                    .unwrap_or(1);
                let preview: String = line.trim().chars().take(200).collect();
                let byte = offset + at.min(line.len());
                result.hits.push(SearchHit {
                    path: path_string.clone(),
                    name: name.clone(),
                    line: index + 1,
                    column,
                    byte,
                    preview,
                });
                if result.hits.len() >= SEARCH_MAX_HITS {
                    result.truncated = true;
                    *stopped = true;
                    return;
                }
            }
            offset += raw_line.len();
        }
    }
}

// ---- 懒加载目录树模型 --------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub expanded: bool,
    pub children: Option<Vec<Node>>,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub expanded: bool,
    pub depth: usize,
}

pub fn from_entries(entries: Vec<Entry>) -> Vec<Node> {
    entries
        .into_iter()
        .map(|entry| Node {
            name: entry.name,
            path: entry.path,
            dir: entry.dir,
            expanded: false,
            children: None,
        })
        .collect()
}

pub fn same_path(a: &str, b: &str) -> bool {
    a.replace('\\', "/").to_lowercase() == b.replace('\\', "/").to_lowercase()
}

pub fn find_node<'a>(nodes: &'a mut [Node], path: &str) -> Option<&'a mut Node> {
    for node in nodes {
        if same_path(&node.path, path) {
            return Some(node);
        }
        if let Some(children) = node.children.as_mut() {
            if let Some(hit) = find_node(children, path) {
                return Some(hit);
            }
        }
    }
    None
}

pub fn attach_children(nodes: &mut [Node], path: &str, entries: Vec<Entry>) -> bool {
    let Some(target) = find_node(nodes, path) else {
        return false;
    };
    let old_children = target.children.take().unwrap_or_default();
    let mut new_children = from_entries(entries);
    for child in &mut new_children {
        if child.dir {
            if let Some(old) = old_children
                .iter()
                .find(|o| o.dir && same_path(&o.path, &child.path))
            {
                child.expanded = old.expanded;
                child.children = old.children.clone();
            }
        }
    }
    target.children = Some(new_children);
    true
}

pub fn flatten(nodes: &[Node], depth: usize, out: &mut Vec<Row>) {
    for node in nodes {
        out.push(Row {
            name: node.name.clone(),
            path: node.path.clone(),
            dir: node.dir,
            expanded: node.expanded,
            depth,
        });
        if node.dir && node.expanded {
            if let Some(children) = &node.children {
                flatten(children, depth + 1, out);
            }
        }
    }
}

pub fn collect_expanded(nodes: &[Node], out: &mut Vec<String>) {
    for node in nodes {
        if node.dir && node.expanded {
            out.push(node.path.clone());
            if let Some(children) = &node.children {
                collect_expanded(children, out);
            }
        }
    }
}
