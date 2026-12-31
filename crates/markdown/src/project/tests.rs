use super::*;
use crate::block::item_marker;

fn hidden_text(src: &str) -> Vec<String> {
    parse(src, MarkdownParser::gfm().options())
        .blocks
        .iter()
        .flat_map(|b| b.hidden.iter().map(|r| src[r.clone()].to_owned()))
        .collect()
}

fn first_block(src: &str) -> Block {
    parse(src, MarkdownParser::gfm().options())
        .blocks
        .into_iter()
        .next()
        .expect("至少一个块")
}

const TABLE: &str = "| 左 | 中 | 右 |\n| :-- | :-: | --: |\n| a | **b** | c |\n| d | e | f |\n";

#[test]
fn table_is_one_block_with_grid() {
    let parsed = parse(TABLE, MarkdownParser::gfm().options());
    assert_eq!(parsed.blocks.len(), 1);
    let block = &parsed.blocks[0];
    assert_eq!(block.kind, BlockKind::Table);
    let grid = block.table.as_ref().expect("表格应带结构化投影");
    assert_eq!(grid.rows.len(), 3, "一行表头 + 两行正文");
    assert!(grid.rows[0].head);
    assert!(!grid.rows[1].head);
    assert!(grid.rows.iter().all(|r| r.cells.len() == 3));
}

#[test]
fn table_cell_ranges_come_from_events() {
    let block = first_block(TABLE);
    let grid = block.table.as_ref().unwrap();
    // 单元格 byte 含两侧填充空格；content 只含可见文本
    assert_eq!(grid.rows[0].cells[0].byte, 1..6);
    assert_eq!(grid.rows[0].cells[0].content, 2..5);
    assert_eq!(grid.rows[0].cells[2].content, 14..17);
    // `**b**` 的可见内容只有 b，两个星号仍留给差集去折叠
    assert_eq!(grid.rows[1].cells[1].byte, 45..52);
    assert_eq!(grid.rows[1].cells[1].content, 48..49);
}

#[test]
fn table_alignment_is_preserved() {
    let grid = first_block(TABLE).table.unwrap();
    assert_eq!(
        grid.alignment,
        vec![ColumnAlign::Left, ColumnAlign::Center, ColumnAlign::Right]
    );
}

#[test]
fn table_locate_and_caret_byte() {
    let grid = first_block(TABLE).table.unwrap();
    assert_eq!(grid.locate(3), Some((0, 0)));
    assert_eq!(grid.locate(48), Some((1, 1)));
    assert_eq!(grid.locate(0), None, "竖线不属于任何单元格");
    assert_eq!(grid.locate(42), Some((1, 0)));
    assert_eq!(grid.caret_byte(TABLE, 1, 1), Some(48));
}

#[test]
fn table_empty_cell_caret_skips_padding() {
    let src = "| a |  | c |\n| --- | --- | --- |\n| d | e | f |\n";
    let grid = first_block(src).table.unwrap();
    let cell = &grid.rows[0].cells[1];
    assert_eq!(cell.content, cell.byte.start..cell.byte.start);
    // 左侧两个空格被跳过，落点仍在格内
    assert_eq!(grid.caret_byte(src, 0, 1), Some(cell.byte.end - 1));
}

#[test]
fn table_cell_navigation_wraps_rows() {
    let grid = first_block(TABLE).table.unwrap();
    assert_eq!(grid.next_cell(0, 2), Some((1, 0)));
    assert_eq!(grid.prev_cell(1, 0), Some((0, 2)));
    assert_eq!(grid.next_cell(2, 2), None);
    assert_eq!(grid.prev_cell(0, 0), None);
}

#[test]
fn paragraph_has_no_table_grid() {
    assert!(first_block("普通段落").table.is_none());
}

#[test]
fn strong_markers_are_paired() {
    // 配对是「退格整对删除」的唯一依据，配错了会把标记写坏
    let block = first_block("**粗**");
    assert_eq!(block.markers.len(), 1);
    assert_eq!(block.markers[0].open, 0..2);
    assert_eq!(block.markers[0].close, 5..7);
}

#[test]
fn heading_prefix_has_no_pair() {
    // 标题前缀是单边的，整段删掉即可，不能去配一个不存在的尾巴
    let block = first_block("# 标题");
    assert!(block.markers.is_empty());
    assert_eq!(block.hidden, vec![0..2]);
}

#[test]
fn nested_emphasis_pairs_stay_distinct() {
    let block = first_block("**a *b* c**");
    assert_eq!(block.markers.len(), 2, "外层加粗与内层斜体各一对");
    // 外层必须包住内层，否则退格会拆错那一对
    let outer = &block.markers[0];
    let inner = &block.markers[1];
    assert!(outer.open.start < inner.open.start);
    assert!(outer.close.end > inner.close.end);
}

#[test]
fn inline_code_backticks_are_paired() {
    // 行内代码没有容器事件，只能靠片段边缘反推
    let block = first_block("前`x`后");
    assert_eq!(block.markers.len(), 1);
    assert_eq!(block.markers[0].open, 3..4);
    assert_eq!(block.markers[0].close, 5..6);
}

#[test]
fn link_brackets_are_paired() {
    let block = first_block("[文字](https://a.b)");
    assert_eq!(block.markers.len(), 1);
    assert_eq!(&block.markers[0].open, &(0..1));
    assert_eq!(block.markers[0].close.end, block.byte.end);
}

#[test]
fn strong_markers_are_hidden() {
    assert_eq!(hidden_text("**加粗**"), vec!["**", "**"]);
}

#[test]
fn heading_marker_is_hidden() {
    assert_eq!(hidden_text("## 标题"), vec!["## "]);
}

#[test]
fn bare_hashes_are_not_a_heading() {
    // 逐字输入 `#` 时不能先跳成标题再掉回段落：标记要一直看得见
    for src in ["#", "##", "######", "  #"] {
        let block = first_block(src);
        assert_eq!(block.kind, BlockKind::Paragraph, "{src} 被当成了标题");
        assert!(block.hidden.is_empty(), "{src} 的标记被折叠了");
        assert_eq!(block.plain_text(), src.trim(), "{src} 的字符丢了");
    }
}

#[test]
fn space_turns_hashes_into_a_heading() {
    // 敲下空格才算成形，之后输入内容不会再变回段落
    for src in ["# ", "## ", "# 标题", "## 标题"] {
        assert!(
            matches!(first_block(src).kind, BlockKind::Heading(_)),
            "{src} 应当是标题"
        );
    }
}

#[test]
fn bare_hashes_stay_out_of_outline() {
    let parsed = parse("#\n\n# 甲\n", MarkdownParser::gfm().options());
    assert_eq!(parsed.outline.len(), 1);
    assert_eq!(parsed.outline[0].title, "甲");
}

#[test]
fn code_span_hides_backticks() {
    // 探针发现的坑：Code 事件区间包含反引号，必须内缩
    assert_eq!(hidden_text("`x`"), vec!["`", "`"]);
    assert_eq!(hidden_text("``a`b``"), vec!["``", "``"]);
}

#[test]
fn link_hides_brackets_and_url() {
    assert_eq!(
        hidden_text("[文字](https://x.com)"),
        vec!["[", "](https://x.com)"]
    );
}

#[test]
fn image_is_atomic() {
    let block = first_block("![图](a.png)");
    assert_eq!(block.spans.len(), 1);
    assert_eq!(block.spans[0].kind, SpanKind::Image);
    assert_eq!(block.spans[0].text, "图");
    assert_eq!(block.spans[0].style.link.as_deref(), Some("a.png"));
    assert!(
        block.hidden.is_empty(),
        "整段被图片节点覆盖，不应再有隐藏区间"
    );
}

#[test]
fn list_marker_is_hidden() {
    assert_eq!(hidden_text("- 甲"), vec!["- "]);
    assert_eq!(hidden_text("1. 甲"), vec!["1. "]);
}

#[test]
fn soft_break_is_not_hidden() {
    // 探针发现的坑：隐藏换行会让段落塌成一行
    let block = first_block("第一行\n第二行");
    assert!(block.hidden.is_empty());
    assert!(
        block
            .spans
            .iter()
            .any(|s| matches!(s.kind, SpanKind::Break { hard: false }))
    );
}

#[test]
fn table_pipes_are_hidden() {
    let src = "| A | B |\n|---|---|\n| 1 | 2 |";
    let block = first_block(src);
    assert_eq!(block.kind, BlockKind::Table);
    let hidden: String = block.hidden.iter().map(|r| &src[r.clone()]).collect();
    assert!(hidden.contains("|"));
    assert!(hidden.contains("---"));
    assert!(!hidden.contains('A'), "单元格文本不应被隐藏");
}

#[test]
fn indented_code_keeps_the_blank_line_inside() {
    // CommonMark：`    a\n\n    b` 是一块缩进代码，空行属于块内。
    // 按空行切开的话后半段会被降级成段落，文字丢掉代码样式。
    let src = "    a\n\n    b\n";
    let parsed = MarkdownParser::gfm().parse(src);
    assert_eq!(
        parsed.blocks.len(),
        1,
        "应只有一块: {:?}",
        parsed
            .blocks
            .iter()
            .map(|b| (&b.kind, b.byte.clone()))
            .collect::<Vec<_>>()
    );
    let block = &parsed.blocks[0];
    assert_eq!(block.kind, BlockKind::CodeBlock { info: None });
    let visible: String = block.spans.iter().map(|s| s.text.as_str()).collect();
    assert!(
        visible.contains('a') && visible.contains('b'),
        "两行都该可见: {visible:?}"
    );
    // 片段不能落在块前面（旧实现里后半段的片段属于下一个块）
    for span in &block.spans {
        assert!(
            span.byte.start >= block.byte.start && span.byte.end <= src.len(),
            "片段 {:?} 越界（块 {:?}，源码 {} 字节）",
            span.byte,
            block.byte,
            src.len()
        );
    }
}

#[test]
fn fenced_code_keeps_body_and_hides_fence() {
    let src = "```rust\nlet a = 1;\n```";
    let block = first_block(src);
    assert_eq!(
        block.kind,
        BlockKind::CodeBlock {
            info: Some("rust".into())
        }
    );
    let visible: String = block.spans.iter().map(|s| s.text.as_str()).collect();
    assert!(visible.contains("let a = 1;"));
    let hidden: String = block.hidden.iter().map(|r| &src[r.clone()]).collect();
    assert!(hidden.contains("```"));
}

#[test]
fn code_block_tokens_cover_only_the_body() {
    let src = "```rust\nlet a = 1; // 说明\n```";
    let block = first_block(src);
    assert!(!block.tokens.is_empty(), "代码块没有产出着色片段");
    assert!(
        block
            .tokens
            .iter()
            .any(|t| t.kind == crate::highlight::TokenKind::Keyword),
        "缺少关键字着色: {:?}",
        block.tokens
    );
    let body_start = src.find('\n').unwrap() + 1;
    let body_end = src.rfind("```").unwrap();
    for token in &block.tokens {
        assert!(
            body_start <= token.byte.start && token.byte.end <= body_end,
            "着色片段越过围栏: {:?}",
            token.byte
        );
    }
}

#[test]
fn non_code_blocks_have_no_tokens() {
    let src = "# 标题\n\n普通段落\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    assert!(parsed.blocks.iter().all(|b| b.tokens.is_empty()));
}

#[test]
fn reference_links_resolve_across_blocks() {
    // 块级独立解析会丢掉这个链接，必须整篇解析
    let src = "[甲][r]\n\n正文\n\n[r]: https://a.example";
    let parsed = parse(src, MarkdownParser::gfm().options());
    let has_link = parsed
        .blocks
        .iter()
        .flat_map(|b| &b.spans)
        .any(|s| s.kind == SpanKind::Link);
    assert!(has_link, "引用式链接未被解析，说明走了块级独立解析");
}

#[test]
fn hidden_never_overlaps_visible_spans() {
    let src = "# 标题\n\n**粗** 与 `code` 和 [链接](https://x.com)\n\n- [ ] 待办\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    for block in &parsed.blocks {
        for hidden in &block.hidden {
            for span in &block.spans {
                assert!(
                    hidden.end <= span.byte.start || hidden.start >= span.byte.end,
                    "隐藏区间 {hidden:?} 与片段 {:?} 重叠",
                    span.byte
                );
            }
        }
    }
}

#[test]
fn task_marker_becomes_widget() {
    let block = first_block("- [ ] 待办");
    assert!(
        block
            .spans
            .iter()
            .any(|s| matches!(s.kind, SpanKind::TaskMarker { checked: false }))
    );
}

#[test]
fn raw_html_is_not_emitted_verbatim() {
    let src = "点击 <script>alert(1)</script> 这里\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    let html = parsed.to_html(src);
    assert!(!html.contains("<script>"));
    assert!(html.contains("&lt;script&gt;"));
}

#[test]
fn list_split_by_blank_line_is_still_a_list() {
    // 松散列表的项之间隔着空行，切块会把一个 List 容器拆成多块。
    // 后半段块的首个事件是 `Item` 而不是 `List`，曾经因此退化成段落——
    // 序号与项目符号一起消失，用户看到的是「列表变成了普通文字」。
    let src = "1. 甲\n2. 乙\n\n3. 丙\n4. 丁\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    assert_eq!(parsed.blocks.len(), 2);
    assert_eq!(parsed.blocks[0].kind, BlockKind::List { ordered: true });
    assert_eq!(
        parsed.blocks[1].kind,
        BlockKind::List { ordered: true },
        "空行之后的列表块仍应是有序列表"
    );
}

#[test]
fn unordered_list_after_blank_line_keeps_its_kind() {
    let src = "- 甲\n- 乙\n\n- 丙\n- 丁\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    assert_eq!(parsed.blocks.len(), 2);
    for block in &parsed.blocks {
        assert_eq!(block.kind, BlockKind::List { ordered: false });
    }
}

#[test]
fn ordered_and_unordered_lists_are_distinguished() {
    let ordered = first_block("1. 甲");
    let unordered = first_block("- 甲");
    assert_eq!(ordered.kind, BlockKind::List { ordered: true });
    assert_eq!(unordered.kind, BlockKind::List { ordered: false });
}

#[test]
fn list_html_gets_one_li_per_item() {
    // 没有 <li> 时浏览器只肯给一个序号，整份列表看起来只有一项
    let src = "- 甲\n- 乙\n\n3. 丙\n4. 丁\n";
    let html = parse(src, MarkdownParser::gfm().options()).to_html(src);
    assert!(html.contains("<ul><li>甲</li><li>乙</li></ul>"), "{html}");
    assert!(
        html.contains("<ol start=\"3\"><li>丙</li><li>丁</li></ol>"),
        "{html}"
    );
}

#[test]
fn nested_list_keeps_indent_levels_in_both_views() {
    // 三级嵌套曾被拍平：阅读视图靠 line_starts_item 猜项边界，四空格
    // 缩进的三级项被误判成正文、挤进二级的 <li>；投影层也只存了一个
    // ordered 布尔值，深度信息全丢。现在两级视图都要带出层级。
    let src = "- 一级\n  - 二级\n    - 三级\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    let block = &parsed.blocks[0];

    // 投影层：三个项，深度 0/1/2
    let list = block.list.as_ref().expect("列表块应有 ListInfo");
    assert_eq!(list.items.len(), 3);
    assert_eq!(
        list.items.iter().map(|i| i.depth).collect::<Vec<_>>(),
        vec![0, 1, 2],
        "每项的嵌套深度应来自 pulldown 的 Item 事件"
    );

    // 阅读视图：三个 li，层级以 data-depth / margin-left 表达
    let html = parsed.to_html(src);
    assert_eq!(html.matches("<li").count(), 3, "{html}");
    assert!(html.contains("data-depth=\"1\""), "{html}");
    assert!(html.contains("data-depth=\"2\""), "{html}");
    assert!(html.contains("margin-left:2em"), "{html}");
    assert!(html.contains("margin-left:4em"), "{html}");
}

#[test]
fn nested_list_editor_li_keeps_depth_without_touching_stops() {
    // 编辑视图的 li 必须带 data-depth，且字符停靠点 data-b/data-a 序列
    // 与拍平版本完全一致——否则光标定位、选区、点击都会错位。
    use crate::{DocumentLayout, preview::block_frames};

    let src = "- 一级\n  - 二级\n    - 三级\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    let doc = DocumentLayout::build(src, &parsed);
    let html = &block_frames(src, &parsed, &doc)[0].html;

    assert_eq!(html.matches("<div class=\"li\"").count(), 3, "{html}");
    assert!(html.contains("data-depth=\"1\""), "{html}");
    assert!(html.contains("data-depth=\"2\""), "{html}");

    // 所有 data-b 停靠点编号连续 0..=10（含被折叠标记的 mk 停靠点与块尾），
    // 与拍平版本完全一致——层级只加在 li 容器上，没碰任何停靠点。
    let before: Vec<usize> = html
        .split("data-b=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next()?.parse().ok())
        .collect();
    assert_eq!(before, (0..=10).collect::<Vec<_>>(), "{html}");
}

#[test]
fn item_marker_reads_the_source_verbatim() {
    assert_eq!(item_marker("1. 甲", 0).as_deref(), Some("1."));
    assert_eq!(item_marker("12) 甲", 0).as_deref(), Some("12)"));
    assert_eq!(item_marker("- 甲", 0), None);
    assert_eq!(item_marker("1.x 不是列表", 0), None);
    assert_eq!(item_marker("正文 1. 甲", 0), None);
    // 行首三个以内空格缩进仍算列表项，四格就不再是了
    assert_eq!(item_marker("    1. 甲", 0), None);
    assert_eq!(item_marker("   1. 甲", 0).as_deref(), Some("1."));
}

#[test]
fn hard_break_inside_an_item_does_not_split_it() {
    // 项内 Shift+Enter 也是硬换行，但它后面那行不是新的列表项
    let src = "- 甲\\\n  续行\n- 乙\n";
    let html = parse(src, MarkdownParser::gfm().options()).to_html(src);
    assert_eq!(html.matches("<li>").count(), 2, "{html}");
}

#[test]
fn outline_comes_from_heading_blocks() {
    let parsed = parse("# 甲\n\n## 乙\n", MarkdownParser::gfm().options());
    assert_eq!(parsed.outline.len(), 2);
    assert_eq!(parsed.outline[0].level, 1);
    assert_eq!(parsed.outline[1].title, "乙");
}

#[test]
fn chinese_byte_ranges_stay_on_char_boundary() {
    let src = "# 中文标题\n\n第二段内容\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    for block in &parsed.blocks {
        assert!(src.is_char_boundary(block.byte.start));
        assert!(src.is_char_boundary(block.byte.end));
        for span in &block.spans {
            assert!(
                src.is_char_boundary(span.byte.start),
                "span 起点不在字符边界"
            );
            assert!(src.is_char_boundary(span.byte.end), "span 终点不在字符边界");
        }
        for hidden in &block.hidden {
            assert!(src.is_char_boundary(hidden.start));
            assert!(src.is_char_boundary(hidden.end));
        }
    }
}

#[test]
fn list_items_keep_their_own_line() {
    // 切块按空行进行，列表项之间的换行落在块内，必须显式保留
    let block = first_block("- 甲\n- 乙\n");
    let breaks = block
        .spans
        .iter()
        .filter(|s| matches!(s.kind, SpanKind::Break { hard: true }))
        .count();
    assert_eq!(breaks, 1, "两个列表项之间应有一个硬换行");
}

#[test]
fn table_rows_keep_their_own_line() {
    // 分隔行 `|---|---|` 整段折叠，只留表头与数据行之间的那一个换行
    let block = first_block("| A | B |\n|---|---|\n| 1 | 2 |");
    let breaks = block
        .spans
        .iter()
        .filter(|s| matches!(s.kind, SpanKind::Break { hard: true }))
        .count();
    assert_eq!(breaks, 1, "表头与数据行之间应有 1 个换行");
}

#[test]
fn inline_math_folds_delimiters_and_keeps_source() {
    let src = "公式 $E=mc^2$ 结束";
    let block = first_block(src);
    let math: Vec<_> = block
        .spans
        .iter()
        .filter(|s| matches!(s.kind, SpanKind::Math { .. }))
        .collect();
    assert_eq!(math.len(), 1);
    assert_eq!(math[0].text, "E=mc^2");
    assert_eq!(&src[math[0].byte.clone()], "E=mc^2");
    assert!(matches!(math[0].kind, SpanKind::Math { display: false }));
    // 定界符进差集，且被登记为一对，退格时能整对抽掉
    assert!(block.hidden.iter().any(|r| &src[r.clone()] == "$"));
    assert_eq!(block.markers.len(), 1);
}

#[test]
fn display_math_folds_double_dollars() {
    let src = "$$\n\\int_0^1 x\\,dx\n$$";
    let block = first_block(src);
    let math: Vec<_> = block
        .spans
        .iter()
        .filter(|s| matches!(s.kind, SpanKind::Math { .. }))
        .collect();
    assert_eq!(math.len(), 1);
    assert!(matches!(math[0].kind, SpanKind::Math { display: true }));
    assert!(math[0].text.contains("\\int_0^1"));
    assert_eq!(&src[math[0].byte.clone()], math[0].text);
    assert!(!block.markers.is_empty());
}

#[test]
fn math_inner_trims_exactly_the_declared_delimiters() {
    // 即使内容两端也是 `$`，也只砍固定层数的定界符，不多吃内容的 `$`
    let src = "$$ $x$ $$";
    let inner = math_inner(src, &(0..src.len()), true);
    assert_eq!(&src[inner], " $x$ ");
}

#[test]
fn footnotes_are_numbered_by_first_reference_and_definitions_are_blocks() {
    let src = "甲[^a]乙[^b]丙[^a]\n\n[^a]: 第一个。\n\n[^b]: 第二个。\n";
    let parsed = parse(src, MarkdownParser::gfm().options());
    let defs: Vec<_> = parsed
        .blocks
        .iter()
        .filter_map(|b| match &b.kind {
            BlockKind::FootnoteDefinition {
                label,
                number,
                references,
            } => Some((label.as_str(), *number, references.len())),
            _ => None,
        })
        .collect();
    assert_eq!(defs.len(), 2);
    assert_eq!(defs[0], ("a", 1, 2));
    assert_eq!(defs[1], ("b", 2, 1));

    let nums: Vec<_> = parsed.blocks[0]
        .spans
        .iter()
        .filter_map(|s| match s.kind {
            SpanKind::FootnoteReference { number, .. } => Some(number),
            _ => None,
        })
        .collect();
    assert_eq!(nums, vec![1, 2, 1]);
    let texts: Vec<_> = parsed.blocks[0]
        .spans
        .iter()
        .filter_map(|s| match s.kind {
            SpanKind::FootnoteReference { .. } => Some(s.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["[1]", "[2]", "[1]"]);
}

#[test]
fn footnote_definition_label_is_folded_but_content_visible() {
    let src = "[^x]: 定义内容。\n";
    let block = first_block(src);
    assert!(matches!(block.kind, BlockKind::FootnoteDefinition { .. }));
    let hidden: String = block
        .hidden
        .iter()
        .map(|r| src[r.clone()].to_owned())
        .collect();
    assert!(hidden.contains("[^x]:"), "标签前缀应折叠: {hidden}");
    assert!(block.spans.iter().any(|s| s.text == "定义内容。"));
}

#[test]
fn inline_html_style_tags_are_projected() {
    let src = "<u>下划线</u> **<ins>粗下划线</ins>** <b>粗</b> <i>斜</i> <s>删</s> a<br>b\n";
    let block = first_block(src);
    let span = |text: &str| {
        block
            .spans
            .iter()
            .find(|s| s.text == text)
            .unwrap_or_else(|| panic!("缺少文本片段 {text:?}"))
    };
    let under = span("下划线");
    assert!(under.style.underline && !under.style.strong, "{under:?}");
    let both = span("粗下划线");
    assert!(both.style.strong && both.style.underline, "{both:?}");
    assert!(span("粗").style.strong);
    assert!(span("斜").style.emphasis);
    assert!(span("删").style.strikethrough);

    // 相邻的 `**` 与 HTML 标签可能合并到同一个隐藏区间，按拼接结果检查。
    let hidden = hidden_text(src).concat();
    for tag in [
        "<u>", "</u>", "<ins>", "</ins>", "<b>", "</b>", "<i>", "</i>", "<s>", "</s>",
    ] {
        assert!(hidden.contains(tag), "标签 {tag} 应折叠隐藏: {hidden:?}");
    }
    assert!(!hidden.contains("下划线"), "可见文字不应被折叠: {hidden:?}");
    assert!(
        block
            .spans
            .iter()
            .any(|s| matches!(s.kind, SpanKind::Break { hard: true })),
        "<br> 应投影为硬换行"
    );
}

#[test]
fn merge_and_subtract_are_sane() {
    let merged = merge(vec![3..5, 1..4, 9..10]);
    assert_eq!(merged, vec![1..5, 9..10]);
    assert_eq!(subtract(0..10, &merged), vec![0..1, 5..9]);
    assert_eq!(subtract(0..10, &[]), vec![0..10]);
}

#[test]
fn html_block_span_stops_at_the_block_end() {
    // pulldown 的 Html 事件区间把块尾那个 `\n` 也算在内，而 split_blocks 切块时
    // 已经剔掉了它。不夹回块区间的话片段比块长一个字节：末停靠点落到块外，
    // 编辑视图还会多渲染一个 `<br>`（HTML 块凭空多一行空行）。
    let src = "<div>x</div>\n\n正文\n";
    let block = first_block(src);
    assert_eq!(block.kind, BlockKind::Html);
    let span = block.spans.last().expect("HTML 块应有可见片段");
    assert!(
        span.byte.end <= block.byte.end,
        "片段 {:?} 越过块 {:?}",
        span.byte,
        block.byte
    );
    assert!(
        !span.text.ends_with('\n'),
        "片段文本不该带块尾换行：{:?}",
        span.text
    );
}

#[test]
fn rule_span_stops_at_the_block_end() {
    // 同一个坑的另一半：`---\n` 的片段是 0..4，块却是 0..3。
    let src = "---\n\n正文\n";
    let block = first_block(src);
    assert_eq!(block.kind, BlockKind::Rule);
    let span = &block.spans[0];
    assert_eq!(span.kind, SpanKind::Rule);
    assert_eq!(span.byte, block.byte);
}
