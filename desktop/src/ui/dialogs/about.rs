use super::*;

pub(super) fn paint_contents(
    p: &mut Painter<'_>,
    s: &State,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    hits: &mut UiHits,
) {
    let _ = p.rrect(
        LAYER_MODAL,
        x + 16.0,
        y + 54.0,
        44.0,
        44.0,
        12.0,
        p.pal.accent_soft,
    );
    let _ = p.text_center_y(
        LAYER_MODAL,
        "M↓",
        x + 25.0,
        y + 76.0,
        16.0,
        Weight::BOLD,
        p.pal.accent,
        Family::SansSerif,
        None,
    );
    let _ = p.text(
        LAYER_MODAL,
        APP_NAME,
        x + 72.0,
        y + 58.0,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    let _ = p.text(
        LAYER_MODAL,
        "版本 0.3.0",
        x + 72.0,
        y + 80.0,
        12.0,
        Weight::NORMAL,
        p.pal.text3,
        None,
    );
    let _ = p.text(
        LAYER_MODAL,
        "一个用 Rust 写内核的 Markdown 编辑器：",
        x + 16.0,
        y + 112.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let _ = p.text(
        LAYER_MODAL,
        "文本、解析与排版都在 Rust 侧完成，窗口全部自绘。",
        x + 16.0,
        y + 132.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let ok = Rect::new(x + w - 76.0, y + h - 44.0, 60.0, 28.0);
    hits.dialog.ok = ok;
    let focused = crate::accessibility::current_dialog_focus(s) == Some("ok");
    paint_button(
        p,
        LAYER_MODAL,
        ok,
        Button::primary("关闭", 6.0).focused(focused),
    );
}
