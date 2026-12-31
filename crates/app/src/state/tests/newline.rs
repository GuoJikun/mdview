use super::*;

#[test]
fn enter_at_soft_line_end_adds_line_below_instead_of_entering_next_block() {
    let mut files = InMemoryFileStore::default();
    let src = "第一行\n第二行\n\n段落";
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.find('\n').unwrap());
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "第一行\n\n\n\n第二行\n\n段落");
    let (block, stop) = app.layout.locate(app.selection.head).unwrap();
    assert_eq!(block.0, 1, "光标应停在新插入的空段落里");
    assert_eq!(stop, 0);
    assert!(app.parsed.blocks[1].byte.is_empty());
    type_text(&mut app, &files, "新");
    assert_eq!(app.document.text(), "第一行\n\n新\n\n第二行\n\n段落");
}

#[test]
fn enter_at_line_end_after_inline_closing_marker_keeps_markup() {
    for (src, expected, typed) in [
        (
            "**粗体**\n\n下一段",
            "**粗体**\n\n\n\n下一段",
            "**粗体**\n\nX\n\n下一段",
        ),
        (
            "`code`\n\nnext",
            "`code`\n\n\n\nnext",
            "`code`\n\nX\n\nnext",
        ),
        (
            "[文字](https://x)\n\nnext",
            "[文字](https://x)\n\n\n\nnext",
            "[文字](https://x)\n\nX\n\nnext",
        ),
    ] {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        let end = if let Some(pos) = src.find("**\n") {
            pos
        } else if src.starts_with('`') {
            src.find('`').unwrap() + 1 + "code".len()
        } else {
            1 + "文字".len()
        };
        click(&mut app, &files, end);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), expected, "{src}");
        let (block, stop) = app.layout.locate(app.selection.head).unwrap();
        assert_eq!((block.0, stop), (1, 0), "{src}");
        type_text(&mut app, &files, "X");
        assert_eq!(app.document.text(), typed, "{src}");
    }
}

#[test]
fn enter_at_end_of_list_item_with_bold_keeps_marker_on_current_line() {
    let mut files = InMemoryFileStore::default();
    let src = "- **项**\n\n段落";
    let mut app = open(&mut files, src);
    click(&mut app, &files, src.find("**\n").unwrap());
    app.update(Message::Newline, &files);
    assert_eq!(app.document.text(), "- **项**\n- \n\n段落");
    type_text(&mut app, &files, "X");
    assert_eq!(app.document.text(), "- **项**\n- X\n\n段落");
}
