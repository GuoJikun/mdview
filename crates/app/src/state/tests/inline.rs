use super::*;

#[test]
fn edit_link_rewrites_url_and_keeps_the_label() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "见[官网](https://a.example)结束");
    click(&mut app, &files, 4); // 点在「官」上
    let stop = app.selection.head;
    app.update(
        Message::EditLink {
            stop,
            url: Some("https://b.example".into()),
            text: None,
            remove: false,
        },
        &files,
    );
    assert_eq!(app.document.text(), "见[官网](https://b.example)结束");
}

#[test]
fn edit_link_can_replace_the_label_and_unlink() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "[旧](a.md) 后");
    click(&mut app, &files, 1); // 点在「旧」上
    let stop = app.selection.head;
    app.update(
        Message::EditLink {
            stop,
            url: None,
            text: Some("新".into()),
            remove: false,
        },
        &files,
    );
    assert_eq!(app.document.text(), "[新](a.md) 后");

    let stop = app.selection.head;
    app.update(
        Message::EditLink {
            stop,
            url: None,
            text: None,
            remove: true,
        },
        &files,
    );
    assert_eq!(app.document.text(), "新 后", "删除链接应保留文字");
}

#[test]
fn edit_image_rewrites_alt_and_url_and_can_remove() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "![旧图](a.png)");
    let stop = app.selection.head; // 文档开头就是图片原子
    app.update(
        Message::EditLink {
            stop,
            url: Some("b.png".into()),
            text: Some("新图".into()),
            remove: false,
        },
        &files,
    );
    assert_eq!(app.document.text(), "![新图](b.png)");

    let stop = app.selection.head;
    app.update(
        Message::EditLink {
            stop,
            url: None,
            text: None,
            remove: true,
        },
        &files,
    );
    assert_eq!(app.document.text(), "", "删除图片应整段移除");
}

#[test]
fn edit_link_wraps_urls_with_spaces() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "[甲](a.md)");
    click(&mut app, &files, 1);
    let stop = app.selection.head;
    app.update(
        Message::EditLink {
            stop,
            url: Some("my file.md".into()),
            text: None,
            remove: false,
        },
        &files,
    );
    assert_eq!(app.document.text(), "[甲](<my file.md>)");
}

#[test]
fn analyze_line_recognises_markers() {
    let info = analyze_line("- 甲").expect("应识别无序列表");
    assert_eq!(info.repeat, "- ");
    assert!(!info.empty_item);

    let info = analyze_line("1. 甲").expect("应识别有序列表");
    assert_eq!(info.repeat, "2. ");

    let info = analyze_line("- ").expect("应识别空项");
    assert!(info.empty_item);

    let info = analyze_line("> 引用").expect("应识别引用");
    assert_eq!(info.repeat, "> ");

    let info = analyze_line("  * 甲").expect("应保留缩进");
    assert_eq!(info.repeat, "  * ");

    assert!(analyze_line("普通段落").is_none());
    assert!(
        analyze_line("2026 年").is_none(),
        "数字后没跟 . 或 ) 不算列表"
    );
}

// ---- 行内格式 -------------------------------------------------------

#[test]
fn toggle_inline_wraps_selection_and_unwraps_on_second_press() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙丙");
    // 选中「乙丙」（每个汉字 3 字节）
    app.update(Message::Select { anchor: 3, head: 9 }, &files);
    app.update(
        Message::ToggleInline {
            kind: InlineKind::Strong,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲**乙丙**");
    assert_eq!(
        app.selection_text().as_deref(),
        Some("乙丙"),
        "加粗后选区应仍盖住原文，而不是连标记一起选中"
    );
    // 再按一次：选区还在原内容上，应该摘掉标记而不是再包一层
    app.update(
        Message::ToggleInline {
            kind: InlineKind::Strong,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲乙丙");
}

#[test]
fn toggle_inline_at_caret_inserts_placeholder_and_selects_it() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙");
    click(&mut app, &files, 3); // 「甲」之后
    app.update(
        Message::ToggleInline {
            kind: InlineKind::Strong,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲**粗体**乙");
    assert_eq!(
        app.selection_text().as_deref(),
        Some("粗体"),
        "占位文字必须被选中，接着打字才是替换而不是往后追加"
    );
    type_text(&mut app, &files, "实心");
    assert_eq!(app.document.text(), "甲**实心**乙");
}

#[test]
fn toggle_inline_on_formatted_word_removes_the_markers() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "**粗**");
    click(&mut app, &files, 4); // 落在「粗」里
    app.update(
        Message::ToggleInline {
            kind: InlineKind::Strong,
        },
        &files,
    );
    assert_eq!(app.document.text(), "粗");
}

#[test]
fn toggle_inline_does_not_confuse_emphasis_with_strong() {
    // `*斜*` 里按加粗：斜体标记不能被动到，也不能在词首写出歧义结构
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "*斜*");
    click(&mut app, &files, 2);
    app.update(
        Message::ToggleInline {
            kind: InlineKind::Strong,
        },
        &files,
    );
    assert_eq!(
        app.document.text(),
        "*斜*",
        "在斜体里按加粗应该没反应，而不是写出 `***粗体**斜*` 这种歧义结构"
    );
}

#[test]
fn toggle_inline_refuses_cross_block_selection() {
    // `**` 跨过段落边界会把两段并成一行，语义直接变了——宁可不响应
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n乙");
    app.update(Message::Select { anchor: 0, head: 7 }, &files);
    app.update(
        Message::ToggleInline {
            kind: InlineKind::Strong,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲\n\n乙");
}

#[test]
fn toggle_inline_undoes_in_one_step() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙");
    app.update(Message::Select { anchor: 0, head: 3 }, &files);
    app.update(
        Message::ToggleInline {
            kind: InlineKind::Code,
        },
        &files,
    );
    assert_eq!(app.document.text(), "`甲`乙");
    app.update(Message::Undo, &files);
    assert_eq!(app.document.text(), "甲乙", "一次撤销就该回到加标记之前");
}

// ---- 插入 -----------------------------------------------------------

#[test]
fn insert_link_at_caret_writes_markdown() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲乙");
    click(&mut app, &files, 3);
    app.update(
        Message::InsertLink {
            url: "https://example.com".to_owned(),
            text: Some("示例".to_owned()),
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲[示例](https://example.com)乙");
    // 光标落在链接之后：接着打字是续写而不是掉进方括号里
    assert_eq!(caret_byte(&app), "甲[示例](https://example.com)".len());
}

#[test]
fn insert_link_uses_selection_as_label() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲文字乙");
    app.update(Message::Select { anchor: 3, head: 9 }, &files);
    app.update(
        Message::InsertLink {
            url: "https://example.com".to_owned(),
            text: None,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲[文字](https://example.com)乙");
}

#[test]
fn insert_link_refuses_cross_block_selection() {
    // 方括号跨段落会把两段并进一个链接，语义直接变了——宁可不响应
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\n\n乙");
    app.update(Message::Select { anchor: 0, head: 7 }, &files);
    app.update(
        Message::InsertLink {
            url: "https://example.com".to_owned(),
            text: None,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲\n\n乙");
}

#[test]
fn insert_image_writes_markdown_and_selects_nothing() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲");
    click(&mut app, &files, 3);
    app.update(
        Message::InsertImage {
            src: "assets/图.png".to_owned(),
            alt: None,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲![](assets/图.png)");
}

#[test]
fn insert_block_after_paragraph_keeps_them_apart() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲");
    click(&mut app, &files, 3);
    app.update(
        Message::InsertBlock {
            kind: InsertKind::ThematicBreak,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲\n\n---\n");
    let kinds: Vec<_> = app.parsed.blocks.iter().map(|b| &b.kind).collect();
    assert!(
        kinds.iter().any(|kind| matches!(kind, BlockKind::Rule)),
        "分隔线应该单独成块：{kinds:?}"
    );
}

#[test]
fn insert_code_block_puts_the_caret_inside_the_fence() {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "");
    app.update(
        Message::InsertBlock {
            kind: InsertKind::CodeBlock,
        },
        &files,
    );
    assert_eq!(app.document.text(), "```\n\n```");
    assert_eq!(caret_byte(&app), 4, "光标应落在围栏中间那行");
    type_text(&mut app, &files, "let x = 1;");
    assert_eq!(app.document.text(), "```\nlet x = 1;\n```");
}

#[test]
fn insert_block_follows_crlf_documents() {
    // 整块插入必须沿用文档的行尾符，不能把 CRLF 文件悄悄改成 LF
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, "甲\r\n");
    click(&mut app, &files, 3);
    app.update(
        Message::InsertBlock {
            kind: InsertKind::ThematicBreak,
        },
        &files,
    );
    assert_eq!(app.document.text(), "甲\r\n\r\n---\r\n");
}
