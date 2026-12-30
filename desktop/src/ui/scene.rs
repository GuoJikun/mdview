use crate::ui::*;

pub(crate) fn paint_scene(s: &State, fs: &mut FontSystem) -> (Scene, UiHits) {
    let dark = s.effective_dark();
    let pal = Palette::new(dark);
    let g = s.geom();
    let mut hits = UiHits::default();
    let mut p = Painter::new(Scene::new(g.w, g.h, s.scale, pal.bg.to_array()), fs, pal);
    // 标题栏
    p.rect(LAYER_BASE, 0.0, 0.0, g.w, g.title_h, p.pal.chrome.clone());
    p.rect(LAYER_BASE, 0.0, g.title_h - 1.0, g.w, 1.0, p.pal.hairline);
    // Logo
    p.rrect(LAYER_BASE, 10.0, 7.0, 16.0, 16.0, 4.0, hex(0x4f7df7));
    p.text_center_y(
        LAYER_BASE,
        "M",
        13.5,
        15.0,
        10.0,
        Weight::BOLD,
        white(),
        Family::SansSerif,
        None,
    );
    for menu in MENU_ORDER {
        let ax = menu_anchor_x(menu);
        let r = Rect::new(ax, 2.0, 40.0, 26.0);
        if s.menu_open == Some(menu) {
            p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.accent_soft);
        }
        let color = if s.menu_open == Some(menu) {
            p.pal.accent
        } else {
            p.pal.text
        };
        p.text_center_y(
            LAYER_BASE,
            menu_label(menu),
            ax + 8.0,
            15.0,
            12.0,
            Weight::NORMAL,
            color,
            Family::SansSerif,
            None,
        );
        hits.menu_buttons.push((menu, r));
    }

    // 居中标题
    let title = s.window_title();
    let title_w = p.measure(&title, 14.0, Weight::SEMIBOLD, Family::SansSerif);
    let left_w = 36.0 + MENU_ORDER.len() as f32 * 42.0;
    let center_x = left_w + (g.w - left_w - 138.0 - title_w) * 0.5;
    p.text_center_y(
        LAYER_BASE,
        &title,
        center_x.max(left_w + 8.0),
        15.0,
        14.0,
        Weight::SEMIBOLD,
        p.pal.text,
        Family::SansSerif,
        Some([left_w, 0.0, (g.w - left_w - 138.0).max(40.0), TITLE_H]),
    );

    // 窗口按钮
    let ctl_y = 0.0;
    let ctl_x = g.w - 138.0;
    let min_r = Rect::new(ctl_x, ctl_y, 46.0, TITLE_H);
    let max_r = Rect::new(ctl_x + 46.0, ctl_y, 46.0, TITLE_H);
    let close_r = Rect::new(ctl_x + 92.0, ctl_y, 46.0, TITLE_H);
    p.rrect(LAYER_BASE, min_r.x + 16.0, 15.0, 13.0, 1.4, 0.7, p.pal.text);
    p.border_rect(
        LAYER_BASE,
        max_r.x + 16.0,
        8.5,
        13.0,
        13.0,
        0.0,
        1.2,
        p.pal.text,
        p.pal.chrome,
    );
    // close X：与最小化 / 最大化同尺寸的 13×13 线条图标，不再用字号偏大的文字字形
    let cx = close_r.x + 16.0 + 6.5;
    let cy = 15.0;
    let xcol = p.pal.text;
    let half = 6.5;
    p.line(
        LAYER_BASE,
        cx - half,
        cy - half,
        cx + half,
        cy + half,
        1.4,
        xcol,
    );
    p.line(
        LAYER_BASE,
        cx - half,
        cy + half,
        cx + half,
        cy - half,
        1.4,
        xcol,
    );
    hits.tb_min = min_r;
    hits.tb_max = max_r;
    hits.tb_close = close_r;

    // 标签栏
    if g.show_tabs {
        let y0 = g.title_h;
        p.rect(LAYER_BASE, 0.0, y0, g.w, g.tabs_h, p.pal.chrome);
        p.rect(
            LAYER_BASE,
            0.0,
            y0 + g.tabs_h - 1.0,
            g.w,
            1.0,
            p.pal.hairline,
        );
        let mut tx = 6.0f32;
        for (i, doc) in s.docs.iter().enumerate() {
            let active = i == s.active;
            let name = doc.name();
            let tw = p
                .measure(&name, 12.5, Weight::NORMAL, Family::SansSerif)
                .min(150.0);
            let w = (12.0 + tw + 6.0 + if doc.dirty() { 6.0 } else { 0.0 } + 8.0 + 18.0 + 4.0)
                .max(80.0)
                .min(200.0);
            let r = Rect::new(tx, y0, w, g.tabs_h);
            if active {
                p.rect(LAYER_BASE, tx, y0, w, g.tabs_h, p.pal.bg);
                p.rect(LAYER_BASE, tx, y0 + g.tabs_h - 2.0, w, 2.0, p.pal.accent);
            }
            p.rect(LAYER_BASE, tx + w - 1.0, y0, 1.0, g.tabs_h, p.pal.hairline);
            let fg = if active { p.pal.text } else { p.pal.text2 };
            p.text_center_y(
                LAYER_BASE,
                &name,
                tx + 12.0,
                y0 + g.tabs_h * 0.5,
                12.5,
                Weight::NORMAL,
                fg,
                Family::SansSerif,
                Some([tx, y0, (w - 40.0).max(10.0), g.tabs_h]),
            );
            let dx = tx + 12.0 + tw + 6.0;
            if doc.dirty() {
                p.rrect(LAYER_BASE, dx, y0 + 14.0, 6.0, 6.0, 3.0, p.pal.accent);
            }
            let close_r = Rect::new(tx + w - 24.0, y0 + 8.0, 18.0, 18.0);
            if active {
                p.text_center_y(
                    LAYER_BASE,
                    "×",
                    close_r.x + 5.0,
                    y0 + g.tabs_h * 0.5,
                    13.0,
                    Weight::NORMAL,
                    p.pal.text3,
                    Family::SansSerif,
                    None,
                );
            }
            hits.tabs.push((i, r, close_r));
            tx += w;
        }
        let new_r = Rect::new(tx + 4.0, y0 + 4.0, 26.0, 26.0);
        p.text_center_y(
            LAYER_BASE,
            "+",
            new_r.x + 8.0,
            y0 + g.tabs_h * 0.5,
            16.0,
            Weight::NORMAL,
            p.pal.text2,
            Family::SansSerif,
            None,
        );
        hits.tab_new = new_r;
    }

    // 侧栏
    let layout = s.layout.as_ref();
    let mut outline_start_y = g.body_top;
    if g.show_sidebar {
        let side_h = g.body_bottom - g.body_top;
        p.rect(
            LAYER_BASE,
            0.0,
            g.body_top,
            g.sidebar_w,
            side_h,
            p.pal.outline_bg,
        );
        p.rect(
            LAYER_BASE,
            g.sidebar_w - 1.0,
            g.body_top,
            1.0,
            side_h,
            p.pal.outline_border,
        );
        // 工作区文件侧栏：头部操作 + 搜索框 + 懒加载目录树 / 搜索结果
        if s.ws_root.is_some() {
            let (files_h, _) = s.ws_layout(&g);
            let top = g.body_top;
            let root = s.ws_root.as_ref().unwrap();
            let clip_side = [0.0, top, OUTLINE_W, files_h];
            p.text(
                LAYER_BASE,
                &root.name,
                10.0,
                top + 8.0,
                13.0,
                Weight::SEMIBOLD,
                p.pal.muted,
                Some([8.0, top, 126.0, 26.0]),
            );
            let head_actions = [
                ("new-file", "＋"),
                ("new-folder", "夹"),
                ("refresh", "刷"),
                ("reveal-root", "显"),
                ("close", "×"),
            ];
            let mut bx = g.sidebar_w - 4.0 - head_actions.len() as f32 * 18.0;
            for (action, label) in head_actions {
                let r = Rect::new(bx, top + 4.0, 18.0, 20.0);
                p.text_center_y(
                    LAYER_BASE,
                    label,
                    bx + 3.0,
                    top + 14.0,
                    12.0,
                    Weight::NORMAL,
                    p.pal.text2,
                    Family::SansSerif,
                    Some(clip_side),
                );
                hits.ws_head_buttons.push((action.to_string(), r));
                bx += 18.0;
            }
            // 搜索框 + Aa
            let search_r = Rect::new(8.0, top + 31.0, g.sidebar_w - 8.0 - 28.0 - 4.0, 24.0);
            p.border_rect(
                LAYER_BASE,
                search_r.x,
                search_r.y,
                search_r.w,
                search_r.h,
                5.0,
                1.0,
                if s.focus_field == FocusField::WorkspaceSearch {
                    p.pal.accent
                } else {
                    p.pal.border
                },
                p.pal.control,
            );
            let query_shown = if s.ws_search.is_empty() {
                "搜索工作区"
            } else {
                s.ws_search.as_str()
            };
            p.text(
                LAYER_BASE,
                query_shown,
                search_r.x + 7.0,
                search_r.y + 5.0,
                12.0,
                Weight::NORMAL,
                if s.ws_search.is_empty() {
                    p.pal.faint
                } else {
                    p.pal.text
                },
                Some([search_r.x + 4.0, search_r.y, search_r.w - 8.0, search_r.h]),
            );
            hits.ws_search = search_r;
            let case_r = Rect::new(g.sidebar_w - 28.0, top + 31.0, 22.0, 24.0);
            p.border_rect(
                LAYER_BASE,
                case_r.x,
                case_r.y,
                case_r.w,
                case_r.h,
                5.0,
                1.0,
                if s.ws_search_case {
                    p.pal.accent
                } else {
                    p.pal.hairline
                },
                if s.ws_search_case {
                    p.pal.accent_soft
                } else {
                    p.pal.control
                },
            );
            p.text_center_y(
                LAYER_BASE,
                "Aa",
                case_r.x + 3.0,
                case_r.y + 12.0,
                11.0,
                Weight::NORMAL,
                if s.ws_search_case {
                    p.pal.accent
                } else {
                    p.pal.text2
                },
                Family::Monospace,
                None,
            );
            hits.ws_search_case = case_r;

            let rows_y = top + 62.0;
            let mut rows_h = (files_h - 64.0).max(20.0);
            let mut y = rows_y;
            if let Some(inline) = &s.ws_inline {
                let input_r = Rect::new(8.0, y + 1.0, OUTLINE_W - 16.0, 24.0);
                p.border_rect(
                    LAYER_BASE,
                    input_r.x,
                    input_r.y,
                    input_r.w,
                    input_r.h,
                    4.0,
                    1.0,
                    p.pal.accent,
                    p.pal.control,
                );
                let placeholder = match inline.kind {
                    WsInlineKind::Rename => "重命名",
                    WsInlineKind::NewFolder => "文件夹名…",
                    WsInlineKind::NewFile => "文件名…",
                };
                let (shown, color) = if inline.value.is_empty() {
                    (placeholder, p.pal.faint)
                } else {
                    (inline.value.as_str(), p.pal.text)
                };
                p.text(
                    LAYER_BASE,
                    shown,
                    input_r.x + 6.0,
                    input_r.y + 5.0,
                    12.0,
                    Weight::NORMAL,
                    color,
                    Some([input_r.x + 3.0, input_r.y, input_r.w - 6.0, input_r.h]),
                );
                // 输入光标
                let tw = p.measure(&inline.value, 12.0, Weight::NORMAL, Family::SansSerif);
                let cx = (input_r.x + 6.0 + tw).min(input_r.x + input_r.w - 4.0);
                p.rect(LAYER_BASE, cx, input_r.y + 5.0, 1.2, 14.0, p.pal.accent);
                hits.ws_inline_input = input_r;
                y += 26.0;
                rows_h = (rows_h - 26.0).max(12.0);
            }
            let clip_rows = [0.0, y, OUTLINE_W, rows_h];
            let visible = ((rows_h / 26.0).floor() as usize).max(1);
            let query = s.ws_search.trim().to_string();
            if !query.is_empty() {
                if s.ws_search_hits.is_empty() {
                    p.text(
                        LAYER_BASE,
                        "没有匹配",
                        12.0,
                        y + 6.0,
                        12.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
                let start = s
                    .ws_scroll
                    .min(s.ws_search_hits.len().saturating_sub(visible));
                let mut ry = y;
                for (idx, hit) in s
                    .ws_search_hits
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(visible)
                {
                    let r = Rect::new(4.0, ry, OUTLINE_W - 8.0, 25.0);
                    let active = s
                        .doc()
                        .path
                        .as_deref()
                        .is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&hit.path));
                    if active {
                        p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.outline_active_bg);
                    }
                    let loc = format!("{}:{}", hit.name, hit.line);
                    let lw = p
                        .measure(&loc, 11.0, Weight::MEDIUM, Family::SansSerif)
                        .min(110.0);
                    p.text(
                        LAYER_BASE,
                        &loc,
                        8.0,
                        ry + 5.0,
                        11.0,
                        Weight::MEDIUM,
                        p.pal.text2,
                        Some([6.0, ry, 116.0, 25.0]),
                    );
                    p.text(
                        LAYER_BASE,
                        &hit.preview,
                        8.0 + lw + 6.0,
                        ry + 5.0,
                        11.5,
                        Weight::NORMAL,
                        p.pal.muted,
                        Some([4.0 + lw, ry, OUTLINE_W - 8.0, 25.0]),
                    );
                    hits.ws_hits.push((idx, r));
                    ry += 26.0;
                }
                if s.ws_search_truncated {
                    p.text(
                        LAYER_BASE,
                        "结果过多，已截断",
                        10.0,
                        ry + 6.0,
                        11.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
            } else {
                let rows = s.ws_rows();
                if rows.is_empty() {
                    p.text(
                        LAYER_BASE,
                        "（空目录）",
                        12.0,
                        y + 6.0,
                        12.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
                let start = s.ws_scroll.min(rows.len().saturating_sub(visible));
                let mut ry = y;
                let mut shown_count = 0usize;
                for row in rows.iter().skip(start) {
                    if shown_count >= visible {
                        break;
                    }
                    let r = Rect::new(4.0, ry, OUTLINE_W - 8.0, 25.0);
                    let active = !row.dir
                        && s.doc()
                            .path
                            .as_deref()
                            .is_some_and(|p| workspace::same_path(&p.to_string_lossy(), &row.path));
                    if active {
                        p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.outline_active_bg);
                    }
                    let indent = 8.0 + row.depth.min(6) as f32 * 12.0;
                    if row.dir {
                        p.text(
                            LAYER_BASE,
                            if row.expanded { "▾" } else { "▸" },
                            indent,
                            ry + 4.0,
                            12.0,
                            Weight::NORMAL,
                            p.pal.faint,
                            Some(clip_rows),
                        );
                    }
                    let actions: &[(&str, &str)] = if row.dir {
                        &[
                            ("new-file", "新"),
                            ("new-folder", "夹"),
                            ("rename", "改"),
                            ("reveal", "显"),
                            ("delete", "删"),
                        ]
                    } else {
                        &[("rename", "改"), ("reveal", "显"), ("delete", "删")]
                    };
                    let action_w = 15.0;
                    let actions_x = OUTLINE_W - 4.0 - actions.len() as f32 * action_w;
                    let name_x = indent + 13.0;
                    let name_clip_w = (actions_x - name_x - 2.0).max(20.0);
                    p.text(
                        LAYER_BASE,
                        &row.name,
                        name_x,
                        ry + 4.0,
                        13.0,
                        if row.dir {
                            Weight::MEDIUM
                        } else {
                            Weight::NORMAL
                        },
                        if active {
                            p.pal.outline_active_fg
                        } else if row.dir {
                            p.pal.text2
                        } else {
                            p.pal.muted
                        },
                        Some([name_x - 2.0, ry, name_clip_w, 25.0]),
                    );
                    let mut ax = actions_x;
                    for (action, label) in actions {
                        let ar = Rect::new(ax, ry + 4.0, action_w, 18.0);
                        p.text_center_y(
                            LAYER_BASE,
                            label,
                            ax + 1.0,
                            ry + 13.0,
                            10.5,
                            Weight::NORMAL,
                            p.pal.faint,
                            Family::SansSerif,
                            Some(clip_rows),
                        );
                        hits.ws_row_actions.push((
                            action.to_string(),
                            row.path.clone(),
                            row.dir,
                            ar,
                        ));
                        ax += action_w;
                    }
                    hits.ws_rows.push((row.clone(), r));
                    ry += 26.0;
                    shown_count += 1;
                }
                if s.ws_truncated {
                    p.text(
                        LAYER_BASE,
                        "目录项过多，已截断",
                        10.0,
                        ry + 4.0,
                        11.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
            }
            p.rect(
                LAYER_BASE,
                0.0,
                g.body_top + files_h,
                g.sidebar_w,
                1.0,
                p.pal.hairline,
            );
            outline_start_y = g.body_top + files_h + 1.0;
        }
        let outline = layout.map(|l| l.outline.as_slice()).unwrap_or(&[]);
        p.text(
            LAYER_BASE,
            "大纲",
            20.0,
            outline_start_y + 20.0,
            13.0,
            Weight::SEMIBOLD,
            p.pal.muted,
            None,
        );
        if outline.is_empty() {
            p.text(
                LAYER_BASE,
                "（无标题）",
                20.0,
                outline_start_y + 44.0,
                13.0,
                Weight::NORMAL,
                p.pal.faint,
                None,
            );
        }
        let avail = (g.body_bottom - 20.0 - (outline_start_y + 46.0)).max(0.0);
        let visible_rows = (avail / 28.0).floor() as usize;
        let outline_start = if visible_rows > 0 && s.outline_active >= visible_rows {
            (s.outline_active + 1 - visible_rows).min(outline.len().saturating_sub(1))
        } else {
            0
        };
        let mut oy = outline_start_y + 46.0;
        for (i, h) in outline.iter().enumerate().skip(outline_start) {
            if oy > g.body_bottom - 20.0 {
                break;
            }
            let active = i == s.outline_active;
            let r = Rect::new(12.0, oy, OUTLINE_W - 24.0, 27.0);
            if active {
                p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.outline_active_bg);
            }
            let indent = match h.level {
                1 => 8.0,
                2 => 18.0,
                3 => 30.0,
                4 => 42.0,
                _ => 54.0,
            };
            p.text(
                LAYER_BASE,
                &h.title,
                12.0 + indent,
                oy + 4.0,
                13.0,
                if h.level == 1 {
                    Weight::SEMIBOLD
                } else {
                    Weight::NORMAL
                },
                if active {
                    p.pal.outline_active_fg
                } else {
                    p.pal.muted
                },
                Some([12.0, oy, OUTLINE_W - 24.0, 27.0]),
            );
            hits.outline.push((i, r, h.y));
            oy += 28.0;
        }
    }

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
                        &mut p,
                        LAYER_BASE,
                        [sx, sy, block.width, block.height],
                        doc_clip,
                        6.0,
                        code_c,
                    );
                    push_clipped_rrect(
                        &mut p,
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
                        &mut p,
                        LAYER_BASE,
                        [sx, sy, 3.0, block.height],
                        doc_clip,
                        0.0,
                        quote_c,
                    );
                }
                doc::BlockDecor::Hr => {
                    push_clipped_rrect(
                        &mut p,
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
                                    &mut p,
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
                            &mut p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y, max_x, 1.0],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            &mut p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y + max_y - block.y, max_x, 1.0],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            &mut p,
                            LAYER_BASE,
                            [g.doc_x, origin_y + block.y, 1.0, max_y - block.y],
                            doc_clip,
                            0.0,
                            rule_c,
                        );
                        push_clipped_rrect(
                            &mut p,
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
                                        &mut p,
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
                                        &mut p,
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
                                        push_clipped_rrect(
                                            &mut p, LAYER_BASE, rect, doc_clip, 0.0, *bg,
                                        );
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
                                        let mut color: Option<Rgba> = None;
                                        if !sel.is_empty() && ss < sel.end && se > sel.start {
                                            color = Some(p.pal.sel);
                                        }
                                        for (fi, fr) in find_ranges.iter().enumerate() {
                                            if ss < fr.end && se > fr.start {
                                                color = Some(if fi == cursor_idx {
                                                    p.pal.find_current
                                                } else {
                                                    p.pal.find_hit
                                                });
                                                break;
                                            }
                                        }
                                        if let Some(c) = color {
                                            let rect = [
                                                base_x + gph.x,
                                                gy,
                                                gph.w.max(1.0),
                                                run.line_height.max(4.0),
                                            ];
                                            push_clipped_rrect(
                                                &mut p, LAYER_BASE, rect, doc_clip, 2.0, c,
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
                                buffer: buf.clone(),
                                left: sx,
                                top: sy,
                                clip: Some(doc_clip),
                                color: gc(p.pal.fg),
                            },
                        );
                    }
                }
            }
        }

        // 光标
        if s.mode != Mode::Reading && s.focus_field == FocusField::Doc {
            if let Some(cr) = lay.caret_rect(doc.focus) {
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
            if let Some(cr) = lay.caret_rect(doc.focus) {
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

        // 滚动条
        let view_h = (g.body_bottom - g.body_top).max(1.0);
        if lay.total_height > view_h {
            let max_scroll = (lay.total_height - view_h).max(1.0);
            let thumb_h = (view_h * view_h / lay.total_height).clamp(28.0, view_h);
            let t = (doc.scroll_y / max_scroll).clamp(0.0, 1.0);
            let ty = g.body_top + t * (view_h - thumb_h);
            p.rrect(
                LAYER_BASE,
                g.w - 9.0,
                ty,
                6.0,
                thumb_h,
                3.0,
                p.pal.faint.with_a(0.35),
            );
        }
    }

    if show_empty {
        paint_empty_state(&mut p, &g, &mut hits);
    }

    // 状态栏
    if s.mode == Mode::Wysiwyg {
        let y = g.h - BAR_H;
        p.rect(LAYER_BASE, 0.0, y, g.w, BAR_H, p.pal.bar_bg);
        p.rect(LAYER_BASE, 0.0, y, g.w, 1.0, p.pal.border);
        let block_total = doc.app.parsed.blocks.len();
        let cur_stop = doc
            .app
            .layout
            .stop_at_byte(doc.focus, markdown::Gravity::Upstream)
            .unwrap_or(0);
        let cur_block = doc
            .app
            .layout
            .locate(cur_stop)
            .map(|(id, _)| id.0 + 1)
            .unwrap_or(1)
            .min(block_total.max(1));
        let stats = if block_total == 0 {
            "-".to_string()
        } else {
            format!("{cur_block}/{block_total}")
        };
        let mono = Family::Monospace;
        let mut x = 18.0f32;
        let label_c = p.pal.muted;
        let val_c = p.pal.fg;
        let items: [(&str, String); 4] = [
            ("块", stats),
            ("字数", doc.app.word_count().to_string()),
            ("停靠点", doc.app.layout.stops().to_string()),
            ("列", column_at(&doc.text, doc.focus).to_string()),
        ];
        for (label, val) in items {
            let w1 = p.text_center_y(
                LAYER_BASE,
                label,
                x,
                y + BAR_H * 0.5,
                12.0,
                Weight::NORMAL,
                label_c,
                mono,
                None,
            );
            x += w1 + 4.0;
            let w2 = p.text_center_y(
                LAYER_BASE,
                &val,
                x,
                y + BAR_H * 0.5,
                12.0,
                Weight::SEMIBOLD,
                val_c,
                mono,
                None,
            );
            x += w2 + 18.0;
        }
        // r 修订号
        let w1 = p.text_center_y(
            LAYER_BASE,
            "r",
            x,
            y + BAR_H * 0.5,
            12.0,
            Weight::NORMAL,
            label_c,
            mono,
            None,
        );
        x += w1;
        p.text_center_y(
            LAYER_BASE,
            &doc.revision.to_string(),
            x,
            y + BAR_H * 0.5,
            12.0,
            Weight::SEMIBOLD,
            val_c,
            mono,
            None,
        );
        if doc.encoding != TextEncoding::Utf8 {
            let label = doc.encoding.label();
            let cw = p.measure(label, 12.0, Weight::SEMIBOLD, Family::SansSerif);
            p.rrect(
                LAYER_BASE,
                x + 18.0,
                y + 6.0,
                cw + 12.0,
                17.0,
                4.0,
                p.pal.outline_active_bg,
            );
            p.text_center_y(
                LAYER_BASE,
                label,
                x + 24.0,
                y + BAR_H * 0.5,
                12.0,
                Weight::SEMIBOLD,
                p.pal.outline_active_fg,
                Family::SansSerif,
                None,
            );
        }
        // 表格工具条：光标在表格里时出现在状态栏
        if edit::table_ctx(&doc.text, doc.focus).is_some() {
            let labels: [(&str, &str); 6] = [
                ("行+", "tbl-row-add"),
                ("行−", "tbl-row-del"),
                ("列+", "tbl-col-add"),
                ("列−", "tbl-col-del"),
                ("↑", "tbl-sort-asc"),
                ("↓", "tbl-sort-desc"),
            ];
            let mut bx = (x + 46.0).max(g.w * 0.42).min((g.w - 320.0).max(20.0));
            for (label, action) in labels {
                let bw = p.measure(label, 12.0, Weight::NORMAL, Family::SansSerif) + 16.0;
                let r = Rect::new(bx, y + 4.0, bw, 21.0);
                p.border_rect(
                    LAYER_BASE,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    4.0,
                    1.0,
                    p.pal.border,
                    p.pal.control,
                );
                p.text_center_y(
                    LAYER_BASE,
                    label,
                    bx + 8.0,
                    y + BAR_H * 0.5,
                    12.0,
                    Weight::NORMAL,
                    p.pal.text,
                    Family::SansSerif,
                    None,
                );
                hits.table_buttons.push((action.to_string(), r));
                bx += bw + 5.0;
            }
        }
        let hint = "← → 移动 · Shift 扩选 · Enter 分段 · Tab 跨格 · Ctrl+S 保存";
        let hw = p.measure(hint, 12.0, Weight::NORMAL, mono);
        p.text_center_y(
            LAYER_BASE,
            hint,
            (g.w - hw - 18.0).max(x + 20.0),
            y + BAR_H * 0.5,
            12.0,
            Weight::NORMAL,
            p.pal.faint,
            mono,
            None,
        );
    }

    // 拖入文件时的落点提示
    if s.drag_hover {
        let r = Rect::new(
            g.sidebar_w + 16.0,
            g.body_top + 16.0,
            (g.w - g.sidebar_w - 32.0).max(40.0),
            (g.body_bottom - g.body_top - 32.0).max(40.0),
        );
        p.border_rect(
            LAYER_POPUP,
            r.x,
            r.y,
            r.w,
            r.h,
            10.0,
            2.0,
            p.pal.accent,
            p.pal.accent.with_a(0.06),
        );
        let label = "松开以打开文件或文件夹";
        let lw = p.measure(label, 14.0, Weight::MEDIUM, Family::SansSerif);
        p.rrect(
            LAYER_POPUP,
            (g.w - lw) * 0.5 - 16.0,
            g.body_top + 28.0,
            lw + 32.0,
            32.0,
            8.0,
            p.pal.toast_bg,
        );
        p.text_center_y(
            LAYER_POPUP,
            label,
            (g.w - lw) * 0.5,
            g.body_top + 44.0,
            14.0,
            Weight::MEDIUM,
            p.pal.toast_fg,
            Family::SansSerif,
            None,
        );
    }

    // 查找栏
    if s.find_open {
        paint_findbar(&mut p, s, &g, &mut hits);
    }

    // 菜单弹层
    if let Some(menu) = s.menu_open {
        paint_menu(&mut p, s, menu, &mut hits);
    }

    // 弹窗
    if let Some(kind) = s.dialog {
        paint_dialog(&mut p, s, &g, kind, &mut hits);
    }

    // 确认框
    if let Some(confirm) = &s.confirm {
        paint_confirm(&mut p, confirm, &g, &mut hits);
    }

    // Toast
    if !s.toast.is_empty() {
        let tw = p.measure(&s.toast, 13.0, Weight::NORMAL, Family::SansSerif);
        let w = (tw + 28.0).max(80.0).min(g.w - 32.0);
        let x = (g.w - w) * 0.5;
        let y = (g.h - 64.0 - 30.0).max(TITLE_H);
        p.rrect(LAYER_POPUP, x, y, w, 30.0, 6.0, p.pal.toast_bg);
        p.text_center_y(
            LAYER_POPUP,
            &s.toast,
            x + 14.0,
            y + 15.0,
            13.0,
            Weight::NORMAL,
            p.pal.toast_fg,
            Family::SansSerif,
            Some([x, y, w, 30.0]),
        );
    }

    (p.scene, hits)
}

pub(crate) fn push_clipped_rrect(
    p: &mut Painter<'_>,
    layer: usize,
    rect: [f32; 4],
    clip: [f32; 4],
    radius: f32,
    color: Rgba,
) {
    if let Some(c) = intersect_rect(rect, clip) {
        let r = if (c[0] - rect[0]).abs() < 0.01
            && (c[1] - rect[1]).abs() < 0.01
            && (c[2] - rect[2]).abs() < 0.01
            && (c[3] - rect[3]).abs() < 0.01
        {
            radius
        } else {
            0.0
        };
        p.rrect(layer, c[0], c[1], c[2], c[3], r, color);
    }
}

pub(crate) fn intersect_rect(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    if x1 > x0 && y1 > y0 {
        Some([x0, y0, x1 - x0, y1 - y0])
    } else {
        None
    }
}

pub(crate) fn rect_intersects(a: [f32; 4], b: [f32; 4]) -> bool {
    intersect_rect(a, b).is_some()
}
