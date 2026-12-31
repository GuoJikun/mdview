use super::*;

fn paint_step_button(
    p: &mut Painter<'_>,
    layer: usize,
    r: Rect,
    glyph: &str,
    size: f32,
    focused: bool,
) {
    paint_button(
        p,
        layer,
        r,
        Button::secondary(glyph, 5.0)
            .font_size(size)
            .focused(focused),
    );
}

pub(super) fn paint_contents(
    p: &mut Painter<'_>,
    s: &State,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    hits: &mut UiHits,
) {
    let focus = crate::accessibility::current_dialog_focus(s);
    let is_focus = |name: &str| focus == Some(name);
    let mut col = Column::new(x + 16.0, y + 58.0, w - 32.0, 0.0);
    let label = |p: &mut Painter<'_>, ry: f32, text: &str| {
        let r = Rect::new(x + 16.0, ry + 4.0, 80.0, 18.0);
        let _ = paint_text(
            p,
            LAYER_MODAL,
            r,
            &Text::new(text, 12.0, Weight::NORMAL, p.pal.text2),
        );
    };

    // 正文字体
    let row = col.place(44.0);
    let ry = row.y;
    label(p, ry, "正文字体");
    let font_r = Rect::new(x + 102.0, ry, w - 118.0, 26.0);
    let font_label = SelectBinding::Font.selected_label(&s.prefs);
    let font_open = s
        .open_select
        .as_ref()
        .is_some_and(|open| open.binding == SelectBinding::Font);
    paint_select(
        p,
        LAYER_MODAL,
        font_r,
        &Select::new(font_label, is_focus("font"), &p.pal).open(font_open),
    );
    hits.dialog_buttons.push(("font".into(), font_r));

    // 字号
    let row = col.place(44.0);
    let ry = row.y;
    label(p, ry, "字号");
    let mut controls = Row::new(x + 102.0, ry, 26.0, 10.0);
    let minus = controls.place(26.0);
    let range_slot = controls.place(w - 190.0);
    let plus = controls.place(26.0);
    paint_step_button(p, LAYER_MODAL, minus, "−", 13.0, is_focus("size-dec"));
    paint_step_button(p, LAYER_MODAL, plus, "+", 14.0, is_focus("size-inc"));
    paint_range(
        p,
        LAYER_MODAL,
        Rect::new(range_slot.x, range_slot.y, range_slot.w, 26.0),
        &Range::new(0.0),
    );
    let font_size_text = format!("{:.0} px", s.prefs.font_size);
    let _ = paint_text(
        p,
        LAYER_MODAL,
        Rect::new(x + w - 150.0, ry + 5.0, 60.0, 18.0),
        &Text::new(&font_size_text, 12.0, Weight::NORMAL, p.pal.text3),
    );
    hits.dialog_buttons.push(("size-dec".into(), minus));
    hits.dialog_buttons.push(("size-inc".into(), plus));

    // 正文宽度
    let row = col.place(46.0);
    let ry = row.y;
    label(p, ry, "正文宽度");
    let mut controls = Row::new(x + 102.0, ry, 26.0, 10.0);
    let minus2 = controls.place(26.0);
    let range_slot = controls.place(w - 190.0);
    let plus2 = controls.place(26.0);
    paint_step_button(p, LAYER_MODAL, minus2, "−", 13.0, is_focus("width-dec"));
    paint_step_button(p, LAYER_MODAL, plus2, "+", 14.0, is_focus("width-inc"));
    let width_ratio = ((s.prefs.width - 520.0) / 580.0).clamp(0.0, 1.0);
    paint_range(
        p,
        LAYER_MODAL,
        Rect::new(range_slot.x, range_slot.y, range_slot.w, 26.0),
        &Range::new(width_ratio),
    );
    let width_text = format!("{:.0} px", s.prefs.width);
    let _ = paint_text(
        p,
        LAYER_MODAL,
        Rect::new(x + w - 150.0, ry + 5.0, 60.0, 18.0),
        &Text::new(&width_text, 12.0, Weight::NORMAL, p.pal.text3),
    );
    hits.dialog_buttons.push(("width-dec".into(), minus2));
    hits.dialog_buttons.push(("width-inc".into(), plus2));

    // 自动保存
    let row = col.place(36.0);
    let ry = row.y;
    label(p, ry, "自动保存");
    let mut auto_row = Row::new(x + 102.0, ry, 20.0, 10.0);
    let check_r = auto_row.place(20.0);
    paint_checkbox_focus(
        p,
        LAYER_MODAL,
        check_r,
        s.prefs.autosave,
        is_focus("autosave"),
    );
    let note_r = auto_row.place((w - 118.0 - 30.0).max(1.0));
    let note_box = Rect::new(note_r.x, note_r.y + 4.0, note_r.w, 16.0);
    let _ = paint_text(
        p,
        LAYER_MODAL,
        note_box,
        &Text::new(
            "每 5 秒静默写回原文件；未命名文档走崩溃备份",
            11.5,
            Weight::NORMAL,
            p.pal.text3,
        ),
    );
    hits.dialog_buttons.push((
        "autosave".into(),
        Rect::new(x + 102.0, ry - 4.0, w - 118.0, 28.0),
    ));

    // Tab 宽度
    let row = col.place(40.0);
    let ry = row.y;
    label(p, ry, "Tab 宽度");
    let mut tab_row = Row::new(x + 102.0, ry, 26.0, 0.0);
    let tab_minus = tab_row.place(26.0);
    let _ = tab_row.place((w - 170.0).max(1.0));
    let tab_plus = tab_row.place(26.0);
    paint_step_button(p, LAYER_MODAL, tab_minus, "−", 13.0, is_focus("tab-dec"));
    paint_step_button(p, LAYER_MODAL, tab_plus, "+", 14.0, is_focus("tab-inc"));
    let tab_text = format!("{} 空格", s.prefs.tab_width);
    let _ = paint_text(
        p,
        LAYER_MODAL,
        Rect::new(x + 140.0, ry + 5.0, 80.0, 18.0),
        &Text::new(&tab_text, 12.0, Weight::NORMAL, p.pal.text),
    );
    hits.dialog_buttons.push(("tab-dec".into(), tab_minus));
    hits.dialog_buttons.push(("tab-inc".into(), tab_plus));

    // 启动视图
    let row = col.place(38.0);
    let ry = row.y;
    label(p, ry, "启动视图");
    let startup_r = Rect::new(x + 102.0, ry, w - 118.0, 26.0);
    let startup_label = SelectBinding::StartupView.selected_label(&s.prefs);
    let startup_open = s
        .open_select
        .as_ref()
        .is_some_and(|open| open.binding == SelectBinding::StartupView);
    paint_select(
        p,
        LAYER_MODAL,
        startup_r,
        &Select::new(startup_label, is_focus("startup-view"), &p.pal).open(startup_open),
    );
    hits.dialog_buttons.push(("startup-view".into(), startup_r));

    let _ = paint_text(
        p,
        LAYER_MODAL,
        Rect::new(x + 16.0, col.y(), w - 32.0, 18.0),
        &Text::new(
            "偏好存在本机，重启后保留。",
            11.5,
            Weight::NORMAL,
            p.pal.text3,
        ),
    );

    let mut actions = Row::new(x + w - 152.0, y + h - 44.0, 28.0, 8.0);
    let reset = actions.place(64.0);
    let ok = actions.place(64.0);
    hits.dialog.ok = ok;
    hits.dialog.reset = reset;
    paint_button(
        p,
        LAYER_MODAL,
        ok,
        Button::primary("完成", 6.0).focused(is_focus("ok")),
    );
    paint_button(
        p,
        LAYER_MODAL,
        reset,
        Button::secondary("恢复默认", 6.0).focused(is_focus("reset")),
    );
}

pub(super) fn paint_open_select(
    p: &mut Painter<'_>,
    s: &State,
    anchor: Rect,
    viewport: Rect,
    hits: &mut UiHits,
) {
    let Some(open) = s.open_select.as_ref() else {
        return;
    };
    let options: Vec<SelectOption<'_>> = open
        .binding
        .options()
        .iter()
        .map(|(value, label)| SelectOption::new(value, label))
        .collect();
    let selected = Some(open.binding.selected_index(&s.prefs));
    let layout = select_list_layout(anchor, options.len(), open.scroll, viewport);
    hits.select_panel = layout.panel;
    hits.select_rows.clear();
    for (i, row) in layout.rows.iter().enumerate() {
        hits.select_rows.push((layout.first + i, *row));
    }
    paint_select_list(
        p,
        LAYER_TOP,
        &layout,
        &options,
        selected,
        Some(open.highlighted),
    );
}
