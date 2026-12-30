//! GPU 渲染层：圆角矩形实例 + glyphon 文本，分为 base / popup / modal 三层。

use bytemuck::{Pod, Zeroable};
use glyphon::{
    Attrs, Buffer, Cache, Color as GColor, FontSystem, Metrics, Resolution, Shaping, SwashCache,
    TextArea, TextAtlas, TextBounds, TextRenderer, Viewport,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use winit::window::Window;

pub const LAYER_BASE: usize = 0;
pub const LAYER_POPUP: usize = 1;
pub const LAYER_MODAL: usize = 2;
pub const LAYER_COUNT: usize = 3;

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
    pub buffer: Buffer,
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
}

pub struct Layer {
    pub shapes: Vec<ShapeInst>,
    pub texts: Vec<TextDraw>,
    pub images: Vec<ImageDraw>,
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            shapes: Vec::new(),
            texts: Vec::new(),
            images: Vec::new(),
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
            layers: [Layer::default(), Layer::default(), Layer::default()],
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
        });
    }
}

const SHADER: &str = r#"
struct Globals {
    resolution: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;

struct Inst {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) radius: f32,
    @location(3) rotation: f32,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) half: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) radius: f32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> VOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let local = (c - vec2<f32>(0.5, 0.5)) * inst.rect.zw;
    let cs = cos(inst.rotation);
    let sn = sin(inst.rotation);
    let rot = vec2<f32>(local.x * cs - local.y * sn, local.x * sn + local.y * cs);
    let center = inst.rect.xy + inst.rect.zw * 0.5;
    let pos = center + rot;
    let ndc = vec2<f32>(
        pos.x / globals.resolution.x * 2.0 - 1.0,
        1.0 - pos.y / globals.resolution.y * 2.0,
    );
    var o: VOut;
    o.pos = vec4<f32>(ndc, 0.0, 1.0);
    o.local = local;
    o.half = inst.rect.zw * 0.5;
    o.color = inst.color;
    o.radius = inst.radius;
    return o;
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    let q = abs(i.local) - (i.half - vec2<f32>(i.radius, i.radius));
    let d = length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - i.radius;
    let aa = fwidth(d) * 0.75 + 0.0001;
    let a = 1.0 - smoothstep(-aa, aa, d);
    return vec4<f32>(i.color.rgb, i.color.a * a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ImageInst {
    rect: [f32; 4],
    clip: [f32; 4],
}

const IMAGE_SHADER: &str = r#"
struct Globals {
    resolution: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Inst {
    @location(0) rect: vec4<f32>,
    @location(1) clip: vec4<f32>,
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) clip: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> VOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let p = inst.rect.xy + c * inst.rect.zw;
    let ndc = vec2<f32>(
        p.x / globals.resolution.x * 2.0 - 1.0,
        1.0 - p.y / globals.resolution.y * 2.0,
    );
    var o: VOut;
    o.pos = vec4<f32>(ndc, 0.0, 1.0);
    o.uv = c;
    o.clip = inst.clip;
    return o;
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    let c = i.clip;
    if (i.pos.x < c.x || i.pos.y < c.y || i.pos.x > c.x + c.z || i.pos.y > c.y + c.w) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    return textureSample(tex, samp, i.uv);
}
"#;

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    shape_pipeline: wgpu::RenderPipeline,
    globals_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    shape_bufs: [wgpu::Buffer; LAYER_COUNT],
    shape_caps: [u64; LAYER_COUNT],
    image_pipeline: wgpu::RenderPipeline,
    image_bgl: wgpu::BindGroupLayout,
    image_bufs: [wgpu::Buffer; LAYER_COUNT],
    image_caps: [u64; LAYER_COUNT],
    image_cache: HashMap<PathBuf, Option<wgpu::BindGroup>>,
    image_fps: HashMap<PathBuf, (u64, u128)>,
    sampler: wgpu::Sampler,
    pub font_system: FontSystem,
    pub swash_cache: SwashCache,
    viewport: Viewport,
    atlases: [TextAtlas; LAYER_COUNT],
    text_renderers: [TextRenderer; LAYER_COUNT],
    pub scale: f32,
    pub resolution: (u32, u32),
}

fn shape_buf_size(needed: u64) -> u64 {
    let min = 4096u64;
    ((needed.max(min) + 255) / 256) * 256
}

impl Gpu {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shape shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shape globals layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shape globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shape globals bg"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shape pipeline layout"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });

        let attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 32,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 36,
                shader_location: 3,
            },
        ];

        let shape_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shape pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ShapeInst>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let shape_bufs = std::array::from_fn(|i| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(match i {
                    0 => "shape instances base",
                    1 => "shape instances popup",
                    _ => "shape instances modal",
                }),
                size: 4096,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let shape_caps = [4096u64; LAYER_COUNT];

        // ---- 图片纹理管线 ----
        let image_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("image shader"),
            source: wgpu::ShaderSource::Wgsl(IMAGE_SHADER.into()),
        });
        let image_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let image_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("image pipeline layout"),
                bind_group_layouts: &[Some(&globals_layout), Some(&image_bgl)],
                immediate_size: 0,
            });
        let image_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 1,
            },
        ];
        let image_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image pipeline"),
            layout: Some(&image_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &image_shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ImageInst>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &image_attrs,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &image_shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let image_bufs = std::array::from_fn(|i| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(match i {
                    0 => "image instances base",
                    1 => "image instances popup",
                    _ => "image instances modal",
                }),
                size: 4096,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let image_caps = [4096u64; LAYER_COUNT];

        let font_system = FontSystem::new();
        let swash_cache = SwashCache::new();
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        let atlases = std::array::from_fn(|_| TextAtlas::new(&device, &queue, &cache, format));
        let mut atlases = atlases;
        let text_renderers = std::array::from_fn(|i| {
            TextRenderer::new(
                &mut atlases[i],
                &device,
                wgpu::MultisampleState::default(),
                None,
            )
        });

        Self {
            device,
            queue,
            format,
            shape_pipeline,
            globals_buf,
            globals_bg,
            shape_bufs,
            shape_caps,
            image_pipeline,
            image_bgl,
            image_bufs,
            image_caps,
            image_cache: HashMap::new(),
            image_fps: HashMap::new(),
            sampler,
            font_system,
            swash_cache,
            viewport,
            atlases,
            text_renderers,
            scale: 1.0,
            resolution: (0, 0),
        }
    }

    pub fn update_resolution(&mut self, physical_w: u32, physical_h: u32) {
        self.resolution = (physical_w.max(1), physical_h.max(1));
        let data: [f32; 4] = [physical_w.max(1) as f32, physical_h.max(1) as f32, 0.0, 0.0];
        self.queue
            .write_buffer(&self.globals_buf, 0, bytemuck::cast_slice(&data));
    }

    /// 准备一帧：上传矩形实例、glyphon 文本，记录并提交渲染命令。
    pub fn prepare(&mut self, scene: &Scene, clear_color: [f32; 4], load_existing: bool) {
        let phys_w = (scene.width * scene.scale).round().max(1.0) as u32;
        let phys_h = (scene.height * scene.scale).round().max(1.0) as u32;
        self.scale = scene.scale;
        self.update_resolution(phys_w, phys_h);
        self.viewport.update(
            &self.queue,
            Resolution {
                width: phys_w,
                height: phys_h,
            },
        );

        // 上传矩形实例
        for layer in 0..LAYER_COUNT {
            let bytes: &[u8] = bytemuck::cast_slice(&scene.layers[layer].shapes);
            if self.shape_caps[layer] < bytes.len() as u64 {
                let size = shape_buf_size(bytes.len() as u64);
                self.shape_bufs[layer] = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("shape instances"),
                    size,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.shape_caps[layer] = size;
            }
            if !bytes.is_empty() {
                self.queue.write_buffer(&self.shape_bufs[layer], 0, bytes);
            }
        }

        // 上传图片实例（逻辑坐标 → 物理像素），并解码 / 缓存纹理
        let s = scene.scale;
        for layer in 0..LAYER_COUNT {
            let insts: Vec<ImageInst> = scene.layers[layer]
                .images
                .iter()
                .map(|img| ImageInst {
                    rect: [
                        img.rect[0] * s,
                        img.rect[1] * s,
                        img.rect[2] * s,
                        img.rect[3] * s,
                    ],
                    clip: [
                        img.clip[0] * s,
                        img.clip[1] * s,
                        img.clip[2] * s,
                        img.clip[3] * s,
                    ],
                })
                .collect();
            let bytes: &[u8] = bytemuck::cast_slice(&insts);
            if self.image_caps[layer] < bytes.len() as u64 {
                let size = shape_buf_size(bytes.len() as u64);
                self.image_bufs[layer] = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("image instances"),
                    size,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.image_caps[layer] = size;
            }
            if !bytes.is_empty() {
                self.queue.write_buffer(&self.image_bufs[layer], 0, bytes);
            }
        }
        let paths: Vec<PathBuf> = scene
            .layers
            .iter()
            .flat_map(|l| l.images.iter().map(|i| i.path.clone()))
            .collect();
        for path in paths {
            let fp = image_file_fp(&path);
            if self.image_cache.contains_key(&path) && self.image_fps.get(&path) == Some(&fp) {
                continue;
            }
            self.image_fps.insert(path.clone(), fp);
            let entry = decode_image_bind_group(
                &self.device,
                &self.queue,
                &self.image_bgl,
                &self.sampler,
                &path,
            );
            self.image_cache.insert(path, entry);
        }

        // 准备文本
        for layer in 0..LAYER_COUNT {
            let texts = &scene.layers[layer].texts;
            let clip_full = [0.0f32, 0.0, phys_w as f32, phys_h as f32];
            let areas: Vec<TextArea<'_>> = texts
                .iter()
                .map(|t| {
                    let clip = t.clip.unwrap_or([0.0, 0.0, scene.width, scene.height]);
                    let left = (clip[0] * scene.scale).max(0.0) as i32;
                    let top = (clip[1] * scene.scale).max(0.0) as i32;
                    let right = ((clip[0] + clip[2]) * scene.scale).min(phys_w as f32) as i32;
                    let bottom = ((clip[1] + clip[3]) * scene.scale).min(phys_h as f32) as i32;
                    let bounds = TextBounds {
                        left,
                        top,
                        right: right.max(left),
                        bottom: bottom.max(top),
                    };
                    let _ = clip_full;
                    TextArea {
                        buffer: &t.buffer,
                        left: t.left * scene.scale,
                        top: t.top * scene.scale,
                        scale: scene.scale,
                        bounds,
                        default_color: t.color,
                        custom_glyphs: &[],
                    }
                })
                .collect();
            self.text_renderers[layer]
                .prepare(
                    &self.device,
                    &self.queue,
                    &mut self.font_system,
                    &mut self.atlases[layer],
                    &self.viewport,
                    areas,
                    &mut self.swash_cache,
                )
                .expect("glyphon prepare");
        }

        let _ = (clear_color, load_existing);
    }

    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, scene: &'a Scene) {
        for layer in 0..LAYER_COUNT {
            // 图片先画（正文底层），选区和文字再覆盖其上
            let images = &scene.layers[layer].images;
            if !images.is_empty() {
                pass.set_pipeline(&self.image_pipeline);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_vertex_buffer(0, self.image_bufs[layer].slice(..));
                for (i, img) in images.iter().enumerate() {
                    if let Some(Some(bg)) = self.image_cache.get(&img.path) {
                        pass.set_bind_group(1, bg, &[]);
                        pass.draw(0..6, i as u32..i as u32 + 1);
                    }
                }
            }
            let shapes = &scene.layers[layer].shapes;
            if !shapes.is_empty() {
                pass.set_pipeline(&self.shape_pipeline);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_vertex_buffer(0, self.shape_bufs[layer].slice(..));
                pass.draw(0..6, 0..shapes.len() as u32);
            }
            self.text_renderers[layer]
                .render(&self.atlases[layer], &self.viewport, pass)
                .expect("glyphon render");
        }
    }

    pub fn end_frame(&mut self) {
        for atlas in &mut self.atlases {
            atlas.trim();
        }
    }
}

pub struct WindowGpu {
    pub gpu: Gpu,
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    prepared: bool,
}

pub fn create_window_gpu(window: Arc<Window>) -> WindowGpu {
    let instance = wgpu::Instance::default();
    let surface = instance
        .create_surface(window.clone())
        .expect("create surface");
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        ..Default::default()
    }))
    .expect("request adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("mdview gpu device"),
        ..Default::default()
    }))
    .expect("request device");
    let size = window.inner_size();
    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .unwrap_or(caps.formats[0]);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    surface.configure(&device, &config);
    let gpu = Gpu::new(device, queue, format);
    WindowGpu {
        gpu,
        surface,
        config,
        prepared: false,
    }
}

impl WindowGpu {
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.gpu.device, &self.config);
        self.prepared = false;
    }

    /// `scene_dirty` 为 false 时复用上一帧已经上传好的实例/字形顶点（拖动窗口期间
    /// Windows 会触发重绘，但场景内容没有变化，不必重新排版和重传）。
    pub fn render(&mut self, scene: &Scene, scene_dirty: bool) -> Result<(), String> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {
                self.surface.configure(&self.gpu.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err("surface lost".into());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err("surface validation error".into());
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let phys_w = (scene.width * scene.scale).round().max(1.0) as u32;
        let phys_h = (scene.height * scene.scale).round().max(1.0) as u32;
        let resolution_changed = self.gpu.resolution != (phys_w, phys_h);
        let prepared_now = scene_dirty || !self.prepared || resolution_changed;
        if prepared_now {
            self.gpu.prepare(scene, scene.clear, false);
            self.prepared = true;
        }
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("mdview frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mdview pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: scene.clear[0] as f64,
                            g: scene.clear[1] as f64,
                            b: scene.clear[2] as f64,
                            a: scene.clear[3] as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.gpu.draw(&mut pass, scene);
        }
        self.gpu.queue.submit(Some(encoder.finish()));
        self.gpu.queue.present(frame);
        if prepared_now {
            self.gpu.end_frame();
        }
        Ok(())
    }
}

/// 图片文件的指纹（长度 + mtime 纳秒），文件改动后自动重新解码上传。
fn image_file_fp(path: &std::path::Path) -> (u64, u128) {
    let Ok(md) = std::fs::metadata(path) else {
        return (0, 0);
    };
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    (md.len(), mtime)
}

/// 解码本地图片并上传成 GPU 纹理；失败返回 None（缓存成 None 避免每帧重试）。
fn decode_image_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    path: &std::path::Path,
) -> Option<wgpu::BindGroup> {
    let decoded = image::open(path).ok()?.to_rgba8();
    let (w, h) = decoded.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mdview image texture"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    // write_texture 要求每行按 256 字节对齐，窄图需要手动补零
    let unpadded = (w * 4) as usize;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    let padded = ((unpadded + align - 1) / align) * align;
    let raw = decoded.as_raw();
    let data: Vec<u8> = if padded == unpadded {
        raw.clone()
    } else {
        let mut d = Vec::with_capacity(padded * h as usize);
        for row in raw.chunks(unpadded) {
            d.extend_from_slice(row);
            d.resize(d.len() + (padded - unpadded), 0);
        }
        d
    };
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(padded as u32),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mdview image bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    Some(bg)
}

pub fn create_headless_gpu() -> Gpu {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        ..Default::default()
    }))
    .expect("request adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("mdview headless device"),
        ..Default::default()
    }))
    .expect("request device");
    Gpu::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb)
}

/// 无头渲染为 RGBA8 像素（行优先，已去 padding）。
pub fn render_offscreen(gpu: &mut Gpu, scene: &Scene) -> Vec<u8> {
    let width = (scene.width * scene.scale).round().max(1.0) as u32;
    let height = (scene.height * scene.scale).round().max(1.0) as u32;
    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("headless target"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: gpu.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    gpu.prepare(scene, scene.clear, false);

    let unpadded = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = ((unpadded + align - 1) / align) * align;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("headless readback"),
        size: (padded * height) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("headless encoder"),
        });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("headless pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: scene.clear[0] as f64,
                        g: scene.clear[1] as f64,
                        b: scene.clear[2] as f64,
                        a: scene.clear[3] as f64,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        gpu.draw(&mut pass, scene);
    }
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        extent,
    );
    gpu.queue.submit(Some(encoder.finish()));
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    let _ = rx.recv();
    let data = slice.get_mapped_range().expect("mapped range");
    let mut out = Vec::with_capacity((unpadded * height) as usize);
    for row in 0..height as usize {
        let start = row * padded as usize;
        out.extend_from_slice(&data[start..start + unpadded as usize]);
    }
    drop(data);
    buffer.unmap();
    gpu.end_frame();
    out
}

pub fn save_png(path: &str, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    image::save_buffer(path, rgba, width, height, image::ColorType::Rgba8)
        .map_err(|e| e.to_string())
}

/// 创建 cosmic-text 空 Buffer 的便捷函数（供 doc 布局使用）。
pub fn new_buffer(font_system: &mut FontSystem, size: f32, line_height: f32) -> Buffer {
    Buffer::new(font_system, Metrics::new(size, line_height))
}

pub fn _unused_attrs() -> Attrs<'static> {
    Attrs::new().family(glyphon::Family::SansSerif)
}

pub fn _unused_shaping(_b: &mut Buffer, _fs: &mut FontSystem) {
    let _ = Shaping::Advanced;
}
