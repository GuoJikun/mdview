use super::*;

pub(super) fn paint_overlays(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) {
    // 查找栏
    if s.find_open {
        paint_findbar(p, s, &g, hits);
    }

    // 菜单弹层
    if let Some(menu) = s.menu_open {
        paint_menu(p, s, menu, hits);
    }

    // 弹窗
    if let Some(kind) = s.dialog {
        paint_dialog(p, s, &g, kind, hits);
    }

    // 确认框
    if let Some(confirm) = &s.confirm {
        paint_confirm(
            p,
            confirm,
            &g,
            hits,
            crate::accessibility::current_confirm_focus(s),
        );
    }

    // Toast
    if !s.toast.is_empty() {
        let bounds = Rect::new(0.0, 0.0, g.w, g.h);
        let toast = Toast::new(&s.toast).min_top(TITLE_H);
        paint_toast(p, LAYER_POPUP, bounds, &toast);
    }

    // 工作区文件树右键菜单
    if let Some(ctx) = &s.ws_context {
        let items: &[(&str, &str)] = if ctx.dir {
            &[
                ("new-file", "新建文件"),
                ("new-folder", "新建文件夹"),
                ("rename", "重命名"),
                ("reveal", "在资源管理器中显示"),
                ("delete", "删除"),
            ]
        } else {
            &[
                ("open", "打开"),
                ("rename", "重命名"),
                ("reveal", "在资源管理器中显示"),
                ("delete", "删除"),
            ]
        };
        let item_h = 28.0;
        let w = 176.0;
        let h = items.len() as f32 * item_h + 8.0;
        let x = ctx.x.min(g.w - w - 8.0).max(8.0);
        let y = ctx.y.min(g.h - h - 8.0).max(TITLE_H);
        let panel = Rect::new(x, y, w, h);
        let entries: Vec<MenuEntry<'_>> = items
            .iter()
            .map(|(action, label)| {
                let entry = MenuEntry::item(label);
                if *action == "delete" {
                    entry.danger()
                } else {
                    entry
                }
            })
            .collect();
        let layout = MenuLayout::new(panel, &entries, MenuOptions::context_menu());
        paint_menu_panel(p, LAYER_POPUP, &layout, &entries, s.ws_context_hover, None);
        for (i, (action, _)) in items.iter().enumerate() {
            if let Some(r) = layout.row(i) {
                hits.ws_context_rows.push(((*action).to_owned(), r));
            }
        }
    }

    // 工作区按钮 / 搜索开关悬停提示
    if let Some((text, anchor)) = &s.hover_tip {
        let bounds = Rect::new(0.0, 0.0, g.w, g.h);
        let tip = Tooltip::new(text);
        paint_tooltip(p, LAYER_POPUP, *anchor, bounds, &tip);
    }
}
