//! 排版数据模型与源码视图辅助解析（源码 byte ↔ 显示 glyph 映射的基础类型）。
//!
//! 所见即所得视图的投影由 `markdown` 的整篇解析产出（`spans + hidden`），由
//! `span_layout.rs` 按停靠点排版；本模块提供共享的布局类型（`DocLayout` / `LaidText` /
//! `MapSeg` / `Heading` / `PlacedImage`）以及源码视图与链接识别用的轻量行级解析。
//! - 每个渲染后的文字 glyph 都能映射回源码字节，支持点击定位、选区、复制；
//! - 排版交给 cosmic-text（Buffer / LayoutRun / LayoutGlyph），这里只维护映射与块布局。

use glyphon::Buffer;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use crate::theme::Rgba;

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

#[derive(Clone, Debug)]
pub struct MapSeg {
    pub disp_start: usize,
    pub disp_end: usize,
    pub src_start: usize,
    pub src_end: usize,
    /// 显示上是单个不可拆原子（如 RaTeX 数学公式）：按点击横向比例映射源码
    pub atom: bool,
    /// 公式原子的源码 byte 边界 → 公式宽度比例光标映射（由 RaTeX 布局盒生成）
    pub atom_map: Option<Arc<Vec<f32>>>,
}

#[derive(Clone, Debug)]
pub struct LinkHit {
    pub url: String,
    pub is_image: bool,
}

/// 在源码里找包含 byte 位置的行内链接 / 图片。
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
            return Some(LinkHit { url, is_image });
        }
    }
    None
}

// ---- 布局 ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FontKind {
    Sans,
    Serif,
    Mono,
}

/// 代码块着色用：按颜色区间把文本切成多段富文本（复用与 make_buffer 相同的排版路径）。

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
    /// 语法高亮中带底色的片段（display byte 区间，如 diff 的新增 / 删除行）。
    pub bgs: Vec<(Range<usize>, Rgba)>,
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
    pub decor: BlockDecor,
}

#[derive(Clone)]
pub struct Heading {
    pub level: u8,
    pub title: String,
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

/// 行内 / 块级数学公式：由 RaTeX 栅格化的透明图片在内容坐标里的位置与尺寸。
#[derive(Clone, Debug)]
pub struct PlacedMath {
    pub path: PathBuf,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// 公式源码区间（用于测试与调试）
    #[allow(dead_code)]
    pub src_start: usize,
    #[allow(dead_code)]
    pub src_end: usize,
}

pub struct DocLayout {
    pub texts: Vec<LaidText>,
    pub blocks: Vec<LaidBlock>,
    pub buffers: Vec<Arc<Buffer>>,
    pub total_height: f32,
    pub outline: Vec<Heading>,
    pub images: Vec<PlacedImage>,
    pub maths: Vec<PlacedMath>,
    pub empty: bool,
}

impl DocLayout {
    pub fn caret_rect(&self, text: &str, src: usize) -> Option<[f32; 4]> {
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
                if let Some((disp, atom_frac)) = map_src_to_anchor(&t.map, text, src) {
                    if let Some(rect) = caret_in_buffer_anchor(buf, t, disp, atom_frac) {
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
    map_src_to_anchor(map, "", src).map(|(disp, _)| disp)
}

/// 源码 byte → 显示锚点：普通片段返回显示 byte；公式原子返回占位 glyph 起点与
/// 源码内比例，使光标能落在公式中间任意字符位置。
pub fn map_src_to_anchor(map: &[MapSeg], text: &str, src: usize) -> Option<(usize, Option<f32>)> {
    if map.is_empty() {
        return None;
    }
    for m in map {
        if src >= m.src_start && src <= m.src_end {
            let slen = m.src_end - m.src_start;
            let dlen = m.disp_end - m.disp_start;
            if m.atom {
                let frac = atom_src_fraction(text, m, src);
                return Some((m.disp_start, Some(frac)));
            }
            if slen == 0 {
                return Some((m.disp_start, None));
            }
            let off = src - m.src_start;
            if off == 0 {
                return Some((m.disp_start, None));
            }
            if off >= slen {
                return Some((m.disp_end, None));
            }
            if slen == dlen {
                return Some((m.disp_start + off, None));
            }
            let frac = off as f32 / slen as f32;
            return Some((m.disp_start + ((dlen as f32) * frac).floor() as usize, None));
        }
    }
    let mut prev_end: Option<usize> = None;
    for m in map {
        if src < m.src_start {
            return Some((prev_end.unwrap_or(m.disp_start), None));
        }
        prev_end = Some(m.disp_end);
    }
    prev_end
        .map(|d| (d, None))
        .or_else(|| map.last().map(|m| (m.disp_end, None)))
}

/// 公式源码里各类字符对视觉宽度的近似权重：排版命令名、括号、上下标标记本身不占宽，
/// 真正可见的符号占主要宽度，让光标尽量贴近排版后字形而不是按源码字节均匀分布。
fn structural_command_weight(name: &str) -> f32 {
    match name {
        "frac" | "dfrac" | "tfrac" | "cfrac" | "sqrt" | "left" | "right" | "middle" | "big"
        | "Big" | "bigg" | "Bigg" | "begin" | "end" | "text" | "mathrm" | "mathbf" | "mathit"
        | "operatorname" | "substack" | "overset" | "underset" | "stackrel" | "color" | "boxed"
        | "overline" | "underline" | "hat" | "bar" | "vec" | "dot" | "ddot" | "tilde"
        | "widehat" | "widetilde" | "limits" | "nolimits" | "displaystyle" | "textstyle"
        | "scriptstyle" | "scriptscriptstyle" => 0.0,
        _ => 0.9,
    }
}

fn atom_bounds(s: &str) -> Vec<(usize, f32)> {
    let mut bounds = vec![(0usize, 0.0f32)];
    let mut cum = 0.0f32;
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next().unwrap();
        let ch_end = i + ch.len_utf8();
        if ch == '\\' {
            if ch_end < s.len() {
                let nxt = s[ch_end..].chars().next().unwrap();
                if nxt.is_ascii_alphabetic() || nxt == '@' {
                    let mut j = ch_end;
                    while j < s.len() {
                        let cj = s[j..].chars().next().unwrap();
                        if cj.is_ascii_alphabetic() || cj == '@' {
                            j += cj.len_utf8();
                        } else {
                            break;
                        }
                    }
                    let w = structural_command_weight(&s[ch_end..j]);
                    bounds.push((ch_end, cum));
                    let mut k = ch_end;
                    while k < j {
                        let ck = s[k..].chars().next().unwrap();
                        k += ck.len_utf8();
                        if k < j {
                            bounds.push((k, cum));
                        } else {
                            cum += w;
                            bounds.push((k, cum));
                        }
                    }
                    i = j;
                    continue;
                }
                let j = ch_end + nxt.len_utf8();
                let w = match nxt {
                    '\\' | ' ' | ',' | ';' | ':' | '!' | '>' => 0.0,
                    _ => 0.7,
                };
                bounds.push((ch_end, cum));
                cum += w;
                bounds.push((j, cum));
                i = j;
                continue;
            }
            bounds.push((ch_end, cum));
            i = ch_end;
            continue;
        }
        let w = match ch {
            '{' | '}' | '^' | '_' => 0.0,
            '&' => 0.1,
            c if c.is_whitespace() => 0.0,
            c if c.is_ascii_alphanumeric() => 1.0,
            '+' | '-' | '=' | '<' | '>' => 0.9,
            _ => 0.5,
        };
        cum += w;
        bounds.push((ch_end, cum));
        i = ch_end;
    }
    if cum <= 0.0 {
        // 公式全是不可见命令时退化为按字符均匀分布，至少保证可点击定位。
        bounds.clear();
        bounds.push((0, 0.0));
        let n = s.chars().count().max(1) as f32;
        for (idx, (off, ch)) in s.char_indices().enumerate() {
            bounds.push((off + ch.len_utf8(), (idx + 1) as f32 / n));
        }
    }
    bounds
}

/// 公式源码 byte 在公式图片宽度上的比例（0..1）。
pub fn atom_src_fraction(text: &str, m: &MapSeg, src: usize) -> f32 {
    if let Some(map) = &m.atom_map
        && map.len() == m.src_end.saturating_sub(m.src_start) + 1
    {
        let mut off = src.saturating_sub(m.src_start);
        if let Some(slice) = text.get(m.src_start..m.src_end) {
            off = off.min(slice.len());
            while off > 0 && !slice.is_char_boundary(off) {
                off -= 1;
            }
            if let Some(&frac) = map.get(off) {
                return frac.clamp(0.0, 1.0);
            }
        }
    }
    let Some(slice) = text.get(m.src_start..m.src_end) else {
        let slen = m.src_end.saturating_sub(m.src_start);
        return if slen == 0 {
            0.0
        } else {
            (src.saturating_sub(m.src_start) as f32 / slen as f32).clamp(0.0, 1.0)
        };
    };
    let bounds = atom_bounds(slice);
    let total = bounds.last().map_or(0.0, |b| b.1);
    if total <= 0.0 {
        return 0.0;
    }
    let mut off = src.saturating_sub(m.src_start).min(slice.len());
    while off > 0 && !slice.is_char_boundary(off) {
        off -= 1;
    }
    let idx = bounds.iter().rposition(|(b, _)| *b <= off).unwrap_or(0);
    (bounds[idx].1 / total).clamp(0.0, 1.0)
}

/// 公式图片宽度比例 → 最近的公式源码字符边界。
pub fn atom_src_at_fraction(text: &str, m: &MapSeg, frac: f32) -> usize {
    if let Some(map) = &m.atom_map
        && map.len() == m.src_end.saturating_sub(m.src_start) + 1
    {
        let target = frac.clamp(0.0, 1.0);
        let slice = text.get(m.src_start..m.src_end).unwrap_or("");
        let mut best_off = 0usize;
        let mut best_d = f32::INFINITY;
        for (off, &x) in map.iter().enumerate() {
            if off <= slice.len() && !slice.is_char_boundary(off) {
                continue;
            }
            let d = (x - target).abs();
            if d + f32::EPSILON < best_d {
                best_d = d;
                best_off = off.min(slice.len());
            }
        }
        return m.src_start + best_off;
    }
    let Some(slice) = text.get(m.src_start..m.src_end) else {
        let slen = m.src_end.saturating_sub(m.src_start);
        return m.src_start + (frac.clamp(0.0, 1.0) * slen as f32).round() as usize;
    };
    let bounds = atom_bounds(slice);
    let total = bounds.last().map_or(0.0, |b| b.1);
    if total <= 0.0 {
        return m.src_start;
    }
    let target = frac.clamp(0.0, 1.0) * total;
    let mut best = bounds[0];
    let mut best_d = (best.1 - target).abs();
    for &(off, cum) in bounds.iter().skip(1) {
        let d = (cum - target).abs();
        if d + f32::EPSILON < best_d {
            best = (off, cum);
            best_d = d;
        }
    }
    m.src_start + best.0.min(slice.len())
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
    caret_in_buffer_anchor(buf, t, disp, None)
}

/// 带公式原子内部比例的 caret 计算：`atom_frac` 为 `Some(f)` 时按占位 glyph
/// 宽度的 f 倍定位，保证公式中间每个源码字符都有独立光标位置。
pub fn caret_in_buffer_anchor(
    buf: &Buffer,
    t: &LaidText,
    disp: usize,
    atom_frac: Option<f32>,
) -> Option<[f32; 4]> {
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
                if let Some(frac) = atom_frac
                    && disp >= gs
                    && disp < ge
                {
                    x = t.x + g.x + g.w * frac.clamp(0.0, 1.0);
                    break;
                }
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

/// 命中测试：local_x / local_y 相对于该文字块左上角；返回源码 byte 偏移。
///
/// 普通字形按中点吸附到字符边界；公式占位 glyph 按横向比例插值到公式源码内部，
/// 因此点击公式中间可把光标放到对应源码字符之间。
pub fn hit_buffer_src(
    text: &str,
    map: &[MapSeg],
    buf: &Buffer,
    t: &LaidText,
    local_x: f32,
    local_y: f32,
) -> Option<usize> {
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
                    return map_disp_to_src(map, gs);
                }
                if local_x <= x1 {
                    if let Some(m) = map
                        .iter()
                        .find(|m| m.atom && m.disp_start <= gs && ge <= m.disp_end)
                    {
                        let frac = if g.w > 0.0 {
                            ((local_x - x0) / g.w).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        return Some(atom_src_at_fraction(text, m, frac));
                    }
                    if g.w > 0.0 && local_x > x0 + g.w * 0.5 {
                        return map_disp_to_src(map, ge);
                    }
                    return map_disp_to_src(map, gs);
                }
            }
            return map_disp_to_src(map, last_end);
        }
    }
    map_disp_to_src(map, last_disp)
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
