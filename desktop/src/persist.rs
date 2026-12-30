//! 本机持久化：偏好 / 最近打开 / 工作区 / 窗口尺寸 / 崩溃备份。
//! 纯文本 key=value 与逐行路径，不引额外的序列化依赖。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static OVERRIDE: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

/// 进程内覆盖配置目录（自检用，避免读写真实用户目录）。
pub fn set_config_dir(dir: Option<PathBuf>) {
    let m = OVERRIDE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = m.lock() {
        *guard = dir;
    }
}

/// 配置目录：Windows `%APPDATA%\mdview`，macOS `~/Library/Application Support/mdview`，
/// Linux `$XDG_CONFIG_HOME/mdview`（缺省 `~/.config/mdview`）。`MDVIEW_CONFIG_DIR` 可覆盖，
/// 自检与无头场景也用它把读写隔离到临时目录。
pub fn config_dir() -> PathBuf {
    if let Some(m) = OVERRIDE.get() {
        if let Ok(guard) = m.lock() {
            if let Some(dir) = guard.as_ref() {
                return dir.clone();
            }
        }
    }
    if let Ok(d) = std::env::var("MDVIEW_CONFIG_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.is_empty() {
                return PathBuf::from(appdata).join("mdview");
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            if !profile.is_empty() {
                return PathBuf::from(profile).join("AppData/Roaming/mdview");
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join("Library/Application Support/mdview");
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("mdview");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(".config/mdview");
            }
        }
    }
    std::env::temp_dir().join("mdview-config")
}

fn config_file() -> PathBuf {
    config_dir().join("config.txt")
}

fn recent_file() -> PathBuf {
    config_dir().join("recent.txt")
}

pub fn backups_dir() -> PathBuf {
    config_dir().join("backups")
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredConfig {
    pub theme: String,
    pub font: String,
    pub font_size: f32,
    pub width: f32,
    pub tab_width: usize,
    pub startup_view: String,
    pub autosave: bool,
    pub workspace: Option<String>,
    pub win_w: Option<f32>,
    pub win_h: Option<f32>,
    pub win_x: Option<f32>,
    pub win_y: Option<f32>,
    pub maximized: bool,
}

impl Default for StoredConfig {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            font: "sans".into(),
            font_size: 14.0,
            width: 780.0,
            tab_width: 2,
            startup_view: "wysiwyg".into(),
            autosave: false,
            workspace: None,
            win_w: None,
            win_h: None,
            win_x: None,
            win_y: None,
            maximized: false,
        }
    }
}

pub fn load_config() -> StoredConfig {
    let mut cfg = StoredConfig::default();
    let Ok(text) = fs::read_to_string(config_file()) else {
        return cfg;
    };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "theme" => cfg.theme = v.trim().to_string(),
            "font" => cfg.font = v.trim().to_string(),
            "font_size" => {
                if let Ok(n) = v.trim().parse::<f32>() {
                    cfg.font_size = n;
                }
            }
            "width" => {
                if let Ok(n) = v.trim().parse::<f32>() {
                    cfg.width = n;
                }
            }
            "tab_width" => {
                if let Ok(n) = v.trim().parse::<usize>() {
                    cfg.tab_width = n.clamp(1, 8);
                }
            }
            "startup_view" => {
                cfg.startup_view = match v.trim() {
                    "reading" => "reading",
                    "source" => "source",
                    _ => "wysiwyg",
                }
                .into();
            }
            "autosave" => cfg.autosave = v.trim() == "1" || v.trim() == "true",
            "workspace" if !v.is_empty() => cfg.workspace = Some(v.to_string()),
            "win_w" => {
                if let Ok(n) = v.trim().parse::<f32>() {
                    if n >= 400.0 {
                        cfg.win_w = Some(n);
                    }
                }
            }
            "win_h" => {
                if let Ok(n) = v.trim().parse::<f32>() {
                    if n >= 300.0 {
                        cfg.win_h = Some(n);
                    }
                }
            }
            "win_x" => {
                if let Ok(n) = v.trim().parse::<f32>() {
                    if n.is_finite() {
                        cfg.win_x = Some(n);
                    }
                }
            }
            "win_y" => {
                if let Ok(n) = v.trim().parse::<f32>() {
                    if n.is_finite() {
                        cfg.win_y = Some(n);
                    }
                }
            }
            "maximized" => cfg.maximized = v.trim() == "1" || v.trim() == "true",
            _ => {}
        }
    }
    cfg
}

pub fn save_config(cfg: &StoredConfig) -> io::Result<()> {
    fs::create_dir_all(config_dir())?;
    let mut out = String::new();
    out.push_str(&format!("theme={}\n", cfg.theme));
    out.push_str(&format!("font={}\n", cfg.font));
    out.push_str(&format!("font_size={}\n", cfg.font_size));
    out.push_str(&format!("width={}\n", cfg.width));
    out.push_str(&format!("tab_width={}\n", cfg.tab_width));
    out.push_str(&format!("startup_view={}\n", cfg.startup_view));
    out.push_str(&format!("autosave={}\n", if cfg.autosave { 1 } else { 0 }));
    if let Some(ws) = &cfg.workspace {
        out.push_str(&format!("workspace={}\n", ws));
    }
    if let Some(w) = cfg.win_w {
        out.push_str(&format!("win_w={}\n", w));
    }
    if let Some(h) = cfg.win_h {
        out.push_str(&format!("win_h={}\n", h));
    }
    if let Some(x) = cfg.win_x {
        out.push_str(&format!("win_x={}\n", x));
    }
    if let Some(y) = cfg.win_y {
        out.push_str(&format!("win_y={}\n", y));
    }
    if cfg.maximized {
        out.push_str("maximized=1\n");
    }
    atomic_write(&config_file(), out.as_bytes())
}

pub fn load_recent() -> Vec<PathBuf> {
    fs::read_to_string(recent_file())
        .map(|t| {
            t.lines()
                .filter(|l| !l.is_empty())
                .take(10)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_recent(list: &[PathBuf]) -> io::Result<()> {
    fs::create_dir_all(config_dir())?;
    let mut out = String::new();
    for p in list.iter().take(10) {
        out.push_str(&p.to_string_lossy());
        out.push('\n');
    }
    atomic_write(&recent_file(), out.as_bytes())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        fs::write(path, bytes).map_err(|e2| io::Error::new(e2.kind(), format!("{err}; {e2}")))?;
    }
    Ok(())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 崩溃副本的稳定键：有路径按归一化路径哈希，未命名文档用会话内 id。
pub fn backup_key(path: Option<&Path>, id: u64) -> String {
    match path {
        Some(p) => {
            let norm = p.to_string_lossy().replace('\\', "/").to_lowercase();
            format!("file-{:016x}", fnv1a(norm.as_bytes()))
        }
        None => format!("untitled-{id}"),
    }
}

pub fn backup_file(path: Option<&Path>, id: u64) -> PathBuf {
    backups_dir().join(format!("{}.txt", backup_key(path, id)))
}

/// 备份格式：`path=<原路径>` / `enc=<编码>` / 第三行起是正文原文（可含换行）。
pub fn write_backup(
    path: Option<&Path>,
    enc_tag: &str,
    text: &str,
    id: u64,
) -> io::Result<PathBuf> {
    fs::create_dir_all(backups_dir())?;
    let file = backup_file(path, id);
    let path_line = path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let body = format!("path={}\nenc={}\n{}", path_line, enc_tag, text);
    atomic_write(&file, body.as_bytes())?;
    Ok(file)
}

pub fn remove_backup(path: Option<&Path>, id: u64) {
    let _ = fs::remove_file(backup_file(path, id));
}

#[derive(Clone, Debug)]
pub struct RecoveredBackup {
    pub path: Option<PathBuf>,
    pub enc: String,
    pub text: String,
    pub file: PathBuf,
}

pub fn list_backups() -> Vec<RecoveredBackup> {
    let Ok(entries) = fs::read_dir(backups_dir()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let file = entry.path();
        if file.extension().and_then(|x| x.to_str()) != Some("txt") {
            continue;
        }
        let Ok(body) = fs::read_to_string(&file) else {
            continue;
        };
        let mut parts = body.splitn(3, '\n');
        let (Some(p_line), Some(e_line), Some(text)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (Some(p), Some(enc)) = (p_line.strip_prefix("path="), e_line.strip_prefix("enc="))
        else {
            continue;
        };
        let path = if p.is_empty() {
            None
        } else {
            Some(PathBuf::from(p))
        };
        out.push(RecoveredBackup {
            path,
            enc: enc.to_string(),
            text: text.to_string(),
            file,
        });
    }
    out.sort_by(|a, b| a.file.cmp(&b.file));
    out
}

pub fn remove_backup_file(file: &Path) {
    let _ = fs::remove_file(file);
}
