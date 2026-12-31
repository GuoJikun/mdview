use std::sync::Arc;

use winit::window::Window;

use super::gpu::Gpu;
use super::scene::Scene;
pub struct WindowGpu {
    pub gpu: Gpu,
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    prepared: bool,
}

fn create_window_instance() -> wgpu::Instance {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    // DX12 默认的 HWND 交换链只支持 Opaque，透明窗口在 DWM 上会变成一块黑/白板；
    // 改走 DirectComposition visual 的交换链才支持 PreMultiplied alpha。
    #[cfg(target_os = "windows")]
    {
        // wgpu 默认会在 Vulkan 与 DX12 之间按得分选；透明窗口 + Mica 依赖
        // DX12 的 DirectComposition 交换链，Windows 上只走 DX12 才能稳定拿到材质。
        desc.backends = wgpu::Backends::DX12;
        desc.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
    }
    wgpu::Instance::new(desc)
}

/// 透明窗口选一个能保留 alpha 的 surface 合成模式；Windows DComp 用
/// PreMultiplied，macOS Metal 在 wgpu 30 只暴露 PostMultiplied（同样打开
/// `CAMetalLayer` 的非不透明合成）。缺省回退 Auto，窗口仍是纯色。
pub(crate) fn pick_alpha_mode(
    modes: &[wgpu::CompositeAlphaMode],
    transparent: bool,
) -> wgpu::CompositeAlphaMode {
    if !transparent {
        return wgpu::CompositeAlphaMode::Auto;
    }
    if modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied) {
        wgpu::CompositeAlphaMode::PreMultiplied
    } else if modes.contains(&wgpu::CompositeAlphaMode::PostMultiplied) {
        wgpu::CompositeAlphaMode::PostMultiplied
    } else {
        wgpu::CompositeAlphaMode::Auto
    }
}

pub fn create_window_gpu(window: Arc<Window>) -> WindowGpu {
    let instance = create_window_instance();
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
    let transparent = cfg!(any(target_os = "windows", target_os = "macos"));
    let alpha_mode = pick_alpha_mode(&caps.alpha_modes, transparent);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode,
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
