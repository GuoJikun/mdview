# mdview × Rune

这是 `rune` 分支上的独立实验：用 Rune（OpenCode Desktop 的原生 GPU UI 框架）重新实现 mdview 的主要功能。

- 不依赖 mdview 主 workspace，单独一个 `[workspace]`
- Rune pin 在 `dev` 的 `69838344718e28d85cd114b9b295ff3e97c401f1`（git 依赖）
- 基于 `rune-kit` 的 `Markdown`（CommonMark + GFM 表格、代码高亮等）与 `TextArea` / `TextEdit`

## 功能

- 多标签文档：新建 / 打开 / 保存 / 另存为 / 关闭 / 切换，标题栏与标签显示脏标记 `●`
- 三种视图：分栏（源码 + 预览）、阅读、源码
- 源码编辑：Rune `TextArea` / `TextEdit`（IME、撤销 / 重做、多行、选区、粘贴、Tab 缩进）
- 文件侧栏：打开文件夹作为工作区，列出工作区内 Markdown / 文本文件（最多 500 个）
- 大纲侧栏：从源码解析 ATX 标题，点击跳转到预览对应块
- 查找 / 替换：大小写敏感、上一个 / 下一个、替换、全部替换，预览与源码同步高亮
- 格式工具条：粗体、斜体、行内代码、H2、引用、列表、链接、表格、分隔线
- 编码：UTF-8 / UTF-8 BOM / GB18030（GBK）自动识别与按原编码保存，临时文件 + rename 原子写入
- 导出单文件 HTML
- 状态栏：块数 / 字符数 / 行数 / 视图 / 编码 / 路径 / 操作提示
- 主题：跟随系统 / 浅色 / 深色循环切换
- 快捷键：`Ctrl+S` 保存、`Ctrl+Shift+S` 另存为、`Ctrl+O` 打开、`Ctrl+N` 新建、`Ctrl+W` 关闭、`Ctrl+F` 查找、`Ctrl+1/2/3` 切换视图、`Ctrl+Tab` 切换标签

说明：mdview 原始内核（停靠点投影 / 折叠标记 / 字节区间事务）尚未接入；当前用「源码编辑 + 实时 Markdown 预览」替代原 WYSIWYG 投影，其余外壳与文件能力在 Rune 上重新实现。

## 运行

> Windows 需要 MSVC Build Tools + Windows SDK；首次构建 Rune 会编译较多 crate，耗时较长（本机 debug check 约 2 分钟，`cargo run` 约 2 分 40 秒）。

如果本机 git 访问 GitHub 失败，走代理：

```powershell
$env:HTTPS_PROXY="http://127.0.0.1:10808"
$env:HTTP_PROXY="http://127.0.0.1:10808"
```

```bash
cd experiments/rune-demo
cargo run              # 启动应用；可传入一个 Markdown 文件路径
cargo run -- path/to/file.md
```

无头截图（开发构建自动带 headless CLI）：

```bash
cargo run -- --scene demo --snap mdview-rune.png
```

`demo` 场景加载 `src-tauri/tests/fixtures/syntax-all.md`，已在本机验证生成 1920×1440 的 `mdview-rune.png`，中文样张、源码编辑与预览分栏正常渲染。

### 旧版归档：`fetch-rune.ps1`

最初因 shell 无法直接 `git clone` GitHub，脚本会把 Rune 源码压缩包解到 `vendor/rune`（不入库），供 `Cargo.toml` 临时改回 `path` 依赖时使用；当前默认已切回 git 依赖，脚本仅留作离线/镜像备份。
