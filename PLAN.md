# PLAN.md — mdview 开发计划与执行进度

> 最后更新：2026-12-31
> 适用对象：接手本项目的 AI 或开发者。**本文自包含**，读完即可继续，不需要任何历史对话。
> 当前桌面端为 `desktop/`（crate `mdview-gpu`）：winit + wgpu + cosmic-text / glyphon 完全自绘，**不依赖 Tauri、WebView、Node 或 Vue**。每次有实质进展请同步更新第 5 节进度、第 6 节边界与第 9 节命令。

---

## 1. 项目目标

做一个 Typora 式的**所见即所得** Markdown 编辑器，解析器必须纯 Rust。

一句话架构：**Rust 持有 rope 文本、解析结果与排版停靠点，自绘 GPU 窗口只负责投影与输入采集**。

明确不做的路线：`解析 → 富文本 → 序列化回 Markdown`。这条路会在 round-trip 中丢失表格对齐、定界符风格（`*` vs `_`）、转义符和列表缩进。Typora 的历史 bug 大多源于此。

正确的心智模型：**每次编辑都等价于对源码的一次区间替换，视图只是源码的投影**。结构可以变化，文本字节保持不变。

---

## 2. 硬约束（违反必出 bug，先读这节）

1. **三段坐标**：`display ↔ byte（解析层）↔ char（ropey）`。`core` 的 `Range<usize>` 一律是 char index，`markdown` 层一律是源码 byte offset。边界必须走 `Document::byte_to_char` / `char_to_byte`；中文文档的坐标错位全部出在漏换算。
2. **Revision 校验**：异步结果回传时比对 Revision，不符直接丢弃。
3. **隐藏标记 = 差集**：`hidden = 块区间 − 所有可见片段区间`。**不能**从 `End` 事件读取闭合定界符。
4. **`End` 事件区间覆盖整个容器**（`End(Strong)` 的 range 是 `**加粗**` 全段），不是闭合 token。
5. **`Event::Code` 的区间包含反引号**，必须按定界符长度内缩，否则 `` `x` `` 差集为空、反引号不会隐藏。
6. **`SoftBreak` / `HardBreak` 不能进隐藏集**，否则段落内换行消失、排版塌成一行。
7. **解析必须针对整篇**，不能逐块独立解析——逐块会丢引用式链接（实测整篇 3 个 Link → 逐块 0 个）。切块只用于划分事件归属。
8. **撤销存 `Transaction` 的逆操作**，不存文档快照。
9. **隐藏标记始终不进入所见即所得显示文本**：`**`、`# `、`- `、表格竖线、代码围栏等由 `spans` 投影折叠；光标左右移动按停靠点 ±1 跨过，不靠「进入块就展开源码」。
10. **IME**：组合开始到结束之间挂起重解析与重绘，只绘制预编辑串；组合提交整段作为一次事务落盘。取消组合必须给内核发 `CompositionCancel`，失焦也要自己收尾，否则 `composing` 永久挂起、之后所有输入被静默吞掉。
11. **至少要有一个块**：`split_blocks` 在「整篇为空」或「以空行结尾」时补一个零长块。否则空文档没有停靠点、在末尾回车后光标只能贴在上一段行尾。
12. **纵向移动基于视觉行，横向移动基于停靠点**：视觉行、行高、软换行由 cosmic-text 排版层（`span_layout.rs` / `doc.rs`）决定；`ArrowUp/Down`、`Home/End` 基于视觉行，左右移动与点选走内核停靠点表。两套坐标的分界线就是这条。
13. **不能让光标停在视觉上看不见的位置**：同一视觉列上的多个停靠点只有编辑语义确实不同且用户能区分时才保留。块首折叠标记左侧没有可见文字，其「标记之前」不产生停靠点，见 `Layout::build` 的 `has_visible`。
14. **空段落必须被空行夹在中间**：块只能由非空行组成，文档中间的等待输入的空段落只能写成三行空行（`split_blocks` 的 `collect_blank_paragraphs`）。只留一行空行，敲下第一个字符时文字会粘到隔壁块上。
15. **拖动选区时要夹进视口并自动滚动**：落点探针不能压在标题栏、状态栏或侧栏区域上，否则点选/拖选会得到错误偏移；拖到正文上下边缘时按固定步长自动滚动。
16. **文件与工作区安全**：写盘走「同目录临时文件 + 原子替换」；工作区操作先做词法 normalize + `within_root` / `inside_root` containment 检查；删除目录递归、符号链接只删链接；重命名后同步改绑已打开标签、指纹与最近列表；有未保存改动的打开文档删除前先拦截；外部修改只提示不自动重载。
17. **工作区与搜索规则**：目录懒加载且只读一层；只列 `.md` / `.markdown` / `.txt` 与子目录，过滤 `.` 开头项与 `node_modules` / `target` / `dist` 等工程目录，单层上限 1000 项并标截断；全文搜索字面量匹配、每行首个命中、200 命中 / 2000 文件 / 深度 16 / 单文件 8 MiB 上限，跳过隐藏项、工程目录与符号链接。
18. **同步滚动按真实坐标判定**：大纲当前节与侧栏滚动按标题排版后的实际位置计算，不用滚动百分比估算。
19. **多窗口与单实例**：每个窗口独立持有 `State` / `WindowGpu`，窗口事件按 `WindowId` 分发；`should_exit` 只代表本窗口关闭，根事件循环移除窗口，最后一个窗口关闭才退出；单实例用配置目录下的进程文件锁 `instance.lock` + 请求目录 `instance-requests/`，后启动进程把按自身 cwd 转成绝对路径的参数写进请求文件后退出，主实例轮询取走（带路径新开窗口、无路径聚焦活动窗口）；共享偏好由各窗口按字段合并写 `config.txt`，主窗口位置 / 大小 / 最大化由 `plugins/window_state.rs` 单独缓存到 `window-state.txt`，避免多窗口互相覆盖。
20. **原生底材与透明画布**：Windows 透明窗口必须用 DX12 `DxgiFromVisual` DirectComposition 交换链 + `PreMultiplied` alpha + `with_no_redirection_bitmap(true)`（默认 HWND 交换链只支持 Opaque，GDI 重定向表面会盖住 Mica）；macOS 用透明窗口 + Metal `PostMultiplied` surface。只有底材真的生效（`State::native_backdrop`）才把清屏色设为透明并玻璃化标题栏，底材不可用时必须回退不透明纯色，不能露出未着色的空白窗口。
21. **滚动只重画场景**：排版结果按 `LayoutKey`（文档 id/revision、模式、明暗、字体字号、宽度、路径）缓存，`ensure_layout` 只在输入变化时重建；滚动、选区、悬停只走 `paint_scene`。文档 TextDraw 共享 `Arc<Buffer>`，界面文案字形走 `UiTextCache`，不要把整篇重建排版或深拷贝 Buffer 塞进每帧重绘。
22. **输入只重建脏块**：`rebuild_layout` 把当前块的源码切片与样式输入作为键查 `BlockCache`，未变块复用块内坐标缓存并按新 `block_y` 偏移拼装，只对改动块跑 cosmic-text；样式/宽度/模式变化时清空块缓存。自绘桌面端用 `AppState::open_without_frames`，不要再为每次输入生成逐块 HTML 帧或 `diff_frames`。

---

## 3. 技术选型（已实测，不要重新调研）

判据只有一个：**是否提供每个事件对应的精确源码字节区间，以及自绘文字排版能否保持停靠点映射**。

| 库 / crate | 用途 | 关键数据 |
|---|---|---|
| `pulldown-cmark 0.13.6` | **编辑态主引擎** | 纯 Rust 零依赖，`into_offset_iter()` 给 byte range；165KB / 2000 段全量解析 **1.58ms**（release），200KB 探针 2.30ms |
| `ropey 1.x` | 文本存储 | 2.0 仍是 beta，用 1.x |
| `winit 0.30` | 窗口 / 事件 | 无边框窗口，自绘标题栏、拖动、边缘缩放、最大化；IME 与拖放事件 |
| `wgpu 30` | GPU 渲染 | 圆角矩形 SDF 实例化管线、文本图集管线、图片纹理管线 |
| `cosmic-text 0.19` / `glyphon 0.12` | 文本排版与绘制 | 字体回退、CJK、断行、字形图集；平台字体初始化显式绑定系统已安装的 SansSerif / Monospace / Serif 字体族；按 `spans` 构建 Buffer |
| `ratex-parser` / `ratex-layout` / `ratex-render 0.1.16` | 数学公式排版与栅格化 | 纯 Rust、无 JS / WebView / DOM；解析 TeX、输出 DisplayList 并内嵌 KaTeX 字体渲染透明 PNG；光标聚焦公式时切换为源码编辑（Typora 式） |
| `encoding_rs 0.8` | 编码读写 | 严格 UTF-8（含 BOM）优先，失败退 GB18030，按原编码写回 |
| `arboard` / `rfd` / `image` / `regex` | 剪贴板 / 文件对话框 / 图片解码 / 查找替换 | 全部纯 Rust 或系统 API |

**已排除**：`tree-sitter-md`（非纯 Rust，C grammar；全量 135ms / 增量 128ms 仅 1.1x）、`markdown-rs`（73ms 太慢；`Position::offset` 实测是 byte 但文档写 character）、`GPUI`（2026 年仍无内置文本输入组件）、Tauri / WebView 外壳（当前路线完全自绘，不引入 WebView 与前端工具链）。

**性能结论**：分块增量在 Markdown 文档规模下**没有收益**（200KB 整篇 2.30ms vs 逐块 2.36ms）。一律全量重解析；排版层基于内容缓存与增量重排，渲染层缓存场景与 GPU 缓冲。

---

## 4. 工程结构

### 4.1 Rust crate

```
crates/
  core/      领域层：Document(ropey) / Transaction / History / Anchor / Selection
             不依赖 GUI、文件系统、时钟
  markdown/  解析与投影：split / project / block / sourcemap / layout / preview / export / highlight
  support/   运行期基础设施：logging（滚动落盘）/ error（AppError）/ text（编码）/ fs（原子写与文本读写）
  app/       状态机：AppState / Message / update / Effect + ports trait / find（查找替换）/ workspace（工作区模型与搜索）
  ui/        通用自绘组件：几何 Rect·Insets / 主题色板 / Canvas trait / Div·Button·Input·Checkbox·Select·Range·Kbd·Chip 元素 / Row·Column·Header·Nav·Dialog 布局 / Flexbox 子集（使用方法见 crates/ui/README.md）
  cli/       无头入口（二进制名 mdview），验证内核链路
desktop/     自绘桌面端（crate mdview-gpu）：窗口、GPU 渲染、排版、交互、桌面状态与界面
```

依赖方向：`cli → app → markdown → core`，`app → support`，`desktop → app / markdown / support / ui`。**`core` 不得依赖 `markdown`**。

> 注意：`core` 包名与 sysroot 的 `core` 同名，不能使用会展开 `::core::...` 的派生宏；`CoreError` 手写 `Display` / `Error`。直接依赖 `core` 的 crate 也要留意派生宏展开冲突。

`markdown` 内部：
- `split.rs`：按空行切块（围栏感知，去尾部换行）
- `project.rs`：单次全篇解析，事件按 `range.start` 二分归属块，产 `Block { spans, hidden }`
- `block.rs`：`Span { kind, byte, text, style }`、`align()`（投影文本 ↔ 源码字节）、`to_html()`、表格结构
- `sourcemap.rs`：byte ↔ 块
- `layout.rs`：视觉布局，产停靠点表
- `preview.rs`：生成可交互 HTML 验证页
- `export.rs`：单文件 HTML 导出（明暗样式 + 相对路径图片内联）
- `highlight/`：47 种语言 / 格式的轻量词法着色

### 4.2 桌面端 `desktop/src`

| 文件 / 目录 | 职责 |
|---|---|
| `main.rs` | 仅入口：模块声明、参数解析、日志初始化、`--snap` / `--selftest` / 正常运行分派 |
| `platform.rs` | 日志目录初始化、外链 / 目录 / 资源管理器打开等系统调用 |
| `backdrop.rs` | 原生半透明底材：Windows 11 Mica / macOS vibrancy，不可用时返回失败由绘制层回退纯色 |
| `model.rs` | 桌面端共享类型：`Mode` / `Prefs` / `Doc`（`AppState` 包装）/ 确认框状态 / `AppEvent` 等 |
| `menu.rs` | 菜单模型与 `menu_items`（含快捷键文案） |
| `geometry.rs` | 应用几何：复用 `ui::Rect`，提供 `Geom` / `geom` 与列号计算 |
| `state/mod.rs` | `State` 字段与核心方法（布局重建、Toast、持久化同步、外部修改、自动备份、恢复） |
| `state/files.rs` | 打开 / 保存 / 另存 / 重新加载 / 导出 / 插入图片 / 标签生命周期 |
| `state/workspace_ops.rs` | 工作区目录树、搜索、行内新建 / 重命名 / 删除 |
| `state/find.rs` | 查找栏开关、命中跳转、替换单个 / 全部、选区查找（算法在 `app::find`） |
| `state/edit_ops.rs` | 回车 / 退格 / Tab / 表格 / 行内格式 / 插入块 / 剪贴板 |
| `state/view.rs` | 滚动、大纲同步、命中测试、词范围、光标可见 |
| `ui/mod.rs` | `Painter` / `UiHits` / `FindHits` 等界面绘制基础设施，实现 `ui::Canvas` 并导出各绘制函数 |
| `ui/scene/` | `paint_scene` 主场景与裁剪几何辅助（chrome / sidebar / document / overlays），复用 `ui` crate 的组件与布局 |
| `ui/findbar.rs`、`ui/menu.rs`、`ui/dialogs/`、`ui/empty.rs` | 查找栏 / 菜单弹层 / 弹窗 / 空状态绘制，统一复用 `ui` crate 的 `Div` / `Button` / `Input` / `Row` / `Dialog` 等 |
| `shell/mod.rs` | 多窗口根 `App`、`WindowApp` 字段、`ApplicationHandler` 路由、单实例轮询、`run_application` |
| `shell/window.rs` | 单窗口创建 / 重绘 / 周期任务 / 配置与窗口状态持久化 / 动作分发 |
| `shell/events.rs` | 窗口事件、鼠标、滚轮、IME |
| `shell/keyboard.rs` | 键盘快捷键、光标移动、行首行尾 |
| `scenes.rs` | 无头场景与测试夹具（读取 `tests/fixtures`） |
| `snapshot.rs` | `--snap` 离屏渲染与 PNG 输出 |
| `selftest.rs` | `--selftest` 端到端自检 |
| `doc.rs` | 文档 / 排版类型、字符级显示↔源码映射、caret 几何与点击命中 |
| `span_layout.rs` | 以 `mdview-markdown` 的 `Block.spans` 为唯一投影来源构建 cosmic-text Buffer，维护逐字符映射；处理隐藏标记、图片原子、任务复选框、代码 token、表格网格 |
| `render.rs` | wgpu 形状 / 文本 / 图片管线与场景缓存 |
| `edit.rs` | 源码视图缩进、表格与旧纯函数（自检仍用） |
| `images.rs` | 图片路径解析、解码与缓存 |
| `persist.rs` | 偏好 / 最近打开 / 工作区 / 崩溃备份持久化（纯文本，无额外序列化依赖） |
| `theme.rs` | 重导出 `ui` crate 的明暗主题色板与颜色工具（sRGB → 线性） |
| `plugins/single_instance.rs` | 单实例文件锁与本地请求目录（跨进程打开文件 / 聚焦窗口） |
| `plugins/window_state.rs` | 主窗口位置 / 大小 / 最大化缓存（独立 `window-state.txt`，原子写入与夹紧校验） |

### 4.3 渲染与排版流

1. `desktop` 把键盘 / 鼠标 / IME 转成 `app::Message`，`AppState` 更新 `Document` 并重新解析整篇；
2. `markdown` 产出每块 `spans` 与被折叠的 `hidden`；
3. `span_layout` 按 `spans` 生成 cosmic-text Buffer，同时维护 `display byte ↔ source byte` 与 glyph 位置；
4. `paint_scene` 把文本、圆角矩形、线段、图片纹理写入场景，`render` 上传 GPU 绘制；
5. 点击 / 拖选反向由 glyph 命中 → 显示偏移 → 源码 byte → 内核 `Click` / `SetCaret` / `Select` 吸附到停靠点。

---

## 5. 核心模型：停靠点表

这是整个编辑器的地基，改动前务必理解。

`Block` 的视觉宽度与字节宽度不等：`**加粗**` 视觉 2 列、字节 8。且 byte 0..2 与 8..10 在视觉上不存在。所以光标不能用 byte 定位。

`Layout` 产出**停靠点表**：

```
源码   ** 加 粗 **
byte   0  2  5  8  10
视觉   0  0  1  2  2
```

**关键性质：同一视觉列可以有多个停靠点**。视觉 0 对应 byte 0（标记内）与 byte 2（文字前）。

- 光标左右移动 = 停靠点序号 ±1。跨过标记时视觉列不变（用户看不到跳动），但 byte 从标记前跳到标记后，标记因此**永远不会被停进**。
- 两种重力 `Gravity::{Upstream, Downstream}`：`Upstream` 贴住左词末尾（点击定位），`Downstream` 越过标记（键盘右移）。块首连续标记左侧无可见文本，`Upstream` 也必须越过，否则光标落到块外。
- 段模型 `Visible`（宽=字符数，边界走 `align()` 反查）/ `Atom`（宽 1：Image、Rule、TaskMarker、Break）/ `Collapsed`（宽 0：hidden）。
- `DocumentLayout` 把各块串联，全局停靠点索引 = 块基址 + 块内序号，跨块移动直接 `+1`，块间空行不产生停靠点。
- `Selection { anchor, head }` 用全局停靠点索引；`byte_range()` 跨块时**包含块间空行**，否则复制粘贴会把两段粘连。

---

## 6. 已完成进度

### 窗口与外壳

- winit 无边框窗口、自绘 30px 标题栏、拖动 / 边缘缩放 / 最大化、Windows / macOS 阴影；
- 原生半透明底材：Windows 11 Mica / macOS vibrancy；Windows 透明窗口走 DX12 DirectComposition + PreMultiplied alpha + 无重定向位图，底材生效时正文画布透明、标题栏 / 标签栏叠 92% 主题底色玻璃层；主题或系统明暗切换时重挂材质，Windows 10 / Linux 或接口失败时回退不透明纯色；
- 多窗口与单实例：`文件 → 新建窗口` / `Ctrl+Shift+N` 创建独立窗口（各自标签、编辑状态与 GPU 表面，级联偏移）；关闭当前窗口不影响其它窗口，最后一个关闭才退出；主窗口位置 / 尺寸 / 最大化状态持久化恢复；单实例文件锁 + 请求目录，第二实例带文件时在主实例新窗口打开、不带文件聚焦已有窗口；
- 标题栏菜单（文件 / 编辑 / 插入 / 视图 / 转到 / 帮助）与二级子菜单（最近打开 / 主题）；
- 多标签栏、232px 侧栏（上方工作区、下方大纲）、29px 状态栏、查找替换浮层、偏好设置 / 快捷键 / 关于 / 确认弹窗、Toast 3 秒自动收起；
- 文档纵向滚动条：浅 / 深主题专用色板，悬停加深并显示轨道底，支持点击轨道居中跳转、按住滑块拖动（14px 命中轨道避开右侧窗口缩放边），滚动时同步大纲高亮；
- 明暗主题（跟随系统 / 亮色 / 暗色），偏好设置与主题、最近打开、工作区、窗口尺寸持久化；
- 运行日志落盘：启动时初始化滚动日志（同级 `logs/mdview.log` + `error.log`，各 1 MB × 5），帮助菜单可打开日志目录；关键文件 / 工作区 / 窗口 / 单实例 / 恢复事件写入日志；
- 无头 `--snap` PNG 截图与 `--selftest` 端到端自检。

### 编辑内核与渲染

- 整篇解析 `spans + hidden` + 字符级停靠点表，隐藏标记不进入显示文本；
- 标题层级、粗体 / 斜体 / 下划线 / 删除线 / 行内代码 / 链接（含 `<u>` / `<ins>` 等常见内联 HTML 语义标签与装饰线自绘）、列表 / 有序编号 / 任务复选框 / 嵌套缩进、引用、代码块（背景、语言标签、语法着色）、GFM 表格真实网格与列对齐、分隔线；
- 独立成段图片按真实文件像素绘制（GPU 纹理管线、相对路径限制在文档目录内、文件改动自动重载）；图片块是原子节点，光标进入画聚焦描边、Backspace/Delete 整段删除、方向键跳过；
- 点击 / 拖选 / Shift 扩选 / 双击选词 / 拖到边缘自动滚动，上下移动保持期望列，视觉行 Home/End，PageUp/PageDown；
- 输入、IME、回车 / Shift+Enter、Tab、Backspace/Delete、撤销 / 重做、复制剪切走内核 `Message`；富文本剪贴板复制同时写 `text/html`，粘贴把网页 / Word 的 HTML 转回 Markdown（`app::clipboard`）；菜单支持 F10 / 方向键 / Enter 导航，弹窗与确认框有 Tab 焦点陷阱；弹窗统一复用 `ui` crate 的 `Dialog` / `Div` / `Row` / `Column` / `Button` / `Select` / `Range` / `Checkbox` / `Kbd` 公共组件；通过 AccessKit 暴露自绘界面语义树与动作；数学公式用纯 Rust 引擎 RaTeX 排版并栅格化为透明 PNG（行内按占位字符精确排版、块级居中、非法公式回退源码），未聚焦显示渲染结果，聚焦进入公式则切换为 Typora 式源码编辑以便精确修改分式 / 上下标；公式图片与普通图片走共享 GPU 图集合批绘制，后台解码限并发并分帧上传，内容寻址的公式 PNG 不再反复探测磁盘变化；脚注引用显示 `[n]`，远程 http(s) 图片后台下载到配置目录 `images/` 缓存（按内容嗅探格式读取，不依赖扩展名；下载失败记入会话黑名单不反复重试，成功才触发重排）；
- 块类型感知回车（列表续号 / 引用延续 / 表格加行 / 空项退出）、整对摘标记与容器收起、段末 Delete 接段、行级缩进与列表层级、表格内 Tab 跨格、行内格式、插入图片 / 链接 / 块级元素、表格增删行列与排序；跨块选区删除 / 替换按块清理被触碰或删空的配对标记，不留下孤立语法；表格删行后光标回到正确数据行；补行内图片混排、表格边缘、跨块选区、源码 / WYSIWYG 切换回归用例；
- 源码视图独立光标与行级缩进，写回走 `Edit` / `ReplaceSource`，与所见即所得共用撤销栈；
- 滚动 / 选区 / 悬停只重画场景，不重建排版：排版按 `LayoutKey` 缓存，`ensure_layout` 只在文档、模式、主题、字体、宽度变化时重建；文档 Buffer 用 `Arc` 共享，界面文案字形进 `UiTextCache`，大幅降低滚动开销；
- 输入只重建改动块：`BlockCache` 按块源码缓存块内排版，未改动块直接复用 Buffer / 映射并按新位置偏移拼装，改动块才重新 shape；桌面端通过 `AppState::open_without_frames` 跳过旧式逐块 HTML 帧与 Patch 差集；
- 查找 / 替换（大小写、全词、正则、保留大小写、仅选区、`$1` 捕获组、命中高亮与滚动定位）。

### 文件、数据安全与工作区

- 打开文件 / 文件夹 / 保存 / 另存为 / 重新加载 / 关闭标签 / 导出单文件 HTML（相对路径图片内联）；
- UTF-8 / UTF-8 BOM / GB18030 读写并保留原编码；CRLF 文档保存保持 CRLF；原子写入；
- 拖放打开文件或文件夹；关窗、关闭脏标签、重载脏文档前确认；未保存文档每 5 秒崩溃备份并启动询问恢复 / 丢弃；可选自动保存；每 400ms 外部修改检测（只提示不重载）；
- 工作区懒加载目录树与新建文件 / 文件夹、行内重命名（改绑标签 / 最近列表）、删除确认（脏文档拦截）、在资源管理器中显示、刷新、收起；全文搜索与命中跳转；操作按钮与搜索开关带悬停提示、文件树右键菜单、按文件名过滤与目录行缓存；

---

## 7. 当前边界

- 图片只对「独立成段的 `![alt](src)`」做像素渲染；段落中间、列表 / 表格单元格内的行内混排图片仍按 alt 文本显示；SVG / data URL 不渲染，远程 `http(s)` 图片依赖系统 `curl` 下载到配置目录 `images/` 缓存，失败或无 `curl` 时回退 alt 文本；数学公式由纯 Rust 引擎 RaTeX 解析并栅格化为透明 PNG（缓存于配置目录 `images/math-*.png`，支持行内基线对齐与块级居中），不支持或非法公式回退源码文本；脚注引用显示 `[n]` 编号、定义按较小字号展示；
- 工作区侧栏操作按钮与工具提示、右键菜单、文件名过滤已补齐，全文搜索仍无扩展名 / 路径过滤；
- 查找正则基于 `regex`，不支持环视断言（`(?=)` / `(?<=)`）；
- 尚未支持皮肤（HyperOS 4.0 / macOS · Mica 两套风格，当前只有明暗主题）、应用内更新检查、i18n 文案表；原生半透明底材 Windows 只挂 Mica（Windows 10 回退纯色，不挂 Acrylic），Linux 回退纯色；多窗口只持久化主窗口位置 / 尺寸 / 最大化状态，重启不会恢复全部窗口，崩溃副本只在首个窗口提示恢复；
- 尚未支持菜单项助记符（Alt+字母）与菜单悬停高亮；当前通过 `F10` 或点击打开菜单后用方向键导航；
- 点击大纲后高亮钉住项未做（尾部标题受最大滚动位置限制时会回到上一项）。

---

## 8. 下一步（按推荐顺序）

1. 皮肤、应用内更新、i18n 文案表等外壳能力补齐。
2. 完善打包签名（Windows Authenticode、macOS Developer ID 公证）与更新分发。

---

## 9. 命令速查

```bash
# 仓库根，默认成员即 desktop
cargo run                                   # 启动自绘桌面端（空文档）
cargo run -- path/to/file.md                # 打开指定文件
cargo run -- --selftest                     # 端到端自检
cargo run -- --scene workspace --size 1200x820 --scale 1 --snap shot.png
cargo run -- --size 900x600 --snap shot.png path/to/file.md   # 截真实文件

cargo fmt --all
cargo check -p mdview-gpu
cargo test -p mdview-gpu -- --test-threads=1
cargo test -p core -p markdown -p app -p support

# 打包（产物输出到 dist/）
cargo packager --release
cargo packager --release --formats nsis

# 无头内核调试（二进制名 mdview）
cargo run -p cli -- demo
cargo run -p cli -- demo edit
cargo run -p cli -- <file> outline|stats|blocks|spans|layout|preview|html
```

文件对话框、配置目录（`%APPDATA%\mdview` / macOS Application Support / `$XDG_CONFIG_HOME/mdview`）与崩溃备份目录 `backups/` 均由 `desktop` 直接管理；运行日志按 `support::logging` 约定写到可执行文件同级 `logs/`（同级不可写时回落用户目录），测试与无头场景可通过 `MDVIEW_CONFIG_DIR` 隔离配置目录。

---

## 10. 文件地图

| 功能 | 位置 |
|---|---|
| 停靠点表 / 视觉布局 | `crates/markdown/src/layout.rs` |
| 整篇投影、隐藏区间、表格结构 | `crates/markdown/src/project.rs`、`block.rs` |
| 代码块词法着色 | `crates/markdown/src/highlight/` |
| 编辑状态机与消息 | `crates/app/src/state.rs` |
| 文本、事务、撤销 | `crates/core/src/document.rs`、`transaction.rs` |
| 原子写、外部监听、端口 | `crates/app/src/ports.rs`、`crates/support/src/fs.rs` |
| 日志、错误、编码、文件 I/O | `crates/support/src/logging.rs`、`error.rs`、`text.rs`、`fs.rs` |
| 窗口外壳 / 状态 / 界面绘制 | `desktop/src/shell/`、`desktop/src/state/`、`desktop/src/ui/` |
| 停靠点排版与映射 | `desktop/src/span_layout.rs`、`doc.rs` |
| GPU 管线 | `desktop/src/render.rs` |
| 原生底材与透明 surface | `desktop/src/backdrop.rs`、`desktop/src/render/window.rs`、`desktop/src/ui/scene/mod.rs` |
| 工作区与全文搜索 | `crates/app/src/workspace.rs`（界面在 `desktop/src/state/workspace_ops.rs`、`ui/scene.rs`） |
| 持久化与崩溃备份 | `desktop/src/persist.rs` |
| 命令行入口 | `crates/cli/src/main.rs` |

---

## 11. 协作约定

- 回复、注释、提交信息、文档更新均使用**简体中文**；提交遵循 Conventional Commits（如 `feat(desktop): ...`、`fix(desktop): ...`）。
- 改完至少跑 `cargo fmt -p mdview-gpu`（必要时 `cargo fmt --all`）、`cargo check -p mdview-gpu` 与 `cargo run -p mdview-gpu -- --selftest`；涉及内核时跑对应 crate 测试。
- 不引入不必要的新依赖；改动保持与模块结构、命名、风格一致。
- 每次有实质进展同步更新本文第 6 节、第 7 节与 `desktop/README.md`；用户可见变化同步写入 `CHANGELOG.md`。
