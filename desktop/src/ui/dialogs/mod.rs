use super::*;

mod about;
mod confirm;
mod settings;
mod shortcuts;

pub(crate) use confirm::paint_confirm;

/// 弹窗卡片：复用公共 `Div` 组件的圆角面板 + 边框 + 轻量投影。
/// 投影只往下/两侧露出几像素，表示悬浮层级即可，不做大范围弥散阴影。
pub(super) fn paint_card(p: &mut Painter<'_>, card: Rect) {
    let div = Div::new(10.0, p.pal.tile_border, p.pal.control).shadow(
        0.0,
        3.0,
        4.0,
        0.0,
        12.0,
        hexa(0x000000, 0.16),
    );
    paint_div(p, LAYER_MODAL, card, &div);
}

pub(crate) fn paint_dialog(
    p: &mut Painter<'_>,
    s: &State,
    g: &Geom,
    kind: DialogKind,
    hits: &mut UiHits,
) {
    paint_backdrop(p, LAYER_MODAL, g.w, g.h);
    let (w, h, title) = match kind {
        DialogKind::Settings => (440.0, 404.0, "偏好设置"),
        DialogKind::Shortcuts => (720.0, 500.0, "键盘快捷键"),
        DialogKind::About => (420.0, 230.0, "关于 mdview"),
    };
    let layout = Dialog::centered(g.w, g.h, w, h);
    let (x, y) = (layout.card.x, layout.card.y);
    hits.dialog.card = layout.card;
    paint_card(p, layout.card);
    let _ = p.text(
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
        DialogKind::Shortcuts => shortcuts::paint_contents(p, s, x, y, w, h, hits),
        DialogKind::About => about::paint_contents(p, s, x, y, w, h, hits),
    }
}
