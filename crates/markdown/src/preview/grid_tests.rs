use super::*;

const TABLE: &str = "| 左 | 中 | 右 |\n| :-- | :-: | --: |\n| a | **b** | c |\n| d | e | f |\n";

#[test]
fn footnote_frames_have_anchors_and_backlinks() {
    let src = "正文[^a]与[^a]。\n\n[^a]: 脚注内容。\n";
    let parsed = MarkdownParser::gfm().parse(src);
    let doc = DocumentLayout::build(src, &parsed);
    let html = block_frames(src, &parsed, &doc)
        .iter()
        .map(|f| f.html.as_str())
        .collect::<String>();
    assert!(html.contains("id=\"fn1\""), "{html}");
    assert_eq!(html.matches("data-fnref=\"1\"").count(), 8, "{html}");
    assert_eq!(html.matches("id=\"fnref1_").count(), 2, "{html}");
    assert_eq!(html.matches("data-fnback=\"1\"").count(), 2, "{html}");
}

#[test]
fn table_renders_as_grid_with_every_stop() {
    let parsed = MarkdownParser::gfm().parse(TABLE);
    let doc = DocumentLayout::build(TABLE, &parsed);
    let frames = block_frames(TABLE, &parsed, &doc);
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    let html = &frame.html;

    assert!(html.contains("<table class=\"md-table\">"));
    assert!(html.contains("<thead>"));
    assert!(html.contains("</thead><tbody>"));
    assert_eq!(html.matches("<th ").count(), 3, "表头三格");
    assert_eq!(html.matches("<td ").count(), 6, "正文两行各三格");
    assert!(html.contains("class=\"cell al\""), "左对齐");
    assert!(html.contains("class=\"cell ac\""), "居中");
    assert!(html.contains("class=\"cell ar\""), "右对齐");

    // 渲染前是线性停靠点表，渲染后一个都不能丢，否则页面定位不到光标
    for stop in frame.base..=frame.end {
        assert!(
            html.contains(&format!("data-b=\"{stop}\"")),
            "表格 HTML 缺少停靠点 {stop}"
        );
    }
}

#[test]
fn table_frame_bounds_match_layout() {
    let parsed = MarkdownParser::gfm().parse(TABLE);
    let doc = DocumentLayout::build(TABLE, &parsed);
    let frame = &block_frames(TABLE, &parsed, &doc)[0];
    let end = frame.base + doc.layout(parsed.blocks[0].id).unwrap().len() - 1;
    assert_eq!(frame.end, end);
}
