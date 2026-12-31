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
        let tw = p.measure(&s.toast, 13.0, Weight::NORMAL, Family::SansSerif);
        let w = (tw + 28.0).max(80.0).min(g.w - 32.0);
        let x = (g.w - w) * 0.5;
        let y = (g.h - 64.0 - 30.0).max(TITLE_H);
        let toast = Rect::new(x, y, w, 30.0);
        let div = Div::new(6.0, p.pal.toast_bg, p.pal.toast_bg).border_width(0.0);
        paint_div(p, LAYER_POPUP, toast, &div);
        let _ = p.text_center_y(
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
        let div = Div::new(6.0, p.pal.tile_border, p.pal.control).shadow(
            -2.0,
            6.0,
            4.0,
            0.0,
            10.0,
            hexa(0x000000, 0.10),
        );
        paint_div(p, LAYER_POPUP, panel, &div);
        let mut ry = y + 4.0;
        for (action, label) in items {
            let r = Rect::new(x + 4.0, ry, w - 8.0, item_h);
            let _ = p.text_center_y(
                LAYER_POPUP,
                label,
                x + 14.0,
                ry + item_h * 0.5,
                13.0,
                Weight::NORMAL,
                if *action == "delete" {
                    p.pal.danger
                } else {
                    p.pal.text
                },
                Family::SansSerif,
                None,
            );
            hits.ws_context_rows.push(((*action).to_owned(), r));
            ry += item_h;
        }
    }

    // 工作区按钮 / 搜索开关悬停提示
    if let Some((text, anchor)) = &s.hover_tip {
        let tw = p.measure(text, 11.5, Weight::NORMAL, Family::SansSerif);
        let w = tw + 16.0;
        let h = 24.0;
        let x = anchor.x.min(g.w - w - 6.0).max(4.0);
        let y = if anchor.y + anchor.h + 6.0 + h <= g.h {
            anchor.y + anchor.h + 6.0
        } else {
            (anchor.y - h - 6.0).max(4.0)
        };
        let panel = Rect::new(x, y, w, h);
        let div = Div::new(5.0, p.pal.tile_border, p.pal.toast_bg).shadow(
            -2.0,
            4.0,
            4.0,
            0.0,
            8.0,
            hexa(0x000000, 0.10),
        );
        paint_div(p, LAYER_POPUP, panel, &div);
        let _ = p.text_center_y(
            LAYER_POPUP,
            text,
            x + 8.0,
            y + h * 0.5,
            11.5,
            Weight::NORMAL,
            p.pal.toast_fg,
            Family::SansSerif,
            None,
        );
    }
}
