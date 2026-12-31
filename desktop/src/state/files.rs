use super::*;
use app::workspace;
use std::fs;

impl State {
    pub(crate) fn open_path(&mut self, path: PathBuf) {
        let abs = std::path::absolute(&path).unwrap_or(path);
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| d.path.as_deref().is_some_and(|p| same_path(p, &abs)))
        {
            self.active = i;
            self.focus_field = FocusField::Doc;
            self.outline_active = 0;
            self.outline_scroll = 0;
            self.toast(format!(
                "已打开：{}",
                abs.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ));
            return;
        }
        match support::read_text_file(&abs) {
            Ok(file) => {
                let text = file.text;
                let enc = file.encoding;
                let crlf = file.crlf;
                let bytes = text.len();
                let id = self.alloc_id();
                let mut doc = Doc::from_text(id, Some(abs.clone()), text, enc);
                doc.crlf = crlf;
                log::info!(
                    "打开文件：{}（{} 字节，编码={}，CRLF={}）",
                    abs.display(),
                    bytes,
                    enc.label(),
                    crlf
                );
                if self.doc().pristine() {
                    let ai = self.active_index();
                    self.docs[ai] = doc;
                } else {
                    self.docs.push(doc);
                    self.active = self.docs.len() - 1;
                }
                self.focus_field = FocusField::Doc;
                self.outline_active = 0;
                self.outline_scroll = 0;
                self.push_recent(&abs);
                let inside_ws = self
                    .ws_root
                    .as_ref()
                    .is_some_and(|r| workspace::within_root(Path::new(&r.path), &abs));
                if inside_ws {
                    self.refresh_workspace();
                }
                self.toast("已打开文件");
            }
            Err(e) => {
                log::warn!("打开文件失败：{}：{e}", abs.display());
                self.toast(format!("打开文件失败：{e}"));
            }
        }
    }
    pub(crate) fn open_file_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("打开 Markdown 文件")
            .add_filter("Markdown", &["md", "markdown", "txt"])
            .pick_file()
        {
            self.open_path(path);
        }
    }
    pub(crate) fn open_folder(&mut self, dir: PathBuf) {
        match self.open_workspace_dir(dir.clone()) {
            Ok(()) => self.toast(format!("已打开：{}", dir.display())),
            Err(e) => self.toast(e),
        }
    }
    pub(crate) fn open_folder_dialog(&mut self) {
        if let Some(dir) = rfd::FileDialog::new()
            .set_title("打开文件夹（作为工作区）")
            .pick_folder()
        {
            self.open_folder(dir);
        }
    }
    /// 保存指定标签页；返回 false 表示用户取消另存为或写盘失败。
    pub(crate) fn save_doc(&mut self, index: usize, save_as: bool) -> bool {
        if index >= self.docs.len() {
            return false;
        }
        let ws_fallback = self.workspace_path();
        let doc = &self.docs[index];
        let existing = if save_as { None } else { doc.path.clone() };
        let path = if let Some(p) = existing {
            Some(p)
        } else {
            let suggested = doc
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名.md".to_string());
            let mut dlg = rfd::FileDialog::new()
                .set_title("保存 Markdown 文件")
                .add_filter("Markdown", &["md", "markdown"])
                .set_file_name(suggested);
            if let Some(dir) = doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .or(ws_fallback.as_deref())
            {
                dlg = dlg.set_directory(dir);
            }
            dlg.save_file()
        };
        let Some(path) = path else { return false };
        let abs = std::path::absolute(&path).unwrap_or(path);
        let text = self.docs[index].text.clone();
        let enc = self.docs[index].encoding;
        let crlf = self.docs[index].crlf;
        match support::write_text_file(&abs, &text, enc, crlf) {
            Ok(()) => {
                log::info!("保存文件：{}", abs.display());
                let old_path = self.docs[index].path.clone();
                let id = self.docs[index].id;
                let doc = &mut self.docs[index];
                doc.path = Some(abs.clone());
                doc.app.path = Some(abs.clone());
                doc.mark_saved();
                persist::remove_backup(old_path.as_deref(), id);
                persist::remove_backup(Some(&abs), id);
                let p = abs.clone();
                self.push_recent(&p);
                if self.ws_root.is_some() {
                    self.refresh_workspace();
                }
                true
            }
            Err(e) => {
                log::error!("保存文件失败：{}：{e}", abs.display());
                self.toast(format!("保存失败：{e}"));
                false
            }
        }
    }
    pub(crate) fn save_active(&mut self, save_as: bool) {
        let i = self.active_index();
        if self.save_doc(i, save_as) {
            self.toast("已保存");
        }
    }
    /// 导出为自带样式的单文件 HTML，相对路径图片就地内联为 data URL。
    pub(crate) fn export_html_dialog(&mut self) {
        let (suggested, base_dir, title, text) = {
            let doc = self.doc();
            let suggested = doc
                .path
                .as_ref()
                .map(|p| {
                    p.with_extension("html")
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "未命名.html".into())
                })
                .unwrap_or_else(|| "未命名.html".into());
            let base_dir = doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(|p| p.to_path_buf())
                .or_else(|| self.workspace_path());
            let title = doc
                .path
                .as_ref()
                .and_then(|p| p.file_stem())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名".into());
            (suggested, base_dir, title, doc.text.clone())
        };
        let mut dlg = rfd::FileDialog::new()
            .set_title("导出 HTML")
            .add_filter("HTML", &["html"])
            .set_file_name(suggested);
        if let Some(dir) = base_dir.as_deref() {
            dlg = dlg.set_directory(dir);
        }
        let Some(path) = dlg.save_file() else {
            return;
        };
        let html = markdown::export_html(&text, &title, base_dir.as_deref());
        match fs::write(&path, html) {
            Ok(()) => {
                log::info!("导出 HTML：{}", path.display());
                self.toast(format!("已导出：{}", path.display()));
            }
            Err(e) => {
                log::error!("导出 HTML 失败：{}：{e}", path.display());
                self.toast(format!("导出失败：{e}"));
            }
        }
    }
    /// 重新加载入口：脏文档先确认，未命名文档直接提示。
    pub(crate) fn reload_active(&mut self) {
        let Some(_) = self.doc().path.clone() else {
            self.toast("当前文档尚未保存");
            return;
        };
        if self.doc().dirty() {
            let name = self.doc().name();
            self.confirm = Some(ConfirmState::reload(&name));
            return;
        }
        self.reload_now();
    }
    pub(crate) fn reload_now(&mut self) {
        let Some(path) = self.doc().path.clone() else {
            self.toast("当前文档尚未保存");
            return;
        };
        match support::read_text_file(&path) {
            Ok(file) => {
                log::info!("重新加载：{}", path.display());
                let text = file.text;
                let enc = file.encoding;
                let crlf = file.crlf;
                let id = self.doc().id;
                let mut doc = Doc::from_text(id, Some(path), text, enc);
                doc.crlf = crlf;
                let i = self.active_index();
                persist::remove_backup(self.docs[i].path.as_deref(), self.docs[i].id);
                self.docs[i] = doc;
                self.toast("已重新加载");
            }
            Err(e) => {
                log::warn!("重新加载失败：{}：{e}", path.display());
                self.toast(format!("重新加载失败：{e}"));
            }
        }
    }
    pub(crate) fn new_tab(&mut self) {
        let id = self.alloc_id();
        self.docs.push(Doc::untitled(id));
        self.active = self.docs.len() - 1;
        self.focus_field = FocusField::Doc;
        self.outline_active = 0;
        self.outline_scroll = 0;
        self.toast("已新建文档");
    }
    pub(crate) fn new_file(&mut self) {
        if self.doc().pristine() {
            self.toast("已新建文档");
        } else {
            self.new_tab();
        }
    }
    pub(crate) fn switch_doc(&mut self, i: usize) {
        if i < self.docs.len() {
            self.active = i;
            self.focus_field = FocusField::Doc;
            self.outline_active = 0;
            self.outline_scroll = 0;
        }
    }
    /// 请求关闭标签页：脏文档先弹确认，干净文档直接关闭。
    pub(crate) fn request_close_doc(&mut self, i: usize) {
        if i >= self.docs.len() {
            return;
        }
        if self.docs[i].dirty() {
            let name = self.docs[i].name();
            self.confirm = Some(ConfirmState::close_tab(i, &name));
            return;
        }
        self.close_doc_now(i);
    }
    pub(crate) fn close_doc_now(&mut self, i: usize) {
        if i >= self.docs.len() {
            return;
        }
        persist::remove_backup(self.docs[i].path.as_deref(), self.docs[i].id);
        if self.docs.len() == 1 {
            let id = self.alloc_id();
            self.docs[0] = Doc::untitled(id);
            self.active = 0;
        } else {
            self.docs.remove(i);
            if self.active >= self.docs.len() {
                self.active = self.docs.len() - 1;
            } else if i < self.active {
                self.active -= 1;
            }
        }
        self.outline_active = 0;
        self.outline_scroll = 0;
    }
    /// 插入图片：选中的图片复制到文档同级 `assets/` 再写相对路径；重名自动改名，未保存的文档退回绝对路径。
    pub(crate) fn insert_image_dialog(&mut self) {
        let Some(src) = rfd::FileDialog::new()
            .set_title("插入图片")
            .add_filter("图片", &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"])
            .pick_file()
        else {
            return;
        };
        let doc_path = self.doc().path.clone();
        let alt = src
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "图片".into());
        let target = if let Some(dir) = doc_path.as_deref().and_then(|p| p.parent()) {
            let assets = dir.join("assets");
            if let Err(e) = fs::create_dir_all(&assets) {
                log::error!("创建 assets 目录失败：{}：{e}", assets.display());
                self.toast(format!("创建 assets 目录失败：{e}"));
                return;
            }
            let name = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image.png".into());
            let mut candidate = assets.join(&name);
            if candidate.exists() {
                let stem = Path::new(&name)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "图".into());
                let ext = Path::new(&name)
                    .extension()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let mut k = 1usize;
                loop {
                    let fname = if ext.is_empty() {
                        format!("{stem}-{k}")
                    } else {
                        format!("{stem}-{k}.{ext}")
                    };
                    candidate = assets.join(fname);
                    if !candidate.exists() {
                        break;
                    }
                    k += 1;
                }
            }
            if let Err(e) = fs::copy(&src, &candidate) {
                log::error!(
                    "复制图片失败：{} → {}：{e}",
                    src.display(),
                    candidate.display()
                );
                self.toast(format!("复制图片失败：{e}"));
                return;
            }
            log::info!("插入图片：{} → {}", src.display(), candidate.display());
            candidate
                .strip_prefix(dir)
                .unwrap_or(&candidate)
                .to_string_lossy()
                .replace('\\', "/")
        } else {
            log::info!("插入图片（文档未保存，绝对路径）：{}", src.display());
            self.toast("文档尚未保存，插入的是绝对路径");
            src.to_string_lossy().replace('\\', "/")
        };
        let doc = self.doc_mut();
        if doc.source_active {
            let range = doc.selection();
            let snippet = format!("![{alt}]({target})");
            let pos = doc.source_edit(range, &snippet);
            doc.anchor = pos;
            doc.focus = pos;
            doc.clamp();
        } else {
            doc.send(Message::InsertImage {
                src: target,
                alt: Some(alt),
            });
            doc.clamp();
        }
        self.scroll_to_caret = true;
    }
}
