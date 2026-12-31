use super::*;

pub(crate) fn symbol_family() -> Family<'static> {
    #[cfg(target_os = "windows")]
    {
        Family::Name("Segoe UI Symbol")
    }
    #[cfg(not(target_os = "windows"))]
    {
        Family::SansSerif
    }
}

pub(crate) fn family_of(kind: FontKind) -> Family<'static> {
    match kind {
        FontKind::Sans => Family::SansSerif,
        FontKind::Serif => Family::Serif,
        FontKind::Mono => Family::Monospace,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct BaseStyle {
    pub(crate) family: FontKind,
    pub(crate) size: f32,
    pub(crate) line_height: f32,
    pub(crate) weight: Weight,
    pub(crate) color: Rgba,
    pub(crate) italic: bool,
}

pub(crate) fn attrs_for(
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
    if style.math {
        a = a
            .family(Family::Serif)
            .style(Style::Italic)
            .color(gc(pal.link));
    }
    if style.strike {
        a = a.strikethrough().strikethrough_color(gc(pal.muted));
    }
    if style.underline || style.link {
        a = a.underline(cosmic_text::UnderlineStyle::Single);
    }
    a
}

pub(crate) fn make_buffer(
    fs: &mut FontSystem,
    inline: &InlineOut,
    base: BaseStyle,
    width: f32,
    pal: &Palette,
) -> Buffer {
    let metrics = Metrics::new(base.size, base.line_height);
    let mut buf = Buffer::new(fs, metrics);
    let default_attrs = attrs_for(&base, TStyle::default(), None, pal);
    let placeholder_natural = if inline.placeholders.is_empty() {
        0.0
    } else {
        measure_placeholder(fs, &base, pal)
    };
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
            let mut attrs = attrs_for(&base, style, color, pal);
            if let Some(ph) = inline
                .placeholders
                .iter()
                .find(|p| p.disp_start <= a && b <= p.disp_end)
            {
                // 透明占位字符：宽高只参与排版，不绘制；字距补足到公式像素宽度，
                // 行高按公式实际高度扩展，字号保持基准以保证基线稳定。
                let spacing = (ph.width - placeholder_natural) / base.size.max(1.0);
                attrs = attrs
                    .color(glyphon::Color::rgba(0, 0, 0, 0))
                    .metrics(Metrics::new(base.size, ph.line_height))
                    .letter_spacing(spacing);
            }
            owned.push((inline.text[a..b].to_string(), attrs));
        }
        let align = inline.center_display.then_some(cosmic_text::Align::Center);
        let iter = owned.iter().map(|(s, a)| (s.as_str(), a.clone()));
        buf.set_rich_text(iter, &default_attrs, Shaping::Advanced, align);
    }
    buf.set_wrap(Wrap::WordOrGlyph);
    buf.set_size(Some(width.max(24.0)), None);
    buf.shape_until_scroll(fs, false);
    buf
}

/// 测量透明公式占位字符的自然宽度（零宽占位返回 0），用于按目标像素宽度换算字距。
fn measure_placeholder(fs: &mut FontSystem, base: &BaseStyle, pal: &Palette) -> f32 {
    let attrs = attrs_for(base, TStyle::default(), None, pal);
    let mut buf = Buffer::new(fs, Metrics::new(base.size, base.line_height));
    buf.set_text("\u{2060}", &attrs, Shaping::Advanced, None);
    buf.set_wrap(Wrap::None);
    buf.set_size(Some(2000.0), None);
    buf.shape_until_scroll(fs, false);
    buf.layout_runs()
        .next()
        .map(|r| r.line_w)
        .filter(|w| w.is_finite() && *w >= 0.0)
        .unwrap_or(0.0)
}

pub(crate) fn buffer_height(buf: &Buffer, fallback: f32) -> f32 {
    let mut h = 0.0f32;
    let mut any = false;
    for run in buf.layout_runs() {
        any = true;
        h = h.max(run.line_top + run.line_height);
    }
    if any && h > 0.0 { h } else { fallback }
}

pub(crate) fn line_starts_of(text: &str) -> Vec<usize> {
    let mut v = vec![0usize];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            v.push(i + 1);
        }
    }
    v
}

pub(crate) fn heading_em(level: u8) -> f32 {
    match level {
        1 => 1.9,
        2 => 1.55,
        3 => 1.3,
        4 => 1.15,
        5 => 1.05,
        _ => 1.0,
    }
}

pub(crate) fn push_text_item(
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Arc<Buffer>>,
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
    buffers.push(Arc::new(buf));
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

pub(crate) fn map_kind(kind: &MdKind) -> BlockKind {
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
