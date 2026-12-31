use crate::render::{
    LAYER_BASE, LAYER_DECOR, LAYER_MODAL, LAYER_POPUP, LAYER_TOP, Scene, TextDraw,
};
use crate::theme::{Palette, Rgba, from_gc, gc, hex, hexa, white};
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight, Wrap};

use std::collections::HashMap;
use std::sync::Arc;

use crate::doc::{self, map_disp_range_to_src};
use crate::edit;
use crate::geometry::*;
use crate::menu::*;
use crate::model::*;
use crate::state::*;
use app::workspace;
use support::TextEncoding;

use ui::{Canvas, Icon, components::*, layout::*};

mod dialogs;
mod empty;
mod findbar;
mod menu;
mod scene;

pub(crate) use dialogs::{paint_confirm, paint_dialog};
pub(crate) use empty::paint_empty_state;
pub(crate) use findbar::paint_findbar;
pub(crate) use menu::paint_menu;
pub(crate) use scene::paint_scene;

#[derive(Clone, Default)]
pub(crate) struct FindHits {
    pub(crate) bar: Rect,
    pub(crate) expand: Rect,
    pub(crate) field: Rect,
    pub(crate) case: Rect,
    pub(crate) word: Rect,
    pub(crate) regex: Rect,
    pub(crate) prev: Rect,
    pub(crate) next: Rect,
    pub(crate) more: Rect,
    pub(crate) close: Rect,
    pub(crate) replace_field: Rect,
    pub(crate) preserve: Rect,
    pub(crate) replace_one: Rect,
    pub(crate) replace_all: Rect,
}

#[derive(Clone)]
pub(crate) struct MenuRowHit {
    pub(crate) rect: Rect,
    pub(crate) action: String,
    pub(crate) sub: Option<SubKind>,
    pub(crate) idx: usize,
}

#[derive(Clone, Default)]
pub(crate) struct DialogHits {
    pub(crate) ok: Rect,
    pub(crate) reset: Rect,
    pub(crate) card: Rect,
}

#[derive(Clone, Default)]
pub(crate) struct UiHits {
    pub(crate) menu_buttons: Vec<(MenuId, Rect)>,
    pub(crate) tb_min: Rect,
    pub(crate) tb_max: Rect,
    pub(crate) tb_close: Rect,
    pub(crate) tabs: Vec<(usize, Rect, Rect)>,
    pub(crate) tab_new: Rect,
    pub(crate) outline: Vec<(usize, Rect, f32)>,
    pub(crate) ws_head_buttons: Vec<(String, Rect)>,
    pub(crate) ws_search: Rect,
    pub(crate) ws_search_case: Rect,
    pub(crate) ws_search_filter: Rect,
    pub(crate) ws_context_rows: Vec<(String, Rect)>,
    pub(crate) ws_rows: Vec<(workspace::Row, Rect)>,
    pub(crate) ws_row_actions: Vec<(String, String, bool, Rect)>,
    pub(crate) ws_hits: Vec<(usize, Rect)>,
    pub(crate) ws_inline_input: Rect,
    pub(crate) empty_new: Rect,
    pub(crate) empty_open: Rect,
    pub(crate) empty_folder: Rect,
    pub(crate) scroll_track: Rect,
    pub(crate) scroll_thumb: Rect,
    pub(crate) find: FindHits,
    pub(crate) menu_popup: Rect,
    pub(crate) menu_rows: Vec<MenuRowHit>,
    pub(crate) submenu: Rect,
    pub(crate) submenu_rows: Vec<MenuRowHit>,
    pub(crate) dialog: DialogHits,
    pub(crate) dialog_buttons: Vec<(String, Rect)>,
    pub(crate) select_panel: Rect,
    pub(crate) select_rows: Vec<(usize, Rect)>,
    pub(crate) find_menu_item: Rect,
    pub(crate) confirm_buttons: Vec<(String, Rect)>,
    pub(crate) table_buttons: Vec<(String, Rect)>,
}

fn ui_family_tag(family: Family<'static>) -> u8 {
    match family {
        Family::SansSerif => 0,
        Family::Serif => 1,
        Family::Monospace => 2,
        Family::Cursive => 3,
        Family::Fantasy => 4,
        Family::Name(_) => 5,
    }
}

/// 界面文案的字形缓存：滚动 / 悬停只重画场景，不重复排版标题栏、侧栏、状态栏的静态文本。
#[derive(Default)]
pub(crate) struct UiTextCache {
    widths: HashMap<(String, u32, u16, u8), f32>,
    buffers: HashMap<(String, u32, u16, u8, [u32; 4]), Arc<Buffer>>,
}

impl UiTextCache {
    fn width_key(
        text: &str,
        size: f32,
        weight: Weight,
        family: Family<'static>,
    ) -> (String, u32, u16, u8) {
        (
            text.to_owned(),
            size.to_bits(),
            weight.0,
            ui_family_tag(family),
        )
    }

    fn buffer_key(
        text: &str,
        size: f32,
        weight: Weight,
        family: Family<'static>,
        color: Rgba,
    ) -> (String, u32, u16, u8, [u32; 4]) {
        (
            text.to_owned(),
            size.to_bits(),
            weight.0,
            ui_family_tag(family),
            [
                color.r.to_bits(),
                color.g.to_bits(),
                color.b.to_bits(),
                color.a.to_bits(),
            ],
        )
    }
}

pub(crate) struct Painter<'a> {
    pub(crate) scene: Scene,
    pub(crate) fs: &'a mut FontSystem,
    pub(crate) pal: Palette,
    pub(crate) cache: &'a mut UiTextCache,
}

impl<'a> Painter<'a> {
    pub(crate) fn new(
        scene: Scene,
        fs: &'a mut FontSystem,
        pal: Palette,
        cache: &'a mut UiTextCache,
    ) -> Self {
        Self {
            scene,
            fs,
            pal,
            cache,
        }
    }

    pub(crate) fn rect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        self.scene.rect(layer, x, y, w, h, c.to_array());
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn line(
        &mut self,
        layer: usize,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        c: Rgba,
    ) {
        self.scene.line(layer, x1, y1, x2, y2, width, c.to_array());
    }
    pub(crate) fn rrect(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        c: Rgba,
    ) {
        self.scene
            .rounded_rect(layer, x, y, w, h, radius, c.to_array());
    }
    pub(crate) fn border_rect(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        bw: f32,
        border: Rgba,
        fill: Rgba,
    ) {
        self.scene.border_rect(
            layer,
            x,
            y,
            w,
            h,
            radius,
            bw,
            border.to_array(),
            fill.to_array(),
        );
    }

    pub(crate) fn ui_font(
        &self,
        size: f32,
        weight: Weight,
        family: Family<'static>,
    ) -> (Metrics, Attrs<'static>) {
        let lh = (size * 1.38).max(size + 2.0);
        (
            Metrics::new(size, lh),
            Attrs::new().family(family).weight(weight),
        )
    }

    /// 单行 UI 文本；返回逻辑宽度。y 是文本行顶部。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn text_at(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        family: Family<'static>,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let key = UiTextCache::buffer_key(text, size, weight, family, color);
        let buf = if let Some(cached) = self.cache.buffers.get(&key) {
            Arc::clone(cached)
        } else {
            let (metrics, attrs) = self.ui_font(size, weight, family);
            let mut buf = Buffer::new(self.fs, metrics);
            buf.set_wrap(Wrap::None);
            buf.set_text(text, &attrs.color(gc(color)), Shaping::Advanced, None);
            buf.shape_until_scroll(self.fs, false);
            let arc = Arc::new(buf);
            if self.cache.buffers.len() >= 2048 {
                self.cache.buffers.clear();
            }
            self.cache.buffers.insert(key, Arc::clone(&arc));
            arc
        };
        let mut width = 0.0f32;
        for run in buf.layout_runs() {
            width = width.max(run.line_w);
        }
        self.scene.text(
            layer,
            TextDraw {
                buffer: buf,
                left: x,
                top: y,
                clip,
                color: gc(color),
            },
        );
        width
    }

    pub(crate) fn text(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        self.text_at(
            layer,
            text,
            x,
            y,
            size,
            weight,
            color,
            Family::SansSerif,
            clip,
        )
    }

    pub(crate) fn measure(
        &mut self,
        text: &str,
        size: f32,
        weight: Weight,
        family: Family<'static>,
    ) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let key = UiTextCache::width_key(text, size, weight, family);
        if let Some(width) = self.cache.widths.get(&key) {
            return *width;
        }
        let (metrics, attrs) = self.ui_font(size, weight, family);
        let mut buf = Buffer::new(self.fs, metrics);
        buf.set_wrap(Wrap::None);
        buf.set_text(text, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(self.fs, false);
        let mut width = 0.0f32;
        for run in buf.layout_runs() {
            width = width.max(run.line_w);
        }
        if self.cache.widths.len() >= 4096 {
            self.cache.widths.clear();
        }
        self.cache.widths.insert(key, width);
        width
    }

    pub(crate) fn line_h(size: f32) -> f32 {
        (size * 1.38).max(size + 2.0)
    }

    pub(crate) fn text_center_y(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        cy: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        family: Family<'static>,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        let top = cy - Self::line_h(size) * 0.5;
        self.text_at(layer, text, x, top, size, weight, color, family, clip)
    }
}

impl Canvas for Painter<'_> {
    fn palette(&self) -> &Palette {
        &self.pal
    }

    fn rect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
        Painter::rect(self, layer, x, y, w, h, color);
    }

    fn line(&mut self, layer: usize, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgba) {
        Painter::line(self, layer, x1, y1, x2, y2, width, color);
    }

    fn rrect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgba) {
        Painter::rrect(self, layer, x, y, w, h, radius, color);
    }

    fn border_rect(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        border_width: f32,
        border: Rgba,
        fill: Rgba,
    ) {
        Painter::border_rect(self, layer, x, y, w, h, radius, border_width, border, fill);
    }

    fn text_at(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        family: Family<'static>,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        Painter::text_at(self, layer, text, x, y, size, weight, color, family, clip)
    }

    fn measure(&mut self, text: &str, size: f32, weight: Weight, family: Family<'static>) -> f32 {
        Painter::measure(self, text, size, weight, family)
    }

    fn icon(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        icon: Icon,
        color: Rgba,
        clip: Option<[f32; 4]>,
    ) {
        self.scene
            .icon(layer, x, y, w, h, icon, color.to_array(), clip);
    }
}

// ---- 场景构建 --------------------------------------------------------------
