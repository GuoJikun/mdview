use super::*;
use crate::doc::hit_buffer_src;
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
    /// 按 0..1 比例直接定位文档滚动（滚动条拖动 / 点击轨道）。
    pub(crate) fn set_scroll_ratio(&mut self, ratio: f32) {
        let max = self.max_scroll();
        self.doc_mut().scroll_y = ratio.clamp(0.0, 1.0) * max;
        self.sync_outline();
    }
    /// 侧栏大纲区域：返回（标题起点 y、可显示行数），工作区打开时在大纲上半部分之下。
    pub(crate) fn outline_layout(&self, g: &Geom) -> (f32, usize) {
        let mut start_y = g.body_top;
        if self.ws_root.is_some() {
            let (files_h, _) = self.ws_layout(g);
            start_y = g.body_top + files_h + 1.0;
        }
        let avail = (g.body_bottom - 20.0 - (start_y + 46.0)).max(0.0);
        (start_y, (avail / 28.0).floor() as usize)
    }
    pub(crate) fn outline_visible_rows(&self) -> usize {
        let g = self.geom();
        self.outline_layout(&g).1
    }
    pub(crate) fn scroll_outline_by(&mut self, delta: isize) {
        let len = self.layout.as_ref().map(|l| l.outline.len()).unwrap_or(0);
        if len == 0 {
            self.outline_scroll = 0;
            return;
        }
        let visible = self.outline_visible_rows().max(1);
        let max = len.saturating_sub(visible) as isize;
        self.outline_scroll = (self.outline_scroll as isize + delta).clamp(0, max) as usize;
    }
    /// 当前标题滚出可视区域时自动调整大纲滚动位置。
    pub(crate) fn ensure_outline_visible(&mut self) {
        let Some(len) = self.layout.as_ref().map(|l| l.outline.len()) else {
            return;
        };
        if len == 0 {
            self.outline_scroll = 0;
            return;
        }
        let visible = self.outline_visible_rows().max(1);
        let max_start = len.saturating_sub(visible);
        let active = self.outline_active.min(len.saturating_sub(1));
        if active < self.outline_scroll {
            self.outline_scroll = active;
        } else if active >= self.outline_scroll + visible {
            self.outline_scroll = active + 1 - visible;
        }
        self.outline_scroll = self.outline_scroll.min(max_start);
    }
    /// 按真实标题坐标同步当前大纲项（基准线在正文顶部下方 80px，不用滚动百分比）。
    pub(crate) fn sync_outline(&mut self) {
        let active = {
            let Some(lay) = &self.layout else {
                return;
            };
            if lay.outline.is_empty() {
                self.outline_active = 0;
                self.outline_scroll = 0;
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
            active
        };
        self.outline_active = active;
        self.ensure_outline_visible();
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollbarGeom {
    pub(crate) track: Rect,
    pub(crate) thumb: Rect,
    pub(crate) view_h: f32,
}

/// 文档纵向滚动条几何：14px 可点击轨道（避开右侧 6px 窗口缩放边），8px 滑块。
pub(crate) fn scrollbar_geom(state: &State) -> Option<ScrollbarGeom> {
    let g = state.geom();
    let lay = state.layout.as_ref()?;
    let view_h = (g.body_bottom - g.body_top).max(1.0);
    if lay.total_height <= view_h {
        return None;
    }
    let max_scroll = state.max_scroll();
    if max_scroll <= 0.0 {
        return None;
    }
    let thumb_h = (view_h * view_h / (view_h + max_scroll)).clamp(32.0, view_h);
    let ratio = (state.doc().scroll_y / max_scroll).clamp(0.0, 1.0);
    let track = Rect::new(g.w - 20.0, g.body_top, 14.0, view_h);
    let thumb = Rect::new(
        track.x + 3.0,
        g.body_top + ratio * (view_h - thumb_h),
        8.0,
        thumb_h,
    );
    Some(ScrollbarGeom {
        track,
        thumb,
        view_h,
    })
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
    let src = hit_buffer_src(&doc.text, &t.map, buf, t, local_x, local_y).unwrap_or(block.start);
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
        .and_then(|l| l.caret_rect(&state.doc().text, state.doc().focus))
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

    #[test]
    fn scrollbar_geometry_and_ratio_scroll() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        let mut src = String::new();
        for i in 0..80 {
            src.push_str(&format!("第 {i} 段\n\n"));
        }
        st.docs[0] = Doc::from_text(1, None, src, TextEncoding::Utf8);
        st.ensure_layout(&mut gpu.font_system);
        let sb = scrollbar_geom(&st).expect("long document should show scrollbar");
        assert!(sb.track.w >= 14.0 && sb.thumb.w >= 8.0);
        assert!(sb.thumb.y >= sb.track.y);
        assert!(sb.thumb.y + sb.thumb.h <= sb.track.y + sb.track.h + 0.01);
        st.set_scroll_ratio(0.5);
        let mid = scrollbar_geom(&st).unwrap();
        assert!((st.doc().scroll_y - st.max_scroll() * 0.5).abs() < 0.01);
        assert!(mid.thumb.y > sb.thumb.y);
        st.set_scroll_ratio(1.0);
        let end = scrollbar_geom(&st).unwrap();
        assert!((end.thumb.y + end.thumb.h - (end.track.y + end.track.h)).abs() < 0.01);
    }

    #[test]
    fn source_mode_switch_preserves_chinese_selection_and_edits() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(1, None, "前 **粗体** 后".into(), TextEncoding::Utf8);
        st.ensure_layout(&mut gpu.font_system);
        st.docs[0].select_bytes(6, 12);
        st.docs[0].clamp();
        assert_eq!(st.docs[0].selection(), 6..12);

        st.set_mode(Mode::Source);
        assert!(st.docs[0].source_active);
        assert_eq!(st.docs[0].selection(), 6..12);
        st.ensure_layout(&mut gpu.font_system);
        assert_eq!(st.layout.as_ref().unwrap().blocks.len(), 1);

        st.docs[0].insert_text("X");
        st.ensure_layout(&mut gpu.font_system);
        assert_eq!(st.docs[0].text, "前 **X** 后");
        assert!(st.docs[0].source_active);

        st.set_mode(Mode::Wysiwyg);
        assert!(!st.docs[0].source_active);
        assert_eq!(st.docs[0].selection(), 7..7);
        st.ensure_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().unwrap();
        assert!(!lay.blocks.is_empty());

        // 源码视图里的编辑与所见即所得共用同一条撤销栈
        st.docs[0].undo();
        st.ensure_layout(&mut gpu.font_system);
        assert_eq!(st.docs[0].text, "前 **粗体** 后");
    }

    #[test]
    fn inline_image_mixed_with_text_keeps_alt_text_layout() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(
            1,
            None,
            "前 ![图](missing.png) 后".into(),
            TextEncoding::Utf8,
        );
        st.ensure_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().unwrap();
        assert!(lay.images.is_empty(), "行内混排图片不应走整块图片渲染");
        assert_eq!(lay.blocks.len(), 1);
        let mut shown = String::new();
        for t in &lay.texts {
            if let Some(buf) = lay.buffers.get(t.buf) {
                for run in buf.layout_runs() {
                    shown.push_str(run.text);
                }
            }
        }
        assert!(shown.contains('前') && shown.contains('图') && shown.contains('后'));
        assert!(!shown.contains("![") && !shown.contains("missing.png"));
    }

    #[test]
    fn math_and_footnote_refs_render_as_visible_formulas_and_numbers() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(
            1,
            None,
            "公式 $E=mc^2$ 与脚注[^a]\n\n[^a]: 注释内容".into(),
            TextEncoding::Utf8,
        );
        st.ensure_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().unwrap();
        let mut shown = String::new();
        for t in &lay.texts {
            if let Some(buf) = lay.buffers.get(t.buf) {
                for run in buf.layout_runs() {
                    shown.push_str(run.text);
                }
            }
        }
        assert_eq!(lay.maths.len(), 1, "公式应走 RaTeX 栅格化");
        let m = &lay.maths[0];
        assert!(m.path.is_file(), "公式缓存图片应存在: {:?}", m.path);
        assert!(m.w > 8.0 && m.h > 8.0, "公式尺寸应有效: {}x{}", m.w, m.h);
        assert!(
            m.src_start < m.src_end && m.src_end <= st.docs[0].text.len(),
            "公式源码区间应有效: {}..{}",
            m.src_start,
            m.src_end
        );
        assert!(
            shown.contains('\u{2060}'),
            "文本流中应有公式占位: {shown:?}"
        );
        assert!(!shown.contains('$'), "公式定界符应被折叠: {shown:?}");
        assert!(shown.contains("[1]"), "脚注引用应显示编号: {shown:?}");
        assert!(shown.contains("注释内容"), "脚注正文应可见: {shown:?}");
    }

    #[test]
    fn math_placeholder_width_matches_rendered_formula_and_invalid_falls_back() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(
            1,
            None,
            "前 $\\frac{a}{b}+x^2$ 后".into(),
            TextEncoding::Utf8,
        );
        st.ensure_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().unwrap();
        assert_eq!(lay.maths.len(), 1);
        let m = &lay.maths[0];
        let t = &lay.texts[0];
        let buf = &lay.buffers[t.buf];
        let mut glyph_w = None;
        for run in buf.layout_runs() {
            for g in run.glyphs {
                if run.text.get(g.start..g.end) == Some("\u{2060}") {
                    glyph_w = Some(g.w);
                }
            }
        }
        let gw = glyph_w.expect("应找到公式占位 glyph");
        assert!(
            (gw - m.w).abs() < 2.0,
            "占位 glyph 宽度应贴合公式宽度: glyph={gw}, math={}",
            m.w
        );

        let mut bad = State::new();
        bad.window_size = (900.0, 600.0);
        bad.scale = 1.0;
        bad.docs[0] = Doc::from_text(2, None, "坏公式 $\\frac{a}{$".into(), TextEncoding::Utf8);
        bad.ensure_layout(&mut gpu.font_system);
        let lay = bad.layout.as_ref().unwrap();
        assert!(lay.maths.is_empty(), "非法公式应回退源码显示");
        let mut shown = String::new();
        for t in &lay.texts {
            if let Some(buf) = lay.buffers.get(t.buf) {
                for run in buf.layout_runs() {
                    shown.push_str(run.text);
                }
            }
        }
        assert!(
            shown.contains("\\frac{a}{"),
            "回退展示应保留源码: {shown:?}"
        );
    }

    #[test]
    fn formula_at_wrapped_line_end_keeps_placeholder_advance() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 350.0);
        st.scale = 1.0;
        let src = "第一行内容很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长很长的公式在行尾 $\\frac{a+b}{c+d}$ 后面还有文字";
        st.docs[0] = Doc::from_text(1, None, src.into(), TextEncoding::Utf8);
        st.ensure_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().unwrap();
        assert_eq!(lay.maths.len(), 1, "折行后公式仍应被放置: {:?}", lay.maths);
        let t = &lay.texts[0];
        let buf = &lay.buffers[t.buf];
        let mut glyph_w = None;
        for run in buf.layout_runs() {
            for g in run.glyphs {
                if run.text.get(g.start..g.end) == Some("\u{2060}") {
                    glyph_w = Some(g.w);
                }
            }
        }
        assert!(
            glyph_w.is_some_and(|w| (w - lay.maths[0].w).abs() < 2.0),
            "行尾公式占位宽度应贴合公式: glyph={glyph_w:?}, math={}",
            lay.maths[0].w
        );
    }

    #[test]
    fn math_click_and_caret_support_positions_inside_formula() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(1, None, "前 $a+b+c$ 后".into(), TextEncoding::Utf8);
        st.ensure_layout(&mut gpu.font_system);
        let g = st.geom();
        let lay = st.layout.as_ref().unwrap();
        let m = lay.maths[0].clone();
        assert_eq!(&st.docs[0].text[m.src_start..m.src_end], "a+b+c");
        let hit_at = |frac: f32| {
            let p = (g.doc_x + m.x + m.w * frac, g.doc_top + m.y + m.h * 0.5);
            hit_doc(&st, p).expect("应在公式内命中")
        };
        let h0 = hit_at(0.15);
        let hmid = hit_at(0.5);
        let h1 = hit_at(0.85);
        assert!(
            h0 > m.src_start && h0 < hmid,
            "左侧点击应落在公式内部: {h0}"
        );
        assert!(
            hmid > m.src_start && hmid < m.src_end,
            "公式中间点击应落在源码中间而不是边界: {hmid}"
        );
        assert!(h1 > hmid && h1 < m.src_end, "右侧点击应更靠后: {h1}");
        assert!(st.docs[0].text.is_char_boundary(hmid));

        let text = &st.docs[0].text;
        let mut xs = Vec::new();
        for b in m.src_start..=m.src_end {
            if text.is_char_boundary(b) {
                let cr = lay.caret_rect(text, b).expect("公式内源码位置应有光标");
                xs.push(cr[0]);
            }
        }
        assert_eq!(xs.len(), 6, "5 个字符应有 6 个独立光标位置");
        for w in xs.windows(2) {
            assert!(w[1] > w[0] + 0.5, "公式内光标应逐字符前进: {xs:?}");
        }
        assert!(
            (xs[0] - m.x).abs() < 2.0 && (xs[5] - (m.x + m.w)).abs() < 2.0,
            "公式首尾光标应对齐公式图片边界: xs={xs:?}, m=({}, {})",
            m.x,
            m.x + m.w
        );
    }

    #[test]
    fn outline_scrolls_with_wheel_and_follows_active_heading() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 360.0);
        st.scale = 1.0;
        let mut src = String::new();
        for i in 0..30 {
            src.push_str(&format!("# 标题 {i}\n\n正文 {i}\n\n"));
        }
        st.docs[0] = Doc::from_text(1, None, src, TextEncoding::Utf8);
        st.ensure_layout(&mut gpu.font_system);
        let total = st.layout.as_ref().unwrap().outline.len();
        assert_eq!(total, 30);
        let visible = st.outline_visible_rows();
        assert!(
            visible > 0 && visible + 4 < total,
            "visible={visible} total={total}"
        );

        st.scroll_outline_by(5);
        assert_eq!(st.outline_scroll, 5);
        st.scroll_outline_by(1000);
        assert_eq!(st.outline_scroll, total - visible);
        st.scroll_outline_by(-1000);
        assert_eq!(st.outline_scroll, 0);

        let max = st.max_scroll();
        st.docs[0].scroll_y = max;
        st.sync_outline();
        let active = st.outline_active;
        assert_eq!(active, total - 1, "滚动到底应高亮最后一个标题");
        assert!(
            st.outline_scroll <= active && active < st.outline_scroll + visible,
            "当前标题应滚动到可视区域: active={active}, scroll={}, visible={visible}",
            st.outline_scroll
        );
        assert!(st.outline_scroll > 0, "长大纲应自动向下跟随当前标题");
    }

    #[test]
    fn focused_math_switches_to_exact_source_editing() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(1, None, "前 $\\frac{a}{b}$ 后".into(), TextEncoding::Utf8);
        st.ensure_layout(&mut gpu.font_system);
        let g = st.geom();
        let lay = st.layout.as_ref().unwrap();
        assert_eq!(lay.maths.len(), 1, "未聚焦公式应显示渲染图片");
        let m = lay.maths[0].clone();
        assert_eq!(&st.docs[0].text[m.src_start..m.src_end], "\\frac{a}{b}");

        // 点击渲染后的公式中间，先映射到公式源码内部，随后聚焦进入源码编辑态。
        let hit = hit_doc(
            &st,
            (g.doc_x + m.x + m.w * 0.5, g.doc_top + m.y + m.h * 0.5),
        )
        .unwrap();
        assert!(
            hit > m.src_start && hit < m.src_end,
            "点击公式中间应进入公式内部: {hit} not in {}..{}",
            m.src_start,
            m.src_end
        );
        st.docs[0].focus = hit;
        st.docs[0].anchor = hit;
        st.ensure_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().unwrap();
        assert!(
            lay.maths.is_empty(),
            "聚焦公式后应切换为源码编辑，不再画公式图片"
        );
        let mut shown = String::new();
        for t in &lay.texts {
            if let Some(buf) = lay.buffers.get(t.buf) {
                for run in buf.layout_runs() {
                    shown.push_str(run.text);
                }
            }
        }
        assert!(shown.contains("\\frac{a}{b}"), "源码应可见: {shown:?}");

        // 源码编辑态每个字符都有精确光标与点击映射（分式分子/分母不再按列挤压）。
        let text = st.docs[0].text.clone();
        let mut prev_x = f32::NEG_INFINITY;
        for pos in m.src_start + 1..m.src_end {
            if !text.is_char_boundary(pos) {
                continue;
            }
            let cr = lay.caret_rect(&text, pos).expect("公式源码位置应有光标");
            assert!(
                cr[0] > prev_x,
                "源码字符光标应逐字节前进: pos={pos} x={}",
                cr[0]
            );
            prev_x = cr[0];
            let hit2 = hit_doc(
                &st,
                (g.doc_x + cr[0] + 0.1, g.doc_top + cr[1] + cr[3] * 0.5),
            )
            .unwrap();
            assert_eq!(hit2, pos, "点击源码光标位置应精确命中同一字符边界");
        }

        // 直接修改分式内部源码并重建排版，仍然是源码编辑态。
        let edit_at = m.src_start + "\\frac{a".len();
        st.docs[0].click_byte(edit_at, false);
        st.docs[0].clamp();
        assert_eq!(st.docs[0].focus, edit_at, "应定位到分式内部的源码位置");
        st.docs[0].insert_text("x");
        st.ensure_layout(&mut gpu.font_system);
        assert!(
            st.docs[0].text.contains("\\frac{ax}{b}"),
            "应能直接编辑分式内部源码: {}",
            st.docs[0].text
        );
        assert!(st.layout.as_ref().unwrap().maths.is_empty());

        // 光标移出公式后恢复渲染显示。
        st.docs[0].focus = 0;
        st.docs[0].anchor = 0;
        st.ensure_layout(&mut gpu.font_system);
        assert_eq!(
            st.layout.as_ref().unwrap().maths.len(),
            1,
            "离开公式应恢复图片渲染"
        );
    }

    #[test]
    fn display_math_focused_source_editing() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(
            1,
            None,
            "$$\n\\frac{a}{b}\n$$\n\n尾".into(),
            TextEncoding::Utf8,
        );
        st.docs[0].focus = st.docs[0].text.len();
        st.docs[0].anchor = st.docs[0].focus;
        st.ensure_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().unwrap();
        assert_eq!(lay.maths.len(), 1);
        let m = lay.maths[0].clone();
        st.docs[0].focus = m.src_start + 6;
        st.docs[0].anchor = st.docs[0].focus;
        st.ensure_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().unwrap();
        assert!(lay.maths.is_empty(), "块级公式聚焦也应切源码编辑");
        let mut shown = String::new();
        for t in &lay.texts {
            if let Some(buf) = lay.buffers.get(t.buf) {
                for run in buf.layout_runs() {
                    shown.push_str(run.text);
                }
            }
        }
        assert!(
            shown.contains("\\frac{a}{b}"),
            "块级公式源码应可见: {shown:?}"
        );
    }

    #[test]
    fn display_math_is_centered_and_clickable_with_aligned_caret() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(
            1,
            None,
            "$$\n\\frac{a}{b}\n$$\n\n尾".into(),
            TextEncoding::Utf8,
        );
        st.docs[0].focus = st.docs[0].text.len();
        st.docs[0].anchor = st.docs[0].focus;
        st.ensure_layout(&mut gpu.font_system);
        let g = st.geom();
        let lay = st.layout.as_ref().unwrap();
        assert_eq!(lay.maths.len(), 1);
        let m = lay.maths[0].clone();
        let t = &lay.texts[0];
        let expect_x = t.x + (t.width - m.w).max(0.0) * 0.5;
        assert!(
            (m.x - expect_x).abs() < 2.0,
            "块级公式应居中: m.x={} expect={} width={}",
            m.x,
            expect_x,
            t.width
        );

        let p = (g.doc_x + m.x + m.w * 0.5, g.doc_top + m.y + m.h * 0.5);
        let hit = hit_doc(&st, p).expect("块级公式中间应能命中");
        assert!(
            hit > m.src_start && hit < m.src_end,
            "块级公式中间点击应落在源码内部: {hit} not in {}..{}",
            m.src_start,
            m.src_end
        );

        let text = &st.docs[0].text;
        let mut xs = Vec::new();
        for b in m.src_start..=m.src_end {
            if text.is_char_boundary(b) {
                let cr = lay.caret_rect(text, b).expect("块级公式源码位置应有光标");
                xs.push(cr[0]);
            }
        }
        assert!(
            (xs[0] - m.x).abs() < 2.0 && (xs[xs.len() - 1] - (m.x + m.w)).abs() < 2.0,
            "块级公式首尾光标应对齐居中后的图片边界: xs={xs:?}, m=({}, {})",
            m.x,
            m.x + m.w
        );
        let mut distinct = xs.clone();
        distinct.sort_by(|a, b| a.total_cmp(b));
        distinct.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        assert!(
            distinct.len() >= 3,
            "块级公式内应有多个独立光标位置: {xs:?}"
        );
    }

    #[test]
    fn select_menu_updates_preferences_and_closes() {
        let mut st = State::new();
        st.prefs = Prefs::default();
        st.open_select_menu(SelectBinding::Font);
        let open = st.open_select.as_ref().expect("应展开字体下拉");
        assert_eq!(open.binding, SelectBinding::Font);
        assert_eq!(open.highlighted, 0);
        st.move_select_highlight(1);
        assert_eq!(st.open_select.as_ref().unwrap().highlighted, 1);
        st.choose_select(None);
        assert!(st.open_select.is_none());
        assert!(matches!(st.prefs.font, crate::doc::FontKind::Serif));

        st.open_select_menu(SelectBinding::StartupView);
        st.select_edge(true);
        st.choose_select(None);
        assert!(matches!(st.prefs.startup_view, Mode::Source));
        assert!(st.open_select.is_none());
    }

    #[test]
    fn failed_remote_image_does_not_force_relayout_loop() {
        let mut gpu = crate::render::create_headless_gpu();
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.docs[0] = Doc::from_text(
            1,
            None,
            "![远程](https://example.invalid/not-found.png)".into(),
            TextEncoding::Utf8,
        );
        st.ensure_layout(&mut gpu.font_system);
        assert!(st.layout_key.is_some());
        let url = "https://example.invalid/not-found.png";
        st.remote_image_finished(url, false);
        assert!(st.remote_failed.contains(url), "失败 URL 应被记住");
        assert!(
            st.layout_key.is_some(),
            "下载失败不应清空 layout_key 触发下一帧重排与重试"
        );
        st.remote_image_finished(url, true);
        assert!(
            st.layout_key.is_none(),
            "下载成功应清空 layout_key 让重排读取缓存图片"
        );
    }
}
