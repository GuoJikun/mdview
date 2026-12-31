//! 源码编辑引擎（与排版、窗口解耦）：块类型感知回车、退格/Delete 摘标记、
//! Tab / Shift+Tab 缩进、表格行内操作与结构化编辑。

mod blocks;
mod enter;
mod indent;
mod lines;
mod markers;
mod table;

pub(crate) use blocks::*;
pub(crate) use enter::*;
pub(crate) use indent::*;
pub(crate) use lines::*;
pub(crate) use markers::*;
pub(crate) use table::*;
