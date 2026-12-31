use super::*;

mod chrome;
mod document;
mod geometry;
mod overlays;
mod sidebar;

use chrome::{paint_drag_hint, paint_status_bar, paint_tabs, paint_titlebar};
use document::paint_document;
use geometry::*;
use overlays::paint_overlays;
use sidebar::paint_sidebar;

pub(crate) fn paint_scene(
    s: &State,
    fs: &mut FontSystem,
    cache: &mut UiTextCache,
) -> (Scene, UiHits) {
    let dark = s.effective_dark();
    let mut pal = Palette::new(dark);
    let g = s.geom();
    let mut hits = UiHits::default();
    // 原生底材生效时画布完全透明，让 DWM / NSVisualEffectView 透上来；
    // 标题栏与标签栏则用 92% 主题底色的半透明层压住滚过去的正文。
    // 没有原生底材时保持不透明清屏色，Linux 与测试截图行为不变。
    let clear = if s.native_backdrop {
        pal.chrome = pal.bg.with_a(0.92);
        [0.0, 0.0, 0.0, 0.0]
    } else {
        pal.bg.to_array()
    };
    let mut p = Painter::new(Scene::new(g.w, g.h, s.scale, clear), fs, pal, cache);

    paint_titlebar(&mut p, s, &g, &mut hits);
    paint_tabs(&mut p, s, &g, &mut hits);
    paint_sidebar(&mut p, s, &g, &mut hits);
    let show_empty = paint_document(&mut p, s, &g, &mut hits);
    if show_empty {
        paint_empty_state(&mut p, &g, &mut hits);
    }
    paint_status_bar(&mut p, s, &g, &mut hits);
    paint_drag_hint(&mut p, s, &g);
    paint_overlays(&mut p, s, &g, &mut hits);

    (p.scene, hits)
}
