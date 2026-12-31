//! CSS Flexbox 子集：方向、换行、主轴/交叉轴对齐、弹性伸缩与间距。
//!
//! 坐标与 CSS 一致：元素尺寸为内容盒，外边距由 `FlexItem::margin` 提供，容器内边距
//! 由 `Flex::padding` 提供；`layout` 返回每个元素的**内容盒** `Rect`，顺序与输入
//! `FlexItem` 一一对应。支持：
//!
//! - `flex-direction`：row / row-reverse / column / column-reverse
//! - `flex-wrap`：nowrap / wrap / wrap-reverse
//! - `justify-content`：flex-start / flex-end / center / space-between / space-around / space-evenly
//! - `align-items` / `align-self`：stretch / flex-start / flex-end / center
//! - `align-content`：stretch / flex-start / flex-end / center / space-between / space-around / space-evenly
//! - `flex-grow` / `flex-shrink` / `flex-basis`、`min-width` / `max-width` / `min-height` / `max-height`
//! - `row-gap` / `column-gap` 与四边 margin / padding
//!
//! 暂不包含 `order` 重排与 `align-items: baseline`（当前自绘界面不做文字基线对齐）。

use crate::{Insets, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JustifyContent {
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignItems {
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignContent {
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// Flex 容器样式。
#[derive(Clone, Copy, Debug)]
pub struct Flex {
    pub direction: FlexDirection,
    pub wrap: FlexWrap,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_content: AlignContent,
    pub row_gap: f32,
    pub column_gap: f32,
    pub padding: Insets,
}

impl Default for Flex {
    fn default() -> Self {
        Self {
            direction: FlexDirection::Row,
            wrap: FlexWrap::NoWrap,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            align_content: AlignContent::Stretch,
            row_gap: 0.0,
            column_gap: 0.0,
            padding: Insets::ZERO,
        }
    }
}

impl Flex {
    pub fn row() -> Self {
        Self::default()
    }

    pub fn column() -> Self {
        Self {
            direction: FlexDirection::Column,
            ..Self::default()
        }
    }

    pub fn direction(mut self, direction: FlexDirection) -> Self {
        self.direction = direction;
        self
    }

    pub fn wrap(mut self, wrap: FlexWrap) -> Self {
        self.wrap = wrap;
        self
    }

    pub fn justify_content(mut self, justify: JustifyContent) -> Self {
        self.justify_content = justify;
        self
    }

    pub fn align_items(mut self, align: AlignItems) -> Self {
        self.align_items = align;
        self
    }

    pub fn align_content(mut self, align: AlignContent) -> Self {
        self.align_content = align;
        self
    }

    /// 同时设置主轴与交叉轴间距。
    pub fn gap(mut self, gap: f32) -> Self {
        self.row_gap = gap;
        self.column_gap = gap;
        self
    }

    pub fn row_gap(mut self, gap: f32) -> Self {
        self.row_gap = gap;
        self
    }

    pub fn column_gap(mut self, gap: f32) -> Self {
        self.column_gap = gap;
        self
    }

    pub fn padding(mut self, padding: Insets) -> Self {
        self.padding = padding;
        self
    }

    /// 在 `container` 内排布 `items`，返回与输入同序的内容盒矩形。
    pub fn layout(&self, container: Rect, items: &[FlexItem]) -> Vec<Rect> {
        if items.is_empty() {
            return Vec::new();
        }
        let horizontal = matches!(
            self.direction,
            FlexDirection::Row | FlexDirection::RowReverse
        );
        let main_reverse = matches!(
            self.direction,
            FlexDirection::RowReverse | FlexDirection::ColumnReverse
        );
        let cross_reverse = matches!(self.wrap, FlexWrap::WrapReverse);
        let inner = container.inset(self.padding);
        let inner_main = if horizontal { inner.w } else { inner.h };
        let inner_cross = if horizontal { inner.h } else { inner.w };
        let main_gap = if horizontal {
            self.column_gap
        } else {
            self.row_gap
        };
        let cross_gap = if horizontal {
            self.row_gap
        } else {
            self.column_gap
        };

        let base_main: Vec<f32> = items
            .iter()
            .map(|item| {
                if let Some(basis) = item.basis {
                    basis
                } else if horizontal {
                    item.width
                } else {
                    item.height
                }
            })
            .collect();
        let hypothetical_outer: Vec<f32> = items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let (min, max) = main_min_max(item, horizontal);
                clamp_opt(base_main[i], min, max) + main_margin_total(item, horizontal)
            })
            .collect();

        // 1. 按换行规则分行（nowrap 永远是单行）。
        let mut lines: Vec<Vec<usize>> = Vec::new();
        if self.wrap == FlexWrap::NoWrap {
            lines.push((0..items.len()).collect());
        } else {
            let mut current = Vec::new();
            let mut used = 0.0f32;
            for i in 0..items.len() {
                let outer = hypothetical_outer[i];
                let next = if current.is_empty() {
                    outer
                } else {
                    used + main_gap + outer
                };
                if !current.is_empty() && next > inner_main + 0.01 {
                    lines.push(std::mem::take(&mut current));
                    used = outer;
                } else {
                    used = next;
                }
                current.push(i);
            }
            if !current.is_empty() {
                lines.push(current);
            }
        }

        // 2. 每个元素的主轴伸缩基准尺寸（命中 min/max 时冻结，再分配剩余空间）。
        let resolved_main =
            resolve_main_sizes(items, &lines, &base_main, inner_main, main_gap, horizontal);

        // 3. 每行交叉轴尺寸；多行时 align-content 分配剩余空间，nowrap 单行占满内高/内宽。
        let mut line_sizes: Vec<f32> = lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|&i| {
                        let item = &items[i];
                        let cross = cross_base_size(item, horizontal);
                        cross + cross_margin_total(item, horizontal)
                    })
                    .fold(0.0f32, f32::max)
            })
            .collect();
        if self.wrap == FlexWrap::NoWrap {
            for size in &mut line_sizes {
                *size = inner_cross;
            }
        } else if self.align_content == AlignContent::Stretch {
            let gaps = cross_gap * (lines.len().saturating_sub(1)) as f32;
            let extra = inner_cross - line_sizes.iter().sum::<f32>() - gaps;
            if extra > 0.0 {
                let share = extra / lines.len() as f32;
                for size in &mut line_sizes {
                    *size += share;
                }
            }
        }
        let line_total =
            line_sizes.iter().sum::<f32>() + cross_gap * (lines.len().saturating_sub(1)) as f32;
        let cross_leftover = inner_cross - line_total;
        let (mut line_offset, line_gap) = match self.align_content {
            AlignContent::Stretch | AlignContent::FlexStart => (0.0, cross_gap),
            AlignContent::FlexEnd => (cross_leftover, cross_gap),
            AlignContent::Center => (cross_leftover * 0.5, cross_gap),
            AlignContent::SpaceBetween => {
                if cross_leftover > 0.0 && lines.len() > 1 {
                    (0.0, cross_gap + cross_leftover / (lines.len() - 1) as f32)
                } else {
                    (0.0, cross_gap)
                }
            }
            AlignContent::SpaceAround => {
                if cross_leftover > 0.0 {
                    let extra = cross_leftover / lines.len() as f32;
                    (extra * 0.5, cross_gap + extra)
                } else {
                    (cross_leftover * 0.5, cross_gap)
                }
            }
            AlignContent::SpaceEvenly => {
                if cross_leftover > 0.0 {
                    let extra = cross_leftover / (lines.len() + 1) as f32;
                    (extra, cross_gap + extra)
                } else {
                    (cross_leftover * 0.5, cross_gap)
                }
            }
        };

        let main_end = if horizontal {
            inner.x + inner.w
        } else {
            inner.y + inner.h
        };
        let cross_start_phys = if horizontal { inner.y } else { inner.x };
        let cross_end_phys = if horizontal {
            inner.y + inner.h
        } else {
            inner.x + inner.w
        };
        let place_main = |outer_offset: f32, content_size: f32, lead_margin: f32| -> f32 {
            if main_reverse {
                main_end - outer_offset - lead_margin - content_size
            } else {
                inner_main_start(&inner, horizontal) + outer_offset + lead_margin
            }
        };
        let place_cross = |outer_offset: f32, content_size: f32, lead_margin: f32| -> f32 {
            if cross_reverse {
                cross_end_phys - outer_offset - lead_margin - content_size
            } else {
                cross_start_phys + outer_offset + lead_margin
            }
        };

        let mut out = vec![Rect::default(); items.len()];
        for (line_idx, line) in lines.iter().enumerate() {
            let n = line.len();
            let gaps = main_gap * n.saturating_sub(1) as f32;
            let used_main = line
                .iter()
                .map(|&i| resolved_main[i] + main_margin_total(&items[i], horizontal))
                .sum::<f32>()
                + gaps;
            let main_leftover = inner_main - used_main;
            let (mut offset, extra_gap) = match self.justify_content {
                JustifyContent::FlexStart => (0.0, main_gap),
                JustifyContent::FlexEnd => (main_leftover, main_gap),
                JustifyContent::Center => (main_leftover * 0.5, main_gap),
                JustifyContent::SpaceBetween => {
                    if main_leftover > 0.0 && n > 1 {
                        (0.0, main_gap + main_leftover / (n.saturating_sub(1)) as f32)
                    } else {
                        (0.0, main_gap)
                    }
                }
                JustifyContent::SpaceAround => {
                    if main_leftover > 0.0 {
                        let extra = main_leftover / n as f32;
                        (extra * 0.5, main_gap + extra)
                    } else {
                        (main_leftover * 0.5, main_gap)
                    }
                }
                JustifyContent::SpaceEvenly => {
                    if main_leftover > 0.0 {
                        let extra = main_leftover / (n + 1) as f32;
                        (extra, main_gap + extra)
                    } else {
                        (main_leftover * 0.5, main_gap)
                    }
                }
            };
            let line_cross = line_sizes[line_idx];
            for &i in line {
                let item = &items[i];
                let (main_lead, _) = main_margins(item, horizontal, main_reverse);
                let (cross_lead, _) = cross_margins(item, horizontal, cross_reverse);
                let main_content = resolved_main[i];
                let cross_min_max = cross_min_max(item, horizontal);
                let mut cross_content = cross_base_size(item, horizontal);
                let align = item.align_self.unwrap_or(self.align_items);
                let outer_cross = cross_content + cross_margin_total(item, horizontal);
                let inner_cross_offset = match align {
                    AlignItems::Stretch => {
                        let target = (line_cross - cross_margin_total(item, horizontal)).max(0.0);
                        cross_content = clamp_opt(target, cross_min_max.0, cross_min_max.1);
                        0.0
                    }
                    AlignItems::FlexStart => 0.0,
                    AlignItems::FlexEnd => line_cross - outer_cross,
                    AlignItems::Center => (line_cross - outer_cross) * 0.5,
                };
                let main_pos = place_main(offset, main_content, main_lead);
                let cross_pos =
                    place_cross(line_offset + inner_cross_offset, cross_content, cross_lead);
                out[i] = if horizontal {
                    Rect::new(main_pos, cross_pos, main_content, cross_content)
                } else {
                    Rect::new(cross_pos, main_pos, cross_content, main_content)
                };
                offset += main_content + main_margin_total(item, horizontal) + extra_gap;
            }
            line_offset += line_cross + line_gap;
        }
        out
    }
}

fn inner_main_start(inner: &Rect, horizontal: bool) -> f32 {
    if horizontal { inner.x } else { inner.y }
}

fn clamp_opt(value: f32, min: Option<f32>, max: Option<f32>) -> f32 {
    let mut v = value.max(0.0);
    if let Some(min) = min {
        v = v.max(min);
    }
    if let Some(max) = max {
        v = v.min(max);
    }
    v
}

fn main_min_max(item: &FlexItem, horizontal: bool) -> (Option<f32>, Option<f32>) {
    if horizontal {
        (item.min_width, item.max_width)
    } else {
        (item.min_height, item.max_height)
    }
}

fn cross_min_max(item: &FlexItem, horizontal: bool) -> (Option<f32>, Option<f32>) {
    if horizontal {
        (item.min_height, item.max_height)
    } else {
        (item.min_width, item.max_width)
    }
}

fn main_margins(item: &FlexItem, horizontal: bool, reverse: bool) -> (f32, f32) {
    if horizontal {
        if reverse {
            (item.margin.right, item.margin.left)
        } else {
            (item.margin.left, item.margin.right)
        }
    } else if reverse {
        (item.margin.bottom, item.margin.top)
    } else {
        (item.margin.top, item.margin.bottom)
    }
}

fn cross_margins(item: &FlexItem, horizontal: bool, cross_reverse: bool) -> (f32, f32) {
    if horizontal {
        if cross_reverse {
            (item.margin.bottom, item.margin.top)
        } else {
            (item.margin.top, item.margin.bottom)
        }
    } else if cross_reverse {
        (item.margin.right, item.margin.left)
    } else {
        (item.margin.left, item.margin.right)
    }
}

fn main_margin_total(item: &FlexItem, horizontal: bool) -> f32 {
    if horizontal {
        item.margin.left + item.margin.right
    } else {
        item.margin.top + item.margin.bottom
    }
}

fn cross_margin_total(item: &FlexItem, horizontal: bool) -> f32 {
    if horizontal {
        item.margin.top + item.margin.bottom
    } else {
        item.margin.left + item.margin.right
    }
}

fn cross_base_size(item: &FlexItem, horizontal: bool) -> f32 {
    let (min, max) = cross_min_max(item, horizontal);
    clamp_opt(if horizontal { item.height } else { item.width }, min, max)
}

fn resolve_main_sizes(
    items: &[FlexItem],
    lines: &[Vec<usize>],
    base_main: &[f32],
    inner_main: f32,
    main_gap: f32,
    horizontal: bool,
) -> Vec<f32> {
    let mut resolved = base_main.to_vec();
    for (i, item) in items.iter().enumerate() {
        let (min, max) = main_min_max(item, horizontal);
        resolved[i] = clamp_opt(base_main[i], min, max);
    }
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let gaps = main_gap * line.len().saturating_sub(1) as f32;
        let mut frozen = vec![false; line.len()];
        for _ in 0..=line.len() {
            let used = line
                .iter()
                .map(|&i| resolved[i] + main_margin_total(&items[i], horizontal))
                .sum::<f32>()
                + gaps;
            let free = inner_main - used;
            if free.abs() < 0.001 {
                break;
            }
            let (grow_sum, shrink_sum) = if free > 0.0 {
                (
                    line.iter()
                        .enumerate()
                        .filter(|(pos, _)| !frozen[*pos])
                        .map(|(_, &i)| items[i].grow.max(0.0))
                        .sum::<f32>(),
                    0.0,
                )
            } else {
                (
                    0.0,
                    line.iter()
                        .enumerate()
                        .filter(|(pos, _)| !frozen[*pos])
                        .map(|(_, &i)| items[i].shrink.max(0.0) * base_main[i].max(0.0))
                        .sum::<f32>(),
                )
            };
            let factor_sum = if free > 0.0 { grow_sum } else { shrink_sum };
            if factor_sum <= 0.0 {
                break;
            }
            let mut any = false;
            let mut froze = false;
            for (pos, &i) in line.iter().enumerate() {
                if frozen[pos] {
                    continue;
                }
                let factor = if free > 0.0 {
                    items[i].grow.max(0.0)
                } else {
                    items[i].shrink.max(0.0) * base_main[i].max(0.0)
                };
                if factor <= 0.0 {
                    continue;
                }
                let target = resolved[i] + free * factor / factor_sum;
                let (min, max) = main_min_max(&items[i], horizontal);
                let clamped = clamp_opt(target, min, max);
                if (clamped - target).abs() > 0.001 {
                    frozen[pos] = true;
                    froze = true;
                }
                resolved[i] = clamped;
                any = true;
            }
            if !any || !froze {
                // 所有元素都还能继续伸缩时，一次分配已把 free 吃完，直接结束。
                break;
            }
        }
    }
    resolved
}

/// 单个 flex item：`width` / `height` 是内容固有尺寸，`basis` 覆盖主轴基准尺寸。
#[derive(Clone, Copy, Debug)]
pub struct FlexItem {
    pub width: f32,
    pub height: f32,
    pub basis: Option<f32>,
    pub grow: f32,
    pub shrink: f32,
    pub min_width: Option<f32>,
    pub max_width: Option<f32>,
    pub min_height: Option<f32>,
    pub max_height: Option<f32>,
    pub margin: Insets,
    pub align_self: Option<AlignItems>,
}

impl FlexItem {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            basis: None,
            grow: 0.0,
            shrink: 1.0,
            min_width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            margin: Insets::ZERO,
            align_self: None,
        }
    }

    pub fn basis(mut self, basis: f32) -> Self {
        self.basis = Some(basis);
        self
    }

    pub fn grow(mut self, grow: f32) -> Self {
        self.grow = grow;
        self
    }

    pub fn shrink(mut self, shrink: f32) -> Self {
        self.shrink = shrink;
        self
    }

    pub fn min_width(mut self, min: f32) -> Self {
        self.min_width = Some(min);
        self
    }

    pub fn max_width(mut self, max: f32) -> Self {
        self.max_width = Some(max);
        self
    }

    pub fn min_height(mut self, min: f32) -> Self {
        self.min_height = Some(min);
        self
    }

    pub fn max_height(mut self, max: f32) -> Self {
        self.max_height = Some(max);
        self
    }

    pub fn margin(mut self, margin: Insets) -> Self {
        self.margin = margin;
        self
    }

    pub fn align_self(mut self, align: AlignItems) -> Self {
        self.align_self = Some(align);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 0.01, "{a} != {b}");
    }

    #[test]
    fn row_grow_and_justify() {
        let container = Rect::new(0.0, 0.0, 300.0, 100.0);
        let items = [
            FlexItem::new(50.0, 30.0).grow(1.0),
            FlexItem::new(50.0, 30.0).grow(2.0),
        ];
        let out = Flex::row().layout(container, &items);
        approx(out[0].w, 50.0 + 200.0 / 3.0);
        approx(out[1].w, 50.0 + 400.0 / 3.0);
        approx(out[0].x, 0.0);
        approx(out[1].x, out[0].w);
        approx(out[0].h, 100.0);
    }

    #[test]
    fn row_justify_content_variants() {
        let container = Rect::new(0.0, 0.0, 300.0, 40.0);
        let items = [FlexItem::new(40.0, 20.0), FlexItem::new(60.0, 20.0)];
        let start = Flex::row().layout(container, &items);
        approx(start[0].x, 0.0);
        approx(start[1].x, 40.0);

        let center = Flex::row()
            .justify_content(JustifyContent::Center)
            .layout(container, &items);
        approx(center[0].x, 100.0);
        approx(center[1].x, 140.0);

        let between = Flex::row()
            .justify_content(JustifyContent::SpaceBetween)
            .layout(container, &items);
        approx(between[0].x, 0.0);
        approx(between[1].x, 240.0);

        let around = Flex::row()
            .justify_content(JustifyContent::SpaceAround)
            .layout(container, &items);
        // 剩余 200，每项两侧份数 200/2=100，首项前留 50
        approx(around[0].x, 50.0);
        approx(around[1].x, 190.0);

        let evenly = Flex::row()
            .justify_content(JustifyContent::SpaceEvenly)
            .layout(container, &items);
        // 剩余 200 分三份
        approx(evenly[0].x, 200.0 / 3.0);
        approx(evenly[1].x, 200.0 / 3.0 * 2.0 + 40.0);
    }

    #[test]
    fn align_items_and_align_self() {
        let container = Rect::new(0.0, 0.0, 200.0, 100.0);
        let items = [
            FlexItem::new(40.0, 20.0),
            FlexItem::new(40.0, 20.0).align_self(AlignItems::Center),
            FlexItem::new(40.0, 20.0).align_self(AlignItems::FlexEnd),
        ];
        let out = Flex::row().layout(container, &items);
        approx(out[0].h, 100.0);
        approx(out[0].y, 0.0);
        approx(out[1].y, 40.0);
        approx(out[2].y, 80.0);
    }

    #[test]
    fn column_direction_and_reverse() {
        let container = Rect::new(0.0, 0.0, 100.0, 200.0);
        let items = [FlexItem::new(30.0, 40.0), FlexItem::new(50.0, 60.0)];
        let col = Flex::column()
            .justify_content(JustifyContent::SpaceBetween)
            .layout(container, &items);
        approx(col[0].x, 0.0);
        approx(col[0].w, 100.0);
        approx(col[0].y, 0.0);
        approx(col[0].h, 40.0);
        approx(col[1].y, 140.0);
        approx(col[1].h, 60.0);

        let rev = Flex::column()
            .direction(FlexDirection::ColumnReverse)
            .layout(container, &items);
        approx(rev[0].y, 160.0);
        approx(rev[1].y, 100.0);
    }

    #[test]
    fn row_reverse_places_first_item_at_right() {
        let container = Rect::new(0.0, 0.0, 300.0, 40.0);
        let items = [FlexItem::new(50.0, 20.0), FlexItem::new(80.0, 20.0)];
        let out = Flex::row()
            .direction(FlexDirection::RowReverse)
            .gap(10.0)
            .layout(container, &items);
        approx(out[0].x, 250.0);
        approx(out[1].x, 160.0);
    }

    #[test]
    fn wrap_and_align_content() {
        let container = Rect::new(0.0, 0.0, 120.0, 100.0);
        let items = [
            FlexItem::new(50.0, 20.0),
            FlexItem::new(50.0, 30.0),
            FlexItem::new(50.0, 20.0),
        ];
        let wrap = Flex::row()
            .wrap(FlexWrap::Wrap)
            .gap(10.0)
            .align_items(AlignItems::FlexStart)
            .layout(container, &items);
        // 第一行 50+10+50=110，第三项换行；两行高度分别 30 / 20，默认 stretch 拉满交叉轴
        approx(wrap[0].x, 0.0);
        approx(wrap[1].x, 60.0);
        approx(wrap[2].x, 0.0);
        approx(wrap[2].y, 30.0 + 10.0 + (100.0 - 30.0 - 10.0 - 20.0) / 2.0);
    }

    #[test]
    fn padding_margins_and_gap() {
        let container = Rect::new(10.0, 20.0, 200.0, 100.0);
        let items = [
            FlexItem::new(20.0, 30.0).margin(Insets::new(5.0, 7.0, 9.0, 11.0)),
            FlexItem::new(30.0, 30.0),
        ];
        let out = Flex::row()
            .gap(4.0)
            .padding(Insets::all(8.0))
            .align_items(AlignItems::FlexStart)
            .layout(container, &items);
        // 内容区从 (18,28) 开始；首项外边距左 5，上 7
        approx(out[0].x, 23.0);
        approx(out[0].y, 35.0);
        // 首项外边距盒宽 5+20+9=34，加 gap4 => 第二项起点
        approx(out[1].x, 18.0 + 34.0 + 4.0);
    }

    #[test]
    fn shrink_and_min_width() {
        let container = Rect::new(0.0, 0.0, 100.0, 20.0);
        let items = [
            FlexItem::new(80.0, 20.0),
            FlexItem::new(80.0, 20.0).min_width(50.0),
        ];
        let out = Flex::row().layout(container, &items);
        approx(out[0].w, 50.0);
        approx(out[1].w, 50.0);
    }

    #[test]
    fn grow_respects_max_width_and_redistributes() {
        let container = Rect::new(0.0, 0.0, 300.0, 20.0);
        let items = [
            FlexItem::new(50.0, 20.0).grow(1.0).max_width(80.0),
            FlexItem::new(50.0, 20.0).grow(1.0),
        ];
        let out = Flex::row().layout(container, &items);
        approx(out[0].w, 80.0);
        approx(out[1].w, 220.0);
    }

    #[test]
    fn wrap_reverse_starts_lines_from_bottom() {
        let container = Rect::new(0.0, 0.0, 120.0, 100.0);
        let items = [
            FlexItem::new(50.0, 20.0),
            FlexItem::new(50.0, 30.0),
            FlexItem::new(50.0, 20.0),
        ];
        let out = Flex::row()
            .wrap(FlexWrap::WrapReverse)
            .align_items(AlignItems::FlexStart)
            .align_content(AlignContent::FlexStart)
            .gap(10.0)
            .layout(container, &items);
        // 第一行贴交叉轴起点（反转后是底部），第三项在上一行
        approx(out[0].y, 80.0);
        approx(out[2].y, 40.0);
    }
}
