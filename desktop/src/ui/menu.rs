use super::*;

pub(crate) fn paint_menu(p: &mut Painter<'_>, s: &State, menu: MenuId, hits: &mut UiHits) {
    let items = menu_items(s, menu);
    let mx = menu_anchor_x(menu);
    let my = TITLE_H;
    let width = 252.0f32;
    let entries: Vec<MenuEntry<'_>> = items
        .iter()
        .map(|it| {
            if it.sep {
                MenuEntry::separator()
            } else {
                let entry = MenuEntry::item(it.label)
                    .shortcut(it.acc)
                    .checked(it.checked);
                let entry = if it.danger { entry.danger() } else { entry };
                if it.sub.is_some() {
                    entry.submenu()
                } else {
                    entry
                }
            }
        })
        .collect();
    let options = MenuOptions::main_menu();
    let layout = menu_layout(mx, my, width, &entries, options);
    let popup = layout.panel;
    hits.menu_popup = popup;
    paint_menu_panel(p, LAYER_POPUP, &layout, &entries, s.menu_focus, s.sub_open);
    for (idx, it) in items.iter().enumerate() {
        if it.sep {
            continue;
        }
        if let Some(row) = layout.row(idx) {
            hits.menu_rows.push(MenuRowHit {
                rect: row,
                action: it.action.to_string(),
                sub: it.sub,
                idx,
            });
        }
    }

    // 子菜单
    if let Some(idx) = s.sub_open
        && let Some(it) = items.get(idx)
        && let Some(kind) = it.sub
    {
        let sub_y = layout
            .row(idx)
            .map(|row| row.y - layout.options.padding)
            .unwrap_or(my + 4.0);
        let sx = mx + 255.0;
        let sub_items = submenu_items(s, kind);
        let mut entries: Vec<MenuEntry<'_>> = Vec::new();
        let mut entry_indices: Vec<usize> = Vec::with_capacity(sub_items.len());
        for (i, item) in sub_items.iter().enumerate() {
            if item.sep_before && kind == SubKind::Recent && i == sub_items_len_recent(s) - 1 {
                entries.push(MenuEntry::separator());
            }
            entry_indices.push(entries.len());
            entries.push(MenuEntry::item(&item.label).checked(item.checked));
        }
        let sub_options = MenuOptions::main_menu();
        let sub_h = menu_height(&entries, &sub_options);
        let submenu = Rect::new(sx, sub_y, 184.0, sub_h);
        let sub_layout = MenuLayout::new(submenu, &entries, sub_options);
        hits.submenu = submenu;
        let highlighted = s
            .sub_focus
            .filter(|i| {
                sub_items
                    .get(*i)
                    .is_some_and(|item| !item.action.is_empty())
            })
            .and_then(|i| entry_indices.get(i).copied());
        paint_menu_panel(p, LAYER_POPUP, &sub_layout, &entries, highlighted, None);
        for (i, item) in sub_items.iter().enumerate() {
            let entry_idx = entry_indices[i];
            let rect = sub_layout
                .row(entry_idx)
                .unwrap_or_else(|| Rect::new(sx + 4.0, sub_y + 4.0 + i as f32 * 26.0, 176.0, 26.0));
            hits.submenu_rows.push(MenuRowHit {
                rect,
                action: item.action.clone(),
                sub: None,
                idx: i,
            });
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
