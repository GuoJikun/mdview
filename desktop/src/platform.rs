use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use glyphon::FontSystem;

pub(crate) static LOG_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// 创建字体系统并把 `Family::SansSerif / Monospace / Serif` 显式绑定到
/// 当前平台真实存在的系统字体族。
///
/// cosmic-text 默认写死 Open Sans / Noto Sans Mono / DejaVu Serif，Windows 上
/// 通常都没安装，只能逐字形走 fallback：同一段中文在 600 字重下可能混用等线
/// 与 Yu Gothic UI，拉丁字母落到 Segoe UI，水平和基线都不一致，看起来错位。
pub(crate) fn new_font_system() -> FontSystem {
    let mut system = FontSystem::new();
    let families: std::collections::HashSet<String> = system
        .db()
        .faces()
        .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
        .collect();
    let pick = |candidates: &[&str]| -> Option<String> {
        candidates
            .iter()
            .copied()
            .find(|name| families.contains(*name))
            .map(str::to_owned)
    };

    let sans_candidates: &[&str] = if cfg!(target_os = "windows") {
        &["Microsoft YaHei UI", "Microsoft YaHei", "Segoe UI", "Arial"]
    } else if cfg!(target_os = "macos") {
        &["PingFang SC", "Helvetica Neue", "Arial"]
    } else {
        &[
            "Noto Sans CJK SC",
            "Noto Sans SC",
            "WenQuanYi Micro Hei",
            "Noto Sans",
            "DejaVu Sans",
            "Liberation Sans",
        ]
    };
    let mono_candidates: &[&str] = if cfg!(target_os = "windows") {
        &["Cascadia Code", "Cascadia Mono", "Consolas", "Courier New"]
    } else if cfg!(target_os = "macos") {
        &["SF Mono", "Menlo", "Monaco"]
    } else {
        &["Noto Sans Mono", "DejaVu Sans Mono", "Liberation Mono"]
    };
    let serif_candidates: &[&str] = if cfg!(target_os = "windows") {
        &["SimSun", "NSimSun", "Times New Roman"]
    } else if cfg!(target_os = "macos") {
        &["Songti SC", "Times New Roman"]
    } else {
        &["Noto Serif CJK SC", "Noto Serif", "DejaVu Serif"]
    };

    let sans = pick(sans_candidates);
    let mono = pick(mono_candidates);
    let serif = pick(serif_candidates);
    let db = system.db_mut();
    if let Some(name) = sans {
        db.set_sans_serif_family(name);
    }
    if let Some(name) = mono {
        db.set_monospace_family(name);
    }
    if let Some(name) = serif {
        db.set_serif_family(name);
    }
    system
}

/// 初始化运行日志落盘（同级 `logs/`，不可写时回落到用户目录）。
pub(crate) fn init_logging() -> Option<PathBuf> {
    let dir = support::init_logging_default().ok();
    let _ = LOG_DIR.set(dir.clone());
    dir
}

pub(crate) fn current_log_dir() -> Option<PathBuf> {
    LOG_DIR.get().cloned().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_defaults_point_to_installed_families() {
        let system = new_font_system();
        let db = system.db();
        for family in [
            glyphon::cosmic_text::Family::SansSerif,
            glyphon::cosmic_text::Family::Monospace,
            glyphon::cosmic_text::Family::Serif,
        ] {
            let name = db.family_name(&family);
            let installed = db
                .faces()
                .any(|face| face.families.iter().any(|(n, _)| n == name));
            assert!(
                installed,
                "通用字体族 {family:?} 不能指向未安装字体: {name}"
            );
        }
    }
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
