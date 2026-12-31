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
    let col_x = [x + 16.0, x + w * 0.5 + 10.0];
    for (gi, (gname, items)) in groups.iter().enumerate() {
        let cx = col_x[gi % 2];
        let mut col = Column::new(cx, y + 54.0 + (gi / 2) as f32 * 220.0, 0.0, 0.0);
        let _ = p.text(
            LAYER_MODAL,
            gname,
            cx,
            col.y(),
            12.0,
            Weight::SEMIBOLD,
            p.pal.muted,
            None,
        );
        col.skip(24.0);
        for (keys, label) in items.iter() {
            let gy = col.y();
            let mut row = Row::new(cx, gy, 20.0, 8.0);
            let kbd_slot = row.place(132.0);
            let _ = paint_kbd(p, LAYER_MODAL, kbd_slot.x, kbd_slot.y, keys);
            let label_r = row.place(0.0);
            let _ = p.text_center_y(
                LAYER_MODAL,
                label,
                label_r.x,
                label_r.y + 10.0,
                13.0,
                Weight::NORMAL,
                p.pal.text2,
                Family::SansSerif,
                None,
            );
            col.skip(28.0);
        }
    }
    let mut actions = Row::new(x + w - 80.0, y + h - 44.0, 28.0, 0.0);
    let ok = actions.place(64.0);
    hits.dialog.ok = ok;
    let focused = crate::accessibility::current_dialog_focus(s) == Some("ok");
    paint_button(
        p,
        LAYER_MODAL,
        ok,
        Button::primary("知道了", 6.0).focused(focused),
    );
}
