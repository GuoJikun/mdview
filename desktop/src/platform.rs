use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) static LOG_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// 初始化运行日志落盘（同级 `logs/`，不可写时回落到用户目录）。
pub(crate) fn init_logging() -> Option<PathBuf> {
    let dir = support::init_logging_default().ok();
    let _ = LOG_DIR.set(dir.clone());
    dir
}

pub(crate) fn current_log_dir() -> Option<PathBuf> {
    LOG_DIR.get().cloned().flatten()
}

pub(crate) fn is_markdown(path: &Path) -> bool {
    app::workspace::is_markdown(path)
}

/// 用系统默认程序打开外链；只放行 http(s) / mailto，避免 `javascript:` 之类被系统当命令执行。
pub(crate) fn open_url(url: &str) -> bool {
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
pub(crate) fn open_dir(path: &Path) -> bool {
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
pub(crate) fn reveal_path(path: &Path) -> bool {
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
