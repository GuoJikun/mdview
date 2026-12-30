//! Markdown 解析、内联投影与文档布局（源码 byte ↔ 显示 glyph 的映射核心）。
//!
//! 设计对应 mdview 的「源码是唯一真值」：
//! - 每个顶层块都有源码字节区间；光标所在块展开为原始源码（raw），其余块折叠渲染；
//! - 每个渲染后的文字 glyph 都能映射回源码字节，支持点击定位、选区、复制；
//! - 排版交给 cosmic-text（Buffer / LayoutRun / LayoutGlyph），我们只维护映射与块布局。

use glyphon::{
    Attrs, Buffer, Color as GColor, Family, FontSystem, Metrics, Shaping, Style, Weight, Wrap,
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::theme::Palette;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlockKind {
    Paragraph,
    Heading(u8),
    Code,
    Quote,
    List,
    Hr,
    Table,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub kind: BlockKind,
    /// 分区区间（覆盖全文，包含块间空行）
    pub start: usize,
    pub end: usize,
    /// 块正文（折叠渲染时使用）
    pub content_start: usize,
    pub content_end: usize,
}

#[derive(Clone)]
struct SourceLine {
    start: usize,
    end: usize,    // 不含换行
    end_nl: usize, // 含换行
}

fn source_lines(src: &str) -> Vec<SourceLine> {
    let mut lines = Vec::new();
    let mut offset = 0usize;
    for raw in src.split_inclusive('\n') {
        let start = offset;
        let end_nl = start + raw.len();
        let mut end = end_nl;
        if end > start && src.as_bytes()[end - 1] == b'\n' {
            end -= 1;
        }
        if end > start && src.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        lines.push(SourceLine { start, end, end_nl });
        offset = end_nl;
    }
    lines
}

fn line_text<'a>(src: &'a str, line: &SourceLine) -> &'a str {
    &src[line.start..line.end]
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn is_hr(line: &str) -> bool {
    let t = line.trim();
    if t.len() < 3 {
        return false;
    }
    let mut chars = t.chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 1;
    for c in chars {
        if c != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn heading_info(src: &str, line: &SourceLine) -> Option<(u8, usize, usize)> {
    let raw = &src[line.start..line.end];
    let indent = raw.len() - raw.trim_start_matches(' ').len();
    let t = &raw[indent..];
    let hashes = t.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &t[hashes..];
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let content_off = indent + hashes;
    let content_start = line.start + content_off;
    let mut content_end = line.end;
    // 去掉闭合的 ###
    let mut bytes = src[content_start..content_end].as_bytes();
    let mut trimmed_end = content_end;
    while trimmed_end > content_start && src.as_bytes()[trimmed_end - 1].is_ascii_whitespace() {
        trimmed_end -= 1;
    }
    let mut hashes_end = trimmed_end;
    while hashes_end > content_start && src.as_bytes()[hashes_end - 1] == b'#' {
        hashes_end -= 1;
    }
    if hashes_end < trimmed_end {
        let before = &src[content_start..hashes_end];
        if before.is_empty() || before.ends_with(' ') || before.ends_with('\t') {
            content_end = hashes_end;
        }
    }
    let _ = &mut bytes;
    // 去掉前导空白
    while content_start < content_end && matches!(src.as_bytes()[content_start], b' ' | b'\t') {
        // 这里需要可变 content_start，改成在外面算
        break;
    }
    Some((hashes as u8, content_start, content_end))
}

fn heading_content_range(src: &str, line: &SourceLine) -> Option<(u8, usize, usize)> {
    let (level, mut start, mut end) = heading_info(src, line)?;
    while start < end && matches!(src.as_bytes()[start], b' ' | b'\t') {
        start += 1;
    }
    while end > start && src.as_bytes()[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    Some((level, start, end))
}

fn list_marker(line: &str) -> Option<(usize, usize)> {
    // 返回 (indent, marker_end_offset_in_line)，marker 需后跟空格
    let indent = line.len() - line.trim_start_matches(' ').len();
    let t = &line[indent..];
    if t.len() >= 2 {
        let b = t.as_bytes();
        if matches!(b[0], b'-' | b'*' | b'+') && matches!(b[1], b' ' | b'\t') {
            return Some((indent, indent + 1));
        }
        let mut digits = 0usize;
        while digits < t.len() && t.as_bytes()[digits].is_ascii_digit() {
            digits += 1;
        }
        if digits > 0 && digits < t.len() && matches!(t.as_bytes()[digits], b'.' | b')') {
            let mut k = digits + 1;
            while k < t.len() && matches!(t.as_bytes()[k], b' ' | b'\t') {
                k += 1;
            }
            if k > digits + 1
                || (digits + 1 < t.len() && matches!(t.as_bytes()[digits + 1], b' ' | b'\t'))
            {
                return Some((indent, indent + digits + 1));
            }
        }
    }
    None
}

fn is_table_sep_line(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('-') || !t.contains('|') {
        return false;
    }
    t.chars().all(|c| matches!(c, '-' | ':' | '|' | ' ' | '\t'))
}

fn table_line_cells(src: &str, line: &SourceLine) -> Vec<Range<usize>> {
    let raw = &src[line.start..line.end];
    let bytes = raw.as_bytes();
    let mut start = 0usize;
    let mut end = raw.len();
    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if start < end && bytes[start] == b'|' {
        start += 1;
    }
    if end > start && bytes[end - 1] == b'|' {
        end -= 1;
    }
    let mut cells = Vec::new();
    let mut seg_start = start;
    let mut i = start;
    while i <= end {
        let split = i == end || bytes[i] == b'|';
        if split {
            let mut a = seg_start;
            let mut b = i;
            while a < b && bytes[a].is_ascii_whitespace() {
                a += 1;
            }
            while b > a && bytes[b - 1].is_ascii_whitespace() {
                b -= 1;
            }
            cells.push(line.start + a..line.start + b);
            seg_start = i + 1;
        }
        i += 1;
    }
    cells
}

#[derive(Clone, Copy)]
struct Group {
    kind: BlockKind,
    content_start: usize,
    content_end: usize,
}

pub fn parse_blocks(src: &str) -> Vec<Block> {
    let lines = source_lines(src);
    let mut groups: Vec<Group> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = &lines[i];
        let text = line_text(src, line);
        if is_blank(text) {
            i += 1;
            continue;
        }
        let trimmed = text.trim_start();
        // 围栏代码块
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence_byte = trimmed.as_bytes()[0];
            let fence_len = trimmed.bytes().take_while(|b| *b == fence_byte).count();
            let content_start = line.end_nl.min(src.len());
            let mut j = i + 1;
            let mut content_end = src.len();
            while j < lines.len() {
                let t2 = line_text(src, &lines[j]).trim_start();
                if t2.bytes().take_while(|b| *b == fence_byte).count() >= fence_len
                    && t2
                        .chars()
                        .all(|c| c == fence_byte as char || c == ' ' || c == '\t')
                {
                    content_end = lines[j].start;
                    j += 1;
                    break;
                }
                j += 1;
            }
            // 没闭合：内容到文末
            if j == lines.len() && content_end == src.len() {
                content_end = src.len();
            }
            groups.push(Group {
                kind: BlockKind::Code,
                content_start,
                content_end,
            });
            i = j;
            continue;
        }
        // ATX 标题
        if let Some((level, cstart, cend)) = heading_content_range(src, line) {
            groups.push(Group {
                kind: BlockKind::Heading(level),
                content_start: cstart,
                content_end: cend,
            });
            i += 1;
            continue;
        }
        // 分隔线
        if is_hr(text) {
            groups.push(Group {
                kind: BlockKind::Hr,
                content_start: line.start,
                content_end: line.end,
            });
            i += 1;
            continue;
        }
        // 表格
        if text.contains('|')
            && i + 1 < lines.len()
            && is_table_sep_line(line_text(src, &lines[i + 1]))
        {
            let start = line.start;
            let mut end = line.end;
            let mut j = i + 1;
            while j < lines.len() {
                let l = &lines[j];
                if is_blank(line_text(src, l)) || !line_text(src, l).contains('|') {
                    break;
                }
                end = l.end;
                j += 1;
            }
            groups.push(Group {
                kind: BlockKind::Table,
                content_start: start,
                content_end: end,
            });
            i = j;
            continue;
        }
        // 引用
        if trimmed.starts_with('>') {
            let start = line.start;
            let mut end = line.end;
            let mut j = i + 1;
            while j < lines.len() {
                let l = &lines[j];
                if is_blank(line_text(src, l)) {
                    break;
                }
                if !line_text(src, l).trim_start().starts_with('>') {
                    break;
                }
                end = l.end;
                j += 1;
            }
            groups.push(Group {
                kind: BlockKind::Quote,
                content_start: start,
                content_end: end,
            });
            i = j;
            continue;
        }
        // 列表
        if list_marker(text).is_some() {
            let start = line.start;
            let mut end = line.end;
            let mut j = i + 1;
            while j < lines.len() {
                let l = &lines[j];
                let lt = line_text(src, l);
                if is_blank(lt) {
                    break;
                }
                if list_marker(lt).is_some() {
                    end = l.end;
                    j += 1;
                    continue;
                }
                // 缩进续行
                if lt.starts_with("  ") || lt.starts_with('\t') {
                    end = l.end;
                    j += 1;
                    continue;
                }
                break;
            }
            groups.push(Group {
                kind: BlockKind::List,
                content_start: start,
                content_end: end,
            });
            i = j;
            continue;
        }
        // 段落
        let start = line.start;
        let mut end = line.end;
        let mut j = i + 1;
        while j < lines.len() {
            let l = &lines[j];
            let lt = line_text(src, l);
            if is_blank(lt) {
                break;
            }
            let t = lt.trim_start();
            if t.starts_with("```")
                || t.starts_with("~~~")
                || heading_content_range(src, l).is_some()
                || is_hr(lt)
                || t.starts_with('>')
                || list_marker(lt).is_some()
            {
                break;
            }
            if lt.contains('|')
                && j + 1 < lines.len()
                && is_table_sep_line(line_text(src, &lines[j + 1]))
            {
                break;
            }
            end = l.end;
            j += 1;
        }
        groups.push(Group {
            kind: BlockKind::Paragraph,
            content_start: start,
            content_end: end,
        });
        i = j;
    }

    if groups.is_empty() {
        return vec![Block {
            kind: BlockKind::Paragraph,
            start: 0,
            end: src.len(),
            content_start: 0,
            content_end: 0,
        }];
    }

    let mut blocks = Vec::with_capacity(groups.len());
    for gi in 0..groups.len() {
        let g = groups[gi];
        let start = if gi == 0 { 0 } else { g.content_start };
        let end = if gi + 1 < groups.len() {
            groups[gi + 1].content_start
        } else {
            src.len()
        };
        blocks.push(Block {
            kind: g.kind,
            start,
            end,
            content_start: g.content_start.min(end),
            content_end: g.content_end.min(end).max(g.content_start.min(end)),
        });
    }
    blocks
}

// ---- 内联投影 --------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    pub image: bool,
    pub muted: bool,
}

#[derive(Clone, Debug)]
pub struct MapSeg {
    pub disp_start: usize,
    pub disp_end: usize,
    pub src_start: usize,
    pub src_end: usize,
}

#[derive(Clone, Default)]
pub struct InlineText {
    pub display: String,
    pub spans: Vec<(Range<usize>, InlineStyle)>,
    pub map: Vec<MapSeg>,
}

impl InlineText {
    fn push_seg(&mut self, text: &str, src_start: usize, src_end: usize, style: InlineStyle) {
        if text.is_empty() {
            return;
        }
        let ds = self.display.len();
        self.display.push_str(text);
        let de = self.display.len();
        self.map.push(MapSeg {
            disp_start: ds,
            disp_end: de,
            src_start,
            src_end,
        });
        if style != InlineStyle::default() {
            self.spans.push((ds..de, style));
        }
    }

    pub fn append(&mut self, other: InlineText) {
        let base = self.display.len();
        self.display.push_str(&other.display);
        for (r, s) in other.spans {
            self.spans.push((base + r.start..base + r.end, s));
        }
        for m in other.map {
            self.map.push(MapSeg {
                disp_start: base + m.disp_start,
                disp_end: base + m.disp_end,
                src_start: m.src_start,
                src_end: m.src_end,
            });
        }
    }

    pub fn push_newline(&mut self, src_pos: usize) {
        self.push_seg(
            "\n",
            src_pos,
            src_pos + 1,
            InlineStyle {
                muted: true,
                ..Default::default()
            },
        );
    }
}

#[derive(Clone, Debug)]
pub struct LinkHit {
    pub url: String,
    pub is_image: bool,
    /// 整段 `[label](url)`（或 `![alt](src)`）的源码区间
    pub range: Range<usize>,
}

/// 在源码里找包含 byte 位置的行内链接 / 图片（只解析光标所在块）。
pub fn link_at(src: &str, byte: usize) -> Option<LinkHit> {
    let blocks = parse_blocks(src);
    let block = blocks.iter().find(|b| byte >= b.start && byte <= b.end)?;
    let cs = block.content_start.min(src.len());
    let ce = block.content_end.min(src.len());
    if byte < cs || byte > ce || ce <= cs {
        return None;
    }
    let content = &src[cs..ce];
    let synthetic = format!("x{content}");
    let local = byte - cs + 1;
    let parser = Parser::new_ext(&synthetic, Options::empty()).into_offset_iter();
    for (event, range) in parser {
        let (url, is_image) = match &event {
            Event::Start(Tag::Link { dest_url, .. }) => (dest_url.to_string(), false),
            Event::Start(Tag::Image { dest_url, .. }) => (dest_url.to_string(), true),
            _ => continue,
        };
        if local >= range.start && local <= range.end {
            let s = range.start.saturating_sub(1).min(content.len());
            let e = range.end.saturating_sub(1).min(content.len());
            return Some(LinkHit {
                url,
                is_image,
                range: cs + s..cs + e,
            });
        }
    }
    None
}

pub fn render_inline(content: &str, base_src: usize) -> InlineText {
    let mut out = InlineText::default();
    if content.is_empty() {
        return out;
    }
    // 前面垫一个哨兵字符，避免片段行首的 `1. ` / `- ` / `# ` 被 pulldown-cmark 当成块语法。
    let synthetic = format!("x{content}");
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(&synthetic, opts).into_offset_iter();
    let mut stack: Vec<InlineStyle> = vec![InlineStyle::default()];
    for (event, range) in parser {
        let style = *stack.last().unwrap_or(&InlineStyle::default());
        let rel = || {
            (
                range.start.saturating_sub(1).min(content.len()),
                range.end.saturating_sub(1).min(content.len()),
            )
        };
        match event {
            Event::Start(tag) => {
                let mut s = style;
                match tag {
                    Tag::Strong => s.bold = true,
                    Tag::Emphasis => s.italic = true,
                    Tag::Strikethrough => s.strike = true,
                    Tag::Link { .. } => s.link = true,
                    Tag::Image { .. } => s.image = true,
                    _ => {}
                }
                stack.push(s);
            }
            Event::End(_) => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            Event::Text(t) => {
                let (rs, re) = rel();
                let stripped = if range.start == 0 {
                    t.strip_prefix('x').unwrap_or(&t)
                } else {
                    &t
                };
                if !stripped.is_empty() {
                    out.push_seg(stripped, base_src + rs, base_src + re, style);
                }
            }
            Event::Code(t) => {
                let mut s = style;
                s.code = true;
                let (rs, re) = rel();
                let src_start = base_src + (rs + 1).min(re);
                let src_end = base_src + re.saturating_sub(1).max(rs + 1);
                out.push_seg(&t, src_start, src_end.max(src_start), s);
            }
            Event::SoftBreak => {
                let (rs, re) = rel();
                out.push_seg(" ", base_src + rs, base_src + re.max(rs + 1), style);
            }
            Event::HardBreak => {
                let (rs, re) = rel();
                out.push_seg("\n", base_src + rs, base_src + re.max(rs + 1), style);
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                let (rs, re) = rel();
                out.push_seg(&t, base_src + rs, base_src + re.max(rs), style);
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                let (rs, re) = rel();
                out.push_seg(&t, base_src + rs, base_src + re.max(rs), style);
            }
            Event::Rule | Event::TaskListMarker(_) | Event::FootnoteReference(_) => {}
        }
    }
    out
}

// ---- 布局 ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FontKind {
    Sans,
    Serif,
    Mono,
}

#[derive(Clone, Copy)]
pub struct BaseStyle {
    pub family: FontKind,
    pub size: f32,
    pub line_height: f32,
    pub weight: Weight,
    pub color: GColor,
    pub italic: bool,
}

fn family_of(kind: FontKind) -> Family<'static> {
    match kind {
        FontKind::Sans => Family::SansSerif,
        FontKind::Serif => Family::Serif,
        FontKind::Mono => Family::Monospace,
    }
}

fn attrs_for(base: &BaseStyle, st: InlineStyle, pal: &Palette) -> Attrs<'static> {
    let mut a = Attrs::new()
        .family(family_of(base.family))
        .weight(if st.bold { Weight::BOLD } else { base.weight })
        .style(if st.italic || base.italic {
            Style::Italic
        } else {
            Style::Normal
        })
        .color(if st.link {
            crate::theme::gc(pal.link)
        } else if st.muted || st.strike {
            crate::theme::gc(pal.muted)
        } else {
            base.color
        });
    if st.code {
        a = a.family(Family::Monospace);
    }
    if st.strike {
        a = a
            .strikethrough()
            .strikethrough_color(crate::theme::gc(pal.muted));
    }
    a
}

/// 代码块着色用：按颜色区间把文本切成多段富文本（复用与 make_buffer 相同的排版路径）。
fn make_buffer_code(
    fs: &mut FontSystem,
    display: &str,
    colors: &[(Range<usize>, crate::theme::Rgba)],
    base: BaseStyle,
    width: f32,
    pal: &Palette,
) -> Buffer {
    let metrics = Metrics::new(base.size, base.line_height);
    let mut buf = Buffer::new(fs, metrics);
    let default_attrs = attrs_for(&base, InlineStyle::default(), pal);
    if display.is_empty() || colors.is_empty() {
        buf.set_text(display, &default_attrs, Shaping::Advanced, None);
    } else {
        let mut bounds = vec![0usize, display.len()];
        for (r, _) in colors {
            if r.start <= display.len() && display.is_char_boundary(r.start) {
                bounds.push(r.start);
            }
            if r.end <= display.len() && display.is_char_boundary(r.end) {
                bounds.push(r.end);
            }
        }
        bounds.sort_unstable();
        bounds.dedup();
        let mut owned: Vec<(String, Attrs<'static>)> = Vec::new();
        for w in bounds.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a >= b {
                continue;
            }
            let mut attrs = attrs_for(&base, InlineStyle::default(), pal);
            if let Some((_, c)) = colors.iter().find(|(r, _)| r.start <= a && b <= r.end) {
                attrs = attrs.color(crate::theme::gc(*c));
            }
            owned.push((display[a..b].to_string(), attrs));
        }
        let iter = owned.iter().map(|(s, a)| (s.as_str(), a.clone()));
        buf.set_rich_text(iter, &default_attrs, Shaping::Advanced, None);
    }
    buf.set_wrap(Wrap::WordOrGlyph);
    buf.set_size(Some(width.max(24.0)), None);
    buf.shape_until_scroll(fs, false);
    buf
}

struct CodeSpec {
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static [char],
    triple_quotes: bool,
    keywords: &'static [&'static str],
    case_insensitive: bool,
}

const KW_RUST: &[&str] = &[
    "fn", "let", "mut", "pub", "use", "mod", "struct", "enum", "impl", "trait", "for", "in", "if",
    "else", "match", "while", "loop", "return", "break", "continue", "const", "static", "ref",
    "move", "async", "await", "dyn", "where", "type", "unsafe", "extern", "crate", "self", "Self",
    "super", "as", "true", "false",
];
const KW_JS: &[&str] = &[
    "function",
    "const",
    "let",
    "var",
    "if",
    "else",
    "for",
    "while",
    "do",
    "return",
    "class",
    "extends",
    "new",
    "this",
    "import",
    "export",
    "from",
    "default",
    "async",
    "await",
    "try",
    "catch",
    "finally",
    "throw",
    "switch",
    "case",
    "break",
    "continue",
    "typeof",
    "instanceof",
    "null",
    "undefined",
    "true",
    "false",
    "interface",
    "type",
    "public",
    "private",
    "protected",
    "readonly",
    "enum",
    "implements",
];
const KW_PY: &[&str] = &[
    "def", "class", "return", "if", "elif", "else", "for", "while", "in", "not", "and", "or",
    "import", "from", "as", "with", "try", "except", "finally", "raise", "pass", "break",
    "continue", "lambda", "yield", "global", "nonlocal", "True", "False", "None", "async", "await",
    "is", "del", "assert",
];
const KW_GO: &[&str] = &[
    "package",
    "import",
    "func",
    "var",
    "const",
    "type",
    "struct",
    "interface",
    "if",
    "else",
    "for",
    "range",
    "return",
    "switch",
    "case",
    "default",
    "break",
    "continue",
    "go",
    "defer",
    "chan",
    "map",
    "select",
    "nil",
    "true",
    "false",
];
const KW_CLIKE: &[&str] = &[
    "int",
    "char",
    "void",
    "long",
    "short",
    "float",
    "double",
    "signed",
    "unsigned",
    "struct",
    "union",
    "enum",
    "typedef",
    "const",
    "static",
    "extern",
    "return",
    "if",
    "else",
    "for",
    "while",
    "do",
    "switch",
    "case",
    "default",
    "break",
    "continue",
    "goto",
    "sizeof",
    "class",
    "public",
    "private",
    "protected",
    "namespace",
    "using",
    "template",
    "typename",
    "new",
    "delete",
    "this",
    "true",
    "false",
    "nullptr",
    "bool",
    "string",
    "auto",
    "fun",
    "val",
    "when",
    "is",
    "in",
    "package",
    "import",
    "interface",
    "extends",
    "implements",
    "override",
    "internal",
    "data",
    "object",
    "suspend",
    "guard",
    "defer",
    "nil",
    "self",
    "mutating",
    "init",
];
const KW_SH: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac", "function",
    "return", "export", "local", "echo", "exit", "in", "select", "until", "time",
];
const KW_SQL: &[&str] = &[
    "select",
    "from",
    "where",
    "insert",
    "into",
    "values",
    "update",
    "set",
    "delete",
    "create",
    "table",
    "drop",
    "alter",
    "join",
    "left",
    "right",
    "inner",
    "outer",
    "on",
    "and",
    "or",
    "not",
    "null",
    "as",
    "order",
    "by",
    "group",
    "having",
    "limit",
    "offset",
    "distinct",
    "union",
    "primary",
    "key",
    "foreign",
    "references",
    "index",
    "view",
    "default",
    "true",
    "false",
];
const KW_JSON: &[&str] = &["true", "false", "null"];
const KW_CFG: &[&str] = &["true", "false", "null", "yes", "no", "on", "off"];

fn code_spec(lang: &str) -> Option<CodeSpec> {
    let l = lang.to_ascii_lowercase();
    let spec = match l.as_str() {
        "rust" | "rs" => CodeSpec {
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"'],
            triple_quotes: false,
            keywords: KW_RUST,
            case_insensitive: false,
        },
        "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" | "mjs" | "cjs" | "mts"
        | "cts" => CodeSpec {
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"', '\'', '`'],
            triple_quotes: false,
            keywords: KW_JS,
            case_insensitive: false,
        },
        "python" | "py" | "pyi" => CodeSpec {
            line_comments: &["#"],
            block_comment: None,
            quotes: &['"', '\''],
            triple_quotes: true,
            keywords: KW_PY,
            case_insensitive: false,
        },
        "go" | "golang" => CodeSpec {
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"', '`'],
            triple_quotes: false,
            keywords: KW_GO,
            case_insensitive: false,
        },
        "c" | "h" | "cpp" | "c++" | "cc" | "hpp" | "java" | "kt" | "kotlin" | "cs" | "csharp"
        | "swift" | "dart" | "scala" | "groovy" | "zig" | "php" | "objc" | "m" | "mm" | "proto"
        | "sol" | "solidity" => CodeSpec {
            line_comments: &["//"],
            block_comment: Some(("/*", "*/")),
            quotes: &['"', '\''],
            triple_quotes: false,
            keywords: KW_CLIKE,
            case_insensitive: false,
        },
        "sh" | "bash" | "zsh" | "shell" | "powershell" | "ps1" | "dockerfile" | "makefile"
        | "mk" | "nginx" | "conf" => CodeSpec {
            line_comments: &["#"],
            block_comment: None,
            quotes: &['"', '\''],
            triple_quotes: false,
            keywords: KW_SH,
            case_insensitive: false,
        },
        "sql" => CodeSpec {
            line_comments: &["--"],
            block_comment: Some(("/*", "*/")),
            quotes: &['\'', '"'],
            triple_quotes: false,
            keywords: KW_SQL,
            case_insensitive: true,
        },
        "lua" => CodeSpec {
            line_comments: &["--"],
            block_comment: None,
            quotes: &['"', '\''],
            triple_quotes: false,
            keywords: &[
                "function", "local", "end", "if", "then", "else", "elseif", "for", "in", "do",
                "while", "return", "nil", "true", "false", "and", "or", "not",
            ],
            case_insensitive: false,
        },
        "ruby" | "rb" | "elixir" | "ex" | "exs" | "r" | "perl" | "pl" => CodeSpec {
            line_comments: &["#"],
            block_comment: None,
            quotes: &['"', '\''],
            triple_quotes: false,
            keywords: &[
                "def", "end", "if", "else", "elsif", "unless", "while", "for", "in", "do",
                "return", "class", "module", "require", "true", "false", "nil", "and", "or", "not",
            ],
            case_insensitive: false,
        },
        "json" | "json5" => CodeSpec {
            line_comments: &[],
            block_comment: None,
            quotes: &['"'],
            triple_quotes: false,
            keywords: KW_JSON,
            case_insensitive: false,
        },
        "yaml" | "yml" | "toml" | "ini" => CodeSpec {
            line_comments: &["#"],
            block_comment: None,
            quotes: &['"', '\''],
            triple_quotes: false,
            keywords: KW_CFG,
            case_insensitive: false,
        },
        "html" | "xml" | "svg" | "vue" => CodeSpec {
            line_comments: &[],
            block_comment: Some(("<!--", "-->")),
            quotes: &['"', '\''],
            triple_quotes: false,
            keywords: &[],
            case_insensitive: false,
        },
        "css" | "scss" | "sass" => CodeSpec {
            line_comments: &[],
            block_comment: Some(("/*", "*/")),
            quotes: &['"', '\''],
            triple_quotes: false,
            keywords: &[],
            case_insensitive: false,
        },
        _ => return None,
    };
    Some(spec)
}

fn push_span(
    out: &mut Vec<(Range<usize>, crate::theme::Rgba)>,
    a: usize,
    b: usize,
    c: crate::theme::Rgba,
) {
    if b > a {
        out.push((a..b, c));
    }
}

/// 轻量词法着色：关键字 / 字符串 / 注释 / 数字；未知语言返回空（按原文显示）。
pub fn highlight_code(
    code: &str,
    lang: &str,
    pal: &Palette,
) -> Vec<(Range<usize>, crate::theme::Rgba)> {
    let mut out = Vec::new();
    let lower = lang.to_ascii_lowercase();
    if matches!(lower.as_str(), "diff" | "patch") {
        let mut off = 0usize;
        for line in code.split_inclusive('\n') {
            let t = line.trim_end_matches(['\r', '\n']);
            let color = if t.starts_with("+++") || t.starts_with("---") {
                Some(pal.syn_keyword)
            } else if t.starts_with("@@") || t.starts_with("diff ") {
                Some(pal.syn_comment)
            } else if t.starts_with('+') {
                Some(pal.syn_string)
            } else if t.starts_with('-') {
                Some(pal.syn_keyword)
            } else {
                None
            };
            if let Some(c) = color {
                push_span(&mut out, off, off + t.len(), c);
            }
            off += line.len();
        }
        return out;
    }
    let Some(spec) = code_spec(&lower) else {
        return out;
    };
    let bytes = code.as_bytes();
    let mut i = 0usize;
    while i < code.len() {
        if let Some((open, close)) = spec.block_comment {
            if code[i..].starts_with(open) {
                let end = code[i + open.len()..]
                    .find(close)
                    .map(|p| i + open.len() + p + close.len())
                    .unwrap_or(code.len());
                push_span(&mut out, i, end, pal.syn_comment);
                i = end;
                continue;
            }
        }
        let mut line_comment_hit = false;
        for lc in spec.line_comments {
            if code[i..].starts_with(lc) {
                let end = code[i..].find('\n').map(|p| i + p).unwrap_or(code.len());
                push_span(&mut out, i, end, pal.syn_comment);
                i = end;
                line_comment_hit = true;
                break;
            }
        }
        if line_comment_hit {
            continue;
        }
        let ch = code[i..].chars().next().unwrap();
        // 字符串
        let triple = if spec.triple_quotes
            && (code[i..].starts_with("\"\"\"") || code[i..].starts_with("'''"))
        {
            Some(if code[i..].starts_with("\"\"\"") {
                "\"\"\""
            } else {
                "'''"
            })
        } else {
            None
        };
        if triple.is_some() || spec.quotes.contains(&ch) {
            let quote: &str = triple.unwrap_or(&code[i..i + ch.len_utf8()]);
            let start = i;
            let mut j = i + quote.len();
            while j < code.len() {
                if code[j..].starts_with('\\') {
                    let mut k = j + 1;
                    if let Some(c) = code[k..].chars().next() {
                        k += c.len_utf8();
                    }
                    j = k;
                    continue;
                }
                if code[j..].starts_with(quote) {
                    j += quote.len();
                    break;
                }
                if quote.len() == 1 && code[j..].starts_with('\n') {
                    break;
                }
                j += code[j..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            }
            push_span(&mut out, start, j.min(code.len()), pal.syn_string);
            i = j.min(code.len());
            continue;
        }
        // 数字
        if ch.is_ascii_digit() {
            let start = i;
            let mut j = i;
            while j < code.len() {
                let c = code[j..].chars().next().unwrap();
                let exp_sign = (c == '+' || c == '-')
                    && j > start
                    && matches!(bytes.get(j - 1), Some(b'e' | b'E'));
                if c.is_ascii_alphanumeric() || c == '_' || c == '.' || exp_sign {
                    j += c.len_utf8();
                } else {
                    break;
                }
            }
            push_span(&mut out, start, j, pal.syn_number);
            i = j;
            continue;
        }
        // 标识符 / 关键字
        if ch.is_alphabetic() || ch == '_' {
            let start = i;
            let mut j = i;
            while j < code.len() {
                let c = code[j..].chars().next().unwrap();
                if c.is_alphanumeric() || c == '_' {
                    j += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &code[start..j];
            let kw = if spec.case_insensitive {
                spec.keywords.iter().any(|k| k.eq_ignore_ascii_case(word))
            } else {
                spec.keywords.contains(&word)
            };
            if kw {
                push_span(&mut out, start, j, pal.syn_keyword);
            }
            i = j;
            continue;
        }
        i += ch.len_utf8();
    }
    out
}

fn make_buffer(
    fs: &mut FontSystem,
    display: &str,
    spans: &[(Range<usize>, InlineStyle)],
    base: BaseStyle,
    width: f32,
    pal: &Palette,
) -> Buffer {
    let metrics = Metrics::new(base.size, base.line_height);
    let mut buf = Buffer::new(fs, metrics);
    let default_attrs = attrs_for(&base, InlineStyle::default(), pal);
    if display.is_empty() {
        buf.set_text("", &default_attrs, Shaping::Advanced, None);
    } else {
        // 收集所有边界，按字符边界切片
        let mut bounds = vec![0usize, display.len()];
        for (r, _) in spans {
            if r.start <= display.len() && display.is_char_boundary(r.start) {
                bounds.push(r.start);
            }
            if r.end <= display.len() && display.is_char_boundary(r.end) {
                bounds.push(r.end);
            }
        }
        bounds.sort_unstable();
        bounds.dedup();
        let mut owned: Vec<(String, Attrs<'static>)> = Vec::new();
        for w in bounds.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a >= b {
                continue;
            }
            let style = spans
                .iter()
                .find(|(r, _)| r.start <= a && b <= r.end)
                .map(|(_, s)| *s)
                .unwrap_or_default();
            let text = &display[a..b];
            owned.push((text.to_string(), attrs_for(&base, style, pal)));
        }
        let iter = owned.iter().map(|(s, a)| (s.as_str(), a.clone()));
        buf.set_rich_text(iter, &default_attrs, Shaping::Advanced, None);
    }
    buf.set_wrap(Wrap::WordOrGlyph);
    buf.set_size(Some(width.max(24.0)), None);
    buf.shape_until_scroll(fs, false);
    buf
}

pub fn buffer_height(buf: &Buffer, fallback: f32) -> f32 {
    let mut h = 0.0f32;
    let mut any = false;
    for run in buf.layout_runs() {
        any = true;
        h = h.max(run.line_top + run.line_height);
    }
    if any && h > 0.0 { h } else { fallback }
}

pub fn line_starts_of(text: &str) -> Vec<usize> {
    let mut v = vec![0usize];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            v.push(i + 1);
        }
    }
    v
}

pub fn map_disp_to_src(map: &[MapSeg], disp: usize) -> Option<usize> {
    if map.is_empty() {
        return None;
    }
    for m in map {
        if disp >= m.disp_start && disp <= m.disp_end {
            let dlen = m.disp_end - m.disp_start;
            let slen = m.src_end - m.src_start;
            if dlen == 0 {
                return Some(m.src_start);
            }
            let off = disp - m.disp_start;
            if off == 0 {
                return Some(m.src_start);
            }
            if off == dlen {
                return Some(m.src_end);
            }
            if dlen == slen {
                return Some(m.src_start + off);
            }
            let frac = off as f32 / dlen as f32;
            let add = ((slen as f32) * frac).floor() as usize;
            return Some(m.src_start + add.min(slen));
        }
    }
    if disp < map[0].disp_start {
        Some(map[0].src_start)
    } else {
        Some(map[map.len() - 1].src_end)
    }
}

/// 字素覆盖的显示区间映射到源码区间
pub fn map_disp_range_to_src(map: &[MapSeg], start: usize, end: usize) -> Option<(usize, usize)> {
    if map.is_empty() {
        return None;
    }
    if end <= start {
        let p = map_disp_to_src(map, start)?;
        return Some((p, p));
    }
    let s = map_disp_to_src(map, start)?;
    let e = map_disp_to_src(map, end)?;
    Some((s.min(e), s.max(e)))
}

#[derive(Clone)]
pub struct LaidText {
    pub buf: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub map: Vec<MapSeg>,
    pub line_starts: Vec<usize>,
    pub font_size: f32,
    pub line_height: f32,
}

#[derive(Clone)]
pub enum BlockDecor {
    None,
    Code {
        lang: String,
    },
    Quote,
    Hr,
    Table {
        rows: usize,
        cols: usize,
        cell_rects: Vec<[f32; 4]>,
        header_rows: usize,
    },
}

#[derive(Clone)]
pub struct LaidBlock {
    pub kind: BlockKind,
    pub start: usize,
    pub end: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub texts: Range<usize>,
    pub active: bool,
    pub decor: BlockDecor,
}

#[derive(Clone)]
pub struct Heading {
    pub level: u8,
    pub title: String,
    pub block_index: usize,
    pub y: f32,
}

/// 独立成段的图片：图片块在内容坐标里的位置与尺寸。
#[derive(Clone, Debug)]
pub struct PlacedImage {
    pub path: PathBuf,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// 图片所在段落的源码区间（用于聚焦态描边与原子删除）
    pub block_start: usize,
    pub block_end: usize,
}

pub struct DocLayout {
    pub texts: Vec<LaidText>,
    pub blocks: Vec<LaidBlock>,
    pub buffers: Vec<Buffer>,
    pub total_height: f32,
    pub outline: Vec<Heading>,
    pub images: Vec<PlacedImage>,
    pub empty: bool,
    pub content_width: f32,
}

pub struct LayoutConfig<'a> {
    pub content_width: f32,
    pub font_size: f32,
    pub reading: bool,
    pub source_mode: bool,
    pub active_block: Option<usize>,
    pub palette: &'a Palette,
    pub font_kind: FontKind,
    /// 文档所在目录：用于解析相对路径图片（未保存文档为 None）。
    pub base_dir: Option<&'a Path>,
}

impl DocLayout {
    pub fn block_at_source(&self, src: usize) -> Option<usize> {
        for (i, b) in self.blocks.iter().enumerate() {
            if src >= b.start && src <= b.end {
                return Some(i);
            }
        }
        None
    }

    pub fn caret_rect(&self, src: usize) -> Option<[f32; 4]> {
        // 图片块是原子，没有文本项：光标由聚焦描边表达，不画文本 caret
        if self
            .images
            .iter()
            .any(|img| src >= img.block_start && src <= img.block_end)
        {
            return None;
        }
        let mut best: Option<(usize, [f32; 4])> = None;
        for block in &self.blocks {
            for ti in block.texts.clone() {
                let Some(t) = self.texts.get(ti) else {
                    continue;
                };
                let Some(buf) = self.buffers.get(t.buf) else {
                    continue;
                };
                let mut lo = usize::MAX;
                let mut hi = 0usize;
                for m in &t.map {
                    lo = lo.min(m.src_start);
                    hi = hi.max(m.src_end);
                }
                if lo == usize::MAX {
                    // 空段落 / 空块：没有映射段，光标画在块首
                    if src >= block.start
                        && src <= block.end
                        && best.as_ref().is_none_or(|(d, _)| *d > 0)
                    {
                        if let Some(rect) = caret_in_buffer(buf, t, 0) {
                            best = Some((0, rect));
                        }
                    }
                    continue;
                }
                let dist = if src < lo {
                    lo - src
                } else if src > hi {
                    src - hi
                } else {
                    0
                };
                if best.as_ref().is_some_and(|(d, _)| *d <= dist) {
                    continue;
                }
                if let Some(disp) = map_src_to_disp(&t.map, src) {
                    if let Some(rect) = caret_in_buffer(buf, t, disp) {
                        best = Some((dist, rect));
                    }
                }
            }
        }
        best.map(|(_, r)| r)
    }

    /// 源码 byte 所在视觉行的行首（end=false）或行尾（end=true）对应的源码 byte。
    pub fn visual_line_edge(&self, src: usize, end: bool) -> Option<usize> {
        for block in &self.blocks {
            for ti in block.texts.clone() {
                let t = self.texts.get(ti)?;
                let buf = self.buffers.get(t.buf)?;
                let mut lo = usize::MAX;
                let mut hi = 0usize;
                for m in &t.map {
                    lo = lo.min(m.src_start);
                    hi = hi.max(m.src_end);
                }
                if lo == usize::MAX || src < lo || src > hi {
                    continue;
                }
                let disp = map_src_to_disp(&t.map, src)?;
                let mut chosen: Option<(usize, usize)> = None;
                for run in buf.layout_runs() {
                    let (ls, le) = run_line_range(t, &run);
                    if disp >= ls && disp <= le {
                        chosen = Some((ls, le));
                        if disp < le {
                            break;
                        }
                    }
                }
                let (ls, le) = chosen?;
                let target = if end { le } else { ls };
                return map_disp_to_src(&t.map, target);
            }
        }
        None
    }
}

/// 源码 byte → 显示 byte（反向映射；落在隐藏标记/间隙里时吸附到相邻片段边界）。
pub fn map_src_to_disp(map: &[MapSeg], src: usize) -> Option<usize> {
    if map.is_empty() {
        return None;
    }
    for m in map {
        if src >= m.src_start && src <= m.src_end {
            let slen = m.src_end - m.src_start;
            let dlen = m.disp_end - m.disp_start;
            if slen == 0 {
                return Some(m.disp_start);
            }
            let off = src - m.src_start;
            if off == 0 {
                return Some(m.disp_start);
            }
            if off >= slen {
                return Some(m.disp_end);
            }
            if slen == dlen {
                return Some(m.disp_start + off);
            }
            let frac = off as f32 / slen as f32;
            return Some(m.disp_start + ((dlen as f32) * frac).floor() as usize);
        }
    }
    let mut prev_end: Option<usize> = None;
    for m in map {
        if src < m.src_start {
            return Some(prev_end.unwrap_or(m.disp_start));
        }
        prev_end = Some(m.disp_end);
    }
    prev_end.or_else(|| map.last().map(|m| m.disp_end))
}

/// cosmic-text 的一个 LayoutRun 是一条**视觉行**（软换行后的那一段），
/// `run.glyphs` 的 start/end 是相对所在逻辑行的字节偏移，`t.line_starts[run.line_i]`
/// 给出该逻辑行的起点。返回这条视觉行覆盖的显示 byte 区间（半开，不含行尾换行）。
pub fn run_line_range(t: &LaidText, run: &glyphon::LayoutRun<'_>) -> (usize, usize) {
    let base = t.line_starts.get(run.line_i).copied().unwrap_or(0);
    let gs = run.glyphs.first().map(|g| g.start).unwrap_or(0);
    let ge = run.glyphs.last().map(|g| g.end).unwrap_or(gs);
    (base + gs, base + ge)
}

/// 在某个 LaidText 里根据显示 byte 偏移算光标矩形（相对内容坐标）
pub fn caret_in_buffer(buf: &Buffer, t: &LaidText, disp: usize) -> Option<[f32; 4]> {
    let mut runs = buf.layout_runs().peekable();
    if runs.peek().is_none() {
        return Some([t.x, t.y, 2.0, t.line_height]);
    }
    let mut last: Option<[f32; 4]> = None;
    for run in buf.layout_runs() {
        let base = t.line_starts.get(run.line_i).copied().unwrap_or(0);
        let first = run.glyphs.first().map(|g| base + g.start).unwrap_or(base);
        let last_end = run.glyphs.last().map(|g| base + g.end).unwrap_or(base);
        let center_y = t.y + run.line_top;
        let h = run.line_height.max(t.line_height * 0.8);
        if disp >= first && disp <= last_end {
            let mut x = t.x;
            for g in run.glyphs {
                let gs = base + g.start;
                let ge = base + g.end;
                if disp >= ge {
                    x = t.x + g.x + g.w;
                } else if disp > gs {
                    let frac = (disp - gs) as f32 / (ge - gs).max(1) as f32;
                    x = t.x + g.x + g.w * frac;
                    break;
                } else {
                    x = t.x + g.x;
                    break;
                }
            }
            return Some([x, center_y + (run.line_height - h) * 0.5, 2.0, h]);
        }
        // 不在这一行里：记下最后一行行尾，供超出行范围的光标兜底
        let x = t.x + run.line_w;
        last = Some([x, center_y + (run.line_height - h) * 0.5, 2.0, h]);
    }
    last.or_else(|| Some([t.x, t.y, 2.0, t.line_height]))
}

/// 命中测试：local_x / local_y 相对于该文字块左上角；返回显示文本 byte 偏移
pub fn hit_buffer_disp(buf: &Buffer, t: &LaidText, local_x: f32, local_y: f32) -> usize {
    let mut last_disp = 0usize;
    for run in buf.layout_runs() {
        let base = t.line_starts.get(run.line_i).copied().unwrap_or(0);
        let top = run.line_top;
        let bottom = top + run.line_height;
        let last_end = run.glyphs.last().map(|g| base + g.end).unwrap_or(base);
        last_disp = last_disp.max(last_end);
        if local_y >= top && local_y <= bottom {
            for g in run.glyphs {
                let gs = base + g.start;
                let ge = base + g.end;
                let x0 = g.x;
                let x1 = x0 + g.w;
                if local_x < x0 {
                    return gs;
                }
                if local_x <= x1 {
                    if g.w > 0.0 && local_x > x0 + g.w * 0.5 {
                        return ge;
                    }
                    return gs;
                }
            }
            return last_end;
        }
    }
    last_disp
}

fn push_text_item(
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Buffer>,
    buf: Buffer,
    x: f32,
    y: f32,
    width: f32,
    fallback_h: f32,
    map: Vec<MapSeg>,
    line_starts: Vec<usize>,
    font_size: f32,
    line_height: f32,
) -> usize {
    let height = buffer_height(&buf, fallback_h);
    let idx = buffers.len();
    buffers.push(buf);
    texts.push(LaidText {
        buf: idx,
        x,
        y,
        width,
        height,
        map,
        line_starts,
        font_size,
        line_height,
    });
    idx
}

fn identity_map(len: usize, src_start: usize) -> (Vec<MapSeg>, Vec<usize>) {
    let map = if len == 0 {
        Vec::new()
    } else {
        vec![MapSeg {
            disp_start: 0,
            disp_end: len,
            src_start,
            src_end: src_start + len,
        }]
    };
    (map, line_starts_of_len_for_raw(src_start, len))
}

fn line_starts_of_len_for_raw(_start: usize, _len: usize) -> Vec<usize> {
    vec![0]
}

pub fn build_layout(src: &str, fs: &mut FontSystem, cfg: &LayoutConfig) -> DocLayout {
    let pal = cfg.palette;
    let width = cfg.content_width.max(120.0);
    let mut texts: Vec<LaidText> = Vec::new();
    let mut buffers: Vec<Buffer> = Vec::new();
    let mut laid_blocks: Vec<LaidBlock> = Vec::new();
    let mut outline: Vec<Heading> = Vec::new();

    if cfg.source_mode {
        let line_height = 22.1;
        let base = BaseStyle {
            family: FontKind::Mono,
            size: 13.0,
            line_height,
            weight: Weight::NORMAL,
            color: crate::theme::gc(pal.fg),
            italic: false,
        };
        let buf = make_buffer(fs, src, &[], base, width, pal);
        let (map, _) = identity_map(src.len(), 0);
        let starts = line_starts_of(src);
        let ti = push_text_item(
            &mut texts,
            &mut buffers,
            buf,
            0.0,
            0.0,
            width,
            line_height,
            map,
            starts,
            13.0,
            line_height,
        );
        let h = texts[ti].height;
        laid_blocks.push(LaidBlock {
            kind: BlockKind::Paragraph,
            start: 0,
            end: src.len(),
            x: 0.0,
            y: 0.0,
            width,
            height: h,
            texts: ti..ti + 1,
            active: true,
            decor: BlockDecor::None,
        });
        return DocLayout {
            texts,
            blocks: laid_blocks,
            buffers,
            total_height: h,
            outline,
            images: Vec::new(),
            empty: src.is_empty(),
            content_width: width,
        };
    }

    let blocks = parse_blocks(src);
    let body_size = cfg.font_size;
    let body_lh = if cfg.reading {
        body_size * 1.95
    } else {
        body_size * 1.85
    };
    let body_color = crate::theme::gc(pal.fg);
    let mut placed_images: Vec<PlacedImage> = Vec::new();
    let mut y = 0.0f32;
    let empty = src.trim().is_empty();

    for (bi, block) in blocks.iter().enumerate() {
        let active = cfg.active_block == Some(bi) && !cfg.reading;
        let is_first = bi == 0;

        // 块内上边距
        let top_margin = match block.kind {
            BlockKind::Heading(level) => {
                let em = heading_em(level);
                body_size * em * 1.5
            }
            BlockKind::Quote => 2.0,
            BlockKind::Table => 2.0,
            _ => 0.0,
        };
        let block_y = y + top_margin;
        let text_start = texts.len();

        let mut decor = BlockDecor::None;
        let mut block_height = body_lh;
        let mut block_x = 0.0f32;
        let mut block_width = width;
        let mut block_kind = block.kind;

        // 独立成段的图片：能读到本地文件就按真实像素尺寸占位，由 GPU 层绘制纹理。
        // 图片在所见即所得里始终按图片渲染（不随光标进入展开成源码，避免「图片一聚焦就消失成
        // 原始 Markdown」）；要改路径/alt 请到源码视图。
        if block.kind == BlockKind::Paragraph {
            let content = src
                .get(block.content_start.min(src.len())..block.content_end.min(src.len()))
                .unwrap_or("");
            if let Some((url, _alt)) = sole_image(content) {
                if let Some(path) = crate::images::resolve(cfg.base_dir, &url) {
                    if let Some((iw, ih)) = crate::images::dims(&path) {
                        let scale = (width / iw as f32).min(1.0).max(0.01);
                        let w = (iw as f32 * scale).min(width);
                        let h = ih as f32 * scale;
                        let img_y = block_y + 6.0;
                        placed_images.push(PlacedImage {
                            path,
                            x: 0.0,
                            y: img_y,
                            w,
                            h,
                            block_start: block.content_start.min(src.len()),
                            block_end: block.content_end.min(src.len()),
                        });
                        laid_blocks.push(LaidBlock {
                            kind: block.kind,
                            start: block.start,
                            end: block.end,
                            x: 0.0,
                            y: block_y,
                            width,
                            height: h + 8.0,
                            texts: text_start..text_start,
                            active: false,
                            decor: BlockDecor::None,
                        });
                        y = img_y + h + body_size * 1.1;
                        continue;
                    }
                }
            }
        }

        if active {
            // 原始源码模式（展开标记）；去掉末尾空行避免把块间距撑得过大
            let raw_full = src.get(block.start..block.end).unwrap_or("");
            let raw = raw_full.trim_end_matches(['\n', '\r']);
            let (family, size, lh, weight) = match block.kind {
                BlockKind::Code => (FontKind::Mono, 13.0, 22.1, Weight::NORMAL),
                BlockKind::Heading(level) => {
                    let em = heading_em(level);
                    (
                        cfg.font_kind,
                        body_size * em,
                        body_size * em * 1.35,
                        Weight::BOLD,
                    )
                }
                _ => (cfg.font_kind, body_size, body_lh, Weight::NORMAL),
            };
            let base = BaseStyle {
                family,
                size,
                line_height: lh,
                weight,
                color: body_color,
                italic: false,
            };
            let mut map = Vec::new();
            let starts = line_starts_of(raw);
            if !raw.is_empty() {
                map.push(MapSeg {
                    disp_start: 0,
                    disp_end: raw.len(),
                    src_start: block.start,
                    src_end: block.start + raw.len(),
                });
            }
            let buf = make_buffer(fs, raw, &[], base, width, pal);
            let ti = push_text_item(
                &mut texts,
                &mut buffers,
                buf,
                0.0,
                block_y,
                width,
                lh,
                map,
                starts,
                size,
                lh,
            );
            block_height = texts[ti].height;
            if matches!(block.kind, BlockKind::Code) {
                decor = BlockDecor::Code {
                    lang: String::new(),
                };
            }
        } else {
            match block.kind {
                BlockKind::Heading(level) => {
                    let em = heading_em(level);
                    let size = body_size * em;
                    let lh = size * 1.35;
                    let content =
                        &src[block.content_start.min(src.len())..block.content_end.min(src.len())];
                    let inline = render_inline(content, block.content_start);
                    let base = BaseStyle {
                        family: cfg.font_kind,
                        size,
                        line_height: lh,
                        weight: Weight::BOLD,
                        color: body_color,
                        italic: false,
                    };
                    let title = inline.display.trim().replace('\n', " ");
                    let buf = make_buffer(fs, &inline.display, &inline.spans, base, width, pal);
                    let starts = line_starts_of(&inline.display);
                    let ti = push_text_item(
                        &mut texts,
                        &mut buffers,
                        buf,
                        0.0,
                        block_y,
                        width,
                        lh,
                        inline.map,
                        starts,
                        size,
                        lh,
                    );
                    block_height = texts[ti].height;
                    outline.push(Heading {
                        level,
                        title,
                        block_index: bi,
                        y: block_y,
                    });
                }
                BlockKind::Paragraph => {
                    let content =
                        &src[block.content_start.min(src.len())..block.content_end.min(src.len())];
                    let inline = render_inline(content, block.content_start);
                    let base = BaseStyle {
                        family: cfg.font_kind,
                        size: body_size,
                        line_height: body_lh,
                        weight: Weight::NORMAL,
                        color: body_color,
                        italic: false,
                    };
                    let buf = make_buffer(fs, &inline.display, &inline.spans, base, width, pal);
                    let starts = line_starts_of(&inline.display);
                    let ti = push_text_item(
                        &mut texts,
                        &mut buffers,
                        buf,
                        0.0,
                        block_y,
                        width,
                        body_lh,
                        inline.map,
                        starts,
                        body_size,
                        body_lh,
                    );
                    block_height = texts[ti].height;
                }
                BlockKind::Code => {
                    render_code_block(
                        src,
                        block,
                        fs,
                        pal,
                        cfg,
                        body_size,
                        block_y,
                        width,
                        &mut texts,
                        &mut buffers,
                        &mut decor,
                        &mut block_height,
                    );
                }
                BlockKind::Quote => {
                    render_quote_block(
                        src,
                        block,
                        fs,
                        pal,
                        cfg,
                        body_size,
                        body_lh,
                        block_y,
                        width,
                        &mut texts,
                        &mut buffers,
                        &mut block_height,
                    );
                    block_x = 0.0;
                    block_width = width;
                    decor = BlockDecor::Quote;
                }
                BlockKind::List => {
                    render_list_block(
                        src,
                        block,
                        fs,
                        pal,
                        cfg,
                        body_size,
                        body_lh,
                        block_y,
                        width,
                        &mut texts,
                        &mut buffers,
                        &mut block_height,
                    );
                }
                BlockKind::Hr => {
                    block_height = 22.0;
                    decor = BlockDecor::Hr;
                }
                BlockKind::Table => {
                    render_table_block(
                        src,
                        block,
                        fs,
                        pal,
                        cfg,
                        body_size,
                        block_y,
                        width,
                        &mut texts,
                        &mut buffers,
                        &mut decor,
                        &mut block_height,
                    );
                }
            }
        }
        let _ = &mut block_kind;

        let bottom_margin = match block.kind {
            BlockKind::Heading(level) => {
                let em = heading_em(level);
                body_size * em * 0.6
            }
            BlockKind::Hr => body_size * 0.9,
            _ => body_size * 1.1,
        };

        laid_blocks.push(LaidBlock {
            kind: block.kind,
            start: block.start,
            end: block.end,
            x: block_x,
            y: block_y,
            width: block_width,
            height: block_height,
            texts: text_start..texts.len(),
            active,
            decor,
        });
        y = block_y + block_height + bottom_margin;
    }

    // 空文档也要留出光标高度（由 app 层处理空状态卡片）
    DocLayout {
        texts,
        blocks: laid_blocks,
        buffers,
        total_height: (y - body_size * 1.1).max(0.0),
        outline,
        images: placed_images,
        empty,
        content_width: width,
    }
}

/// 光标位置若是「独立成段的图片」（`![alt](src)` 单独成段），返回该段内容的源码区间。
pub fn image_block_at(text: &str, pos: usize) -> Option<Range<usize>> {
    for block in parse_blocks(text) {
        if block.kind != BlockKind::Paragraph {
            continue;
        }
        let cs = block.content_start.min(text.len());
        let ce = block.content_end.min(text.len());
        if pos < cs || pos > ce {
            continue;
        }
        let Some(content) = text.get(cs..ce) else {
            continue;
        };
        if sole_image(content).is_some() {
            return Some(cs..ce);
        }
    }
    None
}

/// 段落内容是否只有一个图片（`![alt](src)`），是则返回 (地址, alt)。
fn sole_image(content: &str) -> Option<(String, String)> {
    let trimmed = content.trim();
    if !trimmed.starts_with("![") {
        return None;
    }
    let parser = Parser::new_ext(trimmed, Options::empty()).into_offset_iter();
    let mut url: Option<String> = None;
    let mut alt = String::new();
    let mut in_image = false;
    let mut closed = false;
    for (event, _range) in parser {
        match event {
            Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) => {}
            Event::Start(Tag::Image { dest_url, .. }) if !closed && url.is_none() => {
                url = Some(dest_url.to_string());
                in_image = true;
            }
            Event::End(TagEnd::Image) if in_image => {
                in_image = false;
                closed = true;
            }
            Event::Text(t) if in_image => alt.push_str(&t),
            Event::Code(t) if in_image => alt.push_str(&t),
            Event::SoftBreak | Event::HardBreak if in_image => alt.push(' '),
            _ => return None,
        }
    }
    if closed { url.map(|u| (u, alt)) } else { None }
}

fn heading_em(level: u8) -> f32 {
    match level {
        1 => 1.9,
        2 => 1.55,
        3 => 1.3,
        4 => 1.12,
        _ => 1.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_code_block(
    src: &str,
    block: &Block,
    fs: &mut FontSystem,
    pal: &Palette,
    cfg: &LayoutConfig,
    _body_size: f32,
    block_y: f32,
    width: f32,
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Buffer>,
    decor: &mut BlockDecor,
    block_height: &mut f32,
) {
    let lh = 20.8;
    let size = 13.0;
    let lang = code_lang(src, block);
    let content = src
        .get(block.content_start.min(src.len())..block.content_end.min(src.len()))
        .unwrap_or("");
    let content = content.trim_end_matches(['\n', '\r']);
    let base = BaseStyle {
        family: FontKind::Mono,
        size,
        line_height: lh,
        weight: Weight::NORMAL,
        color: crate::theme::gc(pal.fg),
        italic: false,
    };
    let colors = highlight_code(content, &lang, pal);
    let buf = make_buffer_code(fs, content, &colors, base, width - 28.0, pal);
    let mut map = Vec::new();
    if !content.is_empty() {
        map.push(MapSeg {
            disp_start: 0,
            disp_end: content.len(),
            src_start: block.content_start,
            src_end: block.content_start + content.len(),
        });
    }
    let starts = line_starts_of(content);
    let ti = push_text_item(
        texts,
        buffers,
        buf,
        14.0,
        block_y + 12.0,
        width - 28.0,
        lh,
        map,
        starts,
        size,
        lh,
    );
    *block_height = texts[ti].height + 24.0;
    *decor = BlockDecor::Code { lang };
    let _ = cfg;
}

fn code_lang(src: &str, block: &Block) -> String {
    let raw = src.get(block.start..block.end).unwrap_or("");
    let first = raw.lines().next().unwrap_or("").trim();
    let after = first.trim_start_matches('`').trim_start_matches('~').trim();
    after.split_whitespace().next().unwrap_or("").to_string()
}

fn quote_lines(src: &str, block: &Block) -> Vec<(usize, usize)> {
    // 返回每行去掉 > 前缀后的内容范围
    let mut out = Vec::new();
    let mut off = block.content_start.min(src.len());
    let end = block.content_end.min(src.len());
    while off < end {
        let nl = src[off..end].find('\n').map(|i| off + i).unwrap_or(end);
        let line_end = if nl > off && src.as_bytes()[nl - 1] == b'\r' {
            nl - 1
        } else {
            nl
        };
        let line = &src[off..line_end];
        let trimmed_indent = line.len() - line.trim_start_matches(' ').len();
        let mut cstart = off + trimmed_indent;
        if src.as_bytes().get(cstart) == Some(&b'>') {
            cstart += 1;
            if matches!(src.as_bytes().get(cstart), Some(b' ' | b'\t')) {
                cstart += 1;
            }
        }
        out.push((cstart.min(line_end), line_end));
        off = if nl < end { nl + 1 } else { end };
        if nl >= end {
            break;
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn render_quote_block(
    src: &str,
    block: &Block,
    fs: &mut FontSystem,
    pal: &Palette,
    cfg: &LayoutConfig,
    body_size: f32,
    body_lh: f32,
    block_y: f32,
    width: f32,
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Buffer>,
    block_height: &mut f32,
) {
    let mut combined = InlineText::default();
    let lines = quote_lines(src, block);
    for (idx, (cs, ce)) in lines.iter().enumerate() {
        let content = &src[*cs..*ce];
        let inline = render_inline(content, *cs);
        combined.append(inline);
        if idx + 1 < lines.len() {
            combined.push_newline(lines[idx].1);
        }
    }
    let base = BaseStyle {
        family: cfg.font_kind,
        size: body_size,
        line_height: body_lh,
        weight: Weight::NORMAL,
        color: crate::theme::gc(pal.muted),
        italic: false,
    };
    let w = width - 14.0;
    let buf = make_buffer(fs, &combined.display, &combined.spans, base, w, pal);
    let starts = line_starts_of(&combined.display);
    let ti = push_text_item(
        texts,
        buffers,
        buf,
        14.0,
        block_y,
        w,
        body_lh,
        combined.map,
        starts,
        body_size,
        body_lh,
    );
    *block_height = texts[ti].height;
}

#[allow(clippy::too_many_arguments)]
fn render_list_block(
    src: &str,
    block: &Block,
    fs: &mut FontSystem,
    pal: &Palette,
    cfg: &LayoutConfig,
    body_size: f32,
    body_lh: f32,
    block_y: f32,
    width: f32,
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Buffer>,
    block_height: &mut f32,
) {
    let mut combined = InlineText::default();
    let mut off = block.content_start.min(src.len());
    let end = block.content_end.min(src.len());
    let mut ordered_counter = 0usize;
    while off < end {
        let nl = src[off..end].find('\n').map(|i| off + i).unwrap_or(end);
        let line_end = if nl > off && src.as_bytes()[nl - 1] == b'\r' {
            nl - 1
        } else {
            nl
        };
        let line = &src[off..line_end];
        if let Some((indent, marker_end)) = list_marker(line) {
            let t = &line[indent..];
            let ordered = t.as_bytes()[0].is_ascii_digit();
            if ordered {
                ordered_counter += 1;
            } else {
                ordered_counter = 0;
            }
            let depth = (indent / 2).min(4);
            let prefix_indent = "    ".repeat(depth);
            combined.push_seg(
                &prefix_indent,
                off + indent,
                off + indent,
                InlineStyle {
                    muted: true,
                    ..Default::default()
                },
            );
            let mut content_off = indent + marker_end;
            while content_off < line.len() && matches!(line.as_bytes()[content_off], b' ' | b'\t') {
                content_off += 1;
            }
            while content_off < line.len() && !line.is_char_boundary(content_off) {
                content_off += 1;
            }
            // 任务列表
            let rest = &line[content_off..];
            let mut task_prefix: Option<&str> = None;
            if rest.len() >= 3 && rest.starts_with('[') && rest.as_bytes()[2] == b']' {
                match rest.as_bytes()[1] {
                    b' ' => task_prefix = Some("☐ "),
                    b'x' | b'X' => task_prefix = Some("☑ "),
                    b'~' => task_prefix = Some("◪ "),
                    _ => {}
                }
                if task_prefix.is_some() {
                    content_off += 3;
                    while content_off < line.len()
                        && matches!(line.as_bytes()[content_off], b' ' | b'\t')
                    {
                        content_off += 1;
                    }
                }
            }
            let marker_text = if let Some(tp) = task_prefix {
                tp.to_string()
            } else if ordered {
                let num = t.bytes().take_while(|b| b.is_ascii_digit()).count();
                format!("{}. ", &t[..num])
            } else {
                "• ".to_string()
            };
            combined.push_seg(
                &marker_text,
                off + indent,
                off + indent + marker_end.max(1),
                InlineStyle {
                    muted: true,
                    ..Default::default()
                },
            );
            let content = &line[content_off.min(line.len())..];
            let inline = render_inline(content, off + content_off.min(line.len()));
            combined.append(inline);
            if nl < end {
                combined.push_newline(line_end);
            }
        } else {
            // 续行
            let indent = line.len() - line.trim_start_matches(' ').len();
            combined.push_seg(
                &"    ".repeat((indent / 2).min(4)),
                off,
                off,
                InlineStyle {
                    muted: true,
                    ..Default::default()
                },
            );
            let content = &line[indent.min(line.len())..];
            let inline = render_inline(content, off + indent.min(line.len()));
            combined.append(inline);
            if nl < end {
                combined.push_newline(line_end);
            }
        }
        off = if nl < end { nl + 1 } else { end };
        if nl >= end {
            break;
        }
    }
    let base = BaseStyle {
        family: cfg.font_kind,
        size: body_size,
        line_height: body_lh,
        weight: Weight::NORMAL,
        color: crate::theme::gc(pal.fg),
        italic: false,
    };
    let buf = make_buffer(fs, &combined.display, &combined.spans, base, width, pal);
    let starts = line_starts_of(&combined.display);
    let ti = push_text_item(
        texts,
        buffers,
        buf,
        0.0,
        block_y,
        width,
        body_lh,
        combined.map,
        starts,
        body_size,
        body_lh,
    );
    *block_height = texts[ti].height;
}

#[allow(clippy::too_many_arguments)]
fn render_table_block(
    src: &str,
    block: &Block,
    fs: &mut FontSystem,
    pal: &Palette,
    cfg: &LayoutConfig,
    body_size: f32,
    block_y: f32,
    width: f32,
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Buffer>,
    decor: &mut BlockDecor,
    block_height: &mut f32,
) {
    let mut rows: Vec<(bool, Vec<(usize, usize)>)> = Vec::new();
    let mut off = block.content_start.min(src.len());
    let end = block.content_end.min(src.len());
    while off < end {
        let nl = src[off..end].find('\n').map(|i| off + i).unwrap_or(end);
        let line_end = if nl > off && src.as_bytes()[nl - 1] == b'\r' {
            nl - 1
        } else {
            nl
        };
        let line = &src[off..line_end];
        if line.trim().contains('|') {
            let sep = is_table_sep_line(line);
            let sl = SourceLine {
                start: off,
                end: line_end,
                end_nl: if nl < end { nl + 1 } else { end },
            };
            let cells: Vec<(usize, usize)> = table_line_cells(src, &sl)
                .into_iter()
                .map(|r| (r.start, r.end))
                .collect();
            rows.push((sep, cells));
        }
        off = if nl < end { nl + 1 } else { end };
        if nl >= end {
            break;
        }
    }
    // 列对齐：分隔行单元格 `:---:` 居中、`---:` 右对齐、其余左对齐
    let aligns: Vec<u8> = rows
        .get(1)
        .map(|(sep, cells)| {
            if *sep {
                cells
                    .iter()
                    .map(|(cs, ce)| {
                        let t = src.get(*cs..*ce).unwrap_or("").trim();
                        if t.starts_with(':') && t.ends_with(':') {
                            1
                        } else if t.ends_with(':') {
                            2
                        } else {
                            0
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            }
        })
        .unwrap_or_default();
    // 删除分隔行，标记表头行
    let mut data_rows: Vec<(bool, Vec<(usize, usize)>)> = Vec::new();
    let mut header_rows = 0usize;
    for (idx, (sep, cells)) in rows.into_iter().enumerate() {
        if sep {
            if idx == 1 && !data_rows.is_empty() {
                header_rows = 1;
            }
            continue;
        }
        if idx == 0 && header_rows == 0 {
            // 先保留，若下一行是分隔行则为表头
        }
        data_rows.push((idx == 0, cells));
    }
    if rows_empty_guard(&data_rows) {
        *block_height = 0.0;
        return;
    }
    let nrows = data_rows.len();
    let ncols = data_rows.iter().map(|(_, c)| c.len()).max().unwrap_or(1);
    let pad_x = 8.0f32;
    let pad_y = 5.0f32;
    let cell_lh = body_size * 1.5;
    if header_rows == 0 && nrows > 0 && data_rows.len() >= 1 {
        // 若第二行曾是分隔行，标记表头
        if block_and_sep(src, block) {
            header_rows = 1;
        }
    }
    let _ = header_rows;
    // 判断表头：data_rows 第一行在原始 rows 中后面紧跟了 sep
    // 重新扫描一次 header：rows 已被消耗，这里通过原文本判断第二行是分隔行
    let header_count = if first_followed_by_sep(src, block) {
        1
    } else {
        0
    };
    let _ = nrows;

    // 第一遍：每格内联 + 自然宽度
    struct CellBuild {
        inline: InlineText,
        base_size: f32,
        width: f32,
        height: f32,
    }
    let mut cells: Vec<Vec<CellBuild>> = Vec::new();
    let mut col_widths = vec![36.0f32; ncols];
    for (r, (_, row_cells)) in data_rows.iter().enumerate() {
        let is_header = r < header_count;
        let mut row_builds = Vec::new();
        for c in 0..ncols {
            let (cs, ce) = row_cells
                .get(c)
                .cloned()
                .unwrap_or((block.content_end, block.content_end));
            let content = src.get(cs..ce).unwrap_or("");
            let inline = render_inline(content, cs);
            let size = body_size * 0.94;
            let base = BaseStyle {
                family: cfg.font_kind,
                size,
                line_height: cell_lh,
                weight: if is_header {
                    Weight::BOLD
                } else {
                    Weight::NORMAL
                },
                color: crate::theme::gc(pal.fg),
                italic: false,
            };
            let buf = make_buffer(fs, &inline.display, &inline.spans, base, 2000.0, pal);
            let mut natural = 0.0f32;
            for run in buf.layout_runs() {
                natural = natural.max(run.line_w);
            }
            col_widths[c] = col_widths[c].max(natural + pad_x * 2.0);
            let h = buffer_height(&buf, cell_lh);
            row_builds.push(CellBuild {
                inline,
                base_size: size,
                width: natural,
                height: h,
            });
            // 暂存测量用 buffer，最后重新按列宽生成
        }
        cells.push(row_builds);
    }
    let content_width = width;
    let total: f32 = col_widths.iter().sum();
    if total > content_width {
        let scale = content_width / total;
        for w in &mut col_widths {
            *w = (*w * scale).max(24.0);
        }
    }
    let mut col_x = vec![0.0f32; ncols];
    let mut acc = 0.0;
    for c in 0..ncols {
        col_x[c] = acc;
        acc += col_widths[c];
    }
    let table_w = acc;

    let mut cell_rects = Vec::new();
    let mut row_y = block_y;
    let mut cursor_texts_start = texts.len();
    for (r, row_builds) in cells.into_iter().enumerate() {
        let is_header = r < header_count;
        let mut max_h = cell_lh;
        for cb in &row_builds {
            max_h = max_h.max(cb.height);
        }
        let row_h = max_h + pad_y * 2.0;
        for c in 0..ncols {
            let cw = col_widths[c];
            let cx = col_x[c];
            cell_rects.push([cx, row_y, cw, row_h]);
            if let Some(cb) = row_builds.get(c) {
                let base = BaseStyle {
                    family: cfg.font_kind,
                    size: cb.base_size,
                    line_height: cell_lh,
                    weight: if is_header {
                        Weight::BOLD
                    } else {
                        Weight::NORMAL
                    },
                    color: crate::theme::gc(pal.fg),
                    italic: false,
                };
                let inner_w = (cw - pad_x * 2.0).max(16.0);
                let buf = make_buffer(fs, &cb.inline.display, &cb.inline.spans, base, inner_w, pal);
                let text_w = buf
                    .layout_runs()
                    .map(|r| r.line_w)
                    .fold(0.0f32, f32::max)
                    .min(inner_w);
                let dx = match aligns.get(c).copied().unwrap_or(0) {
                    1 => ((inner_w - text_w) * 0.5).max(0.0),
                    2 => (inner_w - text_w).max(0.0),
                    _ => 0.0,
                };
                let starts = line_starts_of(&cb.inline.display);
                let _ = &mut cursor_texts_start;
                push_text_item(
                    texts,
                    buffers,
                    buf,
                    cx + pad_x + dx,
                    row_y + pad_y,
                    inner_w,
                    cell_lh,
                    cb.inline.map.clone(),
                    starts,
                    cb.base_size,
                    cell_lh,
                );
            }
        }
        row_y += row_h;
    }
    let _ = table_w;
    *block_height = row_y - block_y;
    *decor = BlockDecor::Table {
        rows: nrows,
        cols: ncols,
        cell_rects,
        header_rows: header_count,
    };
}

fn rows_empty_guard(v: &[(bool, Vec<(usize, usize)>)]) -> bool {
    v.is_empty()
}

fn first_followed_by_sep(src: &str, block: &Block) -> bool {
    let lines: Vec<&str> = src
        .get(block.content_start.min(src.len())..block.content_end.min(src.len()))
        .unwrap_or("")
        .lines()
        .collect();
    lines.len() >= 2 && is_table_sep_line(lines[1])
}

fn block_and_sep(_src: &str, _block: &Block) -> bool {
    false
}
