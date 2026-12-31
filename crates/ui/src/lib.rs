//! 自绘桌面端的通用界面组件与布局组件。
//!
//! 这个 crate 不依赖具体应用状态：只定义几何、主题色、绘制画布抽象，以及可复用的
//! Div / Button / Input / Checkbox / Select / Range / Kbd / Chip 等元素和 Row / Column
//! 顺序布局、Header（对应 `<header>`）/ Nav（对应 `<nav>`）/ Dialog（对应 `<dialog>`）
//! 布局；[`flex`] 模块提供 HTML/CSS Flexbox 子集。桌面端通过实现 [`Canvas`] 把场景
//! 绘制接入这些组件。完整使用说明见 `crates/ui/README.md`。

mod canvas;
pub mod components;
pub mod flex;
mod geometry;
mod icons;
pub mod layout;
pub mod theme;

pub use canvas::Canvas;
pub use components::*;
pub use flex::*;
pub use geometry::{Insets, Rect};
pub use icons::Icon;
pub use layout::*;
pub use theme::{Palette, Rgba, from_gc, gc, hex, hexa, white};
