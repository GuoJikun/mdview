use super::*;

pub(crate) fn paint_menu(p: &mut Painter<'_>, s: &State, menu: MenuId, hits: &mut UiHits) {
    let items = menu_items(s, menu);
    let mx = menu_anchor_x(menu);
    let my = TITLE_H;
    let width = 252.0f32;
    let mut total_h = 8.0f32;
    for it in &items {
        total_h += if it.sep { 9.0 } else { 26.0 };
    }
    p.rrect(
        LAYER_POPUP,
        mx - 2.0,
        my + 6.0,
        width + 4.0,
        total_h,
        10.0,
        hexa(0x000000, 0.10),
    );
    p.border_rect(
        LAYER_POPUP,
        mx,
        my,
        width,
        total_h,
        6.0,
        1.0,
        p.pal.tile_border,
        p.pal.control,
    );
    hits.menu_popup = Rect::new(mx, my, width, total_h);
    let mut y = my + 4.0;
    for (idx, it) in items.iter().enumerate() {
        if it.sep {
            p.rect(
                LAYER_POPUP,
                mx + 22.0,
                y + 4.0,
                width - 30.0,
                1.0,
                p.pal.hairline,
            );
            y += 9.0;
            continue;
        }
        let is_sub_active = it.sub.is_some() && s.sub_open == Some(idx);
        if is_sub_active {
            p.rrect(
                LAYER_POPUP,
                mx + 4.0,
                y,
                width - 8.0,
                26.0,
                4.0,
                p.pal.accent,
            );
        }
        let fg = if is_sub_active {
            white()
        } else if it.danger {
            p.pal.danger
        } else {
            p.pal.text
        };
        if it.checked {
            p.text_center_y(
                LAYER_POPUP,
                "●",
                mx + 10.0,
                y + 13.0,
                9.0,
                Weight::NORMAL,
                if is_sub_active { white() } else { p.pal.text2 },
                Family::SansSerif,
                None,
            );
        }
        p.text_center_y(
            LAYER_POPUP,
            it.label,
            mx + 30.0,
            y + 13.0,
            14.0,
            Weight::NORMAL,
            fg,
            Family::SansSerif,
            None,
        );
        if let Some(_) = it.sub {
            p.text_center_y(
                LAYER_POPUP,
                "›",
                mx + width - 22.0,
                y + 13.0,
                15.0,
                Weight::NORMAL,
                if is_sub_active { white() } else { p.pal.text3 },
                Family::SansSerif,
                None,
            );
        } else if !it.acc.is_empty() {
            let aw = p.measure(it.acc, 12.0, Weight::NORMAL, Family::SansSerif);
            p.text_center_y(
                LAYER_POPUP,
                it.acc,
                mx + width - aw - 12.0,
                y + 13.0,
                12.0,
                Weight::NORMAL,
                if is_sub_active {
                    white().with_a(0.85)
                } else {
                    p.pal.text3
                },
                Family::SansSerif,
                None,
            );
        }
        hits.menu_rows.push(MenuRowHit {
            rect: Rect::new(mx + 4.0, y, width - 8.0, 26.0),
            action: it.action.to_string(),
            sub: it.sub,
            idx,
        });
        y += 26.0;
    }

    // 子菜单
    if let Some(idx) = s.sub_open {
        if let Some(it) = items.get(idx) {
            if let Some(kind) = it.sub {
                let sub_y = my
                    + 4.0
                    + items[..idx]
                        .iter()
                        .map(|x| if x.sep { 9.0 } else { 26.0 })
                        .sum::<f32>()
                    - 4.0;
                let sx = mx + 255.0;
                let sub_items: Vec<(String, String, bool, bool)> = match kind {
                    SubKind::Recent => {
                        if s.recent.is_empty() {
                            vec![("（暂无）".into(), String::new(), false, false)]
                        } else {
                            let mut v: Vec<(String, String, bool, bool)> = s
                                .recent
                                .iter()
                                .enumerate()
                                .map(|(i, path)| {
                                    let name = path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| path.display().to_string());
                                    (name, format!("recent:{i}"), false, false)
                                })
                                .collect();
                            v.push(("清除记录".into(), "recent-clear".into(), false, true));
                            v
                        }
                    }
                    SubKind::Theme => vec![
                        (
                            "跟随系统".into(),
                            "theme-system".into(),
                            s.theme == ThemeMode::System,
                            false,
                        ),
                        (
                            "亮色".into(),
                            "theme-light".into(),
                            s.theme == ThemeMode::Light,
                            false,
                        ),
                        (
                            "暗色".into(),
                            "theme-dark".into(),
                            s.theme == ThemeMode::Dark,
                            false,
                        ),
                    ],
                };
                let has_sep = kind == SubKind::Recent && !s.recent.is_empty();
                let sub_h = 8.0 + sub_items.len() as f32 * 26.0 + if has_sep { 9.0 } else { 0.0 };
                p.rrect(
                    LAYER_POPUP,
                    sx - 2.0,
                    sub_y + 6.0,
                    188.0,
                    sub_h,
                    10.0,
                    hexa(0x000000, 0.10),
                );
                p.border_rect(
                    LAYER_POPUP,
                    sx,
                    sub_y,
                    184.0,
                    sub_h,
                    6.0,
                    1.0,
                    p.pal.tile_border,
                    p.pal.control,
                );
                hits.submenu = Rect::new(sx, sub_y, 184.0, sub_h);
                let mut sy = sub_y + 4.0;
                for (i, (label, action, checked, sep_before)) in sub_items.into_iter().enumerate() {
                    if has_sep && kind == SubKind::Recent && i == sub_items_len_recent(s) - 1 {
                        p.rect(LAYER_POPUP, sx + 22.0, sy + 4.0, 154.0, 1.0, p.pal.hairline);
                        sy += 9.0;
                    }
                    let _ = sep_before;
                    if checked {
                        p.text_center_y(
                            LAYER_POPUP,
                            "●",
                            sx + 10.0,
                            sy + 13.0,
                            9.0,
                            Weight::NORMAL,
                            p.pal.text2,
                            Family::SansSerif,
                            None,
                        );
                    }
                    p.text_center_y(
                        LAYER_POPUP,
                        &label,
                        sx + 30.0,
                        sy + 13.0,
                        14.0,
                        Weight::NORMAL,
                        p.pal.text,
                        Family::SansSerif,
                        Some([sx, sy, 184.0, 26.0]),
                    );
                    if action.is_empty() {
                        // 不可点击的占位
                        hits.submenu_rows.push(MenuRowHit {
                            rect: Rect::new(sx + 4.0, sy, 176.0, 26.0),
                            action: String::new(),
                            sub: None,
                            idx: i,
                        });
                        sy += 26.0;
                        continue;
                    }
                    hits.submenu_rows.push(MenuRowHit {
                        rect: Rect::new(sx + 4.0, sy, 176.0, 26.0),
                        action: action.clone(),
                        sub: None,
                        idx: i,
                    });
                    sy += 26.0;
                }
            }
        }
    }
}

pub(crate) fn sub_items_len_recent(s: &State) -> usize {
    if s.recent.is_empty() {
        1
    } else {
        s.recent.len() + 1
    }
}
