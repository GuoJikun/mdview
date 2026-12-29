# mdview × Rune 最简示例

这是 `rune` 分支上的独立 spike，用 Rune（OpenCode Desktop 的原生 GPU UI 框架）渲染 mdview 的 `syntax-all.md` 测试样张，并放了一个中文输入法测试框。

- 不依赖 mdview 主 workspace，单独一个 `[workspace]`
- Rune pin 在 `dev` 的 `69838344718e28d85cd114b9b295ff3e97c401f1`，通过 `fetch-rune.ps1` 下载到 `vendor/rune`（不入库）
- 使用 `rune-kit` 的 `Markdown` 组件（CommonMark + GFM 表格、代码高亮等）
- 不接 mdview 内核 / 停靠点模型，只用来验证 Rune 的窗口、文本 shaping、Markdown 渲染与 IME

## 运行

> Windows 需要 MSVC Build Tools + Windows SDK；首次构建 Rune 会编译较多 crate，耗时较长（本机 debug check 约 2 分钟，`cargo run` 约 2 分 40 秒）。

```bash
cd experiments/rune-demo
./fetch-rune.ps1      # 首次：把 Rune 源码拉到 vendor/rune（当前网络 git clone 不通时走 archive 压缩包）
cargo run
```

无头截图（开发构建自动带 headless CLI）：

```bash
cargo run -- --snap rune-demo.png
```

已在本机验证：生成 1920×1440 的 `rune-demo.png`，中文样张与代码块正常渲染。

运行后应看到：

1. 标题栏与状态行 `syntax-all.md · 输入 N 字`
2. 一个可输入的文本框，用来测微软拼音 / 搜狗中文输入法的组合、候选窗与提交
3. 下方可滚动的 `syntax-all.md` 渲染结果（标题、列表、表格、引用、代码高亮等）
