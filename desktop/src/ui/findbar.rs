use super::*;

pub(crate) fn paint_findbar(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) {
    let w = 372.0f32;
    let top = 42.0 + g.tabs_h;
    let left = (g.w - 28.0 - w).max(4.0);
    let h = if s.replace_open { 68.0 } else { 38.0 };
    let div = Rect::new(left, top, w, h);
    let div_style = Div::new(8.0, p.pal.tile_border, p.pal.control).shadow(
        -4.0,
        6.0,
        8.0,
        0.0,
        12.0,
        hexa(0x000000, 0.06),
    );
    paint_div(p, LAYER_POPUP, div, &div_style);
    let pad = 6.0;
    let row1_y = top + pad;
    let field_y = row1_y;
    let field_h = 26.0;
    let fw = 174.0f32;
    hits.find.bar = div;
    hits.find.field = Rect::new(left + 32.0, field_y, fw, field_h);
    // expand
    let ex_r = Rect::new(left + pad, row1_y + 1.0, 24.0, 24.0);
    hits.find.expand = ex_r;
    let _ = p.text_center_y(
        LAYER_POPUP,
        if s.replace_open { "▾" } else { "▸" },
        ex_r.x + 7.0,
        ex_r.y + 12.0,
        12.0,
        Weight::NORMAL,
        p.pal.icon,
        Family::SansSerif,
        None,
    );
    // find field
    let fx = left + 32.0;
    let find_focused = s.focus_field == FocusField::Find;
    let find_field = Input::new(&s.find.text, "查找", find_focused, &p.pal)
        .fill(p.pal.bg)
        .border(p.pal.hairline)
        .text_color(p.pal.fg)
        .pad_x(8.0)
        .clip_horizontal(4.0, 72.0)
        .align(InputAlign::Center)
        .caret(find_focused.then(|| CaretStyle::new(p.pal.fg, 1.5, 16.0)));
    paint_input(
        p,
        LAYER_POPUP,
        Rect::new(fx, field_y, fw, field_h),
        find_field,
    );
    // inline toggles
    let toggle_labels = ["Aa", "ab", ".*"];
    let toggle_on = [s.case_sensitive, s.whole_word, s.regex_mode];
    let mut tx = fx + fw - 74.0;
    for i in 0..3 {
        let r = Rect::new(tx, field_y + 3.0, 22.0, 20.0);
        if toggle_on[i] {
            p.rrect(LAYER_POPUP, r.x, r.y, r.w, r.h, 4.0, p.pal.accent);
        }
        let _ = p.text_center_y(
            LAYER_POPUP,
            toggle_labels[i],
            r.x + 4.0,
            r.y + 10.0,
            11.0,
            Weight::SEMIBOLD,
            if toggle_on[i] { white() } else { p.pal.text2 },
            Family::SansSerif,
            None,
        );
        match i {
            0 => hits.find.case = r,
            1 => hits.find.word = r,
            _ => hits.find.regex = r,
        }
        tx += 24.0;
    }
    // count
    let ranges = if s.find.text.is_empty() {
        Ok(Vec::new())
    } else {
        s.find_ranges_on(&s.doc().text)
    };
    let (count_text, bad) = match &ranges {
        Err(()) => ("无效正则".to_string(), true),
        Ok(r) if r.is_empty() && !s.find.text.is_empty() => ("无结果".to_string(), false),
        Ok(r) if r.is_empty() => (String::new(), false),
        Ok(r) => {
            let cur = s.match_cursor.min(r.len() - 1) + 1;
            (format!("{cur}/{}", r.len()), false)
        }
    };
    let _ = p.text_center_y(
        LAYER_POPUP,
        &count_text,
        left + 210.0,
        field_y + 13.0,
        12.0,
        Weight::NORMAL,
        if bad { p.pal.danger } else { p.pal.text2 },
        Family::SansSerif,
        Some([left + 208.0, field_y, 54.0, field_h]),
    );
    // buttons prev next more close
    let bx = left + 264.0;
    let glyphs = ["↑", "↓", "⋯", "×"];
    let mut row = Row::new(bx, row1_y + 1.0, 24.0, 0.0);
    let rects = [
        row.place(24.0),
        row.place(24.0),
        row.place(24.0),
        row.place(24.0),
    ];
    hits.find.prev = rects[0];
    hits.find.next = rects[1];
    hits.find.more = rects[2];
    hits.find.close = rects[3];
    for (i, glyph) in glyphs.iter().enumerate() {
        let _ = p.text_center_y(
            LAYER_POPUP,
            glyph,
            rects[i].x + 6.0,
            rects[i].y + 12.0,
            if i == 3 { 12.0 } else { 14.0 },
            Weight::NORMAL,
            p.pal.icon,
            Family::SansSerif,
            None,
        );
    }

    if s.replace_open {
        let ry = top + pad + 30.0;
        let rx = left + 32.0;
        let rw = 280.0;
        let replace_focused = s.focus_field == FocusField::Replace;
        let replace_field = Input::new(&s.replace.text, "替换", replace_focused, &p.pal)
            .fill(p.pal.bg)
            .border(p.pal.hairline)
            .text_color(p.pal.fg)
            .pad_x(8.0)
            .clip_horizontal(4.0, 32.0)
            .align(InputAlign::Center);
        hits.find.replace_field = Rect::new(rx, ry, rw, 26.0);
        paint_input(p, LAYER_POPUP, hits.find.replace_field, replace_field);
        let pr = Rect::new(rx + rw - 26.0, ry + 3.0, 22.0, 20.0);
        hits.find.preserve = pr;
        if s.preserve_case {
            p.rrect(LAYER_POPUP, pr.x, pr.y, pr.w, pr.h, 4.0, p.pal.accent);
        }
        let _ = p.text_center_y(
            LAYER_POPUP,
            "AB",
            pr.x + 3.0,
            pr.y + 10.0,
            11.0,
            Weight::SEMIBOLD,
            if s.preserve_case {
                white()
            } else {
                p.pal.text2
            },
            Family::SansSerif,
            None,
        );
        let mut row = Row::new(left + 316.0, ry + 1.0, 24.0, 0.0);
        let r1 = row.place(24.0);
        let r2 = row.place(24.0);
        hits.find.replace_one = r1;
        hits.find.replace_all = r2;
        for (r, glyph) in [(r1, "⇄"), (r2, "⇉")] {
            let _ = p.text_center_y(
                LAYER_POPUP,
                glyph,
                r.x + 5.0,
                r.y + 12.0,
                14.0,
                Weight::NORMAL,
                p.pal.icon,
                Family::SansSerif,
                None,
            );
        }
    }

    if s.find_menu_open {
        let mx = left + w - 44.0 - 168.0;
        let my = top + 32.0;
        hits.find_menu_item = Rect::new(mx + 4.0, my + 4.0, 160.0, 26.0);
        let menu_div = Div::new(6.0, p.pal.tile_border, p.pal.control);
        paint_div(p, LAYER_POPUP, Rect::new(mx, my, 168.0, 34.0), &menu_div);
        let _ = p.text_center_y(
            LAYER_POPUP,
            if s.find_scope.is_some() { "✓" } else { "" },
            mx + 10.0,
            my + 17.0,
            11.0,
            Weight::NORMAL,
            p.pal.accent,
            Family::SansSerif,
            None,
        );
        let _ = p.text_center_y(
            LAYER_POPUP,
            "仅在选区内查找",
            mx + 28.0,
            my + 17.0,
            12.0,
            Weight::NORMAL,
            p.pal.text,
            Family::SansSerif,
            None,
        );
    }
}
