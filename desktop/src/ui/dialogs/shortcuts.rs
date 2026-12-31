use super::*;

pub(super) fn paint_contents(
    p: &mut Painter<'_>,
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
