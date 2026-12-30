use super::*;

pub(crate) fn paint_findbar(p: &mut Painter<'_>, s: &State, g: &Geom, hits: &mut UiHits) {
    let w = 372.0f32;
    let top = 42.0 + g.tabs_h;
    let left = (g.w - 28.0 - w).max(4.0);
    let h = if s.replace_open { 68.0 } else { 38.0 };
    p.rrect(
        LAYER_POPUP,
        left - 4.0,
        top + 6.0,
        w + 8.0,
        h,
        12.0,
        hexa(0x000000, 0.06),
    );
    p.border_rect(
        LAYER_POPUP,
        left,
        top,
        w,
        h,
        8.0,
        1.0,
        p.pal.tile_border,
        p.pal.control,
    );
    let pad = 6.0;
    let row1_y = top + pad;
    let field_y = row1_y;
    let field_h = 26.0;
    let fw = 174.0f32;
    hits.find.bar = Rect::new(left, top, w, h);
    hits.find.field = Rect::new(left + 32.0, field_y, fw, field_h);
    // expand
    let ex_r = Rect::new(left + pad, row1_y + 1.0, 24.0, 24.0);
    hits.find.expand = ex_r;
    p.text_center_y(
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
    p.border_rect(
        LAYER_POPUP,
        fx,
        field_y,
        fw,
        field_h,
        5.0,
        1.0,
        if s.focus_field == FocusField::Find {
            p.pal.accent
        } else {
            p.pal.hairline
        },
        p.pal.bg,
    );
    let query = &s.find.text;
    let shown = if query.is_empty() {
        "查找"
    } else {
        query.as_str()
    };
    p.text_center_y(
        LAYER_POPUP,
        shown,
        fx + 8.0,
        field_y + 13.0,
        12.0,
        Weight::NORMAL,
        if query.is_empty() {
            p.pal.faint
        } else {
            p.pal.fg
        },
        Family::SansSerif,
        Some([fx + 4.0, field_y, fw - 76.0, field_h]),
    );
    if s.focus_field == FocusField::Find {
        let tw = p.measure(query, 12.0, Weight::NORMAL, Family::SansSerif);
        p.rect(
            LAYER_POPUP,
            fx + 8.0 + tw,
            field_y + 5.0,
            1.5,
            16.0,
            p.pal.fg,
        );
    }
    // inline toggles
    let toggle_labels = ["Aa", "ab", ".*"];
    let toggle_on = [s.case_sensitive, s.whole_word, s.regex_mode];
    let mut tx = fx + fw - 74.0;
    for i in 0..3 {
        let r = Rect::new(tx, field_y + 3.0, 22.0, 20.0);
        if toggle_on[i] {
            p.rrect(LAYER_POPUP, r.x, r.y, r.w, r.h, 4.0, p.pal.accent);
        }
        p.text_center_y(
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
    p.text_center_y(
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
    let rects = [
        Rect::new(bx, row1_y + 1.0, 24.0, 24.0),
        Rect::new(bx + 24.0, row1_y + 1.0, 24.0, 24.0),
        Rect::new(bx + 48.0, row1_y + 1.0, 24.0, 24.0),
        Rect::new(bx + 72.0, row1_y + 1.0, 24.0, 24.0),
    ];
    hits.find.prev = rects[0];
    hits.find.next = rects[1];
    hits.find.more = rects[2];
    hits.find.close = rects[3];
    for (i, glyph) in glyphs.iter().enumerate() {
        p.text_center_y(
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
        hits.find.replace_field = Rect::new(rx, ry, rw, 26.0);
        p.border_rect(
            LAYER_POPUP,
            rx,
            ry,
            rw,
            26.0,
            5.0,
            1.0,
            if s.focus_field == FocusField::Replace {
                p.pal.accent
            } else {
                p.pal.hairline
            },
            p.pal.bg,
        );
        let rep = &s.replace.text;
        p.text_center_y(
            LAYER_POPUP,
            if rep.is_empty() {
                "替换"
            } else {
                rep.as_str()
            },
            rx + 8.0,
            ry + 13.0,
            12.0,
            Weight::NORMAL,
            if rep.is_empty() {
                p.pal.faint
            } else {
                p.pal.fg
            },
            Family::SansSerif,
            Some([rx + 4.0, ry, rw - 36.0, 26.0]),
        );
        let pr = Rect::new(rx + rw - 26.0, ry + 3.0, 22.0, 20.0);
        hits.find.preserve = pr;
        if s.preserve_case {
            p.rrect(LAYER_POPUP, pr.x, pr.y, pr.w, pr.h, 4.0, p.pal.accent);
        }
        p.text_center_y(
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
        let r1 = Rect::new(left + 316.0, ry + 1.0, 24.0, 24.0);
        let r2 = Rect::new(left + 340.0, ry + 1.0, 24.0, 24.0);
        hits.find.replace_one = r1;
        hits.find.replace_all = r2;
        for (r, glyph) in [(r1, "⇄"), (r2, "⇉")] {
            p.text_center_y(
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
        p.border_rect(
            LAYER_POPUP,
            mx,
            my,
            168.0,
            34.0,
            6.0,
            1.0,
            p.pal.tile_border,
            p.pal.control,
        );
        p.text_center_y(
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
        p.text_center_y(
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
