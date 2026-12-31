//! GPU 渲染层：圆角矩形实例 + glyphon 文本 + 图片纹理，分 base / popup / modal 图层。

mod gpu;
mod icon;
mod image;
mod offscreen;
mod scene;
mod window;

pub use offscreen::{create_headless_gpu, render_offscreen, save_png};
pub use scene::{LAYER_BASE, LAYER_DECOR, LAYER_MODAL, LAYER_POPUP, LAYER_TOP, Scene, TextDraw};
pub(crate) use window::pick_alpha_mode;
pub use window::{WindowGpu, create_window_gpu};
