use super::*;

pub(crate) fn paint_empty_state(p: &mut Painter<'_>, g: &Geom, hits: &mut UiHits) {
    let card_w = 420.0f32;
    let card_h = 246.0f32;
    let x = g.sidebar_w + (g.w - g.sidebar_w - card_w) * 0.5;
    let y = g.body_top + (g.body_bottom - g.body_top - card_h) * 0.5;
    let card = Rect::new(x, y, card_w, card_h);
    let div = Div::new(12.0, p.pal.border, p.pal.control).shadow(
        -10.0,
        10.0,
        20.0,
        6.0,
        18.0,
        hexa(0x000000, 0.06),
    );
    paint_div(p, LAYER_BASE, card, &div);
    let _ = p.text(
        LAYER_BASE,
        APP_NAME,
        x + 28.0,
        y + 24.0,
        20.0,
        Weight::BOLD,
        p.pal.text,
        None,
    );
    let _ = p.text(
        LAYER_BASE,
        "Rust 内核的 Markdown 编辑器。写点什么，或者打开已有的稿子。",
        x + 28.0,
        y + 54.0,
        13.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let btn_x = x + 28.0;
    let btn_w = card_w - 56.0;
    let mut by = y + 84.0;
    let actions: [(&str, &str, bool); 3] = [
        ("新建文档", "Ctrl+N", true),
        ("打开文件…", "Ctrl+O", false),
        ("打开文件夹…", "Ctrl+Shift+O", false),
    ];
    for (label, acc, primary) in actions {
        let r = Rect::new(btn_x, by, btn_w, 32.0);
        let button = if primary {
            Button::primary(label, 7.0)
        } else {
            Button::secondary(label, 7.0).border(p.pal.border)
        }
        .font_size(13.0)
        .weight(Weight::NORMAL)
        .align(ButtonAlign::Left)
        .pad_x(12.0)
        .clip(Some([r.x, r.y, r.w, r.h]));
        paint_button(p, LAYER_BASE, r, button);
        let kw = p.measure(acc, 11.0, Weight::NORMAL, Family::Monospace) + 12.0;
        paint_chip(p, LAYER_BASE, r.x + r.w - kw - 8.0, r.y + 6.5, acc, primary);
        match label {
            "新建文档" => hits.empty_new = r,
            "打开文件…" => hits.empty_open = r,
            _ => hits.empty_folder = r,
        }
        by += 38.0;
    }
    let _ = p.text(
        LAYER_BASE,
        "把文件拖进窗口也行。全部快捷键见",
        x + 28.0,
        y + 206.0,
        12.0,
        Weight::NORMAL,
        p.pal.faint,
        None,
    );
    let tw = p.measure(
        "把文件拖进窗口也行。全部快捷键见",
        12.0,
        Weight::NORMAL,
        Family::SansSerif,
    );
    paint_chip(
        p,
        LAYER_BASE,
        x + 28.0 + tw + 6.0,
        y + 205.0,
        "Ctrl+/",
        false,
    );
}
