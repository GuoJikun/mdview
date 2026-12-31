use glyphon::{Family, Weight};

use crate::Icon;
use crate::theme::{Palette, Rgba};

/// 通用组件的绘制画布。
///
/// 桌面端的 `Painter` 负责把调用写入场景并用 cosmic-text 排版；组件层只依赖这个
/// 接口，因此可以独立成 crate、也能在测试里用假画布验证几何。
pub trait Canvas {
    fn palette(&self) -> &Palette;

    fn rect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, color: Rgba);

    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, layer: usize, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgba);

    #[allow(clippy::too_many_arguments)]
    fn rrect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgba);

    #[allow(clippy::too_many_arguments)]
    fn border_rect(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        border_width: f32,
        border: Rgba,
        fill: Rgba,
    );

    /// 单行 UI 文本；返回逻辑宽度。`y` 是文本行顶部。
    #[allow(clippy::too_many_arguments)]
    fn text_at(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        family: Family<'static>,
        clip: Option<[f32; 4]>,
    ) -> f32;

    fn measure(&mut self, text: &str, size: f32, weight: Weight, family: Family<'static>) -> f32;

    /// 在 `[x, y, w, h]` 内绘制一个 SVG 图标，`color` 同时作为着色与透明度。
    #[allow(clippy::too_many_arguments)]
    fn icon(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        icon: Icon,
        color: Rgba,
        clip: Option<[f32; 4]>,
    );

    fn line_h(size: f32) -> f32
    where
        Self: Sized,
    {
        (size * 1.38).max(size + 2.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        self.text_at(
            layer,
            text,
            x,
            y,
            size,
            weight,
            color,
            Family::SansSerif,
            clip,
        )
    }

    /// 以 `cy` 为文本行垂直中线绘制单行文本。
    #[allow(clippy::too_many_arguments)]
    fn text_center_y(
        &mut self,
        layer: usize,
        text: &str,
        x: f32,
        cy: f32,
        size: f32,
        weight: Weight,
        color: Rgba,
        family: Family<'static>,
        clip: Option<[f32; 4]>,
    ) -> f32 {
        let top = cy - ((size * 1.38).max(size + 2.0)) * 0.5;
        self.text_at(layer, text, x, top, size, weight, color, family, clip)
    }
}
