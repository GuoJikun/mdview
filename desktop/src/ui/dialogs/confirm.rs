use super::*;

pub(crate) fn paint_confirm(p: &mut Painter<'_>, c: &ConfirmState, g: &Geom, hits: &mut UiHits) {
    p.rect(LAYER_MODAL, 0.0, 0.0, g.w, g.h, hexa(0x000000, 0.32));
    let w = 460.0;
    let h = 184.0;
    let x = (g.w - w) * 0.5;
    let y = (g.h - h) * 0.5;
    p.rrect(
        LAYER_MODAL,
        x - 6.0,
        y + 10.0,
        w + 12.0,
        h,
        14.0,
        hexa(0x000000, 0.08),
    );
    p.border_rect(
        LAYER_MODAL,
        x,
        y,
        w,
        h,
        10.0,
        1.0,
        p.pal.tile_border,
        p.pal.control,
    );
    p.text(
        LAYER_MODAL,
        &c.title,
        x + 18.0,
        y + 16.0,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    p.text(
        LAYER_MODAL,
        &c.message,
        x + 18.0,
        y + 56.0,
        13.0,
        Weight::NORMAL,
        p.pal.text2,
        Some([x + 18.0, y + 46.0, w - 36.0, 70.0]),
    );
    let (primary, secondary, cancel) = c.buttons();
    let by = y + h - 44.0;
    let mut rx = x + w - 16.0;
    let pw = (p.measure(primary, 12.0, Weight::MEDIUM, Family::SansSerif) + 28.0).max(64.0);
    rx -= pw;
    let pr = Rect::new(rx, by, pw, 28.0);
    p.rrect(LAYER_MODAL, rx, by, pw, 28.0, 6.0, p.pal.accent);
    p.text_center_y(
        LAYER_MODAL,
        primary,
        rx + 14.0,
        by + 14.0,
        12.0,
        Weight::MEDIUM,
        white(),
        Family::SansSerif,
        None,
    );
    hits.confirm_buttons.push(("confirm-primary".into(), pr));
    if let Some(sec) = secondary {
        let sw = (p.measure(sec, 12.0, Weight::NORMAL, Family::SansSerif) + 28.0).max(64.0);
        rx -= 10.0 + sw;
        let sr = Rect::new(rx, by, sw, 28.0);
        p.border_rect(
            LAYER_MODAL,
            rx,
            by,
            sw,
            28.0,
            6.0,
            1.0,
            p.pal.hairline,
            p.pal.control,
        );
        p.text_center_y(
            LAYER_MODAL,
            sec,
            rx + 14.0,
            by + 14.0,
            12.0,
            Weight::NORMAL,
            p.pal.text,
            Family::SansSerif,
            None,
        );
        hits.confirm_buttons.push(("confirm-secondary".into(), sr));
    }
    if cancel {
        let cw = (p.measure("取消", 12.0, Weight::NORMAL, Family::SansSerif) + 28.0).max(64.0);
        rx -= 10.0 + cw;
        let cr = Rect::new(rx, by, cw, 28.0);
        p.border_rect(
            LAYER_MODAL,
            rx,
            by,
            cw,
            28.0,
            6.0,
            1.0,
            p.pal.hairline,
            p.pal.control,
        );
        p.text_center_y(
            LAYER_MODAL,
            "取消",
            rx + 14.0,
            by + 14.0,
            12.0,
            Weight::NORMAL,
            p.pal.text,
            Family::SansSerif,
            None,
        );
        hits.confirm_buttons.push(("confirm-cancel".into(), cr));
    }
}
