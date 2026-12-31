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
    PlacedMath,
};
use crate::theme::{Palette, Rgba, gc};

mod buffer;
mod build;
mod inline;
mod table;
#[cfg(test)]
mod tests;

pub(crate) use buffer::*;
pub(crate) use build::{BlockCache, build_layout, collect_math_placements};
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
    pub image_cache_dir: Option<&'a Path>,
    /// 所见即所得模式下正被光标编辑的公式源码区间：命中时显示可编辑源码而非图片
    pub active_math: Option<(usize, usize)>,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct TStyle {
    bold: bool,
    semibold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    link: bool,
    math: bool,
    /// 任务列表复选框符号：强制走符号字体，避免 ☑ 回退到彩色 emoji 字形
    symbol: bool,
}
