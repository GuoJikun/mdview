# mdview-gpu（完全自绘 GPU 窗口）

用 **winit 0.30 + wgpu 30 + cosmic-text 0.19 / glyphon 0.12** 完全自绘的 mdview 桌面端原生窗口，不依赖 Tauri、Rune，也不嵌入 WebView。

## 技术栈

- 窗口 / 事件：`winit`（无边框窗口，自绘标题栏，自己处理拖动、边缘缩放、最大化；Windows 启用 `with_undecorated_shadow(true)`、`with_no_redirection_bitmap(true)` 与透明窗口，macOS 启用 `with_has_shadow(true)` 与透明窗口获得系统窗口阴影与底材通道）
- GPU：`wgpu`（圆角矩形 SDF 实例化管线 + glyphon 文本管线；Windows 走 DX12 `DxgiFromVisual` DirectComposition 交换链 + `PreMultiplied` alpha，macOS 走 Metal `PostMultiplied` 透明 surface）
- 原生半透明底材：`window-vibrancy` 挂 Windows 11 Mica / macOS vibrancy（`desktop/src/backdrop.rs`）；底材不可用（Windows 10、Linux、接口失败）时自动回退不透明纯色
- 文本排版：`cosmic-text` / `glyphon`（字体回退、CJK、断行、字形图集；启动时按平台已安装字体显式绑定 SansSerif / Monospace / Serif，Windows 优先 Microsoft YaHei UI / Cascadia Code / SimSun，避免逐字形回退混用不同字体导致错位）
- 数学公式排版与编辑：纯 Rust 引擎 RaTeX（`ratex-parser` / `ratex-layout` / `ratex-render`，内嵌 KaTeX 字体），解析 TeX 后按行内基线 / 块级居中栅格化为透明 PNG 并缓存到配置目录 `images/math-*.png`；未聚焦显示渲染结果，光标进入公式后切换为 Typora 式源码编辑，光标与选区按源码字符精确定位
- 剪贴板：`arboard`；系统文件对话框：`rfd`
- Markdown 解析与状态机：复用工作区内核 `crates/markdown`（`pulldown-cmark` 整篇解析产出 `spans + hidden`）、`crates/app`（`AppState` / `Message`）、`crates/core`（`Document` / `Transaction`）

## 当前实现

### 自绘界面

- 30px 标题栏：Logo、文件 / 编辑 / 插入 / 视图 / 转到 / 帮助菜单、居中标题、最小化 / 最大化 / 关闭按钮（悬停高亮，关闭按钮红底白叉）
- 多标签栏（多标签时出现）、232px 侧栏（上方工作区：文件夹树懒加载展开 / 新建文件与文件夹 / 重命名 / 删除确认 / 在资源管理器中显示 / 刷新 / 收起、工作区全文搜索含大小写开关与结果跳转；下方大纲随滚动同步高亮并自动滚动可见项）、空文档卡片
- 文档纵向滚动条：浅 / 深主题专用滑块色（悬停 / 拖动加深、显示轨道底），支持点击轨道居中跳转和拖动滑块滚动；14px 命中轨道避开右侧窗口缩放边
- 底部 29px 等宽状态栏（块 / 字数 / 停靠点 / 列 / 修订号 / 编码 / 提示）；光标在表格里时出现「行+ 行− 列+ 列− ↑ ↓」工具条
- 右上角浮动查找替换栏（`Aa` / `ab` / `.*` / 保留大小写 / 仅选区；正则替换支持 `$1` 捕获组、`m` 多行语义）
- 菜单弹层与二级子菜单（最近打开 / 主题）、偏好设置 / 快捷键 / 关于弹窗、通用确认框、Toast（约 3 秒自动收起）
- 明暗主题（跟随系统 / 亮色 / 暗色，色板定义在 `desktop/src/theme.rs`）；原生半透明底材生效时正文画布透明透出系统材质，标题栏 / 标签栏叠 92% 主题底色玻璃层，主题与系统明暗变化时重挂 Mica / vibrancy
- 偏好设置：正文字体、字号、正文宽度、Tab 宽度、启动视图、自动保存；与主题、最近打开、工作区、窗口尺寸一起持久化到配置目录（`%APPDATA%\mdview` / macOS Application Support / `$XDG_CONFIG_HOME/mdview`）
- 运行日志：启动时通过 `support::init_logging_default` 初始化滚动日志（程序同级 `logs/`，不可写时回落用户目录；`mdview.log` 与 `error.log` 各按 1 MB × 5 滚动），帮助菜单提供「打开日志目录」；启动 / 自检 / 窗口创建关闭 / 单实例请求 / 文件打开保存导出重载 / 工作区增删改 / 图片插入 / 外部修改 / 崩溃恢复与自动保存错误均落盘
- 渲染性能：排版按文档 id / revision、模式、主题、字体字号与宽度缓存，滚动 / 选区 / 悬停只重画场景；可见文档文本共享 `Arc<Buffer>`，界面文案字形由 `UiTextCache` 复用，避免每帧重排；输入时 `BlockCache` 只重建源码变化块，未改块复用并按新位置偏移，桌面端跳过旧式逐块 HTML 帧生成
- 无头渲染：`--snap` 走离屏 wgpu 纹理，不创建窗口也能出 PNG
- 模块结构：`main.rs` 仅保留入口；`state/` 放桌面状态与文件 / 工作区 / 查找 / 编辑 / 视图动作；`ui/` 放自绘界面（主场景、菜单、查找栏、弹窗、空状态），通用元素与布局放在独立 crate `crates/ui`（`Div` / `Button` / `Input` / `Checkbox` / `Select` / `Range` / `Kbd` / `Chip` 与 `Row` / `Column` / `Header` / `Nav` / `Dialog`，以及 HTML Flexbox 子集 `Flex`）；`shell/` 放多窗口外壳、事件与键盘；文件读写编码、HTML 导出、工作区模型、查找替换算法分别复用 `crates/support`、`crates/markdown`、`crates/app`

### 自研所见即所得编辑器（核心）

遵循「源码是唯一真值」模型，**直接复用工作区里的纯 Rust 内核 crate**（`core` / `markdown` / `support` / `app`），使用同一套字符级投影与停靠点表：

- 文本、撤销与状态机走 `app::AppState` / `core::Document`：rope 文本、`Transaction` 逆操作撤销、`Selection` 按全局停靠点索引；
- 解析走 `markdown::parse`：整篇 `pulldown-cmark` 投影出每块的可见 `spans` 与被折叠的 `hidden` 区间；渲染层（`span_layout.rs`）按 `spans` 生成 cosmic-text Buffer 并维护逐字符的「显示 byte ↔ 源码 byte」映射；
- **隐藏标记始终不进入显示文本**（`**`、`# `、`- `、表格竖线、代码围栏等），光标左右移动按停靠点 ±1 自动跨过被折叠的标记；同一视觉列可保留多个停靠点（标记内 / 文字前），语义与内核状态机一致；
- 块造型：
  - 标题字号层级、粗体 / 斜体 / 下划线（`<u>` / `<ins>` 等内联 HTML 标签）/ 删除线 / 行内代码 / 链接；文字装饰由布局结果自绘在正文之上
  - 列表项目符号、有序编号、任务列表复选框、嵌套缩进
  - 引用左侧竖线与弱化文字
  - 数学公式：`$...$` 行内公式与 `$$...$$` 块级公式接入 RaTeX 排版（分式、根号、积分上下限、矩阵等），以透明 PNG 覆盖在文本流占位符上（零宽无字形占位，不挤占字形图集）；聚焦公式切换为 Typora 式源码编辑，离开后恢复渲染；非法公式自动回退源码显示；公式图片与其他图片走共享 GPU 图集合批绘制，后台解码限并发并分帧上传；
  - 代码块等宽字体 + 背景 + 语言标签 + **轻量语法着色**（完整 15 类 token 的 GitHub 浅 / 深色配色：注释斜体、宏加粗、diff 增删行带底色，覆盖 Rust、JS/TS、Python、Go、C 系、Java/Kotlin/C#/Swift、Shell、SQL、JSON、YAML/TOML、HTML/CSS、Lua、Ruby 系、diff 等）
  - GFM 表格真实网格（表头底色、单元格边框、行内格式、按 `:---:` / `---:` 应用列对齐）
  - 独立成段的图片按真实文件像素渲染（`image` 解码 + GPU 纹理管线，PNG / JPEG / GIF / WebP；相对路径限制在文档所在目录内，文件改动后自动重新解码；按正文宽度等比缩放，不放大超过原尺寸）。图片块在所见即所得里是**原子**：光标进入时仍显示图片并画聚焦描边（不展开源码），Backspace / Delete 整段删除图片，方向键跳到前后块，插入其它按键不写进隐藏源码；改路径 / alt 到源码视图（`Ctrl+3`）
  - 分隔线
- 编辑语义全部交给 `app` 的 `Message → update`：块类型感知回车（列表续号 / 引用延续 / 表格加行 / 空项退出）、退格/Delete 整对摘标记与容器收起、段末 Delete 接段、`Tab` / `Shift+Tab` 行级缩进与列表层级（普通段落宽度取偏好里的 Tab 宽度）、表格内 `Tab` 跨格、行内格式 `Ctrl+B/I/E` / `Ctrl+Shift+X`、插入图片/链接/块级元素、表格增删行列与排序；
- 渲染层（`span_layout.rs` + `doc.rs`）基于 cosmic-text 的 `Buffer / LayoutRun / LayoutGlyph` 从 `spans` 排版并维护逐字符映射（软换行按视觉行取字形区间）：
  - 点击：屏幕坐标 → glyph 命中 → 显示偏移 → 源码 byte → 交给内核 `Click` 吸附到最近停靠点；拖选 / Shift 扩选 / 双击选词走内核 `SetCaret` / `Select`；拖选到正文上下边缘自动滚动
  - 上下左右 / Home / End（按视觉行，软换行后不再跳到整段两端）/ PageUp / PageDown；上下移动保持期望列
  - 选区高亮与查找命中共用逐字符映射，按源码 byte 区间切到对应 glyph
  - 输入、回车 / Shift+Enter、Tab、Backspace、Delete、撤销 / 重做走内核 `Message`；剪贴板 `Copy/Cut` 由内核产出文本
  - 查找 / 替换（正则、大小写、全词、保留大小写、选区范围、命中高亮与滚动定位、`$1` 捕获组；替换走内核 `Edit` 事务）
  - 源码视图保留独立的光标与行级缩进操作，文字写回内核 `Edit` / `ReplaceSource`，撤销与所见即所得共用同一撤销栈
- 输入法：`winit` IME 事件（预编辑串绘制在光标处 + 候选窗跟随 `set_ime_cursor_area`，提交写入文档）
- 三种视图：`Ctrl+1` 所见即所得、`Ctrl+2` 阅读（窄 60px、字号 +1、1.95 行高、无状态栏）、`Ctrl+3` 源码（全宽等宽）

### 文件、数据安全与快捷键

- 打开文件 / 打开文件夹 / 保存 / 另存为 / 重新加载 / 关闭标签页 / 导出 HTML（自带样式单文件，相对路径图片就地内联为 data URL）
- 多窗口与单实例：`文件 → 新建窗口` / `Ctrl+Shift+N` 打开独立窗口（各窗口拥有自己的标签、编辑状态与 GPU 表面，新窗口按当前位置级联偏移）；关窗只关当前窗口，最后一个窗口关闭才退出；第一个窗口恢复上次的位置 / 尺寸 / 最大化状态（新窗口不抢恢复提示，几何缓存由 `plugins/window_state.rs` 单独存到 `window-state.txt`）；单实例用配置目录下的进程文件锁 `instance.lock` 与请求目录 `instance-requests/` 实现——第二个进程带文件参数时让主实例新开窗口打开它，不带参数时聚焦已有窗口，随后自身退出
- 工作区管理：懒加载目录树（只列 `.md` / `.markdown` / `.txt` 与子目录，过滤隐藏项与工程目录）、新建文件（自动补 `.md`）/ 文件夹、行内重命名（同步改绑已打开标签与最近列表）、删除确认（脏文档先拦截）、在资源管理器中显示、全工作区全文搜索（大小写开关、180ms 防抖、命中字节跳转）
- UTF-8 / UTF-8 BOM / GB18030 读取；按原编码原子写入（临时文件 + rename）
- 打开时把 CRLF / CR 规范化为 LF，保存时按原文件行尾写回（CRLF 文档仍保持 CRLF）
- 拖放打开：拖入 `.md/.markdown/.txt` 文件或文件夹，正文区出现落点提示
- 未保存确认：关窗、关闭脏标签、重新加载脏文档都先弹确认框（保存并关闭 / 不保存 / 取消），保存未命名文档时走另存为
- 自动保存（偏好里开关，默认关，每 5 秒静默写回原文件）；崩溃备份（每 5 秒把脏文档备份到配置目录 `backups/`，启动时发现副本就询问恢复 / 丢弃）；外部修改监听（每 400ms 比对磁盘指纹，只提示不自动重载，保存后自动更新指纹）
- 链接：Ctrl/Cmd+Click（阅读视图单击）用系统默认程序打开 `http(s)` / `mailto` 外链；插入菜单支持图片（`Ctrl+Shift+I`，复制到文档同级 `assets/` 并自动改名，未保存文档退回绝对路径）、链接（`Ctrl+K`）、表格、分隔线、代码块、引用、任务列表
- 快捷键：`Ctrl+N` / `Ctrl+T` / `Ctrl+Shift+N` / `Ctrl+O` / `Ctrl+Shift+O` / `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+W` / `Ctrl+R` / `Ctrl+F` / `Ctrl+H` / `Ctrl+Z` / `Ctrl+Y` / `Ctrl+A` / `Ctrl+B` / `Ctrl+I` / `Ctrl+Shift+I` / `Ctrl+E` / `Ctrl+K`、`Ctrl+1/2/3`、`Ctrl+,`、`Ctrl+/`、`F1`、`Ctrl+Home/End`、`Ctrl+Tab`、`Tab` / `Shift+Tab`

## 运行

在仓库根运行（workspace 的 `default-members` 就是 `desktop`）：

```bash
cargo run                         # 启动窗口（空文档）
cargo run -- path/to/file.md      # 打开指定文件
```

也可以进入 `desktop/` 后运行同样的命令。

无头截图：

```bash
cargo run -- --scene demo --size 1200x820 --scale 1 --snap gpu-demo.png
cargo run -- --size 900x600 --snap shot.png path/to/file.md   # 直接截某个真实文件
```

场景：`empty`、`demo`、`dark`、`reading`、`source`、`find`、`menu`、`submenu`、`tabs`、`workspace`、`settings`、`shortcuts`、`about`、`table`、`code`、`mid`、`low`。

自检（命中测试 / 展开 / 编辑撤销 / 查找替换 / 源码布局 / 持久化 / 崩溃备份 / 外部修改 / 智能编辑 / 表格操作 / 链接识别 / 代码着色 / 图片布局与纹理像素采样 / 视觉行 / 工作区树与全文搜索 / 原生底材透明场景与 surface alpha 模式）：

```bash
cargo run -- --selftest
```

## 已知边界

- 图片只对「独立成段的 `![alt](src)`」做像素渲染；段落中间、列表 / 表格单元格内的行内混排图片仍按 alt 文本显示；SVG / data URL 不渲染（退回 alt 文本）；远程 `http(s)` 图片由系统 `curl` 下载到配置目录 `images/` 缓存（按内容嗅探格式解码，不依赖扩展名），失败时回退 alt 文本并在本次会话内不再重试（避免滚动时反复重排）；数学公式由纯 Rust 引擎 RaTeX 排版并栅格化为透明 PNG（缓存于配置目录 `images/math-*.png`，支持行内基线对齐与块级居中），聚焦时切换为 Typora 式源码编辑以精确修改分式 / 上下标，非法公式回退源码文本；脚注引用显示 `[n]` 编号；
- 工作区侧栏的目录行操作按钮以简洁文字（新 / 夹 / 改 / 显 / 删）呈现，带悬停提示与右键菜单；
- 查找正则基于 Rust `regex`，不支持环视断言（`(?=)` / `(?<=)`）；
- 尚未支持皮肤（HyperOS 4.0 / macOS · Mica 两套风格，当前只有明暗主题）、应用内更新检查、i18n 文案表、打包配置；原生半透明底材 Windows 只挂 Mica（Windows 10 回退纯色，不挂 Acrylic），Linux 回退纯色；多窗口只持久化主窗口的位置 / 尺寸 / 最大化状态，重启不会恢复全部窗口，崩溃副本只在首个窗口提示恢复；
- 尚未支持菜单项助记符（Alt+字母）与菜单悬停高亮；当前通过 `F10` 或点击打开菜单后用方向键导航；
- 点击大纲后高亮钉住项未做（尾部标题受最大滚动位置限制时会回到上一项）。
