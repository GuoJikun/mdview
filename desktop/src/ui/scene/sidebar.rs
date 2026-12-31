use super::*;

pub(super) fn paint_sidebar(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) {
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
            let mut actions = Row::new(
                g.sidebar_w - 4.0 - head_actions.len() as f32 * 18.0,
                top + 4.0,
                20.0,
                0.0,
            );
            for (action, label) in head_actions {
                let r = actions.place(18.0);
                let _ = p.text_center_y(
                    LAYER_BASE,
                    label,
                    r.x + 3.0,
                    r.y + r.h * 0.5,
                    12.0,
                    Weight::NORMAL,
                    p.pal.text2,
                    Family::SansSerif,
                    Some(clip_side),
                );
                hits.ws_head_buttons.push((action.to_string(), r));
            }
            // 搜索框 + Aa + 按文件名过滤
            let case_r = Rect::new(g.sidebar_w - 28.0, top + 31.0, 22.0, 24.0);
            let filter_r = Rect::new(case_r.x - 25.0, top + 31.0, 22.0, 24.0);
            let search_r = Rect::new(8.0, top + 31.0, (filter_r.x - 4.0 - 8.0).max(40.0), 24.0);
            let search_field = Input::new(
                &s.ws_search,
                if s.ws_filter_tree {
                    "过滤文件名"
                } else {
                    "搜索工作区"
                },
                s.focus_field == FocusField::WorkspaceSearch,
                &p.pal,
            );
            paint_input(p, LAYER_BASE, search_r, search_field);
            hits.ws_search = search_r;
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
            p.border_rect(
                LAYER_BASE,
                filter_r.x,
                filter_r.y,
                filter_r.w,
                filter_r.h,
                5.0,
                1.0,
                if s.ws_filter_tree {
                    p.pal.accent
                } else {
                    p.pal.hairline
                },
                if s.ws_filter_tree {
                    p.pal.accent_soft
                } else {
                    p.pal.control
                },
            );
            let _ = p.text_center_y(
                LAYER_BASE,
                "名",
                filter_r.x + 4.0,
                filter_r.y + 12.0,
                11.0,
                Weight::NORMAL,
                if s.ws_filter_tree {
                    p.pal.accent
                } else {
                    p.pal.text2
                },
                Family::SansSerif,
                None,
            );
            hits.ws_search_filter = filter_r;

            let rows_y = top + 62.0;
            let mut rows_h = (files_h - 64.0).max(20.0);
            let mut y = rows_y;
            if let Some(inline) = &s.ws_inline {
                let input_r = Rect::new(8.0, y + 1.0, OUTLINE_W - 16.0, 24.0);
                let placeholder = match inline.kind {
                    WsInlineKind::Rename => "重命名",
                    WsInlineKind::NewFolder => "文件夹名…",
                    WsInlineKind::NewFile => "文件名…",
                };
                let field = Input::new(&inline.value, placeholder, true, &p.pal)
                    .radius(4.0)
                    .border(p.pal.accent)
                    .pad_x(6.0)
                    .clip_horizontal(3.0, 3.0)
                    .caret(Some(CaretStyle::new(p.pal.accent, 1.2, 14.0)));
                paint_input(p, LAYER_BASE, input_r, field);
                hits.ws_inline_input = input_r;
                y += 26.0;
                rows_h = (rows_h - 26.0).max(12.0);
            }
            let clip_rows = [0.0, y, OUTLINE_W, rows_h];
            let visible = ((rows_h / 26.0).floor() as usize).max(1);
            let query = s.ws_search.trim().to_string();
            if !query.is_empty() && !s.ws_filter_tree {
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
                let rows = s.ws_rows_cached();
                let name_query = query.to_lowercase();
                let filtered: Vec<&workspace::Row> = if s.ws_filter_tree && !query.is_empty() {
                    rows.iter()
                        .filter(|row| {
                            if s.ws_search_case {
                                row.name.contains(&query)
                            } else {
                                row.name.to_lowercase().contains(&name_query)
                            }
                        })
                        .collect()
                } else {
                    rows.iter().collect()
                };
                if filtered.is_empty() {
                    p.text(
                        LAYER_BASE,
                        if s.ws_filter_tree && !query.is_empty() {
                            "没有匹配"
                        } else {
                            "（空目录）"
                        },
                        12.0,
                        y + 6.0,
                        12.0,
                        Weight::NORMAL,
                        p.pal.faint,
                        Some(clip_rows),
                    );
                }
                let start = s.ws_scroll.min(filtered.len().saturating_sub(visible));
                let mut ry = y;
                let mut shown_count = 0usize;
                for &row in filtered.iter().skip(start) {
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
                    let mut ax = Row::new(actions_x, ry + 4.0, 18.0, 0.0);
                    for (action, label) in actions {
                        let ar = ax.place(action_w);
                        let _ = p.text_center_y(
                            LAYER_BASE,
                            label,
                            ar.x + 1.0,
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
                    }
                    hits.ws_rows.push((row.clone(), r));
                    ry += 26.0;
                    shown_count += 1;
                }
                if s.ws_truncated && !(s.ws_filter_tree && !query.is_empty()) {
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
}
