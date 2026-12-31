//! mdview 的明暗主题色板。

#[derive(Clone, Copy, Debug)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }
    pub fn with_a(self, a: f32) -> Self {
        Self { a, ..self }
    }
    pub fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

fn srgb_to_linear(c: u8) -> f32 {
    let v = c as f32 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// sRGB 颜色（用于 wgpu 的线性着色空间）
pub fn hex(h: u32) -> Rgba {
    Rgba::new(
        srgb_to_linear(((h >> 16) & 0xFF) as u8),
        srgb_to_linear(((h >> 8) & 0xFF) as u8),
        srgb_to_linear((h & 0xFF) as u8),
        1.0,
    )
}

pub fn hexa(h: u32, a: f32) -> Rgba {
    hex(h).with_a(a)
}

pub fn white() -> Rgba {
    hex(0xffffff)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Rgba,
    pub fg: Rgba,
    pub muted: Rgba,
    pub faint: Rgba,
    pub border: Rgba,
    pub code_bg: Rgba,
    pub quote_border: Rgba,
    pub link: Rgba,
    pub rule: Rgba,
    pub sel: Rgba,
    pub bar_bg: Rgba,
    pub toast_bg: Rgba,
    pub toast_fg: Rgba,
    pub outline_bg: Rgba,
    pub outline_active_bg: Rgba,
    pub outline_active_fg: Rgba,
    pub outline_border: Rgba,
    pub chrome: Rgba,
    pub hairline: Rgba,
    pub control: Rgba,
    pub text: Rgba,
    pub text2: Rgba,
    pub text3: Rgba,
    pub icon: Rgba,
    pub accent: Rgba,
    pub accent_soft: Rgba,
    pub hover: Rgba,
    pub tb_close_hover: Rgba,
    pub scroll_thumb: Rgba,
    pub scroll_thumb_hover: Rgba,
    pub danger: Rgba,
    pub tile_border: Rgba,
    pub find_hit: Rgba,
    pub find_current: Rgba,
    pub syn_comment: Rgba,
    pub syn_keyword: Rgba,
    pub syn_type: Rgba,
    pub syn_literal: Rgba,
    pub syn_string: Rgba,
    pub syn_number: Rgba,
    pub syn_function: Rgba,
    pub syn_variable: Rgba,
    pub syn_tag: Rgba,
    pub syn_attribute: Rgba,
    pub syn_macro: Rgba,
    pub syn_annotation: Rgba,
    pub syn_operator: Rgba,
    pub syn_inserted: Rgba,
    pub syn_inserted_bg: Rgba,
    pub syn_deleted: Rgba,
    pub syn_deleted_bg: Rgba,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Palette {
                bg: hex(0x0d1117),
                fg: hex(0xe6edf3),
                muted: hex(0x8b949e),
                faint: hex(0x6e7681),
                border: hex(0x30363d),
                code_bg: hex(0x161b22),
                quote_border: hex(0x3d444d),
                link: hex(0x58a6ff),
                rule: hex(0x484f58),
                sel: hexa(0x58a6ff, 0.25),
                bar_bg: hexa(0x0d1117, 0.94),
                toast_bg: hexa(0x30363d, 0.95),
                toast_fg: hex(0xe6edf3),
                outline_bg: hex(0x161b22),
                outline_active_bg: hexa(0x1f6feb, 0.20),
                outline_active_fg: hex(0x58a6ff),
                outline_border: hex(0x30363d),
                chrome: hex(0x2a2a2d),
                hairline: hex(0x3a3a3d),
                control: hex(0x3a3a3d),
                text: hex(0xf5f5f7),
                text2: hex(0xa1a1a6),
                text3: hex(0x7c7c82),
                icon: hex(0xd3d3d9),
                accent: hex(0x0a84ff),
                accent_soft: hexa(0x0a84ff, 0.20),
                hover: hex(0x30343a),
                tb_close_hover: hex(0xc42b1c),
                scroll_thumb: hexa(0xffffff, 0.30),
                scroll_thumb_hover: hexa(0xffffff, 0.58),
                danger: hex(0xff6961),
                tile_border: hexa(0xffffff, 0.07),
                find_hit: hexa(0xd29922, 0.38),
                find_current: hexa(0xffa657, 0.55),
                syn_comment: hex(0x8b949e),
                syn_keyword: hex(0xff7b72),
                syn_type: hex(0xffa657),
                syn_literal: hex(0x79c0ff),
                syn_string: hex(0xa5d6ff),
                syn_number: hex(0x79c0ff),
                syn_function: hex(0xd2a8ff),
                syn_variable: hex(0xffa657),
                syn_tag: hex(0x7ee787),
                syn_attribute: hex(0x79c0ff),
                syn_macro: hex(0xd2a8ff),
                syn_annotation: hex(0x79c0ff),
                syn_operator: hex(0xc9d1d9),
                syn_inserted: hex(0x3fb950),
                syn_inserted_bg: hex(0x12261e),
                syn_deleted: hex(0xf85149),
                syn_deleted_bg: hex(0x25171c),
            }
        } else {
            Palette {
                bg: hex(0xffffff),
                fg: hex(0x1f2328),
                muted: hex(0x57606a),
                faint: hex(0x8b949e),
                border: hex(0xeaecef),
                code_bg: hex(0xf6f8fa),
                quote_border: hex(0xdfe2e5),
                link: hex(0x0969da),
                rule: hex(0xd0d7de),
                sel: hexa(0x2563eb, 0.18),
                bar_bg: hexa(0xffffff, 0.94),
                toast_bg: hexa(0x1f2328, 0.90),
                toast_fg: hex(0xffffff),
                outline_bg: hex(0xf6f8fa),
                outline_active_bg: hex(0xddf4ff),
                outline_active_fg: hex(0x0969da),
                outline_border: hex(0xd0d7de),
                chrome: hex(0xf6f6f7),
                hairline: hex(0xe4e4e7),
                control: hex(0xffffff),
                text: hex(0x1d1d1f),
                text2: hex(0x6e6e73),
                text3: hex(0x98989d),
                icon: hex(0x48484c),
                accent: hex(0x0a7cff),
                accent_soft: hexa(0x0a7cff, 0.13),
                hover: hex(0xe9ebee),
                tb_close_hover: hex(0xc42b1c),
                scroll_thumb: hexa(0x000000, 0.30),
                scroll_thumb_hover: hexa(0x000000, 0.55),
                danger: hex(0xe5484d),
                tile_border: hexa(0x000000, 0.07),
                find_hit: hexa(0xffc400, 0.35),
                find_current: hexa(0xff8c00, 0.55),
                syn_comment: hex(0x6e7781),
                syn_keyword: hex(0xcf222e),
                syn_type: hex(0x953800),
                syn_literal: hex(0x0550ae),
                syn_string: hex(0x0a3069),
                syn_number: hex(0x0550ae),
                syn_function: hex(0x8250df),
                syn_variable: hex(0x953800),
                syn_tag: hex(0x116329),
                syn_attribute: hex(0x0550ae),
                syn_macro: hex(0x8250df),
                syn_annotation: hex(0x0550ae),
                syn_operator: hex(0x57606a),
                syn_inserted: hex(0x116329),
                syn_inserted_bg: hex(0xe6ffec),
                syn_deleted: hex(0xcf222e),
                syn_deleted_bg: hex(0xffebe9),
            }
        }
    }
}

/// 转成 cosmic-text/glyphon 的 8-bit sRGB 颜色
pub fn gc(c: Rgba) -> glyphon::Color {
    fn enc(linear: f32) -> u8 {
        let v = linear.clamp(0.0, 1.0);
        let s = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0 + 0.5) as u8
    }
    glyphon::Color::rgba(
        enc(c.r),
        enc(c.g),
        enc(c.b),
        (c.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    )
}

/// 从 cosmic-text/glyphon 的 8-bit sRGB 颜色还原成线性空间色值
pub fn from_gc(c: glyphon::Color) -> Rgba {
    let (r, g, b, a) = c.as_rgba_tuple();
    Rgba::new(
        srgb_to_linear(r),
        srgb_to_linear(g),
        srgb_to_linear(b),
        a as f32 / 255.0,
    )
}
