use super::*;

#[test]
fn copying_across_table_cells_yields_source_not_tsv() {
    // 跨格复制的决策依据：选区本来就落在源码上，复制直接给出那一段 Markdown，
    // 粘回去仍是表格。做 TSV 反而会让「粘回本编辑器」丢结构。
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    let start = stop_at(&app, TABLE.find('a').expect("样张里应有 a"));
    let end = stop_at(&app, TABLE.find('f').expect("样张里应有 f") + 1);
    app.update(
        Message::SetCaret {
            stop: start,
            extend: false,
        },
        &files,
    );
    app.update(
        Message::SetCaret {
            stop: end,
            extend: true,
        },
        &files,
    );
    let effects = app.update(Message::Copy, &files);
    let Some(Effect::Clipboard { text }) = effects.first() else {
        panic!("跨格选区应当产生一次剪贴板写入：{effects:?}");
    };
    // 从 `a` 选到 `f`：拿到的就是这段源码，行内格式与竖线原样保留
    assert!(
        text.contains("**b** | c |") && text.contains("| d | e | f"),
        "跨格复制给的是源码：{text:?}"
    );
    assert!(!text.contains('\t'), "不该改成制表符分隔：{text:?}");
}

#[test]
fn table_sort_compares_numbers_not_strings() {
    let mut files = InMemoryFileStore::default();
    let mut app = sortable_app(&mut files);
    sort_by_number_column(&mut app, &files, false);
    assert_eq!(
        app.document.text(),
        "| 名 | 数 |\n| --- | --- |\n| 丙 | 2 |\n| 丁 | 5 |\n| 甲 | 9 |\n| 乙 | 10 |\n",
        "数字列要按数值排：字符串序会把 10 排到 2 前面"
    );
}

#[test]
fn table_sort_descending_flips_the_order() {
    let mut files = InMemoryFileStore::default();
    let mut app = sortable_app(&mut files);
    sort_by_number_column(&mut app, &files, true);
    assert_eq!(
        app.document.text(),
        "| 名 | 数 |\n| --- | --- |\n| 乙 | 10 |\n| 甲 | 9 |\n| 丁 | 5 |\n| 丙 | 2 |\n",
        "降序之后仍是数值序，不是简单的行反转"
    );
}

#[test]
fn table_sort_keeps_header_and_is_one_undo_step() {
    let mut files = InMemoryFileStore::default();
    let mut app = sortable_app(&mut files);
    sort_by_number_column(&mut app, &files, false);
    let sorted = app.document.text();
    assert!(
        sorted.starts_with("| 名 | 数 |\n| --- | --- |\n"),
        "表头与分隔行不该动：{sorted}"
    );
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), SORTABLE, "一次撤销就该回到原样");
}

#[test]
fn table_sort_keeps_the_caret_on_its_own_row() {
    let mut files = InMemoryFileStore::default();
    let mut app = sortable_app(&mut files);
    sort_by_number_column(&mut app, &files, false);
    let text = app.document.text();
    let byte = app.layout.byte(app.selection.head).expect("光标应仍能找到");
    let start = text[..byte].rfind('\n').map_or(0, |index| index + 1);
    let end = text[byte..]
        .find('\n')
        .map_or(text.len(), |index| byte + index);
    assert!(
        text[start..end].contains("乙"),
        "光标应跟着原来那一行走，实际停在 {:?}",
        &text[start..end]
    );
}

#[test]
fn table_sort_falls_back_to_case_insensitive_text() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(
        &mut files,
        "| 名 |\n| --- |\n| beta |\n| Alpha |\n| gamma |\n",
    );
    let at = "| 名 |\n| --- |\n| beta |\n| Alpha |\n| gamma |\n"
        .find("beta")
        .expect("样张里应有 beta");
    click(&mut app, &files, at);
    app.update(Message::TableSortColumn { descending: false }, &files);
    assert_eq!(
        app.document.text(),
        "| 名 |\n| --- |\n| Alpha |\n| beta |\n| gamma |\n",
        "文字列按不区分大小写的字典序"
    );
}

#[test]
fn table_sort_does_nothing_with_a_single_data_row() {
    let src = "| 名 |\n| --- |\n| 甲 |\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.find("甲").expect("样张里应有甲"));
    let effects = app.update(Message::TableSortColumn { descending: false }, &files);
    assert!(effects.is_empty(), "只有一行数据时不该产生事务");
    assert_eq!(app.document.text(), src);
}

#[test]
fn table_tab_moves_to_next_cell() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 3);
    assert!(
        !app.update(Message::TableMoveCell { delta: 1 }, &files)
            .is_empty()
    );
    assert_eq!(caret_byte(&app), 8, "应落在中列内容起点");
}

#[test]
fn table_tab_wraps_to_next_row() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 15);
    app.update(Message::TableMoveCell { delta: 1 }, &files);
    assert_eq!(caret_byte(&app), 42, "行末 Tab 应接到下一行行首");
}

/// 表格不是首块时，`locate` 给的块内序号不等于全局停靠点。旧实现把它
/// 直接喂给 `DocumentLayout::byte`，Tab 会把光标拉回表格前面的段落。
#[test]
fn table_tab_works_when_the_table_is_not_the_first_block() {
    let mut files = InMemoryFileStore::default();
    let src = "前言\n\n| a | b |\n| --- | --- |\n| c | d |\n";
    let mut app = open(&mut files, src);
    let c = src.find("| c").expect("表格第二行") + 2;
    let d = src.find("| d").expect("d 单元格") + 2;
    click(&mut app, &files, c);
    assert_eq!(caret_byte(&app), c, "光标应停在 c 单元格");
    app.update(Message::TableMoveCell { delta: 1 }, &files);
    assert_eq!(caret_byte(&app), d, "Tab 应移到右边一格，而不是跳回前文");
}

#[test]
fn table_shift_tab_wraps_to_prev_row() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 42);
    app.update(Message::TableMoveCell { delta: -1 }, &files);
    assert_eq!(caret_byte(&app), 14, "行首 Shift+Tab 应回到上一行行末");
}

#[test]
fn table_insert_row_adds_a_row() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 3);
    app.update(Message::TableInsertRow { after: true }, &files);
    let src = app.document.text();
    assert_eq!(src.lines().count(), 5);
    let parsed = MarkdownParser::gfm().parse(&src);
    let grid = parsed.blocks[0].table.as_ref().unwrap();
    assert_eq!(grid.rows.len(), 4);
    assert!(grid.rows.iter().all(|r| r.cells.len() == 3));
    assert!(app.dirty);
}

#[test]
fn table_tab_then_insert_row() {
    let src = "# 甲\r\n\r\n正文\r\n\r\n| 甲 | 乙 |\r\n| --- | --- |\r\n| 丙 | 丁 |\r\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    let block_id = app
        .parsed
        .blocks
        .iter()
        .find(|b| b.table.is_some())
        .unwrap()
        .id;
    let byte = app.parsed.blocks[block_id.0]
        .table
        .as_ref()
        .unwrap()
        .caret_byte(&app.document.text(), 0, 0)
        .unwrap();
    click(&mut app, &files, byte);
    app.update(Message::TableMoveCell { delta: 1 }, &files);
    let effects = app.update(Message::TableInsertRow { after: true }, &files);
    assert!(!effects.is_empty(), "Tab 后插行不应是空操作");
    let grid = app
        .parsed
        .blocks
        .iter()
        .find(|b| b.table.is_some())
        .unwrap()
        .table
        .as_ref()
        .unwrap();
    assert_eq!(grid.rows.len(), 3, "{:?}", app.document.text());
}

/// 表格的结构字符（竖线、行尾换行、分隔行）不能被单次退格/Delete 抽掉：
/// 它们和 `**` 一样是折叠区间，但「整段删除」的规则套到表格上就是拆表。
#[test]
fn backspace_at_a_cell_start_does_not_merge_cells() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 8); // 中列内容起点
    let effects = app.update(Message::Backspace, &files);
    assert!(effects.is_empty(), "不该产生编辑");
    assert_eq!(app.document.text(), TABLE, "表格源码应原样保留");
    assert!(app.parsed.blocks[0].table.is_some(), "表格仍然应当是表格");
}

#[test]
fn delete_at_a_cell_end_does_not_swallow_the_delimiter_row() {
    let src = "| a | b |\n| --- | --- |\n| c | d |\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    // 最后一格内容之后：Delete 既不能吃掉竖线，也不能吃到分隔行
    click(&mut app, &files, src.find("| d").unwrap() - 1);
    let effects = app.update(Message::DeleteForward, &files);
    assert!(effects.is_empty(), "不该产生编辑");
    assert_eq!(app.document.text(), src);
    assert!(app.parsed.blocks[0].table.is_some());
}

/// 回归：`format!("|{}|", "  |".repeat(cols))` 每格自带收尾竖线，外层再包一个
/// 就多出来一根（两列 → `|  |  ||`）。列数必须和表头一致。
#[test]
fn inserted_row_has_the_same_column_count() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 15);
    app.update(Message::TableInsertRow { after: true }, &files);
    let src = app.document.text();
    let blank = src
        .lines()
        .find(|line| line.trim_matches(['|', ' ']).is_empty())
        .expect("应插入一行空行");
    assert_eq!(blank, "|  |  |  |", "空行应与三列表头同宽：{src:?}");
}

/// 回车在表格里的语义是「加一行」：插裸换行会把这一行劈成两行不完整的行，
/// 整张表立刻失效（`| \na | b |`），所以不能和代码块共用同一个分支。
#[test]
fn enter_in_a_cell_adds_a_row_instead_of_splitting_the_line() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 3);
    app.update(Message::Newline, &files);
    let src = app.document.text();
    assert!(
        app.parsed.blocks[0].table.is_some(),
        "回车之后仍应是表格：{src:?}"
    );
    let grid = app.parsed.blocks[0].table.as_ref().unwrap();
    assert_eq!(grid.rows.len(), 4, "应当多出一行：{src:?}");
    assert!(
        grid.rows.iter().all(|row| row.cells.len() == 3),
        "新行应与表头同宽：{src:?}"
    );
    // 光标跟着落到新行（而不是留在原来那一行）
    let blank_line = src
        .lines()
        .position(|line| line.trim_matches(['|', ' ']).is_empty())
        .expect("应有一行空行");
    let caret = caret_byte(&app);
    assert_eq!(
        src[..caret].matches('\n').count(),
        blank_line,
        "光标应落在新插入的空行上：{src:?}"
    );
}

#[test]
fn shift_enter_in_a_cell_does_nothing() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 3);
    let effects = app.update(Message::HardBreak, &files);
    assert!(effects.is_empty());
    assert_eq!(app.document.text(), TABLE);
}

#[test]
fn table_ops_on_selftest_fixture() {
    let src = std::fs::read_to_string("../../src-tauri/tests/fixtures/selftest.md").unwrap();
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, &src);
    // 模拟自检前序：编辑 → 全选剪切 → 撤销，之后再做表格操作
    app.update(
        Message::InsertText {
            text: "丙i".into()
        },
        &files,
    );
    app.update(Message::SelectAll, &files);
    app.update(Message::Cut, &files);
    app.update(Message::Undo, &files);
    let block_id = app
        .parsed
        .blocks
        .iter()
        .find(|b| b.table.is_some())
        .unwrap()
        .id;
    let byte = app.parsed.blocks[block_id.0]
        .table
        .as_ref()
        .unwrap()
        .caret_byte(&app.document.text(), 0, 0)
        .unwrap();
    click(&mut app, &files, byte);
    app.update(Message::TableMoveCell { delta: 1 }, &files);
    app.update(Message::TableInsertRow { after: true }, &files);
    let grid = app
        .parsed
        .blocks
        .iter()
        .find(|b| b.table.is_some())
        .unwrap()
        .table
        .as_ref()
        .unwrap();
    assert_eq!(grid.rows.len(), 3, "{:?}", app.document.text());
}

#[test]
fn table_insert_row_with_crlf() {
    let src = "# 标题\r\n\r\n| 甲 | 乙 |\r\n| --- | --- |\r\n| 丙 | 丁 |\r\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    let block_id = app
        .parsed
        .blocks
        .iter()
        .find(|b| b.table.is_some())
        .unwrap()
        .id;
    let byte = app.parsed.blocks[block_id.0]
        .table
        .as_ref()
        .unwrap()
        .caret_byte(&app.document.text(), 0, 0)
        .unwrap();
    click(&mut app, &files, byte);
    app.update(Message::TableInsertRow { after: true }, &files);
    let new_src = app.document.text();
    assert!(new_src.contains("|  |  |"), "{:?}", new_src);
}

#[test]
fn table_delete_row_removes_a_body_row() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 60);
    app.update(Message::TableDeleteRow, &files);
    let src = app.document.text();
    assert!(!src.contains("| d | e | f |"));
    assert!(src.contains("| a | **b** | c |"));
    assert_eq!(src.lines().count(), 3);
}

#[test]
fn table_delete_first_row_leaves_caret_in_remaining_data_row() {
    let src = "| a | b |\n| --- | --- |\n| c | d |\n| e | f |\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.find('c').unwrap());
    app.update(Message::TableDeleteRow, &files);
    assert_eq!(app.document.text(), "| a | b |\n| --- | --- |\n| e | f |\n");
    type_text(&mut app, &files, "X");
    assert_eq!(
        app.document.text(),
        "| a | b |\n| --- | --- |\n| Xe | f |\n",
        "删除首行数据行后光标应落在新的首行单元格内，而不是分隔行"
    );
}

#[test]
fn table_delete_only_row_keeps_caret_out_of_delimiter_row() {
    let src = "| a | b |\n| --- | --- |\n| c | d |\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.find('c').unwrap());
    app.update(Message::TableDeleteRow, &files);
    assert_eq!(app.document.text(), "| a | b |\n| --- | --- |\n");
    type_text(&mut app, &files, "X");
    assert_eq!(
        app.document.text(),
        "| Xa | b |\n| --- | --- |\n",
        "删掉唯一数据行后光标应回到表头，不能落进分隔行"
    );
}

#[test]
fn table_enter_at_end_without_trailing_newline_adds_row() {
    let src = "| a | b |\n| --- | --- |\n| c | d |";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.len());
    app.update(Message::Newline, &files);
    let now = app.document.text();
    assert_eq!(now, "| a | b |\n| --- | --- |\n| c | d |\n|  |  |");
    let grid = app.parsed.blocks[0].table.as_ref().expect("仍应是表格");
    assert_eq!(grid.rows.len(), 3);
    assert!(grid.rows.iter().all(|r| r.cells.len() == 2));
}

#[test]
fn table_delete_row_keeps_header_and_delimiter() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 3);
    let before = app.document.text().to_owned();
    assert!(app.update(Message::TableDeleteRow, &files).is_empty());
    assert_eq!(app.document.text().to_owned(), before);
}

#[test]
fn table_insert_column_updates_every_row() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 3);
    app.update(Message::TableInsertColumn { after: true }, &files);
    let src = app.document.text();
    let parsed = MarkdownParser::gfm().parse(&src);
    let grid = parsed.blocks[0].table.as_ref().unwrap();
    assert!(grid.rows.iter().all(|r| r.cells.len() == 4));
    // 分隔行也要多一格，否则 pulldown 不认这张表
    assert!(
        src.lines().nth(1).unwrap().matches('|').count() >= 5,
        "{src}"
    );
}

#[test]
fn table_delete_column_updates_every_row() {
    let mut files = InMemoryFileStore::default();
    let mut app = table_app(&mut files);
    click(&mut app, &files, 3);
    app.update(Message::TableDeleteColumn, &files);
    let src = app.document.text();
    let parsed = MarkdownParser::gfm().parse(&src);
    let grid = parsed.blocks[0].table.as_ref().unwrap();
    assert!(grid.rows.iter().all(|r| r.cells.len() == 2), "{src}");
    assert!(!src.contains("左"));
}

#[test]
fn table_ops_outside_table_are_noop() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "普通段落\n");
    let before = app.document.text().to_owned();
    for msg in [
        Message::TableMoveCell { delta: 1 },
        Message::TableInsertRow { after: true },
        Message::TableDeleteRow,
        Message::TableInsertColumn { after: true },
        Message::TableDeleteColumn,
    ] {
        assert!(app.update(msg, &files).is_empty());
    }
    assert_eq!(app.document.text().to_owned(), before);
}

/// 表格单元格里的 `\|` 是转义竖线，属于同一格。按裸 `|` 切分源码会把它当列边界，
/// 一次插列就能把整张表拆散（旧实现：`| x\|  |y | d |`）。
#[test]
fn table_column_ops_keep_escaped_pipe_inside_one_cell() {
    let src = "| a | b |\n| --- | --- |\n| x\\|y | d |\n";
    let at = src.find("x\\|y").expect("单元格") + 1;

    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    app.update(Message::Click { byte_offset: at }, &files);
    app.update(Message::TableInsertColumn { after: true }, &files);
    assert_eq!(
        app.document.text(),
        "| a |  | b |\n| --- | --- | --- |\n| x\\|y |  | d |\n"
    );
    // 光标落在新插入的那一格：空单元格必须能停光标，否则插出来的列没法输入
    let cell = app.caret_table_cell().expect("光标应仍在表格里");
    assert_eq!((cell.2, cell.3), (1, 1), "光标应停在第 1 个数据行的新列");

    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    app.update(Message::Click { byte_offset: at }, &files);
    app.update(Message::TableDeleteColumn, &files);
    assert_eq!(app.document.text(), "| b |\n| --- |\n| d |\n");
}

/// Tab 必须能进空单元格。投影里空格的整段都是折叠区间，补停靠点之前
/// 光标会吸附回左边的格子，表现为「Tab 卡住、后面几列都去不了」。
#[test]
fn tab_moves_into_an_empty_table_cell() {
    let src = "| a |  | b |\n| --- | --- | --- |\n| c | d | e |\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    let a = src.find("a |").expect("表头第一格");
    app.update(Message::Click { byte_offset: a }, &files);
    app.update(Message::TableMoveCell { delta: 1 }, &files);
    let cell = app.caret_table_cell().expect("光标应仍在表格里");
    assert_eq!(cell.3, 1, "Tab 应进入空单元格");
}

/// 列操作按单元格区间重拼，分隔行里的 `:---:` 对齐要原样保留。
#[test]
fn table_column_ops_preserve_column_alignment() {
    let src = "| a | b |\n| :--- | ---: |\n| c | d |\n";
    let at = src.find("c | d").expect("数据行") + 2;
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    app.update(Message::Click { byte_offset: at }, &files);
    app.update(Message::TableDeleteColumn, &files);
    assert_eq!(app.document.text(), "| b |\n| ---: |\n| d |\n");
}

#[test]
fn math_delimiters_collapse_on_backspace_like_code() {
    // 数学定界符与行内代码走同一套配对：删空内容后 `$` 也一起收掉
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "前$E=mc^2$后");
    // 只选中公式内容（byte 区间），标记留在原处
    app.update(
        Message::Select {
            anchor: 4,
            head: 10,
        },
        &files,
    );
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "前后");
}

/// 词首再按左移不能「空转」：原来会掉进块首标记里，视觉不动却换了位置。
#[test]
fn left_arrow_at_bold_head_does_not_enter_the_marker() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**很粗**");
    click(&mut app, &files, 2);
    let before = caret_byte(&app);
    app.update(
        Message::MoveCaret {
            delta: -1,
            extend: false,
        },
        &files,
    );
    assert_eq!(caret_byte(&app), before, "词首左移应当无动作，而不是进标记");
    // 并且此时 Delete 仍然是删字
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "**粗**");
}

#[test]
fn hard_break_splits_the_line_into_one_extra_column() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "ab");
    click(&mut app, &files, 1);
    app.update(Message::HardBreak, &files);
    assert_eq!(app.document.text(), "a\\\nb");
    // 反斜杠 + 换行合成一个 Break 片段：视觉上只占一列（一个 <br>）
    let block = &app.parsed.blocks[0];
    let brk = block
        .spans
        .iter()
        .find(|s| matches!(s.kind, markdown::SpanKind::Break { hard: true }))
        .expect("应产生硬换行片段");
    assert_eq!(brk.byte, 1..3);
    // 光标落在换行之后、b 之前
    assert_eq!(caret_byte(&app), 3);
}

#[test]
fn arrow_keys_cross_hidden_markers() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**a**");
    click(&mut app, &files, 0);
    let mut path = vec![caret_byte(&app)];
    for _ in 0..3 {
        app.update(
            Message::MoveCaret {
                delta: 1,
                extend: false,
            },
            &files,
        );
        path.push(caret_byte(&app));
    }
    // 块首点击已越过开头的 `**`（落在 2），之后每次 +1 站：2 -> 3 -> 5，末尾不越界
    assert_eq!(path, vec![2, 3, 5, 5]);
}

#[test]
fn shift_arrow_extends_selection() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙丙");
    click(&mut app, &files, 0);
    let effects = app.update(
        Message::MoveCaret {
            delta: 2,
            extend: true,
        },
        &files,
    );
    let Some(Effect::Selection { byte, .. }) = effects.last() else {
        panic!("Shift+方向键应产生选区");
    };
    assert_eq!(byte, &(0..6));
    assert_eq!(&app.document.text()[byte.clone()], "甲乙");
}

#[test]
fn multi_line_indent_skips_blank_lines_and_table_rows() {
    let mut files = InMemoryFileStore::default();
    let src = "甲\n\n| a | b |\n| --- | --- |\n| c | d |\n";
    let mut app = open(&mut files, src);
    app.update(Message::SelectAll, &files);
    app.update(Message::Indent { outdent: false }, &files);
    assert_eq!(
        app.document.text(),
        "  甲\n\n| a | b |\n| --- | --- |\n| c | d |\n",
        "空行与表格行不能动"
    );
}

#[test]
fn tab_inside_a_table_does_not_insert_spaces() {
    let mut files = InMemoryFileStore::default();
    let src = "| a | b |\n| --- | --- |\n| c | d |\n";
    let mut app = open(&mut files, src);
    click(&mut app, &files, 9);
    let effects = app.update(Message::Indent { outdent: false }, &files);
    assert!(effects.is_empty(), "表格里的 Tab 由宿主分流成跨格");
    assert_eq!(app.document.text(), src);
}

// ---- 回归：表格选区 / CRLF / 光标 ------------------------------------

#[test]
fn table_selection_backspace_keeps_structure() {
    let src = "| 甲 | 乙 |\n| --- | --- |\n| 丙 | 丁 |\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    // 从「甲」选到「乙」之后：跨过一根竖线
    app.update(
        Message::Select {
            anchor: src.find('甲').unwrap(),
            head: src.find('乙').unwrap() + '乙'.len_utf8(),
        },
        &files,
    );
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), src, "跨格选区的退格不能把表格拆成段落");
    assert!(
        app.parsed
            .blocks
            .iter()
            .any(|b| matches!(b.kind, BlockKind::Table)),
        "表格结构应完好"
    );
}

#[test]
fn table_selection_newline_keeps_structure() {
    let src = "| 甲 | 乙 |\n| --- | --- |\n| 丙 | 丁 |\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    app.update(
        Message::Select {
            anchor: src.find('甲').unwrap(),
            head: src.find('乙').unwrap() + '乙'.len_utf8(),
        },
        &files,
    );
    app.update(Message::Newline, &files);
    assert!(
        app.parsed
            .blocks
            .iter()
            .any(|b| matches!(b.kind, BlockKind::Table)),
        "回车不能把表格拆开：{:?}",
        app.document.text()
    );
}

#[test]
fn crlf_table_insert_column_keeps_delimiter_row() {
    let src = "| a | b |\r\n| --- | --- |\r\n| c | d |\r\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, 2); // 第一格 a
    app.update(Message::TableInsertColumn { after: true }, &files);
    let now = app.document.text();
    assert!(!now.contains("|\r|"), "分隔行里不该出现裸 \\r：{now:?}");
    assert!(
        app.parsed
            .blocks
            .iter()
            .any(|b| matches!(b.kind, BlockKind::Table)),
        "插列后仍应是表格：{now:?}"
    );
    assert_eq!(
        now.matches("\r\n").count(),
        src.matches("\r\n").count(),
        "行尾符应保持 CRLF：{now:?}"
    );
}

#[test]
fn table_newline_caret_lands_in_new_row() {
    let src = "| a | b |\n| --- | --- |\n| c | d |";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.find('d').unwrap());
    app.update(Message::Newline, &files);
    let now = app.document.text();
    let new_row = now.rfind("|  |  |").expect("应插入一行空行");
    let caret = caret_byte(&app);
    assert!(
        caret >= new_row,
        "回车后光标应落在新行里（{caret} < {new_row}）：{now:?}"
    );
}

#[test]
fn select_all_backspace_still_clears_a_table_document() {
    // 结构保护只拦「跨格误选」；整篇选中按退格是明确要清空，不能变成没反应
    let src = "| 甲 | 乙 |\n| --- | --- |\n| 丙 | 丁 |\n";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    app.update(Message::SelectAll, &files);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "");
}

#[test]
fn insert_table_produces_a_parsed_table() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "");
    app.update(
        Message::InsertBlock {
            kind: InsertKind::Table { rows: 3, cols: 3 },
        },
        &files,
    );
    let text = app.document.text();
    assert_eq!(
        text, "|  |  |  |\n| --- | --- | --- |\n|  |  |  |",
        "3 行 3 列（表头 + 分隔 + 一行空行）"
    );
    // 必须真的解析成表格：源码像表格但块类型不对，Tab 跨格与工具条都用不了
    assert!(
        app.parsed
            .blocks
            .iter()
            .any(|block| matches!(block.kind, BlockKind::Table)),
        "插入的源码应解析成 Table 块：{:?}",
        app.parsed
            .blocks
            .iter()
            .map(|block| &block.kind)
            .collect::<Vec<_>>()
    );
}
