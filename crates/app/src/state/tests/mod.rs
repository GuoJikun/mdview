use super::line::*;
use super::*;
use crate::ports::{CollectingSink, InMemoryFileStore, RenderSink};

mod edit;
mod file;
mod indent;
mod inline;
mod newline;
mod selection;
mod table;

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

/// 全选后不只是「输入」要整篇重写：退格、删除、回车、硬换行走的都是
/// 「有选区就替换」，必须共用同一套整篇语义，否则会剩下半个块首标记。
fn after_select_all(src: &str, message: Message) -> String {
    let mut files = InMemoryFileStore::default();
    let mut app = open(&mut files, src);
    app.update(Message::SelectAll, &files);
    app.update(message, &files);
    app.document.text()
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
