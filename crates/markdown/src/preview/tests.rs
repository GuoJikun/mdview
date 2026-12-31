use super::*;

#[test]
fn heading_levels_match_the_source() {
    // 六级标题以前和五级共用 `<h5>`，字号与阅读视图对不上
    for (src, tag) in [
        ("# 一", "h1"),
        ("## 二", "h2"),
        ("### 三", "h3"),
        ("#### 四", "h4"),
        ("##### 五", "h5"),
        ("###### 六", "h6"),
    ] {
        let html = preview_html(src);
        assert!(
            html.contains(&format!("<{tag}>")),
            "{src} 应为 <{tag}>: {html}"
        );
    }
}

#[test]
fn nested_ordered_items_keep_their_numbers() {
    // 三级有序列表的缩进是 4 / 8 个空格，不能因为「超过三个空格」就不认标记
    let html = preview_html("1. 甲\n    1. 乙\n        1. 丙\n");
    assert_eq!(
        html.matches("data-m=\"").count(),
        3,
        "每层都该带自己的序号: {html}"
    );
    assert!(html.contains("data-m=\"1.\""), "{html}");
}

#[test]
fn reading_html_renders_underline() {
    let src = "<u>下划线</u> **<ins>粗下划线</ins>**\n";
    let parsed = crate::parse(src, crate::MarkdownParser::gfm().options());
    let html = parsed.to_html(src);
    assert!(html.contains("<u>下划线</u>"), "{html}");
    assert!(html.contains("<strong><u>粗下划线</u></strong>"), "{html}");
}

#[test]
fn every_visible_char_gets_an_element() {
    let html = preview_html("**加粗**与`code`");
    assert!(html.contains("data-block=\"0\""));
    // 可见字符与「能停靠的」折叠标记都必须是独立元素，否则无法按停靠点定位。
    // 块首的 `**` 不产生停靠点（见 layout 的 block_start_marker_is_not_a_resting_place），
    // 因此这里只有 3 个标记元素。
    assert_eq!(html.matches("class=\"mk\"").count(), 3);
    assert_eq!(html.matches("<span class=\"ch").count(), 7);
}

#[test]
fn stop_elements_do_not_repeat_redundant_attributes() {
    // 停靠点元素每个可见字符一个，十万字就是七万个：属性上多写一个字节，
    // 载荷就多几十 KB。`data-block` 与父 section 完全重复，`data-a` 的值
    // 恒为 b + 1——两样都不该出现在字符元素上。
    let html: String = frames_of("甲**乙**丙")
        .iter()
        .map(|f| f.html.as_str())
        .collect();
    assert_eq!(html.matches("data-block=").count(), 1, "{html}");
    assert!(!html.contains("data-a=\""), "data-a 不该带值: {html}");
    assert!(
        html.contains(" data-a "),
        "有区间的元素仍要带 data-a: {html}"
    );
}

#[test]
fn markup_is_escaped() {
    let html = preview_html("点击 <script>alert(1)</script> 这里\n");
    // 每个字符独立成元素，所以断言的是尖括号被转义而非整段字符串
    assert!(!html.contains("<script>alert"));
    assert!(html.contains("&lt;"));
    assert!(html.contains("&gt;"));
}

#[test]
fn code_block_chars_carry_token_classes() {
    let html = preview_html("```rust\nlet a = 1;\n```");
    assert!(html.contains("tk-keyword"), "缺关键字着色: {html}");
    assert!(html.contains("tk-number"), "缺数字着色: {html}");
    // 着色只加 class，不改变停靠点：`let a = 1;` 仍是 10 个逐字符元素
    assert_eq!(html.matches("<span class=\"ch").count(), 10);
}

#[test]
fn code_block_chars_carry_macro_and_annotation_classes() {
    let html = preview_html("```rust\n#[derive(Debug)]\nprintln!(\"hi\");\n```");
    // 断言必须带上 `ch ` 前缀：样式表也内联在同一份 HTML 里，里面本来就有
    // `.tk-macro` 规则，只搜 `tk-macro` 会恒真，等于什么都没验证。
    assert!(
        html.contains("<span class=\"ch tk-macro\""),
        "缺宏着色: {html}"
    );
    assert!(
        html.contains("<span class=\"ch tk-annotation\""),
        "缺注解着色: {html}"
    );
    // 宏与注解的 class 只加在字符元素上，停靠点数不变
    assert_eq!(
        html.matches("<span class=\"ch").count(),
        "#[derive(Debug)]".len() + "println!(\"hi\");".len()
    );
}

#[test]
fn code_block_tail_newline_does_not_add_a_blank_line() {
    // 末尾换行只收尾最后一行（闭合围栏与 EOB 都在同一行），
    // 不能再断出一行；源码里真正的空行仍要保留。
    let one = preview_html("```\n甲\n```");
    assert_eq!(one.matches("<br class=\"nl\"").count(), 0, "{one}");

    let one_blank = preview_html("```\n甲\n\n```");
    assert_eq!(
        one_blank.matches("<br class=\"nl\"").count(),
        1,
        "一个空行应只产生一个 <br>: {one_blank}"
    );

    let two_blanks = preview_html("```\n甲\n\n\n```");
    assert_eq!(
        two_blanks.matches("<br class=\"nl\"").count(),
        2,
        "两个空行应产生两个 <br>: {two_blanks}"
    );
}

#[test]
fn code_block_shows_its_language() {
    let rust = preview_html("```rust\nlet a = 1;\n```");
    assert!(rust.contains("kind-codeblock"), "{rust}");
    assert!(rust.contains("data-lang=\"rust\""), "{rust}");

    // info 字符串常写成 `{.python}` 或带额外选项，标签只取语言词本身
    let python = preview_html("```{.python}\nprint(1)\n```");
    assert!(python.contains("data-lang=\"python\""), "{python}");

    // 裸围栏与缩进代码块没有语言，不该凭空造一个标签
    let plain = preview_html("```\n纯文本\n```");
    assert!(!plain.contains("data-lang="), "{plain}");
}

#[test]
fn block_boundaries_are_recorded() {
    let html = preview_html("# 甲\n\n乙\n");
    assert_eq!(html.matches("class=\"blk").count(), 2);
    assert!(html.contains("data-bb=\"0\""));
    assert!(html.contains("data-be="));
}

#[test]
fn stop_indices_are_global_across_blocks() {
    // 第二块的 data-b 必须接在第一块之后，否则跨块选区无从判断顺序
    let html = preview_html("甲\n\n乙\n");
    let second = html
        .split("data-block=\"1\" data-bb=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next());
    assert_eq!(second, Some("2"));
}

fn frames_of(src: &str) -> Vec<BlockFrame> {
    let parsed = MarkdownParser::gfm().parse(src);
    let doc = DocumentLayout::build(src, &parsed);
    block_frames(src, &parsed, &doc)
}

#[test]
fn ordered_items_carry_their_own_number() {
    // `1. ` 那三个字节是折叠的，视图里必须有个东西代替它，
    // 否则有序列表与无序列表长得一模一样（全是圆点）
    let html = preview_html("1. 甲\n2. 乙\n");
    assert!(html.contains("data-m=\"1.\""), "{html}");
    assert!(html.contains("data-m=\"2.\""), "{html}");
}

#[test]
fn unordered_items_keep_the_bullet() {
    let html = preview_html("- 甲\n- 乙\n");
    assert!(!html.contains("data-m="), "无序项应交给 CSS 的项目符号");
}

#[test]
fn ordered_marker_keeps_delimiter_and_start_number() {
    // 序号按源码原样显示：用户从 3 开始、或者用 `1)` 都照做，不擅自改成 1.
    let html = preview_html("3) 甲\n4) 乙\n");
    assert!(html.contains("data-m=\"3)\""), "{html}");
    assert!(html.contains("data-m=\"4)\""), "{html}");
}

#[test]
fn list_split_by_blank_line_still_renders_as_list() {
    // 松散列表被空行切成两块，第二块也得是 `.list` 而不是普通段落
    let frames = frames_of("1. 甲\n2. 乙\n\n3. 丙\n4. 丁\n");
    assert_eq!(frames.len(), 2);
    for frame in &frames {
        assert!(frame.html.contains("class=\"p list\""), "{}", frame.html);
        assert!(frame.html.contains("data-m="), "{}", frame.html);
    }
}

#[test]
fn soft_break_inside_an_item_does_not_start_a_new_bullet() {
    // 一个列表项里的折行（软换行 / Shift+Enter）只是这一项的第二行。
    // 拆成新的 `.li` 会多长一个项目符号，层级还归零。
    let soft = preview_html("- 第一行\n  第二行\n");
    assert_eq!(soft.matches("class=\"li\"").count(), 1, "{soft}");
    assert!(soft.contains("<br class=\"nl\""), "{soft}");

    let hard = preview_html("- 甲  \n  乙\n");
    assert_eq!(hard.matches("class=\"li\"").count(), 1, "{hard}");
    assert!(hard.contains("<br class=\"nl\""), "{hard}");

    // 真的跨到下一项时仍要拆，否则两项挤成同一行
    let two = preview_html("- 甲\n- 乙\n");
    assert_eq!(two.matches("class=\"li\"").count(), 2, "{two}");
}

#[test]
fn image_is_an_atomic_asset_node() {
    let frames = frames_of("![图](a.png)");
    let html = &frames[0].html;
    assert!(html.contains("class=\"atom img\""), "{html}");
    assert!(html.contains("data-asset=\"a.png\""), "{html}");
    assert!(html.contains("title=\"图\""), "{html}");
    assert!(
        html.contains("<img alt=\"\" src=\"data:image/gif;base64,"),
        "{html}"
    );
    assert!(html.contains(&format!("data-b=\"{}\"", frames[0].base)));
    // data-a 无值：有它表示「占据一个区间」，终点恒为 b + 1
    assert!(html.contains(" data-a "), "{html}");
    // 投影页与文档同目录，可以直接用相对路径装载
    assert!(preview_html("![图](a.png)").contains("src=\"a.png\""));
}

#[test]
fn frames_are_exactly_the_page_body() {
    let src = "# 甲\n\n乙**丙**\n\n- 丁\n";
    let joined: String = frames_of(src).iter().map(|f| f.html.as_str()).collect();
    // 标定页与编辑页必须出自同一套渲染代码，否则调好的坐标在编辑态不成立
    assert!(preview_html(src).contains(&joined));
}

#[test]
fn diff_replaces_only_changed_block() {
    // 等长替换：停靠点总数不变，后续块的 data-b 也不变，只该换中间那块
    let patch = diff_frames(
        &frames_of("甲\n\n乙\n\n丙\n"),
        &frames_of("甲\n\n丁\n\n丙\n"),
    );
    assert_eq!(patch.replace, 1..2);
    assert!(patch.html.contains("丁"));
    assert_eq!(patch.old_len, 3);
}

#[test]
fn diff_covers_tail_when_stop_count_changes() {
    // 停靠点总数一变，后面每块的 data-b 都要重编号，只能连尾部一起替换
    let patch = diff_frames(
        &frames_of("甲\n\n乙\n\n丙\n"),
        &frames_of("甲\n\n丁戊\n\n丙\n"),
    );
    assert_eq!(patch.replace, 1..3);
}

#[test]
fn link_chars_carry_their_target() {
    // URL 在投影里是折叠的，字符必须自带目标地址——页面没有它就无从知道
    // 该打开哪里。链接里的**每个字符各挂一份**：点击命中的是单个字符元素，
    // 它和同链接的其它字符是平级兄弟，`closest` 只向上找，读不到邻居。
    let html: String = frames_of("[示例](https://example.com/a?b=1)\n")
        .iter()
        .map(|f| f.html.as_str())
        .collect();
    assert_eq!(
        html.matches("data-href=\"https://example.com/a?b=1\"")
            .count(),
        2
    );
    // 普通正文不能凭空长出 href
    let plain: String = frames_of("普通文字\n")
        .iter()
        .map(|f| f.html.as_str())
        .collect();
    assert!(!plain.contains("data-href"), "{plain}");
}

#[test]
fn link_target_is_attribute_escaped() {
    // 引号若原样落进属性，文档内容就能提前闭合并改写投影出来的 DOM 结构
    let html: String = frames_of("[x](<https://example.com/?q=\">)\n")
        .iter()
        .map(|f| f.html.as_str())
        .collect();
    assert!(
        html.contains("data-href=\"https://example.com/?q=&quot;\""),
        "{html}"
    );
    assert!(!html.contains("?q=\">"), "{html}");
}

#[test]
fn trailing_empty_paragraph_gets_its_own_frame() {
    let frames = frames_of("abc\n\n");
    assert_eq!(frames.len(), 2);
    assert!(frames[1].html.contains("class=\"eob\""));
    assert_eq!(frames[1].base, frames[1].end, "空段落只有一个停靠点");
}
