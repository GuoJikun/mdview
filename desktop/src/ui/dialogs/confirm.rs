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
    let w = card.w;
    hits.dialog.card = card;
    paint_card(p, card);

    let mut body = Column::new(card.x + 18.0, card.y + 16.0, card.w - 36.0, 0.0);
    let title_r = body.place(22.0);
    let _ = p.text(
        LAYER_MODAL,
        &c.title,
        title_r.x,
        title_r.y,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    body.skip(18.0);
    let msg_r = body.place(60.0);
    let _ = p.text(
        LAYER_MODAL,
        &c.message,
        msg_r.x,
        msg_r.y,
        13.0,
        Weight::NORMAL,
        p.pal.text2,
        Some([card.x + 18.0, card.y + 46.0, w - 36.0, 70.0]),
    );

    let (primary, secondary, cancel) = c.buttons();
    let btn_w = |p: &mut Painter<'_>, label: &str, weight: Weight| {
        (p.measure(label, 12.0, weight, Family::SansSerif) + 28.0).max(64.0)
    };
    let pw = btn_w(p, primary, Weight::MEDIUM);
    let sw = secondary.map(|s| btn_w(p, s, Weight::NORMAL));
    let cw = cancel.then(|| btn_w(p, "取消", Weight::NORMAL));
    let total_w = pw
        + sw.unwrap_or(0.0)
        + cw.unwrap_or(0.0)
        + 10.0 * ((secondary.is_some() as usize + cancel as usize) as f32);
    let mut actions = Row::new(card.x + w - 16.0 - total_w, layout.actions_y(), 28.0, 10.0);
    let cancel_r = cw.map(|cw| actions.place(cw));
    let secondary_r = sw.map(|sw| actions.place(sw));
    let primary_r = actions.place(pw);

    paint_button(
        p,
        LAYER_MODAL,
        primary_r,
        Button::primary(primary, 6.0)
            .weight(Weight::MEDIUM)
            .focused(focused == Some("confirm-primary")),
    );
    hits.confirm_buttons
        .push(("confirm-primary".into(), primary_r));
    if let (Some(sec), Some(sr)) = (secondary, secondary_r) {
        paint_button(
            p,
            LAYER_MODAL,
            sr,
            Button::secondary(sec, 6.0).focused(focused == Some("confirm-secondary")),
        );
        hits.confirm_buttons.push(("confirm-secondary".into(), sr));
    }
    if let Some(cr) = cancel_r {
        paint_button(
            p,
            LAYER_MODAL,
            cr,
            Button::secondary("取消", 6.0).focused(focused == Some("confirm-cancel")),
        );
        hits.confirm_buttons.push(("confirm-cancel".into(), cr));
    }
}
