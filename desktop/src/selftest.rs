use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use app::Message;
use app::workspace;
use support::TextEncoding;

use crate::doc::BlockKind;
use crate::model::*;
use crate::persist;
use crate::platform::{current_log_dir, open_url};
use crate::plugins;
use crate::plugins::window_state::{self, WindowState as CachedWindowState};
use crate::render::{LAYER_BASE, create_headless_gpu, pick_alpha_mode, render_offscreen};
use crate::scenes::*;
use crate::state::view::*;
use crate::state::*;
use crate::ui::*;
use crate::{doc, edit};

pub(crate) fn run_selftest() -> Result<(), String> {
    match current_log_dir() {
        Some(dir) => {
            if !dir.join("mdview.log").is_file() || !dir.join("error.log").is_file() {
                return Err(format!("日志文件缺失：{}", dir.display()).into());
            }
            log::info!("自检：日志落盘目录 {}", dir.display());
        }
        None => return Err("日志目录初始化失败".into()),
    }
    let mut gpu = create_headless_gpu();
    let mut s = State::new();
    apply_scene(&mut s, "demo");
    s.window_size = (1200.0, 820.0);
    s.scale = 1.0;
    s.rebuild_layout(&mut gpu.font_system);
    let g = s.geom();
    let layout = s.layout.as_ref().ok_or("no layout")?;
    // 1) 命中测试任意块：选第 3 个标题块
    let target_bi = layout
        .blocks
        .iter()
        .position(|b| matches!(b.kind, BlockKind::Heading(_)) && b.start > 100)
        .ok_or("no target block")?;
    let target = &layout.blocks[target_bi];
    let t = layout.texts.get(target.texts.start).ok_or("no text item")?;
    let px = g.doc_x + t.x + 24.0;
    let py = g.doc_top + target.y - s.doc().scroll_y + 10.0;
    let hit = hit_doc(&s, (px, py)).ok_or("hit_doc none")?;
    if hit < target.start || hit > target.end {
        return Err(format!(
            "hit source {hit} not in block {}..{}",
            target.start, target.end
        ));
    }
    // 1b) 字符级折叠：隐藏标记不进入显示文本，但停靠点表里保留标记内的停靠点
    {
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.docs[0] = Doc::from_text(1, None, "前 **粗体** 后".into(), TextEncoding::Utf8);
        st.rebuild_layout(&mut gpu.font_system);
        let lay = st.layout.as_ref().ok_or("fold layout none")?;
        let mut shown = String::new();
        for t in &lay.texts {
            if let Some(buf) = lay.buffers.get(t.buf) {
                for run in buf.layout_runs() {
                    shown.push_str(run.text);
                }
            }
        }
        if shown.contains('*') || !shown.contains("粗体") {
            return Err(format!("folded view wrong: {shown:?}").into());
        }
        let l0 = st.docs[0]
            .app
            .layout
            .layout(markdown::BlockId(0))
            .ok_or("block layout none")?;
        let stops = l0.stops();
        let same_visual = stops
            .windows(2)
            .any(|w| w[0].visual == w[1].visual && w[0].byte != w[1].byte);
        if !same_visual {
            return Err("hidden marker stops missing".into());
        }
        // 回车按内核语义：列表续写标记
        let mut st2 = State::new();
        st2.docs[0] = Doc::from_text(1, None, "- 甲".into(), TextEncoding::Utf8);
        st2.docs[0].select_bytes(5, 5);
        st2.enter_key();
        if st2.docs[0].text != "- 甲\n- " {
            return Err(format!("kernel list newline failed: {:?}", st2.docs[0].text).into());
        }
    }
    // 2) 点击后光标吸附到停靠点，并能求出 caret 像素位置
    s.mode = Mode::Wysiwyg;
    s.doc_mut().select_bytes(hit, hit);
    s.rebuild_layout(&mut gpu.font_system);
    if s.doc().focus != hit {
        return Err(format!("click snap failed: hit={hit} focus={}", s.doc().focus).into());
    }
    if s.layout
        .as_ref()
        .and_then(|l| l.caret_rect(&s.doc().text, hit))
        .is_none()
    {
        return Err("caret rect missing".into());
    }
    // 3) 编辑 / 撤销
    let before = s.doc().text.clone();
    s.doc_mut().insert_text("XYZ");
    if s.doc().text.len() != before.len() + 3 {
        return Err("insert failed".into());
    }
    s.doc_mut().undo();
    if s.doc().text != before {
        return Err("undo failed".into());
    }
    // 4) 查找替换
    s.find.text = "Markdown".into();
    let ranges = s.find_ranges_on(&s.doc().text).map_err(|_| "regex")?;
    if ranges.is_empty() {
        return Err("find failed".into());
    }
    s.replace.text = "MD".into();
    s.replace_all();
    if s.doc().text.contains("Markdown") {
        return Err("replace_all failed".into());
    }
    // 5) 源码模式布局
    s.set_mode(Mode::Source);
    s.rebuild_layout(&mut gpu.font_system);
    if s.layout.as_ref().map(|l| l.blocks.len()).unwrap_or(0) != 1 {
        return Err("source layout should have 1 block".into());
    }

    // 6) 持久化、自动保存、崩溃备份、外部修改、未保存确认
    let tmp = std::env::temp_dir().join(format!("mdview-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    persist::set_config_dir(Some(tmp.join("cfg")));
    let cfg = persist::StoredConfig {
        theme: "dark".into(),
        font: "serif".into(),
        font_size: 16.0,
        width: 860.0,
        autosave: true,
        tab_width: 4,
        startup_view: "reading".into(),
        workspace: Some("C:\\work\\docs".into()),
    };
    persist::save_config(&cfg).map_err(|e| e.to_string())?;
    if persist::load_config() != cfg {
        return Err("config roundtrip failed".into());
    }
    persist::save_recent(&[PathBuf::from("C:\\a\\1.md"), PathBuf::from("C:\\b\\2.md")])
        .map_err(|e| e.to_string())?;
    if persist::load_recent().len() != 2 {
        return Err("recent roundtrip failed".into());
    }
    // 崩溃备份往返
    let bf = persist::write_backup(
        Some(Path::new("C:\\a\\1.md")),
        "gb18030",
        "# 标题\n\n正文",
        7,
    )
    .map_err(|e| e.to_string())?;
    let backs = persist::list_backups();
    if backs.len() != 1
        || backs[0].text != "# 标题\n\n正文"
        || backs[0].enc != "gb18030"
        || backs[0].path.as_deref() != Some(Path::new("C:\\a\\1.md"))
    {
        return Err("backup roundtrip failed".into());
    }
    persist::remove_backup_file(&bf);
    if !persist::list_backups().is_empty() {
        return Err("backup remove failed".into());
    }
    // 外部修改检测：变了只提示一次，不自动重载
    let doc_path = tmp.join("ext.md");
    std::fs::write(&doc_path, "hello").map_err(|e| e.to_string())?;
    let mut st = State::new();
    let id = st.alloc_id();
    st.docs[0] = Doc::from_text(
        id,
        Some(doc_path.clone()),
        "hello".into(),
        TextEncoding::Utf8,
    );
    if st.check_external() {
        return Err("external false positive".into());
    }
    std::fs::write(&doc_path, "hello world").map_err(|e| e.to_string())?;
    if !st.check_external() || !st.docs[0].external_changed {
        return Err("external change not detected".into());
    }
    if st.check_external() {
        return Err("external change should notify only once".into());
    }
    // 自动保存：脏文档写回原文件后不再脏
    let auto_path = tmp.join("auto.md");
    std::fs::write(&auto_path, "old").map_err(|e| e.to_string())?;
    let mut st = State::new();
    let id = st.alloc_id();
    let mut d = Doc::from_text(
        id,
        Some(auto_path.clone()),
        "old".into(),
        TextEncoding::Utf8,
    );
    let len = d.app.document.len_chars();
    d.send(Message::Edit {
        span: 0..len,
        insert: "new".into(),
    });
    st.docs[0] = d;
    st.prefs.autosave = true;
    st.auto_save_and_backup();
    if st.docs[0].dirty()
        || std::fs::read_to_string(&auto_path).map_err(|e| e.to_string())? != "new"
    {
        return Err("autosave failed".into());
    }
    // 未命名脏文档进入崩溃备份，并能恢复成脏文档
    let mut st = State::new();
    st.docs[0].insert_text("未保存草稿");
    st.auto_save_and_backup();
    if !persist::list_backups()
        .iter()
        .any(|b| b.text == "未保存草稿" && b.path.is_none())
    {
        return Err("untitled backup missing".into());
    }
    st.docs = vec![Doc::untitled(99)];
    st.active = 0;
    st.pending_recovery = persist::list_backups();
    st.apply_recovery();
    if st.docs.len() != 1
        || st.docs[0].text != "未保存草稿"
        || !st.docs[0].dirty()
        || !persist::list_backups().is_empty()
    {
        return Err("recovery failed".into());
    }
    // 脏标签关闭先弹确认；确认放弃后真正关闭
    let mut st = State::new();
    st.docs[0].insert_text("dirty");
    st.request_close_doc(0);
    if st.confirm.is_none() {
        return Err("dirty tab close should ask".into());
    }
    st.close_doc_now(0);
    if st.docs.len() != 1 || !st.docs[0].pristine() {
        return Err("close dirty tab failed".into());
    }
    // 重新加载脏文档先确认，确认后以磁盘内容替换
    let rel_path = tmp.join("reload.md");
    std::fs::write(&rel_path, "disk").map_err(|e| e.to_string())?;
    let mut st = State::new();
    let id = st.alloc_id();
    let mut d = Doc::from_text(
        id,
        Some(rel_path.clone()),
        "disk".into(),
        TextEncoding::Utf8,
    );
    let len = d.app.document.len_chars();
    d.send(Message::Edit {
        span: 0..len,
        insert: "edited".into(),
    });
    st.docs[0] = d;
    st.reload_active();
    if st.confirm.is_none() {
        return Err("reload dirty should ask".into());
    }
    st.reload_now();
    if st.docs[0].text != "disk" || st.docs[0].dirty() {
        return Err("reload failed".into());
    }
    // CRLF 文档打开转 LF、写回仍保留 CRLF
    let crlf_path = tmp.join("crlf.md");
    std::fs::write(&crlf_path, "# 标题\r\n\r\n正文\r\n").map_err(|e| e.to_string())?;
    let crlf_file = support::read_text_file(&crlf_path).map_err(|e| e.to_string())?;
    let (t, enc, crlf) = (crlf_file.text, crlf_file.encoding, crlf_file.crlf);
    if !crlf || t.contains('\r') {
        return Err("crlf read failed".into());
    }
    support::write_text_file(&crlf_path, "甲\n乙\n", enc, crlf).map_err(|e| e.to_string())?;
    let raw = std::fs::read_to_string(&crlf_path).map_err(|e| e.to_string())?;
    if raw != "甲\r\n乙\r\n" {
        return Err("crlf write failed".into());
    }
    // 导出 HTML：Markdown 转 HTML + 相对路径图片内联成 data URL
    std::fs::write(tmp.join("pic.png"), [0x89u8, 0x50, 0x4e, 0x47]).map_err(|e| e.to_string())?;
    let html = markdown::export_html("# 标题\n\n**粗体**\n\n![图](pic.png)\n", "测试", Some(&tmp));
    if !html.contains("<h1>标题</h1>")
        || !html.contains("<strong>粗体</strong>")
        || !html.contains("data:image/png;base64,")
    {
        return Err("export html failed".into());
    }
    // 7) 编辑语义：智能回车 / 整对删标记 / 段末接段 / Tab 缩进 / 行内格式 toggle
    {
        let (t, c) = edit::enter_edit("- 甲", 5);
        if t != "- 甲\n- " || c != t.len() {
            return Err("list enter failed".into());
        }
        let (t, _) = edit::enter_edit("1. 甲", 6);
        if !t.starts_with("1. 甲\n2. ") {
            return Err("ordered list enter failed".into());
        }
        let (t, c) = edit::enter_edit("- 甲\n- ", 8);
        if t != "- 甲\n" || c != 6 {
            return Err("empty list exit failed".into());
        }
        let (t, _) = edit::enter_edit("> 引", 5);
        if !t.starts_with("> 引\n> ") {
            return Err("quote enter failed".into());
        }
        let (t, c) = edit::enter_edit("> ", 2);
        if !t.is_empty() || c != 0 {
            return Err("empty quote exit failed".into());
        }
        let (t, c) = edit::enter_edit("甲", 3);
        if t != "甲\n\n" || c != 5 {
            return Err("paragraph enter failed".into());
        }
        let tbl = "| a | b |\n| --- | --- |\n| 1 | 2 |";
        let (t, _) = edit::enter_edit(tbl, 3);
        if !t.contains("| --- | --- |\n|  |  |\n| 1 | 2 |") {
            return Err("table enter failed".into());
        }
        // 整对删标记
        let (t, c) = edit::smart_backspace("**粗体**", 2).ok_or("backspace marker none")?;
        if t != "粗体" || c != 0 {
            return Err("backspace strong failed".into());
        }
        let (t, c) = edit::smart_backspace("**粗体**", 1).ok_or("backspace open none")?;
        if t != "粗体" || c != 0 {
            return Err("backspace open marker failed".into());
        }
        let (t, c) = edit::smart_backspace("**粗体**", 9).ok_or("backspace close none")?;
        if t != "粗体" || c != 6 {
            return Err("backspace close marker failed".into());
        }
        let (t, c) = edit::smart_backspace("**粗**", 5).ok_or("backspace collapse none")?;
        if !t.is_empty() || c != 0 {
            return Err("backspace collapse failed".into());
        }
        if edit::smart_backspace("abc", 2).is_some() {
            return Err("plain backspace should be default".into());
        }
        // Delete 落在标记里 + 段末接段
        let (t, c) = edit::smart_delete_forward("**x**", 0).ok_or("delete marker none")?;
        if t != "x" || c != 0 {
            return Err("delete marker failed".into());
        }
        let (t, c) = edit::smart_delete_forward("甲\n\n乙", 3).ok_or("merge none")?;
        if t != "甲乙" || c != 3 {
            return Err("merge paragraph failed".into());
        }
        if edit::smart_delete_forward("甲\n\n```\nx\n```", 3).is_some() {
            return Err("merge into code should be rejected".into());
        }
        // 行级缩进 / 反缩进
        let (t, s, e) = edit::indent_lines("- 甲\n- 乙\n", 0, 11, false, 2);
        if t != "  - 甲\n  - 乙\n" || s != 2 || e != 15 {
            return Err("indent selection failed".into());
        }
        let (t, s, e) = edit::indent_lines("  - 甲\n  - 乙\n", 2, 15, true, 2);
        if t != "- 甲\n- 乙\n" || s != 0 || e != 11 {
            return Err("unindent selection failed".into());
        }
        let (t, _, _) = edit::indent_lines("| a |\n| b |", 0, 11, false, 2);
        if t != "| a |\n| b |" {
            return Err("table indent should be skipped".into());
        }
        // 偏好里的 Tab 宽度作用于普通段落插入
        let mut st = State::new();
        st.prefs.tab_width = 4;
        st.docs[0] = Doc::from_text(1, None, "ab".into(), TextEncoding::Utf8);
        st.docs[0].select_bytes(2, 2);
        st.tab_key(false);
        if st.docs[0].text != "ab    " || st.docs[0].focus != 6 {
            return Err(format!(
                "tab width pref failed: text={:?} focus={}",
                st.docs[0].text, st.docs[0].focus
            )
            .into());
        }
        // 停靠点表：粗体块里左右移动按停靠点跨过隐藏标记
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, "x **粗体** y".into(), TextEncoding::Utf8);
        st.docs[0].select_bytes(0, 0);
        let before = st.docs[0].focus;
        for _ in 0..3 {
            st.docs[0].send(Message::MoveCaret {
                delta: 1,
                extend: false,
            });
        }
        if st.docs[0].focus <= before {
            return Err("stop-table move failed".into());
        }
        // 标记扫描与包裹判定
        let spans = edit::marker_spans("**粗** 与 *斜* 和 `代码` 及 ~~删~~");
        let kinds: Vec<_> = spans.iter().map(|s| s.kind).collect();
        if kinds
            != vec![
                edit::MarkerKind::Strong,
                edit::MarkerKind::Em,
                edit::MarkerKind::Code,
                edit::MarkerKind::Strike,
            ]
        {
            return Err("marker scan failed".into());
        }
        if !edit::is_wrapped("**", "**", "**", "**") || edit::is_wrapped("**", "**", "*", "*") {
            return Err("wrap detection failed".into());
        }
        // 行内格式（走停靠点内核）：包选區 / 一次撤销 / 嵌套样式拒绝 / 无选区占位
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, "*斜*".into(), TextEncoding::Utf8);
        st.docs[0].select_bytes(2, 2);
        st.toggle_inline(edit::MarkerKind::Strong);
        if st.docs[0].text != "*斜*" {
            return Err("inline should reject nested style".into());
        }
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, "abc".into(), TextEncoding::Utf8);
        st.docs[0].select_bytes(0, 3);
        st.toggle_inline(edit::MarkerKind::Strong);
        if st.docs[0].text != "**abc**" {
            return Err(format!("wrap selection inline failed: {}", st.docs[0].text).into());
        }
        st.docs[0].undo();
        if st.docs[0].text != "abc" {
            return Err("inline undo failed".into());
        }
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, String::new(), TextEncoding::Utf8);
        st.toggle_inline(edit::MarkerKind::Em);
        if !st.docs[0].text.starts_with('*') || !st.docs[0].has_selection() {
            return Err(format!("placeholder inline failed: {}", st.docs[0].text).into());
        }
        // 链接识别：点击链接文字命中 URL，图片返回 is_image
        let ht = "看 [示例](https://example.com/a) 与 ![图](pic.png)";
        let link_pos = ht.find("示例").unwrap() + 1;
        match doc::link_at(ht, link_pos) {
            Some(l) if l.url == "https://example.com/a" && !l.is_image => {}
            _ => return Err("link_at link failed".into()),
        }
        let img_pos = ht.find("图").unwrap();
        match doc::link_at(ht, img_pos) {
            Some(l) if l.url == "pic.png" && l.is_image => {}
            _ => return Err("link_at image failed".into()),
        }
        if !open_url("javascript:alert(1)") {
            // 白名单以外必须拒绝；返回 false 即拒绝
        } else {
            return Err("non-whitelisted url should be rejected".into());
        }
        // 正则替换支持 $1 捕获组
        let mut st = State::new();
        st.docs[0] = Doc::from_text(1, None, "foo bar foo".into(), TextEncoding::Utf8);
        st.find.text = r"(f\w+)".into();
        st.regex_mode = true;
        st.replace.text = "[$1]".into();
        st.replace_all();
        if st.docs[0].text != "[foo] bar [foo]" {
            return Err(format!("regex capture replace failed: {}", st.docs[0].text).into());
        }
        // Toast：3 秒后自动收起
        {
            let mut st = State::new();
            st.toast("提示");
            let remaining = st
                .toast_until
                .map(|t| t.saturating_duration_since(Instant::now()))
                .unwrap_or_default();
            if remaining > Duration::from_secs(3) || remaining < Duration::from_millis(2500) {
                return Err("toast duration should be about 3s".into());
            }
            if st.expire_toast(Instant::now() + Duration::from_millis(2900)) || st.toast.is_empty()
            {
                return Err("toast expired too early".into());
            }
            if !st.expire_toast(Instant::now() + Duration::from_millis(3100))
                || !st.toast.is_empty()
            {
                return Err("toast did not expire after 3s".into());
            }
        }
        // 表格：单元格上下文 / Tab 跨格 / 增删行列 / 按列排序
        let tbl = "| 名 | 数 |\n| --- | ---: |\n| b | 10 |\n| a | 2 |";
        let ctx = edit::table_ctx(tbl, tbl.find('b').unwrap()).ok_or("table ctx none")?;
        if ctx.row_line != 2 || ctx.col != 0 || ctx.cols != 2 {
            return Err(format!(
                "table ctx failed: row={} col={} cols={}",
                ctx.row_line, ctx.col, ctx.cols
            )
            .into());
        }
        let (s, e) =
            edit::table_tab(tbl, tbl.find('名').unwrap() + 1, false).ok_or("table tab none")?;
        if &tbl[s..e] != "数" {
            return Err(format!("table tab failed: {:?}", &tbl[s..e]).into());
        }
        let (sorted, _) =
            edit::table_sort(tbl, tbl.find("10").unwrap(), true).ok_or("table sort none")?;
        if sorted != "| 名 | 数 |\n| --- | ---: |\n| a | 2 |\n| b | 10 |" {
            return Err(format!("table sort failed: {sorted}").into());
        }
        let (added, _) =
            edit::table_insert_row(tbl, tbl.find('a').unwrap()).ok_or("table add row none")?;
        if added.lines().count() != 5 || !added.contains("|  |  |") {
            return Err("table insert row failed".into());
        }
        if edit::table_delete_row(tbl, tbl.find('名').unwrap()).is_some() {
            return Err("table delete header row should be rejected".into());
        }
        let (deleted, _) =
            edit::table_delete_col(tbl, tbl.find('名').unwrap()).ok_or("table del col none")?;
        if deleted != "| 数 |\n| ---: |\n| 10 |\n| 2 |" {
            return Err(format!("table delete col failed: {deleted}").into());
        }
        let (added_col, _) =
            edit::table_insert_col(tbl, tbl.find('名').unwrap()).ok_or("table add col none")?;
        if !added_col
            .lines()
            .nth(1)
            .unwrap_or("")
            .contains("| --- | --- | ---: |")
        {
            return Err(format!("table insert col failed: {added_col}").into());
        }
        // 代码块着色：token 来自 markdown，未知语言无 token
        let mut st = State::new();
        st.docs[0] = Doc::from_text(
            1,
            None,
            "```rust\nfn main() { let x = \"s\"; // c\n 1 }\n```".into(),
            TextEncoding::Utf8,
        );
        let toks: Vec<_> = st.docs[0]
            .app
            .parsed
            .blocks
            .iter()
            .flat_map(|b| b.tokens.iter())
            .collect();
        if toks.len() < 4 {
            return Err("code highlight failed".into());
        }
        let mut st2 = State::new();
        st2.docs[0] = Doc::from_text(
            1,
            None,
            "```unknown-lang\nplain text\n```".into(),
            TextEncoding::Utf8,
        );
        if st2.docs[0]
            .app
            .parsed
            .blocks
            .iter()
            .any(|b| !b.tokens.is_empty())
        {
            return Err("unknown lang should not highlight".into());
        }
        // 独立成段的图片：布局占位 + GPU 纹理绘制（离屏渲染后采样像素应为红色）
        let img_path = tmp.join("red.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([255, 0, 0, 255]))
            .save(&img_path)
            .map_err(|e| e.to_string())?;
        let mut s_img = State::new();
        s_img.window_size = (800.0, 600.0);
        let id = s_img.alloc_id();
        let d = Doc::from_text(
            id,
            Some(tmp.join("imgdoc.md")),
            "# 图片\n\n![红图](red.png)\n".into(),
            TextEncoding::Utf8,
        );
        s_img.docs[0] = d;
        s_img.rebuild_layout(&mut gpu.font_system);
        let (placed, images_len) = match s_img.layout.as_ref() {
            Some(l) => (l.images.first().cloned(), l.images.len()),
            None => (None, 0),
        };
        let placed = placed.ok_or("image layout none")?;
        if images_len != 1 {
            return Err(format!("image layout count {images_len}").into());
        }
        if (placed.w - 8.0).abs() > 0.01 || (placed.h - 4.0).abs() > 0.01 {
            return Err(format!("image size {}x{}", placed.w, placed.h).into());
        }
        let mut ui_cache = crate::ui::UiTextCache::default();
        let (scene, _hits) = paint_scene(&s_img, &mut gpu.font_system, &mut ui_cache);
        if scene.layers[LAYER_BASE].images.len() != 1 {
            return Err("scene image missing".into());
        }
        let px = render_offscreen(&mut gpu, &scene);
        let g2 = s_img.geom();
        let sx = (g2.doc_x + placed.x + 3.0).round() as usize;
        let sy = (g2.doc_top - s_img.doc().scroll_y + placed.y + 2.0).round() as usize;
        let w_px = (s_img.window_size.0 * s_img.scale).round() as usize;
        let idx = (sy * w_px + sx) * 4;
        if idx + 3 >= px.len() || px[idx] < 200 || px[idx + 1] > 60 || px[idx + 2] > 60 {
            return Err(format!("image pixel color wrong: {:?}", px.get(idx..idx + 4)).into());
        }
        // 只有一段图片的文档：图片块仍是图片（不因光标在块内而展开成源码）
        let mut s_only = State::new();
        s_only.window_size = (800.0, 600.0);
        let only_id = s_only.alloc_id();
        s_only.docs[0] = Doc::from_text(
            only_id,
            Some(tmp.join("imgonly.md")),
            "![红图](red.png)".into(),
            TextEncoding::Utf8,
        );
        s_only.rebuild_layout(&mut gpu.font_system);
        if s_only.layout.as_ref().map(|l| l.images.len()).unwrap_or(0) != 1 {
            return Err("image-only block should still render".into());
        }
        // 图片块按原子删除；在图片块里打字不会写进隐藏源码
        let (next, c) =
            edit::delete_image_block("![红图](red.png)", 2).ok_or("delete image none")?;
        if !next.is_empty() || c != 0 {
            return Err("delete image block failed".into());
        }
        // 图片原子在停靠点表里是一个不可进入的停靠点
        let img_atom = Doc::from_text(
            1,
            Some(tmp.join("imgonly.md")),
            "![红图](red.png)".into(),
            TextEncoding::Utf8,
        );
        if img_atom.app.layout.stops() < 2 {
            return Err("image atom stops missing".into());
        }
        // 视觉行首尾（软换行的长段落里 Home/End 不再跳到整段两端）
        let mut s2 = State::new();
        s2.window_size = (800.0, 600.0);
        s2.prefs.width = 380.0;
        s2.docs[0] = Doc::from_text(1, None, "甲".repeat(120), TextEncoding::Utf8);
        s2.docs[0].select_bytes(120, 120);
        s2.rebuild_layout(&mut gpu.font_system);
        match (s2.visual_line_edge(false), s2.visual_line_edge(true)) {
            (Some(ls), Some(le)) => {
                if !(ls > 0 && ls < 120 && le >= 120 && le < s2.docs[0].text.len()) {
                    return Err(format!("visual line edge failed: {ls}..{le}").into());
                }
            }
            _ => return Err("visual line edge missing".into()),
        }
    }
    // 8) 工作区管理：目录树懒加载、新建 / 重命名 / 删除、全文搜索与改绑
    {
        let ws_dir = tmp.join("ws");
        std::fs::create_dir_all(ws_dir.join("sub")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(ws_dir.join("node_modules")).map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("a.md"), "# A\n\nneedle one\n").map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("b.txt"), "second needle line\n").map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("sub/c.md"), "deep needle\n").map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join(".hidden.md"), "needle hidden\n").map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("node_modules/x.md"), "needle node_modules\n")
            .map_err(|e| e.to_string())?;
        std::fs::write(ws_dir.join("pic.png"), [1u8, 2, 3]).map_err(|e| e.to_string())?;
        let listing = workspace::read_dir(&ws_dir)?;
        let names: Vec<(String, bool)> = listing
            .entries
            .iter()
            .map(|e| (e.name.clone(), e.dir))
            .collect();
        if names
            != vec![
                ("sub".to_string(), true),
                ("a.md".to_string(), false),
                ("b.txt".to_string(), false),
            ]
        {
            return Err(format!("workspace listing wrong: {names:?}").into());
        }
        let sub_path = listing.entries[0].path.clone();
        let mut nodes = workspace::from_entries(listing.entries.clone());
        let sub_listing = workspace::read_dir(Path::new(&sub_path))?;
        if !workspace::attach_children(&mut nodes, &sub_path, sub_listing.entries) {
            return Err("attach children failed".into());
        }
        if let Some(node) = workspace::find_node(&mut nodes, &sub_path) {
            node.expanded = true;
        }
        let mut rows = Vec::new();
        workspace::flatten(&nodes, 0, &mut rows);
        if rows.len() != 4 || rows[1].name != "c.md" || rows[1].depth != 1 {
            return Err(format!("workspace flatten wrong: len={}", rows.len()).into());
        }
        let created = workspace::create_file(&ws_dir, "new")?;
        if created.name != "new.md" {
            return Err(format!("create_file name wrong: {}", created.name).into());
        }
        if workspace::create_file(&ws_dir, "new.md").is_ok() {
            return Err("duplicate create should fail".into());
        }
        let folder = workspace::create_folder(&ws_dir, "notes")?;
        let renamed = workspace::rename_entry(Path::new(&created.path), "renamed")?;
        if renamed.name != "renamed.md" {
            return Err(format!("rename wrong: {}", renamed.name).into());
        }
        let rebased = workspace::rebased(
            Path::new(&created.path),
            Path::new(&renamed.path),
            Path::new(&created.path),
        )
        .ok_or("rebase none")?;
        if rebased != PathBuf::from(&renamed.path) {
            return Err("rebase target wrong".into());
        }
        workspace::delete_entry(Path::new(&renamed.path))?;
        workspace::delete_entry(Path::new(&folder.path))?;
        let res = workspace::search(&ws_dir, "NEEDLE", false)?;
        if res.hits.len() != 3 || !res.hits.iter().any(|h| h.name == "a.md" && h.line == 3) {
            return Err(format!("workspace search wrong: {} hits", res.hits.len()).into());
        }
        if !workspace::search(&ws_dir, "NEEDLE", true)?.hits.is_empty() {
            return Err("case-sensitive search should miss".into());
        }
        // 状态层：新建并打开、重命名改绑、搜索
        let mut st = State::new();
        st.open_workspace_dir(ws_dir.clone())?;
        let ws_root_str = ws_dir.to_string_lossy().into_owned();
        st.start_ws_inline(
            WsInlineKind::NewFile,
            ws_root_str,
            None,
            false,
            "via_ui".into(),
        );
        st.commit_ws_inline();
        let old_path = ws_dir.join("via_ui.md");
        if !old_path.is_file() {
            return Err("inline new file failed".into());
        }
        st.docs[0].path = Some(old_path.clone());
        st.docs[0].app.path = Some(old_path.clone());
        let ren = workspace::rename_entry(&old_path, "renamed_ui")?;
        st.rebind_after_rename(&old_path, Path::new(&ren.path));
        if !st
            .doc()
            .path
            .as_ref()
            .is_some_and(|p| p.ends_with("renamed_ui.md"))
        {
            return Err("rename rebind failed".into());
        }
        st.ws_search = "needle".into();
        st.run_ws_search();
        if st.ws_search_hits.len() != 3 {
            return Err(format!("state search hits {}", st.ws_search_hits.len()).into());
        }
    }
    // 9) 多窗口与单实例：文档 id 跨窗口唯一、窗口几何持久化、文件锁与请求队列
    {
        let a = State::new();
        let b = State::new();
        if a.docs[0].id == b.docs[0].id {
            return Err("doc ids must be unique across windows".into());
        }
        let wdir = tmp.join("window-state");
        let cached = CachedWindowState {
            width: 1000.0,
            height: 700.0,
            x: Some(120.0),
            y: Some(80.0),
            maximized: true,
        };
        window_state::save(&wdir, &cached).map_err(|e| e.to_string())?;
        if window_state::load(&wdir) != cached {
            return Err("window state cache roundtrip failed".into());
        }
        let clamped = CachedWindowState {
            width: 10.0,
            height: 10.0,
            x: Some(f32::NAN),
            y: Some(50.0),
            maximized: false,
        };
        window_state::save(&wdir, &clamped).map_err(|e| e.to_string())?;
        let loaded = window_state::load(&wdir);
        if loaded.width != window_state::MIN_WIDTH
            || loaded.height != window_state::MIN_HEIGHT
            || loaded.x.is_some()
            || loaded.y.is_some()
        {
            return Err(format!("window state cache clamp wrong: {loaded:?}").into());
        }
        if window_state::load(&tmp.join("no-such-window-state")) != CachedWindowState::default() {
            return Err("window state cache default wrong".into());
        }
        let inst_dir = tmp.join("instance");
        let primary = plugins::single_instance::acquire(&inst_dir)
            .map_err(|e| e.to_string())?
            .ok_or("first instance should acquire lock")?;
        if plugins::single_instance::acquire(&inst_dir)
            .map_err(|e| e.to_string())?
            .is_some()
        {
            return Err("second instance should be blocked by lock".into());
        }
        let fpath = tmp.join("second.md");
        plugins::single_instance::send_request(&inst_dir, Some(&fpath))
            .map_err(|e| e.to_string())?;
        plugins::single_instance::send_request(&inst_dir, None).map_err(|e| e.to_string())?;
        let reqs = plugins::single_instance::take_requests(&inst_dir);
        if reqs.len() != 2
            || !reqs.iter().any(|r| r.as_deref() == Some(fpath.as_path()))
            || !reqs.iter().any(|r| r.is_none())
        {
            return Err(format!("single instance requests wrong: {reqs:?}").into());
        }
        drop(primary);
        let primary2 = plugins::single_instance::acquire(&inst_dir)
            .map_err(|e| e.to_string())?
            .ok_or("lock should be reacquirable after drop")?;
        drop(primary2);
        let req_dir = inst_dir.join("instance-requests");
        std::fs::create_dir_all(&req_dir).map_err(|e| e.to_string())?;
        std::fs::write(req_dir.join("stale.req"), "stale").map_err(|e| e.to_string())?;
        let primary3 = plugins::single_instance::acquire(&inst_dir)
            .map_err(|e| e.to_string())?
            .ok_or("third acquire failed")?;
        if !plugins::single_instance::take_requests(&inst_dir).is_empty() {
            return Err("stale requests should be cleared on acquire".into());
        }
        drop(primary3);
    }
    // 10) 原生半透明底材：生效时画布清屏透明、标题栏是 92% 玻璃层；
    // 底材不可用时回到不透明纯色，surface 按平台挑能保留 alpha 的合成模式。
    {
        let mut st = State::new();
        st.window_size = (900.0, 600.0);
        st.scale = 1.0;
        st.native_backdrop = false;
        let mut ui_cache = crate::ui::UiTextCache::default();
        let (solid, _) = paint_scene(&st, &mut gpu.font_system, &mut ui_cache);
        if (solid.clear[3] - 1.0).abs() > 0.001 {
            return Err(format!("solid clear should be opaque: {:?}", solid.clear).into());
        }
        st.native_backdrop = true;
        let (glass, _) = paint_scene(&st, &mut gpu.font_system, &mut ui_cache);
        if glass.clear[3].abs() > 0.001 {
            return Err(format!("backdrop clear should be transparent: {:?}", glass.clear).into());
        }
        let bar_alpha = glass.layers[LAYER_BASE]
            .shapes
            .first()
            .map(|s| s.color[3])
            .unwrap_or(0.0);
        if (bar_alpha - 0.92).abs() > 0.001 {
            return Err(format!("glass titlebar alpha wrong: {bar_alpha}").into());
        }
        use wgpu::CompositeAlphaMode::{Auto, Opaque, PostMultiplied, PreMultiplied};
        if pick_alpha_mode(&[Opaque, PostMultiplied, PreMultiplied], true) != PreMultiplied
            || pick_alpha_mode(&[Opaque, PostMultiplied], true) != PostMultiplied
            || pick_alpha_mode(&[Opaque], true) != Auto
            || pick_alpha_mode(&[Opaque, PreMultiplied], false) != Auto
        {
            return Err("surface alpha mode selection wrong".into());
        }
        // 标题栏按钮悬停：关闭按钮画系统红底，最小化 / 最大化画主题弱高亮。
        st.hover_title = Some(TitleButton::Close);
        let (hover_scene, _) = paint_scene(&st, &mut gpu.font_system, &mut ui_cache);
        let red = crate::theme::hex(0xc42b1c);
        let has_close_hover = hover_scene.layers[LAYER_BASE].shapes.iter().any(|shape| {
            (shape.color[0] - red.r).abs() < 0.001
                && (shape.color[1] - red.g).abs() < 0.001
                && (shape.color[2] - red.b).abs() < 0.001
                && (shape.color[3] - 1.0).abs() < 0.001
        });
        if !has_close_hover {
            return Err("titlebar close hover background missing".into());
        }
        st.hover_title = Some(TitleButton::Min);
        let (min_scene, _) = paint_scene(&st, &mut gpu.font_system, &mut ui_cache);
        let hover_alpha = crate::theme::Palette::new(false).hover.a;
        let has_min_hover = min_scene.layers[LAYER_BASE].shapes.iter().any(|shape| {
            (shape.color[3] - hover_alpha).abs() < 0.001
                && shape.rect[0] == (st.window_size.0 - 138.0) * st.scale
        });
        if !has_min_hover {
            return Err("titlebar min hover background missing".into());
        }
    }
    persist::set_config_dir(None);
    let _ = std::fs::remove_dir_all(&tmp);

    println!(
        "selftest ok: hit={hit} block={target_bi} find={} ",
        ranges.len()
    );
    Ok(())
}
