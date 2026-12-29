//! 工作区目录遍历（文件侧栏的后端）。
//!
//! 只做一件事：把某个目录下的「Markdown 文件 + 子目录」列出来。**一次只列一层**，
//! 展开某个子目录时再问一次——递归扫一遍整棵树的代价不可控（用户的笔记目录可能
//! 挂在网络盘上、可能塞了几万个文件），而一次 `read_dir` 总是很快。
//!
//! 过滤规则是白名单式的：目录一律收（哪怕眼下没有 md，用户随时可能往里加），
//! 文件只收 `.md` / `.markdown` / `.txt`。隐藏项与几个「一打开就是几万文件」的
//! 工程目录（`node_modules` / `target` / `dist` / `build` 等）直接跳过。

use std::path::{Component, Path, PathBuf};

/// 单层最多列出多少项。超出的部分不列，并在 `FolderListing.truncated` 里说明——
/// 真实的 `read_dir` 上万条不慢，慢的是把它们全塞进 DOM。
pub const MAX_ENTRIES: usize = 1000;

/// 目录里不值得展开的名字。判的是目录名本身，不是路径。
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

/// 侧栏里的一行。`dir` 为真时前端画成可展开的目录。
///
/// 路径一律给**绝对路径字符串**：前端不需要知道它是怎么拼出来的，打开时原样
/// 交回 `open_file` 即可。Windows 上转 `to_string_lossy` 会保留反斜杠，前后端
/// 之间只是当标识用，不参与任何拼接。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub dir: bool,
}

/// 一次目录查询的结果。
#[derive(Debug, Clone, serde::Serialize)]
pub struct FolderListing {
    pub path: String,
    pub name: String,
    pub entries: Vec<Entry>,
    /// 是否因为超过 [`MAX_ENTRIES`] 而截断。
    pub truncated: bool,
}

/// 这个扩展名算不算「可编辑的文本」。与 `open_file` 的过滤器保持同一份白名单。
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt"))
}

/// 列出 `dir` 的直接子项：子目录（不含隐藏/工程目录）+ Markdown 文件。
///
/// 排序是「目录在前、文件在后，各自按名字不区分大小写」——这是资源管理器与
/// VSCode 的共同习惯，用户不用重新学。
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
        // 单个子项读失败（权限、刚好被删）就跳过，不该让整次展开失败
        let Ok(item) = item else { continue };
        let path = item.path();
        let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        let Ok(ft) = item.file_type() else { continue };
        // 符号链接按目标判定：指向目录的链接也该能展开
        let is_dir = if ft.is_symlink() {
            std::fs::metadata(&path)
                .map(|m| m.is_dir())
                .unwrap_or(false)
        } else {
            ft.is_dir()
        };
        // 隐藏的东西一律不列（目录与文件同理）：`.git` / `.obsidian` 这类是
        // 工具自己的元数据，`.隐藏.md` 也不像是要编辑的正文。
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

/// 目录在前、文件在后，各自按名字不区分大小写排序（稳定：同名时保持原序）。
fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// 把路径规范成绝对路径。
///
/// 用 `std::path::absolute` 而不是 `canonicalize`：后者在 Windows 上会加上
/// `\\?\` 前缀（`\\?\E:\笔记`），路径会原样显示在侧栏提示与标题栏里；它还会
/// 解析符号链接与 8.3 短名，让「用户看到的路径」与「实际存的路径」对不上。
pub fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 词法上消掉 `.` 与 `..`，用于校验「路径在根目录之下」而不碰磁盘。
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

/// `path` 是否严格位于 `root` 之下（不含 root 自身），且不能借 `..` 逃出去。
pub fn inside_root(root: &Path, path: &Path) -> bool {
    let root = normalize_lexical(&absolute(root));
    let path = normalize_lexical(&absolute(path));
    path != root && path.starts_with(&root)
}

/// `path` 是否位于 `root` 之下或就是 `root` 自己（新建子项时父目录可以是根）。
pub fn within_root(root: &Path, path: &Path) -> bool {
    let root = normalize_lexical(&absolute(root));
    let path = normalize_lexical(&absolute(path));
    path.starts_with(&root)
}

/// 校验用户输入的单段名字：非空、不带路径分隔符、不以 `.` 开头（侧栏不列隐藏项）。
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

/// 在目录里新建一个空 Markdown 文件。
///
/// 名字不带扩展名时自动补 `.md`；带了其它扩展名直接拒绝——侧栏只列 Markdown，
/// 造出一个立刻看不见的文件只会让人以为没建成。已存在同名项时报错，不覆盖。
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

/// 在目录里新建一个子目录。名字规则与 [`create_file`] 相同。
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

/// 重命名文件或文件夹（同一目录内改名，不跨目录移动）。
///
/// 文件新名字不带扩展名时沿用旧扩展名（`旧.md` → 输入 `新` → `新.md`）；
/// 改成非 Markdown 扩展名会被拒，否则侧栏里这个文件会当场消失。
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
    // 仅大小写不同不算「已存在」（Windows / macOS 上那是同一个文件）
    let case_only = old_name.to_lowercase() == name.to_lowercase();
    if target.exists() && !case_only {
        return Err(format!("已存在同名项目：{name}"));
    }
    std::fs::rename(&path, &target).map_err(|err| format!("重命名失败：{err}"))?;
    Ok(entry_of(&target, is_dir))
}

/// 删除文件 / 符号链接 / 整个目录（目录递归删除）。
///
/// 确认框与「是否在根目录内」的校验由宿主命令负责；这里只做磁盘操作。
pub fn delete_entry(path: &Path) -> Result<(), String> {
    let path = absolute(path);
    let meta =
        std::fs::symlink_metadata(&path).map_err(|err| format!("找不到要删除的项目：{err}"))?;
    let kind = meta.file_type();
    let result = if kind.is_symlink() {
        // 符号链接只删链接本身，不跟进去删目标
        std::fs::remove_file(&path)
    } else if kind.is_dir() {
        std::fs::remove_dir_all(&path)
    } else {
        std::fs::remove_file(&path)
    };
    result.map_err(|err| format!("删除失败：{err}"))
}

/// 在重命名目录时，把旧路径下的文件/子目录映射到新路径。
///
/// 文件本身被改名时 `candidate == old` 命中第一条；目录改名时其它标签里打开
/// 的旧目录下的文件靠前缀映射跟上新位置。
pub fn rebased(old: &Path, new: &Path, candidate: &Path) -> Option<PathBuf> {
    let old = normalize_lexical(&absolute(old));
    let new = normalize_lexical(&absolute(new));
    let candidate = normalize_lexical(&absolute(candidate));
    if candidate == old {
        return Some(new);
    }
    candidate.strip_prefix(&old).ok().map(|rel| new.join(rel))
}

/// 工作区全文搜索的命中项。`byte` 是命中在解码后 UTF-8 源文本里的字节偏移，
/// 前端打开文件后据此把光标落到对应停靠点。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SearchHit {
    pub path: String,
    pub name: String,
    /// 1 起始的行号。
    pub line: usize,
    /// 1 起始的字符列号。
    pub column: usize,
    pub byte: usize,
    pub preview: String,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    pub truncated: bool,
    pub files_scanned: usize,
}

const SEARCH_MAX_HITS: usize = 200;
const SEARCH_MAX_FILES: usize = 2000;
const SEARCH_MAX_DEPTH: usize = 16;
const SEARCH_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// 在工作区里对所有 Markdown 文件做字面量搜索（每行最多报第一个命中）。
///
/// 不碰隐藏项 / 工程目录 / 符号链接 / 超大文件；命中或文件数超过上限时置
/// `truncated`，不假装搜完了。GBK / UTF-8 BOM 走与打开文件同一套解码。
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
        let (text, _) = mdview_support::text::decode(&bytes);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mdview-ws-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录失败");
        dir
    }

    #[test]
    fn lists_markdown_files_and_subdirectories_only() {
        let dir = temp_dir("list");
        std::fs::create_dir_all(dir.join("子目录")).expect("建子目录失败");
        std::fs::create_dir_all(dir.join("node_modules")).expect("建 node_modules 失败");
        std::fs::create_dir_all(dir.join(".git")).expect("建隐藏目录失败");
        std::fs::write(dir.join("甲.md"), "# 甲").expect("写 md 失败");
        std::fs::write(dir.join("乙.MARKDOWN"), "# 乙").expect("写 md 失败");
        std::fs::write(dir.join("丙.txt"), "丙").expect("写 txt 失败");
        std::fs::write(dir.join("图.png"), b"png").expect("写 png 失败");
        std::fs::write(dir.join(".隐藏.md"), "藏").expect("写隐藏文件失败");

        let listing = read_dir(&dir).expect("列目录失败");
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["子目录", "丙.txt", "乙.MARKDOWN", "甲.md"],
            "目录在前、文件在后；png / 隐藏项 / node_modules / .git 都不该出现"
        );
        assert!(listing.entries[0].dir);
        assert!(!listing.entries[1].dir);
        assert_eq!(listing.name, dir.file_name().unwrap().to_string_lossy());
        assert!(!listing.truncated);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_directory_yields_nothing_rather_than_failing() {
        let dir = temp_dir("empty");
        let listing = read_dir(&dir).expect("列空目录失败");
        assert!(listing.entries.is_empty());
        assert!(!listing.truncated);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_a_file_and_a_missing_path() {
        let dir = temp_dir("reject");
        let file = dir.join("甲.md");
        std::fs::write(&file, "# 甲").expect("写 md 失败");
        assert!(read_dir(&file).is_err(), "文件不是目录，应当报错");
        assert!(
            read_dir(&dir.join("不存在")).is_err(),
            "不存在的路径应当报错"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sorting_is_case_insensitive_not_ascii_order() {
        let dir = temp_dir("sort");
        for name in ["b.md", "A.md", "c.md", "D.md"] {
            std::fs::write(dir.join(name), "x").expect("写 md 失败");
        }
        let listing = read_dir(&dir).expect("列目录失败");
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["A.md", "b.md", "c.md", "D.md"],
            "按字母序而不是 ASCII 序（ASCII 会先把所有大写排完）"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_name_in_two_cases_is_ordered_deterministically() {
        // Windows / macOS 的文件系统建不出只差大小写的两个文件，所以直接测比较器：
        // 不区分大小写比较相等之后，再按原字符串定序（大写在前），结果与平台无关。
        let mut entries = vec![
            Entry {
                name: "b.md".to_string(),
                path: "b.md".to_string(),
                dir: false,
            },
            Entry {
                name: "B.md".to_string(),
                path: "B.md".to_string(),
                dir: false,
            },
            Entry {
                name: "a.md".to_string(),
                path: "a.md".to_string(),
                dir: false,
            },
        ];
        sort_entries(&mut entries);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["a.md", "B.md", "b.md"]);
    }

    #[test]
    fn markdown_extension_check_is_case_insensitive() {
        assert!(is_markdown(Path::new("a.md")));
        assert!(is_markdown(Path::new("a.MD")));
        assert!(is_markdown(Path::new("a.Markdown")));
        assert!(is_markdown(Path::new("a.txt")));
        assert!(!is_markdown(Path::new("a.pdf")));
        assert!(!is_markdown(Path::new("a")));
    }

    #[test]
    fn create_file_appends_md_and_never_overwrites() {
        let dir = temp_dir("create");
        let file = create_file(&dir, "笔记").expect("新建应成功");
        assert_eq!(file.name, "笔记.md", "无扩展名自动补 .md");
        assert!(!file.dir);
        assert!(dir.join("笔记.md").is_file());
        assert!(
            create_file(&dir, "笔记.md").is_err(),
            "同名文件不能被覆盖"
        );
        assert!(
            create_file(&dir, "图.png").is_err(),
            "非 Markdown 扩展名应被拒"
        );
        assert!(create_file(&dir, ".hidden").is_err(), "隐藏文件应被拒");
        assert!(create_file(&dir, "../逃逸").is_err(), "路径分隔符应被拒");
        assert!(create_file(&dir, "  ").is_err(), "空名应被拒");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_folder_and_rename_keep_extensions() {
        let dir = temp_dir("rename");
        let folder = create_folder(&dir, "子目录").expect("新建文件夹应成功");
        assert!(folder.dir && dir.join("子目录").is_dir());
        assert!(create_folder(&dir, "子目录").is_err(), "同名目录不能重复建");

        let file = create_file(&dir, "旧").expect("新建文件应成功");
        assert!(rename_entry(Path::new(&file.path), "新").expect("改名应成功").name == "新.md");
        assert!(dir.join("新.md").is_file() && !dir.join("旧.md").exists());
        assert!(
            rename_entry(&dir.join("新.md"), "x.png").is_err(),
            "不能把 Markdown 文件改成侧栏看不见的扩展名"
        );
        let renamed_dir = rename_entry(&dir.join("子目录"), "改名目录").expect("目录改名应成功");
        assert!(renamed_dir.dir && dir.join("改名目录").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_removes_file_and_directory_tree() {
        let dir = temp_dir("delete");
        create_file(&dir, "删我").expect("新建文件应成功");
        create_folder(&dir, "树").expect("新建目录应成功");
        std::fs::write(dir.join("树").join("里面.md"), "x").unwrap();
        delete_entry(&dir.join("删我.md")).expect("删文件应成功");
        assert!(!dir.join("删我.md").exists());
        delete_entry(&dir.join("树")).expect("删目录应成功");
        assert!(!dir.join("树").exists());
        assert!(delete_entry(&dir.join("不存在.md")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn root_checks_reject_escape_and_root_itself() {
        let dir = temp_dir("root");
        let child = dir.join("a").join("b.md");
        assert!(within_root(&dir, &dir), "根目录自身可作为新建父目录");
        assert!(within_root(&dir, &dir.join("a")));
        assert!(inside_root(&dir, &child));
        assert!(!inside_root(&dir, &dir), "删除/改名不能作用于根目录自身");
        assert!(!inside_root(&dir, &dir.join("..").join("别处.md")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rebased_maps_renamed_file_and_directory_children() {
        let old = Path::new("C:/ws/旧.md");
        let new = Path::new("C:/ws/新.md");
        assert_eq!(rebased(old, new, old), Some(new.to_path_buf()));
        let old_dir = Path::new("C:/ws/目录");
        let new_dir = Path::new("C:/ws/改名");
        let child = old_dir.join("子").join("稿.md");
        assert_eq!(
            rebased(old_dir, new_dir, &child),
            Some(new_dir.join("子").join("稿.md"))
        );
        assert_eq!(rebased(old_dir, new_dir, Path::new("C:/ws/别的.md")), None);
    }

    #[test]
    fn search_finds_hits_across_markdown_and_skips_noise() {
        let dir = temp_dir("search");
        std::fs::create_dir_all(dir.join("子目录")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("甲.md"), "# 标题\n\n正文关键词在后\n第二行关键词\n").unwrap();
        std::fs::write(dir.join("子目录").join("乙.txt"), "关键词在子目录").unwrap();
        std::fs::write(dir.join("node_modules").join("丙.md"), "关键词不应被搜到").unwrap();
        std::fs::write(dir.join(".隐藏.md"), "关键词不应被搜到").unwrap();
        std::fs::write(dir.join("图.png"), "关键词".as_bytes()).unwrap();
        // GBK 文件：按与打开同一套规则解码后再搜
        let gbk = mdview_support::text::encode(
            "关键词GBK",
            mdview_support::TextEncoding::Gb18030,
        );
        std::fs::write(dir.join("旧.md"), &gbk).unwrap();

        let result = search(&dir, "关键词", true).expect("搜索应成功");
        assert_eq!(result.files_scanned, 3, "只应扫描 md / txt，跳过隐藏/工程目录/图片");
        assert!(!result.truncated);
        let names: Vec<&str> = result.hits.iter().map(|h| h.name.as_str()).collect();
        assert!(names.contains(&"甲.md"));
        assert!(names.contains(&"乙.txt"));
        assert!(names.contains(&"旧.md"));
        assert!(names.iter().all(|n| *n != "丙.md" && *n != ".隐藏.md"));

        let first = result.hits.iter().find(|h| h.name == "甲.md").unwrap();
        assert_eq!(first.line, 3);
        assert_eq!(first.column, 3, "「正文」后面是第 3 列");
        assert!(first.preview.contains("正文关键词在后"));
        let text = std::fs::read_to_string(dir.join("甲.md")).unwrap();
        assert_eq!(&text[first.byte..first.byte + "关键词".len()], "关键词");

        // 大小写不敏感
        std::fs::write(dir.join("case.md"), "Hello World").unwrap();
        assert!(search(&dir, "hello world", true).unwrap().hits.is_empty());
        assert!(
            search(&dir, "hello world", false)
                .unwrap()
                .hits
                .iter()
                .any(|h| h.name == "case.md")
        );
        assert!(search(&dir, "   ", true).unwrap().hits.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
