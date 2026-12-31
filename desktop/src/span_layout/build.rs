use std::collections::HashMap;

use super::*;

pub(crate) type BlockCache = HashMap<String, CachedBlock>;

/// 单个块在块内坐标系下的排版结果；跨文档修订缓存，编辑时只重建源码变化的块。
#[derive(Clone)]
pub(crate) struct CachedBlock {
    kind: MdKind,
    texts: Vec<LaidText>,
    buffers: Vec<Arc<Buffer>>,
    decor: BlockDecor,
    images: Vec<PlacedImage>,
    maths: Vec<PlacedMath>,
    height: f32,
    advance: f32,
}

pub(crate) fn build_layout(
    src: &str,
    parsed: &ParseResult,
    fs: &mut FontSystem,
    cfg: &Config,
    cache: &mut BlockCache,
) -> DocLayout {
    let pal = cfg.palette;
    let width = cfg.content_width.max(120.0);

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
        let mut texts = Vec::new();
        let mut buffers = Vec::new();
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
        return DocLayout {
            texts,
            blocks: vec![LaidBlock {
                kind: BlockKind::Paragraph,
                start: 0,
                end: src.len(),
                x: 0.0,
                y: 0.0,
                width,
                height: h,
                texts: 0..1,
                decor: BlockDecor::None,
            }],
            buffers,
            total_height: h,
            outline: Vec::new(),
            images: Vec::new(),
            maths: Vec::new(),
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
    let mut texts: Vec<LaidText> = Vec::new();
    let mut buffers: Vec<Arc<Buffer>> = Vec::new();
    let mut laid_blocks: Vec<LaidBlock> = Vec::new();
    let mut outline: Vec<Heading> = Vec::new();
    let mut placed_images: Vec<PlacedImage> = Vec::new();
    let mut placed_maths: Vec<PlacedMath> = Vec::new();
    let mut outline_by_block: HashMap<usize, Vec<&markdown::OutlineItem>> = HashMap::new();
    for item in &parsed.outline {
        outline_by_block
            .entry(item.block_id.0)
            .or_default()
            .push(item);
    }

    for block in parsed.blocks.iter() {
        let kind = map_kind(&block.kind);
        let top_margin = match kind {
            BlockKind::Heading(level) => body_size * heading_em(level) * 1.5,
            BlockKind::Quote | BlockKind::Table => 2.0,
            _ => 0.0,
        };
        let block_y = y + top_margin;
        let is_image = sole_image(block).is_some();
        let key = if is_image {
            String::new()
        } else {
            let mut key = src.get(block.byte.clone()).unwrap_or("").to_owned();
            if let Some((s, e)) = cfg.active_math
                && block.byte.start <= s
                && e <= block.byte.end
            {
                key.push_str(&format!("\0math:{s}:{e}"));
            }
            key
        };
        if !is_image {
            if let Some(cached) = cache.get(&key) {
                if cached.kind == block.kind {
                    append_block(
                        &mut texts,
                        &mut buffers,
                        &mut laid_blocks,
                        &mut placed_images,
                        &mut placed_maths,
                        block,
                        kind,
                        block_y,
                        width,
                        cached,
                    );
                    push_outline(&mut outline, &outline_by_block, block.id.0, block_y);
                    y = block_y + cached.advance;
                    continue;
                }
            }
        }
        let built = build_block(src, block, fs, cfg, body_size, body_lh, width);
        if !is_image {
            if cache.len() >= 4096 {
                cache.clear();
            }
            cache.insert(key, built.clone());
        }
        append_block(
            &mut texts,
            &mut buffers,
            &mut laid_blocks,
            &mut placed_images,
            &mut placed_maths,
            block,
            kind,
            block_y,
            width,
            &built,
        );
        push_outline(&mut outline, &outline_by_block, block.id.0, block_y);
        y = block_y + built.advance;
    }

    DocLayout {
        texts,
        blocks: laid_blocks,
        buffers,
        total_height: (y - body_size * 1.1).max(0.0),
        outline,
        images: placed_images,
        maths: placed_maths,
        empty,
    }
}

fn push_outline(
    outline: &mut Vec<Heading>,
    by_block: &HashMap<usize, Vec<&markdown::OutlineItem>>,
    block_id: usize,
    block_y: f32,
) {
    if let Some(items) = by_block.get(&block_id) {
        for item in items {
            outline.push(Heading {
                level: item.level,
                title: item.title.clone(),
                y: block_y,
            });
        }
    }
}

fn offset_decor(decor: &BlockDecor, block_y: f32) -> BlockDecor {
    let mut decor = decor.clone();
    if let BlockDecor::Table { cell_rects, .. } = &mut decor {
        for rect in cell_rects {
            rect[1] += block_y;
        }
    }
    decor
}

#[allow(clippy::too_many_arguments)]
fn append_block(
    texts: &mut Vec<LaidText>,
    buffers: &mut Vec<Arc<Buffer>>,
    laid_blocks: &mut Vec<LaidBlock>,
    placed_images: &mut Vec<PlacedImage>,
    placed_maths: &mut Vec<PlacedMath>,
    block: &MdBlock,
    kind: BlockKind,
    block_y: f32,
    width: f32,
    cached: &CachedBlock,
) {
    let text_base = texts.len();
    let buf_base = buffers.len();
    for text in &cached.texts {
        let mut text = text.clone();
        text.y += block_y;
        text.buf += buf_base;
        texts.push(text);
    }
    buffers.extend(cached.buffers.iter().cloned());
    for image in &cached.images {
        let mut image = image.clone();
        image.y += block_y;
        image.block_start = block.byte.start;
        image.block_end = block.byte.end;
        placed_images.push(image);
    }
    for math in &cached.maths {
        let mut math = math.clone();
        math.y += block_y;
        placed_maths.push(math);
    }
    laid_blocks.push(LaidBlock {
        kind,
        start: block.byte.start,
        end: block.byte.end,
        x: 0.0,
        y: block_y,
        width,
        height: cached.height,
        texts: text_base..texts.len(),
        decor: offset_decor(&cached.decor, block_y),
    });
}

fn build_block(
    src: &str,
    block: &MdBlock,
    fs: &mut FontSystem,
    cfg: &Config,
    body_size: f32,
    body_lh: f32,
    width: f32,
) -> CachedBlock {
    let pal = cfg.palette;
    let mut texts = Vec::new();
    let mut buffers = Vec::new();
    let mut images = Vec::new();
    let mut maths = Vec::new();

    if let Some((url, _alt)) = sole_image(block) {
        if let Some(path) = crate::images::resolve(cfg.base_dir, cfg.image_cache_dir, &url) {
            if let Some((iw, ih)) = crate::images::dims(&path) {
                let scale = (width / iw as f32).min(1.0).max(0.01);
                let w = (iw as f32 * scale).min(width);
                let h = ih as f32 * scale;
                images.push(PlacedImage {
                    path,
                    x: 0.0,
                    y: 6.0,
                    w,
                    h,
                    block_start: 0,
                    block_end: 0,
                });
                return CachedBlock {
                    kind: block.kind.clone(),
                    texts,
                    buffers,
                    decor: BlockDecor::None,
                    images,
                    maths,
                    height: h + 8.0,
                    advance: 6.0 + h + body_size * 1.1,
                };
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
        MdKind::FootnoteDefinition { .. } => (
            BaseStyle {
                family: cfg.font_kind,
                size: body_size * 0.94,
                line_height: body_lh * 0.94,
                weight: Weight::NORMAL,
                color: pal.muted,
                italic: false,
            },
            12.0,
            width - 12.0,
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
            block_height = 22.0;
            decor = BlockDecor::Hr;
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
                    0.0,
                    width,
                    &mut texts,
                    &mut buffers,
                    &mut maths,
                );
                block_height = h;
                decor = dec;
            }
        }
        _ => {
            let math_cfg = MathCfg {
                size: base_style.size,
                line_height: base_style.line_height,
                cache_dir: cfg.image_cache_dir,
                active_math: cfg.active_math,
            };
            let mut inline = match &block.kind {
                MdKind::List { .. } => build_list_inline(src, block, pal, math_cfg),
                _ => {
                    let refs: Vec<&Span> = block.spans.iter().collect();
                    build_inline(src, &refs, pal, math_cfg)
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
                text_y_off,
                text_w,
                base_style.line_height,
                inline.map.clone(),
                starts,
                bgs,
                base_style.size,
                base_style.line_height,
            );
            collect_math_placements(&inline, &texts, &buffers, ti, &mut maths);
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
    CachedBlock {
        kind: block.kind.clone(),
        texts,
        buffers,
        decor,
        images,
        maths,
        height: block_height,
        advance: block_height + bottom_margin,
    }
}

/// 根据排版后的占位 glyph 位置生成公式图片的绝对放置坐标。
pub(crate) fn collect_math_placements(
    inline: &InlineOut,
    texts: &[LaidText],
    buffers: &[Arc<Buffer>],
    ti: usize,
    out: &mut Vec<PlacedMath>,
) {
    if inline.placeholders.is_empty() {
        return;
    }
    let Some(t) = texts.get(ti) else {
        return;
    };
    let Some(buf) = buffers.get(t.buf) else {
        return;
    };
    for ph in &inline.placeholders {
        let mut found: Option<(f32, f32, f32)> = None;
        for run in buf.layout_runs() {
            let base = t.line_starts.get(run.line_i).copied().unwrap_or(0);
            for g in run.glyphs {
                let ds = base + g.start;
                let de = base + g.end;
                if ds == ph.disp_start || (ds <= ph.disp_start && ph.disp_start < de) {
                    found = Some((t.x + g.x, t.y + run.line_y, g.w));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        let Some((gx, baseline, gw)) = found else {
            continue;
        };
        let w = ph.image.width;
        let x = gx + ((gw - w) * 0.5).max(0.0);
        let y = baseline - ph.image.ascent;
        out.push(PlacedMath {
            path: ph.image.path.clone(),
            x,
            y,
            w,
            h: ph.image.height,
            src_start: ph.src_start,
            src_end: ph.src_end,
        });
    }
}
