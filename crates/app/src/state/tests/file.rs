use super::*;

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
