use super::*;

pub(crate) fn paint_confirm(p: &mut Painter<'_>, c: &ConfirmState, g: &Geom, hits: &mut UiHits) {
    p.rect(LAYER_MODAL, 0.0, 0.0, g.w, g.h, hexa(0x000000, 0.32));
    let w = 460.0;
    let h = 184.0;
    let x = (g.w - w) * 0.5;
    let y = (g.h - h) * 0.5;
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
        &c.title,
        x + 18.0,
        y + 16.0,
        15.0,
        Weight::SEMIBOLD,
        p.pal.text,
        None,
    );
    p.text(
        LAYER_MODAL,
        &c.message,
        x + 18.0,
        y + 56.0,
        13.0,
        Weight::NORMAL,
        p.pal.text2,
        Some([x + 18.0, y + 46.0, w - 36.0, 70.0]),
    );
    let (primary, secondary, cancel) = c.buttons();
    let by = y + h - 44.0;
    let mut rx = x + w - 16.0;
    let pw = (p.measure(primary, 12.0, Weight::MEDIUM, Family::SansSerif) + 28.0).max(64.0);
    rx -= pw;
    let pr = Rect::new(rx, by, pw, 28.0);
    p.rrect(LAYER_MODAL, rx, by, pw, 28.0, 6.0, p.pal.accent);
    p.text_center_y(
        LAYER_MODAL,
        primary,
        rx + 14.0,
        by + 14.0,
        12.0,
        Weight::MEDIUM,
        white(),
        Family::SansSerif,
        None,
    );
    hits.confirm_buttons.push(("confirm-primary".into(), pr));
    if let Some(sec) = secondary {
        let sw = (p.measure(sec, 12.0, Weight::NORMAL, Family::SansSerif) + 28.0).max(64.0);
        rx -= 10.0 + sw;
        let sr = Rect::new(rx, by, sw, 28.0);
        p.border_rect(
            LAYER_MODAL,
            rx,
            by,
            sw,
            28.0,
            6.0,
            1.0,
            p.pal.hairline,
            p.pal.control,
        );
        p.text_center_y(
            LAYER_MODAL,
            sec,
            rx + 14.0,
            by + 14.0,
            12.0,
            Weight::NORMAL,
            p.pal.text,
            Family::SansSerif,
            None,
        );
        hits.confirm_buttons.push(("confirm-secondary".into(), sr));
    }
    if cancel {
        let cw = (p.measure("取消", 12.0, Weight::NORMAL, Family::SansSerif) + 28.0).max(64.0);
        rx -= 10.0 + cw;
        let cr = Rect::new(rx, by, cw, 28.0);
        p.border_rect(
            LAYER_MODAL,
            rx,
            by,
            cw,
            28.0,
            6.0,
            1.0,
            p.pal.hairline,
            p.pal.control,
        );
        p.text_center_y(
            LAYER_MODAL,
            "取消",
            rx + 14.0,
            by + 14.0,
            12.0,
            Weight::NORMAL,
            p.pal.text,
            Family::SansSerif,
            None,
        );
        hits.confirm_buttons.push(("confirm-cancel".into(), cr));
    }
}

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
        DialogKind::Settings => {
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
        DialogKind::Shortcuts => {
            let groups: [(&str, &[(&str, &str)]); 4] = [
                (
                    "文件",
                    &[
                        ("Ctrl+N", "新建"),
                        ("Ctrl+Shift+N", "新建窗口"),
                        ("Ctrl+O", "打开文件…"),
                        ("Ctrl+S", "保存"),
                        ("Ctrl+Shift+S", "另存为…"),
                        ("Ctrl+W", "关闭标签页"),
                    ],
                ),
                (
                    "编辑",
                    &[
                        ("Ctrl+Z", "撤销"),
                        ("Ctrl+Y", "重做"),
                        ("Ctrl+B", "加粗"),
                        ("Ctrl+I", "斜体"),
                        ("Ctrl+E", "行内代码"),
                    ],
                ),
                (
                    "视图",
                    &[
                        ("Ctrl+1", "所见即所得"),
                        ("Ctrl+2", "阅读视图"),
                        ("Ctrl+3", "源码视图"),
                        ("Ctrl+F", "查找…"),
                        ("Ctrl+H", "替换…"),
                    ],
                ),
                (
                    "编辑区",
                    &[
                        ("Tab", "缩进"),
                        ("Shift+Tab", "反缩进"),
                        ("Esc", "关闭查找栏"),
                        ("Ctrl+Tab", "下一个标签页"),
                        ("Ctrl+/", "键盘快捷键"),
                    ],
                ),
            ];
            let mut col_x = [x + 16.0, x + w * 0.5 + 10.0];
            for (gi, (gname, items)) in groups.iter().enumerate() {
                let cx = col_x[gi % 2];
                let mut gy = y + 54.0 + (gi / 2) as f32 * 220.0;
                p.text(
                    LAYER_MODAL,
                    gname,
                    cx,
                    gy,
                    12.0,
                    Weight::SEMIBOLD,
                    p.pal.muted,
                    None,
                );
                gy += 24.0;
                for (keys, label) in items.iter() {
                    let kw = p.measure(keys, 11.0, Weight::NORMAL, Family::Monospace) + 12.0;
                    p.border_rect(
                        LAYER_MODAL,
                        cx,
                        gy,
                        kw,
                        20.0,
                        4.0,
                        1.0,
                        p.pal.border,
                        p.pal.control,
                    );
                    p.text_center_y(
                        LAYER_MODAL,
                        keys,
                        cx + 6.0,
                        gy + 10.0,
                        11.0,
                        Weight::NORMAL,
                        p.pal.text,
                        Family::Monospace,
                        None,
                    );
                    p.text_center_y(
                        LAYER_MODAL,
                        label,
                        cx + 140.0,
                        gy + 10.0,
                        13.0,
                        Weight::NORMAL,
                        p.pal.text2,
                        Family::SansSerif,
                        None,
                    );
                    gy += 28.0;
                }
            }
            let ok = Rect::new(x + w - 80.0, y + h - 44.0, 64.0, 28.0);
            hits.dialog.ok = ok;
            p.rrect(LAYER_MODAL, ok.x, ok.y, ok.w, ok.h, 6.0, p.pal.accent);
            p.text_center_y(
                LAYER_MODAL,
                "知道了",
                ok.x + 10.0,
                ok.y + 14.0,
                12.0,
                Weight::MEDIUM,
                white(),
                Family::SansSerif,
                None,
            );
            let _ = &mut col_x;
        }
        DialogKind::About => {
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
    }
}
