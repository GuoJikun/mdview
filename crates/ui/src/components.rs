//! 可复用的基础界面元素：Div、Button、IconButton（SVG 图标）/ ToggleButton、Input、
//! Checkbox、Select、Range、ListRow / TreeRow、Scrollbar、Menu、Tooltip、Toast、Divider、Kbd 与 Chip。
//!
//! 元素命名尽量与 HTML 同名元素保持相同语义（Div / Button / Input / Select / Kbd 等），
//! 没有直接对应标签的 Chip 沿用通用叫法。这里只负责“一个元素长什么样”，不包含业务
//! 状态；命中区域仍由调用方登记，保证交互逻辑不受绘制重构影响。

use glyphon::{Family, Weight};

use crate::{Canvas, Icon, Rect, Rgba, hexa, theme::Palette, white};

const TRANSPARENT: Rgba = Rgba::new(0.0, 0.0, 0.0, 0.0);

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
    Danger,
    Ghost,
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
    pub hovered: bool,
    pub disabled: bool,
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
            hovered: false,
            disabled: false,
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
            hovered: false,
            disabled: false,
        }
    }

    /// 危险操作按钮：主色改为危险色。
    pub fn danger(label: &'a str, radius: f32) -> Self {
        Self {
            kind: ButtonKind::Danger,
            ..Self::primary(label, radius)
        }
    }

    /// 无边框 / 无底色的文字按钮，悬停时才有淡底。
    pub fn ghost(label: &'a str, radius: f32) -> Self {
        Self {
            kind: ButtonKind::Ghost,
            weight: Weight::NORMAL,
            ..Self::secondary(label, radius)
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

    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

pub fn paint_button<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, btn: Button<'_>) {
    let pal = *p.palette();
    let fg = match btn.kind {
        ButtonKind::Primary | ButtonKind::Danger => {
            let base = if btn.kind == ButtonKind::Primary {
                pal.accent
            } else {
                pal.danger
            };
            if btn.disabled {
                p.rrect(layer, r.x, r.y, r.w, r.h, btn.radius, pal.border);
                pal.faint
            } else {
                if btn.focused {
                    p.border_rect(layer, r.x, r.y, r.w, r.h, btn.radius, 2.0, white(), base);
                } else {
                    p.rrect(layer, r.x, r.y, r.w, r.h, btn.radius, base);
                }
                if btn.hovered {
                    p.border_rect(
                        layer,
                        r.x,
                        r.y,
                        r.w,
                        r.h,
                        btn.radius,
                        1.0,
                        white().with_a(0.35),
                        base,
                    );
                }
                white()
            }
        }
        ButtonKind::Secondary => {
            let border = if btn.disabled {
                pal.hairline
            } else if btn.focused {
                pal.accent
            } else if btn.hovered {
                pal.border
            } else {
                btn.border.unwrap_or(pal.hairline)
            };
            let fill = if btn.hovered && !btn.disabled {
                pal.hover
            } else {
                pal.control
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
                fill,
            );
            if btn.disabled { pal.faint } else { pal.text }
        }
        ButtonKind::Ghost => {
            if btn.focused {
                p.border_rect(
                    layer,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    btn.radius,
                    2.0,
                    if btn.disabled {
                        pal.hairline
                    } else {
                        pal.accent
                    },
                    if btn.hovered && !btn.disabled {
                        pal.hover
                    } else {
                        TRANSPARENT
                    },
                );
            } else if btn.hovered && !btn.disabled {
                p.rrect(layer, r.x, r.y, r.w, r.h, btn.radius, pal.hover);
            }
            if btn.disabled { pal.faint } else { pal.text }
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
        let size = (r.w.min(r.h) * 0.72).clamp(8.0, 20.0);
        p.icon(
            layer,
            r.x + (r.w - size) * 0.5,
            r.y + (r.h - size) * 0.5,
            size,
            size,
            Icon::Check,
            white(),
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
    let arrow_size = 12.0;
    p.icon(
        layer,
        arrow_r.x + (arrow_r.w - arrow_size) * 0.5,
        arrow_r.y + (arrow_r.h - arrow_size) * 0.5,
        arrow_size,
        arrow_size,
        if select.open {
            Icon::ChevronUp
        } else {
            Icon::ChevronDown
        },
        arrow_color,
        None,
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
            let size = 12.0;
            p.icon(
                layer,
                check_r.x + (check_r.w - size) * 0.5,
                check_r.y + (check_r.h - size) * 0.5,
                size,
                size,
                Icon::Check,
                pal.accent,
                None,
            );
        }
    }
    // 选项超过可视行数时在右侧画一个细滚动条指示当前窗口位置。
    if options.len() > layout.visible_rows && layout.visible_rows > 0 {
        let track_h = (layout.panel.h - SELECT_LIST_PAD * 2.0).max(1.0);
        let track_x = layout.panel.x + layout.panel.w - 6.0;
        let track_y = layout.panel.y + SELECT_LIST_PAD;
        let track = Rect::new(track_x, track_y, 3.0, track_h);
        let thumb = scrollbar_thumb(
            track,
            options.len() as f32,
            layout.visible_rows as f32,
            layout.first as f32,
            16.0,
        );
        let sb = Scrollbar::new(track, thumb)
            .show_track(true)
            .track_color(pal.hairline)
            .thumb_color(pal.muted)
            .radius(1.5);
        paint_scrollbar(p, layer, &sb);
    }
}

// ---- 滑轨（Range） ---------------------------------------------------------

/// 滑轨控件状态与外观配置。`ratio` 在 0..=1 之间，表示当前值占量程的比例。
#[derive(Clone, Copy)]
pub struct Range {
    pub ratio: f32,
    pub focused: bool,
    pub hovered: bool,
    pub disabled: bool,
    pub track_height: f32,
    pub thumb_radius: f32,
}

impl Range {
    pub fn new(ratio: f32) -> Self {
        Self {
            ratio: ratio.clamp(0.0, 1.0),
            focused: false,
            hovered: false,
            disabled: false,
            track_height: 4.0,
            thumb_radius: 6.0,
        }
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn track_height(mut self, track_height: f32) -> Self {
        self.track_height = track_height.max(1.0);
        self
    }

    pub fn thumb_radius(mut self, thumb_radius: f32) -> Self {
        self.thumb_radius = thumb_radius.max(1.0);
        self
    }
}

/// 由控件矩形得到居中的轨道矩形。
pub fn range_track_rect(r: Rect, track_height: f32) -> Rect {
    let h = track_height.max(1.0);
    Rect::new(r.x, r.y + (r.h - h) * 0.5, r.w, h)
}

/// 由控件矩形与比例得到滑块矩形（圆心沿轨道从 `thumb_radius` 到 `w - thumb_radius` 移动）。
pub fn range_thumb_rect(r: Rect, ratio: f32, thumb_radius: f32) -> Rect {
    let radius = thumb_radius.max(1.0);
    let ratio = ratio.clamp(0.0, 1.0);
    let room = (r.w - radius * 2.0).max(0.0);
    let cx = r.x + radius + room * ratio;
    let cy = r.y + r.h * 0.5;
    Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0)
}

/// 把指针横坐标换算成 0..=1 的比例，与 `range_thumb_rect` 使用同一套边距。
pub fn range_ratio_at(r: Rect, x: f32, thumb_radius: f32) -> f32 {
    let radius = thumb_radius.max(0.0);
    let room = (r.w - radius * 2.0).max(1.0);
    ((x - (r.x + radius)) / room).clamp(0.0, 1.0)
}

/// 绘制完整滑轨：底轨、已选进度与圆形滑块，支持聚焦 / 悬停 / 禁用。
pub fn paint_range<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, range: &Range) {
    let pal = *p.palette();
    let ratio = range.ratio.clamp(0.0, 1.0);
    let track = range_track_rect(r, range.track_height);
    let track_radius = track.h * 0.5;
    let track_color = if range.disabled {
        pal.hairline
    } else {
        pal.border
    };
    p.rrect(
        layer,
        track.x,
        track.y,
        track.w,
        track.h,
        track_radius,
        track_color,
    );
    let thumb_radius = range.thumb_radius.max(1.0);
    let room = (track.w - thumb_radius * 2.0).max(0.0);
    let thumb_cx = track.x + thumb_radius + room * ratio;
    let fill_w = thumb_cx - track.x;
    if fill_w > 0.0 {
        p.rrect(
            layer,
            track.x,
            track.y,
            fill_w,
            track.h,
            track_radius,
            if range.disabled {
                pal.faint
            } else {
                pal.accent
            },
        );
    }
    let thumb = range_thumb_rect(r, ratio, thumb_radius);
    let (fill, border, border_width) = if range.disabled {
        (pal.control, pal.border, 1.0)
    } else if range.focused {
        (pal.accent, pal.accent, 2.0)
    } else if range.hovered {
        (pal.accent, pal.accent, 1.5)
    } else {
        (pal.control, pal.accent, 1.5)
    };
    p.border_rect(
        layer,
        thumb.x,
        thumb.y,
        thumb.w,
        thumb.h,
        thumb.w * 0.5,
        border_width,
        border,
        fill,
    );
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

// ---- 图标按钮 / 开关按钮 ---------------------------------------------------

/// SVG 图标按钮：无边框操作按钮、带边框工具按钮共用，支持激活、聚焦、悬停与禁用。
#[derive(Clone, Copy)]
pub struct IconButton {
    pub icon: Icon,
    /// 图标边长；默认按按钮短边 72% 自适应（约 11–19px）。
    pub icon_size: Option<f32>,
    pub radius: f32,
    pub active: bool,
    pub focused: bool,
    pub hovered: bool,
    pub disabled: bool,
    pub bordered: bool,
    pub fill: Option<Rgba>,
    pub active_fill: Option<Rgba>,
    pub color: Option<Rgba>,
    pub active_color: Option<Rgba>,
    pub border: Option<Rgba>,
    pub active_border: Option<Rgba>,
}

impl IconButton {
    pub fn new(icon: Icon) -> Self {
        Self {
            icon,
            icon_size: None,
            radius: 4.0,
            active: false,
            focused: false,
            hovered: false,
            disabled: false,
            bordered: false,
            fill: None,
            active_fill: None,
            color: None,
            active_color: None,
            border: None,
            active_border: None,
        }
    }

    pub fn icon_size(mut self, icon_size: f32) -> Self {
        self.icon_size = Some(icon_size);
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn bordered(mut self, bordered: bool) -> Self {
        self.bordered = bordered;
        self
    }

    pub fn fill(mut self, fill: Rgba) -> Self {
        self.fill = Some(fill);
        self
    }

    pub fn active_fill(mut self, active_fill: Rgba) -> Self {
        self.active_fill = Some(active_fill);
        self
    }

    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }

    pub fn active_color(mut self, active_color: Rgba) -> Self {
        self.active_color = Some(active_color);
        self
    }

    pub fn border(mut self, border: Rgba) -> Self {
        self.border = Some(border);
        self
    }

    pub fn active_border(mut self, active_border: Rgba) -> Self {
        self.active_border = Some(active_border);
        self
    }
}

pub fn paint_icon_button<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, btn: &IconButton) {
    let pal = *p.palette();
    let fill = if btn.disabled {
        if btn.bordered {
            pal.control
        } else {
            TRANSPARENT
        }
    } else if btn.active {
        btn.active_fill.unwrap_or(if btn.bordered {
            pal.accent_soft
        } else {
            pal.accent
        })
    } else if btn.hovered {
        pal.hover
    } else {
        btn.fill.unwrap_or(if btn.bordered {
            pal.control
        } else {
            TRANSPARENT
        })
    };
    let border_color = if btn.disabled {
        pal.hairline
    } else if btn.focused {
        pal.accent
    } else if btn.active {
        btn.active_border.unwrap_or(if btn.bordered {
            pal.accent
        } else {
            TRANSPARENT
        })
    } else if btn.hovered {
        pal.border
    } else {
        btn.border.unwrap_or(pal.hairline)
    };
    if btn.bordered {
        p.border_rect(
            layer,
            r.x,
            r.y,
            r.w,
            r.h,
            btn.radius,
            if btn.focused { 2.0 } else { 1.0 },
            border_color,
            fill,
        );
    } else {
        if fill.a > 0.0 {
            p.rrect(layer, r.x, r.y, r.w, r.h, btn.radius, fill);
        }
        if btn.focused {
            p.border_rect(
                layer,
                r.x,
                r.y,
                r.w,
                r.h,
                btn.radius,
                2.0,
                pal.accent,
                TRANSPARENT,
            );
        }
    }
    let fg = if btn.disabled {
        pal.faint
    } else if btn.active {
        btn.active_color
            .unwrap_or(if btn.bordered { pal.accent } else { white() })
    } else {
        btn.color.unwrap_or(pal.text2)
    };
    let default_size = (r.w.min(r.h) * 0.72).clamp(10.0, 20.0);
    let size = btn.icon_size.unwrap_or(default_size).max(1.0);
    let ir = Rect::new(
        r.x + (r.w - size) * 0.5,
        r.y + (r.h - size) * 0.5,
        size,
        size,
    );
    p.icon(
        layer,
        ir.x,
        ir.y,
        ir.w,
        ir.h,
        btn.icon,
        fg,
        Some([r.x, r.y, r.w, r.h]),
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToggleKind {
    /// 选中时实心强调色、未选中时透明（查找栏内联开关）。
    Solid,
    /// 未选中描边 + 控件底色，选中时强调色边框 + 淡强调底色（侧栏工具开关）。
    Outlined,
}

/// 文字开关按钮：带 checked 语义的短标签按钮（如查找栏 `Aa / ab / .* / AB`）。
#[derive(Clone, Copy)]
pub struct ToggleButton<'a> {
    pub label: &'a str,
    pub checked: bool,
    pub focused: bool,
    pub hovered: bool,
    pub disabled: bool,
    pub kind: ToggleKind,
    pub radius: f32,
    pub font_size: f32,
    pub weight: Weight,
    pub family: Family<'static>,
}

impl<'a> ToggleButton<'a> {
    pub fn new(label: &'a str, checked: bool) -> Self {
        Self {
            label,
            checked,
            focused: false,
            hovered: false,
            disabled: false,
            kind: ToggleKind::Solid,
            radius: 4.0,
            font_size: 11.0,
            weight: Weight::NORMAL,
            family: Family::SansSerif,
        }
    }

    pub fn outlined(mut self) -> Self {
        self.kind = ToggleKind::Outlined;
        self
    }

    pub fn solid(mut self) -> Self {
        self.kind = ToggleKind::Solid;
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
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

    pub fn font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        self
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    pub fn family(mut self, family: Family<'static>) -> Self {
        self.family = family;
        self
    }
}

pub fn paint_toggle_button<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    r: Rect,
    btn: &ToggleButton<'_>,
) {
    let pal = *p.palette();
    let (fill, border, border_width, fg) = match btn.kind {
        ToggleKind::Solid => {
            let fill = if btn.disabled {
                TRANSPARENT
            } else if btn.checked {
                pal.accent
            } else if btn.hovered {
                pal.hover
            } else {
                TRANSPARENT
            };
            let border = if btn.disabled {
                pal.hairline
            } else if btn.focused || btn.checked {
                pal.accent
            } else if btn.hovered {
                pal.border
            } else {
                pal.hairline
            };
            let fg = if btn.disabled {
                pal.faint
            } else if btn.checked {
                white()
            } else {
                pal.text2
            };
            (fill, border, if btn.focused { 2.0 } else { 1.0 }, fg)
        }
        ToggleKind::Outlined => {
            let fill = if btn.disabled {
                pal.control
            } else if btn.checked {
                pal.accent_soft
            } else if btn.hovered {
                pal.hover
            } else {
                pal.control
            };
            let border = if btn.disabled {
                pal.hairline
            } else if btn.focused || btn.checked {
                pal.accent
            } else if btn.hovered {
                pal.border
            } else {
                pal.hairline
            };
            let fg = if btn.disabled {
                pal.faint
            } else if btn.checked {
                pal.accent
            } else {
                pal.text2
            };
            (fill, border, if btn.focused { 2.0 } else { 1.0 }, fg)
        }
    };
    let bordered = btn.kind == ToggleKind::Outlined;
    if bordered || btn.focused {
        p.border_rect(
            layer,
            r.x,
            r.y,
            r.w,
            r.h,
            btn.radius,
            border_width,
            border,
            fill,
        );
    } else if fill.a > 0.0 {
        p.rrect(layer, r.x, r.y, r.w, r.h, btn.radius, fill);
    }
    let tw = p.measure(btn.label, btn.font_size, btn.weight, btn.family);
    let x = r.x + (r.w - tw) * 0.5;
    let _ = p.text_center_y(
        layer,
        btn.label,
        x,
        r.y + r.h * 0.5,
        btn.font_size,
        btn.weight,
        fg,
        btn.family,
        Some([r.x, r.y, r.w, r.h]),
    );
}

// ---- 列表行 / 树行 ---------------------------------------------------------

pub const LIST_ROW_RADIUS: f32 = 4.0;

/// 列表行：选中 / 悬停底色 + 可选展开箭头 + 缩进 + 裁剪文本。
#[derive(Clone, Copy)]
pub struct ListRow<'a> {
    pub label: &'a str,
    pub selected: bool,
    pub hovered: bool,
    pub disabled: bool,
    pub indent: f32,
    pub leading_slot: f32,
    pub disclosure: Option<bool>,
    pub pad_left: f32,
    pub pad_right: f32,
    pub font_size: f32,
    pub weight: Weight,
    pub color: Option<Rgba>,
    pub family: Family<'static>,
}

impl<'a> ListRow<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            selected: false,
            hovered: false,
            disabled: false,
            indent: 0.0,
            leading_slot: 0.0,
            disclosure: None,
            pad_left: 8.0,
            pad_right: 8.0,
            font_size: 13.0,
            weight: Weight::NORMAL,
            color: None,
            family: Family::SansSerif,
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn indent(mut self, indent: f32) -> Self {
        self.indent = indent;
        self
    }

    pub fn leading_slot(mut self, leading_slot: f32) -> Self {
        self.leading_slot = leading_slot;
        self
    }

    pub fn disclosure(mut self, expanded: Option<bool>) -> Self {
        self.disclosure = expanded;
        self
    }

    pub fn pad_left(mut self, pad_left: f32) -> Self {
        self.pad_left = pad_left;
        self
    }

    pub fn pad_right(mut self, pad_right: f32) -> Self {
        self.pad_right = pad_right;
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

    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }

    pub fn family(mut self, family: Family<'static>) -> Self {
        self.family = family;
        self
    }
}

/// 只绘制列表行的选中 / 悬停底色，供需要自定义多段文本的行复用。
pub fn paint_list_row_bg<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    r: Rect,
    selected: bool,
    hovered: bool,
) {
    let pal = *p.palette();
    if selected {
        p.rrect(
            layer,
            r.x,
            r.y,
            r.w,
            r.h,
            LIST_ROW_RADIUS,
            pal.outline_active_bg,
        );
    } else if hovered {
        p.rrect(layer, r.x, r.y, r.w, r.h, LIST_ROW_RADIUS, pal.hover);
    }
}

/// 计算列表行文本区域（已扣除缩进、箭头槽与右侧留白）。
pub fn list_row_label_rect(r: Rect, row: &ListRow<'_>) -> Rect {
    let x = r.x + row.pad_left + row.indent + row.leading_slot;
    let right = (r.x + r.w - row.pad_right).max(x + 1.0);
    Rect::new(x, r.y, (right - x).max(1.0), r.h)
}

/// 绘制列表行并返回文本区域。
pub fn paint_list_row<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    r: Rect,
    row: &ListRow<'_>,
) -> Rect {
    let pal = *p.palette();
    paint_list_row_bg(p, layer, r, row.selected, row.hovered && !row.disabled);
    let clip = Some([r.x, r.y, r.w, r.h]);
    if let Some(expanded) = row.disclosure {
        let dx = r.x + row.pad_left + row.indent;
        let size = 12.0;
        p.icon(
            layer,
            dx,
            r.y + (r.h - size) * 0.5,
            size,
            size,
            if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            pal.faint,
            clip,
        );
    }
    let label_rect = list_row_label_rect(r, row);
    let color = if row.disabled {
        pal.faint
    } else if row.selected {
        pal.outline_active_fg
    } else {
        row.color.unwrap_or(pal.muted)
    };
    let label_clip = Some([label_rect.x, label_rect.y, label_rect.w, label_rect.h]);
    let _ = p.text_center_y(
        layer,
        row.label,
        label_rect.x,
        label_rect.y + label_rect.h * 0.5,
        row.font_size,
        row.weight,
        color,
        row.family,
        label_clip,
    );
    label_rect
}

/// 树行：在列表行基础上按深度缩进，并为目录保留展开箭头槽。
#[derive(Clone, Copy)]
pub struct TreeRow<'a> {
    pub label: &'a str,
    pub depth: usize,
    pub expanded: Option<bool>,
    pub selected: bool,
    pub hovered: bool,
    pub dir: bool,
    pub pad_right: f32,
    pub color: Option<Rgba>,
}

impl<'a> TreeRow<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            depth: 0,
            expanded: None,
            selected: false,
            hovered: false,
            dir: false,
            pad_right: 8.0,
            color: None,
        }
    }

    pub fn depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    pub fn expanded(mut self, expanded: Option<bool>) -> Self {
        self.expanded = expanded;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn dir(mut self, dir: bool) -> Self {
        self.dir = dir;
        self
    }

    pub fn pad_right(mut self, pad_right: f32) -> Self {
        self.pad_right = pad_right;
        self
    }

    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }
}

pub fn tree_row_indent(depth: usize) -> f32 {
    depth.min(6) as f32 * 12.0
}

/// 绘制树行并返回文本区域。
pub fn paint_tree_row<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    r: Rect,
    row: &TreeRow<'_>,
) -> Rect {
    let pal = *p.palette();
    let color = row
        .color
        .unwrap_or(if row.dir { pal.text2 } else { pal.muted });
    let list = ListRow::new(row.label)
        .selected(row.selected)
        .hovered(row.hovered)
        .pad_left(4.0)
        .pad_right(row.pad_right)
        .indent(tree_row_indent(row.depth))
        .leading_slot(13.0)
        .disclosure(row.expanded)
        .font_size(13.0)
        .weight(if row.dir {
            Weight::MEDIUM
        } else {
            Weight::NORMAL
        })
        .color(color);
    paint_list_row(p, layer, r, &list)
}

// ---- 滚动条 ----------------------------------------------------------------

/// 滚动条：轨道可选，滑块颜色随悬停 / 拖动变化。
#[derive(Clone, Copy)]
pub struct Scrollbar {
    pub track: Rect,
    pub thumb: Rect,
    pub hovered: bool,
    pub dragging: bool,
    pub show_track: bool,
    pub track_color: Option<Rgba>,
    pub thumb_color: Option<Rgba>,
    pub hover_color: Option<Rgba>,
    pub radius: Option<f32>,
}

impl Scrollbar {
    pub fn new(track: Rect, thumb: Rect) -> Self {
        Self {
            track,
            thumb,
            hovered: false,
            dragging: false,
            show_track: false,
            track_color: None,
            thumb_color: None,
            hover_color: None,
            radius: None,
        }
    }

    pub fn hovered(mut self, hovered: bool) -> Self {
        self.hovered = hovered;
        self
    }

    pub fn dragging(mut self, dragging: bool) -> Self {
        self.dragging = dragging;
        self
    }

    pub fn show_track(mut self, show_track: bool) -> Self {
        self.show_track = show_track;
        self
    }

    pub fn track_color(mut self, track_color: Rgba) -> Self {
        self.track_color = Some(track_color);
        self
    }

    pub fn thumb_color(mut self, thumb_color: Rgba) -> Self {
        self.thumb_color = Some(thumb_color);
        self
    }

    pub fn hover_color(mut self, hover_color: Rgba) -> Self {
        self.hover_color = Some(hover_color);
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
        self
    }
}

/// 按内容长度 / 可视长度 / 滚动偏移计算滑块矩形。
pub fn scrollbar_thumb(track: Rect, content: f32, view: f32, offset: f32, min_thumb: f32) -> Rect {
    let content = content.max(view).max(1.0);
    let view = view.clamp(0.0, content);
    let max_offset = (content - view).max(0.0);
    let track_len = track.h.max(1.0);
    let min_thumb = min_thumb.max(1.0).min(track_len);
    let thumb_len = if max_offset <= 0.0 {
        track_len
    } else {
        (track_len * (view / content)).clamp(min_thumb, track_len)
    };
    let ratio = if max_offset <= 0.0 {
        0.0
    } else {
        (offset / max_offset).clamp(0.0, 1.0)
    };
    let y = track.y + ratio * (track_len - thumb_len);
    Rect::new(track.x, y, track.w, thumb_len)
}

pub fn paint_scrollbar<P: Canvas + ?Sized>(p: &mut P, layer: usize, sb: &Scrollbar) {
    let pal = *p.palette();
    if sb.show_track || sb.track_color.is_some() {
        let color = sb.track_color.unwrap_or(pal.hairline);
        let radius = sb.radius.unwrap_or(sb.track.w * 0.5);
        p.rrect(
            layer, sb.track.x, sb.track.y, sb.track.w, sb.track.h, radius, color,
        );
    }
    let active = sb.hovered || sb.dragging;
    let color = match (sb.thumb_color, active) {
        (Some(base), true) => sb.hover_color.unwrap_or(base),
        (Some(base), false) => base,
        (None, true) => pal.scroll_thumb_hover,
        (None, false) => pal.scroll_thumb,
    };
    let radius = sb.radius.unwrap_or(sb.thumb.w * 0.5);
    p.rrect(
        layer, sb.thumb.x, sb.thumb.y, sb.thumb.w, sb.thumb.h, radius, color,
    );
}

// ---- 菜单 / 右键菜单 -------------------------------------------------------

/// 菜单项描述；`separator` 为真时其余字段忽略。
#[derive(Clone, Copy)]
pub struct MenuEntry<'a> {
    pub label: &'a str,
    pub shortcut: &'a str,
    pub checked: bool,
    pub danger: bool,
    pub disabled: bool,
    pub has_submenu: bool,
    pub separator: bool,
}

impl<'a> MenuEntry<'a> {
    pub fn item(label: &'a str) -> Self {
        Self {
            label,
            shortcut: "",
            checked: false,
            danger: false,
            disabled: false,
            has_submenu: false,
            separator: false,
        }
    }

    pub fn separator() -> Self {
        Self {
            label: "",
            shortcut: "",
            checked: false,
            danger: false,
            disabled: false,
            has_submenu: false,
            separator: true,
        }
    }

    pub fn shortcut(mut self, shortcut: &'a str) -> Self {
        self.shortcut = shortcut;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    pub fn submenu(mut self) -> Self {
        self.has_submenu = true;
        self
    }
}

/// 菜单面板的尺寸 / 内边距 / 文字位置配置。
#[derive(Clone, Copy)]
pub struct MenuOptions {
    pub item_height: f32,
    pub separator_height: f32,
    pub padding: f32,
    pub radius: f32,
    pub label_x: f32,
    pub check_x: f32,
    pub shortcut_right: f32,
    pub submenu_right: f32,
    pub separator_left: f32,
    pub separator_right: f32,
    pub font_size: f32,
    pub shadow: Option<f32>,
    pub checked_color: Option<Rgba>,
}

impl Default for MenuOptions {
    fn default() -> Self {
        Self {
            item_height: 26.0,
            separator_height: 9.0,
            padding: 4.0,
            radius: 6.0,
            label_x: 30.0,
            check_x: 10.0,
            shortcut_right: 12.0,
            submenu_right: 22.0,
            separator_left: 22.0,
            separator_right: 8.0,
            font_size: 14.0,
            shadow: Some(6.0),
            checked_color: None,
        }
    }
}

impl MenuOptions {
    /// 顶部菜单栏下拉面板的默认样式。
    pub fn main_menu() -> Self {
        Self::default()
    }

    /// 文件树右键菜单：行更高、字号略小、无快捷键列。
    pub fn context_menu() -> Self {
        Self {
            item_height: 28.0,
            label_x: 14.0,
            font_size: 13.0,
            shadow: Some(5.0),
            ..Self::default()
        }
    }

    /// 查找栏里的小型勾选菜单。
    pub fn compact() -> Self {
        Self {
            label_x: 28.0,
            font_size: 12.0,
            shadow: None,
            ..Self::default()
        }
    }
}

pub struct MenuRow {
    pub entry: usize,
    pub rect: Rect,
    pub separator: bool,
}

pub struct MenuLayout {
    pub panel: Rect,
    pub rows: Vec<MenuRow>,
    pub options: MenuOptions,
}

impl MenuLayout {
    /// 在给定面板矩形内排布菜单项。
    pub fn new(panel: Rect, entries: &[MenuEntry<'_>], options: MenuOptions) -> Self {
        let mut y = panel.y + options.padding;
        let mut rows = Vec::with_capacity(entries.len());
        for (entry, item) in entries.iter().enumerate() {
            let h = if item.separator {
                options.separator_height
            } else {
                options.item_height
            };
            let rect = Rect::new(
                panel.x + options.padding,
                y,
                (panel.w - options.padding * 2.0).max(1.0),
                h,
            );
            rows.push(MenuRow {
                entry,
                rect,
                separator: item.separator,
            });
            y += h;
        }
        Self {
            panel,
            rows,
            options,
        }
    }

    pub fn row(&self, entry: usize) -> Option<Rect> {
        self.rows
            .iter()
            .find(|row| row.entry == entry && !row.separator)
            .map(|row| row.rect)
    }
}

/// 按菜单项计算面板总高度（含上下内边距）。
pub fn menu_height(entries: &[MenuEntry<'_>], options: &MenuOptions) -> f32 {
    options.padding * 2.0
        + entries
            .iter()
            .map(|e| {
                if e.separator {
                    options.separator_height
                } else {
                    options.item_height
                }
            })
            .sum::<f32>()
}

/// 从左上角 `(x, y)` 和宽度创建菜单布局，高度自动按条目计算。
pub fn menu_layout(
    x: f32,
    y: f32,
    width: f32,
    entries: &[MenuEntry<'_>],
    options: MenuOptions,
) -> MenuLayout {
    let panel = Rect::new(x, y, width, menu_height(entries, &options));
    MenuLayout::new(panel, entries, options)
}

/// 绘制菜单面板与条目。`highlighted` 为键盘焦点 / 悬停项，`active` 为已展开子菜单项。
pub fn paint_menu_panel<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    layout: &MenuLayout,
    entries: &[MenuEntry<'_>],
    highlighted: Option<usize>,
    active: Option<usize>,
) {
    let pal = *p.palette();
    let opts = layout.options;
    let panel = layout.panel;
    let mut div = Div::new(opts.radius, pal.tile_border, pal.control);
    if let Some(blur) = opts.shadow {
        div = div.soft_shadow(blur, hexa(0x000000, 0.14));
    }
    paint_div(p, layer, panel, &div);
    for row in &layout.rows {
        let Some(entry) = entries.get(row.entry) else {
            continue;
        };
        if row.separator || entry.separator {
            let sep_w = (panel.w - opts.separator_left - opts.separator_right).max(1.0);
            let sep_rect = Rect::new(panel.x + opts.separator_left, row.rect.y, sep_w, row.rect.h);
            paint_divider(p, layer, sep_rect, &Divider::horizontal());
            continue;
        }
        let is_active = active == Some(row.entry) && !entry.disabled;
        let is_highlighted = !is_active && highlighted == Some(row.entry) && !entry.disabled;
        if is_active {
            p.rrect(
                layer, row.rect.x, row.rect.y, row.rect.w, row.rect.h, 4.0, pal.accent,
            );
        } else if is_highlighted {
            p.rrect(
                layer,
                row.rect.x,
                row.rect.y,
                row.rect.w,
                row.rect.h,
                4.0,
                pal.accent_soft,
            );
        }
        let fg = if entry.disabled {
            pal.faint
        } else if is_active {
            white()
        } else if is_highlighted {
            pal.accent
        } else if entry.danger {
            pal.danger
        } else {
            pal.text
        };
        let cy = row.rect.y + row.rect.h * 0.5;
        if entry.checked {
            let check_color = if entry.disabled {
                pal.faint
            } else if is_active {
                white()
            } else if is_highlighted {
                pal.accent
            } else {
                opts.checked_color.unwrap_or(pal.text2)
            };
            let size = 12.0;
            p.icon(
                layer,
                panel.x + opts.check_x - 1.0,
                cy - size * 0.5,
                size,
                size,
                Icon::Check,
                check_color,
                None,
            );
        }
        let label_clip = Some([panel.x, row.rect.y, panel.w, row.rect.h]);
        let _ = p.text_center_y(
            layer,
            entry.label,
            panel.x + opts.label_x,
            cy,
            opts.font_size,
            Weight::NORMAL,
            fg,
            Family::SansSerif,
            label_clip,
        );
        if entry.has_submenu {
            let size = 14.0;
            p.icon(
                layer,
                panel.x + panel.w - opts.submenu_right - 2.0,
                cy - size * 0.5,
                size,
                size,
                Icon::ChevronRight,
                if is_active { white() } else { pal.text3 },
                None,
            );
        } else if !entry.shortcut.is_empty() {
            let aw = p.measure(entry.shortcut, 12.0, Weight::NORMAL, Family::SansSerif);
            let color = if is_active {
                white().with_a(0.85)
            } else {
                pal.text3
            };
            let _ = p.text_center_y(
                layer,
                entry.shortcut,
                panel.x + panel.w - opts.shortcut_right - aw,
                cy,
                12.0,
                Weight::NORMAL,
                color,
                Family::SansSerif,
                None,
            );
        }
    }
}

// ---- Tooltip / Toast -------------------------------------------------------

/// 悬停提示：跟随锚点矩形出现在下方，放不下时翻到上方，并限制在窗口内。
#[derive(Clone, Copy)]
pub struct Tooltip<'a> {
    pub text: &'a str,
    pub font_size: f32,
    pub weight: Weight,
    pub family: Family<'static>,
    pub padding_x: f32,
    pub height: f32,
    pub gap: f32,
    pub margin: f32,
}

impl<'a> Tooltip<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            font_size: 11.5,
            weight: Weight::NORMAL,
            family: Family::SansSerif,
            padding_x: 8.0,
            height: 24.0,
            gap: 6.0,
            margin: 4.0,
        }
    }

    pub fn font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        self
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    pub fn family(mut self, family: Family<'static>) -> Self {
        self.family = family;
        self
    }

    pub fn padding_x(mut self, padding_x: f32) -> Self {
        self.padding_x = padding_x;
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    pub fn margin(mut self, margin: f32) -> Self {
        self.margin = margin;
        self
    }
}

/// 在 `bounds` 内计算提示面板矩形：优先在锚点下方，空间不足翻到上方，水平方向夹在边界内。
pub fn tooltip_rect(
    anchor: Rect,
    width: f32,
    height: f32,
    bounds: Rect,
    gap: f32,
    margin: f32,
) -> Rect {
    let w = width.min((bounds.w - margin * 2.0).max(1.0));
    let h = height.min((bounds.h - margin * 2.0).max(1.0));
    let below = anchor.y + anchor.h + gap;
    let above = anchor.y - h - gap;
    let y = if below + h <= bounds.y + bounds.h - margin {
        below
    } else {
        above.max(bounds.y + margin)
    };
    let x = anchor
        .x
        .min(bounds.x + bounds.w - w - margin)
        .max(bounds.x + margin);
    Rect::new(x, y, w, h)
}

/// 绘制悬停提示并返回实际面板矩形。
pub fn paint_tooltip<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    anchor: Rect,
    bounds: Rect,
    tip: &Tooltip<'_>,
) -> Rect {
    let pal = *p.palette();
    let tw = p.measure(tip.text, tip.font_size, tip.weight, tip.family);
    let panel = tooltip_rect(
        anchor,
        tw + tip.padding_x * 2.0,
        tip.height,
        bounds,
        tip.gap,
        tip.margin,
    );
    let div = Div::new(5.0, pal.tile_border, pal.toast_bg).shadow(
        -2.0,
        4.0,
        4.0,
        0.0,
        8.0,
        hexa(0x000000, 0.10),
    );
    paint_div(p, layer, panel, &div);
    let _ = p.text_center_y(
        layer,
        tip.text,
        panel.x + tip.padding_x,
        panel.y + panel.h * 0.5,
        tip.font_size,
        tip.weight,
        pal.toast_fg,
        tip.family,
        Some([panel.x, panel.y, panel.w, panel.h]),
    );
    panel
}

/// 底部居中提示条：按文本测量宽度并限制在窗口内。
#[derive(Clone, Copy)]
pub struct Toast<'a> {
    pub message: &'a str,
    pub font_size: f32,
    pub weight: Weight,
    pub family: Family<'static>,
    pub height: f32,
    pub padding_x: f32,
    pub min_width: f32,
    pub radius: f32,
    pub bottom_margin: f32,
    pub min_top: f32,
    pub side_margin: f32,
}

impl<'a> Toast<'a> {
    pub fn new(message: &'a str) -> Self {
        Self {
            message,
            font_size: 13.0,
            weight: Weight::NORMAL,
            family: Family::SansSerif,
            height: 30.0,
            padding_x: 14.0,
            min_width: 80.0,
            radius: 6.0,
            bottom_margin: 64.0,
            min_top: 0.0,
            side_margin: 16.0,
        }
    }

    pub fn font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        self
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    pub fn family(mut self, family: Family<'static>) -> Self {
        self.family = family;
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn padding_x(mut self, padding_x: f32) -> Self {
        self.padding_x = padding_x;
        self
    }

    pub fn min_width(mut self, min_width: f32) -> Self {
        self.min_width = min_width;
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn bottom_margin(mut self, bottom_margin: f32) -> Self {
        self.bottom_margin = bottom_margin;
        self
    }

    pub fn min_top(mut self, min_top: f32) -> Self {
        self.min_top = min_top;
        self
    }

    pub fn side_margin(mut self, side_margin: f32) -> Self {
        self.side_margin = side_margin;
        self
    }
}

/// 在 `bounds` 内计算底部居中提示条矩形。
pub fn toast_rect<P: Canvas + ?Sized>(p: &mut P, bounds: Rect, toast: &Toast<'_>) -> Rect {
    let tw = p.measure(toast.message, toast.font_size, toast.weight, toast.family);
    let max_w = (bounds.w - toast.side_margin * 2.0).max(1.0);
    let w = (tw + toast.padding_x * 2.0).max(toast.min_width).min(max_w);
    let x = bounds.x + (bounds.w - w) * 0.5;
    let y =
        (bounds.y + bounds.h - toast.bottom_margin - toast.height).max(bounds.y + toast.min_top);
    Rect::new(x, y, w, toast.height)
}

/// 绘制提示条并返回实际面板矩形。
pub fn paint_toast<P: Canvas + ?Sized>(
    p: &mut P,
    layer: usize,
    bounds: Rect,
    toast: &Toast<'_>,
) -> Rect {
    let pal = *p.palette();
    let panel = toast_rect(p, bounds, toast);
    let div = Div::new(toast.radius, pal.toast_bg, pal.toast_bg).border_width(0.0);
    paint_div(p, layer, panel, &div);
    let _ = p.text_center_y(
        layer,
        toast.message,
        panel.x + toast.padding_x,
        panel.y + panel.h * 0.5,
        toast.font_size,
        toast.weight,
        pal.toast_fg,
        toast.family,
        Some([panel.x, panel.y, panel.w, panel.h]),
    );
    panel
}

// ---- 分隔线 ----------------------------------------------------------------

/// 一像素细分隔线：水平或垂直，在给定矩形内居中。
#[derive(Clone, Copy)]
pub struct Divider {
    pub horizontal: bool,
    pub thickness: f32,
    pub color: Option<Rgba>,
}

impl Divider {
    pub fn horizontal() -> Self {
        Self {
            horizontal: true,
            thickness: 1.0,
            color: None,
        }
    }

    pub fn vertical() -> Self {
        Self {
            horizontal: false,
            thickness: 1.0,
            color: None,
        }
    }

    pub fn thickness(mut self, thickness: f32) -> Self {
        self.thickness = thickness.max(0.5);
        self
    }

    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }
}

pub fn paint_divider<P: Canvas + ?Sized>(p: &mut P, layer: usize, r: Rect, divider: &Divider) {
    let pal = *p.palette();
    let color = divider.color.unwrap_or(pal.hairline);
    let thickness = divider.thickness.max(0.5);
    if divider.horizontal {
        let y = r.y + (r.h - thickness) * 0.5;
        p.rect(layer, r.x, y, r.w, thickness, color);
    } else {
        let x = r.x + (r.w - thickness) * 0.5;
        p.rect(layer, x, r.y, thickness, r.h, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Palette;

    struct FakeCanvas {
        pal: Palette,
        drawn: Vec<(String, f32, f32)>,
        icons: Vec<(Icon, f32, f32, f32, f32, Rgba)>,
    }

    impl FakeCanvas {
        fn new() -> Self {
            Self {
                pal: Palette::new(false),
                drawn: Vec::new(),
                icons: Vec::new(),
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
        #[allow(clippy::too_many_arguments)]
        fn icon(
            &mut self,
            _: usize,
            x: f32,
            y: f32,
            w: f32,
            h: f32,
            icon: Icon,
            color: Rgba,
            _: Option<[f32; 4]>,
        ) {
            self.icons.push((icon, x, y, w, h, color));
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
    fn range_geometry_maps_between_x_and_ratio() {
        let r = Rect::new(10.0, 20.0, 112.0, 26.0);
        assert!((range_ratio_at(r, 10.0, 6.0) - 0.0).abs() < 0.001);
        assert!((range_ratio_at(r, 122.0, 6.0) - 1.0).abs() < 0.001);
        assert!((range_ratio_at(r, 66.0, 6.0) - 0.5).abs() < 0.001);
        assert_eq!(
            range_thumb_rect(r, 0.0, 6.0),
            Rect::new(10.0, 27.0, 12.0, 12.0)
        );
        assert_eq!(
            range_thumb_rect(r, 1.0, 6.0),
            Rect::new(110.0, 27.0, 12.0, 12.0)
        );
        let track = range_track_rect(r, 4.0);
        assert_eq!(track, Rect::new(10.0, 31.0, 112.0, 4.0));
    }

    #[test]
    fn scrollbar_thumb_tracks_content_and_clamps_min_size() {
        let track = Rect::new(100.0, 10.0, 8.0, 200.0);
        let top = scrollbar_thumb(track, 400.0, 200.0, 0.0, 32.0);
        assert_eq!(top, Rect::new(100.0, 10.0, 8.0, 100.0));
        let bottom = scrollbar_thumb(track, 400.0, 200.0, 200.0, 32.0);
        assert_eq!(bottom, Rect::new(100.0, 110.0, 8.0, 100.0));
        let tiny = scrollbar_thumb(track, 1000.0, 10.0, 0.0, 32.0);
        assert_eq!(tiny.h, 32.0);
        let fits = scrollbar_thumb(track, 100.0, 200.0, 0.0, 32.0);
        assert_eq!(fits.h, 200.0);
    }

    #[test]
    fn menu_layout_places_items_and_separators() {
        let entries = [
            MenuEntry::item("保存").shortcut("Ctrl+S"),
            MenuEntry::separator(),
            MenuEntry::item("删除").danger(),
        ];
        let opts = MenuOptions::main_menu();
        let layout = menu_layout(10.0, 20.0, 200.0, &entries, opts);
        assert_eq!(layout.panel.h, 4.0 * 2.0 + 26.0 * 2.0 + 9.0);
        assert_eq!(layout.rows.len(), 3);
        assert_eq!(layout.rows[0].rect, Rect::new(14.0, 24.0, 192.0, 26.0));
        assert!(layout.rows[1].separator);
        assert_eq!(layout.rows[2].rect, Rect::new(14.0, 59.0, 192.0, 26.0));
        assert_eq!(layout.row(2), Some(Rect::new(14.0, 59.0, 192.0, 26.0)));
    }

    #[test]
    fn list_and_tree_rows_reserve_leading_slot_and_right_padding() {
        let r = Rect::new(4.0, 0.0, 232.0, 25.0);
        let row = ListRow::new("name")
            .pad_left(4.0)
            .indent(12.0)
            .leading_slot(13.0)
            .pad_right(50.0);
        let label = list_row_label_rect(r, &row);
        assert_eq!(label, Rect::new(33.0, 0.0, 153.0, 25.0));
        assert_eq!(tree_row_indent(2), 24.0);
        assert_eq!(tree_row_indent(20), 72.0);
    }

    #[test]
    fn icon_button_centers_svg_icon_and_toggle_draws_label() {
        let mut c = FakeCanvas::new();
        let pal = c.pal;
        let r = Rect::new(10.0, 20.0, 24.0, 24.0);
        let btn = IconButton::new(Icon::Close).icon_size(12.0).color(pal.icon);
        paint_icon_button(&mut c, 0, r, &btn);
        let icon = c.icons.last().unwrap();
        assert_eq!(icon.0, Icon::Close);
        assert_eq!((icon.1, icon.2, icon.3, icon.4), (16.0, 26.0, 12.0, 12.0));
        c.drawn.clear();
        let toggle = ToggleButton::new("Aa", true).outlined().font_size(11.0);
        paint_toggle_button(&mut c, 0, r, &toggle);
        assert_eq!(c.drawn.last().unwrap().0, "Aa");
    }

    #[test]
    fn tooltip_places_below_or_flips_above_and_stays_in_bounds() {
        let bounds = Rect::new(0.0, 0.0, 400.0, 300.0);
        let anchor = Rect::new(36.0, 40.0, 20.0, 20.0);
        let below = tooltip_rect(anchor, 80.0, 24.0, bounds, 6.0, 4.0);
        assert_eq!(below, Rect::new(36.0, 66.0, 80.0, 24.0));
        let near_bottom = Rect::new(36.0, 280.0, 20.0, 20.0);
        let flipped = tooltip_rect(near_bottom, 80.0, 24.0, bounds, 6.0, 4.0);
        assert_eq!(flipped.y, 250.0);
        let near_right = Rect::new(380.0, 40.0, 20.0, 20.0);
        let clamped = tooltip_rect(near_right, 80.0, 24.0, bounds, 6.0, 4.0);
        assert_eq!(clamped.x + clamped.w, 396.0);
    }

    #[test]
    fn toast_measures_centers_and_clamps_width() {
        let mut c = FakeCanvas::new();
        let bounds = Rect::new(0.0, 0.0, 400.0, 300.0);
        let toast = Toast::new("abc").min_top(30.0);
        let rect = paint_toast(&mut c, 0, bounds, &toast);
        // FakeCanvas 每字 13px：3 字 39 + 左右 28 = 67，抬到最小宽度 80
        assert_eq!(rect, Rect::new(160.0, 206.0, 80.0, 30.0));
        assert_eq!(c.drawn.last().unwrap().0, "abc");

        let long_text = "x".repeat(100);
        let long = Toast::new(&long_text);
        let clamped = toast_rect(&mut c, bounds, &long);
        assert_eq!(clamped.w, 368.0);
        assert_eq!(clamped.x, 16.0);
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
