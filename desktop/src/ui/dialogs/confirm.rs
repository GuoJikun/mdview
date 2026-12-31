use super::*;

pub(crate) fn paint_confirm(
    p: &mut Painter<'_>,
    c: &ConfirmState,
    g: &Geom,
    hits: &mut UiHits,
    focused: Option<&str>,
) {
    paint_backdrop(p, LAYER_MODAL, g.w, g.h);
    let layout = Dialog::centered(g.w, g.h, 460.0, 184.0);
    let card = layout.card;
    let (x, y, w) = (card.x, card.y, card.w);
    hits.dialog.card = card;
    let div = Div::new(10.0, p.pal.tile_border, p.pal.control).shadow(
        -6.0,
        10.0,
        12.0,
        0.0,
        14.0,
        hexa(0x000000, 0.08),
    );
    paint_div(p, LAYER_MODAL, card, &div);
    let _ = p.text(
        LAYER_MODAL,
        &c.title,
        x + 18.0,
        y + 16.0,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    let _ = p.text(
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
    let by = layout.actions_y();
    let mut rx = x + w - 16.0;
    let pw = (p.measure(primary, 12.0, Weight::MEDIUM, Family::SansSerif) + 28.0).max(64.0);
    rx -= pw;
    let pr = Rect::new(rx, by, pw, 28.0);
    paint_button(
        p,
        LAYER_MODAL,
        pr,
        Button::primary(primary, 6.0)
            .weight(Weight::MEDIUM)
            .focused(focused == Some("confirm-primary")),
    );
    hits.confirm_buttons.push(("confirm-primary".into(), pr));
    if let Some(sec) = secondary {
        let sw = (p.measure(sec, 12.0, Weight::NORMAL, Family::SansSerif) + 28.0).max(64.0);
        rx -= 10.0 + sw;
        let sr = Rect::new(rx, by, sw, 28.0);
        paint_button(
            p,
            LAYER_MODAL,
            sr,
            Button::secondary(sec, 6.0).focused(focused == Some("confirm-secondary")),
        );
        hits.confirm_buttons.push(("confirm-secondary".into(), sr));
    }
    if cancel {
        let label = "取消";
        let cw = (p.measure(label, 12.0, Weight::NORMAL, Family::SansSerif) + 28.0).max(64.0);
        rx -= 10.0 + cw;
        let cr = Rect::new(rx, by, cw, 28.0);
        paint_button(
            p,
            LAYER_MODAL,
            cr,
            Button::secondary(label, 6.0).focused(focused == Some("confirm-cancel")),
        );
        hits.confirm_buttons.push(("confirm-cancel".into(), cr));
    }
}
