use bytemuck::{Pod, Zeroable};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use glyphon::{
    Cache, FontSystem, Resolution, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport,
};

use super::icon::*;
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
    /// 图集内 UV 矩形：[u0, v0, u1, v1]
    uv: [f32; 4],
    clip: [f32; 4],
}

/// 图集页边长（像素）。小图（公式、图标等）复用同一张大纹理，绘制时按页合批。
const IMAGE_ATLAS_PAGE: u32 = 2048;
/// 图集内每张图片四周保留的透明边距，避免线性采样串色。
const IMAGE_ATLAS_PAD: u32 = 1;
/// 每帧最多上传的新图片数，避免一次跳转出现大量新公式时单帧卡顿。
const MAX_IMAGE_UPLOADS_PER_FRAME: usize = 6;
/// 后台解码并发上限：避免快速滚动到大量新公式时瞬间拉起几十上百个线程抢占 CPU。
const MAX_IMAGE_DECODE_THREADS: usize = 2;

#[derive(Clone, Copy, Debug)]
struct ImageSlot {
    page: usize,
    uv: [f32; 4],
}

/// 图标栅格缓存键：同一图标按像素尺寸与颜色拆分。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct IconKey {
    icon: ui::Icon,
    size: u32,
    color: [u32; 4],
}

impl IconKey {
    fn new(icon: ui::Icon, size: u32, color: [f32; 4]) -> Self {
        Self {
            icon,
            size,
            color: color.map(f32::to_bits),
        }
    }
}

struct ImageShelf {
    y: u32,
    height: u32,
    x: u32,
}

struct ImagePage {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    shelves: Vec<ImageShelf>,
    cursor_y: u32,
    /// 是否参与通用图集打包；超大或超宽图片使用独占纹理页。
    packable: bool,
}

impl ImagePage {
    fn alloc(&mut self, w: u32, h: u32) -> Option<[u32; 4]> {
        let pad = IMAGE_ATLAS_PAD;
        let aw = w.saturating_add(pad * 2);
        let ah = h.saturating_add(pad * 2);
        if aw > self.width {
            return None;
        }
        for shelf in &mut self.shelves {
            if shelf.height >= ah && shelf.x.saturating_add(aw) <= self.width {
                let x = shelf.x;
                shelf.x = shelf.x.saturating_add(aw);
                return Some([x + pad, shelf.y + pad, w, h]);
            }
        }
        if self.cursor_y.saturating_add(ah) <= self.height {
            let y = self.cursor_y;
            self.cursor_y = self.cursor_y.saturating_add(ah);
            self.shelves.push(ImageShelf {
                y,
                height: ah,
                x: aw,
            });
            return Some([pad, y + pad, w, h]);
        }
        None
    }
}

fn create_image_page(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    packable: bool,
) -> ImagePage {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mdview image atlas page"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mdview image atlas bind group"),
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
    ImagePage {
        width: width.max(1),
        height: height.max(1),
        texture,
        bind_group,
        shelves: Vec::new(),
        cursor_y: 0,
        packable,
    }
}

fn write_image_region(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    x: u32,
    y: u32,
    img: &DecodedImage,
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &img.data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(img.row_stride),
            rows_per_image: Some(img.height),
        },
        wgpu::Extent3d {
            width: img.width,
            height: img.height,
            depth_or_array_layers: 1,
        },
    );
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
    @location(1) uv: vec4<f32>,
    @location(2) clip: vec4<f32>,
}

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
    o.uv = inst.uv.xy + c * (inst.uv.zw - inst.uv.xy);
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
    /// 每层图片按图集页分组的绘制区间：(页索引, 起始实例, 实例数)
    image_draws: [Vec<(usize, u32, u32)>; LAYER_COUNT],
    icon_bufs: [wgpu::Buffer; LAYER_COUNT],
    icon_caps: [u64; LAYER_COUNT],
    icon_draws: [Vec<(usize, u32, u32)>; LAYER_COUNT],
    icon_cache: HashMap<IconKey, ImageSlot>,
    image_pages: Vec<ImagePage>,
    image_cache: HashMap<PathBuf, Option<ImageSlot>>,
    image_fps: HashMap<PathBuf, (u64, u128)>,
    image_pending: HashMap<PathBuf, (u64, u128, Receiver<Option<DecodedImage>>)>,
    /// 等待后台线程解码的图片队列（限制并发线程数）
    image_decode_queue: VecDeque<(PathBuf, u64, u128)>,
    image_decoding: usize,
    /// 后台已解码完成、等待分帧上传到图集的图片
    image_ready: VecDeque<(PathBuf, u64, u128, DecodedImage)>,
    image_queued: HashSet<PathBuf>,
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
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 2,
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
        let icon_bufs = std::array::from_fn(|i| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(match i {
                    0 => "icon instances base",
                    1 => "icon instances popup",
                    _ => "icon instances modal",
                }),
                size: 4096,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let icon_caps = [4096u64; LAYER_COUNT];

        let font_system = crate::platform::new_font_system();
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
            image_draws: std::array::from_fn(|_| Vec::new()),
            icon_bufs,
            icon_caps,
            icon_draws: std::array::from_fn(|_| Vec::new()),
            icon_cache: HashMap::new(),
            image_pages: Vec::new(),
            image_cache: HashMap::new(),
            image_fps: HashMap::new(),
            image_pending: HashMap::new(),
            image_decode_queue: VecDeque::new(),
            image_decoding: 0,
            image_ready: VecDeque::new(),
            image_queued: HashSet::new(),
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

    /// 把已解码图片写入图集页（小图共页，超大图独占纹理页）。
    fn insert_decoded_image(&mut self, img: &DecodedImage) -> ImageSlot {
        let pad = IMAGE_ATLAS_PAD;
        let fits_atlas = img.width.saturating_add(pad * 2) <= IMAGE_ATLAS_PAGE
            && img.height.saturating_add(pad * 2) <= IMAGE_ATLAS_PAGE;
        if fits_atlas {
            let mut found = None;
            for (i, page) in self.image_pages.iter_mut().enumerate() {
                if !page.packable {
                    continue;
                }
                if let Some(rect) = page.alloc(img.width, img.height) {
                    found = Some((i, rect));
                    break;
                }
            }
            let (page_idx, rect) = match found {
                Some(v) => v,
                None => {
                    let mut page = create_image_page(
                        &self.device,
                        &self.image_bgl,
                        &self.sampler,
                        IMAGE_ATLAS_PAGE,
                        IMAGE_ATLAS_PAGE,
                        true,
                    );
                    let rect = page
                        .alloc(img.width, img.height)
                        .expect("图片应能放入空白图集页");
                    self.image_pages.push(page);
                    (self.image_pages.len() - 1, rect)
                }
            };
            write_image_region(
                &self.queue,
                &self.image_pages[page_idx].texture,
                rect[0],
                rect[1],
                img,
            );
            let page = &self.image_pages[page_idx];
            let uv = [
                rect[0] as f32 / page.width as f32,
                rect[1] as f32 / page.height as f32,
                (rect[0] + rect[2]) as f32 / page.width as f32,
                (rect[1] + rect[3]) as f32 / page.height as f32,
            ];
            ImageSlot { page: page_idx, uv }
        } else {
            let page = create_image_page(
                &self.device,
                &self.image_bgl,
                &self.sampler,
                img.width,
                img.height,
                false,
            );
            write_image_region(&self.queue, &page.texture, 0, 0, img);
            self.image_pages.push(page);
            ImageSlot {
                page: self.image_pages.len() - 1,
                uv: [0.0, 0.0, 1.0, 1.0],
            }
        }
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

        // 图片：收集本帧需要显示的路径（去重）；watch 标记是否需要探测文件变化
        let s = scene.scale;
        let mut needed_paths: Vec<(&std::path::Path, bool)> = Vec::new();
        let mut seen_needed: HashSet<&std::path::Path> = HashSet::new();
        for layer in 0..LAYER_COUNT {
            for img in &scene.layers[layer].images {
                if seen_needed.insert(img.path.as_path()) {
                    needed_paths.push((img.path.as_path(), img.watch));
                }
            }
        }
        // 收取后台线程已解码完成的图片，进入待上传队列（避免滚动时主线程解码卡顿）
        let pending_keys: Vec<PathBuf> = self.image_pending.keys().cloned().collect();
        for path in pending_keys {
            let result = match self
                .image_pending
                .get(&path)
                .map(|(_, _, rx)| rx.try_recv())
            {
                Some(Ok(res)) => Some(res),
                Some(Err(TryRecvError::Disconnected)) => Some(None),
                Some(Err(TryRecvError::Empty)) | None => None,
            };
            let Some(img) = result else {
                continue;
            };
            let Some((fp0, fp1, _)) = self.image_pending.remove(&path) else {
                continue;
            };
            self.image_decoding = self.image_decoding.saturating_sub(1);
            match img {
                Some(img) => {
                    self.image_queued.insert(path.clone());
                    self.image_ready.push_back((path, fp0, fp1, img));
                }
                None => {
                    self.image_queued.remove(&path);
                    self.image_fps.insert(path.clone(), (fp0, fp1));
                    self.image_cache.insert(path, None);
                }
            }
        }
        // 分帧上传到图集：有后台解码路径时每帧限量，无窗口的同步路径一次性上传
        let mut upload_budget = if self.image_wake.is_some() {
            MAX_IMAGE_UPLOADS_PER_FRAME
        } else {
            usize::MAX
        };
        while upload_budget > 0 {
            let Some((path, fp0, fp1, img)) = self.image_ready.pop_front() else {
                break;
            };
            self.image_queued.remove(&path);
            let slot = self.insert_decoded_image(&img);
            self.image_fps.insert(path.clone(), (fp0, fp1));
            self.image_cache.insert(path, Some(slot));
            upload_budget -= 1;
        }
        let uploads_pending = !self.image_ready.is_empty();

        let validate_images = self
            .last_image_check
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
        if validate_images {
            self.last_image_check = Some(Instant::now());
        }
        for &(path, watch) in &needed_paths {
            if self.image_cache.contains_key(path) {
                if !watch
                    || !validate_images
                    || self.image_fps.get(path) == Some(&image_file_fp(path))
                {
                    continue;
                }
                self.image_cache.remove(path);
                self.image_fps.remove(path);
            }
            if self.image_queued.contains(path) || self.image_pending.contains_key(path) {
                continue;
            }
            let fp = image_file_fp(path);
            if self.image_wake.is_some() {
                self.image_queued.insert(path.to_path_buf());
                self.image_decode_queue
                    .push_back((path.to_path_buf(), fp.0, fp.1));
            } else {
                self.image_fps.insert(path.to_path_buf(), fp);
                let entry = decode_image_file(path).map(|img| self.insert_decoded_image(&img));
                self.image_cache.insert(path.to_path_buf(), entry);
            }
        }
        // 拉起后台解码：并发线程数有上限，剩余任务排队等待
        while self.image_decoding < MAX_IMAGE_DECODE_THREADS
            && let Some((path, fp0, fp1)) = self.image_decode_queue.pop_front()
        {
            if self.image_cache.contains_key(&path) {
                self.image_queued.remove(&path);
                continue;
            }
            let (tx, rx) = std::sync::mpsc::channel();
            self.image_pending.insert(path.clone(), (fp0, fp1, rx));
            self.image_decoding += 1;
            let wake = self.image_wake.clone();
            std::thread::spawn(move || {
                let img = decode_image_file(&path);
                let _ = tx.send(img);
                if let Some(wake) = wake {
                    wake();
                }
            });
        }
        if uploads_pending && let Some(wake) = &self.image_wake {
            wake();
        }

        // 上传图片实例（逻辑坐标 → 物理像素）：按图集页分组，同页实例连续一次 draw
        for layer in 0..LAYER_COUNT {
            let mut grouped: Vec<(usize, ImageInst)> = Vec::new();
            for img in &scene.layers[layer].images {
                let Some(Some(slot)) = self.image_cache.get(&img.path) else {
                    continue;
                };
                grouped.push((
                    slot.page,
                    ImageInst {
                        rect: [
                            img.rect[0] * s,
                            img.rect[1] * s,
                            img.rect[2] * s,
                            img.rect[3] * s,
                        ],
                        uv: slot.uv,
                        clip: [
                            img.clip[0] * s,
                            img.clip[1] * s,
                            img.clip[2] * s,
                            img.clip[3] * s,
                        ],
                    },
                ));
            }
            grouped.sort_by_key(|(page, _)| *page);
            let insts: Vec<ImageInst> = grouped.iter().map(|(_, inst)| *inst).collect();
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
            let mut ranges = Vec::new();
            let mut start = 0usize;
            while start < grouped.len() {
                let page = grouped[start].0;
                let mut end = start + 1;
                while end < grouped.len() && grouped[end].0 == page {
                    end += 1;
                }
                ranges.push((page, start as u32, (end - start) as u32));
                start = end;
            }
            self.image_draws[layer] = ranges;
        }

        // 栅格化并上传 SVG 图标：按 (图标, 像素尺寸, 颜色) 缓存，复用图片图集与管线
        for layer in 0..LAYER_COUNT {
            let mut grouped: Vec<(usize, ImageInst)> = Vec::new();
            for ico in &scene.layers[layer].icons {
                let px_size = (ico.rect[2].min(ico.rect[3]) * s).round().clamp(1.0, 256.0) as u32;
                let key = IconKey::new(ico.icon, px_size, ico.color);
                let slot = if let Some(slot) = self.icon_cache.get(&key) {
                    *slot
                } else {
                    let Some(img) = rasterize_icon(ico.icon, px_size, ico.color) else {
                        continue;
                    };
                    let slot = self.insert_decoded_image(&img);
                    self.icon_cache.insert(key, slot);
                    slot
                };
                let clip = ico.clip.unwrap_or([0.0, 0.0, scene.width, scene.height]);
                grouped.push((
                    slot.page,
                    ImageInst {
                        rect: [
                            ico.rect[0] * s,
                            ico.rect[1] * s,
                            ico.rect[2] * s,
                            ico.rect[3] * s,
                        ],
                        uv: slot.uv,
                        clip: [clip[0] * s, clip[1] * s, clip[2] * s, clip[3] * s],
                    },
                ));
            }
            grouped.sort_by_key(|(page, _)| *page);
            let insts: Vec<ImageInst> = grouped.iter().map(|(_, inst)| *inst).collect();
            let bytes: &[u8] = bytemuck::cast_slice(&insts);
            if self.icon_caps[layer] < bytes.len() as u64 {
                let size = shape_buf_size(bytes.len() as u64);
                self.icon_bufs[layer] = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("icon instances"),
                    size,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.icon_caps[layer] = size;
            }
            if !bytes.is_empty() {
                self.queue.write_buffer(&self.icon_bufs[layer], 0, bytes);
            }
            let mut ranges = Vec::new();
            let mut start = 0usize;
            while start < grouped.len() {
                let page = grouped[start].0;
                let mut end = start + 1;
                while end < grouped.len() && grouped[end].0 == page {
                    end += 1;
                }
                ranges.push((page, start as u32, (end - start) as u32));
                start = end;
            }
            self.icon_draws[layer] = ranges;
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
            let ranges = &self.image_draws[layer];
            if !ranges.is_empty() {
                pass.set_pipeline(&self.image_pipeline);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_vertex_buffer(0, self.image_bufs[layer].slice(..));
                for &(page, first, count) in ranges {
                    if let Some(page) = self.image_pages.get(page) {
                        pass.set_bind_group(1, &page.bind_group, &[]);
                        pass.draw(0..6, first..first + count);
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
            let icon_ranges = &self.icon_draws[layer];
            if !icon_ranges.is_empty() {
                pass.set_pipeline(&self.image_pipeline);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_vertex_buffer(0, self.icon_bufs[layer].slice(..));
                for &(page, first, count) in icon_ranges {
                    if let Some(page) = self.image_pages.get(page) {
                        pass.set_bind_group(1, &page.bind_group, &[]);
                        pass.draw(0..6, first..first + count);
                    }
                }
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
