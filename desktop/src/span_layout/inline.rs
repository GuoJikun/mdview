use super::*;

pub(crate) struct ISeg {
    pub(crate) range: Range<usize>,
    pub(crate) style: TStyle,
    pub(crate) color: Option<Rgba>,
}

#[derive(Clone, Copy)]
pub(crate) struct TokenPaint {
    pub(crate) color: Rgba,
    pub(crate) italic: bool,
    pub(crate) semibold: bool,
    pub(crate) bg: Option<Rgba>,
}

pub(crate) struct InlineOut {
    pub(crate) text: String,
    pub(crate) map: Vec<MapSeg>,
    pub(crate) segs: Vec<ISeg>,
    pub(crate) paints: Vec<(Range<usize>, TokenPaint)>,
}

impl InlineOut {
    pub(crate) fn new() -> Self {
        Self {
            text: String::new(),
            map: Vec::new(),
            segs: Vec::new(),
            paints: Vec::new(),
        }
    }

    pub(crate) fn bgs(&self) -> Vec<(Range<usize>, Rgba)> {
        self.paints
            .iter()
            .filter_map(|(range, paint)| paint.bg.map(|bg| (range.clone(), bg)))
            .collect()
    }

    pub(crate) fn push_whole(
        &mut self,
        text: &str,
        src: Range<usize>,
        style: TStyle,
        color: Option<Rgba>,
    ) {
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

    pub(crate) fn push_span(&mut self, src: &str, span: &Span, style: TStyle, color: Option<Rgba>) {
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

pub(crate) fn span_style(span: &Span) -> TStyle {
    let s: &MdStyle = &span.style;
    TStyle {
        bold: s.strong,
        semibold: false,
        italic: s.emphasis,
        strike: s.strikethrough,
        code: s.code || matches!(span.kind, SpanKind::Code),
        link: matches!(
            span.kind,
            SpanKind::Link | SpanKind::FootnoteReference { .. }
        ) || (!matches!(span.kind, SpanKind::Image) && s.link.is_some()),
        math: matches!(span.kind, SpanKind::Math { .. }),
        symbol: false,
    }
}

pub(crate) fn build_inline(src: &str, spans: &[&Span], pal: &Palette) -> InlineOut {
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

pub(crate) fn token_paint(kind: TokenKind, pal: &Palette) -> TokenPaint {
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

pub(crate) fn apply_code_colors(out: &mut InlineOut, block: &MdBlock, pal: &Palette) {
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

pub(crate) fn sole_image(block: &MdBlock) -> Option<(String, String)> {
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
pub(crate) fn list_marker_at(src: &str, byte: usize, ordered: bool) -> String {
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

pub(crate) fn build_list_inline(src: &str, block: &MdBlock, pal: &Palette) -> InlineOut {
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
