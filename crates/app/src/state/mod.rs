use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use core::Document;
use log::{info, warn};
use markdown::{
    BlockFrame, BlockKind, Caret, DocumentLayout, Gravity, MarkdownParser, ParseResult, Selection,
    SourceMap, SpanKind, TableGrid, block_frames, diff_frames,
};

use crate::ports::{FileStore, Fingerprint, RenderFrame};

use self::indent::INDENT_WIDTH;

mod delete;
mod indent;
mod inline;
mod line;
mod message;
mod newline;
mod selection;
mod table;
#[cfg(test)]
mod tests;

pub use message::{Effect, InlineKind, InsertKind, Message, ViewMode};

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
    /// 是否需要为旧 WebView 前端生成逐块 HTML 帧；自绘桌面端只消费 parsed/layout。
    render_frames: bool,
}

impl AppState {
    pub fn open(content: impl AsRef<str>, path: Option<PathBuf>, files: &impl FileStore) -> Self {
        Self::open_with_frames(content, path, files, true)
    }

    /// 自绘桌面端入口：跳过每块 HTML 的生成与 diff（`Effect::Patch`），输入只做解析与停靠点表。
    pub fn open_without_frames(
        content: impl AsRef<str>,
        path: Option<PathBuf>,
        files: &impl FileStore,
    ) -> Self {
        Self::open_with_frames(content, path, files, false)
    }

    fn open_with_frames(
        content: impl AsRef<str>,
        path: Option<PathBuf>,
        files: &impl FileStore,
        render_frames: bool,
    ) -> Self {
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
            render_frames,
        };
        state.reparse();
        state
    }

    /// 骨架：同步全量重解析，保证可测试与确定性。
    /// 生产实现改为「脏块失效 + 后台增量解析 + Revision 校验后回写」。
    pub(super) fn reparse(&mut self) {
        let source = self.document.text();
        self.parsed = self.parser.parse(&source);
        self.source_map = self.parsed.source_map();
        self.layout = DocumentLayout::build(&source, &self.parsed);
        if self.render_frames {
            self.frames = block_frames(&source, &self.parsed, &self.layout);
        }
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
    pub(super) fn save_into(&mut self, path: &Path, files: &impl FileStore) -> Vec<Effect> {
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
                // 不重绘：preedit 由输入法 / 渲染层自行呈现，内核此时不改文档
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
    pub(super) fn apply(&mut self, span: Range<usize>, insert: &str) -> Vec<Effect> {
        self.apply_with_caret(span, insert, None)
    }

    /// `caret` 为 `None` 时落在插入文本之后（普通输入）；显式给出时用于
    /// 「成对删标记」——删掉 `**` 后光标必须留在词首，而不是跳到词尾。
    pub(super) fn apply_with_caret(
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
    pub(super) fn apply_with_selection(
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
        let old = if self.render_frames {
            std::mem::take(&mut self.frames)
        } else {
            Vec::new()
        };
        self.reparse();
        let anchor = self.stop_at_char(anchor);
        let head = self.stop_at_char(head);
        self.selection = Selection::new(anchor, head);
        let revision = self.document.revision().0;
        let mut effects = vec![Effect::ScheduleParse { revision }];
        if self.render_frames {
            effects.push(Effect::Patch {
                revision,
                patch: diff_frames(&old, &self.frames),
            });
        }
        effects.push(self.cursor_effect());
        if let Some(sel) = self.selection_effect() {
            effects.push(sel);
        }
        effects
    }

    // ---- 表格编辑 -------------------------------------------------------

    /// 光标所在表格的 (块索引, 当前 byte, 行, 列)。不在表格里返回 None。
    pub(super) fn caret_table_cell(&self) -> Option<(usize, usize, usize, usize)> {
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
    pub(super) fn replace_block_text(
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
}
