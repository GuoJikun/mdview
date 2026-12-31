use std::path::PathBuf;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glyphon::{Buffer, Color as GColor};
pub const LAYER_BASE: usize = 0;
/// 正文文字装饰（下划线 / 删除线）：盖在正文文字之上、弹层之下。
pub const LAYER_DECOR: usize = 1;
pub const LAYER_POPUP: usize = 2;
pub const LAYER_MODAL: usize = 3;
/// 压过模态弹窗的顶层浮层（例如设置弹窗内展开的下拉选项列表）。
pub const LAYER_TOP: usize = 4;
pub const LAYER_COUNT: usize = 5;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ShapeInst {
    /// 物理像素矩形 [x, y, w, h]
    pub rect: [f32; 4],
    /// 线性 RGBA
    pub color: [f32; 4],
    pub radius: f32,
    /// 绕矩形中心旋转的弧度（用于画斜线 / 线条图标）
    pub rotation: f32,
}

impl ShapeInst {
    pub fn new(rect: [f32; 4], color: [f32; 4], radius: f32) -> Self {
        Self {
            rect,
            color,
            radius,
            rotation: 0.0,
        }
    }
}

pub struct TextDraw {
    pub buffer: Arc<Buffer>,
    /// 逻辑坐标（点）
    pub left: f32,
    pub top: f32,
    /// 逻辑坐标裁剪区 [x, y, w, h]，None 表示整个窗口
    pub clip: Option<[f32; 4]>,
    pub color: GColor,
}

#[derive(Clone, Debug)]
pub struct ImageDraw {
    pub path: PathBuf,
    /// 逻辑坐标 [x, y, w, h]
    pub rect: [f32; 4],
    /// 逻辑坐标裁剪区 [x, y, w, h]
    pub clip: [f32; 4],
    /// 是否检测磁盘文件变化。数学公式等内部内容寻址缓存文件可设为 false，
    /// 避免滚动时每 500ms 对大量公式 PNG 做元数据校验。
    pub watch: bool,
}

/// 矢量图标绘制命令：图标、着色（线性 RGBA）与可选的逻辑裁剪区。
#[derive(Clone, Debug)]
pub struct IconDraw {
    pub icon: ui::Icon,
    /// 逻辑坐标 [x, y, w, h]（通常为正方形）
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub clip: Option<[f32; 4]>,
}

pub struct Layer {
    pub shapes: Vec<ShapeInst>,
    pub texts: Vec<TextDraw>,
    pub images: Vec<ImageDraw>,
    pub icons: Vec<IconDraw>,
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            shapes: Vec::new(),
            texts: Vec::new(),
            images: Vec::new(),
            icons: Vec::new(),
        }
    }
}

pub struct Scene {
    pub layers: [Layer; LAYER_COUNT],
    /// 逻辑尺寸（点）
    pub width: f32,
    pub height: f32,
    /// 缩放因子（物理像素 / 逻辑点）
    pub scale: f32,
    /// 清屏色（线性 RGBA）
    pub clear: [f32; 4],
}

impl Scene {
    pub fn new(width: f32, height: f32, scale: f32, clear: [f32; 4]) -> Self {
        Self {
            layers: std::array::from_fn(|_| Layer::default()),
            width,
            height,
            scale,
            clear,
        }
    }

    pub fn rect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        self.rounded_rect(layer, x, y, w, h, 0.0, color);
    }

    pub fn rounded_rect(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: [f32; 4],
    ) {
        if w <= 0.0 || h <= 0.0 || color[3] <= 0.0 {
            return;
        }
        let s = self.scale;
        self.layers[layer].shapes.push(ShapeInst::new(
            [x * s, y * s, w * s, h * s],
            color,
            radius * s,
        ));
    }

    pub fn border_rect(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        border: f32,
        border_color: [f32; 4],
        fill: [f32; 4],
    ) {
        self.rounded_rect(layer, x, y, w, h, radius, border_color);
        self.rounded_rect(
            layer,
            x + border,
            y + border,
            w - 2.0 * border,
            h - 2.0 * border,
            (radius - border).max(0.0),
            fill,
        );
    }

    /// 画一条圆头线段（逻辑坐标）；内部转成旋转的细长圆角矩形。
    pub fn line(
        &mut self,
        layer: usize,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        color: [f32; 4],
    ) {
        if width <= 0.0 || color[3] <= 0.0 {
            return;
        }
        let s = self.scale;
        let ax = x1 * s;
        let ay = y1 * s;
        let bx = x2 * s;
        let by = y2 * s;
        let dx = bx - ax;
        let dy = by - ay;
        let len = (dx * dx + dy * dy).sqrt();
        let w = width * s;
        if len <= 0.0 {
            return;
        }
        let cx = (ax + bx) * 0.5;
        let cy = (ay + by) * 0.5;
        let angle = dy.atan2(dx);
        self.layers[layer].shapes.push(ShapeInst {
            rect: [cx - len * 0.5, cy - w * 0.5, len, w],
            color,
            radius: w * 0.5,
            rotation: angle,
        });
    }

    pub fn text(&mut self, layer: usize, draw: TextDraw) {
        self.layers[layer].texts.push(draw);
    }

    /// 绘制一张图片（逻辑坐标；裁剪区由片元着色器裁掉）。
    pub fn image(
        &mut self,
        layer: usize,
        path: PathBuf,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        clip: [f32; 4],
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.layers[layer].images.push(ImageDraw {
            path,
            rect: [x, y, w, h],
            clip,
            watch: true,
        });
    }

    /// 绘制内容不可变的静态图片（例如内容寻址的公式 PNG），跳过磁盘变化探测。
    pub fn image_static(
        &mut self,
        layer: usize,
        path: PathBuf,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        clip: [f32; 4],
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.layers[layer].images.push(ImageDraw {
            path,
            rect: [x, y, w, h],
            clip,
            watch: false,
        });
    }

    /// 绘制一个矢量图标（逻辑坐标）；光栅化与图集上传由渲染器负责。
    #[allow(clippy::too_many_arguments)]
    pub fn icon(
        &mut self,
        layer: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        icon: ui::Icon,
        color: [f32; 4],
        clip: Option<[f32; 4]>,
    ) {
        if w <= 0.0 || h <= 0.0 || color[3] <= 0.0 {
            return;
        }
        self.layers[layer].icons.push(IconDraw {
            icon,
            rect: [x, y, w, h],
            color,
            clip,
        });
    }
}
