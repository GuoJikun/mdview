use super::*;

/// 光标停在分隔线右端停靠点（pt 的 end stop）时退格，必须整块删掉 `---`，
/// 而不是删掉它后面的换行、把分隔线和后一段并成一个段落（那样视觉上分隔线
/// 没消失、只是"挪下去了"）。
///
/// 分隔线的片段区间已经夹回块区间（`5..8`，不含行尾换行），删的时候由
/// `trailing_newline_end` 把那个换行一起吃掉，块才整块消失。
#[test]
fn backspace_at_rule_end_stop_removes_whole_rule() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n---\n\n乙");
    click(&mut app, &files, 6); // 点在 --- 中间，吸附到 rule 的 start stop
    app.update(
        Message::MoveCaret {
            delta: 1,
            extend: false,
        },
        &files,
    );
    assert_eq!(caret_byte(&app), 8, "右移一步应到 rule 的 end stop");
    app.update(Message::Backspace, &files);
    assert!(!app.document.text().contains("---"), "分隔线应整块消失");
    // 不能把 --- 当作行内原子并进后一段：解析结果里不应再有 rule 块
    assert!(
        app.parsed.blocks.iter().all(|b| b.kind != BlockKind::Rule),
        "分隔线不应被并进段落"
    );
    assert_eq!(app.parsed.blocks.len(), 2, "应回到前后两个段落");
}

#[test]
fn edit_updates_revision_and_html() {
    let (files, mut app) = fixture();
    let before = app.render_frame();
    let effects = app.update(
        Message::Edit {
            span: 0..0,
            insert: "> ".into(),
        },
        &files,
    );
    let after = app.render_frame();
    assert_eq!(after.revision, before.revision + 1);
    assert_ne!(after.html, before.html);
    assert!(after.html.contains("<blockquote>"));
    assert!(app.dirty);
    assert!(effects.iter().any(|e| matches!(e, Effect::Patch { .. })));

    let mut sink = CollectingSink::default();
    sink.render(&after);
    assert_eq!(sink.frames.len(), 1);
}

#[test]
fn typing_hash_does_not_flip_the_line_into_a_heading() {
    // 逐字输入 `#`：CommonMark 允许裸 `#` 成标题，但编辑器里那会先跳成 H1
    // 再在输入文字后掉回段落。空格才是「我要开始写标题」的信号。
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "");

    type_text(&mut app, &files, "#");
    assert_eq!(app.frames()[0].kind, "paragraph", "裸 # 不该升格为标题");
    assert!(
        !app.frames()[0].html.contains("class=\"mk\""),
        "# 必须看得见，不能被当成折叠标记"
    );

    type_text(&mut app, &files, " ");
    assert_eq!(app.frames()[0].kind, "heading", "敲了空格才是标题");

    type_text(&mut app, &files, "标题");
    assert_eq!(app.frames()[0].kind, "heading", "补内容之后不该退回段落");
}

#[test]
fn typing_inside_bold_stays_inside_the_markers() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**加粗**");
    click(&mut app, &files, 2);
    type_text(&mut app, &files, "很");
    assert_eq!(app.document.text(), "**很加粗**");
    // 光标必须留在闭合标记之前，否则下一个字会掉到加粗外面
    assert_eq!(caret_byte(&app), 5);
    let effects = app.update(Message::InsertText { text: "多".into() }, &files);
    assert_eq!(app.document.text(), "**很多加粗**");
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::MoveCursor { .. }))
    );
}

#[test]
fn backspace_deletes_previous_char_with_chinese() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "中文abc");
    click(&mut app, &files, 3); // 「中」之后
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "文abc");
    assert_eq!(caret_byte(&app), 0);
}

#[test]
fn backspace_inside_strong_removes_the_marker_pair() {
    // 光标停在「标记之后、文字之前」的双停靠点。纯字节删除会啃掉一个 `*`，
    // 留下可见的 `*粗**`；正确做法是把两头 `**` 一起抽掉。
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**粗**");
    click(&mut app, &files, 2);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "粗");
    assert_eq!(app.parsed.blocks[0].hidden, Vec::<Range<usize>>::new());
    // 光标落在词首，而不是跳到词尾
    assert_eq!(caret_byte(&app), 0);
    // 一次事务 = 一步撤销
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), "**粗**");
}

#[test]
fn backspace_at_bold_start_keeps_the_neighbours() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "请**粗**体");
    click(&mut app, &files, 5);
    app.update(Message::Backspace, &files);
    // 只去掉加粗，前后文一字不动
    assert_eq!(app.document.text(), "请粗体");
    assert_eq!(caret_byte(&app), 3);
}

#[test]
fn backspace_after_heading_prefix_removes_the_prefix() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "# 标题");
    click(&mut app, &files, 2);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "标题");
    assert_eq!(app.parsed.blocks[0].kind, BlockKind::Paragraph);
}

#[test]
fn delete_before_closing_marker_removes_the_pair() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**粗**");
    click(&mut app, &files, 5);
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "粗");
}

#[test]
fn backspace_on_last_visible_char_collapses_the_container() {
    // 删掉 `**粗**` 里唯一的字之后，源码会变成 `****`——pulldown 不再把
    // 它当容器，四个星号就成了可见文字。必须在那一次事务里连标记一起删。
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "正文**粗**");
    let after_char = "正文**粗".len();
    click(&mut app, &files, after_char);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "正文");
    // 一次撤销完整还原，不留「还原一半标记」的中间态
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), "正文**粗**");
}

#[test]
fn container_with_remaining_text_is_not_collapsed() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**粗体**");
    click(&mut app, &files, "**粗".len());
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "**体**");
}

#[test]
fn strikethrough_and_code_collapse_like_bold() {
    // 删除线、行内代码走的是同一套配对：删空内容后都会留下可见的标记
    for (source, deleted) in [("前~~删~~后", "前后"), ("前`用`后", "前后")] {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, source);
        // 光标停在内容最后一个字之后（汉字 3 字节）
        let after_char = source.find(['删', '用']).unwrap() + 3;
        click(&mut app, &files, after_char);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), deleted, "源码 {source}");
    }
}

#[test]
fn typing_inside_footnote_definition_edits_source() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "[^a]: 脚注内容。\n");
    // `[^a]: ` 是 6 字节，脚注 6 字节，光标落在「脚注」之后
    click(&mut app, &files, 12);
    type_text(&mut app, &files, "新");
    assert_eq!(app.document.text(), "[^a]: 脚注新内容。\n");
}

/// 词首的 Delete 必须删字，不能变成「整对去格式」。
///
/// 块首 `**` 的左右两端落在同一视觉列上，若两个停靠点都保留，
/// 光标可能停在标记内部，Delete 就把整对标记抽掉——用户看到的是
/// 「加粗没了、字还在」，与退格完全一样，而他想删的是第一个字。
#[test]
fn delete_at_bold_head_removes_first_char_not_formatting() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**很粗**");
    click(&mut app, &files, 2);
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "**粗**");
    // 光标留在词首，下一次 Delete 继续删下一个字
    assert_eq!(caret_byte(&app), 2);
}

/// 同一起点：退格仍是「去格式、留文字」，两条键位分工必须分开。
#[test]
fn backspace_at_bold_head_strips_the_pair_and_keeps_text() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**很粗**");
    click(&mut app, &files, 2);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "很粗");
    assert_eq!(caret_byte(&app), 0);
}

#[test]
fn delete_forward_on_last_visible_char_collapses_the_container() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**粗**");
    click(&mut app, &files, 2);
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "");
}

#[test]
fn nested_containers_collapse_in_one_go() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**a *b* c**");
    // 选中整段可见内容，外层加粗也应随之收起
    app.update(Message::Select { anchor: 2, head: 9 }, &files);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "");
}

#[test]
fn deletion_outside_any_container_is_unchanged() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "前缀 **粗** 后缀");
    let end = app.document.len_bytes();
    click(&mut app, &files, end);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "前缀 **粗** 后");
}

#[test]
fn backspace_on_image_removes_the_whole_syntax() {
    // 图片在源码里是 `![图](a.png)`，可见只有一个占位符；
    // 按字节退格会把 `)` 单独删掉，把链接写坏。
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "前![图](a.png)");
    let end = app.document.len_bytes();
    click(&mut app, &files, end);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "前");
}

#[test]
fn inline_image_mixed_with_text_is_atomic_when_deleted() {
    let src = "前![图](a.png)后";
    let img_end = 3 + "![图](a.png)".len();

    // 光标停在图片之后退格：整段图片源码一次删掉，前后文字保留
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, img_end);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "前后");

    // 光标停在图片之前 Delete：同样整段删掉
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, 3);
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "前后");

    // 选区覆盖行内图片：整体删除，不留下 `![` / `)` 残片
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    app.update(
        Message::Select {
            anchor: 3,
            head: img_end,
        },
        &files,
    );
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "前后");
}

#[test]
fn backspace_on_plain_text_is_unchanged() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "普通文字");
    click(&mut app, &files, 12);
    app.update(Message::Backspace, &files);
    assert_eq!(app.document.text(), "普通文");
}

#[test]
fn backspace_at_block_start_merges_paragraphs() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n乙");
    click(&mut app, &files, 5); // 「乙」之前
    app.update(Message::Backspace, &files);
    // 删掉的是空行里最后一个换行，两段合成一段
    assert_eq!(app.document.text(), "甲\n乙");
    assert_eq!(app.parsed.blocks.len(), 1);
}

#[test]
fn delete_forward_removes_next_char() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "abc");
    click(&mut app, &files, 0);
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "bc");
    assert_eq!(caret_byte(&app), 0);
}

/// 段末 Delete 一步把下一段接成同一行，而不是留下软换行。
#[test]
fn delete_at_block_end_joins_next_paragraph_into_one_line() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n乙");
    click(&mut app, &files, 3);
    assert_eq!(caret_byte(&app), 3, "光标应落在第一段末尾");
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "甲乙");
    assert_eq!(app.parsed.blocks.len(), 1, "应合成一个段落");
    assert_eq!(caret_byte(&app), 3, "光标留在接缝处");
}

/// 标题末尾 Delete 同理：内容接进标题，块类型不变。
#[test]
fn delete_at_heading_end_joins_the_next_paragraph() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "# 标题\n\n正文");
    click(&mut app, &files, 8);
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "# 标题正文");
    assert!(matches!(app.parsed.blocks[0].kind, BlockKind::Heading(1)));
}

/// 下一块是代码块时不合并：吞掉空行会让围栏和上一段粘在一起。
#[test]
fn delete_at_block_end_keeps_separator_before_code_block() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n```\nx\n```");
    click(&mut app, &files, 3);
    app.update(Message::DeleteForward, &files);
    // 空行是段落与围栏的分隔，删掉它围栏会并进段落
    assert_eq!(app.document.text(), "甲\n\n```\nx\n```");
    assert!(
        app.parsed
            .blocks
            .iter()
            .any(|block| matches!(block.kind, BlockKind::CodeBlock { .. })),
        "代码块必须还在"
    );
}

/// 多出来的空行（三行以上会产生空段落）是用户留的结构，Delete 只删一个字符。
#[test]
fn delete_at_block_end_leaves_extra_blank_lines_alone() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n\n\n乙");
    click(&mut app, &files, 3);
    app.update(Message::DeleteForward, &files);
    assert_eq!(app.document.text(), "甲\n\n\n乙");
}

#[test]
fn enter_splits_paragraph_and_lands_in_empty_one() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "abc");
    click(&mut app, &files, 3);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "abc\n\n");
    assert_eq!(app.parsed.blocks.len(), 2, "末尾应出现空段落");
    assert_eq!(app.layout.locate(app.selection.head).unwrap().0.0, 1);
    // 继续打字应写进新段落，而不是接在上一段行尾
    type_text(&mut app, &files, "d");
    assert_eq!(app.document.text(), "abc\n\nd");
}

#[test]
fn enter_twice_below_a_blank_line_keeps_an_empty_paragraph() {
    // 列表下面还有正文：连按两次回车必须**开出新的一行**，光标停在那行上，
    // 而不是吸附到「正文」的行首（空行不属于任何块，删掉标记就无处可停）
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲\n- 乙\n\n正文\n");
    click(&mut app, &files, 11);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "- 甲\n- 乙\n- \n\n正文\n");
    app.update(Message::Newline, &files);
    // 三行空行：首尾两行是分隔，中间那行是空段落
    assert_eq!(app.document.text(), "- 甲\n- 乙\n\n\n\n正文\n");
    let (block, stop) = app.layout.locate(app.selection.head).unwrap();
    assert_eq!(stop, 0);
    assert_eq!(
        app.parsed.blocks[block.0].byte,
        13..13,
        "光标没停在空段落里"
    );

    // 敲第一个字：必须自成一派，不能粘到列表最后一项或下一段身上
    type_text(&mut app, &files, "丙");
    assert_eq!(app.document.text(), "- 甲\n- 乙\n\n丙\n\n正文\n");
    assert_eq!(app.frames()[1].kind, "paragraph");
}

#[test]
fn enter_in_empty_paragraph_advances_one_line() {
    // 空段落下面本来就有一行分隔，再插两个换行会一次多出两行（像在跳行）
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "- 甲\n- 乙\n\n正文\n");
    click(&mut app, &files, 11);
    app.update(Message::Newline, &files);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "- 甲\n- 乙\n\n\n\n正文\n");
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "- 甲\n- 乙\n\n\n\n\n正文\n");
    let (block, _) = app.layout.locate(app.selection.head).unwrap();
    assert!(
        app.parsed.blocks[block.0].byte.is_empty(),
        "回车之后光标应当还在空段落里"
    );
}

#[test]
fn enter_continues_blockquote() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "> 引用");
    let end = app.document.len_bytes();
    click(&mut app, &files, end);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "> 引用\n> ");
}

#[test]
fn enter_in_code_block_inserts_single_newline() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "```\nab\n```");
    click(&mut app, &files, 6);
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "```\nab\n\n```");
}

#[test]
fn composition_swallows_typing_and_commits_once() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "正文");
    click(&mut app, &files, 0);

    assert!(app.update(Message::CompositionStart, &files).is_empty());
    // 组合期间的输入一律吞掉，否则会和 preedit 双重插入
    assert!(
        app.update(Message::InsertText { text: "x".into() }, &files)
            .is_empty()
    );
    assert_eq!(app.document.text(), "正文");

    app.update(
        Message::CompositionCommit {
            text: "你好".into(),
        },
        &files,
    );
    assert_eq!(app.document.text(), "你好正文");
    assert!(!app.composing);
    // 一次组合 = 一步撤销
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), "正文");
}

#[test]
fn composition_cancel_releases_the_suspended_state() {
    // 取消候选（Esc / 失焦）不发这一条，内核就永远停在 composing，
    // 之后所有输入被静默吞掉——用户视角是「编辑器死了」。
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "正文");
    click(&mut app, &files, 0);

    app.update(Message::CompositionStart, &files);
    assert!(app.composing);
    app.update(Message::CompositionCancel, &files);
    assert!(!app.composing);

    app.update(Message::InsertText { text: "甲".into() }, &files);
    assert_eq!(app.document.text(), "甲正文");
}

#[test]
fn patch_rewrites_only_the_edited_block() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n乙\n\n丙\n");
    // 等长替换：块内停靠点数量不变，后续块序号也不变，理想情况下只换中间那块
    app.update(Message::Select { anchor: 5, head: 8 }, &files);
    let effects = app.update(Message::InsertText { text: "丁".into() }, &files);
    let Some(Effect::Patch { patch, .. }) =
        effects.iter().find(|e| matches!(e, Effect::Patch { .. }))
    else {
        panic!("编辑必须产出增量帧");
    };
    assert_eq!(patch.replace, 1..2, "只应替换第 2 块");
    assert!(patch.html.contains("丁"));
    assert_eq!(patch.old_len, patch.new_len);
}

#[test]
fn patch_covers_tail_when_stop_indices_shift() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n乙\n\n丙\n");
    app.update(Message::Select { anchor: 5, head: 8 }, &files);
    let effects = app.update(
        Message::InsertText {
            text: "丁戊".into(),
        },
        &files,
    );
    let Some(Effect::Patch { patch, .. }) =
        effects.iter().find(|e| matches!(e, Effect::Patch { .. }))
    else {
        panic!("编辑必须产出增量帧");
    };
    // 停靠点总数变了，后续块的 data-b 全部平移，必须连尾部一起替换
    assert_eq!(patch.replace, 1..3);
}

#[test]
fn empty_document_accepts_first_keystroke() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "");
    assert_eq!(app.layout.stops(), 1, "空文档也要有一个可落光标的段落");
    type_text(&mut app, &files, "首");
    assert_eq!(app.document.text(), "首");
    assert_eq!(caret_byte(&app), 3);
}

#[test]
fn word_count_ignores_markup_and_whitespace() {
    let mut files = InMemoryFileStore::default();
    let app = open(&mut files, "# 标题\n\n**粗体** 与 `代码`\n\n- 甲\n- 乙");
    // 标题 2 + 粗体 2 + 与 1 + 代码 2 + 列表 2 = 9
    assert_eq!(app.word_count(), 9);
}

#[test]
fn word_count_counts_image_alt_but_not_rules() {
    let mut files = InMemoryFileStore::default();
    let app = open(&mut files, "![示意图](a.png)\n\n---");
    assert_eq!(app.word_count(), 3, "只数 alt 文本，分隔线不计");
}

#[test]
fn crlf_backspace_removes_whole_line_break() {
    let src = "甲\r\n\r\n乙";
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.find('乙').unwrap());
    app.update(Message::Backspace, &files);
    assert_eq!(
        app.document.text(),
        "甲\r\n乙",
        "CRLF 的换行是一个整体，不能留下裸 \\r"
    );
}

#[test]
fn enter_on_trailing_empty_paragraph_adds_one_newline() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "abc");
    click(&mut app, &files, 3); // 文末
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "abc\n\n");
    app.update(Message::Newline, &files);
    assert_eq!(
        app.document.text(),
        "abc\n\n\n",
        "光标已经在空行上，回车只该多一个换行"
    );
}
