use std::path::PathBuf;

use crate::menu::MenuId;
use crate::model::*;
use crate::state::*;
use support::TextEncoding;

pub(crate) fn load_fixture() -> (PathBuf, String) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/syntax-all.md");
    let path = std::path::absolute(&path).unwrap_or(path);
    let text = support::read_text_file(&path)
        .map(|file| file.text)
        .unwrap_or_else(|_| "# mdview × GPU\n\n- 示例文档\n- 未能读取 syntax-all.md\n".to_string());
    (path, text)
}

pub(crate) fn open_fixture(s: &mut State) {
    let (path, text) = load_fixture();
    let id = s.alloc_id();
    s.docs = vec![Doc::from_text(
        id,
        Some(path.clone()),
        text,
        TextEncoding::Utf8,
    )];
    s.active = 0;
    s.mode = Mode::Wysiwyg;
    s.theme = ThemeMode::Light;
    s.ws_root = None;
    s.ws_scroll = 0;
    s.ws_truncated = false;
    s.ws_inline = None;
    s.ws_search.clear();
    s.ws_search_hits.clear();
    s.ws_search_truncated = false;
    s.ws_search_pending = None;
    s.recent.clear();
    s.push_recent(&path);
    s.outline_active = 0;
    s.toast.clear();
    s.toast_until = None;
}

pub(crate) fn apply_scene(s: &mut State, name: &str) {
    match name {
        "empty" => {
            *s = State::new();
            s.theme = ThemeMode::Light;
        }
        "table" => open_fixture(s),
        "demo" => open_fixture(s),
        "mid" => {
            open_fixture(s);
            s.doc_mut().scroll_y = 1600.0;
        }
        "low" => {
            open_fixture(s);
            s.doc_mut().scroll_y = 3200.0;
        }
        "dark" => {
            open_fixture(s);
            s.theme = ThemeMode::Dark;
        }
        "reading" => {
            open_fixture(s);
            s.mode = Mode::Reading;
        }
        "source" => {
            open_fixture(s);
            s.mode = Mode::Source;
        }
        "menu" => {
            open_fixture(s);
            s.menu_open = Some(MenuId::File);
        }
        "submenu" => {
            open_fixture(s);
            s.menu_open = Some(MenuId::File);
            s.sub_open = Some(4);
        }
        "find" => {
            open_fixture(s);
            s.find_open = true;
            s.replace_open = true;
            s.find.text = "Markdown".into();
            s.replace.text = "MDView".into();
        }
        "settings" => {
            open_fixture(s);
            s.dialog = Some(DialogKind::Settings);
        }
        "shortcuts" => {
            open_fixture(s);
            s.dialog = Some(DialogKind::Shortcuts);
        }
        "about" => {
            open_fixture(s);
            s.dialog = Some(DialogKind::About);
        }
        "tabs" => {
            open_fixture(s);
            let id = s.alloc_id();
            let mut d = Doc::untitled(id);
            d.text = "# 草稿\n\n另一个标签页里的内容。".into();
            s.docs.push(d);
            s.active = 0;
        }
        "workspace" => {
            open_fixture(s);
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures");
            let root = std::path::absolute(&root).unwrap_or(root);
            let _ = s.open_workspace_dir(root);
        }
        _ => open_fixture(s),
    }
}
