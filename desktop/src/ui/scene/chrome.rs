use super::*;

pub(super) fn paint_titlebar(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) {
    // 标题栏
    p.rect(LAYER_BASE, 0.0, 0.0, g.w, g.title_h, p.pal.chrome.clone());
    p.rect(LAYER_BASE, 0.0, g.title_h - 1.0, g.w, 1.0, p.pal.hairline);
    // Logo
    p.rrect(LAYER_BASE, 10.0, 7.0, 16.0, 16.0, 4.0, hex(0x4f7df7));
    p.text_center_y(
        LAYER_BASE,
        "M",
        13.5,
        15.0,
        10.0,
        Weight::BOLD,
        white(),
        Family::SansSerif,
        None,
    );
    for menu in MENU_ORDER {
        let ax = menu_anchor_x(menu);
        let r = Rect::new(ax, 2.0, 40.0, 26.0);
        if s.menu_open == Some(menu) {
            p.rrect(LAYER_BASE, r.x, r.y, r.w, r.h, 4.0, p.pal.accent_soft);
        }
        let color = if s.menu_open == Some(menu) {
            p.pal.accent
        } else {
            p.pal.text
        };
        p.text_center_y(
            LAYER_BASE,
            menu_label(menu),
            ax + 8.0,
            15.0,
            12.0,
            Weight::NORMAL,
            color,
            Family::SansSerif,
            None,
        );
        hits.menu_buttons.push((menu, r));
    }

    // 居中标题
    let title = s.window_title();
    let title_w = p.measure(&title, 14.0, Weight::SEMIBOLD, Family::SansSerif);
    let left_w = 36.0 + MENU_ORDER.len() as f32 * 42.0;
    let center_x = left_w + (g.w - left_w - 138.0 - title_w) * 0.5;
    p.text_center_y(
        LAYER_BASE,
        &title,
        center_x.max(left_w + 8.0),
        15.0,
        14.0,
        Weight::SEMIBOLD,
        p.pal.text,
        Family::SansSerif,
        Some([left_w, 0.0, (g.w - left_w - 138.0).max(40.0), TITLE_H]),
    );

    // 窗口按钮
    let ctl_y = 0.0;
    let ctl_x = g.w - 138.0;
    let min_r = Rect::new(ctl_x, ctl_y, 46.0, TITLE_H);
    let max_r = Rect::new(ctl_x + 46.0, ctl_y, 46.0, TITLE_H);
    let close_r = Rect::new(ctl_x + 92.0, ctl_y, 46.0, TITLE_H);
    // 悬停底色：最小化 / 最大化用主题弱高亮，关闭用系统红底白叉。
    if s.hover_title == Some(TitleButton::Min) {
        p.rect(LAYER_BASE, min_r.x, min_r.y, min_r.w, min_r.h, p.pal.hover);
    }
    if s.hover_title == Some(TitleButton::Max) {
        p.rect(LAYER_BASE, max_r.x, max_r.y, max_r.w, max_r.h, p.pal.hover);
    }
    let close_hover = s.hover_title == Some(TitleButton::Close);
    if close_hover {
        p.rect(
            LAYER_BASE,
            close_r.x,
            close_r.y,
            close_r.w,
            close_r.h,
            p.pal.tb_close_hover,
        );
    }
    p.rrect(LAYER_BASE, min_r.x + 16.0, 15.0, 13.0, 1.4, 0.7, p.pal.text);
    // 最大化图标用四条细线画成空心方框，悬停底色不会被内部填充盖掉。
    let mx = max_r.x + 16.0;
    let my = 8.5;
    let mw = 13.0;
    let bw = 1.2;
    p.rect(LAYER_BASE, mx, my, mw, bw, p.pal.text);
    p.rect(LAYER_BASE, mx, my + mw - bw, mw, bw, p.pal.text);
    p.rect(LAYER_BASE, mx, my, bw, mw, p.pal.text);
    p.rect(LAYER_BASE, mx + mw - bw, my, bw, mw, p.pal.text);
    // close X：与最小化 / 最大化同尺寸的 13×13 线条图标，不再用字号偏大的文字字形
    let cx = close_r.x + 16.0 + 6.5;
    let cy = 15.0;
    let xcol = if close_hover { white() } else { p.pal.text };
    let half = 6.5;
    p.line(
        LAYER_BASE,
        cx - half,
        cy - half,
        cx + half,
        cy + half,
        1.4,
        xcol,
    );
    p.line(
        LAYER_BASE,
        cx - half,
        cy + half,
        cx + half,
        cy - half,
        1.4,
        xcol,
    );
    hits.tb_min = min_r;
    hits.tb_max = max_r;
    hits.tb_close = close_r;
}

pub(super) fn paint_tabs(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) {
    // 标签栏
    if g.show_tabs {
        let y0 = g.title_h;
        p.rect(LAYER_BASE, 0.0, y0, g.w, g.tabs_h, p.pal.chrome);
        p.rect(
            LAYER_BASE,
            0.0,
            y0 + g.tabs_h - 1.0,
            g.w,
            1.0,
            p.pal.hairline,
        );
        let mut tx = 6.0f32;
        for (i, doc) in s.docs.iter().enumerate() {
            let active = i == s.active;
            let name = doc.name();
            let tw = p
                .measure(&name, 12.5, Weight::NORMAL, Family::SansSerif)
                .min(150.0);
            let w = (12.0 + tw + 6.0 + if doc.dirty() { 6.0 } else { 0.0 } + 8.0 + 18.0 + 4.0)
                .max(80.0)
                .min(200.0);
            let r = Rect::new(tx, y0, w, g.tabs_h);
            if active {
                p.rect(LAYER_BASE, tx, y0, w, g.tabs_h, p.pal.bg);
                p.rect(LAYER_BASE, tx, y0 + g.tabs_h - 2.0, w, 2.0, p.pal.accent);
            }
            p.rect(LAYER_BASE, tx + w - 1.0, y0, 1.0, g.tabs_h, p.pal.hairline);
            let fg = if active { p.pal.text } else { p.pal.text2 };
            p.text_center_y(
                LAYER_BASE,
                &name,
                tx + 12.0,
                y0 + g.tabs_h * 0.5,
                12.5,
                Weight::NORMAL,
                fg,
                Family::SansSerif,
                Some([tx, y0, (w - 40.0).max(10.0), g.tabs_h]),
            );
            let dx = tx + 12.0 + tw + 6.0;
            if doc.dirty() {
                p.rrect(LAYER_BASE, dx, y0 + 14.0, 6.0, 6.0, 3.0, p.pal.accent);
            }
            let close_r = Rect::new(tx + w - 24.0, y0 + 8.0, 18.0, 18.0);
            if active {
                p.text_center_y(
                    LAYER_BASE,
                    "×",
                    close_r.x + 5.0,
                    y0 + g.tabs_h * 0.5,
                    13.0,
                    Weight::NORMAL,
                    p.pal.text3,
                    Family::SansSerif,
                    None,
                );
            }
            hits.tabs.push((i, r, close_r));
            tx += w;
        }
        let new_r = Rect::new(tx + 4.0, y0 + 4.0, 26.0, 26.0);
        p.text_center_y(
            LAYER_BASE,
            "+",
            new_r.x + 8.0,
            y0 + g.tabs_h * 0.5,
            16.0,
            Weight::NORMAL,
            p.pal.text2,
            Family::SansSerif,
            None,
        );
        hits.tab_new = new_r;
    }
}

pub(super) fn paint_status_bar(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) {
    // 状态栏
    if s.mode == Mode::Wysiwyg {
        let doc = s.doc();
        let y = g.h - BAR_H;
        p.rect(LAYER_BASE, 0.0, y, g.w, BAR_H, p.pal.bar_bg);
        p.rect(LAYER_BASE, 0.0, y, g.w, 1.0, p.pal.border);
        let block_total = doc.app.parsed.blocks.len();
        let cur_stop = doc
            .app
            .layout
            .stop_at_byte(doc.focus, markdown::Gravity::Upstream)
            .unwrap_or(0);
        let cur_block = doc
            .app
            .layout
            .locate(cur_stop)
            .map(|(id, _)| id.0 + 1)
            .unwrap_or(1)
            .min(block_total.max(1));
        let stats = if block_total == 0 {
            "-".to_string()
        } else {
            format!("{cur_block}/{block_total}")
        };
        let mono = Family::Monospace;
        let mut x = 18.0f32;
        let label_c = p.pal.muted;
        let val_c = p.pal.fg;
        let items: [(&str, String); 4] = [
            ("块", stats),
            ("字数", doc.app.word_count().to_string()),
            ("停靠点", doc.app.layout.stops().to_string()),
            ("列", column_at(&doc.text, doc.focus).to_string()),
        ];
        for (label, val) in items {
            let w1 = p.text_center_y(
                LAYER_BASE,
                label,
                x,
                y + BAR_H * 0.5,
                12.0,
                Weight::NORMAL,
                label_c,
                mono,
                None,
            );
            x += w1 + 4.0;
            let w2 = p.text_center_y(
                LAYER_BASE,
                &val,
                x,
                y + BAR_H * 0.5,
                12.0,
                Weight::SEMIBOLD,
                val_c,
                mono,
                None,
            );
            x += w2 + 18.0;
        }
        // r 修订号
        let w1 = p.text_center_y(
            LAYER_BASE,
            "r",
            x,
            y + BAR_H * 0.5,
            12.0,
            Weight::NORMAL,
            label_c,
            mono,
            None,
        );
        x += w1;
        p.text_center_y(
            LAYER_BASE,
            &doc.revision.to_string(),
            x,
            y + BAR_H * 0.5,
            12.0,
            Weight::SEMIBOLD,
            val_c,
            mono,
            None,
        );
        if doc.encoding != TextEncoding::Utf8 {
            let label = doc.encoding.label();
            let cw = p.measure(label, 12.0, Weight::SEMIBOLD, Family::SansSerif);
            p.rrect(
                LAYER_BASE,
                x + 18.0,
                y + 6.0,
                cw + 12.0,
                17.0,
                4.0,
                p.pal.outline_active_bg,
            );
            p.text_center_y(
                LAYER_BASE,
                label,
                x + 24.0,
                y + BAR_H * 0.5,
                12.0,
                Weight::SEMIBOLD,
                p.pal.outline_active_fg,
                Family::SansSerif,
                None,
            );
        }
        // 表格工具条：光标在表格里时出现在状态栏
        if edit::table_ctx(&doc.text, doc.focus).is_some() {
            let labels: [(&str, &str); 6] = [
                ("行+", "tbl-row-add"),
                ("行−", "tbl-row-del"),
                ("列+", "tbl-col-add"),
                ("列−", "tbl-col-del"),
                ("↑", "tbl-sort-asc"),
                ("↓", "tbl-sort-desc"),
            ];
            let mut bx = (x + 46.0).max(g.w * 0.42).min((g.w - 320.0).max(20.0));
            for (label, action) in labels {
                let bw = p.measure(label, 12.0, Weight::NORMAL, Family::SansSerif) + 16.0;
                let r = Rect::new(bx, y + 4.0, bw, 21.0);
                p.border_rect(
                    LAYER_BASE,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    4.0,
                    1.0,
                    p.pal.border,
                    p.pal.control,
                );
                p.text_center_y(
                    LAYER_BASE,
                    label,
                    bx + 8.0,
                    y + BAR_H * 0.5,
                    12.0,
                    Weight::NORMAL,
                    p.pal.text,
                    Family::SansSerif,
                    None,
                );
                hits.table_buttons.push((action.to_string(), r));
                bx += bw + 5.0;
            }
        }
        let hint = "← → 移动 · Shift 扩选 · Enter 分段 · Tab 跨格 · Ctrl+S 保存";
        let hw = p.measure(hint, 12.0, Weight::NORMAL, mono);
        p.text_center_y(
            LAYER_BASE,
            hint,
            (g.w - hw - 18.0).max(x + 20.0),
            y + BAR_H * 0.5,
            12.0,
            Weight::NORMAL,
            p.pal.faint,
            mono,
            None,
        );
    }
}

pub(super) fn paint_drag_hint(p: &mut Painter<'_>, s: &State, g: &Geom) {
    // 拖入文件时的落点提示
    if s.drag_hover {
        let r = Rect::new(
            g.sidebar_w + 16.0,
            g.body_top + 16.0,
            (g.w - g.sidebar_w - 32.0).max(40.0),
            (g.body_bottom - g.body_top - 32.0).max(40.0),
        );
        p.border_rect(
            LAYER_POPUP,
            r.x,
            r.y,
            r.w,
            r.h,
            10.0,
            2.0,
            p.pal.accent,
            p.pal.accent.with_a(0.06),
        );
        let label = "松开以打开文件或文件夹";
        let lw = p.measure(label, 14.0, Weight::MEDIUM, Family::SansSerif);
        p.rrect(
            LAYER_POPUP,
            (g.w - lw) * 0.5 - 16.0,
            g.body_top + 28.0,
            lw + 32.0,
            32.0,
            8.0,
            p.pal.toast_bg,
        );
        p.text_center_y(
            LAYER_POPUP,
            label,
            (g.w - lw) * 0.5,
            g.body_top + 44.0,
            14.0,
            Weight::MEDIUM,
            p.pal.toast_fg,
            Family::SansSerif,
            None,
        );
    }
}
