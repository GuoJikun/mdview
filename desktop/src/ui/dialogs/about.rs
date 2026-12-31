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
    let mut body = Column::new(x + 16.0, y + 54.0, w - 32.0, 0.0);
    let header = body.place(44.0);

    // 图标块 + 应用名 / 版本：Row 水平排布，左侧 Div 容器，右侧 Column 垂直排字。
    let mut head = Row::new(header.x, header.y, header.h, 12.0);
    let icon = head.place(44.0);
    let tile = Div::new(12.0, p.pal.accent_soft, p.pal.accent_soft).border_width(0.0);
    paint_div(p, LAYER_MODAL, icon, &tile);
    let mark = "M↓";
    let mark_w = p.measure(mark, 16.0, Weight::BOLD, Family::SansSerif);
    let _ = p.text_center_y(
        LAYER_MODAL,
        mark,
        icon.x + (icon.w - mark_w) * 0.5,
        icon.y + icon.h * 0.5,
        16.0,
        Weight::BOLD,
        p.pal.accent,
        Family::SansSerif,
        None,
    );
    let brand_w = (x + w - 16.0) - (icon.x + icon.w + 12.0);
    let mut brand = Column::new(icon.x + icon.w + 12.0, icon.y + 4.0, brand_w.max(1.0), 0.0);
    let name_r = brand.place(22.0);
    let _ = p.text(
        LAYER_MODAL,
        APP_NAME,
        name_r.x,
        name_r.y,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    let version_r = brand.place(18.0);
    let _ = p.text(
        LAYER_MODAL,
        "版本 0.3.0",
        version_r.x,
        version_r.y,
        12.0,
        Weight::NORMAL,
        p.pal.text3,
        None,
    );

    body.skip(14.0);
    let desc1 = body.place(20.0);
    let _ = p.text(
        LAYER_MODAL,
        "一个用 Rust 写内核的 Markdown 编辑器：",
        desc1.x,
        desc1.y,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let desc2 = body.place(20.0);
    let _ = p.text(
        LAYER_MODAL,
        "文本、解析与排版都在 Rust 侧完成，窗口全部自绘。",
        desc2.x,
        desc2.y,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );

    let mut actions = Row::new(x + w - 76.0, y + h - 44.0, 28.0, 0.0);
    let ok = actions.place(60.0);
    hits.dialog.ok = ok;
    let focused = crate::accessibility::current_dialog_focus(s) == Some("ok");
    paint_button(
        p,
        LAYER_MODAL,
        ok,
        Button::primary("关闭", 6.0).focused(focused),
    );
}
