//! 事件流 → 可见片段 + 隐藏区间。
//!
//! 核心是差集：`隐藏 = 块区间 − 所有可见片段区间`。
//!
//! M0 探针（`.workbuddy/lab/inline-probe`）证实了三个必须按此处理的事实：
//!
//! 1. pulldown-cmark 的 `End` 事件区间覆盖**整个容器**而非闭合定界符，
//!    所以闭合标记无法从 End 事件直接取得，只能靠差集。
//! 2. `Event::Code` 的区间**包含反引号**，必须按定界符长度内缩，
//!    否则 `` `x` `` 差集为空、反引号不会被隐藏。
//! 3. `SoftBreak` / `HardBreak` 若一并隐藏，段落内换行会消失、排版塌成一行。

use std::collections::HashMap;
use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::block::{
    Block, BlockId, BlockKind, ColumnAlign, ListInfo, ListItem, MarkerPair, OutlineItem,
    ParseResult, Span, SpanKind, Style, TableCell, TableGrid, TableRow,
};
use crate::highlight::highlight;
use crate::split::split_blocks;

/// Markdown 解析入口。所有区间均为 byte offset（与 `into_offset_iter` 一致）。
#[derive(Debug, Clone)]
pub struct MarkdownParser {
    options: Options,
}

impl MarkdownParser {
    pub fn new(options: Options) -> Self {
        Self { options }
    }

    /// CommonMark + 表格 / 脚注 / 删除线 / 任务列表 / 数学公式。
    /// 不启用 RAW_HTML：原始 HTML 退化为普通文本，杜绝脚本注入。
    pub fn gfm() -> Self {
        Self::new(
            Options::ENABLE_TABLES
                | Options::ENABLE_FOOTNOTES
                | Options::ENABLE_STRIKETHROUGH
                | Options::ENABLE_TASKLISTS
                | Options::ENABLE_MATH,
        )
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn parse(&self, src: &str) -> ParseResult {
        parse(src, self.options)
    }
}

impl Default for MarkdownParser {
    fn default() -> Self {
        Self::gfm()
    }
}

#[derive(Default)]
struct Acc {
    spans: Vec<Span>,
    covered: Vec<Range<usize>>,
    /// 需要成对删除的容器区间（Strong / Emphasis / Strikethrough / Link）
    containers: Vec<Range<usize>>,
    kind: Option<BlockKind>,
    /// 表格构建状态。 pulldown 的表格事件不直接给出「内容区间」，
    /// 必须在单元格结束时用该格累积的可见片段反推。
    table: Option<TableBuild>,
    /// 该块的列表项（按出现顺序）。Tag::Item 事件给出准确嵌套深度。
    list_items: Vec<ListItem>,
}

#[derive(Default)]
struct TableBuild {
    alignment: Vec<ColumnAlign>,
    rows: Vec<BuildRow>,
}

struct BuildRow {
    head: bool,
    cells: Vec<BuildCell>,
}

struct BuildCell {
    /// 单元格竖线之间的源码区间（含填充空格）
    byte: Range<usize>,
    /// 进入该格时 spans 的长度，用来切出属于它的可见片段
    span_start: usize,
}

fn column_align(a: Alignment) -> ColumnAlign {
    match a {
        Alignment::Left => ColumnAlign::Left,
        Alignment::Center => ColumnAlign::Center,
        Alignment::Right => ColumnAlign::Right,
        _ => ColumnAlign::None,
    }
}

/// 把事件流累积出的表格状态定型。每格的 `content` 取该格可见片段的并集，
/// 空单元格留一个空区间，由 `TableGrid::caret_byte` 按源码填充处理。
fn finish_table(build: TableBuild, spans: &[Span]) -> TableGrid {
    let rows = build
        .rows
        .into_iter()
        .map(|row| {
            let cells = row
                .cells
                .into_iter()
                .map(|cell| {
                    let owned: Vec<&Span> = spans[cell.span_start..]
                        .iter()
                        .take_while(|s| s.byte.start < cell.byte.end)
                        .collect();
                    let content = match (owned.first(), owned.last()) {
                        (Some(first), Some(last)) => first.byte.start..last.byte.end,
                        _ => cell.byte.start..cell.byte.start,
                    };
                    TableCell {
                        byte: cell.byte,
                        content,
                    }
                })
                .collect();
            TableRow {
                head: row.head,
                cells,
            }
        })
        .collect();
    TableGrid {
        alignment: build.alignment,
        rows,
    }
}

/// 把容器区间翻译成「标记对」。
///
/// `hidden` 是差集结果，容器首尾各自落下一段折叠区间；两头一配就是一对。
/// 行内代码没有容器事件（`Event::Code` 是单点事件），只能靠片段边缘反推。
fn collect_markers(
    hidden: &[Range<usize>],
    containers: &[Range<usize>],
    spans: &[Span],
) -> Vec<MarkerPair> {
    let mut pairs: Vec<MarkerPair> = Vec::new();
    let mut remember = |open: &Range<usize>, close: &Range<usize>| {
        if open.end > close.start {
            return;
        }
        // 嵌套同形标记（`***a***`）会产生重复的容器区间
        if pairs
            .iter()
            .any(|p| p.open.start == open.start && p.close.end == close.end)
        {
            return;
        }
        pairs.push(MarkerPair {
            open: open.clone(),
            close: close.clone(),
        });
    };

    for container in containers {
        let open = hidden
            .iter()
            .find(|h| h.start == container.start && h.end <= container.end);
        let close = hidden
            .iter()
            .rev()
            .find(|h| h.end == container.end && h.start >= container.start);
        if let (Some(open), Some(close)) = (open, close) {
            remember(open, close);
        }
    }

    // 行内代码与数学公式都没有容器事件（都是单点事件），只能靠片段边缘反推；
    // 配对后，退格落在 `$` 上会整对抽掉定界符、留下公式源码。
    for span in spans
        .iter()
        .filter(|s| matches!(s.kind, SpanKind::Code | SpanKind::Math { .. }))
    {
        let open = hidden.iter().find(|h| h.end == span.byte.start);
        let close = hidden.iter().find(|h| h.start == span.byte.end);
        if let (Some(open), Some(close)) = (open, close) {
            remember(open, close);
        }
    }

    pairs.sort_by_key(|p| p.open.start);
    pairs
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HtmlTagKind {
    Strong,
    Emphasis,
    Underline,
    Strike,
    Break,
}

/// 识别常见内联 HTML 样式标签（<u>/<ins>、<b>/<strong>、<i>/<em>、<s>/<del>、<br>）。
fn html_style_tag(raw: &str) -> Option<(bool, HtmlTagKind)> {
    let s = raw.trim();
    let inner = s.strip_prefix('<')?.strip_suffix('>')?.trim();
    let (open, body) = match inner.strip_prefix('/') {
        Some(rest) => (false, rest.trim_start()),
        None => (true, inner),
    };
    let name = body
        .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind = match name.as_str() {
        "b" | "strong" => HtmlTagKind::Strong,
        "i" | "em" => HtmlTagKind::Emphasis,
        "u" | "ins" => HtmlTagKind::Underline,
        "s" | "del" | "strike" => HtmlTagKind::Strike,
        "br" => HtmlTagKind::Break,
        _ => return None,
    };
    Some((open, kind))
}

pub fn parse(src: &str, options: Options) -> ParseResult {
    let ranges = split_blocks(src);
    let mut accs: Vec<Acc> = (0..ranges.len()).map(|_| Acc::default()).collect();

    let mut style = Style::default();
    let mut stack: Vec<Style> = Vec::new();
    // 当前打开的 List 容器（true = 有序）。松散列表会被空行切成多块，
    // 后半段块的首个事件是 `Item`，只能靠这个栈知道自己仍在列表里、且是有序还是无序。
    let mut list_stack: Vec<bool> = Vec::new();
    // (起始 byte, alt, url, 所属块)
    let mut image: Option<(usize, String, String, usize)> = None;
    // 脚注引用：(所属块, label, 引用起点 byte)；定义：(所属块, label)
    // 编号要等全篇事件走完、知道引用首次出现的顺序后才能定，先收集后回填。
    let mut footnote_refs: Vec<(usize, String, usize)> = Vec::new();
    let mut footnote_defs: Vec<(usize, String)> = Vec::new();

    for (event, range) in Parser::new_ext(src, options).into_offset_iter() {
        // 图片整体原子化：内部事件不外泄，避免 alt 文本与 url 被当成可见内容。
        if image.is_some() {
            match event {
                Event::Text(t) => {
                    if let Some(entry) = image.as_mut() {
                        entry.1.push_str(&t);
                    }
                }
                Event::End(TagEnd::Image) => {
                    if let Some((start, alt, url, owner)) = image.take() {
                        let mut span_style = style.clone();
                        span_style.link = Some(url);
                        accs[owner].spans.push(Span {
                            kind: SpanKind::Image,
                            byte: start..range.end,
                            text: alt,
                            style: span_style,
                        });
                        accs[owner].covered.push(start..range.end);
                        style = stack.pop().unwrap_or_default();
                    }
                }
                _ => {}
            }
            continue;
        }

        match event {
            Event::Start(tag) => {
                // 一个列表容器会被空行切成多块：松散的列表项之间本来就隔着空行。
                // 后半段块的首个事件是 `Item` 而不是 `List`，走 `classify` 会退化成段落，
                // 序号与项目符号一起消失（用户看到的是「列表变成了普通文字」）。
                // 这里按「当前打开的 List 容器」判类型，只对首事件是 `Item` 的块生效。
                let from_item =
                    matches!(tag, Tag::Item).then(|| list_stack.last().copied().unwrap_or(false));
                if let Some(owner) = owner_of(&ranges, range.start)
                    && accs[owner].kind.is_none()
                {
                    accs[owner].kind = Some(match from_item {
                        Some(ordered) => BlockKind::List { ordered },
                        None => classify(&tag),
                    });
                }
                // 脚注定义是块级容器：pulldown 的 Start 区间覆盖 `[^label]: 内容`，
                // 标签前缀不产生 Text 事件，会落进差集被折叠——编辑视图靠 CSS
                // `::before` 显示序号（与列表项目符号同一套路子）。
                if let Tag::FootnoteDefinition(label) = &tag
                    && let Some(owner) = owner_of(&ranges, range.start)
                {
                    accs[owner].kind = Some(BlockKind::FootnoteDefinition {
                        label: label.to_string(),
                        number: 0,
                        references: Vec::new(),
                    });
                    footnote_defs.push((owner, label.to_string()));
                }
                if let Tag::List(start) = &tag {
                    list_stack.push(start.is_some());
                }
                // 记录该项的嵌套深度。此刻 list_stack 已含它所属的所有 List：
                // 外层项 len=1 → depth 0，二级项 len=2 → depth 1，依此类推。
                // Item 事件的 range.start 是该项行首的标记 byte，渲染层据此把
                // 每个 Break 映射到「它后面的那一项」，从而还原层级。
                if matches!(tag, Tag::Item)
                    && let Some(owner) = owner_of(&ranges, range.start)
                {
                    // 分隔这一项与上一项的换行：从行首往回找最近的换行，且必须
                    // 落在本块内。块首第一项找不到 → None。项内的 Shift+Enter
                    // 不产生 Item 事件，因此绝不会成为任何项的 lead_break。
                    let block = &ranges[owner];
                    let lead_break = src
                        .get(..range.start)
                        .and_then(|head| head.rfind('\n'))
                        .filter(|&nl| nl >= block.start && nl < block.end);
                    accs[owner].list_items.push(ListItem {
                        byte: range.start,
                        depth: list_stack.len().saturating_sub(1),
                        ordered: list_stack.last().copied().unwrap_or(false),
                        lead_break,
                    });
                }
                // 表格：pulldown 的事件流里表格是一串 Table/TableHead/TableRow/TableCell
                // 容器事件，单元格区间直接取事件 range（竖线之间的原文，含填充空格）。
                if let Some(owner) = owner_of(&ranges, range.start) {
                    let span_start = accs[owner].spans.len();
                    match &tag {
                        Tag::Table(alignments) => {
                            accs[owner].table = Some(TableBuild {
                                alignment: alignments.iter().copied().map(column_align).collect(),
                                rows: Vec::new(),
                            });
                        }
                        Tag::TableHead => {
                            if let Some(t) = accs[owner].table.as_mut() {
                                t.rows.push(BuildRow {
                                    head: true,
                                    cells: Vec::new(),
                                });
                            }
                        }
                        Tag::TableRow => {
                            if let Some(t) = accs[owner].table.as_mut() {
                                t.rows.push(BuildRow {
                                    head: false,
                                    cells: Vec::new(),
                                });
                            }
                        }
                        Tag::TableCell => {
                            if let Some(t) = accs[owner].table.as_mut()
                                && let Some(row) = t.rows.last_mut()
                            {
                                row.cells.push(BuildCell {
                                    byte: range.clone(),
                                    span_start,
                                });
                            }
                        }
                        _ => {}
                    }
                }
                // 列表项与表格行之间的换行必须显式保留：切块按空行进行，
                // 这些换行落在块内、又不在任何片段里，会被差集当成标记折叠掉，
                // 结果整段列表塌成一行。这里补一个硬换行片段占住它。
                if matches!(tag, Tag::Item | Tag::TableRow | Tag::TableHead) {
                    close_previous_line(src, &ranges, &mut accs, range.start);
                }
                stack.push(style.clone());
                match &tag {
                    Tag::Strong => style.strong = true,
                    Tag::Emphasis => style.emphasis = true,
                    Tag::Strikethrough => style.strikethrough = true,
                    Tag::Heading { level, .. } => style.heading = Some(level_num(*level)),
                    Tag::Link { dest_url, .. } => style.link = Some(dest_url.to_string()),
                    Tag::Image { dest_url, .. } => {
                        let owner = owner_of(&ranges, range.start).unwrap_or(0);
                        image = Some((range.start, String::new(), dest_url.to_string(), owner));
                    }
                    _ => {}
                }
            }
            Event::End(tag) => {
                // End 的区间覆盖整个容器（硬约束 4），正好拿来给首尾标记配对
                if matches!(
                    tag,
                    TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link
                ) && let Some(owner) = owner_of(&ranges, range.start)
                {
                    accs[owner].containers.push(range.clone());
                }
                if matches!(tag, TagEnd::List(_)) {
                    list_stack.pop();
                }
                style = stack.pop().unwrap_or_default();
            }
            Event::Text(text) => {
                if let Some(owner) = owner_of(&ranges, range.start) {
                    if !text.is_empty() {
                        // 处于 Link 容器内时标记为 Link 片段，渲染层需要拿到 url 才能绑定点击
                        let kind = if style.link.is_some() {
                            SpanKind::Link
                        } else {
                            SpanKind::Text
                        };
                        accs[owner].spans.push(Span {
                            kind,
                            byte: range.clone(),
                            text: text.to_string(),
                            style: style.clone(),
                        });
                    }
                    accs[owner].covered.push(range);
                }
            }
            Event::Code(text) => {
                if let Some(owner) = owner_of(&ranges, range.start) {
                    let inner = code_inner(src, &range);
                    let mut span_style = style.clone();
                    span_style.code = true;
                    accs[owner].spans.push(Span {
                        kind: SpanKind::Code,
                        byte: inner.clone(),
                        text: text.to_string(),
                        style: span_style,
                    });
                    accs[owner].covered.push(inner);
                }
            }
            // 常见内联 HTML 样式标签按语义投影：标签本身折叠隐藏，内容保留样式；
            // 其余原始 HTML 降级为文本（pulldown 不会执行它，此处也只当纯文本投影）。
            Event::Html(raw) | Event::InlineHtml(raw) => {
                if let Some((open, kind)) = html_style_tag(&raw)
                    && let Some(owner) = owner_of(&ranges, range.start)
                {
                    if kind == HtmlTagKind::Break {
                        if open {
                            accs[owner].spans.push(Span {
                                kind: SpanKind::Break { hard: true },
                                byte: range.clone(),
                                text: "\n".to_owned(),
                                style: style.clone(),
                            });
                            accs[owner].covered.push(range);
                        }
                        continue;
                    }
                    if open {
                        stack.push(style.clone());
                        match kind {
                            HtmlTagKind::Strong => style.strong = true,
                            HtmlTagKind::Emphasis => style.emphasis = true,
                            HtmlTagKind::Underline => style.underline = true,
                            HtmlTagKind::Strike => style.strikethrough = true,
                            HtmlTagKind::Break => {}
                        }
                    } else if let Some(prev) = stack.pop() {
                        style = prev;
                    }
                    continue;
                }
                if let Some(owner) = owner_of(&ranges, range.start) {
                    if !raw.is_empty() {
                        let (byte, text) = clamp_to_block(&ranges[owner], &range, &raw);
                        accs[owner].spans.push(Span {
                            kind: SpanKind::Text,
                            byte: byte.clone(),
                            text,
                            style: style.clone(),
                        });
                        accs[owner].covered.push(byte);
                        continue;
                    }
                    accs[owner].covered.push(range);
                }
            }
            other @ (Event::SoftBreak | Event::HardBreak) => {
                if let Some(owner) = owner_of(&ranges, range.start) {
                    let hard = matches!(other, Event::HardBreak);
                    accs[owner].spans.push(Span {
                        kind: SpanKind::Break { hard },
                        byte: range.clone(),
                        text: "\n".to_owned(),
                        style: style.clone(),
                    });
                    accs[owner].covered.push(range);
                }
            }
            Event::Rule => {
                if let Some(owner) = owner_of(&ranges, range.start) {
                    let (byte, _) = clamp_to_block(&ranges[owner], &range, "");
                    accs[owner].spans.push(Span {
                        kind: SpanKind::Rule,
                        byte: byte.clone(),
                        text: String::new(),
                        style: style.clone(),
                    });
                    accs[owner].covered.push(byte);
                }
            }
            Event::TaskListMarker(checked) => {
                if let Some(owner) = owner_of(&ranges, range.start) {
                    accs[owner].spans.push(Span {
                        kind: SpanKind::TaskMarker { checked },
                        byte: range.clone(),
                        text: String::new(),
                        style: style.clone(),
                    });
                    accs[owner].covered.push(range);
                }
            }
            Event::FootnoteReference(label) => {
                if let Some(owner) = owner_of(&ranges, range.start) {
                    accs[owner].spans.push(Span {
                        kind: SpanKind::FootnoteReference {
                            label: label.to_string(),
                            number: 0, // 全篇事件走完后按首次引用顺序回填
                        },
                        byte: range.clone(),
                        text: format!("[^{label}]"),
                        style: style.clone(),
                    });
                    accs[owner].covered.push(range.clone());
                    footnote_refs.push((owner, label.to_string(), range.start));
                }
            }
            Event::InlineMath(text) => {
                push_math(src, &ranges, &mut accs, range, false, &text, &style)
            }
            Event::DisplayMath(text) => {
                push_math(src, &ranges, &mut accs, range, true, &text, &style)
            }
        }
    }

    // 编号规则同 GitHub：按引用在正文中首次出现的顺序递增；从未被引用的定义
    // 排在后面，也给一个号，免得渲染时没有锚点。
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for (_, label, _) in &footnote_refs {
        if !numbers.contains_key(label) {
            let n = order.len() + 1;
            numbers.insert(label.clone(), n);
            order.push(label.clone());
        }
    }
    for (_, label) in &footnote_defs {
        if !numbers.contains_key(label) {
            let n = order.len() + 1;
            numbers.insert(label.clone(), n);
            order.push(label.clone());
        }
    }
    let mut refs_by_label: HashMap<String, Vec<usize>> = HashMap::new();
    for (_, label, byte) in &footnote_refs {
        refs_by_label.entry(label.clone()).or_default().push(*byte);
    }

    let mut blocks = Vec::with_capacity(ranges.len());
    let mut outline = Vec::new();

    for (index, acc) in accs.into_iter().enumerate() {
        let Acc {
            mut spans,
            covered,
            containers,
            mut kind,
            table,
            list_items,
        } = acc;
        // 回填编号与回链目标：定义块拿 references，引用片段拿 number。
        if let Some(BlockKind::FootnoteDefinition {
            label,
            number,
            references,
        }) = &mut kind
        {
            *number = numbers.get(label).copied().unwrap_or(0);
            *references = refs_by_label.get(label).cloned().unwrap_or_default();
        }
        for span in &mut spans {
            if let SpanKind::FootnoteReference { label, number } = &mut span.kind {
                *number = numbers.get(label).copied().unwrap_or(0);
                span.text = format!("[{number}]");
            }
        }
        let byte = ranges[index].clone();
        let kind = kind.unwrap_or_else(|| {
            if spans.first().is_some_and(|s| s.kind == SpanKind::Rule) {
                BlockKind::Rule
            } else {
                BlockKind::Paragraph
            }
        });
        let hidden = subtract(byte.clone(), &merge(covered));
        let markers = collect_markers(&hidden, &containers, &spans);
        let table = table.map(|build| finish_table(build, &spans));
        // 列表信息不只看块类型：`> - 甲` 的块是引用，但项层级同样要能查到
        // （Tab 升降级、渲染缩进都依赖它）。只要这一块里出现过 `Item` 事件就带上。
        let list = (!list_items.is_empty()).then_some(ListInfo { items: list_items });
        // 代码块在投影完成后做一次词法着色。区间取可见片段的并集，围栏本身
        // 落在 `hidden` 里，不会被当成代码。
        let tokens = match &kind {
            BlockKind::CodeBlock { info } => {
                let content = spans
                    .iter()
                    .filter(|s| s.byte.start < s.byte.end)
                    .map(|s| s.byte.clone())
                    .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end));
                content
                    .map(|range| highlight(info.as_deref(), src, range))
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let block = Block {
            id: BlockId(index),
            kind,
            byte,
            spans,
            hidden,
            markers,
            table,
            list,
            tokens,
        };
        let block = if heading_is_bare(src, &block) {
            demote_to_paragraph(src, block)
        } else {
            block
        };
        if let BlockKind::Heading(level) = &block.kind {
            outline.push(OutlineItem {
                level: *level,
                title: block.plain_text(),
                byte_offset: block.byte.start,
                block_id: block.id,
            });
        }
        blocks.push(block);
    }

    ParseResult { blocks, outline }
}

/// 标题是否「还没成形」：`#` 之后既没有空格、也没有内容。
///
/// pulldown 按 CommonMark 把行尾的裸 `#` 也当成合法的 ATX 标题（内容为空），
/// 于是逐字输入时会出现两次跳变：敲 `#` 整行先变成一级标题（`#` 被折叠、字号
/// 变大），接着输入文字又掉回段落（`#` 重新可见、字号缩回）。
///
/// 这里把「只有 `#`、后面没有空格」的块降级成段落：标记始终可见，用户敲下空格
/// 的那一刻才升格为标题。既消灭了抖动，也与「ATX 标题必须有空格」一致。
fn heading_is_bare(src: &str, block: &Block) -> bool {
    if !matches!(block.kind, BlockKind::Heading(_)) {
        return false;
    }
    if !block.plain_text().is_empty() {
        return false;
    }
    // 内容为空时，`#` 之后只可能什么都没有（`#a` 本来就不是标题）
    let raw = src.get(block.byte.clone()).unwrap_or("");
    !raw.trim_start()
        .trim_start_matches('#')
        .chars()
        .next()
        .is_some_and(|c| c == ' ' || c == '\t')
}

/// 把未成形的标题还原成一段普通文本：`#` 原样显示、不再折叠、不进大纲。
fn demote_to_paragraph(src: &str, block: Block) -> Block {
    let mut spans = Vec::new();
    if let Some(text) = src.get(block.byte.clone()).filter(|t| !t.is_empty()) {
        spans.push(Span {
            kind: SpanKind::Text,
            byte: block.byte.clone(),
            text: text.to_owned(),
            style: Style::default(),
        });
    }
    Block {
        id: block.id,
        kind: BlockKind::Paragraph,
        byte: block.byte,
        spans,
        hidden: Vec::new(),
        markers: Vec::new(),
        table: None,
        list: None,
        tokens: Vec::new(),
    }
}

/// 把事件区间夹回块区间，文本同步裁掉被夹掉的那几个字节。
///
/// `split_blocks` 切块时用 `trim_eol` 去掉了块尾换行，而 `Event::Html` / `Event::Rule`
/// 的区间把行尾那个 `\n` 也算在内：`<div>x</div>\n` 的块是 `0..13`、片段却是 `0..14`。
/// 不夹的话最后一行会多出一个落在块外的停靠点，HTML 块还会在编辑视图里多渲染一个
/// `<br>`（凭空多一行空白）。
fn clamp_to_block(
    block: &Range<usize>,
    range: &Range<usize>,
    text: &str,
) -> (Range<usize>, String) {
    if range.end <= block.end {
        return (range.clone(), text.to_owned());
    }
    let mut byte = range.clone();
    byte.end = block.end.max(range.start);
    let mut text = text.to_owned();
    // 被夹掉的是块尾换行（`\n` 或 `\r\n`），都是单字节字符，按字节数退字符即可
    for _ in 0..(range.end - byte.end) {
        text.pop();
    }
    (byte, text)
}

/// 在 `start` 之前找最近的换行，把它登记为可见的硬换行。
///
/// 只处理块内、尚未被任何片段覆盖的换行；块首或跨块的情况直接跳过。
fn close_previous_line(src: &str, ranges: &[Range<usize>], accs: &mut [Acc], start: usize) {
    let Some(owner) = owner_of(ranges, start) else {
        return;
    };
    let Some(nl) = src.get(..start).and_then(|head| head.rfind('\n')) else {
        return;
    };
    let block = &ranges[owner];
    if nl < block.start || nl + 1 > block.end {
        return;
    }
    if accs[owner]
        .covered
        .iter()
        .any(|r| r.start <= nl && nl < r.end)
    {
        return;
    }
    accs[owner].spans.push(Span {
        kind: SpanKind::Break { hard: true },
        byte: nl..nl + 1,
        text: "\n".to_owned(),
        style: Style::default(),
    });
    accs[owner].covered.push(nl..nl + 1);
}

fn code_inner(src: &str, range: &Range<usize>) -> Range<usize> {
    let delims = src
        .get(range.clone())
        .map(|s| s.bytes().take_while(|b| *b == b'`').count())
        .unwrap_or(0);
    if delims > 0 && range.len() < delims * 2 {
        return range.clone();
    }
    let mut inner = (range.start + delims)..(range.end - delims);
    // 内联代码两端的填充空格：CommonMark 在「首尾都有空格、内容又不全是空格」时
    // 各去掉一个，pulldown 给出的 `text` 已经是去掉之后的样子。源码区间必须跟着
    // 收，否则 `span.byte` 比 `text` 宽、映射退回 `align`，里面的 `\` 被当成转义
    // 前缀，后面那个字符直接被吞：`` ` C:\a ` `` 会显示成 `C:\ `。
    // 多出来的填充空格落进差集、折叠为零宽，与真正的渲染结果一致。
    if let Some(s) = src.get(inner.clone())
        && s.len() >= 2
        && s.starts_with(' ')
        && s.ends_with(' ')
        && !s.trim().is_empty()
    {
        inner = (inner.start + 1)..(inner.end - 1);
    }
    inner
}

/// 去掉数学事件的 `$` / `$$` 定界符，只留公式源码。
///
/// 与 `code_inner` 同理：pulldown 的事件区间含定界符，不内缩的话 `$` 会被当成
/// 可见文字、差集里反而没有折叠标记。这里只砍固定长度的定界符，不数连续 `$`，
/// 这样 `$$ $x$ $$` 这类内容本身就以 `$` 开头/结尾的公式也能正确内缩。
fn math_inner(src: &str, range: &Range<usize>, display: bool) -> Range<usize> {
    let want = if display { 2 } else { 1 };
    let Some(raw) = src.get(range.clone()) else {
        return range.clone();
    };
    let bytes = raw.as_bytes();
    let has_open = bytes.iter().take(want).all(|b| *b == b'$') && bytes.len() >= want;
    let has_close = bytes.iter().rev().take(want).all(|b| *b == b'$') && bytes.len() >= want;
    if has_open && has_close && bytes.len() >= want * 2 {
        (range.start + want)..(range.end - want)
    } else {
        range.clone()
    }
}

/// 把一个数学事件落成可见片段 + 折叠定界符。
fn push_math(
    src: &str,
    ranges: &[Range<usize>],
    accs: &mut [Acc],
    range: Range<usize>,
    display: bool,
    text: &str,
    style: &Style,
) {
    if let Some(owner) = owner_of(ranges, range.start) {
        let inner = math_inner(src, &range, display);
        accs[owner].spans.push(Span {
            kind: SpanKind::Math { display },
            byte: inner.clone(),
            text: text.to_owned(),
            style: style.clone(),
        });
        accs[owner].covered.push(inner);
    }
}

fn level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn classify(tag: &Tag<'_>) -> BlockKind {
    match tag {
        Tag::Heading { level, .. } => BlockKind::Heading(level_num(*level)),
        Tag::Paragraph => BlockKind::Paragraph,
        Tag::BlockQuote(_) => BlockKind::BlockQuote,
        Tag::List(start) => BlockKind::List {
            ordered: start.is_some(),
        },
        Tag::CodeBlock(kind) => BlockKind::CodeBlock {
            info: match kind {
                CodeBlockKind::Fenced(info) => {
                    let trimmed = info.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_owned())
                }
                CodeBlockKind::Indented => None,
            },
        },
        Tag::Table(_) => BlockKind::Table,
        Tag::HtmlBlock => BlockKind::Html,
        _ => BlockKind::Paragraph,
    }
}

fn owner_of(ranges: &[Range<usize>], byte: usize) -> Option<usize> {
    let index = ranges.partition_point(|r| r.end <= byte);
    ranges.get(index).filter(|r| r.start <= byte).map(|_| index)
}

pub(crate) fn merge(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.retain(|r| r.start < r.end);
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut out: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match out.last_mut() {
            Some(last) if range.start <= last.end => {
                if range.end > last.end {
                    last.end = range.end;
                }
            }
            _ => out.push(range),
        }
    }
    out
}

pub(crate) fn subtract(total: Range<usize>, cuts: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut cursor = total.start;
    for cut in cuts {
        let start = cut.start.max(total.start);
        let end = cut.end.min(total.end);
        if start >= end {
            continue;
        }
        if start > cursor {
            out.push(cursor..start);
        }
        if end > cursor {
            cursor = end;
        }
        if cursor >= total.end {
            break;
        }
    }
    if cursor < total.end {
        out.push(cursor..total.end);
    }
    out
}

#[cfg(test)]
mod tests;
