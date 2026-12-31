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
}
