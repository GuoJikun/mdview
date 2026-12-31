use super::*;

/// glyphon 0.12 只绘制 glyph，不处理 cosmic-text 的 `LayoutRun::decorations`，
/// 这里把下划线 / 删除线按布局结果转成矩形，画在独立图层上（盖住正文、位于弹层之下）。
fn push_text_decorations(
    p: &mut Painter<'_>,
    buf: &Buffer,
    base_x: f32,
    base_y: f32,
    clip: [f32; 4],
    fallback: Rgba,
) {
    for run in buf.layout_runs() {
        for span in run.decorations {
            let glyphs = &run.glyphs[span.glyph_range.clone()];
            if glyphs.is_empty() {
                continue;
            }
            let mut x_min = f32::INFINITY;
            let mut x_max = f32::NEG_INFINITY;
            for g in glyphs {
                x_min = x_min.min(g.x);
                x_max = x_max.max(g.x + g.w);
            }
            let width = x_max - x_min;
            if width <= 0.0 {
                continue;
            }
            let deco = &span.data;
            let td = &deco.text_decoration;
            let font_size = span.font_size;
            let base_color = span.color_opt.map(from_gc).unwrap_or(fallback);
            let thickness = |metrics: cosmic_text::DecorationMetrics| {
                (metrics.thickness * font_size).max(1.0).ceil()
            };
            let x = base_x + x_min;
            match td.underline {
                cosmic_text::UnderlineStyle::None => {}
                cosmic_text::UnderlineStyle::Single => {
                    let color = td.underline_color_opt.map(from_gc).unwrap_or(base_color);
                    let th = thickness(deco.underline_metrics);
                    let y = base_y + run.line_y - deco.underline_metrics.offset * font_size;
                    push_clipped_rrect(p, LAYER_DECOR, [x, y, width, th], clip, 0.0, color);
                }
                cosmic_text::UnderlineStyle::Double => {
                    let color = td.underline_color_opt.map(from_gc).unwrap_or(base_color);
                    let th = thickness(deco.underline_metrics);
                    let y = base_y + run.line_y - deco.underline_metrics.offset * font_size;
                    push_clipped_rrect(p, LAYER_DECOR, [x, y, width, th], clip, 0.0, color);
                    push_clipped_rrect(
                        p,
                        LAYER_DECOR,
                        [x, y + th * 2.0, width, th],
                        clip,
                        0.0,
                        color,
                    );
                }
            }
            if td.strikethrough {
                let color = td
                    .strikethrough_color_opt
                    .map(from_gc)
                    .unwrap_or(base_color);
                let th = thickness(deco.strikethrough_metrics);
                let y = base_y + run.line_y - deco.strikethrough_metrics.offset * font_size;
                push_clipped_rrect(p, LAYER_DECOR, [x, y, width, th], clip, 0.0, color);
            }
        }
    }
}

pub(super) fn paint_document(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) -> bool {
    let layout = s.layout.as_ref();
    // 文档区
    let doc_clip = [
        g.sidebar_w,
        g.body_top,
        g.w - g.sidebar_w,
        g.body_bottom - g.body_top,
    ];
    let doc = s.doc();
    let show_empty =
        doc.pristine() && s.mode != Mode::Source && layout.map(|l| l.empty).unwrap_or(true);
    if let Some(lay) = layout {
        let scroll = doc.scroll_y;
        let origin_y = g.doc_top - scroll;
        // 独立成段的图片：交给 GPU 纹理管线按真实文件绘制
        for img in &lay.images {
            let ix = g.doc_x + img.x;
            let iy = origin_y + img.y;
            if rect_intersects([ix, iy, img.w, img.h], doc_clip) {
                p.scene
                    .image(LAYER_BASE, img.path.clone(), ix, iy, img.w, img.h, doc_clip);
                // 光标落在图片块里时画一圈聚焦描边（图片块是原子，不展开源码）
                let focused = s.mode == Mode::Wysiwyg
                    && doc.focus >= img.block_start
                    && doc.focus <= img.block_end;
                if focused {
                    let c = p.pal.accent;
                    let t = 2.0;
                    p.rect(LAYER_BASE, ix - t, iy - t, img.w + t * 2.0, t, c);
                    p.rect(LAYER_BASE, ix - t, iy + img.h, img.w + t * 2.0, t, c);
                    p.rect(LAYER_BASE, ix - t, iy, t, img.h, c);
                    p.rect(LAYER_BASE, ix + img.w, iy, t, img.h, c);
                }
            }
        }
        // 数学公式：RaTeX 栅格化的透明图片覆盖在透明占位字符位置。
        for m in &lay.maths {
            let mx = g.doc_x + m.x;
            let my = origin_y + m.y;
            if rect_intersects([mx, my, m.w, m.h], doc_clip) {
                p.scene
                    .image_static(LAYER_BASE, m.path.clone(), mx, my, m.w, m.h, doc_clip);
            }
        }
        let sel = doc.selection();
        let find_ranges = if s.find_open {
            s.find_ranges_on(&doc.text).unwrap_or_default()
        } else {
            Vec::new()
        };
        let cursor_idx = s.match_cursor.min(find_ranges.len().saturating_sub(1));

        // block decorations + selection/find/caret
        for block in &lay.blocks {
            let sy = origin_y + block.y;
            let sx = g.doc_x + block.x;
            if !rect_intersects([sx, sy, block.width, block.height], doc_clip) {
                continue;
            }
            let code_c = p.pal.code_bg;
            let border_c = p.pal.border;
            let quote_c = p.pal.quote_border;
            let rule_c = p.pal.rule;
            let faint_c = p.pal.faint;
            match &block.decor {
                doc::BlockDecor::Code { lang } => {
                    push_clipped_rrect(
                        p,
                        LAYER_BASE,
                        [sx, sy, block.width, block.height],
                        doc_clip,
                        6.0,
                        code_c,
                    );
                    push_clipped_rrect(
                        p,
                        LAYER_BASE,
                        [sx, sy, block.width, 1.0],
                        doc_clip,
                        0.0,
                        border_c,
                    );
                    if !lang.is_empty() {
                        let lw = p.measure(lang, 11.0, Weight::MEDIUM, Family::SansSerif);
                        p.text(
                            LAYER_BASE,
                            lang,
                            sx + block.width - lw - 12.0,
                            sy + 8.0,
                            11.0,
                            Weight::MEDIUM,
                            faint_c,
                            Some(doc_clip),
                        );
                    }
                }
                doc::BlockDecor::Quote => {
                    push_clipped_rrect(
                        p,
                        LAYER_BASE,
                        [sx, sy, 3.0, block.height],
                        doc_clip,
                        0.0,
                        quote_c,
                    );
                }
                doc::BlockDecor::Hr => {
                    push_clipped_rrect(
                        p,
                        LAYER_BASE,
                        [sx, sy + 10.0, block.width, 1.0],
                        doc_clip,
                        0.0,
                        rule_c,
                    );
                }
                doc::BlockDecor::Table {
                    rows,
                    cols,
                    cell_rects,
                    header_rows,
                } => {
                    if !cell_rects.is_empty() {
                        let mut max_x = 0.0f32;
                        let mut max_y = 0.0f32;
                        for (idx, cr) in cell_rects.iter().enumerate() {
                            let cx = g.doc_x + cr[0];
                            let cyy = origin_y + cr[1];
                            max_x = max_x.max(cr[0] + cr[2]);
                            max_y = max_y.max(cr[1] + cr[3]);
                            let r_idx = idx / (*cols).max(1);
                            if r_idx < *header_rows {
                                push_clipped_rrect(
                                    p,
                                    LAYER_BASE,
                                    [cx, cyy, cr[2], cr[3]],
                                    doc_clip,
                                    0.0,
                                    code_c,
                                );
                            }
                        }
                        // 外框与网格线
                        push_clipped_rrect(
                            p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y, max_x, 1.0],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y + max_y - block.y, max_x, 1.0],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y, 1.0, max_y - block.y],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            p,
                            LAYER_BASE,
                            [
                                g.doc_x + max_x - 1.0,
                                origin_y + block.y,
                                1.0,
                                max_y - block.y,
                            ],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        // 列线 & 行线
                        if let Some(first_row) = cell_rects.get(0) {
                            for c in 0..*cols {
                                if let Some(cr) = cell_rects.get(c) {
                                    let x = g.doc_x + cr[0] + cr[2] - 1.0;
                                    push_clipped_rrect(
                                        p,
                                        LAYER_BASE,
                                        [x, origin_y + block.y, 1.0, max_y - block.y],
                                        doc_clip,
                                        0.0,
                                        rule_c,
                                    );
                                }
                            }
                            let _ = first_row;
                        }
                        for r_idx in 0..*rows {
                            if let Some(cr) = cell_rects.get(r_idx * *cols) {
                                if r_idx > 0 {
                                    let y = origin_y + cr[1];
                                    push_clipped_rrect(
                                        p,
                                        LAYER_BASE,
                                        [g.doc_x, y, max_x, 1.0],
                                        doc_clip,
                                        0.0,
                                        rule_c,
                                    );
                                }
                            }
                        }
                    }
                }
                doc::BlockDecor::None => {}
            }

            // 文本项：选区、查找高亮与文本
            for ti in block.texts.clone() {
                if let Some(t) = lay.texts.get(ti) {
                    if let Some(buf) = lay.buffers.get(t.buf) {
                        let base_x = g.doc_x + t.x;
                        let base_y = origin_y + t.y;
                        if rect_intersects(
                            [base_x, base_y, t.width.max(10.0), t.height.max(10.0)],
                            doc_clip,
                        ) {
                            // 语法高亮底色（diff 的新增 / 删除行），画在选区与文字之下
                            if !t.bgs.is_empty() {
                                for run in buf.layout_runs() {
                                    let line_start =
                                        t.line_starts.get(run.line_i).copied().unwrap_or(0);
                                    let gy = base_y + run.line_top;
                                    if gy + run.line_height < doc_clip[1]
                                        || gy > doc_clip[1] + doc_clip[3]
                                    {
                                        continue;
                                    }
                                    for gph in run.glyphs {
                                        let ds = line_start + gph.start;
                                        let de = line_start + gph.end;
                                        let Some((_, bg)) =
                                            t.bgs.iter().find(|(r, _)| ds < r.end && de > r.start)
                                        else {
                                            continue;
                                        };
                                        let rect = [
                                            base_x + gph.x,
                                            gy,
                                            gph.w.max(1.0),
                                            run.line_height.max(4.0),
                                        ];
                                        push_clipped_rrect(p, LAYER_BASE, rect, doc_clip, 0.0, *bg);
                                    }
                                }
                            }
                            // 选区/查找高亮
                            if !sel.is_empty() || !find_ranges.is_empty() {
                                for run in buf.layout_runs() {
                                    let line_start =
                                        t.line_starts.get(run.line_i).copied().unwrap_or(0);
                                    let gy = base_y + run.line_top;
                                    if gy + run.line_height < doc_clip[1]
                                        || gy > doc_clip[1] + doc_clip[3]
                                    {
                                        continue;
                                    }
                                    for gph in run.glyphs {
                                        let ds = line_start + gph.start;
                                        let de = line_start + gph.end;
                                        let Some((ss, se)) = map_disp_range_to_src(&t.map, ds, de)
                                        else {
                                            continue;
                                        };
                                        if se <= ss {
                                            continue;
                                        }
                                        let atom = t.map.iter().find(|m| {
                                            m.atom && m.disp_start <= ds && de <= m.disp_end
                                        });
                                        let mut highlights: Vec<(usize, usize, Rgba)> = Vec::new();
                                        if !sel.is_empty() {
                                            let a = ss.max(sel.start);
                                            let b = se.min(sel.end);
                                            if b > a {
                                                highlights.push((a, b, p.pal.sel));
                                            }
                                        }
                                        for (fi, fr) in find_ranges.iter().enumerate() {
                                            let a = ss.max(fr.start);
                                            let b = se.min(fr.end);
                                            if b > a {
                                                highlights.push((
                                                    a,
                                                    b,
                                                    if fi == cursor_idx {
                                                        p.pal.find_current
                                                    } else {
                                                        p.pal.find_hit
                                                    },
                                                ));
                                            }
                                        }
                                        for (a, b, c) in highlights {
                                            let (rx, rw) = if let Some(m) = atom {
                                                let f0 =
                                                    crate::doc::atom_src_fraction(&doc.text, m, a);
                                                let f1 =
                                                    crate::doc::atom_src_fraction(&doc.text, m, b);
                                                let lo = f0.min(f1);
                                                let hi = f0.max(f1);
                                                (gph.x + gph.w * lo, gph.w * (hi - lo))
                                            } else {
                                                (gph.x, gph.w.max(1.0))
                                            };
                                            if rw <= 0.0 {
                                                continue;
                                            }
                                            let rect = [
                                                base_x + rx,
                                                gy,
                                                rw.max(1.0),
                                                run.line_height.max(4.0),
                                            ];
                                            push_clipped_rrect(
                                                p, LAYER_BASE, rect, doc_clip, 2.0, c,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 文档文字（只绘制可见块；glyphon 内部也按 bounds 裁剪）
        for block in &lay.blocks {
            let screen_y = origin_y + block.y;
            if screen_y + block.height < g.body_top || screen_y > g.body_bottom {
                continue;
            }
            for ti in block.texts.clone() {
                if let Some(t) = lay.texts.get(ti) {
                    if let Some(buf) = lay.buffers.get(t.buf) {
                        let sx = g.doc_x + t.x;
                        let sy = origin_y + t.y;
                        if !rect_intersects([sx, sy, t.width.max(8.0), t.height.max(8.0)], doc_clip)
                        {
                            continue;
                        }
                        p.scene.text(
                            LAYER_BASE,
                            TextDraw {
                                buffer: Arc::clone(buf),
                                left: sx,
                                top: sy,
                                clip: Some(doc_clip),
                                color: gc(p.pal.fg),
                            },
                        );
                        push_text_decorations(p, buf, sx, sy, doc_clip, p.pal.fg);
                    }
                }
            }
        }

        // 光标
        if s.mode != Mode::Reading && s.focus_field == FocusField::Doc {
            if let Some(cr) = lay.caret_rect(&doc.text, doc.focus) {
                let rect = [g.doc_x + cr[0] - 1.0, origin_y + cr[1], cr[2], cr[3]];
                if let Some(clipped) = intersect_rect(rect, doc_clip) {
                    p.rrect(
                        LAYER_POPUP,
                        clipped[0],
                        clipped[1],
                        clipped[2],
                        clipped[3],
                        1.0,
                        p.pal.link,
                    );
                }
            }
        }
        // IME 预编辑串
        if s.mode != Mode::Reading && !s.preedit.is_empty() {
            if let Some(cr) = lay.caret_rect(&doc.text, doc.focus) {
                let x = g.doc_x + cr[0];
                let y = origin_y + cr[1];
                let size = s.prefs.font_size;
                let pw = p.measure(&s.preedit, size, Weight::NORMAL, Family::SansSerif);
                p.rrect(LAYER_POPUP, x - 1.0, y, pw + 4.0, cr[3], 2.0, p.pal.bg);
                p.text(
                    LAYER_POPUP,
                    &s.preedit,
                    x + 1.0,
                    y + 1.0,
                    size,
                    Weight::NORMAL,
                    p.pal.fg,
                    Some(doc_clip),
                );
                p.rect(LAYER_POPUP, x, y + cr[3] - 2.0, pw, 1.5, p.pal.link);
            }
        }

        // 滚动条：悬停 / 拖动时显示轨道底并加深滑块。
        if let Some(sb) = crate::state::view::scrollbar_geom(s) {
            hits.scroll_track = sb.track;
            hits.scroll_thumb = sb.thumb;
            let active = s.scrollbar_hover || s.scrollbar_drag.is_some();
            p.rrect(
                LAYER_POPUP,
                sb.thumb.x,
                sb.thumb.y,
                sb.thumb.w,
                sb.thumb.h,
                sb.thumb.w * 0.5,
                if active {
                    p.pal.scroll_thumb_hover
                } else {
                    p.pal.scroll_thumb
                },
            );
        }
    }
    show_empty
}
