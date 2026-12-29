use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use log::{info, warn};
use mdview_core::Document;
use mdview_markdown::{
    BlockFrame, BlockKind, Caret, DocumentLayout, Gravity, MarkdownParser, ParseResult, Patch,
    Selection, SourceMap, SpanKind, TableGrid, block_frames, diff_frames,
};

use crate::ports::{FileStore, Fingerprint, RenderFrame};

/// 段末 Delete 的走向，见 `AppState::block_end_delete`。
#[derive(Debug, Clone, PartialEq, Eq)]
enum BlockEndDelete {
    /// 不是块尾（或块尾不是文本块）：按普通单字符删除。
    Plain,
    /// 块尾紧邻语法块：空行是分隔，Delete 不动。
    Hold,
    /// 把下一块接成同一行（char 区间）。
    Merge(Range<usize>),
}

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
    fn placeholder(self) -> &'static str {
        match self {
            InlineKind::Strong => "粗体",
            InlineKind::Emphasis => "斜体",
            InlineKind::Strike => "删除线",
            InlineKind::Code => "代码",
        }
    }

    /// 这个片段的样式是否已经带上了该格式（判断「再按一次是取消」）。
    fn matches_style(self, style: &mdview_markdown::Style) -> bool {
        match self {
            InlineKind::Strong => style.strong,
            InlineKind::Emphasis => style.emphasis,
            InlineKind::Strike => style.strikethrough,
            InlineKind::Code => style.code,
        }
    }
}

impl ViewMode {
    fn label(self) -> &'static str {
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
    /// 源码视图整篇替换：textarea 里的就是 Markdown 源文本本身，整篇写回内核。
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
    /// byte offset（Markdown / DOM 语义）
    Click {
        byte_offset: usize,
    },
    /// 全局停靠点序号。前端已持有「停靠点 → 像素」映射，点击/拖动直接报停靠点，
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
    /// 编辑一律走增量，前端拿到它就不必重建整页。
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
        /// 光标所在的全局停靠点序号。前端用它找 `data-b` / `data-a` 节点定像素。
        stop: usize,
        char_offset: usize,
        block: Option<usize>,
        /// 块内视觉列。前端据此对齐 caret 的 x 坐标，不必自己数隐藏标记。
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
    /// 视图里带着折叠标记，前端按 DOM 拼出来的东西不等于源码，复制必须走内核。
    Clipboard {
        text: String,
    },
    Conflict,
}

pub struct AppState {
    pub document: Document,
    pub parsed: ParseResult,
    pub layout: DocumentLayout,
    pub source_map: SourceMap,
    pub mode: ViewMode,
    pub dirty: bool,
    pub path: Option<PathBuf>,
    /// 当前选区。两端是**全局停靠点索引**，不是 byte。
    pub selection: Selection,
    /// 输入法组合期间为真：所有编辑消息被吞掉，只等 `CompositionCommit` 一次性提交。
    pub composing: bool,
    /// 普通块按 `Tab` 时插入的空格数，来自偏好设置。列表仍按标记宽度缩进——
    /// `- ` 两格、`1. ` 三格，换成 4 会让子项落进标记中间。
    pub indent_width: usize,
    /// 上一次渲染的分块帧，供增量重绘求差集。
    frames: Vec<BlockFrame>,
    saved_fingerprint: Option<Fingerprint>,
    parser: MarkdownParser,
}

/// 退格 / Delete 落在标记上时，「整体删掉什么」的两种目标。
///
/// 纯字节删除在这里必错：`**粗**` 少一个 `*` 就变成可见的 `*粗**`。
enum MarkerEdit {
    /// 成对标记，两头一起抽掉
    Pair {
        open: Range<usize>,
        close: Range<usize>,
    },
    /// 独占区间：标题 / 列表 / 引用的前缀，或图片这类原子控件
    Run(Range<usize>),
}

impl MarkerEdit {
    /// 这次编辑在源码上盖住的 byte 区间，供「这段能不能删」的判断使用。
    fn byte_range(&self) -> Range<usize> {
        match self {
            MarkerEdit::Pair { open, close } => open.start..close.end,
            MarkerEdit::Run(range) => range.clone(),
        }
    }
}

/// 一行的缩进编辑：在 `at` 处删掉 `remove` 个字节、写入 `insert`。
///
/// 多行缩进先收集这些编辑，再从后往前打进文本——行首是升序的，倒着改，
/// 前面那些编辑的偏移就不会被后面的插入/删除带跑。
struct LineEdit {
    at: usize,
    remove: usize,
    insert: String,
    /// 这次编辑顺带改写成的有序序号（没有改写就是 None）。
    number: Option<u64>,
}

/// 普通行（以及 `- ` 这类两字符标记）缩进一级的宽度。
const INDENT_WIDTH: usize = 2;

/// 选区端点在一串行首编辑之后的新位置（byte，基于**新**文本）。
fn shift_by_edits(pos: usize, edits: &[LineEdit]) -> usize {
    let mut out = pos as isize;
    for edit in edits {
        if edit.at + edit.remove <= pos {
            // 编辑整体在端点之前：端点整体平移
            out += edit.insert.len() as isize - edit.remove as isize;
        } else if edit.at <= pos {
            // 端点落在被删掉的空白里：贴到编辑后的位置
            out = (edit.at + edit.insert.len()) as isize;
        }
    }
    out.max(0) as usize
}

impl AppState {
    pub fn open(content: impl AsRef<str>, path: Option<PathBuf>, files: &impl FileStore) -> Self {
        let saved_fingerprint = path.as_deref().and_then(|p| files.fingerprint(p).ok());
        let mut state = Self {
            document: Document::new(content),
            parsed: ParseResult::default(),
            layout: DocumentLayout::default(),
            source_map: SourceMap::default(),
            mode: ViewMode::Wysiwyg,
            dirty: false,
            path,
            selection: Selection::caret(0),
            composing: false,
            indent_width: INDENT_WIDTH,
            frames: Vec::new(),
            saved_fingerprint,
            parser: MarkdownParser::gfm(),
        };
        state.reparse();
        state
    }

    /// 骨架：同步全量重解析，保证可测试与确定性。
    /// 生产实现改为「脏块失效 + 后台增量解析 + Revision 校验后回写」。
    fn reparse(&mut self) {
        let source = self.document.text();
        self.parsed = self.parser.parse(&source);
        self.source_map = self.parsed.source_map();
        self.layout = DocumentLayout::build(&source, &self.parsed);
        self.frames = block_frames(&source, &self.parsed, &self.layout);
    }

    /// 当前渲染帧（每块一份 HTML + 全局停靠点区间）。
    pub fn frames(&self) -> &[BlockFrame] {
        &self.frames
    }

    /// 正文字数：按块的可见文本统计，不含 Markdown 标记与空白。
    ///
    /// 不数源码里的 `#`、`**`、表格竖线——用户看到的是投影，字数就该是
    /// 投影的规模。图片计 alt 文本，分隔线/任务框计零（`plain_text` 已处理）。
    pub fn word_count(&self) -> usize {
        self.parsed
            .blocks
            .iter()
            .map(|block| {
                block
                    .plain_text()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .count()
            })
            .sum()
    }

    pub fn render_frame(&self) -> RenderFrame {
        RenderFrame {
            revision: self.document.revision().0,
            html: self.parsed.to_html(&self.document.text()),
            blocks: self.parsed.blocks.len(),
            mode: self.mode.label(),
        }
    }

    /// 当前磁盘内容是否与上次保存的指纹不一致（即被外部修改）。
    ///
    /// 供 Watcher 检测到文件事件后二次确认：自己保存产生的事件到达时指纹
    /// 已被刷新，会被这里挡掉，只有真正的外部改动才会上报给 UI。
    pub fn externally_modified(&self, files: &impl FileStore) -> bool {
        let Some(path) = self.path.as_ref() else {
            return false;
        };
        match self.saved_fingerprint {
            Some(expected) => files
                .fingerprint(path)
                .map(|now| now != expected)
                .unwrap_or(true), // 文件读不到（如被删）也算变化
            None => files.fingerprint(path).is_ok(), // 原本无文件，现在有了
        }
    }

    /// 文件在磁盘上被重命名 / 移动之后同步文档路径与指纹。
    ///
    /// 不改正文、撤销栈与脏标记：重命名不会改变文件内容，脏文档重命名后
    /// 仍然是脏的，下次保存会写到新路径；干净文档的指纹刷新成新路径的指纹，
    /// 外部修改监听不会把这次改名误报成冲突。
    pub fn repath(&mut self, path: PathBuf, files: &impl FileStore) {
        self.saved_fingerprint = files.fingerprint(&path).ok();
        self.path = Some(path);
    }

    /// 写盘并刷新路径/指纹/脏标记。`Save` 与 `SaveTo` 共用这一段。
    ///
    /// 写成功才改绑路径：失败时文档仍指向原文件，用户可以换个地方再存，
    /// 也不会因为一次失败的另存为把标题栏改成别人的名字。
    fn save_into(&mut self, path: &Path, files: &impl FileStore) -> Vec<Effect> {
        if let Err(err) = files.save(path, &self.document.text()) {
            warn!("写入失败 {}: {err}", path.display());
            return vec![Effect::WriteFailed {
                message: format!("保存失败：{err}"),
            }];
        }
        info!(
            "已保存 {}（revision={}）",
            path.display(),
            self.document.revision().0
        );
        self.path = Some(path.to_path_buf());
        self.saved_fingerprint = files.fingerprint(path).ok();
        self.dirty = false;
        vec![Effect::Persist]
    }

    pub fn update(&mut self, msg: Message, files: &impl FileStore) -> Vec<Effect> {
        let is_undo = matches!(&msg, Message::Undo);
        match msg {
            Message::Edit { span, insert } => self.apply(span, &insert),
            Message::ReplaceSource { text } => {
                let len = self.document.len_chars();
                self.apply(0..len, &text)
            }
            Message::InsertText { text } => self.insert_text(&text),
            Message::Backspace => self.delete_backward(),
            Message::DeleteForward => self.delete_forward(),
            Message::Newline => self.newline(),
            Message::HardBreak => self.hard_break(),
            Message::MoveCaret { delta, extend } => self.move_caret(delta, extend),
            Message::CompositionStart => {
                self.composing = true;
                // 不重绘：preedit 交给浏览器自己渲染，内核此时不得插手 DOM
                Vec::new()
            }
            Message::CompositionCommit { text } => {
                self.composing = false;
                self.insert_text(&text)
            }
            // 取消候选（Esc、失焦）：必须复位 composing。漏了这一条，
            // 内核会永远停在挂起态，之后所有输入被静默吞掉。
            Message::CompositionCancel => {
                self.composing = false;
                Vec::new()
            }
            Message::Undo | Message::Redo => {
                let changed = if is_undo {
                    self.document.undo().is_some()
                } else {
                    self.document.redo().is_some()
                };
                if !changed {
                    return Vec::new();
                }
                self.dirty = true;
                self.reparse();
                // 撤销会改变块数，旧停靠点索引可能越界，先夹紧再报光标
                self.clamp_selection();
                vec![Effect::Render, self.cursor_effect()]
            }
            Message::SetMode(mode) => {
                self.mode = mode;
                vec![Effect::Render]
            }
            Message::Save => {
                let Some(path) = self.path.clone() else {
                    // 没有路径 ≠ 保存成功。什么都不动，等宿主拿到路径补发 SaveTo。
                    return vec![Effect::NeedsPath];
                };
                if let Some(expected) = self.saved_fingerprint {
                    match files.fingerprint(&path) {
                        Ok(now) if now != expected => {
                            warn!("保存被拒：{} 已被外部修改", path.display());
                            return vec![Effect::Conflict];
                        }
                        // 文件被外部删除：允许直接写回重建。若也按冲突处理，
                        // 用户点「保存」只会一直弹冲突，只能「另存为」。
                        Err(err) if err.is_not_found() => {}
                        // 其它读失败（权限、盘符离线）：内容状态未知，不覆盖。
                        Err(err) => {
                            warn!("保存被拒：{} 指纹读不到（{err}）", path.display());
                            return vec![Effect::Conflict];
                        }
                        Ok(_) => {}
                    }
                }
                self.save_into(&path, files)
            }
            // 另存为：目标文件原有内容不参与冲突判定。可能覆盖什么，宿主
            // 在对话框阶段已经问过用户了，内核再拦一次只会让人没法另存。
            Message::SaveTo { path } => self.save_into(&path, files),
            Message::Click { byte_offset } => {
                // 点击点可能落在被折叠的标记里（`**` 的中间），先吸附到可见停靠点，
                // 否则光标会被塞进标记内部，下一次输入就把 `**` 拆散。
                let (block, visual, snapped, global) =
                    match self.layout.stop_at_byte(byte_offset, Gravity::Upstream) {
                        Some(global) => {
                            let (id, local) = self
                                .layout
                                .locate(global)
                                .expect("全局停靠点必定能定位回块");
                            (
                                Some(id.0),
                                self.layout.layout(id).and_then(|l| l.visual(local)),
                                self.layout.byte(global).unwrap_or(byte_offset),
                                global,
                            )
                        }
                        None => (None, None, byte_offset, 0),
                    };
                self.selection = Selection::caret(global);
                // byte -> char 换算：中文文档不做这一步会定位到错误的字。
                let char_offset = self.document.byte_to_char(snapped);
                vec![Effect::MoveCursor {
                    stop: global,
                    char_offset,
                    block,
                    visual,
                }]
            }
            Message::SetCaret { stop, extend } => {
                let last = self.layout.stops().saturating_sub(1);
                let stop = stop.min(last);
                if extend {
                    self.selection.head = stop;
                } else {
                    self.selection = Selection::caret(stop);
                }
                let mut effects = vec![self.cursor_effect()];
                if let Some(sel) = self.selection_effect() {
                    effects.push(sel);
                }
                effects
            }
            Message::Select { anchor, head } => {
                let snap = |byte| {
                    self.layout
                        .stop_at_byte(byte, Gravity::Upstream)
                        .unwrap_or(0)
                };
                self.selection = Selection::new(snap(anchor), snap(head));
                self.selection_effect().into_iter().collect()
            }
            Message::SelectAll => {
                // 整篇 = 首个停靠点到最后一个停靠点。文档末尾的零长块也有停靠点，
                // 所以「最后一行的换行符」也在区间里，复制出来是完整源码。
                //
                // 方向刻意是「锚点在文末、光标在文首」：光标画在哪儿，输入法的
                // 候选窗就弹在哪儿，而全选之后打字是从文首开始替换的——把光标
                // 放在文末会让候选窗飘到最后一屏去。
                let last = self.layout.stops().saturating_sub(1);
                self.selection = Selection::new(last, 0);
                // 不报 `MoveCursor`：落点由 head 决定，Session 会自己回填；
                // 这里再发一条只是重复
                self.selection_effect().into_iter().collect()
            }
            Message::Copy => self
                .selection_text()
                .map(|text| vec![Effect::Clipboard { text }])
                .unwrap_or_default(),
            Message::Cut => self.cut(),
            Message::TableMoveCell { delta } => self.table_move_cell(delta),
            Message::Indent { outdent } => self.indent(outdent),
            Message::SetIndentWidth { width } => {
                self.indent_width = width.clamp(1, 8);
                Vec::new()
            }
            Message::EditLink {
                stop,
                url,
                text,
                remove,
            } => self.edit_link(stop, url, text, remove),
            Message::ToggleInline { kind } => self.toggle_inline(kind),
            Message::InsertLink { url, text } => self.insert_link(&url, text),
            Message::InsertImage { src, alt } => self.insert_image(&src, alt),
            Message::InsertBlock { kind } => self.insert_block(kind),
            Message::TableInsertRow { after } => self.table_insert_row(after),
            Message::TableDeleteRow => self.table_delete_row(),
            Message::TableInsertColumn { after } => self.table_insert_column(after),
            Message::TableDeleteColumn => self.table_delete_column(),
            Message::TableSortColumn { descending } => self.table_sort_column(descending),
            Message::Reload { content } => {
                self.document = Document::new(content);
                self.reparse();
                self.clamp_selection();
                self.dirty = false;
                // 内容来自磁盘：不刷新指纹的话，下一次保存会把自己刚读的版本
                // 当成「外部改动」，弹出假的冲突提示。
                self.saved_fingerprint = self
                    .path
                    .as_ref()
                    .and_then(|path| files.fingerprint(path).ok());
                vec![Effect::Render, self.cursor_effect()]
            }
        }
    }

    // ---- 编辑闭环 -------------------------------------------------------

    /// 唯一的文本写入口：一次事务 = 一步撤销，之后统一重解析、重定位光标、求增量帧。
    fn apply(&mut self, span: Range<usize>, insert: &str) -> Vec<Effect> {
        self.apply_with_caret(span, insert, None)
    }

    /// `caret` 为 `None` 时落在插入文本之后（普通输入）；显式给出时用于
    /// 「成对删标记」——删掉 `**` 后光标必须留在词首，而不是跳到词尾。
    fn apply_with_caret(
        &mut self,
        span: Range<usize>,
        insert: &str,
        caret: Option<usize>,
    ) -> Vec<Effect> {
        let caret = caret.unwrap_or(span.start + insert.chars().count());
        self.apply_with_selection(span, insert, caret, caret)
    }

    /// 与 [`Self::apply_with_caret`] 同一个写入口，但两端分别落在 `anchor` / `head`
    /// （**新文本**里的 char 偏移），用来在多行缩进之后把选区原样保留下来。
    fn apply_with_selection(
        &mut self,
        span: Range<usize>,
        insert: &str,
        anchor: usize,
        head: usize,
    ) -> Vec<Effect> {
        if span.is_empty() && insert.is_empty() {
            return Vec::new();
        }
        if self.document.edit(span.clone(), insert).is_err() {
            return Vec::new();
        }
        self.dirty = true;
        // 先摘走旧帧再重解析，避免为求差集克隆整份 HTML
        let old = std::mem::take(&mut self.frames);
        self.reparse();
        let anchor = self.stop_at_char(anchor);
        let head = self.stop_at_char(head);
        self.selection = Selection::new(anchor, head);
        let revision = self.document.revision().0;
        let mut effects = vec![
            Effect::ScheduleParse { revision },
            Effect::Patch {
                revision,
                patch: diff_frames(&old, &self.frames),
            },
            self.cursor_effect(),
        ];
        if let Some(sel) = self.selection_effect() {
            effects.push(sel);
        }
        effects
    }

    // ---- 表格编辑 -------------------------------------------------------

    /// 光标所在表格的 (块索引, 当前 byte, 行, 列)。不在表格里返回 None。
    fn caret_table_cell(&self) -> Option<(usize, usize, usize, usize)> {
        let (id, _) = self.layout.locate(self.selection.head)?;
        // `DocumentLayout::byte` 吃的是**全局**停靠点；`locate` 返回的块内序号
        // 直接传进去会在第二个块之后整段错位（Tab 把光标拉回表格开头）。
        let byte = self.layout.byte(self.selection.head)?;
        let block = self.parsed.blocks.get(id.0)?;
        if !matches!(block.kind, BlockKind::Table) {
            return None;
        }
        let (row, col) = block.table.as_ref()?.locate_nearest(byte)?;
        Some((id.0, byte, row, col))
    }

    /// 整块替换，光标用**新文本内**的 byte 偏移表示。
    ///
    /// 不能先把光标当旧文档的 byte 换算：列/行操作会改变块内长度，
    /// 旧映射到不了新位置（插列后光标会飘回表头，插行后会停在旧行）。
    fn replace_block_text(
        &mut self,
        block: Range<usize>,
        new_text: &str,
        caret_in_new: usize,
    ) -> Vec<Effect> {
        let start = self.document.byte_to_char(block.start);
        let end = self.document.byte_to_char(block.end);
        let offset = new_text
            .get(..caret_in_new)
            .map(|head| head.chars().count())
            .unwrap_or_else(|| new_text.chars().count());
        self.apply_with_caret(start..end, new_text, Some(start + offset))
    }

    /// Tab / Shift+Tab：在当前表格里跨一格。
    fn table_move_cell(&mut self, delta: i32) -> Vec<Effect> {
        let Some((id, _, row, col)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let grid = self.parsed.blocks[id].table.as_ref().unwrap();
        let target = if delta > 0 {
            grid.next_cell(row, col)
        } else {
            grid.prev_cell(row, col)
        };
        let Some((row, col)) = target else {
            return Vec::new();
        };
        let Some(byte) = grid.caret_byte(&src, row, col) else {
            return Vec::new();
        };
        let Some(global) = self.layout.stop_at_byte(byte, Gravity::Upstream) else {
            return Vec::new();
        };
        self.selection = Selection::caret(global);
        vec![self.cursor_effect()]
    }

    /// 表格源码按行切开。块区间已去掉尾部换行，所以最后一行不带 `\n`。
    ///
    /// 行尾的 `\r` 一并去掉：CRLF 文件里它会被 `delimiter_cells` 当成一列，
    /// 插/删列时把 `| --- |` 写成 `| --- | --- |\r|`，整张表退化成段落。
    /// 拼回去时由 [`Self::line_break`] 还原原来的行尾符。
    fn table_lines(src: &str, range: &Range<usize>) -> Vec<String> {
        let mut out = Vec::new();
        let mut start = range.start;
        for index in range.start..range.end {
            if src.as_bytes().get(index) == Some(&b'\n') {
                out.push(src[start..index].trim_end_matches('\r').to_owned());
                start = index + 1;
            }
        }
        if start < range.end {
            out.push(src[start..range.end].trim_end_matches('\r').to_owned());
        }
        out
    }

    /// 这个块用的是什么行尾符。整块替换时沿用原文，别把 CRLF 文件悄悄改成 LF。
    fn line_break(src: &str, range: &Range<usize>) -> &'static str {
        if src
            .get(range.clone())
            .is_some_and(|text| text.contains("\r\n"))
        {
            "\r\n"
        } else {
            "\n"
        }
    }

    /// 文档整体的行尾符：看第一个换行符前面是不是 `\r`。
    ///
    /// 插入**新块**时用这个而不是 [`Self::line_break`]：当前块可能只有一行
    /// 文字（块范围里根本没有换行），按块判定会把 CRLF 文件的新块写成 LF。
    fn document_line_break(src: &str) -> &'static str {
        match src.find('\n') {
            Some(index) if index > 0 && src.as_bytes()[index - 1] == b'\r' => "\r\n",
            _ => "\n",
        }
    }

    /// 按原文行尾符把行拼回去，同时给出每行在结果里的起始偏移。
    fn join_lines(eol: &str, lines: &[String]) -> (String, Vec<usize>) {
        let capacity = lines.iter().map(|line| line.len() + eol.len()).sum();
        let mut text = String::with_capacity(capacity);
        let mut starts = Vec::with_capacity(lines.len());
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                text.push_str(eol);
            }
            starts.push(text.len());
            text.push_str(line);
        }
        (text, starts)
    }

    /// 逻辑行号 → 源码行号。表格第 0 行是表头，第 1 行是 `---` 分隔行。
    fn table_source_row(row: usize) -> usize {
        if row == 0 { 0 } else { row + 1 }
    }

    /// 整块替换表格源码，并把光标放到新表格第 `line` 行的第 `col` 格。
    ///
    /// 光标偏移是**新文本内**的，所以必须走 [`Self::replace_block_text`]：
    /// 按旧文档换算的话，行数一变（插行/删行）光标就落到别的行。
    fn replace_table(
        &mut self,
        block: usize,
        lines: &[String],
        line: usize,
        col: usize,
    ) -> Vec<Effect> {
        let src = self.document.text();
        let block_range = self.parsed.blocks[block].byte.clone();
        let (new_text, starts) = Self::join_lines(Self::line_break(&src, &block_range), lines);
        let line_start = starts.get(line).copied().unwrap_or(0);
        let line_text = lines.get(line).map(String::as_str).unwrap_or("");
        // 光标落在第 col 个 `|` 之后、跳过填充空格
        let mut cell_byte = line_start;
        let mut relative = 0usize;
        let mut pipes = 0usize;
        for (offset, ch) in line_text.char_indices() {
            if ch == '|' {
                pipes += 1;
                if pipes == col + 1 {
                    cell_byte = line_start + offset + 1;
                    relative = offset + 1;
                    break;
                }
            }
        }
        while line_text.as_bytes().get(relative) == Some(&b' ') {
            cell_byte += 1;
            relative += 1;
        }
        self.replace_block_text(block_range, &new_text, cell_byte)
    }

    /// Tab / Shift+Tab：**行级缩进命令**，不是「输入两个空格」。
    ///
    /// 有选区时选区只决定动哪几行，一个字都不改（Tab 加一级、Shift+Tab 减一级，
    /// 严格互逆）；无选区时只动光标所在行。
    ///
    /// 缩进量按行首标记的宽度算：`- ` 是 2、`1. ` 是 3、`10. ` 是 4。固定两格对
    /// 有序列表是不够的——`1. 甲\n  2. 乙` 解析出来层级仍是 0，用户看到缩进却
    /// 没嵌套。引用块里的列表（`> - 甲`）则要把空格插在 `> ` 之后，插在行首
    /// 会把整个引用缩进去。
    fn indent(&mut self, outdent: bool) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        if self.selection_chars().is_some() {
            return self.indent_selection(outdent);
        }
        let Some(byte) = self.caret_byte() else {
            return Vec::new();
        };
        let Some((line_start, _)) = self.line_prefix() else {
            return Vec::new();
        };
        let Some(line) = self.line_at(line_start) else {
            return Vec::new();
        };
        // 表格行不参与缩进：行首插空格会把整行推出表格（表格的层级本来也不靠缩进）
        if self.line_is_in_table(line_start) {
            return Vec::new();
        }
        let line_end = line_start + line.len();
        // 正文里 Tab 就是在光标处插缩进（与 VSCode 一致）；列表项与反缩进走「行」的规则
        if !outdent && self.line_list_position(line_start, line_end).is_none() {
            let at = self.caret_char_offset();
            return self.apply(at..at, &" ".repeat(self.indent_width));
        }
        let src = self.document.text();
        let Some(edit) = self.line_indent_edit(&src, line_start, line_end, outdent, None) else {
            return Vec::new();
        };
        // 光标落点：行首之前的字符数 + 写入的字符数 + 被删区间之后到光标的那几个字符
        // （行首缩进全是 ASCII，字节差就是字符差）
        let tail_start = (edit.at + edit.remove).min(byte);
        let tail = if tail_start < byte {
            self.document.slice_bytes(tail_start..byte).chars().count()
        } else {
            0
        };
        let caret = self.document.byte_to_char(edit.at) + edit.insert.chars().count() + tail;
        let start = self.document.byte_to_char(edit.at);
        let end = self.document.byte_to_char(edit.at + edit.remove);
        self.apply_with_caret(start..end, &edit.insert, Some(caret))
    }

    /// 有选区时的缩进：把选区覆盖到的每一行都按行首缩进一级（或减一级）。
    ///
    /// 三件事必须一起做，否则就会出「Tab 吃掉选区」那类事故：
    ///
    /// 1. 内容一个字都不动，只在行首插/删空白；
    /// 2. 所有行一次事务写完（一次撤销）；
    /// 3. 选区两端按「自己之前插入了多少字节」平移，重新吸附回停靠点。
    fn indent_selection(&mut self, outdent: bool) -> Vec<Effect> {
        let (lo_stop, hi_stop) = self.selection.normalized();
        let (Some(lo), Some(hi)) = (self.layout.byte(lo_stop), self.layout.byte(hi_stop)) else {
            return Vec::new();
        };
        let src = self.document.text();
        let edits = self.line_indent_edits(&src, lo..hi, outdent);
        if edits.is_empty() {
            return Vec::new();
        }
        // 选区方向要保住：anchor 与 head 分别平移，不能拿归一化后的两端重建
        let anchor_byte = self.layout.byte(self.selection.anchor).unwrap_or(lo);
        let head_byte = self.layout.byte(self.selection.head).unwrap_or(hi);
        // 从后往前改：每行的编辑点都是行首，后面的先改，前面的字节偏移就不会被打乱
        let mut text = src;
        for edit in edits.iter().rev() {
            text.replace_range(edit.at..edit.at + edit.remove, &edit.insert);
        }
        // 选区端点在**新**文本里的位置：加上它之前所有编辑的长度差
        let anchor = shift_by_edits(anchor_byte, &edits);
        let head = shift_by_edits(head_byte, &edits);
        let anchor = text[..anchor].chars().count();
        let head = text[..head].chars().count();
        let len = self.document.len_chars();
        // 整篇替换是一步事务；增量帧由 diff_frames 求，只有真正变的块会重绘
        self.apply_with_selection(0..len, &text, anchor, head)
    }

    /// 选区覆盖到的行的缩进编辑（byte 偏移，按行首升序）。
    ///
    /// 规则与单光标路径一致：空行跳过、表格行跳过、顶层第一项列表跳过、
    /// 引用块里的缩进落在 `> ` 之后、列表按标记宽度缩进。
    fn line_indent_edits(&self, src: &str, range: Range<usize>, outdent: bool) -> Vec<LineEdit> {
        let mut edits = Vec::new();
        // 上一行刚被改写过的序号：连续缩进的有序项要接着数（1、2、3），
        // 而不是每行都写成 1
        let mut renumbered: Option<(usize, u64)> = None;
        let mut line_start = src
            .get(..range.start.min(src.len()))
            .and_then(|head| head.rfind('\n'))
            .map_or(0, |nl| nl + 1);
        // 选区终点落在行首时那一行不算（与 VSCode 一致，避免多缩进一行）
        while line_start < range.end && line_start < src.len() {
            let line_end = src[line_start..]
                .find('\n')
                .map_or(src.len(), |nl| line_start + nl);
            let next = match renumbered {
                Some((prev, number)) if self.same_block(prev, line_start) => Some(number + 1),
                _ => None,
            };
            match self.line_indent_edit(src, line_start, line_end, outdent, next) {
                Some(edit) => {
                    renumbered = edit.number.map(|number| (line_start, number));
                    edits.push(edit);
                }
                // 空行不断开同一段列表（松散列表的项之间就隔着空行）
                None => {
                    if !src[line_start..line_end].trim().is_empty() {
                        renumbered = None;
                    }
                }
            }
            line_start = line_end + 1;
        }
        edits
    }

    /// 两个行首是不是同一块（同一个列表被空行切成多块时，序号各自从头算）。
    fn same_block(&self, a: usize, b: usize) -> bool {
        match (
            self.source_map.block_at_byte(a),
            self.source_map.block_at_byte(b),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    fn line_indent_edit(
        &self,
        src: &str,
        line_start: usize,
        line_end: usize,
        outdent: bool,
        next_number: Option<u64>,
    ) -> Option<LineEdit> {
        if self.line_is_in_table(line_start) {
            return None;
        }
        let line = &src[line_start..line_end];
        let anchor = line_start + Self::quote_prefix_len(line);
        let body = &src[anchor..line_end];
        // 空行不缩进：否则按一次 Tab 会留下一整片「只有空格」的行
        if body.trim().is_empty() {
            return None;
        }
        let lead = body.len() - body.trim_start_matches([' ', '\t']).len();
        let unit = Self::marker_width(body).unwrap_or(self.indent_width);
        if outdent {
            let list = self.line_list_position(line_start, line_end);
            if lead == 0 || matches!(list, Some((0, _))) {
                return None;
            }
            let ws = if body.starts_with('\t') {
                1
            } else {
                lead.min(unit)
            };
            let mut remove = ws;
            let mut insert = " ".repeat(lead - ws);
            let mut number = None;
            // 序号还原：Tab 把「父级首个子项」改写成了 1，反缩进时按上一项 +1 补回来，
            // 这样 Tab / Shift+Tab 才是真正互逆的。同一批里上一行刚改过就接着数；
            // 否则只补我们自己写进去的 `1`，用户自己写的数字一律不动。
            if let Some((digits, current)) = Self::number_at(src, line_start) {
                let restored = next_number.or_else(|| {
                    (current == 1)
                        .then(|| self.outdent_number(src, line_start, line_end))
                        .flatten()
                });
                if let Some(value) = restored {
                    remove = lead + digits;
                    insert.push_str(&value.to_string());
                    number = Some(value);
                }
            }
            return Some(LineEdit {
                at: anchor,
                remove,
                insert,
                number,
            });
        }
        if matches!(
            self.line_list_position(line_start, line_end),
            Some((0, true))
        ) {
            return None;
        }
        let mut remove = 0;
        let mut insert = " ".repeat(unit);
        let mut number = None;
        // 有序项缩进成父级的第一个子项时必须改写成 `1`：`   2. 乙` 打断不了上一项
        // 的段落，pulldown 会把它当成续行——用户看到缩进，层级一点没变。
        // 同一批里连续缩进的兄弟项接着数（1、2、3），不是每行都写成 1。
        if let Some(digits) = self.first_child_number_len(src, line_start, line_end) {
            let value = next_number.unwrap_or(1);
            remove = lead + digits;
            insert.push_str(&value.to_string());
            number = Some(value);
        }
        Some(LineEdit {
            at: anchor,
            remove,
            insert,
            number,
        })
    }

    /// 这一行缩进后会成为「父级的第一个子项」且序号不是 1 时，返回数字的字节长度。
    ///
    /// CommonMark 只允许以 `1` 开头的列表打断段落，所以嵌套列表的第一项必须是 1，
    /// 否则整行退化成上一项的续行。前一项已经是同一层的兄弟时保持原序号。
    fn first_child_number_len(
        &self,
        src: &str,
        line_start: usize,
        line_end: usize,
    ) -> Option<usize> {
        let id = self.source_map.block_at_byte(line_start)?;
        let items = self
            .parsed
            .blocks
            .get(id.0)?
            .list
            .as_ref()?
            .items
            .as_slice();
        let index = self.list_item_index(id.0, line_start, line_end)?;
        let item = items.get(index)?;
        if !item.ordered {
            return None;
        }
        if index > 0 && items[index - 1].depth == item.depth + 1 {
            return None;
        }
        let line = &src[line_start..line_end];
        let body = &line[Self::quote_prefix_len(line)..];
        let body = body.trim_start_matches([' ', '\t']);
        let digits = body.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || &body[..digits] == "1" {
            return None;
        }
        // 数字后面必须紧跟 `.` 或 `)`，再跟一个空白，才是列表标记。
        // 只数前导数字会把 `2026 年` 这种续行也当成有序项，缩进时把年份改成 `1`。
        let marker = &body[digits..];
        let rest = marker
            .strip_prefix('.')
            .or_else(|| marker.strip_prefix(')'))?;
        if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
            return None;
        }
        Some(digits)
    }

    /// 反缩进时要补回的序号（上一项 / 父项的序号 + 1）。
    ///
    /// 只在「本项是有序项、且缩进过」时给出；是否真的改写由调用方按
    /// 「当前是不是 1」或「同一批里刚改过」决定。
    fn outdent_number(&self, src: &str, line_start: usize, line_end: usize) -> Option<u64> {
        let id = self.source_map.block_at_byte(line_start)?;
        let items = self
            .parsed
            .blocks
            .get(id.0)?
            .list
            .as_ref()?
            .items
            .as_slice();
        let index = self.list_item_index(id.0, line_start, line_end)?;
        let item = items.get(index)?;
        if !item.ordered || item.depth == 0 {
            return None;
        }
        let prev = items[..index]
            .iter()
            .rev()
            .find(|other| other.depth == item.depth)
            .or_else(|| {
                // 它是父级的第一个子项：按父项的序号 +1 接上
                items[..index]
                    .iter()
                    .rev()
                    .find(|other| other.depth < item.depth)
            })?;
        let (_, prev_number) = Self::number_at(src, prev.byte)?;
        Some(prev_number + 1)
    }

    /// 某一行（或某一项的标记处）的有序序号：`(数字字节数, 值)`。
    ///
    /// 只借源文本、不切字符串：整篇选区里每行都要问一次，按 `slice_bytes` 实现
    /// 会退化成「每行复制一遍剩余文档」。
    fn number_at(src: &str, byte: usize) -> Option<(usize, u64)> {
        let tail = src.get(byte..)?;
        let body = tail.trim_start_matches([' ', '\t']);
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        // 标记后面必须跟分隔符，否则只是恰好以数字开头的正文
        let delim = body.as_bytes().get(digits).copied()?;
        if delim != b'.' && delim != b')' {
            return None;
        }
        Some((digits, body[..digits].parse().ok()?))
    }

    /// 光标所在行（不含换行符）。
    fn line_at(&self, line_start: usize) -> Option<String> {
        let end = self.document.len_bytes();
        if line_start >= end {
            return None;
        }
        let tail = self.document.slice_bytes(line_start..end);
        Some(match tail.find('\n') {
            Some(nl) => tail[..nl].to_owned(),
            None => tail,
        })
    }

    /// 行首的引用前缀长度：`>` 加其后至多一个空格，可重复。
    ///
    /// `> - 甲` 的缩进必须落在 `> ` 之后（`>   - 甲`），插在行首只会把整段引用
    /// 缩进去，列表层级一点没变。
    fn quote_prefix_len(line: &str) -> usize {
        let mut len = 0usize;
        let mut rest = line;
        loop {
            let trimmed = rest.trim_start_matches([' ', '\t']);
            // 只有「空白 + `>`」才算引用前缀：普通行的行首空白属于缩进本身，
            // 不能算进来（否则 `  - 乙` 的 body 会被当成 `- 乙`，缩进量永远读成 0）
            let Some(after) = trimmed.strip_prefix('>') else {
                break;
            };
            len += (rest.len() - trimmed.len()) + 1;
            rest = after;
            if let Some(after) = rest.strip_prefix(' ') {
                len += 1;
                rest = after;
            }
        }
        len
    }

    /// 列表标记的宽度（`- ` = 2、`1. ` = 3、`10. ` = 4），不是列表行返回 None。
    ///
    /// 这个宽度就是「缩进一级」要补的空格数：`1. ` 只补两格时 pulldown 仍把下一行
    /// 当作同级项（层级 `[0,0]`），用户看到缩进了、结构却没变。
    fn marker_width(body: &str) -> Option<usize> {
        let rest = body.trim_start_matches([' ', '\t']);
        if let Some(after) = rest.strip_prefix(['-', '*', '+'])
            && after.starts_with(' ')
        {
            return Some(2);
        }
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let delim = rest[digits..].chars().next()?;
        if delim != '.' && delim != ')' {
            return None;
        }
        rest[digits + 1..].starts_with(' ').then_some(digits + 2)
    }

    /// 这一行是不是表格里的行：表格行的行首缩进会把整行推出表格。
    fn line_is_in_table(&self, line_start: usize) -> bool {
        self.source_map
            .block_at_byte(line_start)
            .and_then(|id| self.parsed.blocks.get(id.0))
            .is_some_and(|block| matches!(block.kind, BlockKind::Table))
    }

    /// 这一行在列表里的 (层级, 是否本块第一项)；不是列表项返回 None。
    ///
    /// 用 `Block::list` 而不是块类型判定：`> - 甲` 的块类型是引用，
    /// 列表信息挂在块上但块本身不是 `BlockKind::List`。
    fn line_list_position(&self, line_start: usize, line_end: usize) -> Option<(usize, bool)> {
        let id = self.source_map.block_at_byte(line_start)?;
        let block = self.parsed.blocks.get(id.0)?;
        if block.list.as_ref()?.items.is_empty() {
            return None;
        }
        Some(self.list_position(id.0, line_start, line_end))
    }

    /// 当前行在列表里的「层级 / 是否本块第一项」。找不到时按顶层第一项处理。
    ///
    /// `ListItem.byte` 指向的是这一项的行内标记（`-` / `1.`），不是行首：
    /// 缩进过的列表项在行首之后还有空白，直接拿 `byte <= line_start` 比较会把
    /// 它认成上一项。这里先找「同一行上、位于行首之后」的那一项。
    fn list_position(&self, block: usize, line_start: usize, line_end: usize) -> (usize, bool) {
        let Some(list) = self.parsed.blocks[block].list.as_ref() else {
            return (0, true);
        };
        self.list_item_index(block, line_start, line_end)
            .and_then(|i| list.items.get(i).map(|item| (item.depth, i == 0)))
            .unwrap_or((0, true))
    }

    /// 这一行是列表里的第几项（`ListItem` 的下标）。
    ///
    /// `ListItem.byte` 指向的是这一项的行内标记（`-` / `1.`），不是行首：
    /// 缩进过的列表项在行首之后还有空白，直接拿 `byte <= line_start` 比较会把
    /// 它认成上一项。这里先找「同一行上、位于行首之后」的那一项。
    fn list_item_index(&self, block: usize, line_start: usize, line_end: usize) -> Option<usize> {
        let list = self.parsed.blocks.get(block)?.list.as_ref()?;
        list.items
            .iter()
            .position(|item| item.byte >= line_start && item.byte < line_end)
            .or_else(|| list.items.iter().rposition(|item| item.byte <= line_start))
    }

    /// 改链接 / 图片。`stop` 只需要落在目标内部，片段由内核自己找。
    ///
    /// 整段重写成 `[label](url)` / `![alt](url)`，而不是去改 URL 那几十个字节：
    /// 引用式链接、带标题的链接、含行内标记的 label 都能一次收敛成规范形式，
    /// 也不会因为括号/空格把语法拆坏。删除链接保留 label（文字还在），
    /// 删除图片则整段移除。
    fn edit_link(
        &mut self,
        stop: usize,
        url: Option<String>,
        text: Option<String>,
        remove: bool,
    ) -> Vec<Effect> {
        let Some(byte) = self.layout.byte(stop) else {
            return Vec::new();
        };
        let Some((id, _)) = self.layout.locate(stop) else {
            return Vec::new();
        };
        let Some(block) = self.parsed.blocks.get(id.0) else {
            return Vec::new();
        };
        // 链接的每个字符各成片段，但只有 Link / Image 片段的 byte 覆盖整段语法。
        // 允许 `byte == span.end`：光标停在图片右侧端点时也算点中了它。
        let Some(span) = block.spans.iter().find(|span| {
            matches!(span.kind, SpanKind::Link | SpanKind::Image)
                && span.byte.start <= byte
                && byte <= span.byte.end
        }) else {
            return Vec::new();
        };
        let image = matches!(span.kind, SpanKind::Image);
        let src = self.document.text();
        // Link 片段只覆盖 label 文本，方括号与 `](url)` 在标记表里；要整段重写，
        // 得把这一对标记一起圈进来。图片是原子片段，本身就覆盖 `![alt](url)`。
        let pair = if image {
            None
        } else {
            block
                .markers
                .iter()
                .filter(|pair| {
                    pair.open.end <= span.byte.start && span.byte.end <= pair.close.start
                })
                .min_by_key(|pair| pair.close.start - pair.open.start)
        };
        let (range, old_text) = match pair {
            Some(pair) => (
                pair.open.start..pair.close.end,
                src.get(pair.open.end..pair.close.start)
                    .unwrap_or(&span.text)
                    .to_owned(),
            ),
            None => (span.byte.clone(), span.text.clone()),
        };
        let old_url = span.style.link.clone().unwrap_or_default();
        let label = text.unwrap_or(old_text);
        let url = url.unwrap_or(old_url);
        let replacement = if remove {
            if image { String::new() } else { label }
        } else if image {
            format!("![{}]({})", escape_label(&label), escape_url(&url))
        } else {
            format!("[{}]({})", escape_label(&label), escape_url(&url))
        };
        let start = self.document.byte_to_char(range.start);
        let end = self.document.byte_to_char(range.end);
        self.apply_with_caret(start..end, &replacement, Some(start))
    }

    // ---- 插入 -----------------------------------------------------------

    /// 插入点的 (char 区间, byte 区间)。有选区时是整段选区，否则是收起的
    /// 光标。光标落在折叠标记内部时返回 None——`**` 的两个星之间插进一对
    /// 标记，两对会成为共用定界符，结构当场歪掉（与 `ToggleInline` 同源）。
    fn insert_span(&self) -> Option<(Range<usize>, Range<usize>)> {
        if let Some(chars) = self.selection_chars() {
            let start = self.document.char_to_byte(chars.start);
            let end = self.document.char_to_byte(chars.end);
            // 跨块选区：`[甲\n\n乙](url)` 会把两段并进一个链接，语义直接变了。
            // 表格跨格同理，方括号套住竖线会把表拆开（与 `ToggleInline` 一套判定）。
            let block = self.block_covering(start, end)?;
            if matches!(self.parsed.blocks[block].kind, BlockKind::Table)
                && self.table_locked_selection(&chars)
            {
                return None;
            }
            return Some((chars, start..end));
        }
        let byte = self.caret_byte()?;
        if self.block_covering(byte, byte).is_some_and(|block| {
            let block = &self.parsed.blocks[block];
            block.marker_pair_at(byte).is_some() || block.hidden_range_at(byte).is_some()
        }) {
            return None;
        }
        let at = self.document.byte_to_char(byte);
        Some((at..at, byte..byte))
    }

    /// 插入链接 `[文字](地址)`。有选区时把选中的文字搬进 label，
    /// 光标落到链接之后（接着打字不会掉进方括号里）。
    fn insert_link(&mut self, url: &str, text: Option<String>) -> Vec<Effect> {
        if self.composing || url.trim().is_empty() {
            return Vec::new();
        }
        let Some((span, bytes)) = self.insert_span() else {
            return Vec::new();
        };
        let selected = if bytes.is_empty() {
            String::new()
        } else {
            self.document.slice_bytes(bytes)
        };
        let label = text
            .filter(|value| !value.is_empty())
            .or_else(|| (!selected.is_empty()).then_some(selected))
            .unwrap_or_else(|| url.to_owned());
        let source = format!("[{}]({})", escape_label(&label), escape_url(url));
        let caret = span.start + source.chars().count();
        self.apply_with_caret(span, &source, Some(caret))
    }

    /// 插入图片 `![alt](src)`。`src` 是宿主已经定好的地址（见 `Message::InsertImage`）。
    fn insert_image(&mut self, src: &str, alt: Option<String>) -> Vec<Effect> {
        if self.composing || src.trim().is_empty() {
            return Vec::new();
        }
        let Some((span, bytes)) = self.insert_span() else {
            return Vec::new();
        };
        let selected = if bytes.is_empty() {
            String::new()
        } else {
            self.document.slice_bytes(bytes)
        };
        let label = alt
            .filter(|value| !value.is_empty())
            .or_else(|| (!selected.is_empty()).then_some(selected))
            .unwrap_or_default();
        let source = format!("![{}]({})", escape_label(&label), escape_url(src));
        let caret = span.start + source.chars().count();
        self.apply_with_caret(span, &source, Some(caret))
    }

    /// 块级插入。三条规则：
    ///
    /// 1. 当前块是空段落 → 直接把它改成新块（用户在空行上按插入，不该再多一行）；
    /// 2. 否则在当前块**之后**另起一块，中间补一个空行——列表与引用的延迟续行
    ///    只有空行才断得干净，否则表格会被吸进列表项里；
    /// 3. 文档还没有任何块 → 直接写进空文档。
    fn insert_block(&mut self, kind: InsertKind) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        let src = self.document.text();
        let byte = self.caret_byte().unwrap_or(src.len());
        let block = self.block_covering(byte, byte);
        // 新块沿用**文档整体**的行尾符：当前块可能只有一行文字，块范围里
        // 根本没有换行，按块判定会把 CRLF 文件的新块写成 LF。
        let line_break = Self::document_line_break(&src);

        // 规则 1：空段落直接换掉，不留多余空行
        if let Some(id) = block {
            let range = self.parsed.blocks[id].byte.clone();
            if src
                .get(range.clone())
                .is_some_and(|text| text.trim().is_empty())
            {
                let (text, anchor, head) = Self::block_source(kind, line_break);
                let start = self.document.byte_to_char(range.start);
                let end = self.document.byte_to_char(range.end);
                return self.apply_with_selection(
                    start..end,
                    &text,
                    start + chars_before(&text, anchor),
                    start + chars_before(&text, head),
                );
            }
        }

        // 规则 2 / 3：块后另起一块
        let at = block
            .map(|id| self.parsed.blocks[id].byte.end)
            .unwrap_or_default();
        let (text, anchor, head) = Self::block_source(kind, line_break);
        // 插入点两侧都要有一个空行：前面紧贴文字时 `---` 会被读成 setext 标题，
        // 后面若有内容则会被吸进新块里。做法是「吃掉」原文这里已有的换行
        // （最多两个），再统一写成两个——原文只有一个换行时不至于叠出多余空行。
        let rest = &src[at..];
        let mut consumed = 0;
        let mut breaks = 0;
        while breaks < 2 {
            if rest[consumed..].starts_with("\r\n") {
                consumed += 2;
            } else if rest[consumed..].starts_with('\n') {
                consumed += 1;
            } else {
                break;
            }
            breaks += 1;
        }
        let mut insert = String::new();
        if !src.is_empty() {
            insert.push_str(line_break);
            insert.push_str(line_break);
        }
        let lead = insert.len();
        insert.push_str(&text);
        let start = self.document.byte_to_char(at);
        let end = self.document.byte_to_char(at + consumed);
        self.apply_with_selection(
            start..end,
            &insert,
            start + chars_before(&insert, lead + anchor),
            start + chars_before(&insert, lead + head),
        )
    }

    /// 一种块级插入的源码，以及光标落点（byte，相对该源码）。
    ///
    /// 落点返回 `anchor..head`：相等表示收起的光标，不等表示插入后整段选中
    /// 占位文字（`> 引用` / `- [ ] 任务` 这种「裸标记不成形」的块）。
    fn block_source(kind: InsertKind, line_break: &str) -> (String, usize, usize) {
        let lb = line_break;
        match kind {
            // 分隔线是原子块，光标必须落到它**之后**的一行，否则没有可落的位置
            InsertKind::ThematicBreak => {
                let text = format!("---{lb}");
                let at = text.len();
                (text, at, at)
            }
            // 空围栏是合法代码块，光标停在中间那行，直接打字就是代码内容
            InsertKind::CodeBlock => {
                let text = format!("```{lb}{lb}```");
                let at = format!("```{lb}").len();
                (text, at, at)
            }
            InsertKind::Quote => {
                let text = "> 引用".to_owned();
                (text, 2, "> 引用".len())
            }
            InsertKind::TaskList => {
                let text = "- [ ] 任务".to_owned();
                (text, 6, "- [ ] 任务".len())
            }
            InsertKind::Table { rows, cols } => {
                let cols = cols.max(1);
                let rows = rows.max(2);
                let blank = Self::blank_row(cols);
                let divider = Self::join_row(&vec![" --- "; cols]).0;
                let mut text = String::with_capacity((blank.len() + lb.len()) * rows);
                text.push_str(&blank);
                text.push_str(lb);
                text.push_str(&divider);
                for _ in 2..rows {
                    text.push_str(lb);
                    text.push_str(&blank);
                }
                // 表头第一格内：与 `cell_caret` 的规则一致，空单元格退回格内首个位置
                (text, 1, 1)
            }
        }
    }

    // ---- 行内格式 -------------------------------------------------------

    /// 切换行内格式（`Ctrl+B` / `Ctrl+I` / `Ctrl+Shift+X` / `Ctrl+E`）。
    ///
    /// 三条规则，全部走「一次事务、一步撤销」：
    /// 1. 有选区且已被同格式的标记包住 → 去掉那一对，内容原样留下；
    /// 2. 有选区但没被包住 → 两端各插一个标记，选区跟着内容平移；
    /// 3. 没有选区 → 插「标记 + 占位文字 + 标记」并选中占位，用户接着打字即替换。
    ///
    /// 第 3 条不插空容器（`****`）是硬要求：`****` 单独成段会被 pulldown 判成
    /// 分隔线，插入的一瞬间块类型就变了，光标无处可落。占位文字顺带给了
    /// 「这里要填东西」的视觉提示。
    fn toggle_inline(&mut self, kind: InlineKind) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        let marker = kind.marker();
        // char 区间给事务用，byte 区间给标记查找用；收起的光标两头相等。
        let (sel, start, end) = match self.selection_chars() {
            Some(chars) => {
                let start = self.document.char_to_byte(chars.start);
                let end = self.document.char_to_byte(chars.end);
                (chars, start, end)
            }
            None => {
                let byte = self.caret_byte().unwrap_or(0);
                let at = self.document.byte_to_char(byte);
                (at..at, byte, byte)
            }
        };
        let Some(block) = self.block_covering(start, end) else {
            return Vec::new();
        };
        // 光标若落在折叠标记内部（`**` 的两个星之间），插进去只会得到 `****粗**`。
        // 停靠点模型理论上不会给出这种位置，这条是兜底。
        if start == end
            && (self.parsed.blocks[block].marker_pair_at(start).is_some()
                || self.parsed.blocks[block].hidden_range_at(start).is_some())
        {
            return Vec::new();
        }
        // 表格跨格：`**` 落在竖线两侧会把整张表拆成两段非表格文本
        if start != end
            && matches!(self.parsed.blocks[block].kind, BlockKind::Table)
            && self.table_locked_selection(&sel)
        {
            return Vec::new();
        }

        if start == end {
            // 「再按一次取消」：光标确实停在带该样式的片段上，才去摘标记
            if let Some((open, close)) = self.caret_inline_pair(block, start, kind) {
                return self.unwrap_markers(open, close);
            }
            // 光标停在**任何**行内样式里但没找到可摘的标记（`*斜*` 的词首插
            // `**粗体**` 会得到 `***粗体**斜*`——开头三个星被 pulldown 当成
            // strong+em 共用的定界符，结构当场就歪了）。要嵌套请先选中文字。
            if self.caret_in_any_inline(block, start) {
                return Vec::new();
            }
            let text = kind.placeholder();
            let insert = format!("{marker}{text}{marker}");
            let anchor = sel.start + marker.chars().count();
            let head = anchor + text.chars().count();
            return self.apply_with_selection(sel.start..sel.start, &insert, anchor, head);
        }

        if let Some((open, close)) = self.inline_pair_around(block, start, end, marker) {
            return self.unwrap_markers(open, close);
        }
        let text = self.document.slice_bytes(start..end);
        let insert = format!("{marker}{text}{marker}");
        let anchor = sel.start + marker.chars().count();
        let head = anchor + text.chars().count();
        self.apply_with_selection(sel, &insert, anchor, head)
    }

    /// 抽出成对的标记，中间内容原样留下；选覆盖整段内容。
    fn unwrap_markers(&mut self, open: Range<usize>, close: Range<usize>) -> Vec<Effect> {
        let keep = self.document.slice_bytes(open.end..close.start);
        let span = self.document.byte_to_char(open.start)..self.document.byte_to_char(close.end);
        let start = self.document.byte_to_char(open.start);
        let head = start + keep.chars().count();
        self.apply_with_selection(span, &keep, start, head)
    }

    /// 同时覆盖 `start..end` 的块索引。`end` 是排他端，判定时退一格。
    fn block_covering(&self, start: usize, end: usize) -> Option<usize> {
        let last = end.saturating_sub(1).max(start);
        self.parsed.blocks.iter().position(|block| {
            block.byte.start <= start && start <= block.byte.end && last <= block.byte.end
        })
    }

    /// 块内找「把 `start..end` 整段包住、且标记串恰好等于 `marker`」的一对标记。
    /// 嵌套时取最内层（区间最短），先摘紧贴内容的这一层。
    fn inline_pair_around(
        &self,
        block: usize,
        start: usize,
        end: usize,
        marker: &str,
    ) -> Option<(Range<usize>, Range<usize>)> {
        let src = self.document.text();
        self.parsed
            .blocks
            .get(block)?
            .markers
            .iter()
            .filter(|pair| {
                pair.open.end <= start
                    && end <= pair.close.start
                    && src.get(pair.open.clone()) == Some(marker)
                    && src.get(pair.close.clone()) == Some(marker)
            })
            .min_by_key(|pair| pair.close.start.saturating_sub(pair.open.start))
            .map(|pair| (pair.open.clone(), pair.close.clone()))
    }

    /// 光标处的「取消该格式」目标：先确认光标停在一个带此样式的片段上，
    /// 再由片段反查包住它的那一对标记。
    fn caret_inline_pair(
        &self,
        block: usize,
        byte: usize,
        kind: InlineKind,
    ) -> Option<(Range<usize>, Range<usize>)> {
        let span = self.parsed.blocks.get(block)?.spans.iter().find(|span| {
            span.byte.start <= byte && byte <= span.byte.end && kind.matches_style(&span.style)
        })?;
        self.inline_pair_around(block, span.byte.start, span.byte.end, kind.marker())
    }

    /// 光标是否落在某个带行内格式的片段上（四种之一，链接不算——
    /// `[**粗**](url)` 是合法嵌套）。用于「不插占位、不破坏已有结构」的兜底。
    fn caret_in_any_inline(&self, block: usize, byte: usize) -> bool {
        let Some(block) = self.parsed.blocks.get(block) else {
            return false;
        };
        block
            .spans
            .iter()
            .find(|span| span.byte.start <= byte && byte <= span.byte.end)
            .is_some_and(|span| {
                span.style.strong
                    || span.style.emphasis
                    || span.style.strikethrough
                    || span.style.code
            })
    }

    /// 一行空单元格的源码：`|  |  |`。
    /// 不能写 `format!("|{}|", "  |".repeat(cols))`——每格自带一个收尾竖线，外层再包
    /// 一个就多出来一根（两列得到 `|  |  ||`）。用 `join_row` 拼，列数才和表头一致。
    fn blank_row(cols: usize) -> String {
        Self::join_row(&vec!["  "; cols]).0
    }

    fn table_insert_row(&mut self, after: bool) -> Vec<Effect> {
        let Some((id, _, row, _)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let block_range = self.parsed.blocks[id].byte.clone();
        let Some(cols) = self.parsed.blocks[id]
            .table
            .as_ref()
            .and_then(|grid| grid.rows.first())
            .map(|row| row.cells.len())
        else {
            return Vec::new();
        };
        if cols == 0 {
            return Vec::new();
        }
        let mut lines = Self::table_lines(&src, &block_range);
        // 表头后面必须紧接分隔行，新行只能插到分隔行之后（源码第 2 行）
        let at = if row == 0 {
            2
        } else {
            Self::table_source_row(row) + usize::from(after)
        };
        if at > lines.len() {
            return Vec::new();
        }
        let target_line = if row == 0 {
            at
        } else if after {
            at - 1
        } else {
            at
        };
        lines.insert(at, Self::blank_row(cols));
        self.replace_table(id, &lines, target_line, 0)
    }

    /// 表格里的回车：在当前行**下面**加一行，光标落到新行第一格。
    ///
    /// 与工具条的「插入行」不同，这里光标必须跟到新行——用户按回车就是想接着往下填。
    fn table_newline(&mut self) -> Vec<Effect> {
        let Some((id, _, row, _)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let block_range = self.parsed.blocks[id].byte.clone();
        let Some(cols) = self.parsed.blocks[id]
            .table
            .as_ref()
            .and_then(|grid| grid.rows.first())
            .map(|row| row.cells.len())
        else {
            return Vec::new();
        };
        if cols == 0 {
            return Vec::new();
        }
        let mut lines = Self::table_lines(&src, &block_range);
        // 表头之后的第一行是分隔行，新行要排在它下面
        let at = if row == 0 {
            2
        } else {
            Self::table_source_row(row) + 1
        };
        if at > lines.len() {
            return Vec::new();
        }
        lines.insert(at, Self::blank_row(cols));
        self.replace_table(id, &lines, at, 0)
    }

    fn table_delete_row(&mut self) -> Vec<Effect> {
        let Some((id, _, row, _)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let block = &self.parsed.blocks[id];
        let line = Self::table_source_row(row);
        // 表头与分隔行不能删，否则整张表就废了
        if line < 2 {
            return Vec::new();
        }
        let mut lines = Self::table_lines(&src, &block.byte);
        if line >= lines.len() {
            return Vec::new();
        }
        lines.remove(line);
        let target = (line - 1).min(lines.len() - 1);
        self.replace_table(id, &lines, target, 0)
    }

    /// 按当前列给数据行排序，表头与分隔行原地不动。
    ///
    /// 只搬**整行源码**，不重新拼单元格：`\|` 转义、行内代码、对齐空格、行尾
    /// 全都不动，撤销栈里也是一次事务。这样做还有个好处——GFM 的对齐写在分隔行，
    /// 行序变化不会破坏它。
    ///
    /// 判据：两行都能读成数字就按数值比（`10` 排在 `9` 之后，而不是按字符串
    /// 排在 `9` 前面）；否则按不区分大小写的字典序。两种判据不混用，一行数字、
    /// 一行文字时统一退回字典序，顺序才是可预期的。
    fn table_sort_column(&mut self, descending: bool) -> Vec<Effect> {
        let Some((id, _, caret_row, col)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let block = &self.parsed.blocks[id];
        let Some(grid) = block.table.as_ref() else {
            return Vec::new();
        };
        if grid.rows.len() < 3 || col >= grid.rows[0].cells.len() {
            return Vec::new();
        }
        let mut lines = Self::table_lines(&src, &block.byte);
        // 数据行与源码行必须一一对应。对不上说明这张表有本函数不认识的形态
        // （比如单元格里混进了换行），那就不排——把表改坏比如实说「不支持」更糟。
        if lines.len() != grid.rows.len() + 1 {
            return Vec::new();
        }
        let cell_text = |row: usize| -> &str {
            grid.rows[row]
                .cells
                .get(col)
                .and_then(|cell| src.get(cell.byte.clone()))
                .unwrap_or("")
                .trim()
        };
        let mut order: Vec<usize> = (1..grid.rows.len()).collect();
        order.sort_by(|&a, &b| {
            let (left, right) = (cell_text(a), cell_text(b));
            let cmp = match (Self::table_number(left), Self::table_number(right)) {
                (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
                _ => left.to_lowercase().cmp(&right.to_lowercase()),
            };
            if descending { cmp.reverse() } else { cmp }
        });
        let sorted: Vec<String> = order
            .iter()
            .map(|&row| lines[Self::table_source_row(row)].clone())
            .collect();
        for (index, line) in sorted.into_iter().enumerate() {
            lines[2 + index] = line;
        }
        // 光标跟着原来那一行走：它排到第几名，就停在第几行同一列，接着输数字
        // 不会跳回表头。
        let target = order
            .iter()
            .position(|&row| row == caret_row)
            .map_or(2, |position| 2 + position);
        self.replace_table(id, &lines, target, col)
    }

    /// 排序用的数字：**整串**都得是数字才算，`10 个` 仍按文本排。
    ///
    /// `f64::parse` 会接受 `NaN` / `inf`，这两个参与比较没有全序，直接当文本处理。
    fn table_number(text: &str) -> Option<f64> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        trimmed
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
    }

    /// 用 `TableGrid` 记下的单元格区间取出每行原文。
    ///
    /// 不能按 `|` 切分源码：GFM 允许 `\|` 转义竖线，行内代码里的 `|`
    /// （`` `a|b` ``）也不该当列边界。`TableCell::byte` 由解析器给出，只切真正的列边界。
    fn grid_cells<'a>(src: &'a str, grid: &TableGrid) -> Vec<Vec<&'a str>> {
        grid.rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| src.get(cell.byte.clone()).unwrap_or(""))
                    .collect()
            })
            .collect()
    }

    /// 分隔行（`| --- | :---: |`）不是 `TableGrid` 的行：pulldown 不给它发单元格事件。
    /// 这一行只可能由 `-`、`:`、空白和竖线组成，不存在转义竖线，按 `|` 拆是安全的。
    fn delimiter_cells(line: &str) -> Vec<&str> {
        let mut parts: Vec<&str> = line.split('|').collect();
        if parts.first() == Some(&"") {
            parts.remove(0);
        }
        if parts.last() == Some(&"") {
            parts.pop();
        }
        parts
    }

    /// 把若干单元格原文拼回 `|a|b|`，同时给出每格在新行里的起始偏移。
    fn join_row(cells: &[&str]) -> (String, Vec<usize>) {
        let capacity = 2 + cells.iter().map(|cell| cell.len() + 1).sum::<usize>();
        let mut line = String::with_capacity(capacity);
        let mut starts = Vec::with_capacity(cells.len());
        line.push('|');
        for cell in cells {
            starts.push(line.len());
            line.push_str(cell);
            line.push('|');
        }
        (line, starts)
    }

    /// 单元格内的光标落点：跳过左侧填充空格；空格填满整格时退回格内最后一个字节。
    /// 与 `TableGrid::caret_byte` 的「空单元格」规则一致。
    fn cell_caret(cell: &str) -> usize {
        let lead = cell.len() - cell.trim_start_matches([' ', '\t']).len();
        lead.min(cell.len().saturating_sub(1))
    }

    fn table_insert_column(&mut self, after: bool) -> Vec<Effect> {
        let Some((id, _, row, col)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let raw = Self::table_lines(&src, &self.parsed.blocks[id].byte);
        // 第 0 行表头、第 1 行分隔行
        let Some(delimiter_line) = raw.get(1) else {
            return Vec::new();
        };
        let delimiter = Self::delimiter_cells(delimiter_line);
        let Some(grid) = self.parsed.blocks[id].table.as_ref() else {
            return Vec::new();
        };
        let rows = Self::grid_cells(&src, grid);
        let block_range = self.parsed.blocks[id].byte.clone();
        if rows.is_empty() {
            return Vec::new();
        }

        let at = col + usize::from(after);
        let caret_line = Self::table_source_row(row);
        let mut lines: Vec<String> = Vec::with_capacity(rows.len() + 1);
        let mut caret_starts: Vec<usize> = Vec::new();

        // 表头
        let mut cells = rows[0].clone();
        cells.insert(at.min(cells.len()), "  ");
        let (line, starts) = Self::join_row(&cells);
        if caret_line == 0 {
            caret_starts = starts;
        }
        lines.push(line);

        // 分隔行：新列补一个 `---`，否则整张表不再是表格
        let mut cells = delimiter;
        cells.insert(at.min(cells.len()), " --- ");
        lines.push(format!("|{}|", cells.join("|")));

        // 数据行
        for (index, row_cells) in rows.iter().enumerate().skip(1) {
            let mut cells = row_cells.clone();
            cells.insert(at.min(cells.len()), "  ");
            let (line, starts) = Self::join_row(&cells);
            if index + 1 == caret_line {
                caret_starts = starts;
            }
            lines.push(line);
        }

        let Some(&start) = caret_starts.get(at).or_else(|| caret_starts.last()) else {
            return Vec::new();
        };
        let (new_text, starts) = Self::join_lines(Self::line_break(&src, &block_range), &lines);
        let line_start = starts.get(caret_line).copied().unwrap_or(0);
        // 新插入的格是两格空格，光标落在格内（空单元格的通行落点）
        let caret = line_start + start + Self::cell_caret("  ");
        self.replace_block_text(block_range, &new_text, caret)
    }

    fn table_delete_column(&mut self) -> Vec<Effect> {
        let Some((id, _, row, col)) = self.caret_table_cell() else {
            return Vec::new();
        };
        let src = self.document.text();
        let raw = Self::table_lines(&src, &self.parsed.blocks[id].byte);
        let Some(delimiter_line) = raw.get(1) else {
            return Vec::new();
        };
        let delimiter = Self::delimiter_cells(delimiter_line);
        let Some(grid) = self.parsed.blocks[id].table.as_ref() else {
            return Vec::new();
        };
        let rows = Self::grid_cells(&src, grid);
        let block_range = self.parsed.blocks[id].byte.clone();
        // 只剩一列时删掉就不成表了
        if rows.first().is_none_or(|cells| cells.len() <= 1) || col >= rows[0].len() {
            return Vec::new();
        }

        let caret_line = Self::table_source_row(row);
        let mut lines: Vec<String> = Vec::with_capacity(rows.len() + 1);
        let mut caret_starts: Vec<usize> = Vec::new();
        let mut caret_cells: Vec<&str> = Vec::new();

        // 表头
        let mut cells = rows[0].clone();
        cells.remove(col);
        let (line, starts) = Self::join_row(&cells);
        if caret_line == 0 {
            caret_starts = starts;
            caret_cells = cells;
        }
        lines.push(line);

        // 分隔行
        let mut cells = delimiter;
        if col < cells.len() {
            cells.remove(col);
        }
        lines.push(format!("|{}|", cells.join("|")));

        // 数据行（个别行可能比表头短，越界就原样保留）
        for (index, row_cells) in rows.iter().enumerate().skip(1) {
            let mut cells = row_cells.clone();
            if col < cells.len() {
                cells.remove(col);
            }
            let (line, starts) = Self::join_row(&cells);
            if index + 1 == caret_line {
                caret_starts = starts;
                caret_cells = cells;
            }
            lines.push(line);
        }

        let Some(&start) = caret_starts
            .get(col.saturating_sub(1))
            .or_else(|| caret_starts.last())
        else {
            return Vec::new();
        };
        let target = col
            .saturating_sub(1)
            .min(caret_cells.len().saturating_sub(1));
        let cell = caret_cells.get(target).copied().unwrap_or("");
        let (new_text, starts) = Self::join_lines(Self::line_break(&src, &block_range), &lines);
        let line_start = starts.get(caret_line).copied().unwrap_or(0);
        let caret = line_start + start + Self::cell_caret(cell);
        self.replace_block_text(block_range, &new_text, caret)
    }

    fn insert_text(&mut self, text: &str) -> Vec<Effect> {
        if self.composing || text.is_empty() {
            return Vec::new();
        }
        match self.selection_chars() {
            Some(sel) => self.apply(sel, text),
            None => {
                let at = self.caret_char_offset();
                self.apply(at..at, text)
            }
        }
    }

    /// 文本类块：Delete 在块尾时可以把下一块接上来。
    ///
    /// 代码块、表格、分隔线、HTML 块不参与——在它们两侧吞掉空行会把语法弄坏。
    fn is_text_block(kind: &BlockKind) -> bool {
        matches!(
            kind,
            BlockKind::Paragraph
                | BlockKind::Heading(_)
                | BlockKind::List { .. }
                | BlockKind::BlockQuote
                | BlockKind::FootnoteDefinition { .. }
        )
    }

    /// 表格里删除区间的合法性：只允许删**单元格内部**的字节。
    ///
    /// 表格的竖线、行尾换行与 `| --- |` 分隔行在投影里也是折叠区间 / 换行片段，
    /// 跟 `**` 前缀走的是同一套「整段抽掉」的规则——对 `**` 是对的（半个 `*` 会把
    /// 语法写坏），对表格却是灾难：抽掉两格之间的 `|` 会让两格粘成一格，抽掉行尾
    /// 换行会把分隔行一起吞掉，一张表一次退格就退化成普通段落。
    ///
    /// 非表格块、以及拿不到结构化投影的块一律放行（保持原来的删除语义）。
    fn table_delete_allowed(&self, range: &Range<usize>) -> bool {
        let Some(block) = self
            .parsed
            .blocks
            .iter()
            .find(|b| b.byte.start <= range.start && range.start < b.byte.end)
        else {
            return true;
        };
        if !matches!(block.kind, BlockKind::Table) {
            return true;
        }
        let Some(grid) = block.table.as_ref() else {
            return true;
        };
        // 起点不在任何单元格里 = 起点是竖线 / 分隔行 / 换行，属于结构
        let Some((row, col)) = grid.locate(range.start) else {
            return false;
        };
        // 终点越过本格 = 要跨过一根竖线，同样属于结构
        grid.rows[row]
            .cells
            .get(col)
            .is_some_and(|cell| range.end <= cell.byte.end)
    }

    /// char 区间换算成 byte 区间（给 `table_delete_allowed` 这类按 byte 判定的函数用）。
    fn span_bytes(&self, span: &Range<usize>) -> Range<usize> {
        self.document.char_to_byte(span.start)..self.document.char_to_byte(span.end)
    }

    /// 这个选区是否被表格结构锁住（跨格选中时禁止删除 / 分段）。
    ///
    /// 整篇选区不算：用户明确要清空文档，此时连表格一起删是预期结果；
    /// 拦住他会变成「按了没反应」，比拆表更难受。
    fn table_locked_selection(&self, sel: &Range<usize>) -> bool {
        if sel.start == 0 && sel.end == self.document.len_chars() {
            return false;
        }
        !self.table_delete_allowed(&self.span_bytes(sel))
    }

    /// 退格的起点。光标前一个字符是 `\n`、再前一个是 `\r` 时返回 `at - 2`：
    /// CRLF 是一个换行，只删 `\n` 会留下裸 `\r`——两段合不起来，脏字节还会写回文件。
    fn crlf_start(&self, at: usize) -> usize {
        if at < 2 {
            return at - 1;
        }
        let cr = self.document.char_to_byte(at - 2);
        let nl = self.document.char_to_byte(at - 1);
        let end = self.document.char_to_byte(at);
        if nl == cr + 1
            && self.document.slice_bytes(cr..nl) == "\r"
            && self.document.slice_bytes(nl..end) == "\n"
        {
            return at - 2;
        }
        at - 1
    }

    fn delete_backward(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        if let Some(sel) = self.selection_chars() {
            // 选区跨格（跨过 `|`、行尾、分隔行）时按表格结构处理：宁可没反应，
            // 也不能一次退格把整张表退化成段落。
            if self.table_locked_selection(&sel) {
                return Vec::new();
            }
            return self.apply(self.expand_deletion(sel), "");
        }
        let Some(byte) = self.caret_byte() else {
            return Vec::new();
        };
        let at = self.document.byte_to_char(byte);
        if at == 0 {
            return Vec::new();
        }
        // 前一个字符若落在折叠标记里，按整体删除，绝不啃单个字节
        let prev = self.document.char_to_byte(at - 1);
        if let Some(edit) = self.marker_edit_at(prev) {
            if !self.table_delete_allowed(&edit.byte_range()) {
                return Vec::new();
            }
            return self.delete_marker(edit);
        }
        let span = self.expand_deletion(self.crlf_start(at)..at);
        // 表格里贴到竖线/分隔行就算到头了，不能顺着折叠区间把结构吃掉
        if !self.table_delete_allowed(&self.span_bytes(&span)) {
            return Vec::new();
        }
        self.apply(span, "")
    }

    fn delete_forward(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        if let Some(sel) = self.selection_chars() {
            if self.table_locked_selection(&sel) {
                return Vec::new();
            }
            return self.apply(self.expand_deletion(sel), "");
        }
        let Some(byte) = self.caret_byte() else {
            return Vec::new();
        };
        let at = self.document.byte_to_char(byte);
        if at >= self.document.len_chars() {
            return Vec::new();
        }
        match self.block_end_delete(byte) {
            BlockEndDelete::Merge(range) => return self.apply_with_caret(range, "", None),
            // 语法块前的空行不能删：宁可没反应，也不能把围栏并进段落
            BlockEndDelete::Hold => return Vec::new(),
            BlockEndDelete::Plain => {}
        }
        if let Some(edit) = self.marker_edit_at(byte) {
            if !self.table_delete_allowed(&edit.byte_range()) {
                return Vec::new();
            }
            return self.delete_marker(edit);
        }
        let span = self.expand_deletion(at..at + 1);
        if !self.table_delete_allowed(&self.span_bytes(&span)) {
            return Vec::new();
        }
        self.apply(span, "")
    }

    /// 段末 Delete 的三种走向。
    ///
    /// 光标停在块尾时，删掉分隔空行有两种后果：文本块之间是「接成一行」，
    /// 语法块（围栏、表格）之前却会把两段并进同一个段落——`甲\n```\nx\n```"
    /// 解析出来的是一整段，代码块直接没了。所以语法块前宁可不动。
    fn block_end_delete(&self, byte: usize) -> BlockEndDelete {
        let blocks = &self.parsed.blocks;
        let Some(index) = blocks
            .iter()
            .position(|block| block.byte.contains(&byte) || block.byte.end == byte)
        else {
            return BlockEndDelete::Plain;
        };
        let Some(block) = blocks.get(index) else {
            return BlockEndDelete::Plain;
        };
        if byte != block.byte.end || !Self::is_text_block(&block.kind) {
            return BlockEndDelete::Plain;
        }
        let Some(next) = blocks.get(index + 1) else {
            return BlockEndDelete::Plain;
        };
        if next.byte.start <= byte {
            return BlockEndDelete::Plain;
        }
        // 下一块是代码块/表格/分隔线：空行是语法分隔，删掉就并进段落了
        if !Self::is_text_block(&next.kind) {
            return BlockEndDelete::Hold;
        }
        let src = self.document.text();
        let gap = &src[byte..next.byte.start];
        let line_breaks = gap.chars().filter(|c| *c == '\n').count();
        let only_space = gap.chars().all(|c| matches!(c, '\n' | '\r' | ' ' | '\t'));
        // 多出来的空行（含空段落）说明用户留过结构，一次只删一个字符
        if line_breaks != 2 || !only_space || next.byte.start == next.byte.end {
            return BlockEndDelete::Plain;
        }
        BlockEndDelete::Merge(
            self.document.byte_to_char(byte)..self.document.byte_to_char(next.byte.start),
        )
    }

    /// 把删除区间扩到「整块语法单元」的边界。
    ///
    /// 两件事都必须在**同一次事务**里做完：
    ///
    /// 1. 与折叠标记相交就吃到标记边界。只删掉半个 `**` 会留下可见的 `*`，
    ///    选区恰好从标记中间起手时很容易踩到。
    /// 2. 容器内容被吃空就**连标记一起删**。删掉 `**粗**` 里的 `粗` 之后源码是
    ///    `****`，pulldown 已经不把它当容器，四个星号会变成可见文字——
    ///    这时再想补救也找不到配对了，所以只能在删的当下处理。
    fn expand_deletion(&self, span: Range<usize>) -> Range<usize> {
        if span.is_empty() {
            return span;
        }
        let start = self.document.char_to_byte(span.start);
        let end = self.document.char_to_byte(span.end);
        // 跨块删除不在这里处理：块的边界本身就是语法边界
        let Some(block) = self
            .parsed
            .blocks
            .iter()
            .find(|b| b.byte.start <= start && start < b.byte.end)
        else {
            return span;
        };
        if end > block.byte.end {
            return span;
        }
        // 表格只按选区原样删：向两端吃折叠区间会把竖线、分隔行一起吞掉
        // （`| ab |` 就是这么来的）。结构改动走行列工具条，不走删除。
        if matches!(block.kind, BlockKind::Table) {
            return span;
        }

        let (mut lo, mut hi) = (start, end);
        for pair in &block.markers {
            for range in [&pair.open, &pair.close] {
                if range.start < hi && lo < range.end {
                    lo = lo.min(range.start);
                    hi = hi.max(range.end);
                }
            }
        }
        for range in &block.hidden {
            if range.start < hi && lo < range.end {
                lo = lo.min(range.start);
                hi = hi.max(range.end);
            }
        }

        // 内容全被吃掉就继续向外扩，嵌套容器（`**a *b* c**`）会连锁收起
        loop {
            let mut grown = false;
            for pair in &block.markers {
                let content = pair.open.end..pair.close.start;
                let swallowed = lo <= content.start && content.end <= hi;
                if swallowed && (lo > pair.open.start || hi < pair.close.end) {
                    lo = lo.min(pair.open.start);
                    hi = hi.max(pair.close.end);
                    grown = true;
                }
            }
            if !grown {
                break;
            }
        }

        self.document.byte_to_char(lo)..self.document.byte_to_char(hi)
    }

    /// 判断这个 byte 是否落在「不可按字节删」的位置。
    ///
    /// 三种情况：成对标记（`**`、`` ` ``、`[]()`）、独占的折叠区间（标题/列表前缀）、
    /// 原子控件（图片、分隔线）。删掉其中任意一个字节都会把语法写坏。
    fn marker_edit_at(&self, byte: usize) -> Option<MarkerEdit> {
        let block = self.parsed.blocks.iter().find(|b| {
            (b.byte.start <= byte && byte < b.byte.end)
                    // 兜底：投影层已经保证片段不越出块（见 `clamp_to_block`），
                    // 这里仍按片段一起判定，避免将来出现「片段落点在块尾之后」
                    // 时又退化成删换行、把整块并进后一段。
                    || b.spans.iter().any(|s| s.byte.start <= byte && byte < s.byte.end)
        })?;
        if let Some(pair) = block.marker_pair_at(byte) {
            return Some(MarkerEdit::Pair {
                open: pair.open.clone(),
                close: pair.close.clone(),
            });
        }
        if let Some(run) = block.hidden_range_at(byte) {
            return Some(MarkerEdit::Run(run));
        }
        let span = block.control_span_at(byte)?;
        let mut range = span.byte.clone();
        // 分隔线是**整行**控件：块区间剔掉了行尾换行，只删 `---` 会在原地留下
        // 三行空行（中间凭空多出一个空段落）。连同那个换行一起删，块才整块消失。
        if matches!(span.kind, SpanKind::Rule) {
            range.end = self.trailing_newline_end(range.end);
        }
        Some(MarkerEdit::Run(range))
    }

    /// `end` 处若是换行，返回它之后的 byte（`\r\n` 算两字节）；否则原样返回。
    fn trailing_newline_end(&self, end: usize) -> usize {
        let stop = (end + 2).min(self.document.len_bytes());
        let tail = self.document.slice_bytes(end..stop);
        if tail.starts_with("\r\n") {
            end + 2
        } else if tail.starts_with('\n') {
            end + 1
        } else {
            end
        }
    }

    fn delete_marker(&mut self, edit: MarkerEdit) -> Vec<Effect> {
        match edit {
            // 一对标记：把中间的内容原样留下，只抽掉两头。
            // 一次事务完成，撤销一次即可恢复，不会出现「还原了一半标记」的中间态。
            MarkerEdit::Pair { open, close } => {
                let keep = self.document.slice_bytes(open.end..close.start);
                let span =
                    self.document.byte_to_char(open.start)..self.document.byte_to_char(close.end);
                let caret = self.document.byte_to_char(open.start);
                self.apply_with_caret(span, &keep, Some(caret))
            }
            MarkerEdit::Run(range) => {
                let span =
                    self.document.byte_to_char(range.start)..self.document.byte_to_char(range.end);
                let caret = self.document.byte_to_char(range.start);
                self.apply_with_caret(span, "", Some(caret))
            }
        }
    }

    fn hard_break(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        // 表格里没有「段内换行」这种东西：写进单元格的裸换行会把这一行劈成两行
        // 不完整的行，整张表立刻不再是表格。宁可没反应，也不能悄悄拆表。
        if self.caret_table_cell().is_some() {
            return Vec::new();
        }
        if let Some(sel) = self.selection_chars() {
            return self.apply(sel, "\\\n");
        }
        let at = self.caret_char_offset();
        self.apply(at..at, "\\\n")
    }

    /// 回车。分隔符取决于光标所在块的类型：
    ///
    /// - 段落 / 标题：`\n\n`，因为 Markdown 的段落边界就是空行；
    /// - 代码块 / 表格 / HTML：`\n`，插空行会把块一分为二；
    /// - 列表 / 引用：`\n` + 重复本行标记，且有序列表序号递增；
    /// - 标记之后尚无内容（空项）：删掉标记本身，回车即退出该层。
    fn newline(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        let Some((id, _)) = self.layout.locate(self.selection.head) else {
            return Vec::new();
        };
        let kind = self.parsed.blocks[id.0].kind.clone();
        if let Some(sel) = self.selection_chars() {
            // 表格里没有「分段」这回事：跨格选区上插换行会把整张表拆掉，
            // 只能退化成「删掉选中内容」——与单格内退格同一个结果。
            if matches!(kind, BlockKind::Table) {
                if self.table_locked_selection(&sel) {
                    return Vec::new();
                }
                return self.apply(sel, "");
            }
            // 有选区时回车等价于「删掉选区 + 分段」，一次事务完成，只需撤销一次
            return self.apply(sel, "\n\n");
        }
        match kind {
            BlockKind::CodeBlock { .. } | BlockKind::Html => {
                let at = self.caret_char_offset();
                self.apply(at..at, "\n")
            }
            // 表格的换行是**结构**分隔符，不是内容：插一个裸换行等于把这一行劈成
            // 两行不完整的行，整张表立刻失效。回车在这里的语义取「加一行」。
            BlockKind::Table => self.table_newline(),
            BlockKind::List { .. } | BlockKind::BlockQuote => {
                let Some((line_start, prefix)) = self.line_prefix() else {
                    return self.split_paragraph();
                };
                match analyze_line(&prefix) {
                    Some(info) if !info.empty_item => {
                        let at = self.caret_char_offset();
                        self.apply(at..at, &format!("\n{}", info.repeat))
                    }
                    Some(_) => {
                        let end = self.caret_byte().unwrap_or(line_start + prefix.len());
                        let start = self.document.byte_to_char(line_start);
                        let at = self.document.byte_to_char(end);
                        // 空项回车 = 退出这一层。删掉标记之后这一行就成了空行，
                        // 而空行不属于任何块（见 `split_blocks`），所以必须顺手把它
                        // 变成**空段落**，否则光标无处可停，只能吸附到下一块的行首——
                        // 用户看到的是「回车没换行，光标跳到了下一行的开头」。
                        let rest = self.document.slice_bytes(end..self.document.len_bytes());
                        if rest.is_empty() {
                            // 空项就是文档最后一行，连行尾换行都没有：整篇只剩列表
                            // 本身，没有块能承接光标，`stop_at_byte` 只能把它退回上一行
                            // 的末尾——而且再也离不开列表（下一次回车又造出一个空项）。
                            return self.apply_with_caret(start..at, "\n", Some(start + 1));
                        }
                        if rest.trim().is_empty() {
                            // 后面只剩空行（文档就这样结尾）：末尾空段落本来就接得住
                            // 光标，把标记删掉就行，不必再堆空行
                            return self.apply_with_caret(start..at, "", None);
                        }
                        // 后面还有内容：空段落要两头都被空行夹住，首尾两行留给两侧的
                        // 分隔，中间那行才是空段落。少一头的话，敲下第一个字就把内容
                        // 粘到隔壁块上（`- 乙\nX` 是列表项的懒续行），事后再补也补不回来。
                        let extra = 2usize.saturating_sub(self.blank_lines_after(end));
                        let insert = "\n".repeat(extra);
                        let caret = self.document.byte_to_char(line_start + 1);
                        self.apply_with_caret(start..at, &insert, Some(caret))
                    }
                    None => self.split_paragraph(),
                }
            }
            _ => self.split_paragraph(),
        }
    }

    /// 段落内回车：切出一个新段落，光标落到下一段。
    ///
    /// 正常段落要插两个换行——Markdown 的段落边界就是空行。但光标本来就在
    /// **空段落**里时，它下面已经有一行分隔了，再插两个换行会一次多出两行
    /// 空行（连按回车像在「跳行」）。
    ///
    /// 末尾那个零长块（`start == len`）也算：它是「文档以空行收尾」时给光标
    /// 留的落点，光标已经在空行上了，回车只该多一个换行。漏掉它的话
    /// `abc` 连按两次回车会得到 `abc\n\n\n\n`——空了一整行。
    fn split_paragraph(&mut self) -> Vec<Effect> {
        let at = self.caret_char_offset();
        let in_empty_paragraph = self
            .layout
            .locate(self.selection.head)
            .and_then(|(id, _)| self.parsed.blocks.get(id.0))
            .is_some_and(|b| b.byte.is_empty());
        self.apply(at..at, if in_empty_paragraph { "\n" } else { "\n\n" })
    }

    fn move_caret(&mut self, delta: isize, extend: bool) -> Vec<Effect> {
        let Some((id, local)) = self.layout.locate(self.selection.head) else {
            return Vec::new();
        };
        let mut caret = Caret {
            block: id,
            stop: local,
        };
        for _ in 0..delta.unsigned_abs() {
            let next = if delta > 0 {
                caret.next(&self.layout)
            } else {
                caret.prev(&self.layout)
            };
            let Some(next) = next else { break };
            caret = next;
        }
        let Some(global) = caret.to_global(&self.layout) else {
            return Vec::new();
        };
        if extend {
            self.selection.head = global;
        } else {
            self.selection = Selection::caret(global);
        }
        let mut effects = vec![self.cursor_effect()];
        if let Some(sel) = self.selection_effect() {
            effects.push(sel);
        }
        effects
    }

    // ---- 坐标换算 -------------------------------------------------------

    /// 光标所在的 byte。停靠点保证落在字符边界，因此可直接用作源码下标。
    fn caret_byte(&self) -> Option<usize> {
        self.layout.byte(self.selection.head)
    }

    fn caret_char_offset(&self) -> usize {
        self.caret_byte()
            .map(|byte| self.document.byte_to_char(byte))
            .unwrap_or_else(|| self.document.len_chars())
    }

    /// 非折叠选区 → char 区间（跨块时含块间空行）。
    fn selection_chars(&self) -> Option<Range<usize>> {
        if self.selection.is_collapsed() {
            return None;
        }
        // 全选就是整篇。停靠点区间不含块首的折叠标记（`# `、`- `）与文末换行，
        // 照它替换/删除会剩下半个标记——`# 标题` 全选后退格得到 `# `。
        // 所有「有选区就替换」的入口（输入、退格、删除、回车、硬换行）共用这里，
        // 单在某一个入口打补丁必然会漏掉其余几个。
        if self.selects_whole_document() {
            return Some(0..self.document.len_chars());
        }
        let byte = self.selection.byte_range(&self.layout)?;
        Some(self.document.byte_to_char(byte.start)..self.document.byte_to_char(byte.end))
    }

    /// 选区是否覆盖了整篇：首尾两个停靠点都贴到文档两端。
    ///
    /// 拖选到头也会命中——它不是「按过 Ctrl+A」才有的状态，而是「停靠点一个不落」。
    /// 这件事只影响复制：块首的折叠标记（`# `、`- `）左边没有停靠点（硬约束 13），
    /// 所以按停靠点取源码会漏掉第一行的标记；全选时补回来，粘贴出去才是完整文件。
    fn selects_whole_document(&self) -> bool {
        if self.selection.is_collapsed() {
            return false;
        }
        let (lo, hi) = self.selection.normalized();
        lo == 0 && hi + 1 == self.layout.stops()
    }

    /// 选区的源码文本。收起的光标返回 `None`：没有选区就没有可复制的东西。
    ///
    /// 取的是**源码**而不是可见文本：视图里 `**`、`# ` 是折叠的，
    /// 但复制出去必须是能重新解析回同样结构的文本，否则粘贴一次格式就丢了。
    /// 整篇选中时直接取文件本身——停靠点模型拿不到首块之前的那几个标记。
    fn selection_text(&self) -> Option<String> {
        if self.selects_whole_document() {
            return Some(self.document.text());
        }
        let byte = self.selection.byte_range(&self.layout)?;
        (byte.start < byte.end).then(|| self.document.slice_bytes(byte))
    }

    /// 剪切 = 复制选区 + 删掉它。
    ///
    /// 剪贴板里放的是**用户选中的那一段**（源码形态），删除却走 `expand_deletion`
    /// ——和退格同一条路：选区正好掏空了 `**粗**` 这样的容器时，光删字会留下
    /// 一段字面的 `****`，而重解析之后配对信息已经没了，事后补不回来。
    /// 「删得比复制多一点」在这里是对的：被删掉的是空壳，不是内容。
    fn cut(&mut self) -> Vec<Effect> {
        if self.composing {
            return Vec::new();
        }
        let whole = self.selects_whole_document();
        let Some(range) = self.selection_chars() else {
            return Vec::new();
        };
        let Some(text) = self.selection_text() else {
            return Vec::new();
        };
        // 全选时删的就是整篇，不该再走「扩到语法边界」那套
        let span = if whole {
            0..self.document.len_chars()
        } else {
            self.expand_deletion(range)
        };
        let mut effects = self.apply(span, "");
        effects.push(Effect::Clipboard { text });
        effects
    }

    /// char 位置 → 停靠点。
    ///
    /// 用 `Upstream`：刚打的字右侧若紧跟闭合标记（`**粗**` 的尾部），光标必须留在
    /// 标记**之前**，否则下一次输入就落到样式外面。`Upstream` 贴住左词末尾正是这个语义。
    fn stop_at_char(&self, char_offset: usize) -> usize {
        let byte = self.document.char_to_byte(char_offset);
        self.layout
            .stop_at_byte(byte, Gravity::Upstream)
            .unwrap_or(0)
    }

    /// 光标所在行从行首到光标的源码前缀（识别列表 / 引用标记用）。
    fn line_prefix(&self) -> Option<(usize, String)> {
        let byte = self.caret_byte()?;
        let mut width = 64usize;
        loop {
            let start = byte.saturating_sub(width);
            let aligned = self
                .document
                .char_to_byte(self.document.byte_to_char(start));
            let chunk = self.document.slice_bytes(aligned..byte);
            if let Some(pos) = chunk.rfind('\n') {
                let line_start = aligned + pos + 1;
                return Some((line_start, self.document.slice_bytes(line_start..byte)));
            }
            if aligned == 0 || width >= 8192 {
                return Some((aligned, chunk));
            }
            width = (width * 4).min(8192);
        }
    }

    // ---- 效果组装 -------------------------------------------------------

    /// 紧跟在这一行之后的连续空行有多少行。
    ///
    /// 退出列表时要靠它判断「删掉标记之后是不是已经有两行空行」：空段落
    /// 需要一头一尾各一行分隔，不够就得自己补。
    fn blank_lines_after(&self, byte: usize) -> usize {
        let tail = self.document.slice_bytes(byte..self.document.len_bytes());
        let mut count = 0;
        // 第一段是本行剩下的部分，不算
        for line in tail.split_inclusive('\n').skip(1) {
            if !line.trim().is_empty() {
                break;
            }
            count += 1;
        }
        count
    }

    fn cursor_effect(&self) -> Effect {
        let global = self.selection.head;
        let (block, visual) = match self.layout.locate(global) {
            Some((id, local)) => (
                Some(id.0),
                self.layout.layout(id).and_then(|l| l.visual(local)),
            ),
            None => (None, None),
        };
        Effect::MoveCursor {
            stop: global,
            char_offset: self.caret_char_offset(),
            block,
            visual,
        }
    }

    fn selection_effect(&self) -> Option<Effect> {
        if self.selection.is_collapsed() {
            return None;
        }
        let byte = self.selection.byte_range(&self.layout)?;
        let blocks = self
            .selection
            .blocks(&self.layout)
            .into_iter()
            .map(|id| id.0)
            .collect();
        Some(Effect::Selection { byte, blocks })
    }

    fn clamp_selection(&mut self) {
        let last = self.layout.stops().saturating_sub(1);
        let anchor = self.selection.anchor.min(last);
        let head = self.selection.head.min(last);
        self.selection = Selection::new(anchor, head);
    }
}

/// label 里的 `]` 必须转义，否则链接会提前闭合。
fn escape_label(label: &str) -> String {
    label.replace(']', "\\]")
}

/// 字符串前 `byte` 个字节折成字符数。用在「新文本里的 byte 落点 → 事务要的
/// char 落点」这一跳上；非 char 边界时退回全长（不该发生，但别让光标飞出文本）。
fn chars_before(text: &str, byte: usize) -> usize {
    text.get(..byte)
        .map_or_else(|| text.chars().count(), |head| head.chars().count())
}

/// 目标地址含空白或圆括号时用 `<>` 包起来，这是 CommonMark 的写法。
fn escape_url(url: &str) -> String {
    if url
        .chars()
        .any(|c| c.is_whitespace() || c == '(' || c == ')')
    {
        format!("<{url}>")
    } else {
        url.to_owned()
    }
}

/// 行首块级标记的解析结果。
struct LineInfo {
    /// 回车后应重复的前缀（引用 + 缩进 + 标记，有序列表序号已递增）
    repeat: String,
    /// 标记之后还没有内容，回车应退出该层
    empty_item: bool,
}

/// 从「行首到光标」的源码前缀里识别 `> `、缩进、`- ` / `1. ` 这类块级标记。
fn analyze_line(prefix: &str) -> Option<LineInfo> {
    let mut rest = prefix;
    let mut quote = String::new();
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        let Some(after) = trimmed.strip_prefix('>') else {
            break;
        };
        let after = after.strip_prefix(' ').unwrap_or(after);
        quote.push_str("> ");
        rest = after;
    }

    let indent_len = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let indent = &rest[..indent_len];
    let body = &rest[indent_len..];

    let bullet = ['-', '*', '+']
        .into_iter()
        .find(|c| body.starts_with(*c) && body[c.len_utf8()..].starts_with(' '));

    let (marker, after_marker) = if let Some(c) = bullet {
        (
            format!("{c} "),
            body[c.len_utf8()..].trim_start_matches(' '),
        )
    } else {
        let digits = body.chars().take_while(|c| c.is_ascii_digit()).count();
        let delim = body[digits..].chars().next();
        match delim {
            Some(d) if digits > 0 && (d == '.' || d == ')') => {
                let after = &body[digits + d.len_utf8()..];
                if !after.starts_with(' ') {
                    return None;
                }
                let number: u64 = body[..digits].parse().unwrap_or(0);
                (format!("{}{d} ", number + 1), after.trim_start_matches(' '))
            }
            // 没有列表标记：引用块本身也要延续 `> `
            _ if !quote.is_empty() => {
                let empty = body.trim().is_empty();
                return Some(LineInfo {
                    repeat: format!("{quote}{indent}"),
                    empty_item: empty,
                });
            }
            _ => return None,
        }
    };

    Some(LineInfo {
        repeat: format!("{quote}{indent}{marker}"),
        empty_item: after_marker.trim().is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{CollectingSink, InMemoryFileStore, RenderSink};

    fn fixture() -> (InMemoryFileStore, AppState) {
        let mut files = InMemoryFileStore::default();
        files.insert("note.md", "# 标题\n\n正文内容\n");
        let app = AppState::open(
            "# 标题\n\n正文内容\n",
            Some(PathBuf::from("note.md")),
            &files,
        );
        (files, app)
    }

    fn open(files: &mut InMemoryFileStore, src: &str) -> AppState {
        files.insert("t.md", src);
        AppState::open(src, Some(PathBuf::from("t.md")), files)
    }

    /// 光标停在分隔线右端停靠点（pt 的 end stop）时退格，必须整块删掉 `---`，
    /// 而不是删掉它后面的换行、把分隔线和后一段并成一个段落（那样视觉上分隔线
    /// 没消失、只是"挪下去了"）。
    ///
    /// 分隔线的片段区间已经夹回块区间（`5..8`，不含行尾换行），删的时候由
    /// `trailing_newline_end` 把那个换行一起吃掉，块才整块消失。
    #[test]
    fn backspace_at_rule_end_stop_removes_whole_rule() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n---\n\n乙");
        click(&mut app, &files, 6); // 点在 --- 中间，吸附到 rule 的 start stop
        app.update(
            Message::MoveCaret {
                delta: 1,
                extend: false,
            },
            &files,
        );
        assert_eq!(caret_byte(&app), 8, "右移一步应到 rule 的 end stop");
        app.update(Message::Backspace, &files);
        assert!(!app.document.text().contains("---"), "分隔线应整块消失");
        // 不能把 --- 当作行内原子并进后一段：解析结果里不应再有 rule 块
        assert!(
            app.parsed.blocks.iter().all(|b| b.kind != BlockKind::Rule),
            "分隔线不应被并进段落"
        );
        assert_eq!(app.parsed.blocks.len(), 2, "应回到前后两个段落");
    }

    fn caret_byte(app: &AppState) -> usize {
        app.layout.byte(app.selection.head).unwrap_or(0)
    }

    fn click(app: &mut AppState, files: &InMemoryFileStore, byte: usize) {
        app.update(Message::Click { byte_offset: byte }, files);
    }

    fn type_text(app: &mut AppState, files: &impl FileStore, text: &str) {
        app.update(
            Message::InsertText {
                text: text.to_owned(),
            },
            files,
        );
    }

    const TABLE: &str = "| 左 | 中 | 右 |\n| :-- | :-: | --: |\n| a | **b** | c |\n| d | e | f |\n";

    fn table_app(files: &mut InMemoryFileStore) -> AppState {
        open(files, TABLE)
    }

    /// 排序专供的样张：数据行的顺序与「数字大小」「字母大小写」都刻意错开，
    /// 一眼就能看出排的是数值还是字符串。
    const SORTABLE: &str =
        "| 名 | 数 |\n| --- | --- |\n| 乙 | 10 |\n| 甲 | 9 |\n| 丙 | 2 |\n| 丁 | 5 |\n";

    fn sortable_app(files: &mut InMemoryFileStore) -> AppState {
        open(files, SORTABLE)
    }

    /// 点进「数」列第一格（`10`）——排序按光标所在列走。
    fn sort_by_number_column(app: &mut AppState, files: &InMemoryFileStore, descending: bool) {
        let at = SORTABLE.find("10").expect("样张里应有 10");
        click(app, files, at);
        app.update(Message::TableSortColumn { descending }, files);
    }

    /// byte → 停靠点。布局只提供 stop → byte 一个方向，测试里线性扫一遍就够。
    fn stop_at(app: &AppState, byte: usize) -> usize {
        let mut stop = 0;
        while let Some(at) = app.layout.byte(stop) {
            if at >= byte {
                return stop;
            }
            stop += 1;
        }
        stop
    }

    #[test]
    fn copying_across_table_cells_yields_source_not_tsv() {
        // 跨格复制的决策依据：选区本来就落在源码上，复制直接给出那一段 Markdown，
        // 粘回去仍是表格。做 TSV 反而会让「粘回本编辑器」丢结构。
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        let start = stop_at(&app, TABLE.find('a').expect("样张里应有 a"));
        let end = stop_at(&app, TABLE.find('f').expect("样张里应有 f") + 1);
        app.update(
            Message::SetCaret {
                stop: start,
                extend: false,
            },
            &files,
        );
        app.update(
            Message::SetCaret {
                stop: end,
                extend: true,
            },
            &files,
        );
        let effects = app.update(Message::Copy, &files);
        let Some(Effect::Clipboard { text }) = effects.first() else {
            panic!("跨格选区应当产生一次剪贴板写入：{effects:?}");
        };
        // 从 `a` 选到 `f`：拿到的就是这段源码，行内格式与竖线原样保留
        assert!(
            text.contains("**b** | c |") && text.contains("| d | e | f"),
            "跨格复制给的是源码：{text:?}"
        );
        assert!(!text.contains('\t'), "不该改成制表符分隔：{text:?}");
    }

    #[test]
    fn table_sort_compares_numbers_not_strings() {
        let mut files = InMemoryFileStore::default();
        let mut app = sortable_app(&mut files);
        sort_by_number_column(&mut app, &files, false);
        assert_eq!(
            app.document.text(),
            "| 名 | 数 |\n| --- | --- |\n| 丙 | 2 |\n| 丁 | 5 |\n| 甲 | 9 |\n| 乙 | 10 |\n",
            "数字列要按数值排：字符串序会把 10 排到 2 前面"
        );
    }

    #[test]
    fn table_sort_descending_flips_the_order() {
        let mut files = InMemoryFileStore::default();
        let mut app = sortable_app(&mut files);
        sort_by_number_column(&mut app, &files, true);
        assert_eq!(
            app.document.text(),
            "| 名 | 数 |\n| --- | --- |\n| 乙 | 10 |\n| 甲 | 9 |\n| 丁 | 5 |\n| 丙 | 2 |\n",
            "降序之后仍是数值序，不是简单的行反转"
        );
    }

    #[test]
    fn table_sort_keeps_header_and_is_one_undo_step() {
        let mut files = InMemoryFileStore::default();
        let mut app = sortable_app(&mut files);
        sort_by_number_column(&mut app, &files, false);
        let sorted = app.document.text();
        assert!(
            sorted.starts_with("| 名 | 数 |\n| --- | --- |\n"),
            "表头与分隔行不该动：{sorted}"
        );
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), SORTABLE, "一次撤销就该回到原样");
    }

    #[test]
    fn table_sort_keeps_the_caret_on_its_own_row() {
        let mut files = InMemoryFileStore::default();
        let mut app = sortable_app(&mut files);
        sort_by_number_column(&mut app, &files, false);
        let text = app.document.text();
        let byte = app.layout.byte(app.selection.head).expect("光标应仍能找到");
        let start = text[..byte].rfind('\n').map_or(0, |index| index + 1);
        let end = text[byte..]
            .find('\n')
            .map_or(text.len(), |index| byte + index);
        assert!(
            text[start..end].contains("乙"),
            "光标应跟着原来那一行走，实际停在 {:?}",
            &text[start..end]
        );
    }

    #[test]
    fn table_sort_falls_back_to_case_insensitive_text() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(
            &mut files,
            "| 名 |\n| --- |\n| beta |\n| Alpha |\n| gamma |\n",
        );
        let at = "| 名 |\n| --- |\n| beta |\n| Alpha |\n| gamma |\n"
            .find("beta")
            .expect("样张里应有 beta");
        click(&mut app, &files, at);
        app.update(Message::TableSortColumn { descending: false }, &files);
        assert_eq!(
            app.document.text(),
            "| 名 |\n| --- |\n| Alpha |\n| beta |\n| gamma |\n",
            "文字列按不区分大小写的字典序"
        );
    }

    #[test]
    fn table_sort_does_nothing_with_a_single_data_row() {
        let src = "| 名 |\n| --- |\n| 甲 |\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        click(&mut app, &files, src.find("甲").expect("样张里应有甲"));
        let effects = app.update(Message::TableSortColumn { descending: false }, &files);
        assert!(effects.is_empty(), "只有一行数据时不该产生事务");
        assert_eq!(app.document.text(), src);
    }

    #[test]
    fn table_tab_moves_to_next_cell() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 3);
        assert!(
            !app.update(Message::TableMoveCell { delta: 1 }, &files)
                .is_empty()
        );
        assert_eq!(caret_byte(&app), 8, "应落在中列内容起点");
    }

    #[test]
    fn table_tab_wraps_to_next_row() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 15);
        app.update(Message::TableMoveCell { delta: 1 }, &files);
        assert_eq!(caret_byte(&app), 42, "行末 Tab 应接到下一行行首");
    }

    /// 表格不是首块时，`locate` 给的块内序号不等于全局停靠点。旧实现把它
    /// 直接喂给 `DocumentLayout::byte`，Tab 会把光标拉回表格前面的段落。
    #[test]
    fn table_tab_works_when_the_table_is_not_the_first_block() {
        let mut files = InMemoryFileStore::default();
        let src = "前言\n\n| a | b |\n| --- | --- |\n| c | d |\n";
        let mut app = open(&mut files, src);
        let c = src.find("| c").expect("表格第二行") + 2;
        let d = src.find("| d").expect("d 单元格") + 2;
        click(&mut app, &files, c);
        assert_eq!(caret_byte(&app), c, "光标应停在 c 单元格");
        app.update(Message::TableMoveCell { delta: 1 }, &files);
        assert_eq!(caret_byte(&app), d, "Tab 应移到右边一格，而不是跳回前文");
    }

    #[test]
    fn table_shift_tab_wraps_to_prev_row() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 42);
        app.update(Message::TableMoveCell { delta: -1 }, &files);
        assert_eq!(caret_byte(&app), 14, "行首 Shift+Tab 应回到上一行行末");
    }

    #[test]
    fn table_insert_row_adds_a_row() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 3);
        app.update(Message::TableInsertRow { after: true }, &files);
        let src = app.document.text();
        assert_eq!(src.lines().count(), 5);
        let parsed = MarkdownParser::gfm().parse(&src);
        let grid = parsed.blocks[0].table.as_ref().unwrap();
        assert_eq!(grid.rows.len(), 4);
        assert!(grid.rows.iter().all(|r| r.cells.len() == 3));
        assert!(app.dirty);
    }

    #[test]
    fn table_tab_then_insert_row() {
        let src = "# 甲\r\n\r\n正文\r\n\r\n| 甲 | 乙 |\r\n| --- | --- |\r\n| 丙 | 丁 |\r\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        let block_id = app
            .parsed
            .blocks
            .iter()
            .find(|b| b.table.is_some())
            .unwrap()
            .id;
        let byte = app.parsed.blocks[block_id.0]
            .table
            .as_ref()
            .unwrap()
            .caret_byte(&app.document.text(), 0, 0)
            .unwrap();
        click(&mut app, &files, byte);
        app.update(Message::TableMoveCell { delta: 1 }, &files);
        let effects = app.update(Message::TableInsertRow { after: true }, &files);
        assert!(!effects.is_empty(), "Tab 后插行不应是空操作");
        let grid = app
            .parsed
            .blocks
            .iter()
            .find(|b| b.table.is_some())
            .unwrap()
            .table
            .as_ref()
            .unwrap();
        assert_eq!(grid.rows.len(), 3, "{:?}", app.document.text());
    }

    /// 表格的结构字符（竖线、行尾换行、分隔行）不能被单次退格/Delete 抽掉：
    /// 它们和 `**` 一样是折叠区间，但「整段删除」的规则套到表格上就是拆表。
    #[test]
    fn backspace_at_a_cell_start_does_not_merge_cells() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 8); // 中列内容起点
        let effects = app.update(Message::Backspace, &files);
        assert!(effects.is_empty(), "不该产生编辑");
        assert_eq!(app.document.text(), TABLE, "表格源码应原样保留");
        assert!(app.parsed.blocks[0].table.is_some(), "表格仍然应当是表格");
    }

    #[test]
    fn delete_at_a_cell_end_does_not_swallow_the_delimiter_row() {
        let src = "| a | b |\n| --- | --- |\n| c | d |\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        // 最后一格内容之后：Delete 既不能吃掉竖线，也不能吃到分隔行
        click(&mut app, &files, src.find("| d").unwrap() - 1);
        let effects = app.update(Message::DeleteForward, &files);
        assert!(effects.is_empty(), "不该产生编辑");
        assert_eq!(app.document.text(), src);
        assert!(app.parsed.blocks[0].table.is_some());
    }

    /// 回归：`format!("|{}|", "  |".repeat(cols))` 每格自带收尾竖线，外层再包一个
    /// 就多出来一根（两列 → `|  |  ||`）。列数必须和表头一致。
    #[test]
    fn inserted_row_has_the_same_column_count() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 15);
        app.update(Message::TableInsertRow { after: true }, &files);
        let src = app.document.text();
        let blank = src
            .lines()
            .find(|line| line.trim_matches(['|', ' ']).is_empty())
            .expect("应插入一行空行");
        assert_eq!(blank, "|  |  |  |", "空行应与三列表头同宽：{src:?}");
    }

    /// 回车在表格里的语义是「加一行」：插裸换行会把这一行劈成两行不完整的行，
    /// 整张表立刻失效（`| \na | b |`），所以不能和代码块共用同一个分支。
    #[test]
    fn enter_in_a_cell_adds_a_row_instead_of_splitting_the_line() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 3);
        app.update(Message::Newline, &files);
        let src = app.document.text();
        assert!(
            app.parsed.blocks[0].table.is_some(),
            "回车之后仍应是表格：{src:?}"
        );
        let grid = app.parsed.blocks[0].table.as_ref().unwrap();
        assert_eq!(grid.rows.len(), 4, "应当多出一行：{src:?}");
        assert!(
            grid.rows.iter().all(|row| row.cells.len() == 3),
            "新行应与表头同宽：{src:?}"
        );
        // 光标跟着落到新行（而不是留在原来那一行）
        let blank_line = src
            .lines()
            .position(|line| line.trim_matches(['|', ' ']).is_empty())
            .expect("应有一行空行");
        let caret = caret_byte(&app);
        assert_eq!(
            src[..caret].matches('\n').count(),
            blank_line,
            "光标应落在新插入的空行上：{src:?}"
        );
    }

    #[test]
    fn shift_enter_in_a_cell_does_nothing() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 3);
        let effects = app.update(Message::HardBreak, &files);
        assert!(effects.is_empty());
        assert_eq!(app.document.text(), TABLE);
    }

    #[test]
    fn table_ops_on_selftest_fixture() {
        let src = std::fs::read_to_string("../../src-tauri/tests/fixtures/selftest.md").unwrap();
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, &src);
        // 模拟自检前序：编辑 → 全选剪切 → 撤销，之后再做表格操作
        app.update(
            Message::InsertText {
                text: "丙i".into()
            },
            &files,
        );
        app.update(Message::SelectAll, &files);
        app.update(Message::Cut, &files);
        app.update(Message::Undo, &files);
        let block_id = app
            .parsed
            .blocks
            .iter()
            .find(|b| b.table.is_some())
            .unwrap()
            .id;
        let byte = app.parsed.blocks[block_id.0]
            .table
            .as_ref()
            .unwrap()
            .caret_byte(&app.document.text(), 0, 0)
            .unwrap();
        click(&mut app, &files, byte);
        app.update(Message::TableMoveCell { delta: 1 }, &files);
        app.update(Message::TableInsertRow { after: true }, &files);
        let grid = app
            .parsed
            .blocks
            .iter()
            .find(|b| b.table.is_some())
            .unwrap()
            .table
            .as_ref()
            .unwrap();
        assert_eq!(grid.rows.len(), 3, "{:?}", app.document.text());
    }

    #[test]
    fn table_insert_row_with_crlf() {
        let src = "# 标题\r\n\r\n| 甲 | 乙 |\r\n| --- | --- |\r\n| 丙 | 丁 |\r\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        let block_id = app
            .parsed
            .blocks
            .iter()
            .find(|b| b.table.is_some())
            .unwrap()
            .id;
        let byte = app.parsed.blocks[block_id.0]
            .table
            .as_ref()
            .unwrap()
            .caret_byte(&app.document.text(), 0, 0)
            .unwrap();
        click(&mut app, &files, byte);
        app.update(Message::TableInsertRow { after: true }, &files);
        let new_src = app.document.text();
        assert!(new_src.contains("|  |  |"), "{:?}", new_src);
    }

    #[test]
    fn table_delete_row_removes_a_body_row() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 60);
        app.update(Message::TableDeleteRow, &files);
        let src = app.document.text();
        assert!(!src.contains("| d | e | f |"));
        assert!(src.contains("| a | **b** | c |"));
        assert_eq!(src.lines().count(), 3);
    }

    #[test]
    fn table_delete_row_keeps_header_and_delimiter() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 3);
        let before = app.document.text().to_owned();
        assert!(app.update(Message::TableDeleteRow, &files).is_empty());
        assert_eq!(app.document.text().to_owned(), before);
    }

    #[test]
    fn table_insert_column_updates_every_row() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 3);
        app.update(Message::TableInsertColumn { after: true }, &files);
        let src = app.document.text();
        let parsed = MarkdownParser::gfm().parse(&src);
        let grid = parsed.blocks[0].table.as_ref().unwrap();
        assert!(grid.rows.iter().all(|r| r.cells.len() == 4));
        // 分隔行也要多一格，否则 pulldown 不认这张表
        assert!(
            src.lines().nth(1).unwrap().matches('|').count() >= 5,
            "{src}"
        );
    }

    #[test]
    fn table_delete_column_updates_every_row() {
        let mut files = InMemoryFileStore::default();
        let mut app = table_app(&mut files);
        click(&mut app, &files, 3);
        app.update(Message::TableDeleteColumn, &files);
        let src = app.document.text();
        let parsed = MarkdownParser::gfm().parse(&src);
        let grid = parsed.blocks[0].table.as_ref().unwrap();
        assert!(grid.rows.iter().all(|r| r.cells.len() == 2), "{src}");
        assert!(!src.contains("左"));
    }

    #[test]
    fn table_ops_outside_table_are_noop() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "普通段落\n");
        let before = app.document.text().to_owned();
        for msg in [
            Message::TableMoveCell { delta: 1 },
            Message::TableInsertRow { after: true },
            Message::TableDeleteRow,
            Message::TableInsertColumn { after: true },
            Message::TableDeleteColumn,
        ] {
            assert!(app.update(msg, &files).is_empty());
        }
        assert_eq!(app.document.text().to_owned(), before);
    }

    #[test]
    fn edit_updates_revision_and_html() {
        let (files, mut app) = fixture();
        let before = app.render_frame();
        let effects = app.update(
            Message::Edit {
                span: 0..0,
                insert: "> ".into(),
            },
            &files,
        );
        let after = app.render_frame();
        assert_eq!(after.revision, before.revision + 1);
        assert_ne!(after.html, before.html);
        assert!(after.html.contains("<blockquote>"));
        assert!(app.dirty);
        assert!(effects.iter().any(|e| matches!(e, Effect::Patch { .. })));

        let mut sink = CollectingSink::default();
        sink.render(&after);
        assert_eq!(sink.frames.len(), 1);
    }

    #[test]
    fn typing_hash_does_not_flip_the_line_into_a_heading() {
        // 逐字输入 `#`：CommonMark 允许裸 `#` 成标题，但编辑器里那会先跳成 H1
        // 再在输入文字后掉回段落。空格才是「我要开始写标题」的信号。
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "");

        type_text(&mut app, &files, "#");
        assert_eq!(app.frames()[0].kind, "paragraph", "裸 # 不该升格为标题");
        assert!(
            !app.frames()[0].html.contains("class=\"mk\""),
            "# 必须看得见，不能被当成折叠标记"
        );

        type_text(&mut app, &files, " ");
        assert_eq!(app.frames()[0].kind, "heading", "敲了空格才是标题");

        type_text(&mut app, &files, "标题");
        assert_eq!(app.frames()[0].kind, "heading", "补内容之后不该退回段落");
    }

    #[test]
    fn preview_click_converts_byte_to_char_offset() {
        let (files, mut app) = fixture();
        // "正文内容" 前有 "# 标题\n\n" = 2 + 6 + 2 = 10 bytes，且均为多字节字符。
        let byte_offset = app.parsed.blocks[1].byte.start;
        let effects = app.update(Message::Click { byte_offset }, &files);
        assert_eq!(
            effects,
            vec![Effect::MoveCursor {
                stop: app
                    .layout
                    .stop_at_byte(byte_offset, Gravity::Upstream)
                    .unwrap(),
                char_offset: app.document.byte_to_char(byte_offset),
                block: Some(1),
                visual: Some(0),
            }]
        );
        assert!(app.document.byte_to_char(byte_offset) < byte_offset);
    }

    #[test]
    fn click_inside_marker_snaps_out_of_it() {
        let mut files = InMemoryFileStore::default();
        files.insert("a.md", "**加粗**\n");
        let mut app = AppState::open("**加粗**\n", Some(PathBuf::from("a.md")), &files);
        // byte 1 落在开头的 `**` 中间
        let effects = app.update(Message::Click { byte_offset: 1 }, &files);
        let Effect::MoveCursor { char_offset, .. } = effects[0] else {
            panic!("应产生移动光标效果");
        };
        // 吸附到「加」之前，也就是 char 2
        assert_eq!(char_offset, 2);
    }

    #[test]
    fn selection_spans_blocks_and_keeps_blank_line() {
        let (files, mut app) = fixture();
        let source = app.document.text();
        let effects = app.update(
            Message::Select {
                anchor: 5,
                head: app.parsed.blocks[1].byte.start + 6,
            },
            &files,
        );
        let Some(Effect::Selection { byte, blocks }) = effects.first() else {
            panic!("应产生选区效果");
        };
        assert_eq!(blocks, &vec![0, 1]);
        // 选区包含块间空行，否则复制出来会把两段粘在一起
        assert_eq!(&source[byte.clone()], "题\n\n正文");
    }

    #[test]
    fn select_all_covers_the_whole_document() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n乙");
        let effects = app.update(Message::SelectAll, &files);
        let Some(Effect::Selection { byte, blocks }) = effects.first() else {
            panic!("全选应产生选区效果");
        };
        assert_eq!(byte, &(0..app.document.len_bytes()));
        assert_eq!(blocks, &vec![0, 1]);
        // 光标落在文首（= 全选后开始替换的位置），锚点在文末
        assert_eq!(app.selection.head, 0);
        // 全选不额外报光标：落点是从 head 推出来的，不需要第二条消息
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::MoveCursor { .. }))
        );

        // 选中之后打字就是整体替换
        type_text(&mut app, &files, "新");
        assert_eq!(app.document.text(), "新");
    }

    /// 块首折叠标记左边没有停靠点，全选的停靠点区间从 `# ` 之后才开始。
    /// 输入若照着停靠点区间替换，整篇重写会剩下半个标记（`# 标题` → `# 新`）。
    #[test]
    fn select_all_then_typing_leaves_no_leading_marker() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "# 标题\n\n正文\n");
        app.update(Message::SelectAll, &files);
        type_text(&mut app, &files, "新");
        assert_eq!(app.document.text(), "新");
    }

    /// 全选后不只是「输入」要整篇重写：退格、删除、回车、硬换行走的都是
    /// 「有选区就替换」，必须共用同一套整篇语义，否则会剩下半个块首标记。
    fn after_select_all(src: &str, message: Message) -> String {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        app.update(Message::SelectAll, &files);
        app.update(message, &files);
        app.document.text()
    }

    #[test]
    fn select_all_then_backspace_clears_the_whole_document() {
        assert_eq!(
            after_select_all("# 标题\n\n正文\n", Message::Backspace),
            "",
            "退格应清空整篇，而不是留下 `# `"
        );
        assert_eq!(after_select_all("- 甲\n- 乙\n", Message::Backspace), "");
    }

    #[test]
    fn select_all_then_forward_delete_clears_the_whole_document() {
        assert_eq!(
            after_select_all("# 标题\n\n正文\n", Message::DeleteForward),
            ""
        );
        assert_eq!(after_select_all("- 甲\n- 乙\n", Message::DeleteForward), "");
    }

    #[test]
    fn select_all_then_enter_replaces_the_whole_document() {
        assert_eq!(
            after_select_all("# 标题\n\n正文\n", Message::Newline),
            "\n\n"
        );
        assert_eq!(
            after_select_all("# 标题\n\n正文\n", Message::HardBreak),
            "\\\n"
        );
    }

    /// 表格单元格里的 `\|` 是转义竖线，属于同一格。按裸 `|` 切分源码会把它当列边界，
    /// 一次插列就能把整张表拆散（旧实现：`| x\|  |y | d |`）。
    #[test]
    fn table_column_ops_keep_escaped_pipe_inside_one_cell() {
        let src = "| a | b |\n| --- | --- |\n| x\\|y | d |\n";
        let at = src.find("x\\|y").expect("单元格") + 1;

        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        app.update(Message::Click { byte_offset: at }, &files);
        app.update(Message::TableInsertColumn { after: true }, &files);
        assert_eq!(
            app.document.text(),
            "| a |  | b |\n| --- | --- | --- |\n| x\\|y |  | d |\n"
        );
        // 光标落在新插入的那一格：空单元格必须能停光标，否则插出来的列没法输入
        let cell = app.caret_table_cell().expect("光标应仍在表格里");
        assert_eq!((cell.2, cell.3), (1, 1), "光标应停在第 1 个数据行的新列");

        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        app.update(Message::Click { byte_offset: at }, &files);
        app.update(Message::TableDeleteColumn, &files);
        assert_eq!(app.document.text(), "| b |\n| --- |\n| d |\n");
    }

    /// Tab 必须能进空单元格。投影里空格的整段都是折叠区间，补停靠点之前
    /// 光标会吸附回左边的格子，表现为「Tab 卡住、后面几列都去不了」。
    #[test]
    fn tab_moves_into_an_empty_table_cell() {
        let src = "| a |  | b |\n| --- | --- | --- |\n| c | d | e |\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        let a = src.find("a |").expect("表头第一格");
        app.update(Message::Click { byte_offset: a }, &files);
        app.update(Message::TableMoveCell { delta: 1 }, &files);
        let cell = app.caret_table_cell().expect("光标应仍在表格里");
        assert_eq!(cell.3, 1, "Tab 应进入空单元格");
    }

    /// 列操作按单元格区间重拼，分隔行里的 `:---:` 对齐要原样保留。
    #[test]
    fn table_column_ops_preserve_column_alignment() {
        let src = "| a | b |\n| :--- | ---: |\n| c | d |\n";
        let at = src.find("c | d").expect("数据行") + 2;
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        app.update(Message::Click { byte_offset: at }, &files);
        app.update(Message::TableDeleteColumn, &files);
        assert_eq!(app.document.text(), "| b |\n| ---: |\n| d |\n");
    }

    #[test]
    fn select_all_copies_the_whole_file_including_leading_markers() {
        // 块首折叠标记左边没有停靠点（硬约束 13），按停靠点取源码会漏掉 `# `；
        // 全选必须补回来，否则「全选→复制→粘贴到别处」会丢掉第一行的标题级别
        let (files, mut app) = fixture();
        let source = app.document.text();
        app.update(Message::SelectAll, &files);
        let effects = app.update(Message::Copy, &files);
        assert_eq!(
            effects,
            vec![Effect::Clipboard {
                text: source.clone()
            }]
        );
        assert!(source.starts_with("# "), "夹具本身应当以标题开头");
    }

    #[test]
    fn cut_all_empties_the_document_in_one_step() {
        let (files, mut app) = fixture();
        let source = app.document.text();
        app.update(Message::SelectAll, &files);
        let effects = app.update(Message::Cut, &files);
        assert_eq!(app.document.text(), "");
        let Some(Effect::Clipboard { text }) = effects.last() else {
            panic!("剪切必须交出被删的文本");
        };
        assert_eq!(text, &source);
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), source);
    }

    #[test]
    fn select_all_on_empty_document_stays_collapsed() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "");
        assert!(app.update(Message::SelectAll, &files).is_empty());
        assert!(app.selection.is_collapsed());
    }

    #[test]
    fn copy_hands_out_the_source_not_the_visible_text() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲甲\n\n乙乙");
        // 跨块选中：源码里两段之间是空行，视图里只是一个块间距。
        // 复制出去必须是前者，否则粘到别处两段就粘成一段了
        let effects = app.update(
            Message::Select {
                anchor: 0,
                head: 11,
            },
            &files,
        );
        assert!(matches!(effects.first(), Some(Effect::Selection { .. })));

        let effects = app.update(Message::Copy, &files);
        assert_eq!(
            effects,
            vec![Effect::Clipboard {
                text: "甲甲\n\n乙".into()
            }]
        );
        assert_eq!(app.document.text(), "甲甲\n\n乙乙", "复制不该改动文档");
    }

    #[test]
    fn copy_without_selection_does_nothing() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙");
        click(&mut app, &files, 3);
        assert!(app.update(Message::Copy, &files).is_empty());
        assert!(app.update(Message::Cut, &files).is_empty());
        assert_eq!(app.document.text(), "甲乙");
    }

    #[test]
    fn cut_deletes_the_selection_and_reports_it_once() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙丙");
        app.update(Message::Select { anchor: 3, head: 6 }, &files);
        let effects = app.update(Message::Cut, &files);
        assert_eq!(app.document.text(), "甲丙");
        assert!(effects.iter().any(|e| matches!(e, Effect::Patch { .. })));
        let Some(Effect::Clipboard { text }) = effects.last() else {
            panic!("剪切必须交出被删的文本");
        };
        assert_eq!(text, "乙");
        // 剪掉之后不该留下选区，光标就停在缺口上
        assert!(app.selection.is_collapsed());
        assert_eq!(caret_byte(&app), 3);

        // 一次撤销就能整体回来（删除与复制共用一步事务）
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), "甲乙丙");
    }

    #[test]
    fn cut_does_not_leave_an_empty_marker_shell() {
        // 选中 `**粗**` 里的「粗」再剪切：只删字会留下字面的 `****`，
        // 重解析之后配对信息就没了，所以删除走退格那条前置扩展
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**粗**");
        app.update(Message::Select { anchor: 2, head: 5 }, &files);
        let effects = app.update(Message::Cut, &files);
        let Some(Effect::Clipboard { text }) = effects.last() else {
            panic!("剪切必须交出被删的文本");
        };
        assert_eq!(text, "粗", "剪贴板里只放用户选中的那一段");
        assert_eq!(app.document.text(), "", "空容器的标记要一起收走");
    }

    #[test]
    fn save_detects_external_conflict() {
        let (mut files, mut app) = fixture();
        app.update(
            Message::Edit {
                span: 0..0,
                insert: "> ".into(),
            },
            &files,
        );
        files.insert("note.md", "external change\n");
        assert_eq!(app.update(Message::Save, &files), vec![Effect::Conflict]);
        assert!(app.dirty);
    }

    #[test]
    fn save_recreates_a_file_deleted_outside() {
        // 被外部删掉的文件，指纹读不到。这不该算「被外部修改」——否则
        // 用户点保存只会一直弹冲突，除了另存为没有别的出路。
        let (mut files, mut app) = fixture();
        files.remove("note.md");
        type_text(&mut app, &files, "补一笔");
        assert_eq!(app.update(Message::Save, &files), vec![Effect::Persist]);
        assert!(!app.dirty);
        let saved = files.load(Path::new("note.md")).expect("文件应被重建");
        assert!(saved.contains("补一笔"), "实际写入：{saved}");
    }

    #[test]
    fn save_succeeds_without_external_change() {
        let (files, mut app) = fixture();
        app.update(
            Message::Edit {
                span: 0..0,
                insert: "> ".into(),
            },
            &files,
        );
        assert_eq!(app.update(Message::Save, &files), vec![Effect::Persist]);
        assert!(!app.dirty);
    }

    #[test]
    fn saving_without_a_path_asks_for_one_instead_of_pretending() {
        let files = InMemoryFileStore::default();
        let mut app = AppState::open("", None, &files);
        type_text(&mut app, &files, "草稿");

        assert_eq!(app.update(Message::Save, &files), vec![Effect::NeedsPath]);
        assert!(app.dirty, "没写盘就不能清脏标记");
        assert!(app.path.is_none(), "路径不该被凭空造出来");
    }

    #[test]
    fn save_to_writes_the_file_and_rebinds_the_path() {
        let files = InMemoryFileStore::default();
        let mut app = AppState::open("", None, &files);
        type_text(&mut app, &files, "草稿");

        let effects = app.update(
            Message::SaveTo {
                path: PathBuf::from("新稿.md"),
            },
            &files,
        );
        assert_eq!(effects, vec![Effect::Persist]);
        assert_eq!(app.path.as_deref(), Some(Path::new("新稿.md")));
        assert!(!app.dirty);
        assert_eq!(files.load(Path::new("新稿.md")).unwrap(), "草稿");
    }

    /// 另存为可以覆盖已有文件：用户已经点了「保存」，内核不再拿冲突拦一次。
    #[test]
    fn save_to_overwrites_an_existing_target() {
        let mut files = InMemoryFileStore::default();
        files.insert("旧.md", "旧内容");
        let mut app = AppState::open("新内容", None, &files);

        let effects = app.update(
            Message::SaveTo {
                path: PathBuf::from("旧.md"),
            },
            &files,
        );
        assert_eq!(effects, vec![Effect::Persist]);
        assert_eq!(files.load(Path::new("旧.md")).unwrap(), "新内容");
    }

    /// 只读替身：`save` 必失败，用来验证写盘错误不会被说成「外部修改」。
    struct ReadOnlyStore(InMemoryFileStore);

    impl FileStore for ReadOnlyStore {
        fn load(&self, path: &Path) -> Result<String, crate::AppError> {
            self.0.load(path)
        }
        fn save(&self, _path: &Path, _content: &str) -> Result<(), crate::AppError> {
            Err(crate::AppError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "只读",
            )))
        }
        fn fingerprint(&self, path: &Path) -> Result<Fingerprint, crate::AppError> {
            self.0.fingerprint(path)
        }
    }

    #[test]
    fn write_failure_is_reported_as_itself_not_as_a_conflict() {
        let files = ReadOnlyStore(InMemoryFileStore::default());
        let mut app = AppState::open("", None, &files);
        type_text(&mut app, &files, "草稿");

        let effects = app.update(
            Message::SaveTo {
                path: PathBuf::from("x.md"),
            },
            &files,
        );
        assert!(
            matches!(effects.as_slice(), [Effect::WriteFailed { .. }]),
            "写盘失败必须是 WriteFailed，不能是 Conflict：{effects:?}"
        );
        assert!(app.dirty, "没写成功就要保持脏");
        assert!(app.path.is_none(), "写失败不能改绑路径");
    }

    // ---- 编辑闭环 -------------------------------------------------------

    #[test]
    fn insert_text_advances_caret_after_the_new_char() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "正文");
        click(&mut app, &files, 0);
        type_text(&mut app, &files, "新");
        assert_eq!(app.document.text(), "新正文");
        assert_eq!(caret_byte(&app), 3, "光标应落在新字之后");
    }

    #[test]
    fn typing_inside_bold_stays_inside_the_markers() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**加粗**");
        click(&mut app, &files, 2);
        type_text(&mut app, &files, "很");
        assert_eq!(app.document.text(), "**很加粗**");
        // 光标必须留在闭合标记之前，否则下一个字会掉到加粗外面
        assert_eq!(caret_byte(&app), 5);
        let effects = app.update(Message::InsertText { text: "多".into() }, &files);
        assert_eq!(app.document.text(), "**很多加粗**");
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::MoveCursor { .. }))
        );
    }

    #[test]
    fn backspace_deletes_previous_char_with_chinese() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "中文abc");
        click(&mut app, &files, 3); // 「中」之后
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "文abc");
        assert_eq!(caret_byte(&app), 0);
    }

    #[test]
    fn backspace_inside_strong_removes_the_marker_pair() {
        // 光标停在「标记之后、文字之前」的双停靠点。纯字节删除会啃掉一个 `*`，
        // 留下可见的 `*粗**`；正确做法是把两头 `**` 一起抽掉。
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**粗**");
        click(&mut app, &files, 2);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "粗");
        assert_eq!(app.parsed.blocks[0].hidden, Vec::new());
        // 光标落在词首，而不是跳到词尾
        assert_eq!(caret_byte(&app), 0);
        // 一次事务 = 一步撤销
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), "**粗**");
    }

    #[test]
    fn backspace_at_bold_start_keeps_the_neighbours() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "请**粗**体");
        click(&mut app, &files, 5);
        app.update(Message::Backspace, &files);
        // 只去掉加粗，前后文一字不动
        assert_eq!(app.document.text(), "请粗体");
        assert_eq!(caret_byte(&app), 3);
    }

    #[test]
    fn backspace_after_heading_prefix_removes_the_prefix() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "# 标题");
        click(&mut app, &files, 2);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "标题");
        assert_eq!(app.parsed.blocks[0].kind, BlockKind::Paragraph);
    }

    #[test]
    fn delete_before_closing_marker_removes_the_pair() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**粗**");
        click(&mut app, &files, 5);
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "粗");
    }

    #[test]
    fn backspace_on_last_visible_char_collapses_the_container() {
        // 删掉 `**粗**` 里唯一的字之后，源码会变成 `****`——pulldown 不再把
        // 它当容器，四个星号就成了可见文字。必须在那一次事务里连标记一起删。
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "正文**粗**");
        let after_char = "正文**粗".len();
        click(&mut app, &files, after_char);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "正文");
        // 一次撤销完整还原，不留「还原一半标记」的中间态
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), "正文**粗**");
    }

    #[test]
    fn container_with_remaining_text_is_not_collapsed() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**粗体**");
        click(&mut app, &files, "**粗".len());
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "**体**");
    }

    #[test]
    fn strikethrough_and_code_collapse_like_bold() {
        // 删除线、行内代码走的是同一套配对：删空内容后都会留下可见的标记
        for (source, deleted) in [("前~~删~~后", "前后"), ("前`用`后", "前后")] {
            let mut files = InMemoryFileStore::default();
            let mut app = open(&mut files, source);
            // 光标停在内容最后一个字之后（汉字 3 字节）
            let after_char = source.find(['删', '用']).unwrap() + 3;
            click(&mut app, &files, after_char);
            app.update(Message::Backspace, &files);
            assert_eq!(app.document.text(), deleted, "源码 {source}");
        }
    }

    #[test]
    fn typing_inside_footnote_definition_edits_source() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "[^a]: 脚注内容。\n");
        // `[^a]: ` 是 6 字节，脚注 6 字节，光标落在「脚注」之后
        click(&mut app, &files, 12);
        type_text(&mut app, &files, "新");
        assert_eq!(app.document.text(), "[^a]: 脚注新内容。\n");
    }

    #[test]
    fn math_delimiters_collapse_on_backspace_like_code() {
        // 数学定界符与行内代码走同一套配对：删空内容后 `$` 也一起收掉
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "前$E=mc^2$后");
        // 只选中公式内容（byte 区间），标记留在原处
        app.update(
            Message::Select {
                anchor: 4,
                head: 10,
            },
            &files,
        );
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "前后");
    }

    /// 词首的 Delete 必须删字，不能变成「整对去格式」。
    ///
    /// 块首 `**` 的左右两端落在同一视觉列上，若两个停靠点都保留，
    /// 光标可能停在标记内部，Delete 就把整对标记抽掉——用户看到的是
    /// 「加粗没了、字还在」，与退格完全一样，而他想删的是第一个字。
    #[test]
    fn delete_at_bold_head_removes_first_char_not_formatting() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**很粗**");
        click(&mut app, &files, 2);
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "**粗**");
        // 光标留在词首，下一次 Delete 继续删下一个字
        assert_eq!(caret_byte(&app), 2);
    }

    /// 同一起点：退格仍是「去格式、留文字」，两条键位分工必须分开。
    #[test]
    fn backspace_at_bold_head_strips_the_pair_and_keeps_text() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**很粗**");
        click(&mut app, &files, 2);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "很粗");
        assert_eq!(caret_byte(&app), 0);
    }

    /// 词首再按左移不能「空转」：原来会掉进块首标记里，视觉不动却换了位置。
    #[test]
    fn left_arrow_at_bold_head_does_not_enter_the_marker() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**很粗**");
        click(&mut app, &files, 2);
        let before = caret_byte(&app);
        app.update(
            Message::MoveCaret {
                delta: -1,
                extend: false,
            },
            &files,
        );
        assert_eq!(caret_byte(&app), before, "词首左移应当无动作，而不是进标记");
        // 并且此时 Delete 仍然是删字
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "**粗**");
    }

    #[test]
    fn delete_forward_on_last_visible_char_collapses_the_container() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**粗**");
        click(&mut app, &files, 2);
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "");
    }

    #[test]
    fn selection_covering_container_content_collapses_it() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲**粗**乙");
        // 只选中内容，标记留在原处
        app.update(Message::Select { anchor: 5, head: 8 }, &files);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "甲乙");
    }

    #[test]
    fn selection_touching_half_a_marker_expands_to_the_whole_pair() {
        // 选区从内容末尾切进闭合标记一个字节：不扩就是 `**` 被削成 `*`
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲**粗**乙");
        app.update(Message::Select { anchor: 5, head: 9 }, &files);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "甲乙");
    }

    #[test]
    fn nested_containers_collapse_in_one_go() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**a *b* c**");
        // 选中整段可见内容，外层加粗也应随之收起
        app.update(Message::Select { anchor: 2, head: 9 }, &files);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "");
    }

    #[test]
    fn deletion_outside_any_container_is_unchanged() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "前缀 **粗** 后缀");
        let end = app.document.len_bytes();
        click(&mut app, &files, end);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "前缀 **粗** 后");
    }

    #[test]
    fn backspace_on_image_removes_the_whole_syntax() {
        // 图片在源码里是 `![图](a.png)`，可见只有一个占位符；
        // 按字节退格会把 `)` 单独删掉，把链接写坏。
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "前![图](a.png)");
        let end = app.document.len_bytes();
        click(&mut app, &files, end);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "前");
    }

    #[test]
    fn backspace_on_plain_text_is_unchanged() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "普通文字");
        click(&mut app, &files, 12);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "普通文");
    }

    #[test]
    fn backspace_at_block_start_merges_paragraphs() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n乙");
        click(&mut app, &files, 5); // 「乙」之前
        app.update(Message::Backspace, &files);
        // 删掉的是空行里最后一个换行，两段合成一段
        assert_eq!(app.document.text(), "甲\n乙");
        assert_eq!(app.parsed.blocks.len(), 1);
    }

    #[test]
    fn delete_forward_removes_next_char() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "abc");
        click(&mut app, &files, 0);
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "bc");
        assert_eq!(caret_byte(&app), 0);
    }

    /// 段末 Delete 一步把下一段接成同一行，而不是留下软换行。
    #[test]
    fn delete_at_block_end_joins_next_paragraph_into_one_line() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n乙");
        click(&mut app, &files, 3);
        assert_eq!(caret_byte(&app), 3, "光标应落在第一段末尾");
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "甲乙");
        assert_eq!(app.parsed.blocks.len(), 1, "应合成一个段落");
        assert_eq!(caret_byte(&app), 3, "光标留在接缝处");
    }

    /// 标题末尾 Delete 同理：内容接进标题，块类型不变。
    #[test]
    fn delete_at_heading_end_joins_the_next_paragraph() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "# 标题\n\n正文");
        click(&mut app, &files, 8);
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "# 标题正文");
        assert!(matches!(app.parsed.blocks[0].kind, BlockKind::Heading(1)));
    }

    /// 列表项末尾 Delete：下一段并进该项，列表结构保留。
    #[test]
    fn delete_at_list_item_end_joins_the_following_paragraph() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲\n\n乙");
        click(&mut app, &files, 5);
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "- 甲乙");
    }

    /// 下一块是代码块时不合并：吞掉空行会让围栏和上一段粘在一起。
    #[test]
    fn delete_at_block_end_keeps_separator_before_code_block() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n```\nx\n```");
        click(&mut app, &files, 3);
        app.update(Message::DeleteForward, &files);
        // 空行是段落与围栏的分隔，删掉它围栏会并进段落
        assert_eq!(app.document.text(), "甲\n\n```\nx\n```");
        assert!(
            app.parsed
                .blocks
                .iter()
                .any(|block| matches!(block.kind, BlockKind::CodeBlock { .. })),
            "代码块必须还在"
        );
    }

    /// 多出来的空行（三行以上会产生空段落）是用户留的结构，Delete 只删一个字符。
    #[test]
    fn delete_at_block_end_leaves_extra_blank_lines_alone() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n\n\n乙");
        click(&mut app, &files, 3);
        app.update(Message::DeleteForward, &files);
        assert_eq!(app.document.text(), "甲\n\n\n乙");
    }

    /// 输入第二个 `*` 时自动补闭合的 `**`，光标落在中间。
    #[test]
    fn typing_replaces_selection() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙丙");
        app.update(Message::Select { anchor: 3, head: 6 }, &files);
        type_text(&mut app, &files, "丁");
        // 只替换选中的「乙」，前后字保留
        assert_eq!(app.document.text(), "甲丁丙");
        assert_eq!(caret_byte(&app), 6);
    }

    #[test]
    fn enter_splits_paragraph_and_lands_in_empty_one() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "abc");
        click(&mut app, &files, 3);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "abc\n\n");
        assert_eq!(app.parsed.blocks.len(), 2, "末尾应出现空段落");
        assert_eq!(app.layout.locate(app.selection.head).unwrap().0.0, 1);
        // 继续打字应写进新段落，而不是接在上一段行尾
        type_text(&mut app, &files, "d");
        assert_eq!(app.document.text(), "abc\n\nd");
    }

    #[test]
    fn enter_on_list_item_continues_marker() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲");
        click(&mut app, &files, 5);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "- 甲\n- ");
        type_text(&mut app, &files, "乙");
        assert_eq!(app.document.text(), "- 甲\n- 乙");
        // 两项都还在同一个列表块里，第二项不能再冒出 `- ` 源码
        assert!(matches!(
            app.parsed.blocks[0].kind,
            BlockKind::List { ordered: false }
        ));
    }

    #[test]
    fn enter_on_ordered_list_increments_number() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "1. 甲");
        let end = app.document.len_bytes();
        click(&mut app, &files, end);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "1. 甲\n2. ");
    }

    #[test]
    fn enter_on_empty_item_leaves_the_list() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲\n- ");
        click(&mut app, &files, 8);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "- 甲\n\n");
        assert_eq!(app.parsed.blocks.len(), 2);
        // 光标必须落在列表之后的新段落，而不是退回列表最后一行
        assert_eq!(app.layout.locate(app.selection.head).unwrap().0.0, 1);
        type_text(&mut app, &files, "乙");
        assert_eq!(app.document.text(), "- 甲\n\n乙");
    }

    #[test]
    fn enter_twice_walks_out_of_the_last_list() {
        // 末尾的列表项没有行尾换行（刚起窗、光标型输入常见）：连按两次回车
        // 必须走到列表外面，否则光标退回最后一行、再也离不开列表
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲");
        click(&mut app, &files, 5);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "- 甲\n- ");
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "- 甲\n\n");
        assert_eq!(
            app.layout.locate(app.selection.head).unwrap().0.0,
            1,
            "光标退回了列表最后一行"
        );
        type_text(&mut app, &files, "乙");
        assert_eq!(app.document.text(), "- 甲\n\n乙");
    }

    #[test]
    fn enter_twice_below_a_blank_line_keeps_an_empty_paragraph() {
        // 列表下面还有正文：连按两次回车必须**开出新的一行**，光标停在那行上，
        // 而不是吸附到「正文」的行首（空行不属于任何块，删掉标记就无处可停）
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲\n- 乙\n\n正文\n");
        click(&mut app, &files, 11);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "- 甲\n- 乙\n- \n\n正文\n");
        app.update(Message::Newline, &files);
        // 三行空行：首尾两行是分隔，中间那行是空段落
        assert_eq!(app.document.text(), "- 甲\n- 乙\n\n\n\n正文\n");
        let (block, stop) = app.layout.locate(app.selection.head).unwrap();
        assert_eq!(stop, 0);
        assert_eq!(
            app.parsed.blocks[block.0].byte,
            13..13,
            "光标没停在空段落里"
        );

        // 敲第一个字：必须自成一派，不能粘到列表最后一项或下一段身上
        type_text(&mut app, &files, "丙");
        assert_eq!(app.document.text(), "- 甲\n- 乙\n\n丙\n\n正文\n");
        assert_eq!(app.frames()[1].kind, "paragraph");
    }

    #[test]
    fn enter_twice_below_another_item_splits_the_list() {
        // 下面还是列表项时同理：光标停在两段列表之间的空段落上
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲\n- 乙\n- 丙\n");
        click(&mut app, &files, 11);
        app.update(Message::Newline, &files);
        app.update(Message::Newline, &files);
        let (block, _) = app.layout.locate(app.selection.head).unwrap();
        assert_eq!(
            app.parsed.blocks[block.0].byte,
            13..13,
            "光标没停在空段落里"
        );
        type_text(&mut app, &files, "文");
        assert_eq!(app.document.text(), "- 甲\n- 乙\n\n文\n\n- 丙\n");
    }

    #[test]
    fn enter_in_empty_paragraph_advances_one_line() {
        // 空段落下面本来就有一行分隔，再插两个换行会一次多出两行（像在跳行）
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲\n- 乙\n\n正文\n");
        click(&mut app, &files, 11);
        app.update(Message::Newline, &files);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "- 甲\n- 乙\n\n\n\n正文\n");
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "- 甲\n- 乙\n\n\n\n\n正文\n");
        let (block, _) = app.layout.locate(app.selection.head).unwrap();
        assert!(
            app.parsed.blocks[block.0].byte.is_empty(),
            "回车之后光标应当还在空段落里"
        );
    }

    #[test]
    fn enter_continues_blockquote() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "> 引用");
        let end = app.document.len_bytes();
        click(&mut app, &files, end);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "> 引用\n> ");
    }

    #[test]
    fn enter_in_code_block_inserts_single_newline() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "```\nab\n```");
        click(&mut app, &files, 6);
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "```\nab\n\n```");
    }

    #[test]
    fn hard_break_splits_the_line_into_one_extra_column() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "ab");
        click(&mut app, &files, 1);
        app.update(Message::HardBreak, &files);
        assert_eq!(app.document.text(), "a\\\nb");
        // 反斜杠 + 换行合成一个 Break 片段：视觉上只占一列（一个 <br>）
        let block = &app.parsed.blocks[0];
        let brk = block
            .spans
            .iter()
            .find(|s| matches!(s.kind, mdview_markdown::SpanKind::Break { hard: true }))
            .expect("应产生硬换行片段");
        assert_eq!(brk.byte, 1..3);
        // 光标落在换行之后、b 之前
        assert_eq!(caret_byte(&app), 3);
    }

    #[test]
    fn composition_swallows_typing_and_commits_once() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "正文");
        click(&mut app, &files, 0);

        assert!(app.update(Message::CompositionStart, &files).is_empty());
        // 组合期间的输入一律吞掉，否则会和 preedit 双重插入
        assert!(
            app.update(Message::InsertText { text: "x".into() }, &files)
                .is_empty()
        );
        assert_eq!(app.document.text(), "正文");

        app.update(
            Message::CompositionCommit {
                text: "你好".into(),
            },
            &files,
        );
        assert_eq!(app.document.text(), "你好正文");
        assert!(!app.composing);
        // 一次组合 = 一步撤销
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), "正文");
    }

    #[test]
    fn composition_cancel_releases_the_suspended_state() {
        // 取消候选（Esc / 失焦）不发这一条，内核就永远停在 composing，
        // 之后所有输入被静默吞掉——用户视角是「编辑器死了」。
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "正文");
        click(&mut app, &files, 0);

        app.update(Message::CompositionStart, &files);
        assert!(app.composing);
        app.update(Message::CompositionCancel, &files);
        assert!(!app.composing);

        app.update(Message::InsertText { text: "甲".into() }, &files);
        assert_eq!(app.document.text(), "甲正文");
    }

    #[test]
    fn arrow_keys_cross_hidden_markers() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**a**");
        click(&mut app, &files, 0);
        let mut path = vec![caret_byte(&app)];
        for _ in 0..3 {
            app.update(
                Message::MoveCaret {
                    delta: 1,
                    extend: false,
                },
                &files,
            );
            path.push(caret_byte(&app));
        }
        // 块首点击已越过开头的 `**`（落在 2），之后每次 +1 站：2 -> 3 -> 5，末尾不越界
        assert_eq!(path, vec![2, 3, 5, 5]);
    }

    #[test]
    fn shift_arrow_extends_selection() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙丙");
        click(&mut app, &files, 0);
        let effects = app.update(
            Message::MoveCaret {
                delta: 2,
                extend: true,
            },
            &files,
        );
        let Some(Effect::Selection { byte, .. }) = effects.last() else {
            panic!("Shift+方向键应产生选区");
        };
        assert_eq!(byte, &(0..6));
        assert_eq!(&app.document.text()[byte.clone()], "甲乙");
    }

    #[test]
    fn patch_rewrites_only_the_edited_block() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n乙\n\n丙\n");
        // 等长替换：块内停靠点数量不变，后续块序号也不变，理想情况下只换中间那块
        app.update(Message::Select { anchor: 5, head: 8 }, &files);
        let effects = app.update(Message::InsertText { text: "丁".into() }, &files);
        let Some(Effect::Patch { patch, .. }) =
            effects.iter().find(|e| matches!(e, Effect::Patch { .. }))
        else {
            panic!("编辑必须产出增量帧");
        };
        assert_eq!(patch.replace, 1..2, "只应替换第 2 块");
        assert!(patch.html.contains("丁"));
        assert_eq!(patch.old_len, patch.new_len);
    }

    #[test]
    fn patch_covers_tail_when_stop_indices_shift() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n乙\n\n丙\n");
        app.update(Message::Select { anchor: 5, head: 8 }, &files);
        let effects = app.update(
            Message::InsertText {
                text: "丁戊".into(),
            },
            &files,
        );
        let Some(Effect::Patch { patch, .. }) =
            effects.iter().find(|e| matches!(e, Effect::Patch { .. }))
        else {
            panic!("编辑必须产出增量帧");
        };
        // 停靠点总数变了，后续块的 data-b 全部平移，必须连尾部一起替换
        assert_eq!(patch.replace, 1..3);
    }

    #[test]
    fn undo_after_typing_restores_text_and_caret() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "abc");
        click(&mut app, &files, 3);
        type_text(&mut app, &files, "d");
        assert_eq!(app.document.text(), "abcd");
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), "abc");
        assert!(app.selection.head < app.layout.stops());
    }

    #[test]
    fn empty_document_accepts_first_keystroke() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "");
        assert_eq!(app.layout.stops(), 1, "空文档也要有一个可落光标的段落");
        type_text(&mut app, &files, "首");
        assert_eq!(app.document.text(), "首");
        assert_eq!(caret_byte(&app), 3);
    }

    #[test]
    fn word_count_ignores_markup_and_whitespace() {
        let mut files = InMemoryFileStore::default();
        let app = open(&mut files, "# 标题\n\n**粗体** 与 `代码`\n\n- 甲\n- 乙");
        // 标题 2 + 粗体 2 + 与 1 + 代码 2 + 列表 2 = 9
        assert_eq!(app.word_count(), 9);
    }

    #[test]
    fn word_count_counts_image_alt_but_not_rules() {
        let mut files = InMemoryFileStore::default();
        let app = open(&mut files, "![示意图](a.png)\n\n---");
        assert_eq!(app.word_count(), 3, "只数 alt 文本，分隔线不计");
    }

    #[test]
    fn tab_indents_a_list_item_and_shift_tab_restores_it() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲\n- 乙");
        click(&mut app, &files, 8); // 「乙」之前
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "- 甲\n  - 乙", "第二项应降一级");
        assert_eq!(caret_byte(&app), 10, "光标跟着缩进右移两个字节");

        app.update(Message::Indent { outdent: true }, &files);
        assert_eq!(app.document.text(), "- 甲\n- 乙", "反缩进应还原");
    }

    #[test]
    fn tab_on_the_first_list_item_is_a_no_op() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲");
        click(&mut app, &files, 2);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(
            app.document.text(),
            "- 甲",
            "顶层第一项没有父级，不该插空格"
        );
    }

    /// 缩进宽度来自偏好设置，但只作用于普通块：列表项仍按标记宽度缩进
    /// （`- ` 两格、`1. ` 三格），改成 4 会让子项落进标记中间。
    #[test]
    fn indent_width_applies_to_paragraphs_but_not_lists() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲");
        click(&mut app, &files, 3);
        app.update(Message::SetIndentWidth { width: 4 }, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "甲    ", "普通块按偏好的 4 空格缩进");

        // 换成列表：同样的偏好下仍按 `- ` 的两格缩进
        let mut app = open(&mut files, "- 甲\n- 乙");
        click(&mut app, &files, 8);
        app.update(Message::SetIndentWidth { width: 4 }, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "- 甲\n  - 乙", "列表缩进不看偏好宽度");
    }

    /// 越界的宽度不能写进内核：0 会让 Tab 变成不动的键，40 会把正文推出屏幕。
    #[test]
    fn indent_width_is_clamped() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲");
        click(&mut app, &files, 3);
        app.update(Message::SetIndentWidth { width: 0 }, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "甲 ", "最小一空格，Tab 不能变成空操作");

        app.update(Message::SetIndentWidth { width: 999 }, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "甲         ", "最多八空格");
    }

    #[test]
    fn tab_on_a_paragraph_inserts_two_spaces_at_the_caret() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙");
        click(&mut app, &files, 0);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "  甲乙");
        assert_eq!(caret_byte(&app), 2, "光标在插入的空格之后");

        app.update(Message::Indent { outdent: true }, &files);
        assert_eq!(app.document.text(), "甲乙", "Shift+Tab 删掉行首空格");
        assert_eq!(caret_byte(&app), 0);
    }

    #[test]
    fn shift_tab_on_a_top_level_list_item_does_nothing() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "- 甲");
        click(&mut app, &files, 2);
        app.update(Message::Indent { outdent: true }, &files);
        assert_eq!(app.document.text(), "- 甲", "顶层项不能再往外缩");
    }

    /// 回归：Tab 曾经是「用两个空格替换选区」，选中一段按 Tab 等于删掉那一段。
    /// 现在选区只决定动哪几行，一个字都不能少。
    #[test]
    fn tab_with_a_selection_keeps_the_selected_text() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙丙丁\n");
        app.update(Message::Select { anchor: 3, head: 9 }, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "  甲乙丙丁\n", "只在行首加缩进");
    }

    #[test]
    fn tab_indents_every_selected_line_and_shift_tab_restores_it() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n乙\n丙\n");
        app.update(Message::SelectAll, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "  甲\n  乙\n  丙\n", "每一行都要缩进");
        // 选区方向与两端都保住：仍然覆盖整篇
        let (lo, hi) = app.selection.normalized();
        assert_eq!((lo, hi), (0, app.layout.stops() - 1));
        assert_eq!(app.selection.head, 0, "全选的方向应保留（光标在文首）");

        app.update(Message::Indent { outdent: true }, &files);
        assert_eq!(
            app.document.text(),
            "甲\n乙\n丙\n",
            "Shift+Tab 必须严格还原"
        );
    }

    #[test]
    fn multi_line_indent_skips_blank_lines_and_table_rows() {
        let mut files = InMemoryFileStore::default();
        let src = "甲\n\n| a | b |\n| --- | --- |\n| c | d |\n";
        let mut app = open(&mut files, src);
        app.update(Message::SelectAll, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(
            app.document.text(),
            "  甲\n\n| a | b |\n| --- | --- |\n| c | d |\n",
            "空行与表格行不能动"
        );
    }

    #[test]
    fn tab_inside_a_table_does_not_insert_spaces() {
        let mut files = InMemoryFileStore::default();
        let src = "| a | b |\n| --- | --- |\n| c | d |\n";
        let mut app = open(&mut files, src);
        click(&mut app, &files, 9);
        let effects = app.update(Message::Indent { outdent: false }, &files);
        assert!(effects.is_empty(), "表格里的 Tab 由前端分流成跨格");
        assert_eq!(app.document.text(), src);
    }

    /// `1. ` 的标记宽 3：补两格时 pulldown 仍当成同级项（层级 `[0,0]`），
    /// 用户看到缩进、结构却没变。缩进成父级首个子项时序号还得改写成 1，
    /// 否则 `   2. 乙` 打断不了上一项的段落，只能算续行。
    #[test]
    fn tab_nests_an_ordered_item_and_shift_tab_restores_its_number() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "1. 甲\n2. 乙\n");
        click(&mut app, &files, 10);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "1. 甲\n   1. 乙\n");
        let items = app.parsed.blocks[0].list.as_ref().unwrap();
        assert_eq!(
            items.items.iter().map(|i| i.depth).collect::<Vec<_>>(),
            vec![0, 1],
            "必须真的嵌套一级"
        );

        app.update(Message::Indent { outdent: true }, &files);
        assert_eq!(app.document.text(), "1. 甲\n2. 乙\n", "序号要补回来");
    }

    /// `> - 甲` 的块类型是引用，不是列表：旧实现按块类型判列表，于是 Tab 变成
    /// 「在光标处插两格」（`> -   乙`），层级一点没动。
    #[test]
    fn tab_demotes_a_list_item_inside_a_blockquote() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "> - 甲\n> - 乙\n");
        click(&mut app, &files, 12);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(
            app.document.text(),
            "> - 甲\n>   - 乙\n",
            "缩进落在 `> ` 之后"
        );
        let items = app.parsed.blocks[0].list.as_ref().unwrap();
        assert_eq!(
            items.items.iter().map(|i| i.depth).collect::<Vec<_>>(),
            vec![0, 1]
        );

        app.update(Message::Indent { outdent: true }, &files);
        assert_eq!(app.document.text(), "> - 甲\n> - 乙\n");
    }

    /// 连续缩进多个有序项：序号要接着数（1、2），反缩进要都补回来（2、3）。
    #[test]
    fn multi_line_indent_renumbers_ordered_items_in_sequence() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "1. 甲\n2. 乙\n3. 丙\n");
        app.update(Message::SelectAll, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "1. 甲\n   1. 乙\n   2. 丙\n");
        app.update(Message::Indent { outdent: true }, &files);
        assert_eq!(app.document.text(), "1. 甲\n2. 乙\n3. 丙\n");
    }

    #[test]
    fn multi_line_indent_is_one_undo_step() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n乙\n");
        app.update(Message::SelectAll, &files);
        app.update(Message::Indent { outdent: false }, &files);
        assert_eq!(app.document.text(), "  甲\n  乙\n");
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), "甲\n乙\n", "一次撤销回到缩进前");
    }

    #[test]
    fn edit_link_rewrites_url_and_keeps_the_label() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "见[官网](https://a.example)结束");
        click(&mut app, &files, 4); // 点在「官」上
        let stop = app.selection.head;
        app.update(
            Message::EditLink {
                stop,
                url: Some("https://b.example".into()),
                text: None,
                remove: false,
            },
            &files,
        );
        assert_eq!(app.document.text(), "见[官网](https://b.example)结束");
    }

    #[test]
    fn edit_link_can_replace_the_label_and_unlink() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "[旧](a.md) 后");
        click(&mut app, &files, 1); // 点在「旧」上
        let stop = app.selection.head;
        app.update(
            Message::EditLink {
                stop,
                url: None,
                text: Some("新".into()),
                remove: false,
            },
            &files,
        );
        assert_eq!(app.document.text(), "[新](a.md) 后");

        let stop = app.selection.head;
        app.update(
            Message::EditLink {
                stop,
                url: None,
                text: None,
                remove: true,
            },
            &files,
        );
        assert_eq!(app.document.text(), "新 后", "删除链接应保留文字");
    }

    #[test]
    fn edit_image_rewrites_alt_and_url_and_can_remove() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "![旧图](a.png)");
        let stop = app.selection.head; // 文档开头就是图片原子
        app.update(
            Message::EditLink {
                stop,
                url: Some("b.png".into()),
                text: Some("新图".into()),
                remove: false,
            },
            &files,
        );
        assert_eq!(app.document.text(), "![新图](b.png)");

        let stop = app.selection.head;
        app.update(
            Message::EditLink {
                stop,
                url: None,
                text: None,
                remove: true,
            },
            &files,
        );
        assert_eq!(app.document.text(), "", "删除图片应整段移除");
    }

    #[test]
    fn edit_link_wraps_urls_with_spaces() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "[甲](a.md)");
        click(&mut app, &files, 1);
        let stop = app.selection.head;
        app.update(
            Message::EditLink {
                stop,
                url: Some("my file.md".into()),
                text: None,
                remove: false,
            },
            &files,
        );
        assert_eq!(app.document.text(), "[甲](<my file.md>)");
    }

    #[test]
    fn analyze_line_recognises_markers() {
        let info = analyze_line("- 甲").expect("应识别无序列表");
        assert_eq!(info.repeat, "- ");
        assert!(!info.empty_item);

        let info = analyze_line("1. 甲").expect("应识别有序列表");
        assert_eq!(info.repeat, "2. ");

        let info = analyze_line("- ").expect("应识别空项");
        assert!(info.empty_item);

        let info = analyze_line("> 引用").expect("应识别引用");
        assert_eq!(info.repeat, "> ");

        let info = analyze_line("  * 甲").expect("应保留缩进");
        assert_eq!(info.repeat, "  * ");

        assert!(analyze_line("普通段落").is_none());
        assert!(
            analyze_line("2026 年").is_none(),
            "数字后没跟 . 或 ) 不算列表"
        );
    }

    // ---- 回归：表格选区 / CRLF / 光标 ------------------------------------

    #[test]
    fn table_selection_backspace_keeps_structure() {
        let src = "| 甲 | 乙 |\n| --- | --- |\n| 丙 | 丁 |\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        // 从「甲」选到「乙」之后：跨过一根竖线
        app.update(
            Message::Select {
                anchor: src.find('甲').unwrap(),
                head: src.find('乙').unwrap() + '乙'.len_utf8(),
            },
            &files,
        );
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), src, "跨格选区的退格不能把表格拆成段落");
        assert!(
            app.parsed
                .blocks
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Table)),
            "表格结构应完好"
        );
    }

    #[test]
    fn table_selection_newline_keeps_structure() {
        let src = "| 甲 | 乙 |\n| --- | --- |\n| 丙 | 丁 |\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        app.update(
            Message::Select {
                anchor: src.find('甲').unwrap(),
                head: src.find('乙').unwrap() + '乙'.len_utf8(),
            },
            &files,
        );
        app.update(Message::Newline, &files);
        assert!(
            app.parsed
                .blocks
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Table)),
            "回车不能把表格拆开：{:?}",
            app.document.text()
        );
    }

    #[test]
    fn crlf_table_insert_column_keeps_delimiter_row() {
        let src = "| a | b |\r\n| --- | --- |\r\n| c | d |\r\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        click(&mut app, &files, 2); // 第一格 a
        app.update(Message::TableInsertColumn { after: true }, &files);
        let now = app.document.text();
        assert!(!now.contains("|\r|"), "分隔行里不该出现裸 \\r：{now:?}");
        assert!(
            app.parsed
                .blocks
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Table)),
            "插列后仍应是表格：{now:?}"
        );
        assert_eq!(
            now.matches("\r\n").count(),
            src.matches("\r\n").count(),
            "行尾符应保持 CRLF：{now:?}"
        );
    }

    #[test]
    fn table_newline_caret_lands_in_new_row() {
        let src = "| a | b |\n| --- | --- |\n| c | d |";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        click(&mut app, &files, src.find('d').unwrap());
        app.update(Message::Newline, &files);
        let now = app.document.text();
        let new_row = now.rfind("|  |  |").expect("应插入一行空行");
        let caret = caret_byte(&app);
        assert!(
            caret >= new_row,
            "回车后光标应落在新行里（{caret} < {new_row}）：{now:?}"
        );
    }

    #[test]
    fn crlf_backspace_removes_whole_line_break() {
        let src = "甲\r\n\r\n乙";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        click(&mut app, &files, src.find('乙').unwrap());
        app.update(Message::Backspace, &files);
        assert_eq!(
            app.document.text(),
            "甲\r\n乙",
            "CRLF 的换行是一个整体，不能留下裸 \\r"
        );
    }

    #[test]
    fn enter_on_trailing_empty_paragraph_adds_one_newline() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "abc");
        click(&mut app, &files, 3); // 文末
        app.update(Message::Newline, &files);
        assert_eq!(app.document.text(), "abc\n\n");
        app.update(Message::Newline, &files);
        assert_eq!(
            app.document.text(),
            "abc\n\n\n",
            "光标已经在空行上，回车只该多一个换行"
        );
    }

    #[test]
    fn select_all_backspace_still_clears_a_table_document() {
        // 结构保护只拦「跨格误选」；整篇选中按退格是明确要清空，不能变成没反应
        let src = "| 甲 | 乙 |\n| --- | --- |\n| 丙 | 丁 |\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        app.update(Message::SelectAll, &files);
        app.update(Message::Backspace, &files);
        assert_eq!(app.document.text(), "");
    }

    #[test]
    fn tab_on_digit_continuation_keeps_the_text() {
        // 续行落在列表第二项里（第一项不会进缩进分支），`2026` 是正文不是序号
        let src = "1. 甲\n2. 乙\n   2026 年\n";
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, src);
        click(&mut app, &files, src.find("2026").unwrap());
        app.update(Message::Indent { outdent: false }, &files);
        assert!(
            app.document.text().contains("2026"),
            "续行的年份不该被当成有序项序号改写：{:?}",
            app.document.text()
        );
    }

    // ---- 行内格式 -------------------------------------------------------

    #[test]
    fn toggle_inline_wraps_selection_and_unwraps_on_second_press() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙丙");
        // 选中「乙丙」（每个汉字 3 字节）
        app.update(Message::Select { anchor: 3, head: 9 }, &files);
        app.update(
            Message::ToggleInline {
                kind: InlineKind::Strong,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲**乙丙**");
        assert_eq!(
            app.selection_text().as_deref(),
            Some("乙丙"),
            "加粗后选区应仍盖住原文，而不是连标记一起选中"
        );
        // 再按一次：选区还在原内容上，应该摘掉标记而不是再包一层
        app.update(
            Message::ToggleInline {
                kind: InlineKind::Strong,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲乙丙");
    }

    #[test]
    fn toggle_inline_at_caret_inserts_placeholder_and_selects_it() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙");
        click(&mut app, &files, 3); // 「甲」之后
        app.update(
            Message::ToggleInline {
                kind: InlineKind::Strong,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲**粗体**乙");
        assert_eq!(
            app.selection_text().as_deref(),
            Some("粗体"),
            "占位文字必须被选中，接着打字才是替换而不是往后追加"
        );
        type_text(&mut app, &files, "实心");
        assert_eq!(app.document.text(), "甲**实心**乙");
    }

    #[test]
    fn toggle_inline_on_formatted_word_removes_the_markers() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "**粗**");
        click(&mut app, &files, 4); // 落在「粗」里
        app.update(
            Message::ToggleInline {
                kind: InlineKind::Strong,
            },
            &files,
        );
        assert_eq!(app.document.text(), "粗");
    }

    #[test]
    fn toggle_inline_does_not_confuse_emphasis_with_strong() {
        // `*斜*` 里按加粗：斜体标记不能被动到，也不能在词首写出歧义结构
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "*斜*");
        click(&mut app, &files, 2);
        app.update(
            Message::ToggleInline {
                kind: InlineKind::Strong,
            },
            &files,
        );
        assert_eq!(
            app.document.text(),
            "*斜*",
            "在斜体里按加粗应该没反应，而不是写出 `***粗体**斜*` 这种歧义结构"
        );
    }

    #[test]
    fn toggle_inline_refuses_cross_block_selection() {
        // `**` 跨过段落边界会把两段并成一行，语义直接变了——宁可不响应
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n乙");
        app.update(Message::Select { anchor: 0, head: 7 }, &files);
        app.update(
            Message::ToggleInline {
                kind: InlineKind::Strong,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲\n\n乙");
    }

    #[test]
    fn toggle_inline_undoes_in_one_step() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙");
        app.update(Message::Select { anchor: 0, head: 3 }, &files);
        app.update(
            Message::ToggleInline {
                kind: InlineKind::Code,
            },
            &files,
        );
        assert_eq!(app.document.text(), "`甲`乙");
        app.update(Message::Undo, &files);
        assert_eq!(app.document.text(), "甲乙", "一次撤销就该回到加标记之前");
    }

    // ---- 插入 -----------------------------------------------------------

    #[test]
    fn insert_link_at_caret_writes_markdown() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲乙");
        click(&mut app, &files, 3);
        app.update(
            Message::InsertLink {
                url: "https://example.com".to_owned(),
                text: Some("示例".to_owned()),
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲[示例](https://example.com)乙");
        // 光标落在链接之后：接着打字是续写而不是掉进方括号里
        assert_eq!(caret_byte(&app), "甲[示例](https://example.com)".len());
    }

    #[test]
    fn insert_link_uses_selection_as_label() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲文字乙");
        app.update(Message::Select { anchor: 3, head: 9 }, &files);
        app.update(
            Message::InsertLink {
                url: "https://example.com".to_owned(),
                text: None,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲[文字](https://example.com)乙");
    }

    #[test]
    fn insert_link_refuses_cross_block_selection() {
        // 方括号跨段落会把两段并进一个链接，语义直接变了——宁可不响应
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\n\n乙");
        app.update(Message::Select { anchor: 0, head: 7 }, &files);
        app.update(
            Message::InsertLink {
                url: "https://example.com".to_owned(),
                text: None,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲\n\n乙");
    }

    #[test]
    fn insert_image_writes_markdown_and_selects_nothing() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲");
        click(&mut app, &files, 3);
        app.update(
            Message::InsertImage {
                src: "assets/图.png".to_owned(),
                alt: None,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲![](assets/图.png)");
    }

    #[test]
    fn insert_table_produces_a_parsed_table() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "");
        app.update(
            Message::InsertBlock {
                kind: InsertKind::Table { rows: 3, cols: 3 },
            },
            &files,
        );
        let text = app.document.text();
        assert_eq!(
            text, "|  |  |  |\n| --- | --- | --- |\n|  |  |  |",
            "3 行 3 列（表头 + 分隔 + 一行空行）"
        );
        // 必须真的解析成表格：源码像表格但块类型不对，Tab 跨格与工具条都用不了
        assert!(
            app.parsed
                .blocks
                .iter()
                .any(|block| matches!(block.kind, BlockKind::Table)),
            "插入的源码应解析成 Table 块：{:?}",
            app.parsed
                .blocks
                .iter()
                .map(|block| &block.kind)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn insert_block_after_paragraph_keeps_them_apart() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲");
        click(&mut app, &files, 3);
        app.update(
            Message::InsertBlock {
                kind: InsertKind::ThematicBreak,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲\n\n---\n");
        let kinds: Vec<_> = app.parsed.blocks.iter().map(|b| &b.kind).collect();
        assert!(
            kinds.iter().any(|kind| matches!(kind, BlockKind::Rule)),
            "分隔线应该单独成块：{kinds:?}"
        );
    }

    #[test]
    fn insert_code_block_puts_the_caret_inside_the_fence() {
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "");
        app.update(
            Message::InsertBlock {
                kind: InsertKind::CodeBlock,
            },
            &files,
        );
        assert_eq!(app.document.text(), "```\n\n```");
        assert_eq!(caret_byte(&app), 4, "光标应落在围栏中间那行");
        type_text(&mut app, &files, "let x = 1;");
        assert_eq!(app.document.text(), "```\nlet x = 1;\n```");
    }

    #[test]
    fn insert_block_follows_crlf_documents() {
        // 整块插入必须沿用文档的行尾符，不能把 CRLF 文件悄悄改成 LF
        let mut files = InMemoryFileStore::default();
        let mut app = open(&mut files, "甲\r\n");
        click(&mut app, &files, 3);
        app.update(
            Message::InsertBlock {
                kind: InsertKind::ThematicBreak,
            },
            &files,
        );
        assert_eq!(app.document.text(), "甲\r\n\r\n---\r\n");
    }
}
