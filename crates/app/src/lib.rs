//! 应用层：单向数据流（State / Message / update / Effect）+ 运行日志。
//!
//! 本层不含任何 GUI 类型。所有 I/O 与渲染经 ports trait 注入，
//! 因此状态机可以用内存实现做单元测试，UI 替换不影响本层。

pub mod clipboard;
pub mod find;
mod ports;
mod state;
pub mod workspace;

pub use ports::{
    CollectingSink, FileStore, Fingerprint, InMemoryFileStore, NotifyWatcher, RenderFrame,
    RenderSink, StdFileStore, Watcher,
};
pub use state::{AppState, Effect, InlineKind, InsertKind, Message, ViewMode};
pub use support::{AppError, LogConfig, init_logging, init_logging_default, logging};
