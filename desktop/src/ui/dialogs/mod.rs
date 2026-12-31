use super::*;

mod about;
mod confirm;
mod settings;
mod shortcuts;

pub(crate) use confirm::paint_confirm;

/// 弹窗卡片：复用公共 `Div` 组件的圆角面板 + 边框 + 柔化投影。
/// 投影向四周均匀扩散并逐层渐淡，只用来表示悬浮层级。
pub(super) fn paint_card(p: &mut Painter<'_>, card: Rect) {
    let div =
        Div::new(10.0, p.pal.tile_border, p.pal.control).soft_shadow(6.0, hexa(0x000000, 0.14));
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
    let title_r = Rect::new(x + 16.0, y + 16.0, w - 32.0, 22.0);
    let _ = paint_text(
        p,
        LAYER_MODAL,
        title_r,
        &Text::new(title, 15.0, Weight::SEMIBOLD, p.pal.text),
    );
    match kind {
        DialogKind::Settings => settings::paint_contents(p, s, x, y, w, h, hits),
        DialogKind::Shortcuts => shortcuts::paint_contents(p, s, x, y, w, h, hits),
        DialogKind::About => about::paint_contents(p, s, x, y, w, h, hits),
    }
    if kind == DialogKind::Settings
        && let Some(open) = s.open_select.as_ref()
        && let Some((_, anchor)) = hits
            .dialog_buttons
            .iter()
            .find(|(name, _)| name == open.binding.id())
    {
        let viewport = Rect::new(
            8.0,
            g.body_top,
            (g.w - 16.0).max(1.0),
            (g.body_bottom - g.body_top).max(1.0),
        );
        settings::paint_open_select(p, s, *anchor, viewport, hits);
    }
}
