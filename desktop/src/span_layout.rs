//! 停靠点驱动的排版层：以 `markdown` 的 `Block.spans` 为唯一投影来源，
//! 把每个块排成 cosmic-text Buffer，同时维护精确的「显示 byte ↔ 源码 byte」映射。
//!
//! 隐藏标记永远不进入显示文本，靠停靠点表让光标跨过它们；所有块都按可见 span 折叠渲染。

use std::ops::Range;
use std::path::Path;

use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, Weight, Wrap};
use markdown::{
    Block as MdBlock, BlockKind as MdKind, ParseResult, Span, SpanKind, Style as MdStyle,
    TokenKind, align,
};

use crate::doc::{
    BlockDecor, BlockKind, DocLayout, FontKind, Heading, LaidBlock, LaidText, MapSeg, PlacedImage,
};
use crate::theme::{Palette, Rgba, gc};

pub struct Config<'a> {
    pub content_width: f32,
    pub font_size: f32,
    pub reading: bool,
    pub source_mode: bool,
    pub palette: &'a Palette,
    pub font_kind: FontKind,
    pub base_dir: Option<&'a Path>,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct TStyle {
    bold: bool,
    semibold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
    /// 任务列表复选框符号：强制走符号字体，避免 ☑ 回退到彩色 emoji 字形
    symbol: bool,
}

fn symbol_family() -> Family<'static> {
    #[cfg(target_os = "windows")]
    {
        Family::Name("Segoe UI Symbol")
    }
    #[cfg(not(target_os = "windows"))]
    {
        Family::SansSerif
    }
}

#[derive(Clone)]
struct ISeg {
    range: Range<usize>,
    style: TStyle,
    color: Option<Rgba>,
}

#[derive(Clone, Copy)]
struct TokenPaint {
    color: Rgba,
    italic: bool,
    semibold: bool,
    bg: Option<Rgba>,
}

struct InlineOut {
    text: String,
    map: Vec<MapSeg>,
    segs: Vec<ISeg>,
    paints: Vec<(Range<usize>, TokenPaint)>,
}

impl InlineOut {
    fn new() -> Self {
        Self {
            text: String::new(),
            map: Vec::new(),
            segs: Vec::new(),
            paints: Vec::new(),
        }
    }

    fn bgs(&self) -> Vec<(Range<usize>, Rgba)> {
        self.paints
            .iter()
            .filter_map(|(range, paint)| paint.bg.map(|bg| (range.clone(), bg)))
            .collect()
    }

    fn push_whole(&mut self, text: &str, src: Range<usize>, style: TStyle, color: Option<Rgba>) {
        let dstart = self.text.len();
        self.text.push_str(text);
        let dend = self.text.len();
        if dend <= dstart {
            return;
        }
        self.map.push(MapSeg {
            disp_start: dstart,
            disp_end: dend,
            src_start: src.start,
            src_end: src.end.max(src.start),
        });
        self.segs.push(ISeg {
            range: dstart..dend,
            style,
            color,
        });
    }

    fn push_span(&mut self, src: &str, span: &Span, style: TStyle, color: Option<Rgba>) {
        let text = span.text.as_str();
        if text.is_empty() {
            return;
        }
        let dstart = self.text.len();
        self.text.push_str(text);
        let dend = self.text.len();
        let slice = src.get(span.byte.clone()).unwrap_or("");
        if slice.is_empty() || slice != text {
            // 转义 / 实体 / 特殊原子：整段按比例映射（或零长）
            self.map.push(MapSeg {
                disp_start: dstart,
                disp_end: dend,
                src_start: span.byte.start,
                src_end: span.byte.end.max(span.byte.start),
            });
        } else {
            let n = text.chars().count();
            for (ci, ch) in text.chars().enumerate() {
                let ds = dstart + text.char_indices().nth(ci).map(|(i, _)| i).unwrap_or(0);
                let de = ds + ch.len_utf8();
                let s0 = align(slice, text, ci);
                let s1 = align(slice, text, ci + 1).min(slice.len()).max(s0);
                self.map.push(MapSeg {
                    disp_start: ds,
                    disp_end: de,
                    src_start: span.byte.start + s0,
                    src_end: span.byte.start + s1,
                });
            }
            let _ = n;
        }
        self.segs.push(ISeg {
            range: dstart..dend,
            style,
            color,
        });
    }
}

fn span_style(span: &Span) -> TStyle {
    let s: &MdStyle = &span.style;
    TStyle {
        bold: s.strong,
        semibold: false,
        italic: s.emphasis,
        strike: s.strikethrough,
        code: s.code || matches!(span.kind, SpanKind::Code | SpanKind::Math { .. }),
        link: matches!(span.kind, SpanKind::Link)
            || (!matches!(span.kind, SpanKind::Image) && s.link.is_some()),
        symbol: false,
    }
}

fn build_inline(src: &str, spans: &[&Span], pal: &Palette) -> InlineOut {
    let mut out = InlineOut::new();
    for span in spans {
        let style = span_style(span);
        match &span.kind {
            SpanKind::Image => {
                let label = if span.text.trim().is_empty() {
                    "图"
                } else {
                    span.text.as_str()
                };
                out.push_whole(label, span.byte.clone(), TStyle::default(), Some(pal.muted));
            }
            SpanKind::Rule => {
                out.push_whole(
                    "────────",
                    span.byte.clone(),
                    TStyle::default(),
                    Some(pal.muted),
                );
            }
            SpanKind::TaskMarker { checked } => {
                let label = if *checked { "☑ " } else { "☐ " };
                out.push_whole(
                    label,
                    span.byte.clone(),
                    TStyle {
                        symbol: true,
                        ..Default::default()
                    },
                    Some(pal.muted),
                );
            }
            SpanKind::Break { .. } => {
                out.push_whole("\n", span.byte.clone(), TStyle::default(), None);
            }
            _ => {
                out.push_span(src, span, style, None);
            }
        }
    }
    out
}

fn token_paint(kind: TokenKind, pal: &Palette) -> TokenPaint {
    let paint = |color: Rgba| TokenPaint {
        color,
        italic: false,
        semibold: false,
        bg: None,
    };
    match kind {
        TokenKind::Comment => TokenPaint {
            italic: true,
            ..paint(pal.syn_comment)
        },
        TokenKind::Keyword => paint(pal.syn_keyword),
        TokenKind::Type => paint(pal.syn_type),
        TokenKind::Literal => paint(pal.syn_literal),
        TokenKind::String => paint(pal.syn_string),
        TokenKind::Number => paint(pal.syn_number),
        TokenKind::Function => paint(pal.syn_function),
        TokenKind::Variable => paint(pal.syn_variable),
        TokenKind::Tag => paint(pal.syn_tag),
        TokenKind::Attribute => paint(pal.syn_attribute),
        TokenKind::Macro => TokenPaint {
            semibold: true,
            ..paint(pal.syn_macro)
        },
        TokenKind::Annotation => paint(pal.syn_annotation),
        TokenKind::Operator => paint(pal.syn_operator),
        TokenKind::Inserted => TokenPaint {
            bg: Some(pal.syn_inserted_bg),
            ..paint(pal.syn_inserted)
        },
        TokenKind::Deleted => TokenPaint {
            bg: Some(pal.syn_deleted_bg),
            ..paint(pal.syn_deleted)
        },
    }
}

fn apply_code_colors(out: &mut InlineOut, block: &MdBlock, pal: &Palette) {
    if block.tokens.is_empty() {
        return;
    }
    for m in &out.map {
        if let Some(tok) = block
            .tokens
            .iter()
            .find(|t| t.byte.start <= m.src_start && m.src_start < t.byte.end)
        {
            out.paints
                .push((m.disp_start..m.disp_end, token_paint(tok.kind, pal)));
        }
    }
}

fn family_of(kind: FontKind) -> Family<'static> {
    match kind {
        FontKind::Sans => Family::SansSerif,
        FontKind::Serif => Family::Serif,
        FontKind::Mono => Family::Monospace,
    }
}

#[derive(Clone, Copy)]
struct BaseStyle {
    family: FontKind,
    size: f32,
    line_height: f32,
    weight: Weight,
    color: Rgba,
    italic: bool,
}

fn attrs_for(
    base: &BaseStyle,
    style: TStyle,
    color: Option<Rgba>,
    pal: &Palette,
) -> Attrs<'static> {
    let mut a = Attrs::new()
        .family(if style.symbol {
            symbol_family()
        } else {
            family_of(base.family)
        })
        .weight(if style.bold {
            Weight::BOLD
        } else if style.semibold {
            Weight::SEMIBOLD
        } else {
            base.weight
        })
        .style(if style.italic || base.italic {
            Style::Italic
        } else {
            Style::Normal
        })
        .color(gc(if let Some(c) = color {
            c
        } else if style.link {
            pal.link
        } else {
            base.color
        }));
    if style.code {
        a = a.family(Family::Monospace);
    }
    if style.strike {
        a = a.strikethrough().strikethrough_color(gc(pal.muted));
    }
    a
}

fn make_buffer(
    fs: &mut FontSystem,
    inline: &InlineOut,
    base: BaseStyle,
    width: f32,
    pal: &Palette,
) -> Buffer {
    let metrics = Metrics::new(base.size, base.line_height);
    let mut buf = Buffer::new(fs, metrics);
    let default_attrs = attrs_for(&base, TStyle::default(), None, pal);
    if inline.text.is_empty() {
        buf.set_text("", &default_attrs, Shaping::Advanced, None);
    } else {
        let len = inline.text.len();
        let mut bounds = vec![0usize, len];
        for seg in &inline.segs {
            bounds.push(seg.range.start.min(len));
            bounds.push(seg.range.end.min(len));
        }
        for (r, _) in &inline.paints {
            bounds.push(r.start.min(len));
            bounds.push(r.end.min(len));
        }
        bounds.sort_unstable();
        bounds.dedup();
        let mut owned: Vec<(String, Attrs<'static>)> = Vec::new();
        for w in bounds.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a >= b {
                continue;
            }
            let seg = inline
                .segs
                .iter()
                .find(|s| s.range.start <= a && b <= s.range.end);
            let paint = inline
                .paints
                .iter()
                .find(|(r, _)| r.start <= a && b <= r.end)
                .map(|(_, p)| *p);
            let mut style = seg.map(|s| s.style).unwrap_or_default();
            if let Some(p) = paint {
                style.italic |= p.italic;
                style.semibold |= p.semibold;
            }
            let color = seg.and_then(|s| s.color).or_else(|| paint.map(|p| p.color));
            if !inline.text.is_char_boundary(a) || !inline.text.is_char_boundary(b) {
                continue;
            }
            owned.push((
                inline.text[a..b].to_string(),
                attrs_for(&base, style, color, pal),
            ));
        }
        let iter = owned.iter().map(|(s, a)| (s.as_str(), a.clone()));
        buf.set_rich_text(iter, &default_attrs, Shaping::Advanced, None);
    }
    buf.set_wrap(Wrap::WordOrGlyph);
    buf.set_size(Some(width.max(24.0)), None);
    buf.shape_until_scroll(fs, false);
    buf
}

fn buffer_height(buf: &Buffer, fallback: f32) -> f32 {
    let mut h = 0.0f32;
    let mut any = false;
    for run in buf.layout_runs() {
        any = true;
        h = h.max(run.line_top + run.line_height);
    }
    if any && h > 0.0 { h } else { fallback }
}

fn line_starts_of(text: &str) -> Vec<usize> {
    let mut v = vec![0usize];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            v.push(i + 1);
        }
    }
    v
}

fn heading_em(level: u8) -> f32 {
    match level {
        1 => 1.9,
        2 => 1.55,
        3 => 1.3,
        4 => 1.15,
        5 => 1.05,
        _ => 1.0,
    }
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
    bgs: Vec<(Range<usize>, Rgba)>,
    _font_size: f32,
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
        bgs,
        line_height,
    });
    idx
}

fn map_kind(kind: &MdKind) -> BlockKind {
    match kind {
        MdKind::Heading(level) => BlockKind::Heading(*level),
        MdKind::Paragraph | MdKind::Html | MdKind::FootnoteDefinition { .. } => {
            BlockKind::Paragraph
        }
        MdKind::List { .. } => BlockKind::List,
        MdKind::BlockQuote => BlockKind::Quote,
        MdKind::CodeBlock { .. } => BlockKind::Code,
        MdKind::Table => BlockKind::Table,
        MdKind::Rule => BlockKind::Hr,
    }
}

/// 单独一段只有一张图片（用于真实像素渲染与聚焦描边）。
fn sole_image(block: &MdBlock) -> Option<(String, String)> {
    if !matches!(block.kind, MdKind::Paragraph) {
        return None;
    }
    let mut seen: Option<&Span> = None;
    for span in &block.spans {
        match span.kind {
            SpanKind::Image => {
                if seen.is_some() {
                    return None;
                }
                seen = Some(span);
            }
            _ => {
                if span.text.trim().is_empty() {
                    continue;
                }
                return None;
            }
        }
    }
    let sp = seen?;
    let url = sp.style.link.clone().unwrap_or_default();
    Some((url, sp.text.clone()))
}

/// 列表项的行首标记（有序保留数字与分隔符，无序统一显示圆点）。
fn list_marker_at(src: &str, byte: usize, ordered: bool) -> String {
    let byte = byte.min(src.len());
    let line_start = src[..byte].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = src[byte..]
        .find('\n')
        .map(|i| byte + i)
        .unwrap_or(src.len());
    let line = &src[line_start..line_end];
    let t = line.trim_start();
    if !ordered {
        return "•".to_string();
    }
    let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits < t.len() && matches!(t.as_bytes()[digits], b'.' | b')') {
        t[..digits + 1].to_string()
    } else {
        "1.".to_string()
    }
}

fn build_list_inline(src: &str, block: &MdBlock, pal: &Palette) -> InlineOut {
    let mut out = InlineOut::new();
    let items = block
        .list
        .as_ref()
        .map(|l| l.items.as_slice())
        .unwrap_or(&[]);
    let mut marker_emitted = false;
    if let Some(first) = items.first() {
        let depth = first.depth.min(4);
        let indent = "    ".repeat(depth);
        let marker = list_marker_at(src, first.byte, first.ordered);
        out.push_whole(
            &format!("{indent}{marker} "),
            first.byte..first.byte,
            TStyle::default(),
            Some(pal.muted),
        );
        marker_emitted = true;
    }
    let _ = marker_emitted;
    for span in &block.spans {
        if let SpanKind::Break { .. } = span.kind {
            if matches!(block.kind, MdKind::List { .. }) {
                if let Some(depth) = block.list_depth_after(span.byte.start) {
                    out.push_whole("\n", span.byte.clone(), TStyle::default(), None);
                    let item = items
                        .iter()
                        .find(|it| it.lead_break == Some(span.byte.start));
                    let (indent, marker) = if let Some(it) = item {
                        (
                            "    ".repeat(it.depth.min(4)),
                            list_marker_at(src, it.byte, it.ordered),
                        )
                    } else {
                        ("    ".repeat(depth.min(4)), "•".to_string())
                    };
                    out.push_whole(
                        &format!("{indent}{marker} "),
                        span.byte.start..span.byte.start,
                        TStyle::default(),
                        Some(pal.muted),
                    );
                    continue;
                }
            }
        }
        let style = span_style(span);
        match &span.kind {
            SpanKind::Image => {
                let label = if span.text.trim().is_empty() {
                    "图"
                } else {
                    span.text.as_str()
                };
                out.push_whole(label, span.byte.clone(), TStyle::default(), Some(pal.muted));
            }
            SpanKind::Rule => out.push_whole(
                "────────",
                span.byte.clone(),
                TStyle::default(),
                Some(pal.muted),
            ),
            SpanKind::TaskMarker { checked } => {
                let label = if *checked { "☑ " } else { "☐ " };
                out.push_whole(
                    label,
                    span.byte.clone(),
                    TStyle {
                        symbol: true,
                        ..Default::default()
                    },
                    Some(pal.muted),
                );
            }
            SpanKind::Break { .. } => {
                out.push_whole("\n", span.byte.clone(), TStyle::default(), None);
            }
            _ => out.push_span(src, span, style, None),
        }
    }
    out
}

pub fn build_layout(
    src: &str,
    parsed: &ParseResult,
    fs: &mut FontSystem,
    cfg: &Config,
) -> DocLayout {
    let pal = cfg.palette;
    let width = cfg.content_width.max(120.0);
    let mut texts: Vec<LaidText> = Vec::new();
    let mut buffers: Vec<Buffer> = Vec::new();
    let mut laid_blocks: Vec<LaidBlock> = Vec::new();
    let mut outline: Vec<Heading> = Vec::new();
    let mut placed_images: Vec<PlacedImage> = Vec::new();

    if cfg.source_mode {
        let line_height = 22.1;
        let base = BaseStyle {
            family: FontKind::Mono,
            size: 13.0,
            line_height,
            weight: Weight::NORMAL,
            color: pal.fg,
            italic: false,
        };
        let mut inline = InlineOut::new();
        inline.push_whole(src, 0..src.len(), TStyle::default(), None);
        let buf = make_buffer(fs, &inline, base, width, pal);
        let starts = line_starts_of(src);
        let bgs = inline.bgs();
        let ti = push_text_item(
            &mut texts,
            &mut buffers,
            buf,
            0.0,
            0.0,
            width,
            line_height,
            inline.map,
            starts,
            bgs,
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
        };
    }

    let body_size = cfg.font_size;
    let body_lh = if cfg.reading {
        body_size * 1.95
    } else {
        body_size * 1.85
    };
    let mut y = 0.0f32;
    let empty = src.trim().is_empty();

    for (bi, block) in parsed.blocks.iter().enumerate() {
        let kind = map_kind(&block.kind);
        let top_margin = match kind {
            BlockKind::Heading(level) => body_size * heading_em(level) * 1.5,
            BlockKind::Quote | BlockKind::Table => 2.0,
            _ => 0.0,
        };
        let block_y = y + top_margin;
        let text_start = texts.len();
        let block_x = 0.0f32;
        let block_width = width;

        // 独立成段的图片：真实像素渲染；其余情况走 span 折叠排版
        if let Some((url, _alt)) = sole_image(block) {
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
                        block_start: block.byte.start,
                        block_end: block.byte.end,
                    });
                    laid_blocks.push(LaidBlock {
                        kind: BlockKind::Paragraph,
                        start: block.byte.start,
                        end: block.byte.end,
                        x: 0.0,
                        y: block_y,
                        width,
                        height: h + 8.0,
                        texts: text_start..text_start,
                        decor: BlockDecor::None,
                    });
                    outline_for_block(&mut outline, parsed, bi, block_y);
                    y = img_y + h + body_size * 1.1;
                    continue;
                }
            }
        }

        let mut decor = BlockDecor::None;
        let mut block_height = body_lh;
        let (base_style, text_x, text_w, text_y_off, pad_bottom) = match &block.kind {
            MdKind::Heading(level) => {
                let em = heading_em(*level);
                let size = body_size * em;
                let lh = size * 1.35;
                (
                    BaseStyle {
                        family: cfg.font_kind,
                        size,
                        line_height: lh,
                        weight: Weight::BOLD,
                        color: pal.fg,
                        italic: false,
                    },
                    0.0,
                    width,
                    0.0,
                    0.0,
                )
            }
            MdKind::CodeBlock { .. } => (
                BaseStyle {
                    family: FontKind::Mono,
                    size: 13.0,
                    line_height: 20.8,
                    weight: Weight::NORMAL,
                    color: pal.fg,
                    italic: false,
                },
                14.0,
                width - 28.0,
                12.0,
                24.0,
            ),
            MdKind::BlockQuote => (
                BaseStyle {
                    family: cfg.font_kind,
                    size: body_size,
                    line_height: body_lh,
                    weight: Weight::NORMAL,
                    color: pal.muted,
                    italic: false,
                },
                14.0,
                width - 14.0,
                0.0,
                0.0,
            ),
            _ => (
                BaseStyle {
                    family: cfg.font_kind,
                    size: body_size,
                    line_height: body_lh,
                    weight: Weight::NORMAL,
                    color: pal.fg,
                    italic: false,
                },
                0.0,
                width,
                0.0,
                0.0,
            ),
        };

        match &block.kind {
            MdKind::Rule => {
                laid_blocks.push(LaidBlock {
                    kind: BlockKind::Hr,
                    start: block.byte.start,
                    end: block.byte.end,
                    x: 0.0,
                    y: block_y,
                    width,
                    height: 22.0,
                    texts: text_start..text_start,
                    decor: BlockDecor::Hr,
                });
                outline_for_block(&mut outline, parsed, bi, block_y);
                y = block_y + 22.0 + body_size * 0.9;
                continue;
            }
            MdKind::Table => {
                if let Some(grid) = block.table.as_ref() {
                    let (h, dec) = render_table(
                        src,
                        block,
                        grid,
                        fs,
                        pal,
                        cfg,
                        body_size,
                        block_y,
                        width,
                        &mut texts,
                        &mut buffers,
                    );
                    block_height = h;
                    decor = dec;
                }
            }
            _ => {
                let mut inline = match &block.kind {
                    MdKind::List { .. } => build_list_inline(src, block, pal),
                    _ => {
                        let refs: Vec<&Span> = block.spans.iter().collect();
                        build_inline(src, &refs, pal)
                    }
                };
                if matches!(block.kind, MdKind::CodeBlock { .. }) {
                    apply_code_colors(&mut inline, block, pal);
                }
                let buf = make_buffer(fs, &inline, base_style, text_w, pal);
                let starts = line_starts_of(&inline.text);
                let bgs = inline.bgs();
                let ti = push_text_item(
                    &mut texts,
                    &mut buffers,
                    buf,
                    text_x,
                    block_y + text_y_off,
                    text_w,
                    base_style.line_height,
                    inline.map,
                    starts,
                    bgs,
                    base_style.size,
                    base_style.line_height,
                );
                block_height = texts[ti].height + if pad_bottom > 0.0 { 24.0 } else { 0.0 };
                if let MdKind::CodeBlock { info } = &block.kind {
                    decor = BlockDecor::Code {
                        lang: info.clone().unwrap_or_default(),
                    };
                } else if matches!(block.kind, MdKind::BlockQuote) {
                    decor = BlockDecor::Quote;
                }
            }
        }

        let bottom_margin = match block.kind {
            MdKind::Heading(level) => body_size * heading_em(level) * 0.6,
            MdKind::Rule => body_size * 0.9,
            _ => body_size * 1.1,
        };
        laid_blocks.push(LaidBlock {
            kind,
            start: block.byte.start,
            end: block.byte.end,
            x: block_x,
            y: block_y,
            width: block_width,
            height: block_height,
            texts: text_start..texts.len(),
            decor,
        });
        outline_for_block(&mut outline, parsed, bi, block_y);
        y = block_y + block_height + bottom_margin;
    }

    DocLayout {
        texts,
        blocks: laid_blocks,
        buffers,
        total_height: (y - body_size * 1.1).max(0.0),
        outline,
        images: placed_images,
        empty,
    }
}

fn outline_for_block(outline: &mut Vec<Heading>, parsed: &ParseResult, bi: usize, block_y: f32) {
    let block_id = parsed.blocks.get(bi).map(|b| b.id.0);
    for item in &parsed.outline {
        if Some(item.block_id.0) == block_id {
            outline.push(Heading {
                level: item.level,
                title: item.title.clone(),
                y: block_y,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_table(
    src: &str,
    block: &MdBlock,
    grid: &markdown::TableGrid,
    fs: &mut FontSystem,
    pal: &Palette,
    cfg: &Config,
    body_size: f32,
    block_y: f32,
    width: f32,
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Buffer>,
) -> (f32, BlockDecor) {
    let rows = &grid.rows;
    let ncols = rows.iter().map(|r| r.cells.len()).max().unwrap_or(1).max(1);
    if rows.is_empty() {
        return (0.0, BlockDecor::None);
    }
    let pad_x = 8.0f32;
    let pad_y = 5.0f32;
    let cell_lh = body_size * 1.5;
    let size = body_size * 0.94;
    let header_rows = rows.iter().take_while(|r| r.head).count();
    struct CellBuild {
        inline: InlineOut,
        height: f32,
    }
    let mut cells: Vec<Vec<CellBuild>> = Vec::new();
    let mut col_widths = vec![36.0f32; ncols];
    for row in rows {
        let is_header = row.head;
        let mut rb = Vec::new();
        for c in 0..ncols {
            let mut inline = InlineOut::new();
            let mut height = cell_lh;
            if let Some(cell) = row.cells.get(c) {
                let spans: Vec<&Span> = block
                    .spans
                    .iter()
                    .filter(|s| {
                        s.byte.start >= cell.byte.start
                            && s.byte.end <= cell.byte.end
                            && !matches!(s.kind, SpanKind::Break { .. })
                    })
                    .collect();
                inline = build_inline(src, &spans, pal);
                let base = BaseStyle {
                    family: cfg.font_kind,
                    size,
                    line_height: cell_lh,
                    weight: if is_header {
                        Weight::BOLD
                    } else {
                        Weight::NORMAL
                    },
                    color: pal.fg,
                    italic: false,
                };
                let buf = make_buffer(fs, &inline, base, 2000.0, pal);
                let mut natural = 0.0f32;
                for run in buf.layout_runs() {
                    natural = natural.max(run.line_w);
                }
                col_widths[c] = col_widths[c].max(natural + pad_x * 2.0);
                height = buffer_height(&buf, cell_lh);
            }
            rb.push(CellBuild { inline, height });
        }
        cells.push(rb);
    }
    let total: f32 = col_widths.iter().sum();
    if total > width {
        let scale = width / total;
        for w in &mut col_widths {
            *w = (*w * scale).max(24.0);
        }
    }
    let mut col_x = vec![0.0f32; ncols];
    let mut acc = 0.0f32;
    for c in 0..ncols {
        col_x[c] = acc;
        acc += col_widths[c];
    }
    let mut cell_rects = Vec::new();
    let mut row_y = block_y;
    for (r, row_builds) in cells.into_iter().enumerate() {
        let is_header = r < header_rows;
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
                    size,
                    line_height: cell_lh,
                    weight: if is_header {
                        Weight::BOLD
                    } else {
                        Weight::NORMAL
                    },
                    color: pal.fg,
                    italic: false,
                };
                let inner_w = (cw - pad_x * 2.0).max(16.0);
                let buf = make_buffer(fs, &cb.inline, base, inner_w, pal);
                let text_w = buf
                    .layout_runs()
                    .map(|r| r.line_w)
                    .fold(0.0f32, f32::max)
                    .min(inner_w);
                let align_kind = grid.alignment.get(c).copied().unwrap_or_default();
                let dx = match align_kind {
                    markdown::ColumnAlign::Center => ((inner_w - text_w) * 0.5).max(0.0),
                    markdown::ColumnAlign::Right => (inner_w - text_w).max(0.0),
                    _ => 0.0,
                };
                let starts = line_starts_of(&cb.inline.text);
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
                    cb.inline.bgs(),
                    size,
                    cell_lh,
                );
            }
        }
        row_y += row_h;
    }
    (
        row_y - block_y,
        BlockDecor::Table {
            rows: rows.len(),
            cols: ncols,
            cell_rects,
            header_rows,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::hex;

    fn rgb(c: Rgba) -> [f32; 3] {
        let [r, g, b, _] = c.to_array();
        [r, g, b]
    }

    fn assert_token(
        kind: TokenKind,
        light: u32,
        dark: u32,
        italic: bool,
        semibold: bool,
        bg: Option<(u32, u32)>,
    ) {
        let light_pal = Palette::new(false);
        let dark_pal = Palette::new(true);
        let lp = token_paint(kind, &light_pal);
        let dp = token_paint(kind, &dark_pal);
        assert_eq!(rgb(lp.color), rgb(hex(light)));
        assert_eq!(rgb(dp.color), rgb(hex(dark)));
        assert_eq!(lp.italic, italic);
        assert_eq!(dp.italic, italic);
        assert_eq!(lp.semibold, semibold);
        assert_eq!(dp.semibold, semibold);
        match bg {
            Some((lb, db)) => {
                assert_eq!(rgb(lp.bg.expect("light bg")), rgb(hex(lb)));
                assert_eq!(rgb(dp.bg.expect("dark bg")), rgb(hex(db)));
            }
            None => {
                assert!(lp.bg.is_none());
                assert!(dp.bg.is_none());
            }
        }
    }

    #[test]
    fn token_palette_matches_tauri_theme() {
        assert_token(TokenKind::Comment, 0x6e7781, 0x8b949e, true, false, None);
        assert_token(TokenKind::Keyword, 0xcf222e, 0xff7b72, false, false, None);
        assert_token(TokenKind::Type, 0x953800, 0xffa657, false, false, None);
        assert_token(TokenKind::Literal, 0x0550ae, 0x79c0ff, false, false, None);
        assert_token(TokenKind::String, 0x0a3069, 0xa5d6ff, false, false, None);
        assert_token(TokenKind::Number, 0x0550ae, 0x79c0ff, false, false, None);
        assert_token(TokenKind::Function, 0x8250df, 0xd2a8ff, false, false, None);
        assert_token(TokenKind::Variable, 0x953800, 0xffa657, false, false, None);
        assert_token(TokenKind::Tag, 0x116329, 0x7ee787, false, false, None);
        assert_token(TokenKind::Attribute, 0x0550ae, 0x79c0ff, false, false, None);
        assert_token(TokenKind::Macro, 0x8250df, 0xd2a8ff, false, true, None);
        assert_token(
            TokenKind::Annotation,
            0x0550ae,
            0x79c0ff,
            false,
            false,
            None,
        );
        assert_token(TokenKind::Operator, 0x57606a, 0xc9d1d9, false, false, None);
        assert_token(
            TokenKind::Inserted,
            0x116329,
            0x3fb950,
            false,
            false,
            Some((0xe6ffec, 0x12261e)),
        );
        assert_token(
            TokenKind::Deleted,
            0xcf222e,
            0xf85149,
            false,
            false,
            Some((0xffebe9, 0x25171c)),
        );
    }

    #[test]
    fn diff_token_backgrounds_are_collected() {
        let pal = Palette::new(false);
        let mut inline = InlineOut::new();
        inline.push_whole("+ new\n- old\n", 0..12, TStyle::default(), None);
        inline.paints.push((
            0..5,
            TokenPaint {
                bg: Some(pal.syn_inserted_bg),
                ..token_paint(TokenKind::Inserted, &pal)
            },
        ));
        inline.paints.push((
            6..11,
            TokenPaint {
                bg: Some(pal.syn_deleted_bg),
                ..token_paint(TokenKind::Deleted, &pal)
            },
        ));
        let bgs = inline.bgs();
        assert_eq!(bgs.len(), 2);
        assert_eq!(bgs[0].0, 0..5);
        assert_eq!(rgb(bgs[0].1), rgb(pal.syn_inserted_bg));
        assert_eq!(bgs[1].0, 6..11);
        assert_eq!(rgb(bgs[1].1), rgb(pal.syn_deleted_bg));
    }
}
