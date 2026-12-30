use std::ops::Range;
use std::path::PathBuf;

use markdown::Patch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    /// 所见即所得：源码为真值，视图是其投影
    Wysiwyg,
    Reading,
    Source,
}

/// 块级插入的品类。
///
/// 链接与图片是行内元素、各有自己的消息（链接带两个字段，图片的来源由宿主
/// 决定），不进这里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertKind {
    /// 表格。`rows` 含表头行，最小 2；`cols` 最小 1。
    Table {
        rows: usize,
        cols: usize,
    },
    ThematicBreak,
    CodeBlock,
    Quote,
    TaskList,
}

/// 行内格式。只收「可以纯靠一对标记包起来」的四种：
/// 链接有目标与文字两个字段、图片是原子控件，都走 `EditLink`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineKind {
    Strong,
    Emphasis,
    Strike,
    Code,
}

impl InlineKind {
    /// 源码标记串。`*` 与 `**` 必须分清：`***x***` 里两者共用同一段定界符，
    /// 按 `*` 去匹配 `**` 会删掉加粗、只剩斜体。
    pub fn marker(self) -> &'static str {
        match self {
            InlineKind::Strong => "**",
            InlineKind::Emphasis => "*",
            InlineKind::Strike => "~~",
            InlineKind::Code => "`",
        }
    }

    /// 无选区时插进标记中间的占位文字，插入后整段选中。
    pub(super) fn placeholder(self) -> &'static str {
        match self {
            InlineKind::Strong => "粗体",
            InlineKind::Emphasis => "斜体",
            InlineKind::Strike => "删除线",
            InlineKind::Code => "代码",
        }
    }

    /// 这个片段的样式是否已经带上了该格式（判断「再按一次是取消」）。
    pub(super) fn matches_style(self, style: &markdown::Style) -> bool {
        match self {
            InlineKind::Strong => style.strong,
            InlineKind::Emphasis => style.emphasis,
            InlineKind::Strike => style.strikethrough,
            InlineKind::Code => style.code,
        }
    }
}

impl ViewMode {
    pub(super) fn label(self) -> &'static str {
        match self {
            ViewMode::Wysiwyg => "wysiwyg",
            ViewMode::Reading => "reading",
            ViewMode::Source => "source",
        }
    }
}

#[derive(Debug)]
pub enum Message {
    /// span 为 char index（core 语义）。脚本化编辑与测试用，等价于「替换 + 落光标」。
    Edit {
        span: Range<usize>,
        insert: String,
    },
    /// 源码视图整篇替换：整篇源码文本直接写回内核。
    /// 与 `Edit` 一样是一次事务（进撤销栈），但替换区间恒为整篇、光标落在文末。
    ReplaceSource {
        text: String,
    },
    /// 键盘或输入法提交的一段文本。有选区时替换选区。
    InsertText {
        text: String,
    },
    Backspace,
    DeleteForward,
    /// 回车：按块类型拆分（段落插空行、代码块插单换行、列表/引用延续标记）
    Newline,
    /// Shift+Enter：段内硬换行（写 `\` + 换行，反斜杠进隐藏集）
    HardBreak,
    /// 键盘移动。`delta` 以停靠点为单位，跨块自动连续；`extend` 为 Shift 扩展选区
    MoveCaret {
        delta: isize,
        extend: bool,
    },
    /// 输入法组合开始：此后重解析与重绘全部挂起（硬约束 9）
    CompositionStart,
    /// 输入法提交：整段文本作为**一次**事务落盘，一次撤销即可回退整个词
    CompositionCommit {
        text: String,
    },
    /// 输入法取消（Esc、失焦、空提交）：必须复位挂起态，否则内核永久吞输入
    CompositionCancel,
    Undo,
    Redo,
    SetMode(ViewMode),
    /// 保存到当前路径。没有路径时**不写任何东西**，回一条 `Effect::NeedsPath`，
    /// 由宿主去问用户要路径，再补一条 [`Message::SaveTo`]。
    Save,
    /// 另存为：把当前内容写到 `path`，并把文档改绑到该路径。
    SaveTo {
        path: PathBuf,
    },
    /// byte offset（Markdown 源码字节语义）
    Click {
        byte_offset: usize,
    },
    /// 全局停靠点序号。渲染层已持有「停靠点 → 像素」映射，点击/拖动直接报停靠点，
    /// 省掉一次 byte → 停靠点的吸附。
    SetCaret {
        stop: usize,
        extend: bool,
    },
    /// 选区两端都是 byte offset，交给布局层吸附到停靠点
    Select {
        anchor: usize,
        head: usize,
    },
    /// 全选整篇（anchor 落在首个停靠点，head 落在最后一个）
    SelectAll,
    /// 复制选区。内核**只产出文本**，真正写剪贴板是窗口层的事
    Copy,
    /// 剪切：一次事务里删掉选区，再把删掉的文本交出去
    Cut,
    /// 表格内跨一格。`delta` 为 1 / -1，行末自动接到下一行行首。
    TableMoveCell {
        delta: i32,
    },
    /// Tab / Shift+Tab：列表按层级缩进与反缩进，其余块插入 / 删除两个空格。
    Indent {
        outdent: bool,
    },
    /// 普通块 `Tab` 的缩进宽度（偏好设置）。列表仍按标记宽度缩进——
    /// `- ` 两格、`1. ` 三格，改成 4 会让子项落进标记中间。
    SetIndentWidth {
        width: usize,
    },
    /// 改链接或图片的地址 / 文字（图片是 alt）。`stop` 落在目标内部即可，
    /// 内核自己找对应的 Link / Image 片段并整段重写，一次事务、一步撤销。
    EditLink {
        stop: usize,
        url: Option<String>,
        text: Option<String>,
        remove: bool,
    },
    /// 切换行内格式：加粗 / 斜体 / 删除线 / 行内代码。
    ///
    /// 三种走向由内核判定：有选区就两端包一对标记；选区已被同格式的标记包住
    /// 就去掉那一对；没有选区则插入「标记 + 占位文字 + 标记」并**选中占位**，
    /// 用户接着打字即替换。占位而不是空容器（`****`）是刻意的——`****` 单独成段
    /// 会被 pulldown 判成分隔线，落点会当场跳走。
    ToggleInline {
        kind: InlineKind,
    },
    /// 在光标处插入链接 `[文字](地址)`。有选区时选中的文字当 label，
    /// `text` 显式给出时优先用它。
    InsertLink {
        url: String,
        text: Option<String>,
    },
    /// 在光标处插入图片 `![alt](src)`。
    ///
    /// `src` 是**最终写进源码的地址**（相对 `assets/` 或绝对路径），
    /// 由宿主决定——把选中的图片复制到文档旁边是文件系统的事，内核不认识
    /// 除文档本身以外的任何文件。
    InsertImage {
        src: String,
        alt: Option<String>,
    },
    /// 插入块级元素。当前块是空段落时直接用它，否则在块后另起一块。
    InsertBlock {
        kind: InsertKind,
    },
    /// 在当前行前 / 后插入一行
    TableInsertRow {
        after: bool,
    },
    /// 删除当前行（至少保留表头）
    TableDeleteRow,
    /// 在当前列前 / 后插入一列
    TableInsertColumn {
        after: bool,
    },
    /// 删除当前列（至少保留一列）
    TableDeleteColumn,
    /// 按当前列给数据行排序（表头与分隔行不动）
    TableSortColumn {
        descending: bool,
    },
    Reload {
        content: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// 生产实现：把该 Revision 的脏块投递到后台线程做增量解析。
    ScheduleParse {
        revision: u64,
    },
    /// 全量重绘。只在结构可能整体变化时发出（切换模式、重载、撤销）。
    Render,
    /// 增量重绘：用 `patch.html` 替换第 `patch.replace` 段块节点。
    /// 编辑一律走增量，渲染层拿到它就不必重建整页。
    Patch {
        revision: u64,
        patch: Patch,
    },
    /// 已经写进磁盘，`dirty` 也已清零。
    Persist,
    /// 没有落盘路径，写不了。**发出它时什么都没发生**：`dirty` 保留、指纹不动。
    /// 早先这里直接 `Persist`，等于对用户谎称已保存——内容哪儿都没写，脏标记
    /// 还被清掉，关窗即永久丢失。
    NeedsPath,
    /// 写盘失败（磁盘满、只读、父目录被删）。与 `Conflict` 是两回事：
    /// 那个表示「磁盘上的版本变了」，这个表示「这次写没成功」，重试方式也不同。
    WriteFailed {
        message: String,
    },
    MoveCursor {
        /// 光标所在的全局停靠点序号。渲染层据此定位光标像素。
        stop: usize,
        char_offset: usize,
        block: Option<usize>,
        /// 块内视觉列。渲染层据此对齐 caret 的 x 坐标，不必自己数隐藏标记。
        visual: Option<usize>,
    },
    /// 选区已吸附到可见文本，`byte` 可直接用于按块切高亮。
    Selection {
        byte: Range<usize>,
        blocks: Vec<usize>,
    },
    /// 把这段文本交给系统剪贴板。
    ///
    /// 内核不碰剪贴板（那是宿主的能力），只负责算出「该是什么文本」：
    /// 视图里带着折叠标记，按渲染结果拼出来的文本不等于源码，复制必须走内核。
    Clipboard {
        text: String,
    },
    Conflict,
}
