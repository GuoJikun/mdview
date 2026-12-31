# ui

`mdview-gpu` 自绘桌面端的通用界面组件与布局 crate。

`ui` 不依赖桌面端的 `State` / `Painter` / 场景类型：它只定义几何、主题色、绘制画布抽象
`Canvas`，以及可复用的基础元素和布局算法。桌面端实现 `Canvas` 把调用写入 GPU 场景，
组件只负责“长什么样”和“放在哪里”，命中区域仍由桌面端登记到 `UiHits`。

## 模块结构

| 模块 | 内容 |
|---|---|
| `components` | `Text`、`Div`、`Button`、`IconButton` / `ToggleButton`、`Input`、`Checkbox`、`Select`、`Range`、`ListRow` / `TreeRow`、`Scrollbar`、`Menu`、`Tooltip`、`Toast`、`Divider`、`Kbd`、`Chip` 与遮罩 |
| `layout` | `Row` / `Column` 顺序排布，`Header`（标题栏）、`Nav`（标签栏）、`Dialog`（模态框）几何 |
| `flex` | HTML/CSS Flexbox 子集：方向、换行、主轴/交叉轴对齐、伸缩、间距 |
| `theme` | `Palette` 明暗色板、`Rgba`、`hex` / `hexa` / `white` / `gc` |
| `geometry` | `Rect`、`Insets` 与矩形命中/内缩工具 |
| `canvas` | `Canvas` trait：矩形、圆角、描边、线段、文本排版与测量 |

所有组件命名尽量与 HTML 同名同义：

- 元素：`Text`、`Div`、`Button`、`IconButton`、`ToggleButton`、`Input`、`Checkbox`、`Select`、`Range`、`ListRow`、`TreeRow`、`Scrollbar`、`Menu`、`Tooltip`、`Toast`、`Divider`、`Kbd`、`Chip`
- 布局：`Header`（`<header>`）、`Nav`（`<nav>`）、`Dialog`（`<dialog>`）

没有直接 HTML 标签对应的 `Chip`（行内小标签）沿用通用叫法。

## 接入桌面端

桌面端在 `desktop/src/ui/mod.rs` 为 `Painter` 实现 `Canvas`：

```rust
impl ui::Canvas for Painter<'_> {
    fn palette(&self) -> &ui::Palette { &self.pal }
    fn rect(&mut self, layer: usize, x: f32, y: f32, w: f32, h: f32, color: ui::Rgba) {
        Painter::rect(self, layer, x, y, w, h, color);
    }
    // line / rrect / border_rect / text_at / measure 同理转发
}
```

之后在绘制函数里直接复用组件即可：

```rust
use ui::{Button, Div, paint_button, paint_div, Rect};

let rect = Rect::new(x, y, 96.0, 28.0);
paint_button(p, LAYER_MODAL, rect, Button::primary("完成", 6.0));
```

`Painter` 已经提供 `rect` / `text` / `measure` 等固有方法；组件通过 `Canvas` 接口调用，
因为 `Painter` 实现了 `Canvas`，`paint_*` 泛型函数可以直接接收 `&mut Painter`。

## 通用元素

### Text：单行文本

```rust
use ui::{Text, TextAlign, TextVAlign, paint_text};

let r = ui::Rect::new(x, y, 200.0, 24.0);
let text = Text::new("偏好设置", 15.0, Weight::SEMIBOLD, p.pal.text)
    .align(TextAlign::Left)
    .valign(TextVAlign::Middle)
    .clip(Some([r.x, r.y, r.w, r.h]));
let width = paint_text(p, LAYER_MODAL, r, &text);
```

- `Text::new(content, size, weight, color)`：默认无衬线、左对齐、顶部对齐
- `.family(...)`：字体族；`.align(TextAlign::Left | Center | Right)`：水平对齐
- `.valign(TextVAlign::Top | Middle | Bottom)`：垂直对齐，`Middle` 以行盒中线居中
- `.clip(Some([x, y, w, h]))`：裁剪区
- `paint_text(...)` 在给定矩形内绘制并返回文本宽度

### Div：带圆角 / 描边 / 投影的容器

```rust
use ui::{Div, paint_div};

let card = ui::Rect::new(100.0, 80.0, 420.0, 240.0);
let div = Div::new(12.0, p.pal.border, p.pal.control).shadow(
    -10.0, 10.0, 20.0, 6.0, 18.0, ui::hexa(0x000000, 0.06),
);
paint_div(p, LAYER_BASE, card, &div);
```

- `Div::new(radius, border, fill)`：圆角、描边色、填充色
- `.border_width(0.0)`：无描边，只画圆角填充
- `.shadow(dx, dy, grow_x, grow_y, radius, color)`：带方向的近似投影
- `.soft_shadow(blur, color)`：四周均匀扩散、多层叠加渐淡的柔和投影

### Button：按钮

```rust
use ui::{Button, ButtonAlign, paint_button};

let r = ui::Rect::new(x, y, 96.0, 28.0);
paint_button(p, LAYER_MODAL, r, Button::primary("完成", 6.0));

// 次要按钮：描边 + 控件底色
paint_button(p, LAYER_MODAL, r, Button::secondary("取消", 6.0));

// 危险操作 / 无边框文字按钮
paint_button(p, LAYER_MODAL, r, Button::danger("删除", 6.0));
paint_button(p, LAYER_MODAL, r, Button::ghost("取消", 6.0));

// 自定义字号 / 字重 / 左对齐 / 描边色 / 裁剪区 / 交互态
let b = Button::secondary("新建文档", 7.0)
    .font_size(13.0)
    .weight(Weight::NORMAL)
    .align(ButtonAlign::Left)
    .pad_x(12.0)
    .border(p.pal.border)
    .clip(Some([r.x, r.y, r.w, r.h]))
    .hovered(hovered)
    .disabled(disabled);
paint_button(p, LAYER_BASE, r, b);
```

`ButtonKind` 包含 `Primary` / `Secondary` / `Danger` / `Ghost`；`.hovered(...)` 与
`.disabled(...)` 控制悬停与禁用态。

### Input：单行输入框

```rust
use ui::{CaretStyle, FieldAlign, Input, paint_input};

let field = Input::new(&s.query, "查找", focused, &p.pal)
    .fill(p.pal.bg)
    .border(p.pal.hairline)
    .pad_x(8.0)
    .clip_horizontal(4.0, 72.0)
    .align(FieldAlign::Center)
    .caret(focused.then(|| CaretStyle::new(p.pal.fg, 1.5, 16.0)));
paint_input(p, LAYER_POPUP, rect, field);
```

- `Input::new(value, placeholder, focused, &palette)`：默认圆角 5、12px 无衬线、控件底色
- `.radius` / `.fill` / `.border` / `.focus_border` / `.text_color` / `.placeholder_color`
- `.pad_x` / `.clip_horizontal(left, right)` / `.align(FieldAlign::Top | Center)`
- `.caret(Some(CaretStyle::new(color, width, height)))` 画输入光标；传 `None` 隐藏

`value` 为空时显示 `placeholder` 并使用占位色；非空时显示 `value`。

### Select：下拉选择框

```rust
use ui::{Select, SelectOption, paint_select, paint_select_list, select_list_layout};

let trigger = Select::new("系统无衬线", focused, &p.pal).open(open);
paint_select(p, LAYER_MODAL, rect, &trigger);

let options = [
    SelectOption::new("sans", "系统无衬线"),
    SelectOption::new("serif", "衬线（宋体类）"),
];
let layout = select_list_layout(rect, options.len(), 0, viewport);
paint_select_list(p, LAYER_TOP, &layout, &options, Some(0), Some(0));
```

- `Select`：收起状态外观，支持 placeholder、focused、open、disabled、颜色/圆角/字号配置
- `SelectOption`：选项值、标签、禁用状态
- `select_list_layout`：优先向下展开、空间不足向上翻转、按最大可见行数截取滚动窗口
- `paint_select_list`：展开面板，复用 `Div` + `soft_shadow` 与 `Text`，包含高亮项、选中勾选标记和滚动条

### Checkbox：复选框

```rust
use ui::paint_checkbox;

paint_checkbox(p, LAYER_MODAL, ui::Rect::new(x, y, 20.0, 20.0), checked);
```

### IconButton 与 ToggleButton

```rust
use ui::{
    Icon, IconButton, ToggleButton, paint_icon_button, paint_toggle_button,
};

// SVG 图标按钮：图标由 Canvas::icon 绘制，桌面端用 Lucide SVG 栅格化后进图集
paint_icon_button(
    p,
    LAYER_POPUP,
    rect,
    &IconButton::new(Icon::Close).icon_size(14.0).color(p.pal.text3),
);

// 文字开关：选中为强调色底，未选中透明（查找栏 Aa / ab / .* / AB）
paint_toggle_button(
    p,
    LAYER_POPUP,
    rect,
    &ToggleButton::new("Aa", checked).font_size(11.0),
);

// 描边文字开关：未选中描边 + 控件底色，选中强调色边框 + 淡强调底色
let outlined = ToggleButton::new("Aa", checked).outlined();
paint_toggle_button(p, LAYER_BASE, rect, &outlined);
```

`IconButton` 支持 `Icon` 枚举（Close / Plus / Minus / Square / Chevron* / Arrow* / Ellipsis /
Replace / ReplaceAll / FilePlus / FolderPlus / FolderOpen / RefreshCw / Pencil / Trash / Check），
默认图标按按钮短边 72% 居中，可用 `.icon_size(...)` 覆盖；还支持 `focused` / `hovered` /
`disabled` / `active`、`bordered(true)` 与自定义填充 / 边框颜色。
`ToggleButton` 用于短文字开关标签，同样支持交互态、圆角、字号、字重与字体族。

> SVG 图标资源位于 `desktop/assets/icons/`（取自 Lucide），由 `desktop/src/render/icon.rs`
> 在渲染时栅格化并缓存到图片图集；`ui` crate 只通过 `Canvas::icon` 发出绘制命令。

### Range：滑轨

```rust
use ui::{Range, paint_range, range_ratio_at, range_thumb_rect};

// r 是整行可交互区域的高度（滑块垂直居中）
paint_range(
    p,
    LAYER_MODAL,
    ui::Rect::new(x, y, 200.0, 26.0),
    &Range::new(0.65).focused(focused).hovered(hovered),
);

// 指针横坐标 → 比例；比例 → 滑块矩形（两边预留 thumb_radius）
let ratio = range_ratio_at(r, cursor_x, 6.0);
let thumb = range_thumb_rect(r, ratio, 6.0);
```

- `Range::new(ratio)`：默认 4px 轨道、6px 滑块半径
- `.focused` / `.hovered` / `.disabled` / `.track_height` / `.thumb_radius`
- `range_track_rect` / `range_thumb_rect` / `range_ratio_at` 提供纯几何换算
- `paint_range` 绘制底轨、已选进度与圆形滑块

### ListRow 与 TreeRow

```rust
use ui::{ListRow, TreeRow, paint_list_row, paint_list_row_bg, paint_tree_row};

// 列表行：选中 / 悬停底色 + 缩进 + 裁剪文本，返回文本区域
let label_rect = paint_list_row(
    p,
    LAYER_BASE,
    rect,
    &ListRow::new(&title).selected(active).indent(18.0).pad_right(12.0),
);

// 只需要行底色时（例如左侧定位、右侧预览的多段文本）
paint_list_row_bg(p, LAYER_BASE, rect, active, hovered);

// 树行：按深度缩进，目录可给展开箭头
paint_tree_row(
    p,
    LAYER_BASE,
    rect,
    &TreeRow::new(&name).depth(2).expanded(Some(true)).dir(true).selected(active),
);
```

`ListRow` 的 `leading_slot` 预留箭头 / 图标列，`pad_right` 为行尾操作按钮留白；
`TreeRow` 内置 `depth.min(6) * 12` 的缩进与目录 / 文件字重。

### Scrollbar：滚动条

```rust
use ui::{Scrollbar, paint_scrollbar, scrollbar_thumb};

let thumb = scrollbar_thumb(track, content_len, view_len, offset, 32.0);
let sb = Scrollbar::new(track, thumb).hovered(hovered).dragging(dragging);
paint_scrollbar(p, LAYER_POPUP, &sb);

// 下拉列表里的细滚动条：显示轨道并自定义颜色 / 圆角
let mini = Scrollbar::new(track, thumb)
    .show_track(true)
    .track_color(p.pal.hairline)
    .thumb_color(p.pal.muted)
    .radius(1.5);
paint_scrollbar(p, layer, &mini);
```

### Menu：菜单 / 右键菜单

```rust
use ui::{
    MenuEntry, MenuLayout, MenuOptions, menu_height, menu_layout, paint_menu_panel,
};

let entries = [
    MenuEntry::item("新建").shortcut("Ctrl+N"),
    MenuEntry::separator(),
    MenuEntry::item("主题").submenu(),
    MenuEntry::item("关闭窗口").danger(),
];
let layout = menu_layout(x, y, 252.0, &entries, MenuOptions::main_menu());
// layout.panel / layout.rows 用于登记命中区，paint 时传入焦点项与已展开子菜单项
paint_menu_panel(p, LAYER_POPUP, &layout, &entries, Some(0), None);

// 其它预设：MenuOptions::context_menu()（行高 28 的右键菜单）、
// MenuOptions::compact()（查找栏勾选菜单）
```

`MenuEntry` 支持 `shortcut` / `checked` / `danger` / `disabled` / `submenu` / `separator()`，
`MenuLayout::row(index)` 返回对应条目矩形，`menu_height(...)` 可先算面板高度。

### Tooltip：悬停提示

```rust
use ui::{Tooltip, paint_tooltip, tooltip_rect};

let tip = Tooltip::new("新建文件");
let panel = paint_tooltip(
    p,
    LAYER_POPUP,
    anchor,
    ui::Rect::new(0.0, 0.0, g.w, g.h),
    &tip,
);
```

默认在锚点下方 6px 出现，下方空间不足翻到上方，水平方向夹在窗口边界内；
可用 `.font_size` / `.weight` / `.family` / `.padding_x` / `.height` / `.gap` / `.margin` 调整。
`tooltip_rect(anchor, width, height, bounds, gap, margin)` 可只算几何。

### Toast：底部提示条

```rust
use ui::{Toast, paint_toast, toast_rect};

let toast = Toast::new("已保存").min_top(TITLE_H);
let panel = paint_toast(p, LAYER_POPUP, ui::Rect::new(0.0, 0.0, g.w, g.h), &toast);
```

按文本宽度加内边距确定宽度（设 `min_width` 并限制在窗口两侧内），水平居中，
默认距底部 64px；可用 `.height` / `.padding_x` / `.min_width` / `.radius` /
`.bottom_margin` / `.min_top` / `.side_margin` 调整。

### Divider：分隔线

```rust
use ui::{Divider, paint_divider};

paint_divider(p, LAYER_BASE, rect, &Divider::horizontal());
paint_divider(p, LAYER_BASE, rect, &Divider::vertical().color(p.pal.border));
```

### Kbd 与 Chip

```rust
use ui::{paint_chip, paint_kbd};

// 快捷键帽，返回占用宽度
let w = paint_kbd(p, LAYER_MODAL, x, y, "Ctrl+S");

// 行内小标签，返回占用宽度；primary 控制强调色样式
let chip_w = paint_chip(p, LAYER_BASE, x, y, "Ctrl+N", true);
```

### Backdrop：模态遮罩

```rust
use ui::paint_backdrop;

paint_backdrop(p, LAYER_MODAL, g.w, g.h);
```

## 布局组件

### Row / Column：简单顺序排布

适合固定尺寸的线性排布；需要伸缩、换行、对齐时用 `Flex`。

```rust
use ui::{Column, Row, Rect};

let mut row = Row::new(10.0, 0.0, 24.0, 4.0);
let a = row.place(20.0); // x = 10, w = 20
let b = row.place(30.0); // x = 34, w = 30

let mut col = Column::new(0.0, 10.0, 100.0, 2.0);
let first = col.place(20.0); // y = 10, h = 20
let second = col.place(30.0); // y = 32, h = 30
col.skip(8.0); // 跳过额外间距
```

### Header：标题栏布局

```rust
use ui::Header;

// menu_anchors：每个菜单按钮的左边界，按钮固定 40×26、间距 2
let layout = Header::new(g.w, TITLE_H, &menu_anchors);
// layout.logo / layout.menus / layout.title_clip / layout.min / max / close
```

### Nav：标签栏布局

```rust
use ui::{Nav, Rect};

let bar = Rect::new(0.0, g.title_h, g.w, g.tabs_h);
let layout = Nav::new(bar, &name_widths, &dirty_flags);
// layout.bar / layout.slots（rect / name_clip / dirty / close）/ layout.new_tab
```

### Dialog：模态框布局

```rust
use ui::Dialog;

let layout = Dialog::centered(g.w, g.h, 440.0, 404.0);
let card = layout.card;
let actions_y = layout.actions_y();
```

模态框中配合 `paint_backdrop`、`Div` 和 `Button` 使用：

```rust
paint_backdrop(p, LAYER_MODAL, g.w, g.h);
let panel = Div::new(10.0, p.pal.tile_border, p.pal.control)
    .shadow(-6.0, 10.0, 12.0, 0.0, 14.0, ui::hexa(0x000000, 0.08));
paint_div(p, LAYER_MODAL, layout.card, &panel);
```

## Flexbox

`ui::flex::Flex` 实现 HTML/CSS Flexbox 的常用子集，输入一个容器 `Rect` 和一组
`FlexItem`，返回与输入同序的**内容盒** `Rect`。元素尺寸为内容盒尺寸，外边距由
`FlexItem::margin` 提供，容器内边距由 `Flex::padding` 提供。

### 支持的 CSS 属性

| CSS | Rust |
|---|---|
| `display: flex` | `Flex::row()` / `Flex::column()` |
| `flex-direction` | `FlexDirection::{Row, RowReverse, Column, ColumnReverse}` |
| `flex-wrap` | `FlexWrap::{NoWrap, Wrap, WrapReverse}` |
| `justify-content` | `JustifyContent::{FlexStart, FlexEnd, Center, SpaceBetween, SpaceAround, SpaceEvenly}` |
| `align-items` | `AlignItems::{Stretch, FlexStart, FlexEnd, Center}` |
| `align-self` | `FlexItem::align_self(...)` |
| `align-content` | `AlignContent::{Stretch, FlexStart, FlexEnd, Center, SpaceBetween, SpaceAround, SpaceEvenly}` |
| `flex-grow` / `flex-shrink` / `flex-basis` | `FlexItem::grow` / `.shrink` / `.basis` |
| `min/max-width/height` | `FlexItem::min_width` / `.max_width` / `.min_height` / `.max_height` |
| `row-gap` / `column-gap` | `Flex::row_gap` / `.column_gap`（`.gap` 同时设置） |
| `margin` / `padding` | `FlexItem::margin(Insets)` / `Flex::padding(Insets)` |

命名与 CSS 对齐：`Row` / `RowReverse` 主轴水平，`Column` / `ColumnReverse` 主轴垂直；
`row-gap` 作用于上下间距、`column-gap` 作用于左右间距。`Header` / `Nav` / `Dialog` 等
特定布局也继续保留，`Flex` 用于一般容器。

### 示例

```rust
use ui::{Flex, FlexItem, FlexWrap, Insets, JustifyContent, Rect};

let rects = Flex::row()
    .wrap(FlexWrap::Wrap)
    .justify_content(JustifyContent::SpaceBetween)
    .gap(8.0)
    .padding(Insets::all(12.0))
    .layout(
        Rect::new(0.0, 0.0, 320.0, 120.0),
        &[
            FlexItem::new(80.0, 24.0).grow(1.0),
            FlexItem::new(80.0, 24.0).margin(Insets::xy(4.0, 0.0)),
            FlexItem::new(56.0, 24.0).basis(64.0),
        ],
    );
```

常用构建器：

```rust
use ui::{Flex, FlexDirection, FlexItem, AlignItems, AlignContent, Insets};

let flex = Flex::column()
    .direction(FlexDirection::Column)
    .wrap(ui::flex::FlexWrap::Wrap)
    .align_items(AlignItems::Center)
    .align_content(AlignContent::SpaceBetween)
    .row_gap(8.0)
    .column_gap(12.0)
    .padding(Insets::new(16.0, 12.0, 16.0, 12.0));

let item = FlexItem::new(120.0, 32.0)
    .grow(1.0)
    .shrink(0.0)
    .min_width(80.0)
    .max_width(240.0)
    .margin(Insets::xy(0.0, 4.0))
    .align_self(AlignItems::FlexStart);
```

### 行为说明与边界

- 默认 `align-items: stretch`，会把元素交叉轴尺寸拉伸到行高/行宽；需要保持固有尺寸时
  使用 `.align_items(AlignItems::FlexStart)` 或在元素上设置 `align_self`。
- `flex-shrink` 默认 `1`，`flex-grow` 默认 `0`，与 CSS 默认值一致；`basis` 未设置时
  使用主轴方向的固有尺寸（`width` 或 `height`）。
- 伸缩时按 `min/max` 限制命中后冻结该元素，再重新分配剩余空间。
- `wrap-reverse` 反转交叉轴方向，`RowReverse` / `ColumnReverse` 反转主轴方向。
- 暂未实现 `order` 重排与 `align-items: baseline`。
- 布局只计算几何，不绘制 DOM；调用方拿到 `Rect` 后自行绘制或继续嵌套布局。

## 几何与主题

```rust
use ui::{Insets, Rect, hex, hexa, white};

let r = Rect::new(10.0, 20.0, 300.0, 100.0);
let inner = r.inset(Insets::all(8.0));
let hit = r.hit((20.0, 30.0));
```

- `Rect`：`x` / `y` / `w` / `h`，`hit`、`right`、`bottom`、`inset`
- `Insets`：`ZERO`、`all`、`xy(horizontal, vertical)`、`new(left, top, right, bottom)`
- `Palette` / `Rgba`：明暗主题色；`hex` / `hexa` / `white` 生成颜色，`gc` 转 glyphon 颜色

## 测试

```bash
cargo test -p ui --offline
cargo check -p ui --offline
```
