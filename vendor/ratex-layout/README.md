# ratex-layout（mdview-gpu 本地补丁）

来源：`ratex-layout 0.1.16`（作者 erweixin/RaTeX，MIT License）。

为自绘桌面端的数学公式编辑光标添加源码位置映射：

- `LayoutBox` 新增 `source: Option<(usize, usize)>`，`layout_node` 将 RaTeX 解析节点的源码字节区间写入布局盒；
- `to_display.rs` 新增 `SourceBox` 与 `to_source_boxes`，复用 DisplayList 的定位遍历导出所有带源码区间的布局盒绝对坐标；
- 桌面端据此生成「公式源码 byte 边界 → 渲染宽度比例」锚点，光标、选区高亮与点击命中均按渲染后的布局盒位置计算；
- 其余排版算法保持上游实现不变，仅移除了未使用的 mhchem feature 以避免引入额外依赖。
