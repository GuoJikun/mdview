# mdview

一个 Rust 写内核的所见即所得 Markdown 编辑器：桌面端 `desktop/` 用 **winit + wgpu + cosmic-text / glyphon** 完全自绘 GPU 窗口，不依赖 Tauri、WebView 或 Node 工具链。

编辑始终等价于对源码的一次区间替换，视图只是源码的投影——不经过「富文本 → 再序列化」的 round-trip，因此不会丢表格对齐、定界符风格或转义符。

## 主要功能

- **三种视图**：所见即所得 / 阅读 / 源码（`Ctrl+1/2/3`）。所见即所得视图按整篇解析产出的 `spans + hidden` 排版，隐藏标记（`**`、`# `、`` ` `` 等）不进入显示文本，光标左右移动按停靠点跨过；同一视觉列保留多个停靠点的编辑语义与内核一致。源码视图保留独立的光标与行级缩进，写回走内核事务，撤销栈与所见即所得共用。
- **行内格式**：`Ctrl+B` 加粗、`Ctrl+I` 斜体、`Ctrl+Shift+X` 删除线、`Ctrl+E` 行内代码。没选中时插入「标记 + 占位文字」并整段选中，接着打字即替换；光标停在该格式的词里再按一次就取消，一步撤销回到原样。
- **插入**：「插入」菜单可加图片（`Ctrl+Shift+I`，复制到文档旁 `assets/`，重名自动改名）、链接（`Ctrl+K`）、表格、分隔线、代码块、引用与任务列表；块级元素由内核生成并保留原行尾符，光标落在能接着输入的位置。
- **查找替换**：`Ctrl+F` / `Ctrl+H`，支持区分大小写、全词、正则、保留大小写与只在选区内查找；正则替换支持 `$1` 捕获组，全部命中高亮，`Enter` / `Shift+Enter` 前后跳。
- **中文输入法**：`winit` IME 事件承接预编辑串，候选窗跟随光标，组合提交整段作为一次事务写入；组合期间挂起重解析与重绘。
- **表格**：GFM 表格渲染为真实网格并应用列对齐；表格内 `Tab` 跨格，状态栏工具条可增删行列、按当前列升序 / 降序排序（表头与分隔行不动，一步撤销）。`Tab` / `Shift+Tab` 同时负责列表层级的缩进与反缩进。
- **代码高亮**：围栏代码块按语言着色，覆盖 47 种语言与格式（Rust / JS / TS / Python / Go / C / C++ / Java / Kotlin / C# / Swift / PHP / Ruby / Lua / PowerShell / SQL / HTML / CSS / Shell / YAML / TOML / Dockerfile / Makefile / Nginx / diff 等）；完整 15 类 token 采用 GitHub 浅 / 深色配色，注释斜体、宏加粗、diff 增删行带底色；编辑态与阅读态共用同一套 token 与停靠点。
- **编码与行尾**：UTF-8（含 BOM）与 GBK / GB18030 都能打开；内核统一 UTF-8，保存按原编码写回。CRLF 文档打开时显示为 LF，保存时仍写回 CRLF。
- **工作区**：`Ctrl+Shift+O` 或直接拖入文件夹打开工作区，侧栏懒加载目录树：只列子目录与 `.md` / `.markdown` / `.txt`，跳过隐藏项与 `node_modules` / `target` / `dist` 等工程目录，目录在前文件在后。支持行内新建文件（自动补 `.md`）/ 文件夹、重命名（同步改绑已打开标签与最近打开）、删除确认（有未保存改动的打开文件先拦截）、在资源管理器中显示、刷新与收起，上次的工作区会记住。顶部搜索框支持全工作区全文搜索与 `Aa` 大小写开关，结果显示 `文件名:行号` 与预览，点击打开并跳到命中位置。
- **大纲侧栏**：按标题在排版后的真实位置随滚动同步高亮并自动滚动可见项，点击跳转到对应标题。
- **文件安全**：原子写入（同目录临时文件 + rename）、每 400ms 检测外部修改（只提示不自动重载）、关窗 / 关闭脏标签 / 重新加载脏文档前确认；每 5 秒备份未保存内容，崩溃或强制结束后启动时询问恢复或丢弃；偏好里可开启自动保存。
- **导出**：「文件 → 导出 HTML…」把当前文档存成自带样式的单文件 HTML，相对路径图片就地内联为 data URL，双击即开。
- **多标签**：一个窗口可打开多篇文档，标签栏显示文件名与未保存圆点，支持 `Ctrl+T` 新建、`Ctrl+W` 关闭、`Ctrl+Tab` / `Ctrl+Shift+Tab` 切换，中键关闭；每个标签的撤销栈、光标、脏标记与崩溃副本各自独立，同一路径不会重复开标签。
- **打开方式**：菜单、`Ctrl+O`、拖入文件、最近打开（最多 10 条）都走同一条打开路径；默认替换当前标签的文档。
- **图片与链接**：相对路径图片限制在文档所在目录内；独立成段的图片按真实文件像素解码成 GPU 纹理渲染（PNG / JPEG / GIF / WebP），文件改动后自动重新解码。`Ctrl/Cmd+Click`（阅读视图单击）打开 `http(s)` / `mailto` 外链；raw HTML 一律降级为文本。
- **状态栏**：块数、字数、停靠点、当前列、修订号、编码与提示；光标在表格内时出现行列操作与排序工具条。
- **偏好设置**：`Ctrl+,` 调整正文字体、字号、正文宽度、Tab 缩进宽度、启动视图与自动保存，改完即时生效并持久化；主题支持跟随系统 / 亮色 / 暗色；Windows 11 自动启用 Mica、macOS 启用 vibrancy 原生半透明底材（透明画布 + 玻璃化标题栏 / 标签栏），Windows 10 / Linux 或接口失败时回退纯色。
- **日志**：启动时初始化运行日志，按 1 MB × 5 滚动落盘到程序同级 `logs/`（不可写时回落用户目录），`error.log` 单独记录错误；文件打开 / 保存 / 导出 / 重载、工作区操作、窗口与单实例、外部修改、恢复与备份等关键事件都会写入日志。
- **帮助**：`F1` / `Ctrl+/` 打开由菜单表生成的快捷键一览；帮助菜单可直接打开日志目录、备份目录与配置目录，另有关于弹窗。
- **无头模式**：`--snap` 离屏渲染出 PNG 截图，`--selftest` 跑端到端自检，都不需要打开窗口。

## 开发

### 环境

- Rust 1.90+（edition 2024）
- 可用的图形驱动（wgpu 后端）与系统字体

不需要 Node、pnpm、WebView 或 Tauri 系统依赖。

### 运行

```bash
cargo run                           # 启动自绘桌面端（空文档）
cargo run -- path/to/file.md        # 打开指定文件
cargo run -- --selftest             # 端到端自检

# 无头截图
cargo run -- --scene demo --size 1200x820 --scale 1 --snap gpu-demo.png
cargo run -- --size 900x600 --snap shot.png path/to/file.md
```

根 `Cargo.toml` 的 `default-members` 是 `desktop`，所以在仓库根直接 `cargo run` 即可；也可以进 `desktop/` 再运行。

### 常用命令

```bash
cargo check -p mdview-gpu                    # 检查桌面端
cargo test -p mdview-gpu -- --test-threads=1 # 桌面端测试（headless GPU 用例需串行）
cargo test -p core -p markdown -p app -p support   # 内核 crate 测试
cargo run -p cli -- <file> layout            # 停靠点表：列 / byte / 字符
cargo run -p cli -- <file> spans             # 逐块投影，⟦⟧ 内为折叠标记
cargo run -p cli -- <file> preview           # 生成可交互的验证页
```

### 打包

安装 `cargo-packager` 后在仓库根目录运行：

```bash
cargo install cargo-packager --version 0.11.8 --locked   # 首次
cargo packager --release                                 # 当前平台默认格式
cargo packager --release --formats nsis                  # Windows 安装包
```

产物输出到 `dist/`：Windows 为 NSIS 安装包，macOS 为 `.app` / `.dmg`，Linux 为 `.deb` / `.AppImage`。配置见 [`Packager.toml`](Packager.toml)。

### 目录

```
desktop/      当前桌面端（mdview-gpu）：winit + wgpu 自绘窗口、cosmic-text 排版、编辑交互、文件与工作区
crates/       Rust 内核：core / markdown / app / support / cli
design/       图标等设计素材
```

当前实现的细节与已知边界见 [`desktop/README.md`](desktop/README.md)。

## 文档

- [`PLAN.md`](PLAN.md) — 架构、硬约束与开发进度，接手前先读
- [`desktop/README.md`](desktop/README.md) — 自绘桌面端实现细节、运行参数与已知边界
- [`CHANGELOG.md`](CHANGELOG.md) — 发布说明

## 许可

MIT OR Apache-2.0，任选其一。全文见 [LICENSE-MIT](LICENSE-MIT) 与 [LICENSE-APACHE](LICENSE-APACHE)。
