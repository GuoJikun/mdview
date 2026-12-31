use std::path::PathBuf;

use crate::render::{create_headless_gpu, render_offscreen, save_png};

use crate::scenes::*;
use crate::state::*;
use crate::ui::paint_scene;

pub(crate) fn run_snapshot(
    scene_name: &str,
    size: (f32, f32),
    scale: f32,
    out: &str,
    file: Option<PathBuf>,
) -> Result<(), String> {
    let mut gpu = create_headless_gpu();
    let mut state = State::new();
    match file {
        Some(path) => state.open_path(path),
        None => apply_scene(&mut state, scene_name),
    }
    state.window_size = size;
    state.scale = scale;
    state.rebuild_layout(&mut gpu.font_system);
    if scene_name == "table" {
        if let Some(y) = state.layout.as_ref().and_then(|l| {
            l.outline
                .iter()
                .find(|h| h.title.contains("表格"))
                .map(|h| h.y)
        }) {
            state.doc_mut().scroll_y = (y - 80.0).max(0.0);
        }
    }
    if scene_name == "code" {
        if let Some(y) = state.layout.as_ref().and_then(|l| {
            l.outline
                .iter()
                .find(|h| h.title.contains("围栏代码块"))
                .map(|h| h.y)
        }) {
            state.doc_mut().scroll_y = (y - 80.0).max(0.0);
        }
    }
    let mut ui_cache = crate::ui::UiTextCache::default();
    let (scene, hits) = paint_scene(&state, &mut gpu.font_system, &mut ui_cache);
    state.hits = hits;
    let pixels = render_offscreen(&mut gpu, &scene);
    let w = (size.0 * scale).round().max(1.0) as u32;
    let h = (size.1 * scale).round().max(1.0) as u32;
    save_png(out, &pixels, w, h)?;
    Ok(())
}
