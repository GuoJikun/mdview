use super::*;

/// 列表项末尾 Delete：下一段并进该项，列表结构保留。
#[test]
fn delete_at_list_item_end_joins_the_following_paragraph() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲\n\n乙");
    click(&mut app, &files, 5);
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "- 甲乙");
}

#[test]
fn enter_on_list_item_continues_marker() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲");
    click(&mut app, &files, 5);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "- 甲\n- ");
    type_text(&mut app, &files, "乙");
    assert_eq!(app.document.text(), "- 甲\n- 乙");
    // 两项都还在同一个列表块里，第二项不能再冒出 `- ` 源码
    assert!(matches!(
        app.parsed.blocks[0].kind,
        BlockKind::List { ordered: false }
    ));
}

#[test]
fn enter_on_ordered_list_increments_number() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "1. 甲");
    let end = app.document.len_bytes();
    click(&mut app, &files, end);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "1. 甲\n2. ");
}

#[test]
fn enter_on_empty_item_leaves_the_list() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲\n- ");
    click(&mut app, &files, 8);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "- 甲\n\n");
    assert_eq!(app.parsed.blocks.len(), 2);
    // 光标必须落在列表之后的新段落，而不是退回列表最后一行
    assert_eq!(app.layout.locate(app.selection.head).unwrap().0.0, 1);
    type_text(&mut app, &files, "乙");
    assert_eq!(app.document.text(), "- 甲\n\n乙");
}

#[test]
fn enter_twice_walks_out_of_the_last_list() {
    // 末尾的列表项没有行尾换行（刚起窗、光标型输入常见）：连按两次回车
    // 必须走到列表外面，否则光标退回最后一行、再也离不开列表
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲");
    click(&mut app, &files, 5);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "- 甲\n- ");
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "- 甲\n\n");
    assert_eq!(
        app.layout.locate(app.selection.head).unwrap().0.0,
        1,
        "光标退回了列表最后一行"
    );
    type_text(&mut app, &files, "乙");
    assert_eq!(app.document.text(), "- 甲\n\n乙");
}

#[test]
fn enter_twice_below_another_item_splits_the_list() {
    // 下面还是列表项时同理：光标停在两段列表之间的空段落上
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲\n- 乙\n- 丙\n");
    click(&mut app, &files, 11);
    app.update(Message::Newline, &files);
    app.update(Message::Newline, &files);
    let (block, _) = app.layout.locate(app.selection.head).unwrap();
    assert_eq!(
        app.parsed.blocks[block.0].byte,
        13..13,
        "光标没停在空段落里"
    );
    type_text(&mut app, &files, "文");
    assert_eq!(app.document.text(), "- 甲\n- 乙\n\n文\n\n- 丙\n");
}

#[test]
fn tab_indents_a_list_item_and_shift_tab_restores_it() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲\n- 乙");
    click(&mut app, &files, 8); // 「乙」之前
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "- 甲\n  - 乙", "第二项应降一级");
    assert_eq!(caret_byte(&app), 10, "光标跟着缩进右移两个字节");

    app.update(Message::Indent { outdent: true }, &files);
    assert_eq!(app.document.text(), "- 甲\n- 乙", "反缩进应还原");
}

#[test]
fn tab_on_the_first_list_item_is_a_no_op() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲");
    click(&mut app, &files, 2);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(
        app.document.text(),
        "- 甲",
        "顶层第一项没有父级，不该插空格"
    );
}

/// 缩进宽度来自偏好设置，但只作用于普通块：列表项仍按标记宽度缩进
/// （`- ` 两格、`1. ` 三格），改成 4 会让子项落进标记中间。
#[test]
fn indent_width_applies_to_paragraphs_but_not_lists() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲");
    click(&mut app, &files, 3);
    app.update(Message::SetIndentWidth { width: 4 }, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "甲    ", "普通块按偏好的 4 空格缩进");

    // 换成列表：同样的偏好下仍按 `- ` 的两格缩进
    let mut app = open(&mut files, "- 甲\n- 乙");
    click(&mut app, &files, 8);
    app.update(Message::SetIndentWidth { width: 4 }, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "- 甲\n  - 乙", "列表缩进不看偏好宽度");
}

/// 越界的宽度不能写进内核：0 会让 Tab 变成不动的键，40 会把正文推出屏幕。
#[test]
fn indent_width_is_clamped() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲");
    click(&mut app, &files, 3);
    app.update(Message::SetIndentWidth { width: 0 }, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "甲 ", "最小一空格，Tab 不能变成空操作");

    app.update(Message::SetIndentWidth { width: 999 }, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "甲         ", "最多八空格");
}

#[test]
fn tab_on_a_paragraph_inserts_two_spaces_at_the_caret() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙");
    click(&mut app, &files, 0);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "  甲乙");
    assert_eq!(caret_byte(&app), 2, "光标在插入的空格之后");

    app.update(Message::Indent { outdent: true }, &files);
    assert_eq!(app.document.text(), "甲乙", "Shift+Tab 删掉行首空格");
    assert_eq!(caret_byte(&app), 0);
}

#[test]
fn shift_tab_on_a_top_level_list_item_does_nothing() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲");
    click(&mut app, &files, 2);
    app.update(Message::Indent { outdent: true }, &files);
    assert_eq!(app.document.text(), "- 甲", "顶层项不能再往外缩");
}

/// 回归：Tab 曾经是「用两个空格替换选区」，选中一段按 Tab 等于删掉那一段。
/// 现在选区只决定动哪几行，一个字都不能少。
#[test]
fn tab_with_a_selection_keeps_the_selected_text() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙丙丁\n");
    app.update(Message::Select { anchor: 3, head: 9 }, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "  甲乙丙丁\n", "只在行首加缩进");
}

#[test]
fn tab_indents_every_selected_line_and_shift_tab_restores_it() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n乙\n丙\n");
    app.update(Message::SelectAll, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "  甲\n  乙\n  丙\n", "每一行都要缩进");
    // 选区方向与两端都保住：仍然覆盖整篇
    let (lo, hi) = app.selection.normalized();
    assert_eq!((lo, hi), (0, app.layout.stops() - 1));
    assert_eq!(app.selection.head, 0, "全选的方向应保留（光标在文首）");

    app.update(Message::Indent { outdent: true }, &files);
    assert_eq!(
        app.document.text(),
        "甲\n乙\n丙\n",
        "Shift+Tab 必须严格还原"
    );
}

/// `1. ` 的标记宽 3：补两格时 pulldown 仍当成同级项（层级 `[0,0]`），
/// 用户看到缩进、结构却没变。缩进成父级首个子项时序号还得改写成 1，
/// 否则 `   2. 乙` 打断不了上一项的段落，只能算续行。
#[test]
fn tab_nests_an_ordered_item_and_shift_tab_restores_its_number() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "1. 甲\n2. 乙\n");
    click(&mut app, &files, 10);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "1. 甲\n   1. 乙\n");
    let items = app.parsed.blocks[0].list.as_ref().unwrap();
    assert_eq!(
        items.items.iter().map(|i| i.depth).collect::<Vec<_>>(),
        vec![0, 1],
        "必须真的嵌套一级"
    );

    app.update(Message::Indent { outdent: true }, &files);
    assert_eq!(app.document.text(), "1. 甲\n2. 乙\n", "序号要补回来");
}

/// `> - 甲` 的块类型是引用，不是列表：旧实现按块类型判列表，于是 Tab 变成
/// 「在光标处插两格」（`> -   乙`），层级一点没动。
#[test]
fn tab_demotes_a_list_item_inside_a_blockquote() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "> - 甲\n> - 乙\n");
    click(&mut app, &files, 12);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(
        app.document.text(),
        "> - 甲\n>   - 乙\n",
        "缩进落在 `> ` 之后"
    );
    let items = app.parsed.blocks[0].list.as_ref().unwrap();
    assert_eq!(
        items.items.iter().map(|i| i.depth).collect::<Vec<_>>(),
        vec![0, 1]
    );

    app.update(Message::Indent { outdent: true }, &files);
    assert_eq!(app.document.text(), "> - 甲\n> - 乙\n");
}

/// 连续缩进多个有序项：序号要接着数（1、2），反缩进要都补回来（2、3）。
#[test]
fn multi_line_indent_renumbers_ordered_items_in_sequence() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "1. 甲\n2. 乙\n3. 丙\n");
    app.update(Message::SelectAll, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "1. 甲\n   1. 乙\n   2. 丙\n");
    app.update(Message::Indent { outdent: true }, &files);
    assert_eq!(app.document.text(), "1. 甲\n2. 乙\n3. 丙\n");
}

#[test]
fn multi_line_indent_is_one_undo_step() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n乙\n");
    app.update(Message::SelectAll, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(app.document.text(), "  甲\n  乙\n");
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), "甲\n乙\n", "一次撤销回到缩进前");
}

#[test]
fn tab_on_digit_continuation_keeps_the_text() {
    // 续行落在列表第二项里（第一项不会进缩进分支），`2026` 是正文不是序号
    let src = "1. 甲\n2. 乙\n   2026 年\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.find("2026").unwrap());
    app.update(Message::Indent { outdent: false }, &files);
    assert!(
        app.document.text().contains("2026"),
        "续行的年份不该被当成有序项序号改写：{:?}",
        app.document.text()
    );
}
