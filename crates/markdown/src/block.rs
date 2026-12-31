use std::fmt::Write as _;
use std::ops::Range;

use crate::highlight::Token;

/// 块在文档内的序号。编辑后按位置重排，不做跨版本持久化。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub usize);

/// 块类型。语义以 pulldown-cmark 的首个 Start 事件为准，不做字符串猜判。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    Heading(u8),
    Paragraph,
    List {
        ordered: bool,
    },
    BlockQuote,
    CodeBlock {
        info: Option<String>,
    },
    Table,
    Rule,
    Html,
    /// 脚注定义。`number` 按引用首次出现顺序分配，`references` 是所有指向它的
    /// 引用源码 byte 起点，供生成回链用。
    FootnoteDefinition {
        label: String,
        number: usize,
        references: Vec<usize>,
    },
}

impl BlockKind {
    pub fn label(&self) -> &'static str {
        match self {
            BlockKind::Heading(_) => "heading",
            BlockKind::Paragraph => "paragraph",
            BlockKind::List { .. } => "list",
            BlockKind::BlockQuote => "blockquote",
            BlockKind::CodeBlock { .. } => "codeblock",
            BlockKind::Table => "table",
            BlockKind::Rule => "rule",
            BlockKind::Html => "html",
            BlockKind::FootnoteDefinition { .. } => "footnote",
        }
    }
}

/// 内联样式的累计值。由 Start/End 事件栈折叠得出，渲染层据此套用 class。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style {
    pub strong: bool,
    pub emphasis: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub heading: Option<u8>,
    /// 链接目标。图片也复用此字段存 url。
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanKind {
    Text,
    Code,
    Link,
    /// 原子控件：整个 `![alt](url)` 折叠为一个节点，alt 存于 text。
    Image,
    /// 段落内换行。必须保留，隐藏它会让排版塌成一行。
    Break {
        hard: bool,
    },
    /// 分隔线，无文本，渲染为控件。
    Rule,
    /// `[ ]` / `[x]`，无文本，渲染为复选框。
    TaskMarker {
        checked: bool,
    },
    /// 脚注引用 `[^label]`。`number` 由全篇引用首次出现的顺序决定；
    /// 编辑态仍显示源码 `[^label]`，阅读态显示为上标序号并链接到定义。
    FootnoteReference {
        label: String,
        number: usize,
    },
    /// 数学公式：`$…$` / `$$…$$`。定界符折叠掉，公式源码逐字符可见、可编辑。
    /// `display` 标记是否为 `$$` 块级公式，只影响阅读态的排版，停靠点不变。
    Math {
        display: bool,
    },
}

/// 一个可见片段。
///
/// `byte` 恒为**原始源码**的字节区间；`text` 是投影出的可视文本。
/// 两者长度不一定相等：转义（`a\*b`）与 HTML 实体会让 `byte` 更长，
/// 映射时用 [`align`] 而不是简单偏移。
#[derive(Debug, Clone)]
pub struct Span {
    pub kind: SpanKind,
    pub byte: Range<usize>,
    pub text: String,
    pub style: Style,
}

impl Span {
    pub fn is_control(&self) -> bool {
        matches!(
            self.kind,
            SpanKind::Image | SpanKind::Rule | SpanKind::TaskMarker { .. }
        )
    }
}

/// 一对配对的折叠标记，例如 `**…**` 的两个 `**`、`` `…` `` 的两个反引号、
/// `[文字](url)` 的 `[` 与 `](url)`。
///
/// 编辑时必须成对处理：`**粗**` 只删掉一半会退化成可见的 `*粗**`。
/// 配对关系来自 pulldown 的容器事件（`End` 区间覆盖整个容器），不是猜的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerPair {
    /// 起始标记的源码区间（已折叠）
    pub open: Range<usize>,
    /// 结束标记的源码区间（已折叠）
    pub close: Range<usize>,
}

/// 表格列对齐方式。来自 pulldown 的 `Alignment`，重导出成公共类型供渲染层用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColumnAlign {
    #[default]
    None,
    Left,
    Center,
    Right,
}

/// 表格的一个单元格。
///
/// 源码仍是唯一真值，这里只记录「第几行第几格在源码哪一段」，供网格渲染与
/// 单元格内导航使用。`byte` 是两根竖线之间的原文（含两侧填充空格），
/// `content` 是其中真正可见的部分（可见片段的并集）；空单元格两个区间可能相等。
#[derive(Debug, Clone)]
pub struct TableCell {
    pub byte: Range<usize>,
    pub content: Range<usize>,
}

/// 表格的一行。`head` 为真表示表头（`| --- |` 之前那一行）。
#[derive(Debug, Clone)]
pub struct TableRow {
    pub head: bool,
    pub cells: Vec<TableCell>,
}

/// 表格的结构化投影：列对齐 + 逐行逐格的源码区间。
///
/// 不参与文本编辑本身，编辑永远只改源码字节；它让渲染层能把线性停靠点表
/// 铺成真正的网格，并让内核支持 Tab 跨格、行列增删。
#[derive(Debug, Clone)]
pub struct TableGrid {
    pub alignment: Vec<ColumnAlign>,
    pub rows: Vec<TableRow>,
}

impl TableGrid {
    /// 某个 byte 落在哪个单元格里，返回 (行, 列)。竖线 / 分隔行 / 换行不属于任何格。
    pub fn locate(&self, byte: usize) -> Option<(usize, usize)> {
        self.rows.iter().enumerate().find_map(|(r, row)| {
            row.cells
                .iter()
                .position(|c| c.byte.start <= byte && byte < c.byte.end)
                .map(|c| (r, c))
        })
    }

    /// 光标落在竖线 / 分隔行 / 换行上时，归到最靠近的单元格。
    /// `locate` 只认格内 byte，Tab 跨格必须有个稳定的起点。
    pub fn locate_nearest(&self, byte: usize) -> Option<(usize, usize)> {
        if let Some(hit) = self.locate(byte) {
            return Some(hit);
        }
        for (r, row) in self.rows.iter().enumerate() {
            let (first, last) = (row.cells.first()?, row.cells.last()?);
            if byte < first.byte.start {
                return Some((r, 0));
            }
            if byte < last.byte.end {
                let col = row
                    .cells
                    .iter()
                    .position(|c| byte < c.byte.end)
                    .unwrap_or(row.cells.len() - 1);
                return Some((r, col));
            }
        }
        let last = self.rows.len() - 1;
        Some((last, self.rows[last].cells.len().saturating_sub(1)))
    }

    /// 单元格的光标落点：优先落在可见内容起点，空则跳过左侧填充空格。
    pub fn caret_byte(&self, src: &str, row: usize, col: usize) -> Option<usize> {
        let cell = self.rows.get(row)?.cells.get(col)?;
        if cell.content.start < cell.content.end {
            return Some(cell.content.start);
        }
        // 空单元格：左侧的填充空格不属于可见内容，光标应落在它们之后
        let raw = src.get(cell.byte.clone()).unwrap_or("");
        let lead = raw.len() - raw.trim_start_matches([' ', '\t']).len();
        Some(
            (cell.byte.start + lead)
                .min(cell.byte.end.saturating_sub(1))
                .max(cell.byte.start),
        )
    }

    /// 线性顺序的下一格 / 上一格，越界返回 None。
    pub fn next_cell(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        if col + 1 < self.rows.get(row)?.cells.len() {
            Some((row, col + 1))
        } else if row + 1 < self.rows.len() {
            Some((row + 1, 0))
        } else {
            None
        }
    }

    pub fn prev_cell(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        if col > 0 {
            Some((row, col - 1))
        } else if row > 0 {
            let prev = row - 1;
            Some((prev, self.rows.get(prev)?.cells.len().saturating_sub(1)))
        } else {
            None
        }
    }
}

/// 列表项的结构化投影：源码 byte → 嵌套层级。
///
/// 一个列表容器会被空行切成多个块，pulldown 的 `Tag::Item` / `Tag::List`
/// 事件则给出准确的嵌套深度。这里把「第几个可见片段是一个新项的起点、
/// 它位于第几层」记下来，供渲染层还原缩进——否则三级嵌套会被拍成平级。
#[derive(Debug, Clone)]
pub struct ListItem {
    /// 该项行首标记 byte（= `Tag::Item` 事件的起点）
    pub byte: usize,
    /// 嵌套深度，0 = 最外层
    pub depth: usize,
    /// 该项所在列表是否有序
    pub ordered: bool,
    /// 紧邻该项之前的换行 byte——即把它和上一项分开的那个换行。
    /// 块首第一项为 None。渲染层据此精确判定「哪个 Break 是项边界」，
    /// 不会把项内的 Shift+Enter 误当成新项。
    pub lead_break: Option<usize>,
}

/// 列表块的结构化投影，与 `table` 一样不参与文本编辑本身。
#[derive(Debug, Clone, Default)]
pub struct ListInfo {
    pub items: Vec<ListItem>,
}

/// 一个块：完整源码区间 + 可见片段序列 + 折叠掉的标记区间。
#[derive(Debug, Clone)]
pub struct Block {
    pub id: BlockId,
    pub kind: BlockKind,
    /// 去掉尾部换行后的源码区间
    pub byte: Range<usize>,
    pub spans: Vec<Span>,
    /// 差集结果，按 byte 升序且互不相交。渲染时折叠为零宽单元。
    pub hidden: Vec<Range<usize>>,
    /// 成对标记的配对表，按 `open.start` 升序。
    pub markers: Vec<MarkerPair>,
    /// 表格的结构化投影。只有 `BlockKind::Table` 才有值。
    pub table: Option<TableGrid>,
    /// 列表项的结构化投影。只有 `BlockKind::List` 才有值。
    pub list: Option<ListInfo>,
    /// 代码块的词法着色片段。非代码块恒为空，不影响停靠点。
    pub tokens: Vec<Token>,
}

impl Block {
    /// 纯文本投影，供大纲、搜索与状态栏使用。
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            match span.kind {
                SpanKind::Break { .. } => out.push(' '),
                SpanKind::Rule | SpanKind::TaskMarker { .. } => {}
                _ => out.push_str(&span.text),
            }
        }
        out.trim().to_owned()
    }

    /// byte 落在哪个可见片段内。
    pub fn span_at(&self, byte: usize) -> Option<usize> {
        self.spans
            .iter()
            .position(|s| s.byte.start <= byte && byte < s.byte.end)
    }

    /// byte 是否落在被折叠的标记里。
    pub fn hidden_at(&self, byte: usize) -> Option<usize> {
        self.hidden
            .iter()
            .position(|r| r.start <= byte && byte < r.end)
    }

    /// 落在哪个折叠区间（整段返回，编辑时按整段处理）。
    pub fn hidden_range_at(&self, byte: usize) -> Option<Range<usize>> {
        self.hidden_at(byte).map(|i| self.hidden[i].clone())
    }

    /// byte 落在某一对标记里时返回该对，编辑时据此整对删除。
    pub fn marker_pair_at(&self, byte: usize) -> Option<&MarkerPair> {
        self.markers
            .iter()
            .find(|p| p.open.contains(&byte) || p.close.contains(&byte))
    }

    /// 以该换行 byte 为前导的那一项的深度。精确匹配 `lead_break`——
    /// 只有真正分隔两项的换行才会命中；项内 Shift+Enter 没有对应的 Item
    /// 事件、不在任何项的 `lead_break` 里，故返回 None，不会被误切成新项。
    pub fn list_depth_after(&self, break_byte: usize) -> Option<usize> {
        self.list
            .as_ref()?
            .items
            .iter()
            .find(|item| item.lead_break == Some(break_byte))
            .map(|item| item.depth)
    }

    /// 本块第一项的深度；用于块首那个没有前置 Break 的项。
    pub fn first_list_depth(&self) -> Option<usize> {
        self.list.as_ref()?.items.first().map(|item| item.depth)
    }

    /// 落在原子控件（图片、分隔线、任务框）内部时返回该片段。
    /// 这些片段的源码比可见文本长得多，删单个字节同样会毁掉语法。
    pub fn control_span_at(&self, byte: usize) -> Option<&Span> {
        self.spans
            .iter()
            .find(|s| s.is_control() && s.byte.start <= byte && byte < s.byte.end)
    }

    /// 把任意 byte 归一到最近的可见位置：落在隐藏区间时吸附到区间右侧。
    pub fn snap_visible(&self, byte: usize) -> usize {
        match self.hidden_at(byte) {
            Some(i) => self.hidden[i].end,
            None => byte,
        }
    }

    /// 渲染为 HTML 片段。阅读模式与调试输出共用，不参与编辑态排版。
    ///
    /// 列表需要 `src`：`<li>` 的边界与 `<ol start>` 的起始号只能从源码读，
    /// 片段的 byte 区间里只有位置信息，没有「这一行是不是新的一项」。
    pub fn to_html(&self, src: &str) -> String {
        let mut out = String::new();
        let tag = match &self.kind {
            BlockKind::Heading(level) => format!("h{level}"),
            BlockKind::Paragraph => "p".to_owned(),
            BlockKind::List { ordered } => if *ordered { "ol" } else { "ul" }.to_owned(),
            BlockKind::BlockQuote => "blockquote".to_owned(),
            BlockKind::CodeBlock { .. } => "pre".to_owned(),
            BlockKind::Table => "table".to_owned(),
            BlockKind::Rule => "div".to_owned(),
            BlockKind::Html => "p".to_owned(),
            // 脚注定义自带完整结构，外层不额外开标签（见下面的早退分支）
            BlockKind::FootnoteDefinition { .. } => String::new(),
        };
        // 有序列表从 3 开始时浏览器得知道，否则一律从 1 数起
        let start = match &self.kind {
            BlockKind::List { ordered: true } => {
                item_number(src, self.byte.start).filter(|n| *n != 1)
            }
            _ => None,
        };
        let open = match start {
            Some(n) => format!("<{tag} start=\"{n}\">"),
            // 阅读态是片段、没有样式外壳，边框与圆角只能内联。separate + spacing 0
            // + overflow 让 4px 圆角裁住内格，又不会让相邻单元格各画一边叠成 2px。
            None if matches!(self.kind, BlockKind::Table) => {
                "<table style=\"border-collapse:separate;border-spacing:0;border:1px solid #d0d7de;border-radius:4px;overflow:hidden\">".to_owned()
            }
            // 代码块的着色靠 `tk-*` 片段 class，外壳给一个稳定的钩子方便挂样式
            None if matches!(self.kind, BlockKind::CodeBlock { .. }) => {
                "<pre class=\"md-code\">".to_owned()
            }
            None if matches!(self.kind, BlockKind::FootnoteDefinition { .. }) => String::new(),
            None => format!("<{tag}>"),
        };
        let is_list = matches!(self.kind, BlockKind::List { .. });
        out.push_str(&format!(
            "<section class=\"md-block md-{}\" data-block=\"{}\" data-byte-start=\"{}\" data-byte-end=\"{}\">{open}",
            self.kind.label(),
            self.id.0,
            self.byte.start,
            self.byte.end
        ));
        // 脚注定义：编号 + 正文 + 回链，GitHub 风格。回链按每一处引用生成，
        // 多处的用 ↩1 ↩2 区分；id 里的 byte 是引用源码起点，保证全篇唯一。
        if let BlockKind::FootnoteDefinition {
            number, references, ..
        } = &self.kind
        {
            let _ = write!(out, "<div class=\"fn\" id=\"fn{number}\">");
            let _ = write!(out, "<span class=\"fn-num\">{number}.</span> ");
            for span in &self.spans {
                self.push_span(&mut out, span);
            }
            out.push_str("<span class=\"fn-back\">");
            for (i, byte) in references.iter().enumerate() {
                let mark = if references.len() == 1 {
                    "↩".to_owned()
                } else {
                    format!("↩{}", i + 1)
                };
                let _ = write!(out, "<a href=\"#fnref{number}_{byte}\">{mark}</a> ");
            }
            out.push_str("</span></div></section>");
            return out;
        }
        // 表格按结构化网格输出。阅读态此前只有 `<table>` 外壳没有 `<tr>/<td>`，
        // 浏览器会把一格格文本全塞进同一个隐式单元格，对齐也丢了。
        // 注意 `<table>` 外壳已由上方 `open` 按 BlockKind::Table 输出，这里只铺行与格，
        // 不能再 push 一层 `<table>`，否则得到嵌套表且只有一个闭合标签。
        if let Some(grid) = &self.table {
            for (r, row) in grid.rows.iter().enumerate() {
                out.push_str("<tr>");
                let tag = if row.head { "th" } else { "td" };
                for (col, cell) in row.cells.iter().enumerate() {
                    let align = match grid.alignment.get(col).copied().unwrap_or_default() {
                        ColumnAlign::Left => "left",
                        ColumnAlign::Center => "center",
                        ColumnAlign::Right => "right",
                        ColumnAlign::None => "",
                    };
                    let mut styles = Vec::new();
                    if !align.is_empty() {
                        styles.push(format!("text-align:{align}"));
                    }
                    styles.push("padding:.35em .7em".to_owned());
                    // 内部线只画右/下，外框由 <table> 的 border 提供
                    if col + 1 < row.cells.len() {
                        styles.push("border-right:1px solid #d0d7de".to_owned());
                    }
                    if r + 1 < grid.rows.len() {
                        styles.push("border-bottom:1px solid #d0d7de".to_owned());
                    }
                    if row.head {
                        styles.push("background:#f6f8fa;font-weight:650".to_owned());
                    }
                    out.push_str(&format!("<{tag} style=\"{}\">", styles.join(";")));
                    for span in self
                        .spans
                        .iter()
                        .filter(|s| s.byte.start >= cell.byte.start && s.byte.end <= cell.byte.end)
                    {
                        self.push_span(&mut out, span);
                    }
                    out.push_str(&format!("</{tag}>"));
                }
                out.push_str("</tr>");
            }
            out.push_str("</table></section>");
            return out;
        }
        // 列表项之间的换行在本模型里是 Break 片段，`<li>` 边界由它切出来。
        // 不切的话整份列表只有一个 `<li>`，浏览器只肯给一个序号。
        // 边界判定用投影层的 ListInfo（pulldown 的 Item 事件），不再从源码
        // 缩进猜——后者把四空格缩进的三级项误判成正文，挤进上一项。
        if is_list {
            out.push_str(&list_li_open(self.first_list_depth()));
        }
        let is_code = matches!(self.kind, BlockKind::CodeBlock { .. });
        for span in &self.spans {
            if is_list && is_item_boundary(self, span) {
                out.push_str("</li>");
                out.push_str(&list_li_open(self.list_depth_after(span.byte.start)));
                continue;
            }
            if is_code && !self.tokens.is_empty() && matches!(span.kind, SpanKind::Text) {
                self.push_code_span(&mut out, src, span);
            } else {
                self.push_span(&mut out, span);
            }
        }
        if is_list {
            out.push_str("</li>");
        }
        out.push_str(&format!("</{tag}></section>"));
        out
    }

    fn push_span(&self, out: &mut String, span: &Span) {
        match &span.kind {
            SpanKind::Break { hard } => {
                out.push_str(if *hard { "<br>" } else { " " });
            }
            SpanKind::Rule => out.push_str("<hr>"),
            SpanKind::TaskMarker { checked } => out.push_str(&format!(
                "<input type=\"checkbox\" disabled{}>",
                if *checked { " checked" } else { "" }
            )),
            SpanKind::Image => {
                let url = span.style.link.as_deref().unwrap_or("");
                out.push_str(&format!(
                    "<img src=\"{}\" alt=\"{}\">",
                    escape_attr(url),
                    escape_attr(&span.text)
                ));
            }
            SpanKind::Code => out.push_str(&format!("<code>{}</code>", escape(&span.text))),
            SpanKind::Link => out.push_str(&format!(
                "<a href=\"{}\">{}</a>",
                escape_attr(span.style.link.as_deref().unwrap_or("")),
                escape(&span.text)
            )),
            SpanKind::FootnoteReference { label, number } => {
                // 阅读态显示序号而非源码 `[^label]`，并双向链接到定义。
                // id 带 byte 偏移，避免同一脚注被多次引用时产生重复 id。
                let _ = write!(
                    out,
                    "<sup class=\"fnref\"><a id=\"fnref{number}_{}\" href=\"#fn{number}\" title=\"{}\">{number}</a></sup>",
                    span.byte.start,
                    escape_attr(label)
                );
            }
            SpanKind::Math { display } => {
                // 阅读态给出稳定钩子，由 CSS 区分行内/块级排版。源码原样输出，
                // 不引 JS 排版库：离线桌面端不依赖网络，公式在源码视图同样可见。
                let cls = if *display { "m md" } else { "m" };
                out.push_str(&format!(
                    "<code class=\"{cls}\">{}</code>",
                    escape(&span.text)
                ));
            }
            SpanKind::Text => {
                if span.style.strong {
                    out.push_str("<strong>");
                }
                if span.style.emphasis {
                    out.push_str("<em>");
                }
                if span.style.strikethrough {
                    out.push_str("<del>");
                }
                if span.style.underline {
                    out.push_str("<u>");
                }
                out.push_str(&escape(&span.text));
                if span.style.underline {
                    out.push_str("</u>");
                }
                if span.style.strikethrough {
                    out.push_str("</del>");
                }
                if span.style.emphasis {
                    out.push_str("</em>");
                }
                if span.style.strong {
                    out.push_str("</strong>");
                }
            }
        }
    }

    /// 代码块的文本片段：按 [`Token`] 切段包 `<span class="tk tk-*">`。
    ///
    /// 只有「片段文本 == 源码切片」时才按 byte 对齐；代码块里一般成立，万一
    /// 不成立（例如将来引入实体转义）就退回纯文本，宁可不上色也不能错位。
    fn push_code_span(&self, out: &mut String, src: &str, span: &Span) {
        let Some(raw) = src.get(span.byte.clone()) else {
            out.push_str(&escape(&span.text));
            return;
        };
        if raw != span.text {
            out.push_str(&escape(&span.text));
            return;
        }
        let mut pos = span.byte.start;
        for token in &self.tokens {
            let start = token.byte.start.max(span.byte.start);
            let end = token.byte.end.min(span.byte.end);
            if end <= pos || start >= span.byte.end {
                continue;
            }
            if start > pos {
                out.push_str(&escape(&src[pos..start]));
            }
            let _ = write!(
                out,
                "<span class=\"tk {}\">{}</span>",
                token.kind.class(),
                escape(&src[start..end])
            );
            pos = end;
        }
        if pos < span.byte.end {
            out.push_str(&escape(&src[pos..span.byte.end]));
        }
    }
}

#[derive(Debug, Clone)]
pub struct OutlineItem {
    pub level: u8,
    pub title: String,
    pub byte_offset: usize,
    pub block_id: BlockId,
}

#[derive(Debug, Clone, Default)]
pub struct ParseResult {
    pub blocks: Vec<Block>,
    pub outline: Vec<OutlineItem>,
}

impl ParseResult {
    pub fn source_map(&self) -> crate::sourcemap::SourceMap {
        crate::sourcemap::SourceMap::build(&self.blocks)
    }

    pub fn to_html(&self, src: &str) -> String {
        let mut out = String::new();
        for block in &self.blocks {
            out.push_str(&block.to_html(src));
            out.push('\n');
        }
        out
    }

    pub fn count<F: Fn(&BlockKind) -> bool>(&self, pred: F) -> usize {
        self.blocks.iter().filter(|b| pred(&b.kind)).count()
    }

    pub fn block(&self, id: BlockId) -> Option<&Block> {
        self.blocks.get(id.0)
    }
}

pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn escape_attr(s: &str) -> String {
    escape(s).replace('"', "&quot;")
}

/// 行首的列表标记：有序项返回原样的标记（`1.`、`2)`），其余返回 `None`。
///
/// 只认「最多三个空格缩进 + 数字 + `.`/`)` + 空白或行尾」，与 CommonMark 的
/// 列表项起始式一致；无序项（`-` / `*` / `+`）与普通正文都落到 `None`。
/// 标记文本要**原样**保留分隔符：`1)` 就该显示成 `1)`，不能被统一成 `1.`。
pub(crate) fn item_marker(src: &str, start: usize) -> Option<String> {
    item_marker_at(src, start, 3)
}

/// 同 [`item_marker`]，但放宽缩进上限。
///
/// 调用方已经从投影层确认「这一行就是列表项」（`BlockKind::List` 或
/// `list_depth_after`），缩进再深也只说明嵌套层级更深，不可能是正文。
/// 此时仍套 CommonMark 的「最多三个空格」，三级及以下的有序项就拿不到
/// 标记：`1. 甲\n    1. 乙\n        1. 丙` 里只有第一层有 `data-m`，
/// 其余退化成 CSS 项目符号，与源码里的序号对不上。
pub(crate) fn item_marker_in_list(src: &str, start: usize) -> Option<String> {
    item_marker_at(src, start, usize::MAX)
}

fn item_marker_at(src: &str, start: usize, max_indent: usize) -> Option<String> {
    let line = src.get(start..)?;
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > max_indent {
        return None;
    }
    let rest = &line[indent..];
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    // 九位以上不可能是列表标记，多半是正文恰好以数字开头
    if digits == 0 || digits > 9 {
        return None;
    }
    let delim = rest[digits..].chars().next()?;
    if delim != '.' && delim != ')' {
        return None;
    }
    // 标记之后必须是空白或行尾：`1.x` 不是列表项
    match rest[digits + 1..].chars().next() {
        None | Some(' ') | Some('\t') => Some(rest[..digits + 1].to_owned()),
        _ => None,
    }
}

/// 有序标记里的数字，供 `<ol start="N">` 使用。
pub(crate) fn item_number(src: &str, start: usize) -> Option<u64> {
    let marker = item_marker(src, start)?;
    marker[..marker.len() - 1].parse().ok()
}

/// 这个片段是不是「两项之间」：它是个换行，且其后紧随另一个列表项。
///
/// 用投影层的 `ListInfo` 判定，而不是从源码缩进猜。旧实现 `line_starts_item`
/// 把缩进 >3 空格的三级项误判成正文，导致二级、三级挤进同一个 `<li>`。
fn is_item_boundary(block: &Block, span: &Span) -> bool {
    matches!(span.kind, SpanKind::Break { .. }) && block.list_depth_after(span.byte.start).is_some()
}

/// 阅读视图的 `<li>` 起始标签。带 `data-depth` 供 CSS 缩进，并用 inline
/// `padding-left` 兜底（阅读视图 HTML 会被塞进不同外壳，未必自带对应 CSS）。
fn list_li_open(depth: Option<usize>) -> String {
    let depth = depth.unwrap_or(0);
    if depth == 0 {
        "<li>".to_owned()
    } else {
        format!(
            "<li data-depth=\"{depth}\" style=\"margin-left:{}em\">",
            depth * 2
        )
    }
}

/// 源码区间与投影文本的对齐：返回文本第 `target` 个字符在源码中的字节偏移。
///
/// 转义（`a\*b` 源码 4 字节、文本 3 字符）和 HTML 实体（`&amp;` 源码 5 字节、
/// 文本 1 字符）都会让两者不等长，不能用 `start + char_offset` 直接算。
pub fn align(src: &str, text: &str, target: usize) -> usize {
    let mut si = 0usize;
    let mut ti = 0usize;
    // 文本侧的字节游标：实体校验要拿「当前字符之后的文本」做反证，
    // 用字节游标直接切片比按字符重新计数省事。
    let mut tb = 0usize;
    let mut chars = text.chars().peekable();
    while ti < target {
        let Some(sc) = src[si..].chars().next() else {
            return src.len();
        };
        let Some(tc) = chars.next() else {
            return src.len();
        };
        ti += 1;
        tb += tc.len_utf8();
        // 转义前缀只存在于源码侧，文本侧不消耗额外字符：`a\*b` 的 4 个字节
        // 对应 3 个字符。这里必须把「前缀 + 被转义字符」一次吃掉——只跳前缀
        // 会让下一轮把 `a\\b` 的第二个反斜杠又当前缀，整体前移并吞掉末尾字符。
        if sc == '\\' && si + 1 < src.len() {
            let escaped = src[si + 1..].chars().next();
            si += 1 + escaped.map_or(0, char::len_utf8);
            continue;
        }
        // 实体在源码侧多字节、文本侧一个字符
        if sc == '&'
            && let Some(len) = entity_len(&src[si..], tc, &text[tb..])
        {
            si += len;
            continue;
        }
        si += sc.len_utf8();
    }
    si
}

/// 校验 `&…;` 是不是 pulldown 真的会解码的实体，成立时返回它在源码里的字节长度。
///
/// 只校验形状不够：`&foo;`、`&#xZZ;` 这类不合法的写法 pulldown 原样留在文本里，
/// 若这里也认作实体，源码侧会跳过 5 个字节、文本侧只消费 1 个字符，
/// 映射整体前移，后面的字符被吞掉、连停靠点都没有。
///
/// 调用方已消费掉文本里的 `&`（`decoded` 是它的位置上的字符，`text_after` 从其后
/// 开始），所以：
///
/// - 数字实体能精确解码，把解码结果和 `decoded` 比对即可；
/// - 命名实体没有表可比对，但没被解码时文本里会**原样**跟着 `name;`，拿它反证。
fn entity_len(s: &str, decoded: char, text_after: &str) -> Option<usize> {
    if !s.starts_with('&') {
        return None;
    }
    // 命名实体最长 31 个字符（`&CounterClockwiseContourIntegral;`）
    let end = s.find(';')?;
    if !(2..=32).contains(&end) {
        return None;
    }
    let len = end + 1;
    let body = &s[1..end];
    if let Some(num) = body.strip_prefix('#') {
        let (radix, digits) = match num.strip_prefix(['x', 'X']) {
            Some(hex) => (16, hex),
            None => (10, num),
        };
        if digits.is_empty() || digits.len() > 8 {
            return None;
        }
        let value = u32::from_str_radix(digits, radix).ok()?;
        // 非法码点（0、代理区）pulldown 输出替换字符 U+FFFD
        let want = char::from_u32(value)
            .filter(|c| *c != '\0')
            .unwrap_or('\u{FFFD}');
        return (decoded == want).then_some(len);
    }
    let alphabetic = body.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
    if !alphabetic || !body.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    // 没被解码时文本里原样留着 `name;`：此时绝不能按实体跳字节
    if text_after.starts_with(&s[1..len]) {
        return None;
    }
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_skips_escape_prefix() {
        // 源码 "a\*b"（4 字节），文本 "a*b"（3 字符）
        assert_eq!(align(r"a\*b", "a*b", 0), 0);
        assert_eq!(align(r"a\*b", "a*b", 2), 3);
        assert_eq!(align(r"a\*b", "a*b", 3), 4);
    }

    #[test]
    fn align_does_not_double_skip_escaped_backslash() {
        // 源码 `a\\b`（4 字节）表示文本 `a\b`（3 字符）：第二个反斜杠是被转义的
        // 字符本身，不能当前缀再跳一次——那样映射整体前移，末尾的 b 直接丢掉。
        assert_eq!(align(r"a\\b", r"a\b", 1), 1);
        assert_eq!(align(r"a\\b", r"a\b", 2), 3);
    }

    #[test]
    fn align_handles_chinese() {
        let src = "中文abc";
        let text = "中文abc";
        assert_eq!(align(src, text, 2), 6);
        assert_eq!(align(src, text, 5), 9);
    }

    #[test]
    fn align_handles_entity() {
        // 源码 "&amp;x"（6 字节），文本 "&x"（2 字符）
        assert_eq!(align("&amp;x", "&x", 1), 5);
        assert_eq!(align("&amp;x", "&x", 2), 6);
        // 数字实体同理：`&#65;x` → `Ax`
        assert_eq!(align("&#65;x", "Ax", 1), 5);
        assert_eq!(align("&#x41;x", "Ax", 1), 6);
    }

    #[test]
    fn align_does_not_treat_literal_ampersand_text_as_entity() {
        // `&foo;` 与 `&#xZZ;` 都不是合法实体，pulldown 原样留在文本里。
        // 旧实现只校验形状就把它们当实体：源码侧多跳 4 个字节、文本侧只消费
        // 1 个字符，映射整体前移，后面的字符被吞。
        assert_eq!(align("&foo; 尾", "&foo; 尾", 4), 4);
        assert_eq!(align("&#xZZ; 尾", "&#xZZ; 尾", 7), 7);
        // 同一片段里还带转义时也会走到 align，不能因为 `&` 的形状再次错位
        assert_eq!(align(r"a\* &foo; 尾", "a* &foo; 尾", 4), 5);
        assert_eq!(align(r"a\* &foo; 尾", "a* &foo; 尾", 9), 10);
        assert_eq!(align(r"a\* &foo; 尾", "a* &foo; 尾", 10), 13);
    }

    #[test]
    fn reading_html_table_has_single_wrapper_and_cells() {
        let src = "| 左 | 中 | 右 |\n| :--- | :---: | ---: |\n| a | b | c |\n";
        let parsed = crate::parse(src, crate::MarkdownParser::gfm().options());
        let html = parsed.to_html(src);
        assert_eq!(
            html.matches("<table").count(),
            1,
            "表格外壳只应有一层: {html}"
        );
        assert_eq!(html.matches("</table>").count(), 1);
        assert!(html.contains("border-radius:4px"), "缺 4px 圆角: {html}");
        assert!(html.contains("border:1px solid #d0d7de"), "缺外框: {html}");
        assert!(
            html.contains("border-right:1px solid #d0d7de"),
            "缺内部竖线: {html}"
        );
        assert!(
            html.contains("border-bottom:1px solid #d0d7de"),
            "缺内部横线: {html}"
        );
        assert_eq!(html.matches("<tr>").count(), 2, "表头 + 一行正文: {html}");
        assert_eq!(html.matches("<th").count(), 3);
        assert_eq!(html.matches("<td").count(), 3);
        assert!(html.contains("text-align:left"), "左对齐丢失: {html}");
        assert!(html.contains("text-align:center"), "居中丢失: {html}");
        assert!(html.contains("text-align:right"), "右对齐丢失: {html}");
    }

    #[test]
    fn reading_html_renders_footnote_chain() {
        let src = "正文[^a]再次[^a]。\n\n[^a]: 脚注内容。\n";
        let html = crate::parse(src, crate::MarkdownParser::gfm().options()).to_html(src);
        // 引用：上标序号 + 指向定义的链接；同一脚注两处引用都有唯一 id
        assert!(html.contains("<sup class=\"fnref\">"), "{html}");
        assert_eq!(html.matches("href=\"#fn1\"").count(), 2, "{html}");
        assert_eq!(html.matches("id=\"fnref1_").count(), 2, "{html}");
        // 定义：编号、正文、两条回链
        assert!(html.contains("<div class=\"fn\" id=\"fn1\">"), "{html}");
        assert!(html.contains("<span class=\"fn-num\">1.</span>"), "{html}");
        assert!(html.contains("脚注内容"), "{html}");
        assert_eq!(html.matches("href=\"#fnref1_").count(), 2, "{html}");
    }

    #[test]
    fn reading_html_renders_math_spans() {
        let src = "行内 $E=mc^2$ 与块级 $$\n\\int x\\,dx\n$$。\n";
        let parsed = crate::parse(src, crate::MarkdownParser::gfm().options());
        let html = parsed.to_html(src);
        assert!(html.contains("<code class=\"m\">E=mc^2</code>"), "{html}");
        // 块级公式的源码可能含首尾换行（pulldown 原样保留），只校验钩子与内容
        assert!(html.contains("<code class=\"m md\">"), "{html}");
        assert!(html.contains("\\int x\\,dx"), "{html}");
    }

    #[test]
    fn reading_html_wraps_code_tokens() {
        let src = "```rust\nlet a = 1;\n```";
        let parsed = crate::parse(src, crate::MarkdownParser::gfm().options());
        let html = parsed.to_html(src);
        assert!(html.contains("<pre class=\"md-code\">"), "{html}");
        assert!(html.contains("tk-keyword"), "缺关键字着色: {html}");
        assert!(html.contains("tk-number"), "缺数字着色: {html}");
        assert!(
            html.contains("<span class=\"tk tk-keyword\">let</span>"),
            "关键字未按片段包起来: {html}"
        );
    }
}
