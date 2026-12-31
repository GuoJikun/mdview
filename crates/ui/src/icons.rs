//! 内置 SVG 图标标识。
//!
//! `ui` crate 只定义语义化的图标 ID，具体 SVG 资源与栅格化由桌面端实现；
//! `Canvas::icon` 负责把图标按给定矩形、颜色与裁剪区画到场景里。

/// 图标集合，资源取自 Lucide（24×24 线性图标）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Close,
    Plus,
    Minus,
    Square,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    ArrowUp,
    ArrowDown,
    Ellipsis,
    Replace,
    ReplaceAll,
    FilePlus,
    FolderPlus,
    FolderOpen,
    RefreshCw,
    Pencil,
    Trash,
    Check,
}
