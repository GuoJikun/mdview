# mdview-gpu（路线 A：完全自绘窗口）

用 **winit 0.30 + wgpu 30 + cosmic-text 0.19 / glyphon 0.12** 完全自绘的 mdview 原生窗口，不依赖 Rune，也不嵌入 WebView。

## 技术栈

- 窗口 / 事件：`winit`（无边框窗口，自绘标题栏，自己处理拖动、边缘缩放、最大化；Windows 启用 `with_undecorated_shadow(true)`、macOS 启用 `with_has_shadow(true)` 获得系统窗口阴影）
- GPU：`wgpu`（圆角矩形 SDF 实例化管线 + glyphon 文本管线）
- 文本排版：`cosmic-text` / `glyphon`（字体回退、CJK、断行、字形图集）
- 剪贴板：`arboard`；系统文件对话框：`rfd`
- Markdown 解析：`pulldown-cmark`（块边界自己按行解析并保留源码 byte 区间）

## 当前实现

### 自绘界面

- 30px 标题栏：Logo、文件 / 编辑 / 插入 / 视图 / 转到 / 帮助菜单、居中标题、最小化 / 最大化 / 关闭按钮
- 多标签栏（多标签时出现）、232px 大纲侧栏、工作区文件列表、空文档卡片
- 底部 29px 等宽状态栏（块 / 字数 / 停靠点 / 列 / 修订号 / 编码 / 提示）
- 右上角浮动查找替换栏（`Aa` / `ab` / `.*` / 保留大小写 / 仅选区）
- 菜单弹层与二级子菜单（最近打开 / 主题）、偏好设置 / 快捷键 / 关于弹窗、Toast
- 明暗主题（跟随系统 / 亮色 / 暗色，取自 `src/styles/app.css` 的色板）
- 无头渲染：`--snap` 走离屏 wgpu 纹理，不创建窗口也能出 PNG

### 自研所见即所得编辑器（核心）

对应 mdview 的「源码是唯一真值」模型，但先做**块级折叠**：

- 文档按顶层块解析（标题 / 段落 / 围栏代码 / 引用 / 列表 / 表格 / 分隔线），每个块保留源码 byte 区间；
- 光标所在块展开为**原始 Markdown 源码**（可见 `# `、`**`、`- `、表格竖线、代码围栏），可直接编辑；
- 其他块折叠渲染成 Markdown 样式：
  - 标题字号层级、粗体 / 斜体 / 删除线 / 行内代码 / 链接
  - 列表项目符号、有序编号、任务列表复选框、嵌套缩进
  - 引用左侧竖线与弱化文字
  - 代码块等宽字体 + 背景 + 语言标签
  - GFM 表格真实网格（表头底色、单元格边框、行内格式）
  - 分隔线
- 基于 cosmic-text 的 `Buffer / LayoutRun / LayoutGlyph` 自己维护显示 glyph ↔ 源码 byte 映射：
  - 点击定位到源码 byte（隐藏标记的块也能映射回标记内部/边界）
  - 拖选、Shift 扩选、双击选词、跨块选区高亮
  - 上下左右 / Home / End / PageUp / PageDown 光标移动
  - 输入、回车、Tab、Backspace、Delete、撤销 / 重做
  - 剪贴板剪切 / 复制 / 粘贴
  - `Ctrl+B/I/E/K`、`Ctrl+Shift+X` 行内格式（源码区间包装，占位文字选中）
  - 查找 / 替换（正则、大小写、全词、保留大小写、选区范围、命中高亮与滚动定位）
- 输入法：`winit` IME 事件（预编辑串绘制在光标处 + 候选窗跟随 `set_ime_cursor_area`，提交写入文档）
- 三种视图：`Ctrl+1` 所见即所得、`Ctrl+2` 阅读（窄 60px、字号 +1、1.95 行高、无状态栏）、`Ctrl+3` 源码（全宽等宽）

### 文件与快捷键

- 打开文件 / 打开文件夹 / 保存 / 另存为 / 重新加载 / 关闭标签页
- UTF-8 / UTF-8 BOM / GB18030 读取；按原编码原子写入（临时文件 + rename）
- 打开时把 CRLF / CR 规范化为 LF
- `Ctrl+N/T/O/Shift+O/S/Shift+S/W/R/F/H/Z/Y/A/B/I/E/K`、`Ctrl+1/2/3`、`Ctrl+,`、`Ctrl+/`、`Ctrl+Tab`

## 运行

```bash
cd experiments/gpu-demo
cargo run                         # 启动窗口（空文档）
cargo run -- path/to/file.md      # 打开指定文件
```

无头截图：

```bash
cargo run -- --scene demo --size 1200x820 --scale 1 --snap gpu-demo.png
```

场景：`empty`、`demo`、`dark`、`reading`、`source`、`find`、`menu`、`submenu`、`tabs`、`workspace`、`settings`、`shortcuts`、`about`、`table`、`code`、`mid`、`low`。

自检（命中测试 / 展开 / 编辑撤销 / 查找替换 / 源码布局）：

```bash
cargo run -- --selftest
```

## 已知边界

- 目前是**块级所见即所得**：光标所在块展开原始源码，不是 mdview 原版那种行内 `**` 在词内折叠、光标在标记中逐字符展开的字符级投影；
- 代码块尚未做语法着色（只渲染等宽文本 + 语言标签）；
- 表格列对齐暂未按 `:---:` 应用（列宽与网格已实现）；图片只显示 alt 文本；
- 尚未接无障碍树（AccessKit）、文件外部修改监听、崩溃备份、自动保存、多窗口、更新检查。
