//! 崩溃副本：脏文档的定时快照，用来兜住「强杀 / 断电 / 崩溃」这类不经过
//! 正常保存流程的退出。
//!
//! 原则三条：
//! 1. **只写副本，绝不动原文件**——自动写原文件是另一件事（见偏好里的自动保存），
//!    混在一起会让「我没按保存，文件怎么变了」变成无法解释的行为。
//! 2. **不经过 watcher**：副本放在配置目录，不在文档目录，`notify` 看不到它，
//!    不会误触发「文件已被外部修改」。
//! 3. **保存成功后自清理**：正常保存会删掉副本，所以「副本存在」本身
//!    就等于「上次退出时还有没保存的内容」。
//!
//! 目录结构：`<config>/backup/<id>.md` + `<id>.json`。`id` 由窗口标签与文档路径
//! 共同哈希而来，同一路径在不同窗口里的未保存编辑互不覆盖；未命名文档用
//! `untitled-<窗口标签>`，同一窗口的未命名内容下次启动还能对上。

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

/// 副本的元数据。`disk_mtime` 用来判断「副本是不是已经过时」：
/// 备份之后文件又被别处改过，就不该拿旧内容盖上去。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BackupMeta {
    /// 存的是哪份文档（未命名时为 None）。
    pub path: Option<String>,
    /// 这份副本属于哪个窗口。命名文档也靠它隔离多窗口里的并发编辑。
    pub label: String,
    /// 写入副本的时间（Unix 秒）。
    pub saved_at: u64,
    /// 备份时原文件的修改时间（Unix 秒）。文件不存在时为 None。
    pub disk_mtime: Option<u64>,
}

/// 崩溃副本目录（配置目录下的 `backup/`），顺带确保它存在。
///
/// `pub` 是给「帮助 → 打开备份目录」用的：用户反馈时要能把副本一起发过来，
/// 让他自己翻 `%APPDATA%` 不现实。
pub fn dir(app: &AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?.join("backup");
    if let Err(err) = fs::create_dir_all(&dir) {
        log::warn!("备份目录创建失败 {}: {err}", dir.display());
        return None;
    }
    Some(dir)
}

/// 文档标识：窗口标签与路径的 FNV-1a 十六进制，未命名文档退回窗口标签。
///
/// 多窗口允许同时打开同一路径，各自可能有不同的未保存编辑。只哈希路径会让
/// 后一个窗口覆盖前一个窗口的副本，保存后的自清理也会误删别人的副本。
/// 标签与路径之间放 NUL 分隔，避免简单拼接产生边界歧义。
///
/// 不用 `DefaultHasher`：它的算法不保证跨版本稳定，升级一次 Rust 就可能
/// 换个值，用户的崩溃副本会集体失联。
fn doc_id(label: &str, path: Option<&Path>) -> String {
    let Some(path) = path else {
        return format!("untitled-{}", sanitize(label));
    };
    hash_id(&format!("{label}\0{}", path.to_string_lossy()))
}

fn hash_id(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// 窗口标签要进文件名，去掉路径分隔符与空白。
fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect()
}

fn unix_secs(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn disk_mtime(path: Option<&Path>) -> Option<u64> {
    let meta = fs::metadata(path?).ok()?;
    unix_secs(meta.modified().ok()?)
}

fn paths(dir: &Path, label: &str, path: Option<&Path>) -> (PathBuf, PathBuf) {
    let id = doc_id(label, path);
    (dir.join(format!("{id}.md")), dir.join(format!("{id}.json")))
}

/// 旧版只按路径命名。读取时回退到这里，升级不能让已有副本突然失联。
fn legacy_paths(dir: &Path, path: &Path) -> (PathBuf, PathBuf) {
    let id = hash_id(&path.to_string_lossy());
    (dir.join(format!("{id}.md")), dir.join(format!("{id}.json")))
}

/// 写一份副本。先写临时文件再改名：写到一半被杀掉时，旧副本还在，
/// 不会留下半截正文被下次启动当成完整内容恢复。
fn save_in(dir: &Path, label: &str, path: Option<&Path>, text: &str) -> Result<(), String> {
    let (body_path, meta_path) = paths(dir, label, path);
    let meta = BackupMeta {
        path: path.map(|p| p.display().to_string()),
        label: label.to_owned(),
        saved_at: unix_secs(SystemTime::now()).unwrap_or_default(),
        disk_mtime: disk_mtime(path),
    };
    let json = serde_json::to_string_pretty(&meta).map_err(|err| err.to_string())?;

    let tmp = body_path.with_extension("md.tmp");
    fs::write(&tmp, text).map_err(|err| format!("写入副本失败：{err}"))?;
    fs::rename(&tmp, &body_path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        format!("替换副本失败：{err}")
    })?;
    fs::write(&meta_path, json).map_err(|err| format!("写入副本信息失败：{err}"))
}

/// 读副本。返回 (元数据, 正文)。文件不全或解析失败一律当作没有副本。
#[cfg(test)]
fn load_in(dir: &Path, label: &str, path: Option<&Path>) -> Option<(BackupMeta, String)> {
    let current = paths(dir, label, path);
    if let Some(record) = load_at(current) {
        return Some(record);
    }
    // 新格式的副本优先；只有它不存在时才认旧版的共享路径副本。
    load_at(legacy_paths(dir, path?))
}

#[cfg(test)]
fn load_at((body_path, meta_path): (PathBuf, PathBuf)) -> Option<(BackupMeta, String)> {
    let meta: BackupMeta = serde_json::from_str(&fs::read_to_string(meta_path).ok()?).ok()?;
    let text = fs::read_to_string(body_path).ok()?;
    Some((meta, text))
}

fn discard_in(dir: &Path, label: &str, path: Option<&Path>) {
    let (body_path, meta_path) = paths(dir, label, path);
    let _ = fs::remove_file(body_path);
    let _ = fs::remove_file(meta_path);
    if let Some(path) = path {
        // 用户恢复或丢弃旧版副本后也要清掉，否则下次启动会反复询问。
        let (body_path, meta_path) = legacy_paths(dir, path);
        let _ = fs::remove_file(body_path);
        let _ = fs::remove_file(meta_path);
    }
}

/// 写一份副本（应用配置目录下）。
pub(crate) fn save(
    app: &AppHandle,
    label: &str,
    path: Option<&Path>,
    text: &str,
) -> Result<(), String> {
    let dir = dir(app).ok_or("备份目录不可用")?;
    save_in(&dir, label, path, text)
}

/// 删掉副本（正常保存后、或用户选择丢弃时）。
pub(crate) fn discard(app: &AppHandle, label: &str, path: Option<&Path>) {
    let Some(dir) = dir(app) else {
        return;
    };
    discard_in(&dir, label, path);
}

/// 副本是否还有效。
///
/// 只比「备份时记下的磁盘修改时间」与「现在的磁盘修改时间」：磁盘变新了说明
/// 用户在别处保存过，这份副本只会把旧内容盖回去。两种情况例外——
/// 备份时文件还不存在（新建未保存）、或现在文件被删了——副本都值得恢复。
fn is_current(recorded: Option<u64>, current: Option<u64>) -> bool {
    match (recorded, current) {
        (Some(recorded), Some(current)) => current <= recorded,
        _ => true,
    }
}

/// 待恢复的副本：存在、有内容，且不比磁盘旧。
#[cfg(test)]
fn pending_in(dir: &Path, label: &str, path: Option<&Path>) -> Option<(BackupMeta, String)> {
    let (meta, text) = load_in(dir, label, path)?;
    if text.is_empty() {
        return None;
    }
    if !is_current(meta.disk_mtime, disk_mtime(path)) {
        log::info!("副本已过时（文件在备份后被改过），跳过");
        return None;
    }
    Some((meta, text))
}

/// 副本 key 是否属于某个窗口。
///
/// 第一个标签沿用旧的窗口标签（兼容升级前的副本），其余标签的 key 是
/// `<窗口标签>--<标签序号>`（见 `main.rs` 的 `backup_key`）。窗口标签
/// `main` / `doc-1` 本身不含 `--`，所以前缀不会互相误伤。
fn key_belongs_to_window(key: &str, window: &str) -> bool {
    if key == window {
        return true;
    }
    key.strip_prefix(window)
        .and_then(|rest| rest.strip_prefix("--"))
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// 某个窗口下所有待恢复的副本（多标签：崩溃时可能多个标签都脏）。
///
/// 返回 `(副本 key, 元数据, 正文)`，同一路径只保留最新的一份（升级前后可能
/// 同时存在新旧命名的两对文件）。没有副件的 `.md` 或过时副本都跳过。
pub(crate) fn pending_for_window(
    app: &AppHandle,
    window: &str,
) -> Vec<(String, BackupMeta, String)> {
    let Some(dir) = dir(app) else {
        return Vec::new();
    };
    pending_for_window_in(&dir, window)
}

fn pending_for_window_in(dir: &Path, window: &str) -> Vec<(String, BackupMeta, String)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(String, BackupMeta, String)> = Vec::new();
    for entry in entries.flatten() {
        let meta_path = entry.path();
        if meta_path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(meta) = fs::read_to_string(&meta_path)
            .ok()
            .and_then(|json| serde_json::from_str::<BackupMeta>(&json).ok())
        else {
            continue;
        };
        let key = meta.label.clone();
        if !key_belongs_to_window(&key, window) {
            continue;
        }
        let Some(text) = fs::read_to_string(meta_path.with_extension("md")).ok() else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let path = meta.path.as_deref().map(Path::new);
        if !is_current(meta.disk_mtime, disk_mtime(path)) {
            log::info!("副本已过时（文件在备份后被改过），跳过：{key}");
            continue;
        }
        found.push((key, meta, text));
    }
    // 同一路径只留最新的一份；未命名文档（path = None）各标签各自独立，不合并。
    found.sort_by_key(|item| std::cmp::Reverse(item.1.saved_at));
    let mut seen_paths: Vec<String> = Vec::new();
    found
        .into_iter()
        .filter(|(_, meta, _)| match &meta.path {
            Some(path) => {
                if seen_paths.contains(path) {
                    false
                } else {
                    seen_paths.push(path.clone());
                    true
                }
            }
            None => true,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同一窗口里的同一路径必须给出同一个 id，否则重启后找不到自己的副本；
    /// 不同窗口打开同一路径时则必须隔离，不能共享一份正文。
    #[test]
    fn doc_id_is_stable_and_distinguishes_paths_and_windows() {
        let a = doc_id("main", Some(Path::new("C:/docs/a.md")));
        let b = doc_id("main", Some(Path::new("C:/docs/a.md")));
        let c = doc_id("main", Some(Path::new("C:/docs/b.md")));
        let other_window = doc_id("doc-1", Some(Path::new("C:/docs/a.md")));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, other_window);
        assert_eq!(a.len(), 16);
        assert_eq!(other_window.len(), 16);
    }

    /// 未命名文档按窗口标签区分，且标签里的非法字符不会跑进文件名。
    #[test]
    fn untitled_backups_are_keyed_by_window_label() {
        assert_eq!(doc_id("main", None), "untitled-main");
        assert_eq!(doc_id("a/b:c", None), "untitled-a-b-c");
    }

    /// 副本的有效性只看磁盘有没有在备份之后变新。
    #[test]
    fn backup_is_stale_once_the_file_changes() {
        assert!(is_current(Some(100), Some(100)), "磁盘没变，副本有效");
        assert!(is_current(Some(100), Some(90)), "磁盘更旧，副本有效");
        assert!(!is_current(Some(100), Some(101)), "磁盘变新，副本过时");
        assert!(is_current(None, Some(101)), "备份时文件还不存在，照样恢复");
        assert!(is_current(Some(100), None), "文件被删了，副本更该恢复");
    }

    /// 旧版按路径保存的副本在升级后仍能恢复，并在恢复 / 丢弃后清理干净。
    #[test]
    fn legacy_path_only_backup_remains_recoverable() {
        let dir = std::env::temp_dir().join(format!("mdview-backup-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let doc = dir.join("旧版.md");
        let (body, meta_path) = legacy_paths(&dir, &doc);
        let meta = BackupMeta {
            path: Some(doc.display().to_string()),
            label: "main".to_string(),
            saved_at: 1,
            disk_mtime: None,
        };
        std::fs::write(body, "升级前的草稿").unwrap();
        std::fs::write(meta_path, serde_json::to_string(&meta).unwrap()).unwrap();

        assert_eq!(
            load_in(&dir, "doc-1", Some(&doc)).map(|(_, text)| text),
            Some("升级前的草稿".to_string())
        );
        discard_in(&dir, "doc-1", Some(&doc));
        assert!(load_in(&dir, "doc-1", Some(&doc)).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 同一文件在两个窗口里的未保存编辑必须各占一份副本；其中一个窗口
    /// 保存后清理自己的副本，也不能把另一个窗口的副本一起删掉。
    #[test]
    fn same_file_backups_are_isolated_by_window() {
        let dir = std::env::temp_dir().join(format!("mdview-backup-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let doc = dir.join("同一篇.md");

        save_in(&dir, "main", Some(&doc), "主窗口的草稿").expect("写主窗口副本");
        save_in(&dir, "doc-1", Some(&doc), "第二窗口的草稿").expect("写第二窗口副本");

        assert_eq!(
            load_in(&dir, "main", Some(&doc)).map(|(_, text)| text),
            Some("主窗口的草稿".to_string())
        );
        assert_eq!(
            load_in(&dir, "doc-1", Some(&doc)).map(|(_, text)| text),
            Some("第二窗口的草稿".to_string())
        );

        discard_in(&dir, "main", Some(&doc));
        assert!(load_in(&dir, "main", Some(&doc)).is_none());
        assert_eq!(
            pending_in(&dir, "doc-1", Some(&doc)).map(|(_, text)| text),
            Some("第二窗口的草稿".to_string()),
            "主窗口清理副本后，第二窗口仍应能恢复自己的编辑"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 完整走一遍：写副本 → 读回来 → 判定可恢复 → 保存后自清理。
    ///
    /// 这是「崩溃后能救回正文」的唯一可自动化部分：真正的强杀没法在测试里演，
    /// 但副本的落盘、读取与有效性判定可以逐条钉住。
    #[test]
    fn backup_round_trip_and_cleanup() {
        let dir = std::env::temp_dir().join(format!("mdview-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let doc = dir.join("稿.md");
        std::fs::write(&doc, "磁盘上的旧内容").unwrap();

        save_in(&dir, "main", Some(&doc), "崩溃前的一千字").expect("写副本");
        let (meta, text) = load_in(&dir, "main", Some(&doc)).expect("读副本");
        assert_eq!(text, "崩溃前的一千字");
        assert_eq!(meta.path.as_deref(), Some(doc.to_string_lossy().as_ref()));
        assert!(
            pending_in(&dir, "main", Some(&doc)).is_some(),
            "磁盘没变，应可恢复"
        );

        // 文件在备份之后被别处改过：副本过时，不能拿旧内容盖回去
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(&doc, "别处保存过的新内容").unwrap();
        assert!(
            pending_in(&dir, "main", Some(&doc)).is_none(),
            "磁盘变新后副本必须失效"
        );

        // 正常保存会自清理：副本存在就等于「上次没保存」
        discard_in(&dir, "main", Some(&doc));
        assert!(load_in(&dir, "main", Some(&doc)).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 多标签恢复：窗口下 1 号与后续标签的副本都能被扫到，其它窗口的不混进来。
    #[test]
    fn pending_for_window_collects_every_tab_of_that_window() {
        let dir = std::env::temp_dir().join(format!("mdview-backup-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let doc = dir.join("稿.md");
        std::fs::write(&doc, "磁盘内容").unwrap();

        save_in(&dir, "main", Some(&doc), "主标签草稿").unwrap();
        save_in(&dir, "main--2", None, "第二标签草稿").unwrap();
        save_in(&dir, "main--3", None, "第三标签草稿").unwrap();
        save_in(&dir, "doc-1--2", None, "别的窗口").unwrap();

        let found = pending_for_window_in(&dir, "main");
        let texts: Vec<&str> = found.iter().map(|(_, _, text)| text.as_str()).collect();
        assert_eq!(found.len(), 3, "{texts:?}");
        assert!(texts.contains(&"主标签草稿"));
        assert!(texts.contains(&"第二标签草稿"));
        assert!(texts.contains(&"第三标签草稿"));
        assert!(!texts.contains(&"别的窗口"), "doc-1--2 不属于 main 窗口");
        // 窗口名不能按前缀粗匹配：main 不能把 main--x 之外的东西吞掉
        assert!(!key_belongs_to_window("main-x", "main"));
        assert!(!key_belongs_to_window("main--x", "main"));
        assert!(key_belongs_to_window("main--12", "main"));
        assert!(key_belongs_to_window("doc-1--2", "doc-1"));
        assert!(!key_belongs_to_window("doc-12--2", "doc-1"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 未命名文档也要能备份与恢复——它连原文件都没有，是崩溃副本唯一兜底的场景。
    #[test]
    fn untitled_documents_get_backups_too() {
        let dir = std::env::temp_dir().join(format!("mdview-backup-u-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        save_in(&dir, "main", None, "还没起名字的一段").expect("写副本");
        let (meta, text) = pending_in(&dir, "main", None).expect("应可恢复");
        assert_eq!(text, "还没起名字的一段");
        assert!(meta.path.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
