//! 停靠点表的排版层：以 `markdown` 的 `Block.spans` 为唯一投影来源，
//! 为每块生成 cosmic-text Buffer，同时维护精确的「显示 byte ↔ 源码 byte」映射。
//!
//! 隐藏标记已被投影层折叠，停靠点表按可见 span 折叠渲染。

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, Weight, Wrap};
use markdown::{
    Block as MdBlock, BlockKind as MdKind, ParseResult, Span, SpanKind, Style as MdStyle,
    TokenKind, align,
};

use crate::doc::{
    BlockDecor, BlockKind, DocLayout, FontKind, Heading, LaidBlock, LaidText, MapSeg, PlacedImage,
};
use crate::theme::{Palette, Rgba, gc};

mod buffer;
mod inline;
mod table;
#[cfg(test)]
mod tests;

pub(crate) use buffer::*;
pub(crate) use inline::*;
pub(crate) use table::*;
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
pub(crate) struct TStyle {
    bold: bool,
    semibold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
    /// 任务列表复选框符号：强制走符号字体，避免 ☑ 回退到彩色 emoji 字形
    symbol: bool,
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
    let mut buffers: Vec<Arc<Buffer>> = Vec::new();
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
