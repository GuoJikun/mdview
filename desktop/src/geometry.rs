use crate::model::*;
use crate::state::State;
#[derive(Clone, Copy, Default)]
pub(crate) struct Rect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

impl Rect {
    pub(crate) fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub(crate) fn hit(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 <= self.x + self.w && p.1 >= self.y && p.1 <= self.y + self.h
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Geom {
    pub(crate) w: f32,
    pub(crate) h: f32,
    pub(crate) title_h: f32,
    pub(crate) tabs_h: f32,
    pub(crate) body_top: f32,
    pub(crate) body_bottom: f32,
    pub(crate) sidebar_w: f32,
    pub(crate) doc_x: f32,
    pub(crate) doc_top: f32,
    pub(crate) content_w: f32,
    pub(crate) show_tabs: bool,
    pub(crate) show_sidebar: bool,
}

pub(crate) fn geom(s: &State, w: f32, h: f32) -> Geom {
    let show_tabs = s.docs.len() > 1;
    let tabs_h = if show_tabs { TAB_H } else { 0.0 };
    let status_h = if s.mode == Mode::Wysiwyg { BAR_H } else { 0.0 };
    let body_top = TITLE_H + tabs_h;
    let body_bottom = (h - status_h).max(body_top + 10.0);
    let show_sidebar = s.mode != Mode::Source;
    let sidebar_w = if show_sidebar { OUTLINE_W } else { 0.0 };
    let avail_w = (w - sidebar_w).max(120.0);
    let max_w = if s.mode == Mode::Reading {
        (s.prefs.width - 60.0).max(320.0)
    } else if s.mode == Mode::Source {
        w.max(320.0)
    } else {
        s.prefs.width.max(360.0)
    };
    let col_w = max_w.min(if s.mode == Mode::Source { w } else { avail_w });
    let (doc_x, doc_top, content_w) = if s.mode == Mode::Source {
        (32.0, body_top + 56.0, (w - 64.0).max(120.0))
    } else {
        let doc_x = sidebar_w + (avail_w - col_w) / 2.0 + 32.0;
        let top_pad = if s.mode == Mode::Reading { 72.0 } else { 56.0 };
        (doc_x, body_top + top_pad, (col_w - 64.0).max(120.0))
    };
    Geom {
        w,
        h,
        title_h: TITLE_H,
        tabs_h,
        body_top,
        body_bottom,
        sidebar_w,
        doc_x,
        doc_top,
        content_w,
        show_tabs,
        show_sidebar,
    }
}

pub(crate) fn column_at(text: &str, caret: usize) -> usize {
    let caret = caret.min(text.len());
    let line_start = text[..caret].rfind('\n').map(|i| i + 1).unwrap_or(0);
    text[line_start..caret].chars().count() + 1
}
