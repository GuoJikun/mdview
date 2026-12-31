//! 可复用的基础界面元素：Div、Button、Input、Checkbox、Select、Range、Kbd 与 Chip。
//!
//! 元素命名尽量与 HTML 同名元素保持相同语义（Div / Button / Input / Select / Kbd 等），
//! 没有直接对应标签的 Chip 沿用通用叫法。这里只负责“一个元素长什么样”，不包含业务
//! 状态；命中区域仍由调用方登记，保证交互逻辑不受绘制重构影响。

use glyphon::{Family, Weight};

use crate::{Canvas, Rect, Rgba, hexa, theme::Palette, white};

// ---- 文本 ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextVAlign {
    Top,
    Middle,
    Bottom,
}

/// 单行 UI 文本元素：统一字号、字重、颜色、字体族、对齐方式与裁剪区。
#[derive(Clone, Copy)]
pub struct Text<'a> {
    pub content: &'a str,
    pub size: f32,
    pub weight: Weight,
    pub color: Rgba,
    pub family: Family<'static>,
    pub align: TextAlign,
    pub valign: TextVAlign,
    pub clip: Option<[f32; 4]>,
}

impl<'a> Text<'a> {
    pub fn new(content: &'a str, size: f32, weight: Weight, color: Rgba) -> Self {
        Self {
            content,
            size,
            weight,
            color,
            family: Family::SansSerif,
            align: TextAlign::Left,
            valign: TextVAlign::Top,
            clip: None,
        }
    }

    pub fn family(mut self, family: Family<'static>) -> Self {
        self.family = family;
        self
    }

    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    pub fn valign(mut self, valign: TextVAlign) -> Self {
        self.valign = valign;
        self
    }

    pub fn clip(mut self, clip: Option<[f32; 4]>) -> Self {
        self.clip = clip;
        self
    }
}

/// 在 `r` 定出的排版盒内绘制单行文本；`r` 的宽高用于对齐，返回文本宽度。
pub fn paint_text<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, text: &Text<'_>) -> f32 {
    if text.content.is_empty() {
        return 0.0;
    }
    let x = match text.align {
        TextAlign::Left => r.x,
        TextAlign::Center => {
            let w = p.measure(text.content, text.size, text.weight, text.family);
            r.x + (r.w - w) * 0.5
        }
        TextAlign::Right => {
            let w = p.measure(text.content, text.size, text.weight, text.family);
            r.x + r.w - w
        }
    };
    match text.valign {
        TextVAlign::Top => p.text_at(
            layer,
            text.content,
            x,
            r.y,
            text.size,
            text.weight,
            text.color,
            text.family,
            text.clip,
        ),
        TextVAlign::Middle => p.text_center_y(
            layer,
            text.content,
            x,
            r.y + r.h * 0.5,
            text.size,
            text.weight,
            text.color,
            text.family,
            text.clip,
        ),
        TextVAlign::Bottom => {
            let line_h = (text.size * 1.38).max(text.size + 2.0);
            p.text_at(
                layer,
                text.content,
                x,
                r.y + r.h - line_h,
                text.size,
                text.weight,
                text.color,
                text.family,
                text.clip,
            )
        }
    }
}

// ---- 面板 ------------------------------------------------------------------

/// 浮层 / 弹窗的近似投影：偏移后的圆角矩形，或 `blur > 0` 时四周均匀扩散的柔化投影。
#[derive(Clone, Copy)]
pub struct Shadow {
    pub dx: f32,
    pub dy: f32,
    pub grow_x: f32,
    pub grow_y: f32,
    pub radius: f32,
    pub color: Rgba,
    /// 柔化扩散半径：大于 0 时忽略 dx/dy/grow，在容器四周画多层半透明圆角矩形形成渐变阴影。
    pub blur: f32,
}

/// 带圆角、可选描边与投影的容器面板。
#[derive(Clone, Copy)]
pub struct Div {
    pub radius: f32,
    pub border: Rgba,
    pub fill: Rgba,
    pub border_width: f32,
    pub shadow: Option<Shadow>,
}

impl Div {
    pub fn new(radius: f32, border: Rgba, fill: Rgba) -> Self {
        Self {
            radius,
            border,
            fill,
            border_width: 1.0,
            shadow: None,
        }
    }

    pub fn border_width(mut self, border_width: f32) -> Self {
        self.border_width = border_width;
        self
    }

    pub fn shadow(
        mut self,
        dx: f32,
        dy: f32,
        grow_x: f32,
        grow_y: f32,
        radius: f32,
        color: Rgba,
    ) -> Self {
        self.shadow = Some(Shadow {
            dx,
            dy,
            grow_x,
            grow_y,
            radius,
            color,
            blur: 0.0,
        });
        self
    }

    /// 四周均匀扩散的柔化投影：多层半透明圆角矩形叠加出由内向外渐淡的阴影。
    pub fn soft_shadow(mut self, blur: f32, color: Rgba) -> Self {
        self.shadow = Some(Shadow {
            dx: 0.0,
            dy: 0.0,
            grow_x: 0.0,
            grow_y: 0.0,
            radius: self.radius,
            color,
            blur,
        });
        self
    }
}

pub fn paint_div<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, div: &Div) {
    if let Some(shadow) = div.shadow {
        if shadow.blur > 0.0 {
            // 由外到内叠多层低透明度圆角矩形：最外层几乎透明，越靠内叠加越多，
            // 形成四面发散、非纯色的柔和阴影；卡片本体随后覆盖中心区域。
            let spread = shadow.blur;
            let steps = (spread * 2.0).ceil().clamp(8.0, 24.0) as usize;
            let layer_color = shadow.color.with_a(shadow.color.a / steps as f32);
            for i in 0..steps {
                let expand = spread * (steps - i) as f32 / steps as f32;
                p.rrect(
                    layer,
                    r.x - expand,
                    r.y - expand,
                    r.w + expand * 2.0,
                    r.h + expand * 2.0,
                    div.radius + expand,
                    layer_color,
                );
            }
        } else {
            p.rrect(
                layer,
                r.x + shadow.dx,
                r.y + shadow.dy,
                r.w + shadow.grow_x,
                r.h + shadow.grow_y,
                shadow.radius,
                shadow.color,
            );
        }
    }
    if div.border_width > 0.0 {
        p.border_rect(
            layer,
            r.x,
            r.y,
            r.w,
            r.h,
            div.radius,
            div.border_width,
            div.border,
            div.fill,
        );
    } else {
        p.rrect(layer, r.x, r.y, r.w, r.h, div.radius, div.fill);
    }
}

/// 模态弹窗统一的半透明遮罩。
pub fn paint_backdrop<P: Canvas + ?Sized>(p: &mut P, layer: usize, w: f32, h: f32) {
    p.rect(layer, 0.0, 0.0, w, h, hexa(0x000000, 0.32));
}

// ---- 按钮 ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonAlign {
    Center,
    Left,
}

#[derive(Clone, Copy)]
pub struct Button<'a> {
    pub label: &'a str,
    pub kind: ButtonKind,
    pub radius: f32,
    pub font_size: f32,
    pub weight: Weight,
    pub align: ButtonAlign,
    pub pad_x: f32,
    pub border: Option<Rgba>,
    pub clip: Option<[f32; 4]>,
    pub focused: bool,
}

impl<'a> Button<'a> {
    pub fn primary(label: &'a str, radius: f32) -> Self {
        Self {
            label,
            kind: ButtonKind::Primary,
            radius,
            font_size: 12.0,
            weight: Weight::MEDIUM,
            align: ButtonAlign::Center,
            pad_x: 14.0,
            border: None,
            clip: None,
            focused: false,
        }
    }

    pub fn secondary(label: &'a str, radius: f32) -> Self {
        Self {
            label,
            kind: ButtonKind::Secondary,
            radius,
            font_size: 12.0,
            weight: Weight::NORMAL,
            align: ButtonAlign::Center,
            pad_x: 14.0,
            border: None,
            clip: None,
            focused: false,
        }
    }

    pub fn font_size(mut self, size: f32) -> Self {
        self.font_size = size;
        self
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    pub fn align(mut self, align: ButtonAlign) -> Self {
        self.align = align;
        self
    }

    pub fn pad_x(mut self, pad_x: f32) -> Self {
        self.pad_x = pad_x;
        self
    }

    pub fn border(mut self, border: Rgba) -> Self {
        self.border = Some(border);
        self
    }

    pub fn clip(mut self, clip: Option<[f32; 4]>) -> Self {
        self.clip = clip;
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

pub fn paint_button<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, btn: Button<'_>) {
    let pal = *p.palette();
    let fg = match btn.kind {
        ButtonKind::Primary => {
            if btn.focused {
                p.border_rect(
                    layer,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    btn.radius,
                    2.0,
                    white(),
                    pal.accent,
                );
            } else {
                p.rrect(layer, r.x, r.y, r.w, r.h, btn.radius, pal.accent);
            }
            white()
        }
        ButtonKind::Secondary => {
            let border = if btn.focused {
                pal.accent
            } else {
                btn.border.unwrap_or(pal.hairline)
            };
            p.border_rect(
                layer,
                r.x,
                r.y,
                r.w,
                r.h,
                btn.radius,
                if btn.focused { 2.0 } else { 1.0 },
                border,
                pal.control,
            );
            pal.text
        }
    };
    let text_x = match btn.align {
        ButtonAlign::Left => r.x + btn.pad_x,
        ButtonAlign::Center => {
            let tw = p.measure(btn.label, btn.font_size, btn.weight, Family::SansSerif);
            r.x + (r.w - tw) * 0.5
        }
    };
    let _ = p.text_center_y(
        layer,
        btn.label,
        text_x,
        r.y + r.h * 0.5,
        btn.font_size,
        btn.weight,
        fg,
        Family::SansSerif,
        btn.clip,
    );
}

// ---- 输入框 ----------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InputAlign {
    Top,
    Center,
}

#[derive(Clone, Copy)]
pub struct CaretStyle {
    pub color: Rgba,
    pub width: f32,
    pub height: f32,
}

impl CaretStyle {
    pub fn new(color: Rgba, width: f32, height: f32) -> Self {
        Self {
            color,
            width,
            height,
        }
    }
}

pub struct Input<'a> {
    pub value: &'a str,
    pub placeholder: &'a str,
    pub focused: bool,
    pub radius: f32,
    pub fill: Rgba,
    pub border: Rgba,
    pub focus_border: Rgba,
    pub text_color: Rgba,
    pub placeholder_color: Rgba,
    pub font_size: f32,
    pub weight: Weight,
    pub pad_x: f32,
    pub clip_left: f32,
    pub clip_right: f32,
    pub align: InputAlign,
    pub caret: Option<CaretStyle>,
}

impl<'a> Input<'a> {
    pub fn new(value: &'a str, placeholder: &'a str, focused: bool, pal: &Palette) -> Self {
        Self {
            value,
            placeholder,
            focused,
            radius: 5.0,
            fill: pal.control,
            border: pal.border,
            focus_border: pal.accent,
            text_color: pal.text,
            placeholder_color: pal.faint,
            font_size: 12.0,
            weight: Weight::NORMAL,
            pad_x: 7.0,
            clip_left: 4.0,
            clip_right: 4.0,
            align: InputAlign::Top,
            caret: None,
        }
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn fill(mut self, fill: Rgba) -> Self {
        self.fill = fill;
        self
    }

    pub fn border(mut self, border: Rgba) -> Self {
        self.border = border;
        self
    }

    pub fn focus_border(mut self, focus_border: Rgba) -> Self {
        self.focus_border = focus_border;
        self
    }

    pub fn text_color(mut self, text_color: Rgba) -> Self {
        self.text_color = text_color;
        self
    }

    pub fn placeholder_color(mut self, placeholder_color: Rgba) -> Self {
        self.placeholder_color = placeholder_color;
        self
    }

    pub fn pad_x(mut self, pad_x: f32) -> Self {
        self.pad_x = pad_x;
        self
    }

    pub fn clip_horizontal(mut self, left: f32, right: f32) -> Self {
        self.clip_left = left;
        self.clip_right = right;
        self
    }

    pub fn align(mut self, align: InputAlign) -> Self {
        self.align = align;
        self
    }

    pub fn caret(mut self, caret: Option<CaretStyle>) -> Self {
        self.caret = caret;
        self
    }
}

pub fn paint_input<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, field: Input<'_>) {
    let border = if field.focused {
        field.focus_border
    } else {
        field.border
    };
    p.border_rect(
        layer,
        r.x,
        r.y,
        r.w,
        r.h,
        field.radius,
        1.0,
        border,
        field.fill,
    );
    let (shown, color) = if field.value.is_empty() {
        (field.placeholder, field.placeholder_color)
    } else {
        (field.value, field.text_color)
    };
    let clip = Some([
        r.x + field.clip_left,
        r.y,
        (r.w - field.clip_left - field.clip_right).max(1.0),
        r.h,
    ]);
    match field.align {
        InputAlign::Top => {
            let _ = p.text(
                layer,
                shown,
                r.x + field.pad_x,
                r.y + 5.0,
                field.font_size,
                field.weight,
                color,
                clip,
            );
        }
        InputAlign::Center => {
            let _ = p.text_center_y(
                layer,
                shown,
                r.x + field.pad_x,
                r.y + r.h * 0.5,
                field.font_size,
                field.weight,
                color,
                Family::SansSerif,
                clip,
            );
        }
    }
    if let Some(caret) = field.caret {
        let tw = p.measure(
            field.value,
            field.font_size,
            field.weight,
            Family::SansSerif,
        );
        let x = (r.x + field.pad_x + tw).min(r.x + r.w - 4.0);
        let y = match field.align {
            InputAlign::Top => r.y + 5.0,
            InputAlign::Center => r.y + (r.h - caret.height) * 0.5,
        };
        p.rect(layer, x, y, caret.width, caret.height, caret.color);
    }
}

// ---- 其他小元素 ------------------------------------------------------------

pub fn paint_checkbox<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, checked: bool) {
    paint_checkbox_focus(p, layer, r, checked, false);
}

pub fn paint_checkbox_focus<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    r: Rect,
    checked: bool,
    focused: bool,
) {
    let pal = *p.palette();
    p.border_rect(
        layer,
        r.x,
        r.y,
        r.w,
        r.h,
        4.0,
        if focused { 2.0 } else { 1.0 },
        if focused { pal.accent } else { pal.border },
        if checked { pal.accent } else { pal.control },
    );
    if checked {
        let _ = p.text_center_y(
            layer,
            "✓",
            r.x + 5.0,
            r.y + r.h * 0.5,
            12.0,
            Weight::BOLD,
            white(),
            Family::SansSerif,
            None,
        );
    }
}

pub const SELECT_ROW_HEIGHT: f32 = 26.0;
pub const SELECT_LIST_PAD: f32 = 4.0;
pub const SELECT_LIST_MAX_VISIBLE: usize = 8;

/// 下拉选择框的选项描述。
#[derive(Clone, Copy)]
pub struct SelectOption<'a> {
    pub value: &'a str,
    pub label: &'a str,
    pub disabled: bool,
}

impl<'a> SelectOption<'a> {
    pub fn new(value: &'a str, label: &'a str) -> Self {
        Self {
            value,
            label,
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// 收起状态的下拉选择框。
#[derive(Clone, Copy)]
pub struct Select<'a> {
    pub label: &'a str,
    pub placeholder: bool,
    pub focused: bool,
    pub open: bool,
    pub disabled: bool,
    pub radius: f32,
    pub fill: Rgba,
    pub border: Rgba,
    pub focus_border: Rgba,
    pub text_color: Rgba,
    pub placeholder_color: Rgba,
    pub font_size: f32,
    pub weight: Weight,
    pub pad_x: f32,
}

impl<'a> Select<'a> {
    pub fn new(label: &'a str, focused: bool, pal: &Palette) -> Self {
        Self {
            label,
            placeholder: false,
            focused,
            open: false,
            disabled: false,
            radius: 5.0,
            fill: pal.control,
            border: pal.border,
            focus_border: pal.accent,
            text_color: pal.text,
            placeholder_color: pal.faint,
            font_size: 12.0,
            weight: Weight::NORMAL,
            pad_x: 8.0,
        }
    }

    pub fn placeholder(mut self, placeholder: bool) -> Self {
        self.placeholder = placeholder;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn fill(mut self, fill: Rgba) -> Self {
        self.fill = fill;
        self
    }

    pub fn border(mut self, border: Rgba) -> Self {
        self.border = border;
        self
    }

    pub fn focus_border(mut self, focus_border: Rgba) -> Self {
        self.focus_border = focus_border;
        self
    }

    pub fn text_color(mut self, text_color: Rgba) -> Self {
        self.text_color = text_color;
        self
    }

    pub fn placeholder_color(mut self, placeholder_color: Rgba) -> Self {
        self.placeholder_color = placeholder_color;
        self
    }

    pub fn font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        self
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    pub fn pad_x(mut self, pad_x: f32) -> Self {
        self.pad_x = pad_x;
        self
    }
}

/// 绘制下拉选择框的收起外观。
pub fn paint_select<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, select: &Select<'_>) {
    let pal = *p.palette();
    let active = select.focused || select.open;
    let border = if select.disabled {
        pal.hairline
    } else if active {
        select.focus_border
    } else {
        select.border
    };
    let fill = if select.disabled { pal.bg } else { select.fill };
    p.border_rect(
        layer,
        r.x,
        r.y,
        r.w,
        r.h,
        select.radius,
        if active { 2.0 } else { 1.0 },
        border,
        fill,
    );
    let arrow_r = Rect::new(r.x + r.w - 24.0, r.y, 24.0, r.h);
    let arrow_color = if select.disabled {
        pal.faint
    } else if select.open {
        pal.accent
    } else {
        pal.muted
    };
    let _ = paint_text(
        p,
        layer,
        arrow_r,
        &Text::new("▾", 11.0, Weight::NORMAL, arrow_color)
            .align(TextAlign::Center)
            .valign(TextVAlign::Middle),
    );
    let content_r = Rect::new(
        r.x + select.pad_x,
        r.y,
        (r.w - select.pad_x - 26.0).max(1.0),
        r.h,
    );
    let clip = Some([content_r.x, content_r.y, content_r.w, content_r.h]);
    let color = if select.disabled {
        pal.faint
    } else if select.placeholder {
        select.placeholder_color
    } else {
        select.text_color
    };
    let _ = paint_text(
        p,
        layer,
        content_r,
        &Text::new(select.label, select.font_size, select.weight, color)
            .valign(TextVAlign::Middle)
            .clip(clip),
    );
}

/// 兼容旧调用：按标签和聚焦状态绘制收起态选择框。
pub fn paint_select_focus<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    r: Rect,
    label: &str,
    focused: bool,
) {
    let pal = *p.palette();
    paint_select(p, layer, r, &Select::new(label, focused, &pal));
}

pub fn select_list_visible_rows(option_count: usize) -> usize {
    option_count.min(SELECT_LIST_MAX_VISIBLE)
}

#[derive(Clone, Debug)]
pub struct SelectListLayout {
    pub panel: Rect,
    /// 当前可视行的矩形，与 `first..first + rows.len()` 的选项一一对应。
    pub rows: Vec<Rect>,
    pub first: usize,
    pub visible_rows: usize,
}

/// 计算下拉选项面板的位置与可视行：优先向下展开，下方空间不足时向上翻转，
/// 超出最大可见行数时按 `scroll` 截取窗口。
pub fn select_list_layout(
    anchor: Rect,
    option_count: usize,
    scroll: usize,
    viewport: Rect,
) -> SelectListLayout {
    let visible_rows = select_list_visible_rows(option_count);
    let panel_h = SELECT_LIST_PAD * 2.0 + visible_rows as f32 * SELECT_ROW_HEIGHT;
    let gap = 2.0;
    let below = viewport.y + viewport.h - (anchor.y + anchor.h);
    let above = anchor.y - viewport.y;
    let below_y = anchor.y + anchor.h + gap;
    let above_y = anchor.y - panel_h - gap;
    let y = if below >= panel_h || below >= above {
        below_y
    } else {
        above_y
    };
    let max_y = (viewport.y + viewport.h - panel_h).max(viewport.y);
    let y = y.clamp(viewport.y, max_y);
    let x = anchor
        .x
        .min(viewport.x + viewport.w - anchor.w)
        .max(viewport.x);
    let panel = Rect::new(x, y, anchor.w, panel_h);
    let max_scroll = option_count.saturating_sub(visible_rows);
    let first = scroll.min(max_scroll);
    let rows = (0..visible_rows)
        .map(|i| {
            Rect::new(
                panel.x + SELECT_LIST_PAD,
                panel.y + SELECT_LIST_PAD + i as f32 * SELECT_ROW_HEIGHT,
                (panel.w - SELECT_LIST_PAD * 2.0).max(1.0),
                SELECT_ROW_HEIGHT,
            )
        })
        .collect();
    SelectListLayout {
        panel,
        rows,
        first,
        visible_rows,
    }
}

/// 绘制展开的下拉选项面板。
pub fn paint_select_list<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    layout: &SelectListLayout,
    options: &[SelectOption<'_>],
    selected: Option<usize>,
    highlighted: Option<usize>,
) {
    let pal = *p.palette();
    let div = Div::new(6.0, pal.tile_border, pal.control).soft_shadow(6.0, hexa(0x000000, 0.14));
    paint_div(p, layer, layout.panel, &div);
    for (row_index, row) in layout.rows.iter().enumerate() {
        let idx = layout.first + row_index;
        let Some(option) = options.get(idx) else {
            continue;
        };
        let is_selected = selected == Some(idx);
        let is_highlighted = highlighted == Some(idx) && !option.disabled;
        if is_highlighted {
            p.rrect(layer, row.x, row.y, row.w, row.h, 4.0, pal.accent_soft);
        }
        let color = if option.disabled {
            pal.faint
        } else if is_highlighted {
            pal.accent
        } else {
            pal.text
        };
        let label_clip = Some([row.x + 8.0, row.y, (row.w - 32.0).max(1.0), row.h]);
        let label_r = Rect::new(row.x + 8.0, row.y, (row.w - 32.0).max(1.0), row.h);
        let _ = paint_text(
            p,
            layer,
            label_r,
            &Text::new(option.label, 12.0, Weight::NORMAL, color)
                .valign(TextVAlign::Middle)
                .clip(label_clip),
        );
        if is_selected {
            let check_r = Rect::new(row.x + row.w - 22.0, row.y, 16.0, row.h);
            let _ = paint_text(
                p,
                layer,
                check_r,
                &Text::new("✓", 12.0, Weight::BOLD, pal.accent)
                    .align(TextAlign::Center)
                    .valign(TextVAlign::Middle),
            );
        }
    }
    // 选项超过可视行数时在右侧画一个细滚动条指示当前窗口位置。
    if options.len() > layout.visible_rows && layout.visible_rows > 0 {
        let track_h = (layout.panel.h - SELECT_LIST_PAD * 2.0).max(1.0);
        let track_x = layout.panel.x + layout.panel.w - 6.0;
        let track_y = layout.panel.y + SELECT_LIST_PAD;
        p.rrect(layer, track_x, track_y, 3.0, track_h, 1.5, pal.hairline);
        let thumb_h = (track_h * layout.visible_rows as f32 / options.len() as f32)
            .max(16.0)
            .min(track_h);
        let max_scroll = options.len().saturating_sub(layout.visible_rows);
        let ratio = if max_scroll == 0 {
            0.0
        } else {
            layout.first as f32 / max_scroll as f32
        };
        let thumb_y = track_y + (track_h - thumb_h) * ratio;
        p.rrect(layer, track_x, thumb_y, 3.0, thumb_h, 1.5, pal.muted);
    }
}

/// 滑轨：先画底轨，再按比例叠强调色进度。
pub fn paint_range<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, ratio: f32) {
    let pal = *p.palette();
    p.rect(layer, r.x, r.y, r.w, r.h, pal.border);
    let ratio = ratio.clamp(0.0, 1.0);
    if ratio > 0.0 {
        p.rect(layer, r.x, r.y, r.w * ratio, r.h, pal.accent);
    }
}

/// 键盘快捷键帽：快捷键一览里的 `Ctrl+S` 这类小键帽。
pub fn paint_kbd<P: Canvas + ?Sized>(p: &mut P, layer: usize, x: f32, y: f32, keys: &str) -> f32 {
    let pal = *p.palette();
    let w = p.measure(keys, 11.0, Weight::NORMAL, Family::Monospace) + 12.0;
    p.border_rect(layer, x, y, w, 20.0, 4.0, 1.0, pal.border, pal.control);
    let _ = p.text_center_y(
        layer,
        keys,
        x + 6.0,
        y + 10.0,
        11.0,
        Weight::NORMAL,
        pal.text,
        Family::Monospace,
        None,
    );
    w
}

/// 行内小标签，可用于按钮右侧的快捷键提示。
pub fn paint_chip<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    x: f32,
    y: f32,
    text: &str,
    primary: bool,
) -> f32 {
    let pal = *p.palette();
    let (size, weight) = (11.0, Weight::NORMAL);
    let w = p.measure(text, size, weight, Family::Monospace);
    let box_w = w + 12.0;
    let h = 19.0;
    let border = if primary {
        white().with_a(0.35)
    } else {
        pal.border
    };
    let fg = if primary { white() } else { pal.muted };
    let fill = if primary { pal.accent } else { pal.control };
    p.border_rect(layer, x, y, box_w, h, 4.0, 1.0, border, fill);
    let _ = p.text_center_y(
        layer,
        text,
        x + 6.0,
        y + h * 0.5,
        size,
        weight,
        fg,
        Family::Monospace,
        None,
    );
    box_w
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Palette;

    struct FakeCanvas {
        pal: Palette,
        drawn: Vec<(String, f32, f32)>,
    }

    impl FakeCanvas {
        fn new() -> Self {
            Self {
                pal: Palette::new(false),
                drawn: Vec::new(),
            }
        }
    }

    impl Canvas for FakeCanvas {
        fn palette(&self) -> &Palette {
            &self.pal
        }
        fn rect(&mut self, _: usize, _: f32, _: f32, _: f32, _: f32, _: Rgba) {}
        fn line(&mut self, _: usize, _: f32, _: f32, _: f32, _: f32, _: f32, _: Rgba) {}
        fn rrect(&mut self, _: usize, _: f32, _: f32, _: f32, _: f32, _: f32, _: Rgba) {}
        #[allow(clippy::too_many_arguments)]
        fn border_rect(
            &mut self,
            _: usize,
            _: f32,
            _: f32,
            _: f32,
            _: f32,
            _: f32,
            _: f32,
            _: Rgba,
            _: Rgba,
        ) {
        }
        #[allow(clippy::too_many_arguments)]
        fn text_at(
            &mut self,
            _: usize,
            text: &str,
            x: f32,
            y: f32,
            size: f32,
            _: Weight,
            _: Rgba,
            _: Family<'static>,
            _: Option<[f32; 4]>,
        ) -> f32 {
            self.drawn.push((text.to_owned(), x, y));
            text.chars().count() as f32 * size
        }
        fn measure(&mut self, text: &str, size: f32, _: Weight, _: Family<'static>) -> f32 {
            text.chars().count() as f32 * size
        }
    }

    #[test]
    fn text_aligns_and_measures_inside_box() {
        let mut c = FakeCanvas::new();
        let fg = c.pal.fg;
        let box_rect = Rect::new(10.0, 20.0, 100.0, 40.0);
        let center = Text::new("abcd", 10.0, Weight::NORMAL, fg)
            .align(TextAlign::Center)
            .valign(TextVAlign::Middle);
        let w = paint_text(&mut c, 0, box_rect, &center);
        assert_eq!(w, 40.0);
        assert_eq!(c.drawn[0].1, 40.0);

        let line_h = (10.0 * 1.38f32).max(12.0);
        let expect_y = 20.0 + 20.0 - line_h * 0.5;
        assert!((c.drawn[0].2 - expect_y).abs() < 0.001);

        c.drawn.clear();
        let right = Text::new("abcd", 10.0, Weight::NORMAL, fg).align(TextAlign::Right);
        paint_text(&mut c, 0, box_rect, &right);
        assert_eq!(c.drawn[0].1, 70.0);
        assert_eq!(c.drawn[0].2, 20.0);

        c.drawn.clear();
        let bottom = Text::new("ab", 10.0, Weight::NORMAL, fg).valign(TextVAlign::Bottom);
        paint_text(&mut c, 0, box_rect, &bottom);
        assert!((c.drawn[0].2 - (20.0 + 40.0 - line_h)).abs() < 0.001);
    }

    #[test]
    fn select_list_layout_flips_and_windows_options() {
        let viewport = Rect::new(0.0, 0.0, 400.0, 200.0);
        let anchor = Rect::new(20.0, 150.0, 120.0, 26.0);
        let above = select_list_layout(anchor, 3, 0, viewport);
        assert!(above.panel.y < anchor.y, "下方空间不足应向上展开");
        assert_eq!(above.rows.len(), 3);
        assert_eq!(above.first, 0);

        let anchor = Rect::new(20.0, 20.0, 120.0, 26.0);
        let viewport = Rect::new(0.0, 0.0, 400.0, 400.0);
        let many = select_list_layout(anchor, 20, 100, viewport);
        assert_eq!(many.visible_rows, SELECT_LIST_MAX_VISIBLE);
        assert_eq!(many.rows.len(), SELECT_LIST_MAX_VISIBLE);
        assert_eq!(many.first, 20 - SELECT_LIST_MAX_VISIBLE);
        assert!(many.panel.y >= anchor.y + anchor.h);
        assert!(many.panel.y + many.panel.h <= viewport.h);
    }
}
