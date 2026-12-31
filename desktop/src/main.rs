#![forbid(unsafe_code)]

mod accessibility;
mod backdrop;
mod doc;
mod edit;
mod geometry;
mod images;
mod math;
mod menu;
mod model;
mod persist;
mod platform;
mod plugins;
mod render;
mod scenes;
mod selftest;
mod shell;
mod snapshot;
mod span_layout;
mod state;
mod theme;
mod ui;

use std::path::PathBuf;

use crate::platform::init_logging;
use crate::selftest::run_selftest;
use crate::shell::run_application;
use crate::snapshot::run_snapshot;

fn parse_size(s: &str) -> Option<(f32, f32)> {
    let (a, b) = s.split_once('x').or_else(|| s.split_once('X'))?;
    Some((a.parse().ok()?, b.parse().ok()?))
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
    let log_dir = init_logging();
    log::info!(
        "启动 mdview-gpu v{} 日志目录={}{}",
        env!("CARGO_PKG_VERSION"),
        log_dir
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|| "<不可用>".into()),
        if selftest {
            "（自检模式）"
        } else if snap.is_some() {
            "（截图模式）"
        } else {
            ""
        }
    );
    if selftest {
        log::info!("自检开始");
        if let Err(e) = run_selftest() {
            log::error!("自检失败：{e}");
            eprintln!("selftest failed: {e}");
            std::process::exit(1);
        }
        log::info!("自检通过");
        return;
    }
    if let Some(out) = snap {
        log::info!("无头截图：scene={scene} size={size:?} out={out}");
        if let Err(e) = run_snapshot(&scene, size, scale, &out, file.clone()) {
            log::error!("无头截图失败：{e}");
            eprintln!("snapshot failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = run_application(file) {
        log::error!("窗口启动失败：{e}");
        eprintln!("window failed: {e}");
        std::process::exit(1);
    }
}
