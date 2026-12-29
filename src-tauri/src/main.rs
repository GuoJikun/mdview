//! Tauri 2 外壳。
//!
//! 职责只有三件：开窗、把静态页挂上去、把 IPC 转给 [`session::Session`]。
//! 文本真值与解析都在内核，本 crate 不含任何编辑逻辑。
//!
//! 用法：`mdview-desktop [file.md] [--self-test]`
//!
//! `--self-test` 会在页面接管后跑一遍输入法自检（见前端 `src/editor/editor.ts` 里的
//! `__mdviewSelfTest`），把结果写进日志并按成败退出。它是唯一能不靠肉眼
//! 确认「composition 事件真的接上了内核」的手段。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backdrop;
mod backup;
mod export;
mod link;
mod recent;
mod release_notes;
mod session;
mod update;
mod workspace;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use mdview_app::Watcher;
use session::{Reply, Session, Snapshot, Wire};
use tauri::{DragDropEvent, Emitter, Manager, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tauri_plugin_window_state::StateFlags;

/// 关窗守卫：`CloseRequested` 里发现未保存改动时拦住，交给前端确认。
///
/// 原生对话框不能在窗口事件回调里阻塞（Windows 上是嵌套消息循环，macOS/Linux
/// 上会死锁），所以回调只负责拦截 + 发事件，真正的询问走 `confirm_discard` 命令。
///
/// 每个窗口一份：多窗口下 A 窗口的「丢弃并关闭」不能顺手放行 B 窗口。
#[derive(Clone, Default)]
struct CloseGuards(
    Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    Arc<Mutex<std::collections::HashSet<String>>>,
);

impl CloseGuards {
    /// 取某个窗口的放行标志，没有就补一个。回调里只做一次 swap，不能到处建。
    fn of(&self, label: &str) -> Arc<AtomicBool> {
        let mut map = self.0.lock().expect("关窗守卫锁中毒");
        map.entry(label.to_string())
            .or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone()
    }

    /// 前端的关窗监听已经接好。此后即使是干净文档也要先经过前端：
    /// 源码视图可能还有 120ms 去抖窗口内的编辑，后端此时尚不知道它脏。
    fn mark_frontend_ready(&self, label: &str) {
        if let Ok(mut ready) = self.1.lock() {
            ready.insert(label.to_string());
        }
    }

    fn frontend_ready(&self, label: &str) -> bool {
        self.1.lock().is_ok_and(|ready| ready.contains(label))
    }

    fn remove(&self, label: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.remove(label);
        }
        if let Ok(mut ready) = self.1.lock() {
            ready.remove(label);
        }
    }
}

/// 是否需要拦住这次关闭，让前端先同步源码再确认。
///
/// 前端尚未就绪时保留旧行为，避免页面加载失败后干净窗口永远关不掉；
/// 一旦监听接好，所有关闭都先走前端，不能只靠后端当前的 `dirty`。
fn should_hold_close(guards: &CloseGuards, label: &str, dirty: bool) -> bool {
    dirty || guards.frontend_ready(label)
}

/// 一个窗口里打开的所有文档标签。
///
/// 第一个标签恒为 1 号（沿用单文档时代「一个窗口一份会话」的语义，也让
/// 升级前按窗口标签命名的崩溃副本继续可读）；之后新开的标签从 2 递增。
/// `docs` 保持插入顺序，前端标签栏按这个顺序排。
struct WindowDocs {
    next_id: u64,
    docs: Vec<(u64, Session)>,
}

impl WindowDocs {
    fn with_first(session: Session) -> Self {
        Self {
            next_id: 2,
            docs: vec![(1, session)],
        }
    }

    fn add(&mut self, session: Session) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.docs.push((id, session));
        id
    }

    fn get(&self, doc_id: u64) -> Option<Session> {
        self.docs
            .iter()
            .find(|(id, _)| *id == doc_id)
            .map(|(_, session)| session.clone())
    }

    fn remove(&mut self, doc_id: u64) -> Option<Session> {
        let index = self.docs.iter().position(|(id, _)| *id == doc_id)?;
        Some(self.docs.remove(index).1)
    }

    fn any_dirty(&self) -> bool {
        self.docs.iter().any(|(_, session)| session.is_dirty())
    }

    fn find_by_path(&self, path: &Path) -> Option<(u64, Session)> {
        self.docs
            .iter()
            .find(|(_, session)| {
                session
                    .watch_path()
                    .as_deref()
                    .is_some_and(|open| same_file_path(open, path))
            })
            .map(|(id, session)| (*id, session.clone()))
    }

    fn entries(&self) -> Vec<(u64, Session)> {
        self.docs.clone()
    }
}

/// 两个路径是否指向同一个文件。沿用前端 `samePath` 的判据：统一斜杠、
/// 不区分大小写（Windows / macOS 默认大小写不敏感，Linux 上同一路径的
/// 大小写本来也一致）；先转成绝对路径，让命令行传进来的相对路径与
/// 侧栏 / 对话框给的绝对路径也能认出是同一个文件。
fn same_file_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let absolute = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        absolute.to_string_lossy().replace('\\', "/").to_lowercase()
    };
    norm(a) == norm(b)
}

/// 窗口标签 → 该窗口里的全部文档标签。
///
/// 单文档时代这里直接是 `窗口标签 → Session`；多标签之后每个窗口是一组
/// `(doc_id, Session)`，所有文档 IPC 都带 `docId`，靠 `(窗口, doc_id)` 双键
/// 定位，天然不会把 A 标签的输入打到 B 标签上。
#[derive(Clone, Default)]
struct Sessions(Arc<Mutex<HashMap<String, WindowDocs>>>);

impl Sessions {
    /// 登记窗口的第一个文档（1 号标签）。窗口已存在时覆盖——只在启动同一条
    /// 路径上调用，不会误伤活着的标签。
    fn insert(&self, label: impl Into<String>, session: Session) {
        if let Ok(mut map) = self.0.lock() {
            map.insert(label.into(), WindowDocs::with_first(session));
        }
    }

    /// 在窗口里追加一个标签，返回新分配的 `doc_id`。
    fn add(&self, label: &str, session: Session) -> Result<u64, String> {
        let mut map = self
            .0
            .lock()
            .map_err(|_| "会话注册表锁中毒".to_string())?;
        let window = map
            .get_mut(label)
            .ok_or_else(|| format!("窗口 {label} 没有对应的文档会话"))?;
        Ok(window.add(session))
    }

    fn get(&self, label: &str, doc_id: u64) -> Option<Session> {
        self.0.lock().ok()?.get(label)?.get(doc_id)
    }

    fn remove_doc(&self, label: &str, doc_id: u64) -> Option<Session> {
        self.0.lock().ok()?.get_mut(label)?.remove(doc_id)
    }

    /// 窗口销毁时清掉整组标签，watcher 下一轮也会撤掉对应监听。
    fn remove(&self, label: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.remove(label);
        }
    }

    fn any_dirty(&self, label: &str) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|map| map.get(label).map(WindowDocs::any_dirty))
            .unwrap_or(false)
    }

    fn count(&self, label: &str) -> usize {
        self.0
            .lock()
            .ok()
            .and_then(|map| map.get(label).map(|window| window.docs.len()))
            .unwrap_or(0)
    }

    fn find_by_path(&self, label: &str, path: &Path) -> Option<(u64, Session)> {
        self.0
            .lock()
            .ok()?
            .get(label)?
            .find_by_path(path)
    }

    fn docs_of(&self, label: &str) -> Vec<(u64, Session)> {
        self.0
            .lock()
            .ok()
            .and_then(|map| map.get(label).map(WindowDocs::entries))
            .unwrap_or_default()
    }

    /// 快照一份给 watcher 线程遍历，避免持锁做文件 I/O。
    fn entries(&self) -> Vec<(String, u64, Session)> {
        self.0
            .lock()
            .map(|map| {
                map.iter()
                    .flat_map(|(label, window)| {
                        window
                            .docs
                            .iter()
                            .map(move |(doc_id, session)| (label.clone(), *doc_id, session.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// 窗口发来的「外部修改」事件负载：哪个标签、哪个文件。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ExternalChange {
    doc_id: u64,
    path: String,
}

/// 工作区里文件被新建 / 改名 / 删除后广播给所有窗口的变更事件。
///
/// 侧栏据此刷新，已打开的标签据此把路径改绑到新名字（或知道文件没了）。
#[derive(Clone, serde::Serialize)]
struct WorkspaceChange {
    action: String,
    old: String,
    new: Option<String>,
}

/// 打开 / 新建标签的返回：新标签的 id 与它的全量快照。
#[derive(serde::Serialize)]
struct DocSnapshot {
    doc_id: u64,
    snapshot: Snapshot,
}

/// 关闭标签的结果。`replacement` 只在关掉最后一个标签时出现：后端补一份
/// 未命名空文档，窗口不会因此变成零标签。
#[derive(serde::Serialize)]
struct CloseTabResult {
    closed: bool,
    replacement: Option<DocSnapshot>,
}

/// 外部修改轮询：一个线程看所有窗口。
///
/// 每个窗口的文档路径可能不同（各自打开的文件），所以按 label 各建一个
/// `NotifyWatcher`；路径变了就重建（NotifyWatcher 绑定构造时的路径）。
/// 事件只发给对应窗口，不能广播——否则 B 窗口会提示 A 文件被改了。
fn watch_loop(app: tauri::AppHandle, sessions: Sessions) {
    let mut active: HashMap<(String, u64), (PathBuf, mdview_app::NotifyWatcher)> = HashMap::new();
    loop {
        let entries = sessions.entries();
        let alive: std::collections::HashSet<(String, u64)> = entries
            .iter()
            .map(|(label, doc_id, _)| (label.clone(), *doc_id))
            .collect();

        for (label, doc_id, session) in &entries {
            let key = (label.clone(), *doc_id);
            let target = session.watch_path();
            let unchanged = active
                .get(&key)
                .is_some_and(|(path, _)| Some(path) == target.as_ref());
            if !unchanged {
                active.remove(&key);
                if let Some(path) = target {
                    match mdview_app::NotifyWatcher::new(&path) {
                        Ok(watcher) => {
                            log::info!(
                                "窗口 {label} 标签 {doc_id} 启动外部修改监听：{}",
                                path.display()
                            );
                            active.insert(key.clone(), (path, watcher));
                        }
                        Err(err) => {
                            log::warn!(
                                "窗口 {label} 标签 {doc_id} 文件监听未启动（不影响编辑）：{err}"
                            );
                        }
                    }
                }
            }
            if let Some((path, watcher)) = active.get_mut(&key)
                && !watcher.poll().is_empty()
                && session.externally_modified()
                && let Some(window) = app.get_webview_window(label)
            {
                log::info!(
                    "窗口 {label} 标签 {doc_id} 检测到外部修改：{}",
                    path.display()
                );
                let _ = window.emit(
                    "external-change",
                    ExternalChange {
                        doc_id: *doc_id,
                        path: path.to_string_lossy().into_owned(),
                    },
                );
            }
        }

        // 窗口或标签已关：连同它的监听一起撤掉，别让线程继续握着旧文件
        active.retain(|key, _| alive.contains(key));
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

/// 取调用窗口里某个标签的会话。标签在注册表里找不到，说明它刚被关掉（或
/// 注册前就发起了 IPC），命令如实报错，不去碰同窗口的别的标签。
fn session_of(label: &str, doc_id: u64, sessions: &Sessions) -> Result<Session, String> {
    sessions
        .get(label, doc_id)
        .ok_or_else(|| format!("窗口 {label} 没有标签 {doc_id} 对应的文档会话"))
}

/// 前端资源的内容指纹，由 `build.rs` 注入。
///
/// 值本身没有用处，引用它是为了让 cargo 把 `MDVIEW_WEB_STAMP` 记进编译指纹：
/// 只要 Vite 产物 `dist/` 里的内容变了，crate 就会重编，嵌进二进制的页面才是新的。
#[allow(dead_code)]
const WEB_STAMP: &str = env!("MDVIEW_WEB_STAMP");

/// 启动 / 页面刷新时列出窗口里的全部标签（带全量快照），标签顺序即打开顺序。
#[tauri::command]
fn list_docs(window: tauri::Window, sessions: tauri::State<'_, Sessions>) -> Vec<DocSnapshot> {
    sessions
        .docs_of(window.label())
        .into_iter()
        .map(|(doc_id, session)| DocSnapshot {
            doc_id,
            snapshot: session.snapshot(),
        })
        .collect()
}

#[tauri::command]
fn snapshot(
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    doc_id: u64,
) -> Result<Snapshot, String> {
    Ok(session_of(window.label(), doc_id, &sessions)?.snapshot())
}

#[tauri::command]
fn dispatch(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    doc_id: u64,
    message: Wire,
) -> Result<Reply, String> {
    // 另存为会把文档改绑到一个新路径：这条路径要进最近列表。
    // 先留一份，`message` 之后会被 move 进内核。
    let saved_to = match &message {
        Wire::SaveTo { path } => Some(PathBuf::from(path)),
        _ => None,
    };
    let reply = session_of(window.label(), doc_id, &sessions)?.dispatch(message);
    if reply.saved
        && let Some(path) = saved_to
    {
        // 最近列表是应用级数据：记一条并通知所有窗口刷新菜单
        remember_recent(&app, &path);
    }
    Ok(reply)
}

/// 最近打开文件列表，最近的在前。文件菜单据此渲染子菜单。
#[tauri::command]
fn recent_files(app: tauri::AppHandle) -> Vec<String> {
    recent::list(&app)
}

/// 清空最近打开记录。
#[tauri::command]
fn clear_recent_files(app: tauri::AppHandle) {
    recent::clear(&app);
    refresh_native_menu(&app);
    // 其它窗口的最近菜单也要立刻变成空
    let _ = app.emit("recent-changed", ());
}

/// 前端遇到 Markdown 里的本地图片时调用。
///
/// 路径解析在 Session 里完成并限制在文档目录内；这里只做读盘与 data URL 编码，
/// 不把任意路径暴露给 webview。超过上限的文件直接拒绝，避免大图撑爆 IPC。
#[tauri::command]
fn load_image(
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    doc_id: u64,
    url: String,
) -> Option<String> {
    let session = session_of(window.label(), doc_id, &sessions).ok()?;
    image_data_url(&session, &url)
}

fn image_data_url(session: &Session, url: &str) -> Option<String> {
    const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
    let (path, mime) = session.resolve_image(url)?;
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > MAX_IMAGE_BYTES {
        log::warn!("图片过大，跳过：{}", path.display());
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

/// 前端 boot 完成后回一次，用于确认「窗口 → 页面 → IPC」整条链路活着。
/// 起不来时日志里没有这一行，比界面空白好排查。
///
/// 自检模式下，这里也是唯一可靠的启动时机：能走到 `ready` 就说明状态机
/// 已经构造、DOM 已经挂好，合成事件才有意义。
#[tauri::command]
fn ready(
    window: tauri::WebviewWindow,
    sessions: tauri::State<'_, Sessions>,
    mode: tauri::State<'_, RunMode>,
) -> usize {
    let docs = sessions.docs_of(window.label());
    let blocks = match docs.first() {
        Some((doc_id, session)) => {
            let snap = session.snapshot();
            log::info!(
                "前端就绪：窗口={} 标签数={} 活动标签={} / {} 块 / {} 停靠点 / 路径={:?}",
                window.label(),
                docs.len(),
                doc_id,
                snap.blocks.len(),
                snap.stops,
                snap.path
            );
            snap.blocks.len()
        }
        None => {
            log::warn!("前端就绪，但窗口 {} 没有对应的文档会话", window.label());
            0
        }
    };
    if mode.self_test {
        log::info!("自检：开始跑输入法合成事件");
        // 自检只跑主窗口；多窗口下别把合成事件打到别的窗口上
        if window.label() == "main" {
            let _ = window.eval("window.__mdviewSelfTest && window.__mdviewSelfTest()");
        }
    }
    blocks
}

/// 自检回包。报告以 `OK` 开头视为通过，其余一律非零退出。
#[tauri::command]
fn selftest(app: tauri::AppHandle, report: String) {
    if report.starts_with("OK") {
        log::info!("自检通过：{report}");
        app.exit(0);
    } else {
        log::error!("自检失败：{report}");
        app.exit(1);
    }
}

/// 「未保存的改动」确认框。返回 `true` 表示可以继续——要么本来就不脏，
/// 要么用户点了「继续」（认了这次丢失）。
///
/// 自检模式一律放行：自检会反复换文档，弹框会直接把它挂死。
fn ask_discard_dirty(app: &tauri::AppHandle, dirty: bool, what: &str) -> bool {
    if app.state::<RunMode>().self_test {
        return true;
    }
    if !dirty {
        return true;
    }
    app.dialog()
        .message(format!("{what}会丢失当前未保存的改动。"))
        .title("有未保存的改动")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "继续".to_string(),
            "取消".to_string(),
        ))
        .blocking_show()
}

/// 窗口级确认：关窗时检查窗口里**所有**标签是否有未保存改动。
fn ask_discard(
    app: &tauri::AppHandle,
    window: &tauri::Window,
    sessions: &Sessions,
    what: &str,
) -> bool {
    ask_discard_dirty(app, sessions.any_dirty(window.label()), what)
}

/// 单个标签级确认：关闭 / 重新加载只关心那一个标签是否脏。
fn ask_discard_session(app: &tauri::AppHandle, session: &Session, what: &str) -> bool {
    ask_discard_dirty(app, session.is_dirty(), what)
}

/// 关窗前确认。`action` 只决定文案：`close` 是关窗，其余按换文档处理。
#[tauri::command]
async fn confirm_discard(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    action: String,
) -> Result<bool, String> {
    let what = if action == "close" {
        "关闭窗口"
    } else {
        "打开另一个文件"
    };
    Ok(ask_discard(&app, &window, &sessions, what))
}

/// 前端的关窗监听已经注册，可以承接「先同步、再确认、最后关闭」的流程。
///
/// 单独一条命令而不是复用 `ready`：`ready` 发出时其它事件监听尚未注册，
/// 那时就放开拦截仍有一个竞态窗口。
#[tauri::command]
fn close_guard_ready(window: tauri::Window, guards: tauri::State<'_, CloseGuards>) {
    guards.mark_frontend_ready(window.label());
}

/// 用户已在确认框里点了「继续」：置放行标志再关窗，`CloseRequested` 不再拦。
#[tauri::command]
fn force_close(window: tauri::Window, guards: tauri::State<'_, CloseGuards>) {
    // 放行标志按窗口存：这里只放行正在关闭的这一个
    guards.of(window.label()).store(true, Ordering::SeqCst);
    let _ = window.close();
}

/// 文件 → 新建 / 新建标签页：在窗口里追加一个未命名空标签。
///
/// 多标签之后新建不再顶掉当前文档，所以不需要「未保存」确认；当前标签
/// 原样留在旁边。返回新标签的 `doc_id` 与快照供前端加进标签栏并切过去。
#[tauri::command]
async fn new_file(
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
) -> Result<DocSnapshot, String> {
    let session = Session::open(None)?;
    let doc_id = sessions.add(window.label(), session.clone())?;
    log::info!("新建文档：窗口={} 标签={doc_id} 切到未命名空文档", window.label());
    Ok(DocSnapshot {
        doc_id,
        snapshot: session.snapshot(),
    })
}

/// 文件 → 打开文件：弹原生对话框选 .md，读盘后放进一个新标签。
///
/// 多标签之后打开不再替换当前文档：同一路径已经在本窗口某个标签里开着时
/// 直接返回那个标签（前端切过去），不重复加载、也不丢它的撤销栈与光标。
/// 用户取消时返回 `Ok(None)`，前端据此不做任何改动。读盘/解析失败返回 Err。
///
/// `path` 可选：正常菜单调用不传，走对话框；传入时直接用该路径——给端到端自检
/// 一条不弹窗也能走完整链路的注入点。
#[tauri::command]
async fn open_file(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    path: Option<PathBuf>,
) -> Result<Option<DocSnapshot>, String> {
    let path = match path {
        Some(p) => p,
        None => {
            let picked = app
                .dialog()
                .file()
                .set_title("打开 Markdown 文件")
                .add_filter("Markdown", &["md", "markdown", "txt"])
                .blocking_pick_file();
            let Some(file) = picked else {
                return Ok(None);
            };
            file.into_path()
                .map_err(|_| "选中的文件路径无效".to_string())?
        }
    };
    if let Some((doc_id, existing)) = sessions.find_by_path(window.label(), &path) {
        log::info!(
            "打开文件：{}（窗口={} 已在标签 {doc_id} 打开，直接切换）",
            path.display(),
            window.label()
        );
        return Ok(Some(DocSnapshot {
            doc_id,
            snapshot: existing.snapshot(),
        }));
    }
    log::info!("打开文件：{}（窗口={}）", path.display(), window.label());
    let session = Session::open(Some(path.clone()))?;
    let doc_id = sessions.add(window.label(), session.clone())?;
    // 自检反复打开样张，不该污染用户的最近列表。
    if !app.state::<RunMode>().self_test {
        remember_recent(&app, &path);
    }
    Ok(Some(DocSnapshot {
        doc_id,
        snapshot: session.snapshot(),
    }))
}

/// 文件 → 关闭标签页：有未保存改动时先确认；关掉后通知前端移除标签。
///
/// 关掉窗口里最后一个标签时，后端顺手补一个未命名空标签（`replacement`），
/// 窗口不会变成零标签；想退出请用「关闭窗口」。
#[tauri::command]
async fn close_tab(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    doc_id: u64,
) -> Result<CloseTabResult, String> {
    let session = session_of(window.label(), doc_id, &sessions)?;
    if !ask_discard_session(&app, &session, "关闭标签页") {
        return Ok(CloseTabResult {
            closed: false,
            replacement: None,
        });
    }
    // 用户确认丢弃未保存改动后，这个标签的崩溃副本也要一起清掉，
    // 否则下次启动会把这个已经关掉的标签当成崩溃残留再问一遍。
    let path = session.watch_path();
    sessions.remove_doc(window.label(), doc_id);
    backup::discard(&app, &backup_key(window.label(), doc_id), path.as_deref());
    if sessions.count(window.label()) > 0 {
        log::info!("关闭标签页：窗口={} 标签={doc_id}", window.label());
        return Ok(CloseTabResult {
            closed: true,
            replacement: None,
        });
    }
    let fresh = Session::open(None)?;
    let new_id = sessions.add(window.label(), fresh.clone())?;
    log::info!(
        "关闭最后一个标签页：窗口={} 补一份未命名文档（标签={new_id}）",
        window.label()
    );
    Ok(CloseTabResult {
        closed: true,
        replacement: Some(DocSnapshot {
            doc_id: new_id,
            snapshot: fresh.snapshot(),
        }),
    })
}

/// 文件 → 打开文件夹：选一个目录作为工作区，侧栏列出里面的 Markdown 文件。
///
/// 只列一层（见 [`workspace::read_dir`]），子目录由前端展开时再问。工作区是纯
/// 视图概念——内核与 `Session` 完全不知道它的存在，所以这里不需要 session。
///
/// `path` 可选：正常调用走对话框；传入时直接用该目录——给自检与拖放一条不弹窗
/// 的注入点（与 `open_file` 同款）。
#[tauri::command]
async fn open_folder(
    app: tauri::AppHandle,
    path: Option<PathBuf>,
) -> Result<Option<workspace::FolderListing>, String> {
    let dir = match path {
        Some(p) => p,
        None => {
            let picked = app
                .dialog()
                .file()
                .set_title("打开文件夹（作为工作区）")
                .blocking_pick_folder();
            let Some(dir) = picked else {
                return Ok(None);
            };
            dir.into_path()
                .map_err(|_| "选中的目录路径无效".to_string())?
        }
    };
    let dir = workspace::absolute(&dir);
    log::info!("打开文件夹：{}", dir.display());
    workspace::read_dir(&dir).map(Some)
}

/// 侧栏展开子目录：只列这一层。参数是绝对路径字符串，原样来自上一次列目录。
#[tauri::command]
async fn read_folder(path: String) -> Result<workspace::FolderListing, String> {
    workspace::read_dir(Path::new(&path))
}

/// 工作区侧栏「新建文件」：空 Markdown 文件，名字不带扩展名时自动补 `.md`。
#[tauri::command]
fn create_workspace_file(
    root: String,
    dir: String,
    name: String,
) -> Result<workspace::Entry, String> {
    if !workspace::within_root(Path::new(&root), Path::new(&dir)) {
        return Err("只能在当前工作区内新建文件".to_string());
    }
    log::info!("工作区新建文件：{} / {name}", dir);
    workspace::create_file(Path::new(&dir), &name)
}

/// 工作区侧栏「新建文件夹」。
#[tauri::command]
fn create_workspace_folder(
    root: String,
    dir: String,
    name: String,
) -> Result<workspace::Entry, String> {
    if !workspace::within_root(Path::new(&root), Path::new(&dir)) {
        return Err("只能在当前工作区内新建文件夹".to_string());
    }
    log::info!("工作区新建文件夹：{} / {name}", dir);
    workspace::create_folder(Path::new(&dir), &name)
}

/// 把指定标签会话的文件路径改绑到重命名后的新路径。
///
/// 目录改名时，打开在旧目录下的文件也要跟着改（见 `workspace::rebased`）。
/// 返回改绑的标签数，供日志记录。
fn rebind_open_sessions(sessions: &Sessions, old: &Path, new: &Path) -> usize {
    let mut rebound = 0;
    for (label, doc_id, session) in sessions.entries() {
        let Some(current) = session.watch_path() else {
            continue;
        };
        if let Some(target) = workspace::rebased(old, new, &current) {
            session.repath(target.clone());
            rebound += 1;
            log::info!(
                "重命名改绑标签：窗口={label} 标签={doc_id} {} → {}",
                current.display(),
                target.display()
            );
        }
    }
    rebound
}

/// 工作区侧栏「重命名」：同一目录内改名；打开着的标签同步改绑，不丢内容与撤销栈。
#[tauri::command]
fn rename_workspace_entry(
    app: tauri::AppHandle,
    sessions: tauri::State<'_, Sessions>,
    root: String,
    path: String,
    new_name: String,
) -> Result<workspace::Entry, String> {
    let root_path = workspace::absolute(Path::new(&root));
    let old_path = workspace::absolute(Path::new(&path));
    if !workspace::inside_root(&root_path, &old_path) {
        return Err("只能重命名当前工作区里的项目".to_string());
    }
    let entry = workspace::rename_entry(&old_path, &new_name)?;
    let new_path = PathBuf::from(&entry.path);
    let rebound = rebind_open_sessions(&sessions, &old_path, &new_path);
    recent::rebase(&app, &old_path, &new_path);
    refresh_native_menu(&app);
    let _ = app.emit("recent-changed", ());
    let _ = app.emit(
        "workspace-changed",
        WorkspaceChange {
            action: "renamed".to_string(),
            old: old_path.to_string_lossy().into_owned(),
            new: Some(entry.path.clone()),
        },
    );
    log::info!(
        "工作区重命名：{} → {}（改绑 {rebound} 个标签）",
        old_path.display(),
        new_path.display()
    );
    Ok(entry)
}

/// 工作区侧栏「删除」：原生确认框；有未保存改动的打开标签会先拦住；
/// 删除后广播事件让各窗口的侧栏刷新。
#[tauri::command]
async fn delete_workspace_entry(
    app: tauri::AppHandle,
    sessions: tauri::State<'_, Sessions>,
    root: String,
    path: String,
) -> Result<bool, String> {
    let root_path = workspace::absolute(Path::new(&root));
    let target = workspace::absolute(Path::new(&path));
    if !workspace::inside_root(&root_path, &target) {
        return Err("只能删除当前工作区里的项目".to_string());
    }
    // 打开中的标签若还有未保存改动，先拦住：删了磁盘文件之后保存会把它重新建出来，
    // 用户大概率不想看到这种「删了又回来」。
    let dirty = sessions
        .entries()
        .into_iter()
        .filter_map(|(label, doc_id, session)| {
            let current = session.watch_path()?;
            let affected = workspace::rebased(&target, &target, &current).is_some();
            (affected && session.is_dirty()).then(|| {
                log::warn!(
                    "拒绝删除：窗口={label} 标签={doc_id} 有未保存修改 {}",
                    current.display()
                );
                current.display().to_string()
            })
        })
        .next();
    if let Some(name) = dirty {
        return Err(format!(
            "「{}」还有未保存的修改，请先保存或关闭对应标签再删除",
            name.rsplit(['/', '\\']).next().unwrap_or(&name)
        ));
    }
    if !app.state::<RunMode>().self_test {
        let meta =
            std::fs::metadata(&target).map_err(|err| format!("找不到要删除的项目：{err}"))?;
        let is_dir = meta.is_dir();
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| target.display().to_string());
        let message = if is_dir {
            format!("删除文件夹「{name}」及其中所有内容？\n\n此操作不可撤销。")
        } else {
            format!("删除文件「{name}」？\n\n此操作不可撤销。")
        };
        let ok = app
            .dialog()
            .message(message)
            .title("删除")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "删除".to_string(),
                "取消".to_string(),
            ))
            .blocking_show();
        if !ok {
            return Ok(false);
        }
    }
    workspace::delete_entry(&target)?;
    let _ = app.emit(
        "workspace-changed",
        WorkspaceChange {
            action: "deleted".to_string(),
            old: target.to_string_lossy().into_owned(),
            new: None,
        },
    );
    log::info!("工作区删除：{}", target.display());
    Ok(true)
}

/// 工作区侧栏「在资源管理器中显示」。
#[tauri::command]
fn reveal_workspace_entry(path: String) -> Result<(), String> {
    link::reveal_path(&path)
}

/// 工作区全文搜索：递归扫描根目录下的 Markdown 文件，返回命中行与字节偏移。
#[tauri::command]
fn search_workspace(
    root: String,
    query: String,
    case_sensitive: bool,
) -> Result<workspace::SearchResult, String> {
    workspace::search(Path::new(&root), &query, case_sensitive)
}

/// 帮助 → 打开日志目录：反馈问题时用户要做的第一件事就是找到它。
///
/// 返回路径而不是只说「成功」——前端拿它弹一句「已打开：…」，用户下次也能自己找。
#[tauri::command]
fn open_logs(logs: tauri::State<'_, LogDir>) -> Result<String, String> {
    let dir = logs.0.clone().ok_or_else(|| "日志目录不可用".to_owned())?;
    link::open_path(&dir.to_string_lossy())?;
    Ok(dir.display().to_string())
}

/// 帮助 → 打开备份目录（崩溃副本）。目录不存在时先建出来，别让资源管理器报错。
#[tauri::command]
fn open_backups(app: tauri::AppHandle) -> Result<String, String> {
    let dir = backup::dir(&app).ok_or_else(|| "备份目录不可用".to_owned())?;
    link::open_path(&dir.to_string_lossy())?;
    Ok(dir.display().to_string())
}

/// 插入图片：选文件 → 复制到文档同级 `assets/` → 返回要写进源码的地址。
///
/// 复制而不是直接引用原路径，是因为用户多半从「下载」「桌面」里选图，绝对路径
/// 换机器或挪目录就断链。文档还没保存时没有「旁边」可放，只能退回绝对路径，
/// 由前端提示用户先保存再插图。
///
/// 返回 `Ok(None)` 表示用户取消了选择——前端什么都不做。
///
/// `path` 可选：正常菜单调用不传，走对话框；传入时直接用该文件——给端到端
/// 自检一条不弹窗也能走完整复制链路的注入点（与 `open_file` 同款）。
#[tauri::command]
async fn pick_image(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    doc_id: u64,
    path: Option<PathBuf>,
) -> Result<Option<String>, String> {
    let source = match path {
        Some(path) => path,
        None => {
            let picked = app
                .dialog()
                .file()
                .set_title("插入图片")
                .add_filter("图片", &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"])
                .blocking_pick_file();
            let Some(file) = picked else {
                return Ok(None);
            };
            file.into_path()
                .map_err(|_| "选中的图片路径无效".to_string())?
        }
    };
    let session = session_of(window.label(), doc_id, &sessions)?;
    let Some(document) = session.watch_path() else {
        log::info!("插入图片：文档未保存，写绝对路径 {}", source.display());
        return Ok(Some(source.display().to_string()));
    };
    let src = copy_to_assets(&source, &document)?;
    log::info!("插入图片：{} → {}", source.display(), src);
    Ok(Some(src))
}

/// 把图片复制到文档同级 `assets/`，返回写进 Markdown 的相对地址。
///
/// 重名不覆盖：`图.png` 已存在就试 `图-1.png`、`图-2.png`……覆盖会悄悄毁掉
/// 之前插入的那张图，而这在编辑器里完全看不出来。
fn copy_to_assets(source: &std::path::Path, document: &std::path::Path) -> Result<String, String> {
    let dir = document
        .parent()
        .ok_or_else(|| "文档没有所在目录，无法放置图片".to_string())?;
    let assets = dir.join("assets");
    std::fs::create_dir_all(&assets).map_err(|err| format!("建不了 assets 目录：{err}"))?;

    let stem = source
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("image");
    let ext = source
        .extension()
        .and_then(|name| name.to_str())
        .unwrap_or("png");
    let mut name = format!("{stem}.{ext}");
    let mut index = 1;
    while assets.join(&name).exists() {
        if index > 999 {
            return Err("assets 里同名图片太多，换个文件名再试".to_string());
        }
        name = format!("{stem}-{index}.{ext}");
        index += 1;
    }
    std::fs::copy(source, assets.join(&name)).map_err(|err| format!("复制图片失败：{err}"))?;
    // 相对地址一律用正斜杠：Markdown 链接里的反斜杠在别的平台上会失效
    Ok(format!("assets/{name}"))
}

/// 文件 → 导出 HTML：把当前文档渲染成一份可以单独打开的单文件网页。
///
/// 图片就地内联成 data URL（沿用 `image_data_url` 的目录围栏与 32 MiB 上限），
/// 所以导出件拷到别的机器上也不会缺图。**不做 PDF**：Tauri 2 没有跨平台打印
/// API，菜单里给的是「导出 HTML 后用浏览器打印」这条路。
///
/// 返回 `Ok(None)` 表示用户取消了保存对话框。
#[tauri::command]
async fn export_html(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    doc_id: u64,
) -> Result<Option<String>, String> {
    let session = session_of(window.label(), doc_id, &sessions)?;
    let (text, doc_path, _) = session.backup_payload();
    let stem = doc_path
        .as_ref()
        .and_then(|path| path.file_stem())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未命名".to_string());

    let mut dialog = app
        .dialog()
        .file()
        .set_title("导出 HTML")
        .add_filter("HTML", &["html"])
        .set_file_name(format!("{stem}.html"));
    // 默认落在文档旁边：导出的 HTML 与文档放一起，图片内联了但目录关系不丢
    if let Some(dir) = doc_path.as_ref().and_then(|path| path.parent()) {
        dialog = dialog.set_directory(dir);
    }
    let Some(target) = dialog.blocking_save_file() else {
        return Ok(None);
    };
    let target = target
        .into_path()
        .map_err(|_| "选中的路径无效".to_string())?;

    let parsed = mdview_markdown::MarkdownParser::gfm().parse(&text);
    let html = parsed.to_html(&text);
    let body = export::inline_images(&html, |url| image_data_url(&session, url));
    std::fs::write(&target, export::page(&stem, &body))
        .map_err(|err| format!("写入导出文件失败：{err}"))?;
    log::info!("导出 HTML：{}（窗口={}）", target.display(), window.label());
    Ok(Some(target.display().to_string()))
}

/// 崩溃副本：把当前脏文档落一份到配置目录。
///
/// 由前端每几秒问一次（内核里没有定时器的概念）。不脏就顺手**删掉**旧副本——
/// 「副本存在」等于「上次退出时还有没保存的内容」，保存之后必须自清理。
///
/// 自检模式下直接返回 false：自检会反复换文档，写出来的副本会污染下一次启动。
#[tauri::command]
async fn write_backup(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    doc_id: u64,
) -> Result<bool, String> {
    if app.state::<RunMode>().self_test {
        return Ok(false);
    }
    let session = session_of(window.label(), doc_id, &sessions)?;
    let (text, path, dirty) = session.backup_payload();
    let key = backup_key(window.label(), doc_id);
    if !dirty || text.is_empty() {
        backup::discard(&app, &key, path.as_deref());
        return Ok(false);
    }
    backup::save(&app, &key, path.as_deref(), &text)?;
    Ok(true)
}

/// 崩溃副本的存储 key：1 号标签沿用窗口标签（升级前的副本继续有效），
/// 其余标签带序号，同一窗口里多个未命名标签的副本不会互相覆盖。
fn backup_key(label: &str, doc_id: u64) -> String {
    if doc_id == 1 {
        label.to_string()
    } else {
        format!("{label}--{doc_id}")
    }
}

/// 启动时问一句：上次是不是崩了、有没有没保存的内容要恢复。
///
/// 多标签下窗口里可能有好几份副本（每个脏标签一份）：逐个问，恢复的每份
/// 都返回一个 `DocSnapshot`，前端加进标签栏。选丢弃就删掉副本。
/// 没有副本时返回空列表。
#[tauri::command]
async fn backup_recovery(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
) -> Result<Vec<DocSnapshot>, String> {
    if app.state::<RunMode>().self_test {
        return Ok(Vec::new());
    }
    let label = window.label().to_string();
    let pending = backup::pending_for_window(&app, &label);
    let mut restored = Vec::new();
    for (key, meta, text) in pending {
        let what = meta
            .path
            .clone()
            .unwrap_or_else(|| "未命名文档".to_string());
        let when = ago(meta.saved_at);
        log::info!("发现崩溃副本：{what}（{when}）");
        let restore = app
            .dialog()
            .message(format!(
                "{what}\n\n上次退出时还有未保存的内容（{when}的副本）。\n要恢复吗？"
            ))
            .title("恢复未保存的内容")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "恢复".to_string(),
                "丢弃".to_string(),
            ))
            .blocking_show();
        let path = meta.path.as_deref().map(PathBuf::from);
        if !restore {
            backup::discard(&app, &key, path.as_deref());
            log::info!("用户丢弃了崩溃副本：{what}");
            continue;
        }
        // 每个恢复的副本放进自己的新标签；不打断启动窗口里已有的文档。
        let session = Session::restored(&text, path.clone());
        let snap = session.snapshot();
        let doc_id = sessions.add(&label, session)?;
        backup::discard(&app, &key, path.as_deref());
        log::info!("已恢复崩溃副本：{what}（标签={doc_id}）");
        restored.push(DocSnapshot {
            doc_id,
            snapshot: snap,
        });
    }
    Ok(restored)
}

/// 把「多久以前」说成人话。不引时间库：只需要粗粒度，误差不影响判断。
fn ago(saved_at: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(saved_at);
    let secs = now.saturating_sub(saved_at);
    match secs {
        0..=59 => "刚才".to_string(),
        60..=3599 => format!("{} 分钟前", secs / 60),
        3600..=86_399 => format!("{} 小时前", secs / 3600),
        _ => format!("{} 天前", secs / 86_400),
    }
}

/// 文件 → 重新加载：把磁盘上的最新内容读回来，丢掉内存里的改动。
///
/// 只对已落盘的文档有意义；未命名文档没有磁盘来源，直接报错让前端提示，
/// 不要先弹「丢弃改动」再告诉用户没得载入。有未保存改动时和换文档一样先问一句。
#[tauri::command]
async fn reload_file(
    app: tauri::AppHandle,
    window: tauri::Window,
    sessions: tauri::State<'_, Sessions>,
    doc_id: u64,
) -> Result<Option<Snapshot>, String> {
    let session = session_of(window.label(), doc_id, &sessions)?;
    if session.watch_path().is_none() {
        return Err("当前文档尚未保存，没有可重新加载的磁盘内容".to_string());
    }
    if !ask_discard_session(&app, &session, "重新加载") {
        return Ok(None);
    }
    log::info!("重新加载（窗口={} 标签={doc_id}）", window.label());
    session.reload_file()
}

/// 新窗口标签序号。`main` 留给启动窗口，新开的一律 `doc-N`。
static WINDOW_SEQ: AtomicUsize = AtomicUsize::new(1);

fn next_window_label() -> String {
    format!("doc-{}", WINDOW_SEQ.fetch_add(1, Ordering::Relaxed))
}

/// 标题栏先按文件名给一个，页面 boot 后会经 bridge 改成「脏标记 + 文件名」。
fn window_title(path: Option<&std::path::Path>) -> String {
    path.and_then(|path| path.file_name())
        .and_then(|name| name.to_str())
        .map(|name| format!("{name} — mdview"))
        .unwrap_or_else(|| "未命名 — mdview".to_string())
}

/// 开一个新窗口，并给它配一份独立会话。
///
/// 会话必须先入注册表、再建窗口：页面 boot 会立刻 `invoke('snapshot')`，
/// 反过来的话那个 IPC 会找不到窗口对应的文档。
///
/// 窗口形态要与 `tauri.*.conf.json` 里的主窗口一致（Windows/Linux 自绘标题栏、
/// macOS 用 Overlay + 隐藏标题、Windows/macOS 带透明表层），否则新窗口会突然
/// 长出系统标题栏，或者因为 WebView2 的不透明白底把系统底材盖掉。
/// 几何交给 window-state 插件按标签恢复；没有记录时用主窗口同款 960×760。
fn create_window(
    app: &tauri::AppHandle,
    path: Option<PathBuf>,
) -> Result<tauri::WebviewWindow, String> {
    let label = next_window_label();
    let session = Session::open(path.clone())?;
    app.state::<Sessions>().insert(label.clone(), session);

    let url = tauri::WebviewUrl::App("index.html".into());
    let mut builder = tauri::WebviewWindowBuilder::new(app, label.clone(), url)
        .title(window_title(path.as_deref()))
        .inner_size(960.0, 760.0)
        .min_inner_size(680.0, 360.0)
        // 先隐藏、恢复完几何再露出来，和主窗口同一条路径
        .visible(false);
    #[cfg(target_os = "macos")]
    {
        builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            // 透明表层：NSVisualEffectView 垫在 contentView 后面，窗口不透明就看不见。
            .transparent(true);
    }
    #[cfg(target_os = "windows")]
    {
        // 透明表层给 Mica 让位：WebView2 默认是不透明白底，材质会被它盖住；
        // 而前端已经按 backdrop_kind 把 CSS 底层清空，窗口不透明就成了一块白板。
        builder = builder.decorations(false).transparent(true);
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        builder = builder.decorations(false);
    }

    let window = match builder.build() {
        Ok(window) => window,
        Err(err) => {
            // 窗口没建成，会话不能留在表里，否则 watcher 会一直盯着一份幽灵文档
            app.state::<Sessions>().remove(&label);
            return Err(format!("创建窗口失败：{err}"));
        }
    };
    // 与启动窗口走同一条材质路径；主题偏好由 backdrop 状态记住，避免闪亮色。
    {
        let backdrop = app.state::<backdrop::Backdrop>();
        let dark = backdrop.desired_dark();
        backdrop.apply(&window, dark);
    }
    if let Err(err) = window.show() {
        log::warn!("新窗口显示失败：{err}");
    }
    let _ = window.set_focus();

    if let Some(path) = &path
        && !app.state::<RunMode>().self_test
    {
        remember_recent(app, path);
    }
    log::info!("新建窗口：标签={label} 路径={:?}", path.as_deref());
    Ok(window)
}

/// 菜单动作只发给当前窗口。
///
/// 原生菜单是应用级的，如果 `app.emit` 广播，所有窗口都会执行同一条命令
/// （比如「撤销」在每个窗口各撤一次）。优先焦点窗口，退而求其次取任意一个。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn emit_menu_action(app: &tauri::AppHandle, action: &str) {
    let windows = app.webview_windows();
    let target = windows
        .values()
        .find(|window| window.is_focused().unwrap_or(false))
        .or_else(|| windows.values().next());
    if let Some(window) = target {
        let _ = window.emit("menu-action", action);
    }
}

/// 记一条最近打开，并让所有窗口与原生菜单同步。
///
/// 最近列表是应用级数据，多窗口下 A 窗口打开文件后 B 窗口的菜单也应立刻更新，
/// 所以额外广播一次 `recent-changed`，前端收到后重新 `recent_files`。
fn remember_recent(app: &tauri::AppHandle, path: &std::path::Path) {
    recent::remember(app, path);
    refresh_native_menu(app);
    let _ = app.emit("recent-changed", ());
}

/// 聚焦任意一个还活着的窗口。返回 false 表示一个窗口都没有。
fn focus_any_window(app: &tauri::AppHandle) -> bool {
    match app.webview_windows().values().next() {
        Some(window) => {
            let _ = window.set_focus();
            true
        }
        None => false,
    }
}

/// 文件 → 新建窗口。前端只发一条无参消息。
///
/// 必须是 async：同步命令在主线程执行，而 `WebviewWindowBuilder::build` 要等
/// 主线程的消息循环把 webview 建出来——在命令处理器里直接建窗会死锁。
/// 这里退回 async 线程池，再用 `run_on_main_thread` 把建窗动作排进主循环。
#[tauri::command]
async fn new_window(app: tauri::AppHandle) -> Result<(), String> {
    let handle = app.clone();
    app.run_on_main_thread(move || {
        if let Err(err) = create_window(&handle, None) {
            log::error!("新建窗口失败：{err}");
        }
    })
    .map_err(|err| format!("新建窗口失败：{err}"))
}

/// 保存对话框：只在「内核说没有路径」或用户主动另存为时调用。
///
/// 只负责要一个路径，**不写盘**——写盘、改绑路径、刷新指纹都在内核里，
/// 那里才有原子替换与冲突判定。取消返回 `None`，此时内核状态一动不动。
///
/// `suggested` 是对话框里的预填文件名（未命名文档给「未命名.md」）。
#[tauri::command]
async fn pick_save_path(app: tauri::AppHandle, suggested: Option<String>) -> Option<PathBuf> {
    let mut dialog = app
        .dialog()
        .file()
        .set_title("保存 Markdown 文件")
        .add_filter("Markdown", &["md", "markdown"]);
    if let Some(name) = suggested {
        dialog = dialog.set_file_name(name);
    }
    dialog.blocking_save_file()?.into_path().ok()
}

/// 前端据此决定显示自绘标题栏还是让位给系统标题栏。
/// 必须和 tauri.{windows,linux}.conf.json 的 `decorations` 保持一致。
#[tauri::command]
fn use_custom_titlebar() -> bool {
    !cfg!(target_os = "macos")
}

/// 从拖放 / 命令行参数里挑第一个能当文档打开的路径。
///
/// 只认存在的文件：拖进来的可能是文件夹或图片，交给 `open_file` 只会报错。
/// 扩展名比较不区分大小写，Windows 上 `.MD` 很常见。
fn first_markdown(paths: &[PathBuf]) -> Option<&PathBuf> {
    paths.iter().find(|path| {
        path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt")
                })
    })
}

/// 最近打开子菜单的 (菜单 id, 显示名)。id 与前端动作名一致（`recent:0`）。
///
/// 只放文件名：完整路径会把菜单撑得很宽；自绘菜单用 `title` 兜底，
/// 原生菜单没有悬停提示，宁可短一些。
fn recent_menu_entries(recents: &[String]) -> Vec<(String, String)> {
    recents
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let label = PathBuf::from(path)
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
                .unwrap_or_else(|| path.clone());
            (format!("recent:{index}"), label)
        })
        .collect()
}

/// 动态菜单 id 是否属于「最近打开」。
///
/// 原生菜单每次重建，`menu_action` 的静态表覆盖不到这些序号，只能在事件里
/// 现判。`recent:` 后面必须是数字，避免把将来的其它 `recent-*` 动作误吞。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn is_recent_menu_id(id: &str) -> bool {
    id == "recent-clear"
        || id
            .strip_prefix("recent:")
            .is_some_and(|index| index.parse::<usize>().is_ok())
}

/// 原生菜单里需要转给前端执行的动作 ID。
/// 只列自绘编辑器真正支持的动作；about / hide / quit / minimize 等由系统自己处理。
#[cfg(target_os = "macos")]
fn menu_action(id: &str) -> Option<&'static str> {
    Some(match id {
        "open-file" => "open-file",
        "open-folder" => "open-folder",
        "reload-file" => "reload-file",
        "save" => "save",
        "save-as" => "save-as",
        "export-html" => "export-html",
        "new-file" => "new-file",
        "new-tab" => "new-tab",
        "close-tab" => "close-tab",
        "next-tab" => "next-tab",
        "prev-tab" => "prev-tab",
        "new-window" => "new-window",
        "settings" => "settings",
        "undo" => "undo",
        "redo" => "redo",
        "bold" => "bold",
        "italic" => "italic",
        "strike" => "strike",
        "inline-code" => "inline-code",
        "insert-image" => "insert-image",
        "insert-link" => "insert-link",
        "insert-table" => "insert-table",
        "insert-hr" => "insert-hr",
        "insert-code" => "insert-code",
        "insert-quote" => "insert-quote",
        "insert-task" => "insert-task",
        "cut" => "cut",
        "copy" => "copy",
        "paste" => "paste",
        "select-all" => "select-all",
        "find" => "find",
        "replace" => "replace",
        "theme-system" => "theme-system",
        "theme-light" => "theme-light",
        "theme-dark" => "theme-dark",
        "skin-hyperos" => "skin-hyperos",
        "skin-macos" => "skin-macos",
        "mode-wysiwyg" => "mode-wysiwyg",
        "mode-reading" => "mode-reading",
        "mode-source" => "mode-source",
        "outline-prev" => "outline-prev",
        "outline-next" => "outline-next",
        "doc-start" => "doc-start",
        "doc-end" => "doc-end",
        "shortcuts" => "shortcuts",
        "open-logs" => "open-logs",
        "open-backups" => "open-backups",
        "update" => "update",
        "about" => "about",
        _ => return None,
    })
}

/// macOS 的系统菜单栏。故意不给自定义项设 accelerator：快捷键由 editor.ts 的
/// keydown 统一处理，两边都设会让「撤销」这类非幂等动作执行两次。
///
/// 最近打开列表是运行时数据，菜单只能在打开 / 另存为 / 清除后整棵重建；
/// 重建入口是 [`refresh_native_menu`]。
///
/// 函数本身不加 `cfg`：菜单 API 各桌面平台都有，留在编译单元里才能在
/// Windows 开发机上一起做类型检查（只在 macOS 调用）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn build_native_menu(
    app: &tauri::AppHandle,
    recents: &[String],
) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{AboutMetadata, MenuBuilder, MenuItem, SubmenuBuilder};

    let item =
        |id: &'static str, text: &'static str| MenuItem::with_id(app, id, text, true, None::<&str>);

    let app_menu = SubmenuBuilder::new(app, "mdview")
        .about(Some(AboutMetadata::default()))
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;

    // 最近打开：空表也要有一项占位，否则子菜单会变成空壳、点了没反应。
    let mut recent_builder = SubmenuBuilder::new(app, "最近打开");
    let entries = recent_menu_entries(recents);
    if entries.is_empty() {
        recent_builder = recent_builder.item(&MenuItem::with_id(
            app,
            "recent-empty",
            "（暂无）",
            false,
            None::<&str>,
        )?);
    } else {
        for (id, label) in entries {
            recent_builder =
                recent_builder.item(&MenuItem::with_id(app, id, label, true, None::<&str>)?);
        }
        recent_builder = recent_builder.separator().item(&MenuItem::with_id(
            app,
            "recent-clear",
            "清除记录",
            true,
            None::<&str>,
        )?);
    }
    let recent_menu = recent_builder.build()?;

    let file_menu = SubmenuBuilder::new(app, "文件")
        .item(&item("new-file", "新建")?)
        .item(&item("new-tab", "新建标签页")?)
        .item(&item("new-window", "新建窗口")?)
        .item(&item("open-file", "打开文件…")?)
        .item(&item("open-folder", "打开文件夹…")?)
        .item(&recent_menu)
        .separator()
        .item(&item("reload-file", "重新加载")?)
        .separator()
        .item(&item("save", "保存")?)
        .item(&item("save-as", "另存为…")?)
        .item(&item("export-html", "导出 HTML…")?)
        .separator()
        .item(&item("settings", "偏好设置…")?)
        .separator()
        .item(&item("close-tab", "关闭标签页")?)
        .close_window_with_text("关闭窗口")
        .build()?;

    let edit_menu = SubmenuBuilder::new(app, "编辑")
        .item(&item("undo", "撤销")?)
        .item(&item("redo", "重做")?)
        .separator()
        .item(&item("bold", "加粗")?)
        .item(&item("italic", "斜体")?)
        .item(&item("strike", "删除线")?)
        .item(&item("inline-code", "行内代码")?)
        .separator()
        .item(&item("cut", "剪切")?)
        .item(&item("copy", "复制")?)
        .item(&item("paste", "粘贴")?)
        .item(&item("select-all", "全选")?)
        .separator()
        .item(&item("find", "查找…")?)
        .item(&item("replace", "替换…")?)
        .build()?;

    let insert_menu = SubmenuBuilder::new(app, "插入")
        .item(&item("insert-image", "图片…")?)
        .item(&item("insert-link", "链接…")?)
        .separator()
        .item(&item("insert-table", "表格")?)
        .item(&item("insert-hr", "分隔线")?)
        .separator()
        .item(&item("insert-code", "代码块")?)
        .item(&item("insert-quote", "引用")?)
        .item(&item("insert-task", "任务列表")?)
        .build()?;

    let appearance_menu = SubmenuBuilder::new(app, "外观")
        .item(&item("skin-hyperos", "HyperOS 4.0")?)
        .item(&item("skin-macos", "macOS · Mica")?)
        .build()?;

    let theme_menu = SubmenuBuilder::new(app, "主题")
        .item(&item("theme-system", "跟随系统")?)
        .item(&item("theme-light", "亮色")?)
        .item(&item("theme-dark", "暗色")?)
        .build()?;

    // 外观与主题是正交的两条线（风格 / 明暗），各自一个子菜单。
    // macOS 上自绘标题栏是被 CSS 隐藏的，原生菜单是唯一入口——缺了这一项，
    // 皮肤切换在 macOS 上就完全点不到。
    let view_menu = SubmenuBuilder::new(app, "视图")
        .item(&appearance_menu)
        .item(&theme_menu)
        .separator()
        .item(&item("mode-wysiwyg", "所见即所得")?)
        .item(&item("mode-reading", "阅读视图")?)
        .item(&item("mode-source", "源码视图")?)
        .build()?;

    let go_menu = SubmenuBuilder::new(app, "转到")
        .item(&item("outline-prev", "上一个标题")?)
        .item(&item("outline-next", "下一个标题")?)
        .separator()
        .item(&item("doc-start", "文档开头")?)
        .item(&item("doc-end", "文档结尾")?)
        .separator()
        .item(&item("prev-tab", "上一个标签页")?)
        .item(&item("next-tab", "下一个标签页")?)
        .build()?;

    let window_menu = SubmenuBuilder::new(app, "窗口")
        .minimize()
        .maximize()
        .separator()
        .bring_all_to_front()
        .build()?;

    let help_menu = SubmenuBuilder::new(app, "帮助")
        .item(&item("shortcuts", "键盘快捷键")?)
        .separator()
        // 反馈入口：日志与崩溃副本都在配置目录里，用户不必自己翻 AppData
        .item(&item("open-logs", "打开日志目录")?)
        .item(&item("open-backups", "打开备份目录")?)
        .separator()
        .item(&item("update", "检查更新…")?)
        .separator()
        .item(&item("about", "关于")?)
        .build()?;

    MenuBuilder::new(app)
        .item(&app_menu)
        .item(&file_menu)
        .item(&edit_menu)
        .item(&insert_menu)
        .item(&view_menu)
        .item(&go_menu)
        .item(&window_menu)
        .item(&help_menu)
        .build()
}

struct RunMode {
    self_test: bool,
}

/// 启动时确定下来的日志目录（`init_logging_default` 的返回值——它可能已经
/// 从可执行文件同级回落到配置目录，重算一遍会拿到不一样的结果）。
struct LogDir(Option<PathBuf>);

/// 最近列表变了就整棵重建原生菜单。
///
/// 命令可能跑在非 UI 线程上，菜单必须在主线程构建/安装，统一投递过去。
/// 这里不加 `cfg`：Windows 上不会调用，但留在编译单元里才能一起做类型检查。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn rebuild_native_menu(app: &tauri::AppHandle) {
    let recents = recent::list(app);
    let handle = app.clone();
    if let Err(err) = app.run_on_main_thread(move || match build_native_menu(&handle, &recents) {
        Ok(menu) => {
            if let Err(err) = handle.set_menu(menu) {
                log::warn!("重建原生菜单失败：{err}");
            }
        }
        Err(err) => log::warn!("构建原生菜单失败：{err}"),
    }) {
        log::warn!("投递菜单重建失败：{err}");
    }
}

/// 调用点统一走这里；非 macOS 是空实现，不必到处写 `cfg`。
#[cfg(target_os = "macos")]
fn refresh_native_menu(app: &tauri::AppHandle) {
    rebuild_native_menu(app);
}

#[cfg(not(target_os = "macos"))]
fn refresh_native_menu(_app: &tauri::AppHandle) {}

fn main() {
    let mut path: Option<PathBuf> = None;
    let mut self_test = false;
    for arg in std::env::args().skip(1) {
        if arg == "--self-test" {
            self_test = true;
        } else if path.is_none() {
            path = Some(PathBuf::from(arg));
        }
    }

    let log_dir = mdview_app::init_logging_default().ok();
    log::info!(
        "启动 mdview-desktop v{} 日志目录={}{}",
        env!("CARGO_PKG_VERSION"),
        log_dir
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|| "<不可用>".into()),
        if self_test { "（自检模式）" } else { "" }
    );

    let start_path = path.clone();
    let session = Session::open(path).unwrap_or_else(|err| {
        log::error!("打开失败：{err}");
        eprintln!("打开失败：{err}");
        process::exit(1);
    });

    // 外部修改监听：起一个后台线程轮询所有窗口的 Watcher。命中的事件还要经
    // Session 用指纹二次确认（挡掉自己保存产生的事件），再 emit 给对应窗口。
    // 自检模式不开监听——自检样张是临时文件，且不应受外部事件干扰。
    // 线程每轮读每个会话的当前路径：打开文件后路径变了就重建 Watcher，
    // 否则会继续盯着旧文件。NotifyWatcher 的回调绑定构造时的路径，必须重建。

    let mut builder = tauri::Builder::default();

    // 单例插件必须第一个注册：它要在其它插件之前抢占实例锁。
    // 回调运行在「已经活着」的那个实例里，第二个实例已被引擎拦截并退出。
    builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
        // 有文件参数就新开一个窗口打开它——这是多窗口的核心：第二个实例不是
        // 把文件塞进现有窗口（那会顶掉用户正在编辑的文档），而是各窗口各一份会话。
        // 跳过 --self-test 这类开关，只认 Markdown 扩展名的路径。
        let paths: Vec<PathBuf> = args
            .iter()
            .filter(|arg| !arg.starts_with('-'))
            .map(PathBuf::from)
            .collect();
        let target = first_markdown(&paths).cloned();
        let handle = app.clone();
        // 窗口创建必须在主线程；回调线程由插件决定，统一投递。
        if let Err(err) = app.run_on_main_thread(move || {
            if let Some(path) = target {
                log::info!("单例收到打开请求：{}", path.display());
                if let Err(err) = create_window(&handle, Some(path)) {
                    log::error!("{err}");
                    focus_any_window(&handle);
                }
            } else if !focus_any_window(&handle) {
                // 所有窗口都关了（macOS 常见）：新开一个，不然没有任何界面
                if let Err(err) = create_window(&handle, None) {
                    log::error!("{err}");
                }
            }
        }) {
            log::error!("投递单例打开请求失败：{err}");
        }
    }));

    builder
        // 记住窗口的尺寸、位置、最大化与全屏，下次启动恢复。
        // 窗口在三份 tauri.*.conf.json 里都是 visible: false，显示交给 setup 里的
        // show()：插件在窗口创建时就恢复几何，setup 在它之后跑，所以是先摆好再露出来，
        // 不会先按 conf 的 960×760 闪一下再跳过去。
        // 只记这四项，不含 DECORATIONS（标题栏形态由 conf 单点决定，插件再覆盖一次
        // 就成了两个来源，Windows 上会同时长出原生标题栏与自绘标题栏），
        // 也不含 VISIBLE（可见性由 setup 决定，不让它有机会持久化成 false）。
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(
                    StateFlags::SIZE
                        | StateFlags::POSITION
                        | StateFlags::MAXIMIZED
                        | StateFlags::FULLSCREEN,
                )
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        // 更新：清单拉取与签名校验都在 Rust 侧，前端只调自定义命令。
        .plugin(tauri_plugin_updater::Builder::new().build())
        // 会话按窗口标签存；关窗守卫同理。启动窗口的会话在 setup 里登记。
        .manage(Sessions::default())
        .manage(CloseGuards::default())
        .manage(backdrop::Backdrop::default())
        .manage(RunMode { self_test })
        .manage(LogDir(log_dir.clone()))
        .manage(update::UpdateState::new())
        // 关窗守卫：有未保存改动就拦住，让前端问一句再放行。
        // 标题栏的 ×、Alt+F4、菜单里的「关闭窗口」最后都走这里，一处拦全部。
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                let app = window.app_handle();
                // swap 而不是 load：放行标志是**一次性**的。万一这次关闭后来没成
                // （比如被别的插件拦下），下一次关窗还得重新问，不能永久放开。
                if app
                    .state::<CloseGuards>()
                    .of(window.label())
                    .swap(false, Ordering::SeqCst)
                {
                    return;
                }
                // 会话缺失说明窗口正在销毁，直接放行，别拦成关不掉的窗口。
                // 前端就绪后即使后端暂未标脏也要先走一遍前端：源码视图的去抖
                // 编辑可能还在 textarea 里，只有同步之后才能可靠判断是否要问。
                let dirty = app.state::<Sessions>().any_dirty(window.label());
                let guards = app.state::<CloseGuards>();
                if !should_hold_close(&guards, window.label(), dirty) {
                    return;
                }
                api.prevent_close();
                let _ = window.emit("close-requested", ());
            }
            // 窗口真的销毁了：把会话与守卫从注册表摘掉，watcher 下一轮也会撤监听。
            WindowEvent::Destroyed => {
                let app = window.app_handle();
                app.state::<Sessions>().remove(window.label());
                app.state::<CloseGuards>().remove(window.label());
            }
            // 拖放打开：只在真正的 Drop 上发一次事件，落点/悬停只用来做视觉反馈。
            // 打开动作仍走前端 → `open_file` 命令，未保存改动的确认与菜单打开同一条路径。
            WindowEvent::DragDrop(DragDropEvent::Enter { paths, .. }) => {
                if window.app_handle().state::<RunMode>().self_test {
                    return;
                }
                let _ = window.emit(
                    "drop-hover",
                    first_markdown(paths).is_some() || paths.iter().any(|p| p.is_dir()),
                );
            }
            WindowEvent::DragDrop(DragDropEvent::Leave) => {
                let _ = window.emit("drop-hover", false);
            }
            WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
                let _ = window.emit("drop-hover", false);
                if window.app_handle().state::<RunMode>().self_test {
                    return;
                }
                // 文件优先：同时拖进来一个目录和一篇文章时，用户想要的是打开文章。
                if let Some(path) = first_markdown(paths) {
                    log::info!("拖放打开：{}", path.display());
                    let _ = window.emit("drop-open", path.to_string_lossy().to_string());
                    return;
                }
                // 没有可打开的文件才看目录：把它当工作区打开，侧栏列出里面的东西。
                if let Some(dir) = paths.iter().find(|p| p.is_dir()) {
                    log::info!("拖放打开文件夹：{}", dir.display());
                    let _ = window.emit("drop-folder", dir.to_string_lossy().to_string());
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            list_docs,
            snapshot,
            dispatch,
            recent_files,
            clear_recent_files,
            load_image,
            link::open_url,
            ready,
            selftest,
            open_file,
            open_folder,
            read_folder,
            create_workspace_file,
            create_workspace_folder,
            rename_workspace_entry,
            delete_workspace_entry,
            reveal_workspace_entry,
            search_workspace,
            reload_file,
            pick_image,
            write_backup,
            backup_recovery,
            export_html,
            open_logs,
            open_backups,
            new_file,
            close_tab,
            new_window,
            confirm_discard,
            close_guard_ready,
            force_close,
            pick_save_path,
            use_custom_titlebar,
            backdrop::backdrop_kind,
            backdrop::sync_backdrop,
            backdrop::set_backdrop_mode,
            update::check_update,
            update::download_update,
            update::cancel_update_download,
            update::install_update
        ])
        .setup(move |app| {
            // 启动窗口由 conf 创建，先给它登记会话，页面 boot 才查得到。
            app.state::<Sessions>().insert("main", session);

            // 窗口按 conf 以隐藏状态创建，插件在创建时就恢复了尺寸/位置/最大化，
            // 这里才让它露面——顺序反了就会看到窗口先小后大地跳一下。
            // 注意：这一步早于页面加载，所以可能有极短的白底；若将来要消掉，
            // 改成前端首帧后再 invoke 一个 show 命令即可。
            if let Some(window) = app.get_webview_window("main") {
                {
                    let backdrop = app.state::<backdrop::Backdrop>();
                    let dark = backdrop.desired_dark();
                    backdrop.apply(&window, dark);
                }
                window.show()?;
                let _ = window.set_focus();
            }

            // 启动时带文件参数（双击 .md 关联、命令行）：也算「最近打开」。
            // 自检模式不记，免得样张路径挤进用户的列表。
            if !self_test && let Some(path) = start_path.as_ref() {
                recent::remember(app.handle(), path);
            }

            // macOS：标题栏用系统装饰，菜单也用原生菜单栏；点击项转发给前端执行。
            #[cfg(target_os = "macos")]
            {
                let menu = build_native_menu(app.handle(), &recent::list(app.handle()))?;
                app.set_menu(menu)?;
                app.on_menu_event(|app, event| {
                    let id = event.id().as_ref();
                    // 最近打开是运行时生成的 id，静态动作表里没有，直接透传
                    if is_recent_menu_id(id) {
                        emit_menu_action(app, id);
                    } else if let Some(action) = menu_action(id) {
                        emit_menu_action(app, action);
                    }
                });
            }

            if self_test {
                return Ok(());
            }
            let handle = app.handle().clone();
            let sessions = app.state::<Sessions>().inner().clone();
            std::thread::spawn(move || watch_loop(handle, sessions));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("窗口启动失败")
        .run(|app, event| {
            // macOS：所有窗口关掉后应用不退出，点 Dock 图标会收到 Reopen，
            // 这时必须补一个窗口，否则「点开没反应」。
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } = event
                && !has_visible_windows
                && let Err(err) = create_window(app, None)
            {
                log::error!("重开窗口失败：{err}");
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_scoped_by_window_and_doc_id() {
        let sessions = Sessions::default();
        sessions.insert("main", Session::from_text("甲", None));
        sessions.insert("doc-1", Session::from_text("丁", None));

        let second = sessions
            .add("main", Session::from_text("乙", None))
            .expect("追加标签");
        let third = sessions
            .add("main", Session::from_text("丙", None))
            .expect("追加标签");
        assert_eq!((second, third), (2, 3), "标签序号从 2 开始递增");

        assert_eq!(sessions.get("main", 1).unwrap().snapshot().source, "甲");
        assert_eq!(sessions.get("main", 2).unwrap().snapshot().source, "乙");
        assert_eq!(sessions.get("main", 3).unwrap().snapshot().source, "丙");
        assert_eq!(sessions.get("doc-1", 1).unwrap().snapshot().source, "丁");
        assert!(
            sessions.get("doc-1", 2).is_none(),
            "别的窗口的标签号不能串到本窗口"
        );
        assert!(sessions.get("main", 99).is_none(), "不存在的标签拿不到会话");

        // 标签级脏状态互不影响：关一个脏标签不影响另一个的确认
        sessions.get("main", 2).unwrap().dispatch(Wire::InsertText {
            text: "未保存".into(),
        });
        assert!(!sessions.get("main", 1).unwrap().is_dirty());
        assert!(sessions.get("main", 2).unwrap().is_dirty());
        assert!(sessions.any_dirty("main"), "窗口里只要有一个脏标签就要拦");
        assert!(!sessions.any_dirty("doc-1"));

        // 关掉一个标签不能影响同窗口与别的窗口
        sessions.remove_doc("main", 2);
        assert!(sessions.get("main", 2).is_none());
        assert_eq!(sessions.count("main"), 2);
        assert_eq!(sessions.get("main", 3).unwrap().snapshot().source, "丙");
        assert_eq!(sessions.get("doc-1", 1).unwrap().snapshot().source, "丁");

        // 关窗后整组标签一起消失
        sessions.remove("doc-1");
        assert!(sessions.get("doc-1", 1).is_none());
        assert_eq!(sessions.get("main", 1).unwrap().snapshot().source, "甲");
    }

    /// 同一个文件在窗口里已经开着时，按路径能找到那个标签，避免重复打开。
    #[test]
    fn open_documents_can_be_found_by_path_in_a_window() {
        let sessions = Sessions::default();
        sessions.insert("main", Session::from_text("甲", Some(PathBuf::from("C:/docs/a.md"))));
        let id = sessions
            .add(
                "main",
                Session::from_text("乙", Some(PathBuf::from("C:/docs/b.md"))),
            )
            .unwrap();

        let (found_id, found) = sessions
            .find_by_path("main", Path::new("c:\\docs\\B.MD"))
            .expect("大小写与斜杠差异不应漏认");
        assert_eq!(found_id, id);
        assert_eq!(found.snapshot().source, "乙");
        assert!(sessions.find_by_path("main", Path::new("C:/docs/c.md")).is_none());
        assert!(
            sessions.find_by_path("doc-1", Path::new("C:/docs/a.md")).is_none(),
            "按窗口隔离：别的窗口开着同名文件不算"
        );
    }

    #[test]
    fn backup_keys_keep_doc_one_compatible_and_separate_other_tabs() {
        assert_eq!(backup_key("main", 1), "main");
        assert_eq!(backup_key("main", 2), "main--2");
        assert_eq!(backup_key("doc-1", 12), "doc-1--12");
        assert_ne!(backup_key("main", 2), backup_key("main", 3));
    }

    #[test]
    fn close_guards_are_per_window() {
        let guards = CloseGuards::default();
        guards.of("main").store(true, Ordering::SeqCst);
        assert!(guards.of("main").load(Ordering::SeqCst));
        assert!(
            !guards.of("doc-1").load(Ordering::SeqCst),
            "一个窗口的放行标志不能顺带放行别的窗口"
        );

        guards.remove("main");
        assert!(
            !guards.of("main").load(Ordering::SeqCst),
            "清除后重建的守卫必须是干净的一次性标志"
        );
    }

    #[test]
    fn clean_window_waits_for_source_sync_once_frontend_is_ready() {
        let guards = CloseGuards::default();
        assert!(
            !should_hold_close(&guards, "main", false),
            "前端还没接好时，干净窗口必须仍能直接关闭"
        );
        assert!(
            should_hold_close(&guards, "main", true),
            "无论前端是否就绪，已知的脏文档都要拦截"
        );

        guards.mark_frontend_ready("main");
        assert!(
            should_hold_close(&guards, "main", false),
            "前端接好后，要先同步 textarea 里尚未标脏的源码"
        );
        assert!(
            !should_hold_close(&guards, "doc-1", false),
            "一个窗口的就绪状态不能影响另一个窗口"
        );

        guards.remove("main");
        assert!(
            !should_hold_close(&guards, "main", false),
            "窗口销毁后不能留下旧的就绪状态"
        );
    }

    #[test]
    fn window_labels_are_unique_and_never_main() {
        let first = next_window_label();
        let second = next_window_label();
        assert_ne!(first, second);
        assert!(first.starts_with("doc-"));
        assert!(second.starts_with("doc-"));
        assert_ne!(first, "main", "main 永远留给启动窗口");
    }

    #[test]
    fn window_title_prefers_the_file_name() {
        assert_eq!(
            window_title(Some(std::path::Path::new("/a/b/稿.md"))),
            "稿.md — mdview"
        );
        assert_eq!(window_title(None), "未命名 — mdview");
    }

    #[test]
    fn recent_menu_entries_use_basenames_and_stable_ids() {
        let entries = recent_menu_entries(&[
            "/home/me/一.md".to_string(),
            "/home/me/子目录/二.md".to_string(),
        ]);
        assert_eq!(
            entries,
            vec![
                ("recent:0".to_string(), "一.md".to_string()),
                ("recent:1".to_string(), "二.md".to_string()),
            ]
        );
        assert!(recent_menu_entries(&[]).is_empty());
    }

    #[test]
    fn only_recent_menu_ids_are_recognised() {
        assert!(is_recent_menu_id("recent:0"));
        assert!(is_recent_menu_id("recent:12"));
        assert!(is_recent_menu_id("recent-clear"));
        // 占位项不是可点击动作；`recent:` 后面不是数字也不能吞
        assert!(!is_recent_menu_id("recent-empty"));
        assert!(!is_recent_menu_id("recent:"));
        assert!(!is_recent_menu_id("recent:x"));
        assert!(!is_recent_menu_id("open-file"));
    }

    #[test]
    fn first_markdown_skips_folders_and_other_files() {
        let dir = std::env::temp_dir().join(format!("mdview-drop-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let md = dir.join("说明.MD");
        let png = dir.join("图.png");
        std::fs::write(&md, "# 标题").expect("写测试文档失败");
        std::fs::write(&png, b"png").expect("写测试图片失败");

        assert_eq!(
            first_markdown(&[dir.clone(), png.clone(), md.clone()]),
            Some(&md),
            "文件夹与非 Markdown 文件应被跳过，扩展名大小写不敏感"
        );
        assert_eq!(first_markdown(&[]), None);
        assert_eq!(
            first_markdown(&[dir.join("不存在.md")]),
            None,
            "不存在的路径不算"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_to_assets_never_overwrites_and_returns_relative_path() {
        let dir = std::env::temp_dir().join(format!("mdview-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).expect("建测试目录失败");
        let source = dir.join("src").join("图.png");
        std::fs::write(&source, b"first").expect("写测试图片失败");
        let document = dir.join("doc.md");
        std::fs::write(&document, "").expect("写测试文档失败");

        let first = copy_to_assets(&source, &document).expect("首次复制应成功");
        assert_eq!(first, "assets/图.png", "相对地址要用正斜杠");

        std::fs::write(&source, b"second").expect("改写测试图片失败");
        let second = copy_to_assets(&source, &document).expect("再次复制应成功");
        assert_eq!(second, "assets/图-1.png", "重名必须改名，不能覆盖");
        assert_eq!(
            std::fs::read(dir.join("assets").join("图.png")).unwrap(),
            b"first",
            "之前那张图要原样保留——覆盖在编辑器里看不出来"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 导出的单文件 HTML：图片内联、代码高亮类在、相对路径不残留。
    ///
    /// 这条钉的是「导出件拷到别的机器上还完整」——图片一旦留相对路径，
    /// 换台机器就全是断链，而这在导出当下完全看不出来。
    #[test]
    fn exported_html_inlines_images_and_keeps_highlighting() {
        let dir = std::env::temp_dir().join(format!("mdview-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("assets").join("图.png"), b"png-bytes").unwrap();

        let session = Session::from_text(
            "# 标题\n\n![图](assets/图.png)\n\n```rust\nlet x = 1;\n```\n",
            Some(dir.join("doc.md")),
        );
        let (text, _, _) = session.backup_payload();
        let html = mdview_markdown::MarkdownParser::gfm()
            .parse(&text)
            .to_html(&text);
        let body = export::inline_images(&html, |url| image_data_url(&session, url));
        let page = export::page("doc", &body);

        assert!(page.starts_with("<!DOCTYPE html>"), "{page}");
        assert!(page.contains("data:image/png;base64,"), "图片必须内联");
        assert!(!page.contains("src=\"assets/图.png\""), "相对路径不能残留");
        assert!(page.contains("<h1"), "标题结构要保留");
        assert!(page.contains("tk-keyword"), "代码高亮类要跟着导出");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_data_url_is_read_from_document_dir() {
        let dir = std::env::temp_dir().join(format!("mdview-image-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let image = dir.join("a.png");
        std::fs::write(&image, b"png-bytes").expect("写测试图片失败");
        let session = Session::from_text("![图](a.png)", Some(dir.join("doc.md")));

        let data = image_data_url(&session, "a.png").expect("图片应能读取");
        assert!(data.starts_with("data:image/png;base64,"), "{data}");
        assert_eq!(image_data_url(&session, "../secret.png"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
