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
    let mut ry = y + 58.0;
    p.text(
        LAYER_MODAL,
        "正文字体",
        x + 16.0,
        ry + 4.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    p.border_rect(
        LAYER_MODAL,
        x + 102.0,
        ry,
        w - 118.0,
        26.0,
        5.0,
        1.0,
        p.pal.border,
        p.pal.control,
    );
    let font_label = match s.prefs.font {
        FontKind::Sans => "系统无衬线",
        FontKind::Serif => "衬线（宋体类）",
        FontKind::Mono => "等宽",
    };
    p.text(
        LAYER_MODAL,
        font_label,
        x + 110.0,
        ry + 5.0,
        12.0,
        Weight::NORMAL,
        p.pal.text,
        None,
    );
    ry += 44.0;
    p.text(
        LAYER_MODAL,
        "字号",
        x + 16.0,
        ry + 4.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let minus = Rect::new(x + 102.0, ry, 26.0, 26.0);
    let plus = Rect::new(x + w - 42.0, ry, 26.0, 26.0);
    p.border_rect(
        LAYER_MODAL,
        minus.x,
        minus.y,
        26.0,
        26.0,
        5.0,
        1.0,
        p.pal.hairline,
        p.pal.control,
    );
    p.text_center_y(
        LAYER_MODAL,
        "−",
        minus.x + 8.0,
        minus.y + 13.0,
        13.0,
        Weight::NORMAL,
        p.pal.text,
        Family::SansSerif,
        None,
    );
    p.border_rect(
        LAYER_MODAL,
        plus.x,
        plus.y,
        26.0,
        26.0,
        5.0,
        1.0,
        p.pal.hairline,
        p.pal.control,
    );
    p.text_center_y(
        LAYER_MODAL,
        "+",
        plus.x + 8.0,
        plus.y + 12.0,
        14.0,
        Weight::NORMAL,
        p.pal.text,
        Family::SansSerif,
        None,
    );
    p.rect(
        LAYER_MODAL,
        x + 138.0,
        ry + 11.0,
        w - 190.0,
        4.0,
        p.pal.border,
    );
    p.text(
        LAYER_MODAL,
        &format!("{:.0} px", s.prefs.font_size),
        x + w - 150.0,
        ry + 5.0,
        12.0,
        Weight::NORMAL,
        p.pal.text3,
        None,
    );
    hits.dialog_buttons.push((
        "font".into(),
        Rect::new(x + 102.0, ry - 44.0, w - 118.0, 26.0),
    ));
    hits.dialog_buttons.push(("size-dec".into(), minus));
    hits.dialog_buttons.push(("size-inc".into(), plus));
    ry += 44.0;
    p.text(
        LAYER_MODAL,
        "正文宽度",
        x + 16.0,
        ry + 4.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let minus2 = Rect::new(x + 102.0, ry, 26.0, 26.0);
    let plus2 = Rect::new(x + w - 42.0, ry, 26.0, 26.0);
    p.border_rect(
        LAYER_MODAL,
        minus2.x,
        minus2.y,
        26.0,
        26.0,
        5.0,
        1.0,
        p.pal.hairline,
        p.pal.control,
    );
    p.text_center_y(
        LAYER_MODAL,
        "−",
        minus2.x + 8.0,
        minus2.y + 13.0,
        13.0,
        Weight::NORMAL,
        p.pal.text,
        Family::SansSerif,
        None,
    );
    p.border_rect(
        LAYER_MODAL,
        plus2.x,
        plus2.y,
        26.0,
        26.0,
        5.0,
        1.0,
        p.pal.hairline,
        p.pal.control,
    );
    p.text_center_y(
        LAYER_MODAL,
        "+",
        plus2.x + 8.0,
        plus2.y + 12.0,
        14.0,
        Weight::NORMAL,
        p.pal.text,
        Family::SansSerif,
        None,
    );
    p.rect(
        LAYER_MODAL,
        x + 138.0,
        ry + 11.0,
        (w - 190.0) * ((s.prefs.width - 520.0) / 580.0).clamp(0.0, 1.0),
        4.0,
        p.pal.accent,
    );
    p.rect(
        LAYER_MODAL,
        x + 138.0,
        ry + 11.0,
        w - 190.0,
        4.0,
        p.pal.border.with_a(0.0),
    );
    p.text(
        LAYER_MODAL,
        &format!("{:.0} px", s.prefs.width),
        x + w - 150.0,
        ry + 5.0,
        12.0,
        Weight::NORMAL,
        p.pal.text3,
        None,
    );
    hits.dialog_buttons.push(("width-dec".into(), minus2));
    hits.dialog_buttons.push(("width-inc".into(), plus2));
    ry += 46.0;
    p.text(
        LAYER_MODAL,
        "自动保存",
        x + 16.0,
        ry + 4.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let cb = Rect::new(x + 102.0, ry, 20.0, 20.0);
    p.border_rect(
        LAYER_MODAL,
        cb.x,
        cb.y,
        20.0,
        20.0,
        4.0,
        1.0,
        p.pal.border,
        if s.prefs.autosave {
            p.pal.accent
        } else {
            p.pal.control
        },
    );
    if s.prefs.autosave {
        p.text_center_y(
            LAYER_MODAL,
            "✓",
            cb.x + 5.0,
            cb.y + 10.0,
            12.0,
            Weight::BOLD,
            white(),
            Family::SansSerif,
            None,
        );
    }
    p.text(
        LAYER_MODAL,
        "每 5 秒静默写回原文件；未命名文档走崩溃备份",
        x + 132.0,
        ry + 4.0,
        11.5,
        Weight::NORMAL,
        p.pal.text3,
        None,
    );
    hits.dialog_buttons.push((
        "autosave".into(),
        Rect::new(x + 102.0, ry - 4.0, w - 118.0, 28.0),
    ));
    ry += 36.0;
    p.text(
        LAYER_MODAL,
        "Tab 宽度",
        x + 16.0,
        ry + 4.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    let tab_minus = Rect::new(x + 102.0, ry, 26.0, 26.0);
    let tab_plus = Rect::new(x + w - 42.0, ry, 26.0, 26.0);
    p.border_rect(
        LAYER_MODAL,
        tab_minus.x,
        tab_minus.y,
        26.0,
        26.0,
        5.0,
        1.0,
        p.pal.hairline,
        p.pal.control,
    );
    p.text_center_y(
        LAYER_MODAL,
        "−",
        tab_minus.x + 8.0,
        tab_minus.y + 13.0,
        13.0,
        Weight::NORMAL,
        p.pal.text,
        Family::SansSerif,
        None,
    );
    p.border_rect(
        LAYER_MODAL,
        tab_plus.x,
        tab_plus.y,
        26.0,
        26.0,
        5.0,
        1.0,
        p.pal.hairline,
        p.pal.control,
    );
    p.text_center_y(
        LAYER_MODAL,
        "+",
        tab_plus.x + 8.0,
        tab_plus.y + 12.0,
        14.0,
        Weight::NORMAL,
        p.pal.text,
        Family::SansSerif,
        None,
    );
    p.text(
        LAYER_MODAL,
        &format!("{} 空格", s.prefs.tab_width),
        x + 140.0,
        ry + 5.0,
        12.0,
        Weight::NORMAL,
        p.pal.text,
        None,
    );
    hits.dialog_buttons.push(("tab-dec".into(), tab_minus));
    hits.dialog_buttons.push(("tab-inc".into(), tab_plus));
    ry += 40.0;
    p.text(
        LAYER_MODAL,
        "启动视图",
        x + 16.0,
        ry + 4.0,
        12.0,
        Weight::NORMAL,
        p.pal.text2,
        None,
    );
    p.border_rect(
        LAYER_MODAL,
        x + 102.0,
        ry,
        w - 118.0,
        26.0,
        5.0,
        1.0,
        p.pal.border,
        p.pal.control,
    );
    p.text(
        LAYER_MODAL,
        mode_label(s.prefs.startup_view),
        x + 110.0,
        ry + 5.0,
        12.0,
        Weight::NORMAL,
        p.pal.text,
        None,
    );
    hits.dialog_buttons.push((
        "startup-view".into(),
        Rect::new(x + 102.0, ry, w - 118.0, 26.0),
    ));
    ry += 38.0;
    p.text(
        LAYER_MODAL,
        "偏好存在本机，重启后保留。",
        x + 16.0,
        ry,
        11.5,
        Weight::NORMAL,
        p.pal.text3,
        None,
    );
    let ok = Rect::new(x + w - 80.0, y + h - 44.0, 64.0, 28.0);
    let reset = Rect::new(x + w - 152.0, y + h - 44.0, 64.0, 28.0);
    hits.dialog.ok = ok;
    hits.dialog.reset = reset;
    p.rrect(LAYER_MODAL, ok.x, ok.y, ok.w, ok.h, 6.0, p.pal.accent);
    p.text_center_y(
        LAYER_MODAL,
        "完成",
        ok.x + 16.0,
        ok.y + 14.0,
        12.0,
        Weight::MEDIUM,
        white(),
        Family::SansSerif,
        None,
    );
    p.border_rect(
        LAYER_MODAL,
        reset.x,
        reset.y,
        reset.w,
        reset.h,
        6.0,
        1.0,
        p.pal.hairline,
        p.pal.control,
    );
    p.text_center_y(
        LAYER_MODAL,
        "恢复默认",
        reset.x + 6.0,
        reset.y + 14.0,
        12.0,
        Weight::NORMAL,
        p.pal.text,
        Family::SansSerif,
        None,
    );
}
