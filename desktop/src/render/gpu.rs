use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use glyphon::{
    Cache, FontSystem, Resolution, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport,
};

use super::image::*;
use super::scene::*;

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
    image_pending: HashMap<PathBuf, (u64, u128, Receiver<Option<DecodedImage>>)>,
    image_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    last_image_check: Option<Instant>,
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
            image_pending: HashMap::new(),
            image_wake: None,
            last_image_check: None,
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

    /// 注册图片后台解码完成后的唤醒回调（窗口端通过事件代理请求重绘）。
    pub fn set_image_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.image_wake = Some(wake);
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
        // 收取后台线程已解码完成的图片并创建 GPU 纹理（避免滚动时主线程解码卡顿）
        let pending_keys: Vec<PathBuf> = self.image_pending.keys().cloned().collect();
        for path in pending_keys {
            let result = match self
                .image_pending
                .get(&path)
                .map(|(_, _, rx)| rx.try_recv())
            {
                Some(Ok(res)) => Some(Ok(res)),
                Some(Err(TryRecvError::Disconnected)) => Some(Err(())),
                Some(Err(TryRecvError::Empty)) | None => None,
            };
            let Some(res) = result else {
                continue;
            };
            let Some((fp0, fp1, _)) = self.image_pending.remove(&path) else {
                continue;
            };
            self.image_fps.insert(path.clone(), (fp0, fp1));
            let entry = res.ok().flatten().map(|img| {
                create_image_bind_group(
                    &self.device,
                    &self.queue,
                    &self.image_bgl,
                    &self.sampler,
                    &img,
                )
            });
            self.image_cache.insert(path, entry);
        }

        let validate_images = self
            .last_image_check
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
        if validate_images {
            self.last_image_check = Some(Instant::now());
        }
        let mut seen_paths = std::collections::HashSet::new();
        for path in paths {
            if !seen_paths.insert(path.clone()) {
                continue;
            }
            if self.image_cache.contains_key(&path) {
                if !validate_images || self.image_fps.get(&path) == Some(&image_file_fp(&path)) {
                    continue;
                }
                self.image_cache.remove(&path);
                self.image_fps.remove(&path);
            }
            if self.image_pending.contains_key(&path) {
                continue;
            }
            let fp = image_file_fp(&path);
            if let Some(wake) = self.image_wake.clone() {
                let (tx, rx) = std::sync::mpsc::channel();
                self.image_pending.insert(path.clone(), (fp.0, fp.1, rx));
                let decode_path = path.clone();
                std::thread::spawn(move || {
                    let img = decode_image_file(&decode_path);
                    let _ = tx.send(img);
                    wake();
                });
            } else {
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
                        buffer: t.buffer.as_ref(),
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
