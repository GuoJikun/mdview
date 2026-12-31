use super::*;

mod about;
mod confirm;
mod settings;
mod shortcuts;

pub(crate) use confirm::paint_confirm;

pub(crate) fn paint_dialog(
    p: &mut Painter<'_>,
    s: &State,
    g: &Geom,
    kind: DialogKind,
    hits: &mut UiHits,
) {
    p.rect(LAYER_MODAL, 0.0, 0.0, g.w, g.h, hexa(0x000000, 0.32));
    let (w, h, title) = match kind {
        DialogKind::Settings => (440.0, 404.0, "偏好设置"),
        DialogKind::Shortcuts => (720.0, 500.0, "键盘快捷键"),
        DialogKind::About => (420.0, 230.0, "关于 mdview"),
    };
    let x = (g.w - w) * 0.5;
    let y = (g.h - h) * 0.5;
    hits.dialog.card = Rect::new(x, y, w, h);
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
        title,
        x + 16.0,
        y + 16.0,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    match kind {
        DialogKind::Settings => settings::paint_contents(p, s, x, y, w, h, hits),
        DialogKind::Shortcuts => shortcuts::paint_contents(p, x, y, w, h, hits),
        DialogKind::About => about::paint_contents(p, x, y, w, h, hits),
    }
}
