use super::*;

#[test]
fn preview_click_converts_byte_to_char_offset() {
    let (files, mut app) = fixture();
    // "正文内容" 前有 "# 标题\n\n" = 2 + 6 + 2 = 10 bytes，且均为多字节字符。
    let byte_offset = app.parsed.blocks[1].byte.start;
    let effects = app.update(Message::Click { byte_offset }, &files);
    assert_eq!(
        effects,
        vec![Effect::MoveCursor {
            stop: app
                .layout
                .stop_at_byte(byte_offset, Gravity::Upstream)
                .unwrap(),
            char_offset: app.document.byte_to_char(byte_offset),
            block: Some(1),
            visual: Some(0),
        }]
    );
    assert!(app.document.byte_to_char(byte_offset) < byte_offset);
}

#[test]
fn click_inside_marker_snaps_out_of_it() {
    let mut files = InMemoryFileStore::default();
    files.insert("a.md", "**加粗**\n");
    let mut app = AppState::open("**加粗**\n", Some(PathBuf::from("a.md")), &files);
    // byte 1 落在开头的 `**` 中间
    let effects = app.update(Message::Click { byte_offset: 1 }, &files);
    let Effect::MoveCursor { char_offset, .. } = effects[0] else {
        panic!("应产生移动光标效果");
    };
    // 吸附到「加」之前，也就是 char 2
    assert_eq!(char_offset, 2);
}

#[test]
fn selection_spans_blocks_and_keeps_blank_line() {
    let (files, mut app) = fixture();
    let source = app.document.text();
    let effects = app.update(
        Message::Select {
            anchor: 5,
            head: app.parsed.blocks[1].byte.start + 6,
        },
        &files,
    );
    let Some(Effect::Selection { byte, blocks }) = effects.first() else {
        panic!("应产生选区效果");
    };
    assert_eq!(blocks, &vec![0, 1]);
    // 选区包含块间空行，否则复制出来会把两段粘在一起
    assert_eq!(&source[byte.clone()], "题\n\n正文");
}

#[test]
fn select_all_covers_the_whole_document() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n乙");
    let effects = app.update(Message::SelectAll, &files);
    let Some(Effect::Selection { byte, blocks }) = effects.first() else {
        panic!("全选应产生选区效果");
    };
    assert_eq!(byte, &(0..app.document.len_bytes()));
    assert_eq!(blocks, &vec![0, 1]);
    // 光标落在文首（= 全选后开始替换的位置），锚点在文末
    assert_eq!(app.selection.head, 0);
    // 全选不额外报光标：落点是从 head 推出来的，不需要第二条消息
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::MoveCursor { .. }))
    );

    // 选中之后打字就是整体替换
    type_text(&mut app, &files, "新");
    assert_eq!(app.document.text(), "新");
}

/// 块首折叠标记左边没有停靠点，全选的停靠点区间从 `# ` 之后才开始。
/// 输入若照着停靠点区间替换，整篇重写会剩下半个标记（`# 标题` → `# 新`）。
#[test]
fn select_all_then_typing_leaves_no_leading_marker() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "# 标题\n\n正文\n");
    app.update(Message::SelectAll, &files);
    type_text(&mut app, &files, "新");
    assert_eq!(app.document.text(), "新");
}

#[test]
fn select_all_then_backspace_clears_the_whole_document() {
    assert_eq!(
        after_select_all("# 标题\n\n正文\n", Message::Backspace),
        "",
        "退格应清空整篇，而不是留下 `# `"
    );
    assert_eq!(after_select_all("- 甲\n- 乙\n", Message::Backspace), "");
}

#[test]
fn select_all_then_forward_delete_clears_the_whole_document() {
    assert_eq!(
        after_select_all("# 标题\n\n正文\n", Message::DeleteForward),
        ""
    );
    assert_eq!(after_select_all("- 甲\n- 乙\n", Message::DeleteForward), "");
}

#[test]
fn select_all_then_enter_replaces_the_whole_document() {
    assert_eq!(
        after_select_all("# 标题\n\n正文\n", Message::Newline),
        "\n\n"
    );
    assert_eq!(
        after_select_all("# 标题\n\n正文\n", Message::HardBreak),
        "\\\n"
    );
}

#[test]
fn select_all_copies_the_whole_file_including_leading_markers() {
    // 块首折叠标记左边没有停靠点（硬约束 13），按停靠点取源码会漏掉 `# `；
    // 全选必须补回来，否则「全选→复制→粘贴到别处」会丢掉第一行的标题级别
    let (files, mut app) = fixture();
    let source = app.document.text();
    app.update(Message::SelectAll, &files);
    let effects = app.update(Message::Copy, &files);
    assert_eq!(
        effects,
        vec![Effect::Clipboard {
            text: source.clone()
        }]
    );
    assert!(source.starts_with("# "), "夹具本身应当以标题开头");
}

#[test]
fn cut_all_empties_the_document_in_one_step() {
    let (files, mut app) = fixture();
    let source = app.document.text();
    app.update(Message::SelectAll, &files);
    let effects = app.update(Message::Cut, &files);
    assert_eq!(app.document.text(), "");
    let Some(Effect::Clipboard { text }) = effects.last() else {
        panic!("剪切必须交出被删的文本");
    };
    assert_eq!(text, &source);
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), source);
}

#[test]
fn select_all_on_empty_document_stays_collapsed() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "");
    assert!(app.update(Message::SelectAll, &files).is_empty());
    assert!(app.selection.is_collapsed());
}

#[test]
fn copy_hands_out_the_source_not_the_visible_text() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲甲\n\n乙乙");
    // 跨块选中：源码里两段之间是空行，视图里只是一个块间距。
    // 复制出去必须是前者，否则粘到别处两段就粘成一段了
    let effects = app.update(
        Message::Select {
            anchor: 0,
            head: 11,
        },
        &files,
    );
    assert!(matches!(effects.first(), Some(Effect::Selection { .. })));

    let effects = app.update(Message::Copy, &files);
    assert_eq!(
        effects,
        vec![Effect::Clipboard {
            text: "甲甲\n\n乙".into()
        }]
    );
    assert_eq!(app.document.text(), "甲甲\n\n乙乙", "复制不该改动文档");
}

#[test]
fn copy_without_selection_does_nothing() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙");
    click(&mut app, &files, 3);
    assert!(app.update(Message::Copy, &files).is_empty());
    assert!(app.update(Message::Cut, &files).is_empty());
    assert_eq!(app.document.text(), "甲乙");
}

#[test]
fn cut_deletes_the_selection_and_reports_it_once() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙丙");
    app.update(Message::Select { anchor: 3, head: 6 }, &files);
    let effects = app.update(Message::Cut, &files);
    assert_eq!(app.document.text(), "甲丙");
    assert!(effects.iter().any(|e| matches!(e, Effect::Patch { .. })));
    let Some(Effect::Clipboard { text }) = effects.last() else {
        panic!("剪切必须交出被删的文本");
    };
    assert_eq!(text, "乙");
    // 剪掉之后不该留下选区，光标就停在缺口上
    assert!(app.selection.is_collapsed());
    assert_eq!(caret_byte(&app), 3);

    // 一次撤销就能整体回来（删除与复制共用一步事务）
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), "甲乙丙");
}

#[test]
fn cut_does_not_leave_an_empty_marker_shell() {
    // 选中 `**粗**` 里的「粗」再剪切：只删字会留下字面的 `****`，
    // 重解析之后配对信息就没了，所以删除走退格那条前置扩展
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**粗**");
    app.update(Message::Select { anchor: 2, head: 5 }, &files);
    let effects = app.update(Message::Cut, &files);
    let Some(Effect::Clipboard { text }) = effects.last() else {
        panic!("剪切必须交出被删的文本");
    };
    assert_eq!(text, "粗", "剪贴板里只放用户选中的那一段");
    assert_eq!(app.document.text(), "", "空容器的标记要一起收走");
}

// ---- 编辑闭环 -------------------------------------------------------

#[test]
fn insert_text_advances_caret_after_the_new_char() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "正文");
    click(&mut app, &files, 0);
    type_text(&mut app, &files, "新");
    assert_eq!(app.document.text(), "新正文");
    assert_eq!(caret_byte(&app), 3, "光标应落在新字之后");
}

#[test]
fn selection_covering_container_content_collapses_it() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲**粗**乙");
    // 只选中内容，标记留在原处
    app.update(Message::Select { anchor: 5, head: 8 }, &files);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "甲乙");
}

#[test]
fn selection_touching_half_a_marker_expands_to_the_whole_pair() {
    // 选区从内容末尾切进闭合标记一个字节：不扩就是 `**` 被削成 `*`
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲**粗**乙");
    app.update(Message::Select { anchor: 5, head: 9 }, &files);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "甲乙");
}

/// 输入第二个 `*` 时自动补闭合的 `**`，光标落在中间。
#[test]
fn cross_block_selection_removes_touched_markers_without_dangling() {
    let mut files = InMemoryFileStore::default();
    let src = "**粗体**\n\n段落";
    let mut app = open(&mut files, src);
    let para = src.find("段落").unwrap();
    app.update(
        Message::Select {
            anchor: 2,
            head: para + 3,
        },
        &files,
    );
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "落", "跨块删除不应留下孤立的 `**`");
}

#[test]
fn cross_block_selection_preserves_inline_markers_at_block_boundary() {
    let mut files = InMemoryFileStore::default();
    let src = "前**粗体**后";
    let mut app = open(&mut files, src);
    // 选区终点停在粗体内容开头：源区间包含隐藏的起始 `**`，但它不属于可见选区
    app.update(Message::Select { anchor: 0, head: 6 }, &files);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "**粗体**后");

    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    app.update(Message::Select { anchor: 0, head: 6 }, &files);
    type_text(&mut app, &files, "X");
    assert_eq!(app.document.text(), "X**粗体**后");
}

#[test]
fn cross_block_cut_and_typing_keep_source_valid() {
    let mut files = InMemoryFileStore::default();
    let src = "甲\n\n**粗体**\n\n乙";
    let mut app = open(&mut files, src);
    let start = src.find("粗体").unwrap();
    let end = src.len();
    app.update(
        Message::Select {
            anchor: start,
            head: end,
        },
        &files,
    );
    let effects = app.update(Message::Cut, &files);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::Clipboard { .. }))
    );
    assert_eq!(app.document.text(), "甲\n\n");
    assert!(!app.document.text().contains("**"));

    let mut files = InMemoryFileStore::default();
    let src = "前**粗体**\n\n后";
    let mut app = open(&mut files, src);
    let start = 3;
    let end = src.find("后").unwrap() + 3;
    app.update(
        Message::Select {
            anchor: start,
            head: end,
        },
        &files,
    );
    type_text(&mut app, &files, "X");
    assert_eq!(app.document.text(), "前X");
}

#[test]
fn typing_replaces_selection() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙丙");
    app.update(Message::Select { anchor: 3, head: 6 }, &files);
    type_text(&mut app, &files, "丁");
    // 只替换选中的「乙」，前后字保留
    assert_eq!(app.document.text(), "甲丁丙");
    assert_eq!(caret_byte(&app), 6);
}

#[test]
fn undo_after_typing_restores_text_and_caret() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "abc");
    click(&mut app, &files, 3);
    type_text(&mut app, &files, "d");
    assert_eq!(app.document.text(), "abcd");
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), "abc");
    assert!(app.selection.head < app.layout.stops());
}
