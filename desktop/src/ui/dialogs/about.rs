use super::*;

pub(super) fn paint_contents(
    p: &mut Painter<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    hits: &mut UiHits,
) {
    p.rrect(
        LAYER_MODAL,
        x + 16.0,
        y + 54.0,
        44.0,
        44.0,
        12.0,
        p.pal.accent_soft,
    );
    p.text_center_y(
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
    p.text(
        LAYER_MODAL,
        APP_NAME,
        x + 72.0,
        y + 58.0,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    p.text(
        LAYER_MODAL,
        "版本 0.3.0",
        x + 72.0,
        y + 80.0,
        12.0,
        Weight::NORMAL,
        p.pal.text3,
        None,
    );
    p.text(
        LAYER_MODAL,
        "一个用 Rust 写内核的 Markdown 编辑器：",
        x + 16.0,
        y + 112.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    p.text(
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
    p.rrect(LAYER_MODAL, ok.x, ok.y, ok.w, ok.h, 6.0, p.pal.accent);
    p.text_center_y(
        LAYER_MODAL,
        "关闭",
        ok.x + 16.0,
        ok.y + 14.0,
        12.0,
        Weight::MEDIUM,
        white(),
        Family::SansSerif,
        None,
    );
}
