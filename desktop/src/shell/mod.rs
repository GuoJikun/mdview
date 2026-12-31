use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use app::workspace;
use app::{InsertKind, Message};
use support::text::{next_char_boundary, prev_char_boundary};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

use crate::backdrop;
use crate::doc;
use crate::doc::FontKind;
use crate::edit;
use crate::geometry::*;
use crate::model::*;
use crate::persist;
use crate::platform::*;
use crate::plugins;
use crate::plugins::window_state::{self as window_state, WindowState as CachedWindowState};
use crate::render::{Scene, WindowGpu, create_window_gpu};
use crate::state::State;
use crate::state::view::*;
use crate::ui::paint_scene;

mod events;
mod keyboard;
mod window;

struct WindowApp {
    pub(crate) state: State,
    pub(crate) window: Option<Arc<Window>>,
    pub(crate) gpu: Option<WindowGpu>,
    pub(crate) modifiers: ModifiersState,
    pub(crate) cursor: (f32, f32),
    pub(crate) cursor_physical: (f64, f64),
    /// 本窗口应当关闭（由根 ApplicationHandler 移除窗口；最后一个关闭时退出进程）。
    pub(crate) should_exit: bool,
    /// 首个窗口：负责把窗口几何写入配置，其余窗口只写共享偏好。
    pub(crate) is_primary: bool,
    pub(crate) last_title_click: Option<Instant>,
    pub(crate) scene_cache: Option<Scene>,
    pub(crate) ui_text_cache: crate::ui::UiTextCache,
    pub(crate) needs_repaint: bool,
    pub(crate) desired_x: Option<f32>,
    pub(crate) last_watch: Instant,
    pub(crate) last_periodic: Instant,
    pub(crate) last_config_sync: Instant,
    pub(crate) saved_cfg: persist::StoredConfig,
    pub(crate) saved_recent: Vec<PathBuf>,
    pub(crate) saved_window: CachedWindowState,
    /// 上次成功/尝试把底材切换到哪套明暗；`None` 表示尚未应用。主题或系统
    /// 明暗变化时据此重新调用系统底材接口。
    pub(crate) backdrop_dark: Option<bool>,
    pub(crate) accesskit: Option<accesskit_winit::Adapter>,
    pub(crate) accesskit_dirty: bool,
    /// 最近一次写到窗口的标题，避免拖动滚动条时每帧重复调用 SetWindowTextW
    pub(crate) last_title: String,
    pub(crate) last_cursor: Option<CursorIcon>,
    pub(crate) last_ime_rect: Option<(f32, f32, f32, f32)>,
    /// 下一帧最早可请求重绘的时间（约 60fps 的帧节奏，避免拖动时高频触发 FIFO 阻塞）
    pub(crate) next_frame: Instant,
}

struct App {
    windows: HashMap<WindowId, WindowApp>,
    order: Vec<WindowId>,
    active: Option<WindowId>,
    primary_window: Option<WindowId>,
    proxy: EventLoopProxy<AppEvent>,
    initial_file: Option<PathBuf>,
    started: bool,
    config_dir: PathBuf,
    spawn_count: u32,
    /// 持有单实例文件锁直到进程退出（drop 时释放）。
    _single: Option<plugins::single_instance::Primary>,
}

impl App {
    fn new(
        proxy: EventLoopProxy<AppEvent>,
        initial_file: Option<PathBuf>,
        primary: plugins::single_instance::Primary,
        config_dir: PathBuf,
    ) -> Self {
        Self {
            windows: HashMap::new(),
            order: Vec::new(),
            active: None,
            primary_window: None,
            proxy,
            initial_file,
            started: false,
            config_dir,
            spawn_count: 0,
            _single: Some(primary),
        }
    }

    /// 计算新窗口的级联位置与尺寸（相对当前活动窗口右下偏移 28px）。
    fn cascade_spawn(&mut self) -> Option<(f32, f32, f32, f32)> {
        let id = self
            .active
            .filter(|id| self.windows.contains_key(id))
            .or_else(|| self.order.last().copied())?;
        let app = self.windows.get(&id)?;
        let w = app.state.window_size.0.max(760.0);
        let h = app.state.window_size.1.max(480.0);
        let (x, y) = app
            .state
            .window_pos
            .or_else(|| {
                app.window.as_ref().and_then(|window| {
                    let scale = window.scale_factor() as f32;
                    window
                        .outer_position()
                        .ok()
                        .map(|p| (p.x as f32 / scale, p.y as f32 / scale))
                })
            })
            .unwrap_or((80.0, 80.0));
        let step = 28.0 * ((self.spawn_count % 8) as f32 + 1.0);
        self.spawn_count = self.spawn_count.wrapping_add(1);
        Some((x + step, y + step, w, h))
    }

    fn spawn_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        initial_file: Option<PathBuf>,
        is_primary: bool,
    ) {
        let spawn = if is_primary {
            None
        } else {
            self.cascade_spawn()
        };
        log::info!(
            "创建窗口：主窗口={} 文件={:?} 位置尺寸={:?}",
            is_primary,
            initial_file.as_deref().map(|p| p.display().to_string()),
            spawn
        );
        let app = WindowApp::create(
            event_loop,
            initial_file,
            self.proxy.clone(),
            is_primary,
            is_primary,
            spawn,
        );
        let Some(id) = app.window.as_ref().map(|w| w.id()) else {
            log::error!("创建窗口失败：未拿到 WindowId");
            return;
        };
        log::info!(
            "窗口已创建：id={id:?} 当前窗口数={}",
            self.windows.len() + 1
        );
        self.order.push(id);
        self.windows.insert(id, app);
        self.active = Some(id);
        if is_primary {
            self.primary_window = Some(id);
        }
        if let Some(app) = self.windows.get(&id) {
            if let Some(window) = &app.window {
                window.focus_window();
            }
        }
    }

    fn focus_active(&self) {
        let id = self
            .active
            .filter(|id| self.windows.contains_key(id))
            .or_else(|| self.order.last().copied());
        if let Some(id) = id {
            if let Some(app) = self.windows.get(&id) {
                if let Some(window) = &app.window {
                    window.set_minimized(false);
                    window.focus_window();
                }
            }
        }
    }

    /// 移除已请求关闭的窗口；最后一个窗口关闭时退出事件循环。
    fn reap_closed(&mut self, event_loop: &ActiveEventLoop) {
        let closed: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, app)| app.should_exit)
            .map(|(id, _)| *id)
            .collect();
        for id in closed {
            if let Some(mut app) = self.windows.remove(&id) {
                app.save_persisted();
            }
            log::info!("关闭窗口：id={id:?} 剩余窗口数={}", self.windows.len());
            self.order.retain(|x| *x != id);
            if self.active == Some(id) {
                self.active = self.order.last().copied();
            }
            if self.primary_window == Some(id) {
                let next = self.order.first().copied();
                self.primary_window = next;
                if let Some(next_id) = next {
                    if let Some(app) = self.windows.get_mut(&next_id) {
                        app.is_primary = true;
                        // 以磁盘里上一任主窗口的几何作为基线，让本窗口下一拍
                        // 把自己的真实位置 / 尺寸 / 最大化状态写进缓存。
                        app.saved_window = window_state::load(&persist::config_dir());
                    }
                }
            }
        }
        if self.windows.is_empty() {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.started {
            return;
        }
        self.started = true;
        let file = self.initial_file.take();
        self.spawn_window(event_loop, file, true);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::ToastExpired { window, token } => {
                if let Some(app) = self.windows.get_mut(&window) {
                    if token == app.state.toast_gen && !app.state.toast.is_empty() {
                        app.state.toast.clear();
                        app.state.toast_until = None;
                        app.invalidate();
                    }
                }
            }
            AppEvent::NewWindow { initial_file } => {
                self.spawn_window(event_loop, initial_file, false);
            }
            AppEvent::RemoteImage { window, url, ok } => {
                if let Some(app) = self.windows.get_mut(&window) {
                    app.state.remote_image_finished(&url, ok);
                    if ok {
                        app.invalidate();
                    }
                }
            }
            AppEvent::ImageReady { window } => {
                if let Some(app) = self.windows.get_mut(&window) {
                    app.invalidate();
                }
            }
            AppEvent::AccessKit(event) => {
                let window_id = event.window_id;
                if let Some(app) = self.windows.get_mut(&window_id) {
                    app.handle_accesskit_event(event.window_event);
                }
            }
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if let WindowEvent::Focused(true) = &event {
            self.active = Some(window_id);
        }
        let Some(app) = self.windows.get_mut(&window_id) else {
            return;
        };
        app.handle_window_event(event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        for request in plugins::single_instance::take_requests(&self.config_dir) {
            match request {
                Some(path) => {
                    log::info!("第二实例请求打开：{}", path.display());
                    self.spawn_window(event_loop, Some(path), false);
                }
                None => {
                    log::info!("第二实例请求聚焦现有窗口");
                    self.focus_active();
                }
            }
        }
        let mut wait = Duration::from_millis(250);
        for app in self.windows.values_mut() {
            app.tick();
            let scrolling = app.drag_autoscroll();
            if app.should_exit {
                continue;
            }
            let mut window_wait = if scrolling {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(250)
            };
            // 统一按约 60fps 帧节奏调度重绘；连续鼠标事件只合帧，不重复排队渲染。
            if app.needs_repaint {
                let now = Instant::now();
                if app.next_frame <= now {
                    app.request_redraw();
                    app.next_frame = now + Duration::from_millis(15);
                } else {
                    window_wait = window_wait.min(app.next_frame.saturating_duration_since(now));
                }
            }
            // 有 Toast 在显示时把下一次唤醒卡到截止时间，保证 3 秒准时收起
            if let Some(until) = app.state.toast_until {
                let rem = until.saturating_duration_since(Instant::now());
                if rem < window_wait {
                    window_wait = rem;
                }
            }
            if window_wait < wait {
                wait = window_wait;
            }
        }
        self.reap_closed(event_loop);
        if self.windows.is_empty() {
            return;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + wait));
    }
}

pub(crate) fn run_application(initial_file: Option<PathBuf>) -> Result<(), String> {
    let config_dir = persist::config_dir();
    let primary = match plugins::single_instance::acquire(&config_dir).map_err(|e| e.to_string())? {
        Some(primary) => primary,
        None => {
            // 已有实例在运行：把绝对路径发给它，后启动的进程直接退出。
            // 路径必须按本进程的工作目录转绝对，否则主进程会按自己的 cwd 解析。
            let abs = initial_file.map(|p| std::path::absolute(&p).unwrap_or(p));
            log::info!("检测到已有实例，转发请求：文件={:?}", abs);
            plugins::single_instance::send_request(&config_dir, abs.as_deref())
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
    };
    log::info!("单实例锁已获取，准备进入事件循环");
    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let mut app = App::new(proxy, initial_file, primary, config_dir);
    event_loop.run_app(&mut app).map_err(|e| e.to_string())
}
