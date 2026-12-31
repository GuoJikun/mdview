
use super::*;
use crate::project::MarkdownParser;

fn build(src: &str) -> (ParseResult, DocumentLayout) {
    let parsed = MarkdownParser::gfm().parse(src);
    let layout = DocumentLayout::build(src, &parsed);
    (parsed, layout)
}

fn first(src: &str) -> Layout {
    let (parsed, _) = build(src);
    Layout::build(src, &parsed.blocks[0])
}

fn pairs(layout: &Layout) -> Vec<(usize, usize)> {
    layout.stops().iter().map(|s| (s.byte, s.visual)).collect()
}

#[test]
fn inline_code_keeps_every_char_after_a_backslash() {
    // 代码跨度不做反转义：`\` 是可见字符，不能当转义前缀跳过。
    // 旧实现把 `C:\Users\me` 映射成 `C:\sers\e`，`U` 和 `m` 连停靠点都没有。
    let layout = first(r"`C:\Users\me`");
    let bytes: Vec<usize> = layout.stops().iter().map(|s| s.byte).collect();
    // 反引号在 0 与 12，内容占 1..=11（ASCII，每个字节都是一个字符边界）
    for byte in 1..=11 {
        assert!(bytes.contains(&byte), "byte {byte} 缺停靠点：{bytes:?}");
    }
    assert!(
        bytes.windows(2).all(|pair| pair[0] < pair[1]),
        "停靠点必须严格单调：{bytes:?}"
    );
}

#[test]
fn padded_inline_code_keeps_every_char() {
    // 两端带填充空格的内联代码：pulldown 的 text 已经去掉填充，源码区间
    // 必须跟着收窄。否则 byte 比 text 宽，映射退回 align，`\` 被当成转义
    // 前缀，后面的 `a` 连停靠点都没有，视图里显示成 `C:\ `。
    let layout = first("` C:\\a `");
    assert_eq!(
        pairs(&layout),
        vec![(2, 0), (3, 1), (4, 2), (5, 3), (6, 4), (8, 4)]
    );
    assert_eq!(layout.width(), 4);
}

#[test]
fn literal_ampersand_text_keeps_every_stop() {
    // `&foo;` 不是合法实体，pulldown 原样保留在文本里；同一片段里还有转义时
    // 映射会走 align，旧实现按形状认作实体、源码侧多跳 4 个字节，
    // 后面的字符既显示不出来、也没有停靠点。
    let src = "a\\* &foo; 尾";
    let layout = first(src);
    let bytes: Vec<usize> = layout.stops().iter().map(|s| s.byte).collect();
    for byte in 0..=10 {
        assert!(bytes.contains(&byte), "byte {byte} 缺停靠点：{bytes:?}");
    }
}

#[test]
fn empty_table_cell_has_a_stop() {
    // 空单元格在投影里整段是折叠区间。没有停靠点的话，点击和 Tab 都会吸附到
    // 隔壁格子，这一格永远进不去——插出来的新列就等于不可编辑。
    let src = "| a |  | b |\n| --- | --- | --- |\n| c | d | e |\n";
    let (parsed, doc) = build(src);
    let cell = parsed.blocks[0].table.as_ref().expect("应解析出表格").rows[0].cells[1]
        .byte
        .clone();
    let stop = doc
        .stop_at_byte(cell.start + 1, Gravity::Upstream)
        .expect("空单元格应有停靠点");
    let byte = doc.byte(stop).expect("停靠点应能反查 byte");
    assert!(
        (cell.start..cell.end).contains(&byte),
        "停靠点应落在空单元格 {cell:?} 内，实际 {byte}"
    );
}

#[test]
fn plain_text_has_one_stop_per_char() {
    let layout = first("中文");
    assert_eq!(pairs(&layout), vec![(0, 0), (3, 1), (6, 2)]);
    assert_eq!(layout.width(), 2);
}

#[test]
fn strong_markers_collapse_to_zero_width() {
    let layout = first("**加粗**");
    // 块首的 `**` 左侧没有可见文字，「标记之前」与「文字之前」同列同位置，
    // 留着只会让光标停进不可见的标记里，所以只有右端成为停靠点。
    assert_eq!(pairs(&layout), vec![(2, 0), (5, 1), (8, 2), (10, 2)]);
    assert_eq!(layout.width(), 2);
}

#[test]
fn upstream_gravity_sticks_to_visible_text() {
    let layout = first("**加粗**");
    // 列 0 左侧没有文字，只能跳到文字前（也就是 0 号停靠点本身）
    assert_eq!(layout.stop_at_visual(0, Gravity::Upstream), 0);
    assert_eq!(layout.byte(0), Some(2));
    // 列 2 左侧有文字，停在「粗」之后而非闭合标记之后
    assert_eq!(
        layout.byte(layout.stop_at_visual(2, Gravity::Upstream)),
        Some(8)
    );
}

#[test]
fn downstream_gravity_crosses_markers() {
    let layout = first("**加粗**");
    assert_eq!(
        layout.byte(layout.stop_at_visual(0, Gravity::Downstream)),
        Some(2)
    );
    assert_eq!(
        layout.byte(layout.stop_at_visual(2, Gravity::Downstream)),
        Some(10)
    );
}

#[test]
fn marker_inside_line_shares_one_visual_column() {
    // 视觉上是「甲乙」，中间的 `](u)` 被折叠，于是列 1 有两个停靠点
    let layout = first("[甲](u)乙");
    let at_one: Vec<usize> = layout
        .stops()
        .iter()
        .filter(|s| s.visual == 1)
        .map(|s| s.byte)
        .collect();
    assert_eq!(at_one, vec![4, 8]);
    assert_eq!(layout.width(), 2);
}

#[test]
fn caret_moves_one_stop_at_a_time_across_markers() {
    let (_, doc) = build("**a**");
    let mut caret = Caret::at(&doc, BlockId(0), 0).unwrap();
    let mut path = vec![caret.to_byte(&doc).unwrap()];
    while let Some(next) = caret.next(&doc) {
        caret = next;
        path.push(caret.to_byte(&doc).unwrap());
    }
    // 视觉列依次是 0 1 2：起点已在文字前，标记被跨过而非停进去
    assert_eq!(path, vec![2, 3, 5]);
}

#[test]
fn block_start_marker_is_not_a_resting_place() {
    // 块首标记之前与文字之前完全同位置，用户分不清自己停在哪一个。
    // 那个位置必须消失：否则按 Delete 会「整对去格式」而不是删第一个字。
    for src in ["**加粗**", "# 标题", "- 甲", "> 引"] {
        let (parsed, doc) = build(src);
        let block = &parsed.blocks[0];
        let layout = Layout::build(src, block);
        assert_eq!(
            layout.stops()[0].byte,
            block.hidden[0].end,
            "{src}: 首个停靠点必须落在标记之后"
        );
        // 首停靠点必须能直接落到文字上，而不是只存在于表里
        assert_eq!(doc.byte(0), Some(block.hidden[0].end), "{src}");
    }
}

#[test]
fn image_takes_exactly_one_column() {
    let layout = first("![图](a.png)");
    assert_eq!(layout.width(), 1);
    assert_eq!(pairs(&layout), vec![(0, 0), (13, 1)]);
}

#[test]
fn soft_break_is_a_visible_newline() {
    let layout = first("第一行\n第二行");
    assert_eq!(layout.width(), 7);
    // 换行本身占一列，前后字符边界都保留
    assert!(layout.stops().iter().any(|s| s.byte == "第一行".len()));
}

#[test]
fn escape_keeps_byte_offsets_aligned() {
    // pulldown 把反斜杠留在前一个片段之外，这里折叠成 hidden，
    // 于是 `\` 前后共享视觉列 1
    let layout = first(r"a\*b");
    assert_eq!(pairs(&layout), vec![(0, 0), (1, 1), (2, 1), (3, 2), (4, 3)]);
    assert_eq!(layout.width(), 3);
}

#[test]
fn entity_is_one_column_but_many_bytes() {
    // 源码 `&amp;x` 是 6 字节，投影 `&x` 只有 2 列，边界必须走 align 反查
    let layout = first("&amp;x");
    assert_eq!(pairs(&layout), vec![(0, 0), (5, 1), (6, 2)]);
    assert_eq!(layout.width(), 2);
}

#[test]
fn every_stop_is_on_char_boundary() {
    let src = "# 标题\n\n**粗**、`code`、[链接](https://x.com)、![图](a.png)\n\n- [x] 待办\n\n```rust\nlet a = 1;\n```\n";
    let (parsed, doc) = build(src);
    for block in &parsed.blocks {
        let layout = doc.layout(block.id).unwrap();
        for stop in layout.stops() {
            assert!(
                src.is_char_boundary(stop.byte),
                "停靠点 {} 不在字符边界",
                stop.byte
            );
        }
    }
}

#[test]
fn document_stops_are_monotonic() {
    let src = "# 甲\n\n乙**丙**\n\n- 丁\n";
    let (_, doc) = build(src);
    let mut last = 0usize;
    for g in 0..doc.stops() {
        let byte = doc.byte(g).unwrap();
        assert!(byte >= last, "全局停靠点 byte 回退了");
        last = byte;
    }
    assert!(doc.width() > 0);
}

#[test]
fn byte_to_caret_snaps_out_of_marker() {
    let (_, doc) = build("**加粗**");
    let caret = Caret::from_byte(&doc, 1).unwrap();
    assert_eq!(caret.to_byte(&doc), Some(2));
}

#[test]
fn cross_block_selection_includes_blank_line() {
    let src = "abc\n\ndef\n";
    let (_, doc) = build(src);
    let start = doc.stop_at_byte(2, Gravity::Upstream).unwrap();
    let end = doc.stop_at_byte(6, Gravity::Downstream).unwrap();
    let selection = Selection::new(start, end);
    let range = selection.byte_range(&doc).unwrap();
    assert_eq!(&src[range.clone()], "c\n\nd");
    assert_eq!(selection.blocks(&doc), vec![BlockId(0), BlockId(1)]);
    assert_eq!(
        selection.block_slice(&doc, BlockId(0)),
        Some(2..3),
        "块 0 只高亮到尾部"
    );
    assert_eq!(selection.block_slice(&doc, BlockId(1)), Some(5..6));
}

#[test]
fn reversed_selection_normalizes() {
    let src = "abcdef";
    let (_, doc) = build(src);
    let selection = Selection::new(4, 1);
    assert_eq!(&src[selection.byte_range(&doc).unwrap()], "bcd");
}

#[test]
fn home_and_end_stay_inside_block() {
    let src = "第一段\n\n第二段\n";
    let (_, doc) = build(src);
    let caret = Caret::at(&doc, BlockId(1), 2).unwrap();
    assert_eq!(caret.home(&doc).unwrap().to_byte(&doc), Some(11));
    assert_eq!(caret.end(&doc).unwrap().to_byte(&doc), Some(20));
}

#[test]
fn empty_document_still_has_one_stop() {
    // 空文档也保留一个空段落，否则 caret 无处可停
    let (_, doc) = build("");
    assert_eq!(doc.stops(), 1);
    assert_eq!(
        Caret::from_byte(&doc, 0).and_then(|c| c.to_byte(&doc)),
        Some(0)
    );
}

#[test]
fn trailing_empty_paragraph_takes_the_caret() {
    let (parsed, doc) = build("甲\n\n");
    assert_eq!(parsed.blocks.len(), 2, "末尾空行应产生空段落");
    // 文档末尾（byte = len）必须落在最后一个空块的首个停靠点上
    let caret = Caret::from_byte(&doc, 5).unwrap();
    assert_eq!(caret.block, BlockId(1));
    assert_eq!(caret.to_byte(&doc), Some(5));
}

#[test]
fn empty_paragraph_between_blocks_takes_the_caret() {
    // 文档中间的空段落（两头被空行夹住）：光标要停在它里面，
    // 而不是吸附到下一段的行首
    let (parsed, doc) = build("甲\n\n\n\n乙\n");
    assert_eq!(parsed.blocks.len(), 3, "中间的空行应产生空段落");
    let caret = Caret::from_byte(&doc, 5).unwrap();
    assert_eq!(caret.block, BlockId(1));
    assert_eq!(caret.to_byte(&doc), Some(5));
    assert_eq!(doc.stops(), 5, "甲 两个停靠点、空段落一个、乙 两个");
}

#[test]
fn last_stop_sits_on_the_block_end() {
    // 分隔线与 HTML 块的 pulldown 区间含块尾换行，块区间却剔掉了它。
    // 不夹回块区间时末停靠点会落到块外一个字节（`---\n` 的块是 0..3、末停靠点 4），
    // 那个位置既不属于本块、也进不了下一块。
    for src in [
        "---\n\n正文\n",
        "<div>x</div>\n\n正文\n",
        "<!-- 注释 -->\n\n正文\n",
    ] {
        let (parsed, doc) = build(src);
        for block in &parsed.blocks {
            let layout = doc.layout(block.id).unwrap();
            let last = layout.stops().last().unwrap();
            assert_eq!(
                last.byte, block.byte.end,
                "{src:?}: 块 {} 末停靠点 {} 应等于块尾 {}",
                block.id.0, last.byte, block.byte.end
            );
        }
    }
}
