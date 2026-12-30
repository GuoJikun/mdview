use super::*;

pub(crate) fn paint_empty_state(p: &mut Painter<'_>, g: &Geom, hits: &mut UiHits) {
    let card_w = 420.0f32;
    let card_h = 246.0f32;
    let x = g.sidebar_w + (g.w - g.sidebar_w - card_w) * 0.5;
    let y = g.body_top + (g.body_bottom - g.body_top - card_h) * 0.5;
    // 阴影近似
    p.rrect(
        LAYER_BASE,
        x - 10.0,
        y + 10.0,
        card_w + 20.0,
        card_h + 6.0,
        18.0,
        hexa(0x000000, 0.06),
    );
    p.border_rect(
        LAYER_BASE,
        x,
        y,
        card_w,
        card_h,
        12.0,
        1.0,
        p.pal.border,
        p.pal.control,
    );
    p.text(
        LAYER_BASE,
        APP_NAME,
        x + 28.0,
        y + 24.0,
        20.0,
        Weight::BOLD,
        p.pal.text,
        None,
    );
    p.text(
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
        if primary {
            p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 7.0, p.pal.accent);
        } else {
            p.border_rect(
                LAYER_BASE,
                r.x,
                r.y,
                r.w,
                r.h,
                7.0,
                1.0,
                p.pal.border,
                p.pal.control,
            );
        }
        p.text_center_y(
            LAYER_BASE,
            label,
            r.x + 12.0,
            r.y + 16.0,
            13.0,
            Weight::NORMAL,
            if primary { white() } else { p.pal.text },
            Family::SansSerif,
            Some([r.x, r.y, r.w, r.h]),
        );
        let kw = p.measure(acc, 11.0, Weight::NORMAL, Family::Monospace) + 12.0;
        p.chip(LAYER_BASE, r.x + r.w - kw - 8.0, r.y + 6.5, acc, primary);
        match label {
            "新建文档" => hits.empty_new = r,
            "打开文件…" => hits.empty_open = r,
            _ => hits.empty_folder = r,
        }
        by += 38.0;
    }
    p.text(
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
    p.chip(LAYER_BASE, x + 28.0 + tw + 6.0, y + 205.0, "Ctrl+/", false);
}
