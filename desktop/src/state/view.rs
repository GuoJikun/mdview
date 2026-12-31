use super::*;
use crate::doc::{hit_buffer_disp, map_disp_to_src};
use support::text::{clamp_char_boundary, next_char_boundary, prev_char_boundary};

impl State {
    pub(crate) fn max_scroll(&self) -> f32 {
        let g = self.geom();
        let view_h = (g.body_bottom - g.body_top).max(1.0);
        let total = self.layout.as_ref().map(|l| l.total_height).unwrap_or(0.0);
        (total - view_h + 120.0).max(0.0)
    }
    pub(crate) fn scroll_by(&mut self, dy: f32) {
        let max = self.max_scroll();
        let d = self.doc_mut();
        d.scroll_y = (d.scroll_y + dy).clamp(0.0, max);
        self.sync_outline();
    }
    /// 按真实标题坐标同步当前大纲项（基准线在正文顶部下方 80px，不用滚动百分比）。
    pub(crate) fn sync_outline(&mut self) {
        let Some(lay) = &self.layout else {
            return;
        };
        if lay.outline.is_empty() {
            self.outline_active = 0;
            return;
        }
        let baseline = self.doc().scroll_y + 80.0;
        let mut active = 0usize;
        for (i, h) in lay.outline.iter().enumerate() {
            if h.y <= baseline {
                active = i;
            } else {
                break;
            }
        }
        self.outline_active = active;
    }
}

pub(crate) fn hit_doc(state: &State, p: (f32, f32)) -> Option<usize> {
    let g = state.geom();
    let lay = state.layout.as_ref()?;
    let doc = state.doc();
    let origin_y = g.doc_top - doc.scroll_y;
    let mut best: Option<(f32, usize)> = None;
    for (bi, block) in lay.blocks.iter().enumerate() {
        let sy = origin_y + block.y;
        let dist = if p.1 < sy {
            sy - p.1
        } else if p.1 > sy + block.height {
            p.1 - (sy + block.height)
        } else {
            0.0
        };
        if best.map_or(true, |(d, _)| dist < d) {
            best = Some((dist, bi));
        }
    }
    let bi = best?.1;
    let block = lay.blocks.get(bi)?;
    let mut best_t: Option<(f32, usize)> = None;
    for ti in block.texts.clone() {
        let Some(t) = lay.texts.get(ti) else { continue };
        let sx = g.doc_x + t.x;
        let sy = origin_y + t.y;
        let dx = if p.0 < sx {
            sx - p.0
        } else if p.0 > sx + t.width {
            p.0 - (sx + t.width)
        } else {
            0.0
        };
        let dy = if p.1 < sy {
            sy - p.1
        } else if p.1 > sy + t.height {
            p.1 - (sy + t.height)
        } else {
            0.0
        };
        let d = dx + dy;
        if best_t.map_or(true, |(bd, _)| d < bd) {
            best_t = Some((d, ti));
        }
    }
    let Some((_, ti)) = best_t else {
        return Some(block.start.min(doc.text.len()));
    };
    let t = lay.texts.get(ti)?;
    let buf = lay.buffers.get(t.buf)?;
    let local_x = p.0 - (g.doc_x + t.x);
    let local_y = p.1 - (origin_y + t.y);
    let disp = hit_buffer_disp(buf, t, local_x, local_y);
    let src = map_disp_to_src(&t.map, disp).unwrap_or(block.start);
    Some(clamp_char_boundary(&doc.text, src.min(doc.text.len())))
}

pub(crate) fn word_range(text: &str, pos: usize) -> (usize, usize) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut a = pos.min(text.len());
    while a > 0 {
        let prev = prev_char_boundary(text, a);
        let c = text[prev..a].chars().next().unwrap_or(' ');
        if is_word(c) {
            a = prev;
        } else {
            break;
        }
    }
    let mut b = pos.min(text.len());
    while b < text.len() {
        let n = next_char_boundary(text, b);
        let c = text[b..n].chars().next().unwrap_or(' ');
        if is_word(c) {
            b = n;
        } else {
            break;
        }
    }
    if a == b {
        (pos.min(text.len()), pos.min(text.len()))
    } else {
        (a, b)
    }
}

pub(crate) fn ensure_caret_visible(state: &mut State) {
    let g = state.geom();
    let Some(cr) = state
        .layout
        .as_ref()
        .and_then(|l| l.caret_rect(state.doc().focus))
    else {
        return;
    };
    let view_top = g.body_top + 12.0;
    let view_bottom = g.body_bottom - 12.0;
    let caret_top = g.doc_top + cr[1] - state.doc().scroll_y;
    let caret_bottom = caret_top + cr[3];
    let mut delta = 0.0;
    if caret_top < view_top {
        delta = caret_top - view_top;
    } else if caret_bottom > view_bottom {
        delta = caret_bottom - view_bottom;
    }
    if delta != 0.0 {
        let max = state.max_scroll();
        let d = state.doc_mut();
        d.scroll_y = (d.scroll_y + delta).clamp(0.0, max);
        state.sync_outline();
    }
}

// ---- 交互事件 --------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn scroll_reuses_layout_and_edit_rebuilds() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(1, None, "abc\n\n**def**".into(), TextEncoding::Utf8);
        st.ensure_layout(&mut gpu.font_system);
        let old = Arc::clone(&st.layout.as_ref().unwrap().buffers[0]);
        let old_second = Arc::clone(&st.layout.as_ref().unwrap().buffers[1]);
        st.scroll_by(24.0);
        st.ensure_layout(&mut gpu.font_system);
        let after_scroll = Arc::clone(&st.layout.as_ref().unwrap().buffers[0]);
        assert!(Arc::ptr_eq(&old, &after_scroll), "滚动不应重建排版");
        st.docs[0].send(Message::InsertText { text: "x".into() });
        st.ensure_layout(&mut gpu.font_system);
        let after_edit = Arc::clone(&st.layout.as_ref().unwrap().buffers[0]);
        assert!(!Arc::ptr_eq(&old, &after_edit), "编辑后必须重建排版");
        let after_second = Arc::clone(&st.layout.as_ref().unwrap().buffers[1]);
        assert!(
            Arc::ptr_eq(&old_second, &after_second),
            "未改动块应复用排版"
        );
        let edited = st.docs[0].text.clone();
        let mut fresh = State::new();
        fresh.window_size = (900.0, 600.0);
        fresh.scale = 1.0;
        fresh.docs[0] = Doc::from_text(2, None, edited, TextEncoding::Utf8);
        fresh.ensure_layout(&mut gpu.font_system);
        let a = st.layout.as_ref().unwrap();
        let b = fresh.layout.as_ref().unwrap();
        assert_eq!(a.total_height, b.total_height);
        assert_eq!(a.blocks.len(), b.blocks.len());
        for (x, y) in a.blocks.iter().zip(&b.blocks) {
            assert_eq!(
                (x.start, x.end, x.y, x.height),
                (y.start, y.end, y.y, y.height)
            );
        }
    }
}
