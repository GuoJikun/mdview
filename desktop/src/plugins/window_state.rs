//! 窗口位置 / 大小 / 最大化状态缓存插件。
//!
//! 负责把主窗口的几何信息以纯文本存到配置目录的 `window-state.txt` 并在下次
//! 启动时恢复；与共享偏好配置分开存放，避免多个窗口保存偏好时互相覆盖几何。
//! 读写都做了有限值与最小尺寸夹紧，手改坏文件不会把窗口开成 0 尺寸或 NaN 位置。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::persist::atomic_write;

pub const MIN_WIDTH: f32 = 760.0;
pub const MIN_HEIGHT: f32 = 480.0;
pub const MAX_WIDTH: f32 = 6000.0;
pub const MAX_HEIGHT: f32 = 6000.0;

const FILE_NAME: &str = "window-state.txt";

/// 一扇窗口的几何缓存。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowState {
    pub width: f32,
    pub height: f32,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: 1200.0,
            height: 820.0,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

fn state_file(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

fn finite(value: f32) -> Option<f32> {
    value.is_finite().then_some(value)
}

/// 读取缓存；文件不存在或字段无效时回落到默认值 / 夹紧到合法范围。
pub fn load(dir: &Path) -> WindowState {
    let mut state = WindowState::default();
    let Ok(text) = fs::read_to_string(state_file(dir)) else {
        return state;
    };
    let mut x = None;
    let mut y = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "width" => {
                if let Ok(w) = value.parse::<f32>() {
                    if let Some(w) = finite(w) {
                        state.width = w.clamp(MIN_WIDTH, MAX_WIDTH);
                    }
                }
            }
            "height" => {
                if let Ok(h) = value.parse::<f32>() {
                    if let Some(h) = finite(h) {
                        state.height = h.clamp(MIN_HEIGHT, MAX_HEIGHT);
                    }
                }
            }
            "x" => {
                if let Ok(n) = value.parse::<f32>() {
                    x = finite(n);
                }
            }
            "y" => {
                if let Ok(n) = value.parse::<f32>() {
                    y = finite(n);
                }
            }
            "maximized" => state.maximized = value == "1" || value == "true",
            _ => {}
        }
    }
    // 位置必须成对，缺失一半时交给系统默认摆放。
    if let (Some(x), Some(y)) = (x, y) {
        state.x = Some(x);
        state.y = Some(y);
    }
    state
}

/// 写入缓存（临时文件 + 原子替换）。
pub fn save(dir: &Path, state: &WindowState) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let width = finite(state.width)
        .unwrap_or(WindowState::default().width)
        .clamp(MIN_WIDTH, MAX_WIDTH);
    let height = finite(state.height)
        .unwrap_or(WindowState::default().height)
        .clamp(MIN_HEIGHT, MAX_HEIGHT);
    let mut out = String::new();
    if let (Some(x), Some(y)) = (state.x.and_then(finite), state.y.and_then(finite)) {
        out.push_str(&format!("x={}\n", x));
        out.push_str(&format!("y={}\n", y));
    }
    out.push_str(&format!("width={}\n", width));
    out.push_str(&format!("height={}\n", height));
    out.push_str(&format!(
        "maximized={}\n",
        if state.maximized { 1 } else { 0 }
    ));
    atomic_write(&state_file(dir), out.as_bytes())
}
