# mdview × Rune

这是 `rune` 分支上的独立实验：用 Rune（OpenCode Desktop 的原生 GPU UI 框架）按 mdview Web 前端（Vue 外壳 + `app.css`）的界面与交互重新实现 mdview。

- 不依赖 mdview 主 workspace，单独一个 `[workspace]`
- Rune pin 在 `dev` 的 `69838344718e28d85cd114b9b295ff3e97c401f1`（git 依赖）
- 使用 `rune-kit` 的 `Markdown`（CommonMark + GFM 表格、代码高亮）与 `TextArea` / `TextEdit`
- 界面按 mdview 的 CSS 令牌逐项复刻：30px 标题栏 / 菜单弹层、多标签栏、232px 大纲侧栏、纯白（或 GitHub 深色）正文区、底部 29px 等宽状态栏、右上角浮动查找替换栏、模态弹窗与空文档卡片

## 界面

- **标题栏**：用 `App::titlebar` 自绘 30px 标题栏并替换原生标题栏（保留 Windows 缩放边缘 / Aero Snap / 系统菜单，可拖动、双击最大化），带 Logo、文件 / 编辑 / 插入 / 选择 / 视图 / 转到 / 帮助七个下拉菜单、居中「文件名 — mdview」、右侧最小化 / 最大化 / 关闭按钮；完整菜单项、快捷键标注、勾选标记、二级子菜单（最近打开 / 外观 / 主题）
- **原生文件对话框**：启用 Rune 的 `native-file-dialog` feature，打开 / 另存 / 打开文件夹 / 插图均走系统对话框
- **标签栏**：只在多于一个标签时出现，活动标签白底 + 蓝色底线 + 关闭按钮，未保存标签带蓝点，末尾 `+` 新建标签
- **大纲侧栏**：232px 浅灰底，标题「大纲」，按标题层级缩进，活动项浅蓝高亮，点击滚动定位；源码视图隐藏
- **文件侧栏**：打开文件夹后出现在大纲上方（`min(320px, 38vh)`），目录可展开、只列出 Markdown 文件，带新建文件 / 刷新 / 关闭、工作区搜索（`Aa` 大小写）与命中列表
- **正文区**：GitHub 风格排版（h1 1.9em…、1.85 行高、代码块 / 引用 / 表格 / 列表 / 任务列表 / 链接），居中 780px 列宽并扣除标题栏/标签栏/状态栏
- **三种视图**：`Ctrl+1` 所见即所得（Markdown 渲染）、`Ctrl+2` 阅读视图（窄 60px、字号 +1、1.95 行高、无状态栏）、`Ctrl+3` 源码视图（全宽等宽 13px、无侧栏无状态栏）
- **状态栏**：仅所见即所得视图显示，等宽字体：`块 1/164`、`字数`、`停靠点`、`列`、`r修订`，非 UTF-8 显示编码徽标，光标在表格里显示表格工具，右侧操作提示
- **查找替换**：`Ctrl+F` / `Ctrl+H` 打开右上角浮动栏（默认隐藏），含展开箭头、`Aa` / `ab` / `.*` 内联开关、命中计数、上/下一个、更多（仅在选区内查找）、关闭；替换行含 `AB` 保留大小写、替换、全部替换；正文所有命中高亮、当前命中加深
- **空文档卡片**：`mdview` 标题、说明、新建 / 打开文件 / 打开文件夹三个入口与快捷键、帮助提示
- **弹窗**：偏好设置（字体 / 字号 / 正文宽度 / Tab 缩进 / 启动视图 / 自动保存，改动即时生效）、键盘快捷键（两列分组）、关于
- **主题**：跟随系统 / 亮色 / 暗色，色板取自 `app.css` 的明暗变量

## 功能

- 多标签文档：新建 / 打开 / 保存 / 另存为 / 关闭 / 切换，标题与标签显示脏标记
- 源码编辑：Rune `TextArea` / `TextEdit`（IME、撤销 / 重做、多行、选区、粘贴、Tab 缩进），编辑后大纲与修订号实时刷新
- 菜单动作：撤销/重做、加粗/斜体/删除线/行内代码、剪切/复制、全选、行首/行尾、插图/链接/表格/分隔线/代码块/引用/任务列表、重新加载、导出 HTML、快捷键面板、关于、主题与外观切换
- 文件读写：UTF-8 / UTF-8 BOM / GB18030（GBK）自动识别并按原编码保存，临时文件 + rename 原子写入
- 导出单文件 HTML
- 快捷键：`Ctrl+N`、`Ctrl+T`、`Ctrl+O`、`Ctrl+Shift+O`、`Ctrl+S`、`Ctrl+Shift+S`、`Ctrl+W`、`Ctrl+R`、`Ctrl+F`、`Ctrl+H`、`Ctrl+,`、`Ctrl+/`、`Ctrl+1/2/3`、`Ctrl+B/I/E/K`、`Ctrl+Shift+X/I`、`Ctrl+Tab`、`Esc`

说明：原 mdview 的 WYSIWYG 投影内核（编辑态标记折叠、逐字符停靠点）未迁移；Rune 侧「所见即所得」用 Markdown 渲染展示，编辑在源码视图（`Ctrl+3`）进行。

## 运行

> Windows 需要 MSVC Build Tools + Windows SDK；首次构建 Rune 会编译较多 crate，耗时较长（本机 debug check 约 2 分钟，`cargo run` 约 2 分 40 秒）。

如果本机 git 访问 GitHub 失败，走代理：

```powershell
$env:HTTPS_PROXY="http://127.0.0.1:10808"
$env:HTTP_PROXY="http://127.0.0.1:10808"
```

```bash
cd experiments/rune-demo
cargo run              # 启动应用（空文档）；可传入一个 Markdown 文件路径
cargo run -- path/to/file.md
```

无头截图（工具参数放在 `--` 后；`--size` / `--scale` 控制像素尺寸）：

```bash
cargo run -- --size 1200x820 --scale 1 --scene demo --snap view-demo.png
```

可用场景：`empty`、`demo`、`reading`、`source`、`dark`、`find`、`menu`、`submenu`、`viewmenu`、`workspace`、`wssearch`、`tabs`、`settings`、`shortcuts`、`about`。`demo` 加载 `src-tauri/tests/fixtures/syntax-all.md`，已在本机验证 1200×820 截图与 mdview Web 前端布局一致。

### 旧版归档：`fetch-rune.ps1`

最初因 shell 无法直接 `git clone` GitHub，脚本会把 Rune 源码压缩包解到 `vendor/rune`（不入库），供 `Cargo.toml` 临时改回 `path` 依赖时使用；当前默认已切回 git 依赖，脚本仅留作离线/镜像备份。
