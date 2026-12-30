use super::*;
use app::workspace;

impl State {
    pub(crate) fn workspace_path(&self) -> Option<PathBuf> {
        self.ws_root.as_ref().map(|r| PathBuf::from(&r.path))
    }
    pub(crate) fn open_workspace_dir(&mut self, dir: PathBuf) -> Result<(), String> {
        let listing = workspace::read_dir(&dir)?;
        let ws_path = listing.path.clone();
        self.ws_root = Some(workspace::Node {
            name: listing.name,
            path: listing.path,
            dir: true,
            expanded: true,
            children: Some(workspace::from_entries(listing.entries)),
        });
        self.ws_truncated = listing.truncated;
        self.ws_scroll = 0;
        self.ws_inline = None;
        self.ws_search.clear();
        self.ws_search_hits.clear();
        self.ws_search_truncated = false;
        self.ws_search_pending = None;
        log::info!("打开工作区：{ws_path}");
        Ok(())
    }
    /// 重新读取根目录与所有已展开的子目录，保留展开状态。
    pub(crate) fn refresh_workspace(&mut self) {
        let Some(root_path) = self.ws_root.as_ref().map(|r| r.path.clone()) else {
            return;
        };
        let mut expanded = Vec::new();
        if let Some(root) = &self.ws_root {
            if let Some(children) = &root.children {
                workspace::collect_expanded(children, &mut expanded);
            }
        }
        let Ok(listing) = workspace::read_dir(Path::new(&root_path)) else {
            return;
        };
        let mut root = workspace::Node {
            name: listing.name,
            path: listing.path,
            dir: true,
            expanded: true,
            children: Some(workspace::from_entries(listing.entries)),
        };
        let mut truncated = listing.truncated;
        expanded.sort_by_key(|p| p.matches(['\\', '/']).count());
        for dir in expanded {
            let Ok(sub) = workspace::read_dir(Path::new(&dir)) else {
                continue;
            };
            if let Some(children) = root.children.as_mut() {
                if workspace::attach_children(children, &dir, sub.entries) {
                    if let Some(node) = workspace::find_node(children, &dir) {
                        node.expanded = true;
                    }
                }
            }
            truncated |= sub.truncated;
        }
        self.ws_root = Some(root);
        self.ws_truncated = truncated;
        let len = self.ws_row_count();
        let visible = self.ws_visible_rows().max(1);
        self.ws_scroll = self.ws_scroll.min(len.saturating_sub(visible));
        if !self.ws_search.trim().is_empty() {
            self.ws_search_pending = Some(Instant::now() - Duration::from_secs(1));
        }
    }
    pub(crate) fn ws_rows(&self) -> Vec<workspace::Row> {
        let mut out = Vec::new();
        if let Some(root) = &self.ws_root {
            if let Some(children) = &root.children {
                workspace::flatten(children, 0, &mut out);
            }
        }
        out
    }
    pub(crate) fn ws_row_count(&self) -> usize {
        if !self.ws_search.trim().is_empty() {
            self.ws_search_hits.len() + usize::from(self.ws_search_truncated)
        } else {
            self.ws_rows().len()
        }
    }
    pub(crate) fn ws_visible_rows(&self) -> usize {
        let g = self.geom();
        let uses_ws = self.ws_root.is_some();
        if !uses_ws {
            return 1;
        }
        let (_, rows_rect) = self.ws_layout(&g);
        ((rows_rect.h / 26.0).floor() as usize).max(1)
    }
    pub(crate) fn ws_layout(&self, g: &Geom) -> (f32, Rect) {
        let side_h = g.body_bottom - g.body_top;
        let files_h = (g.h * 0.44).clamp(150.0, 360.0).min(side_h * 0.6);
        let rows_rect = Rect::new(
            0.0,
            g.body_top + 62.0,
            g.sidebar_w,
            (files_h - 64.0).max(20.0),
        );
        (files_h, rows_rect)
    }
    pub(crate) fn run_ws_search(&mut self) {
        let Some(root) = self.ws_root.as_ref().map(|r| r.path.clone()) else {
            self.ws_search_hits.clear();
            self.ws_search_truncated = false;
            return;
        };
        let query = self.ws_search.trim().to_string();
        if query.is_empty() {
            self.ws_search_hits.clear();
            self.ws_search_truncated = false;
            return;
        }
        match workspace::search(Path::new(&root), &query, self.ws_search_case) {
            Ok(res) => {
                self.ws_search_hits = res.hits;
                self.ws_search_truncated = res.truncated;
            }
            Err(e) => {
                self.ws_search_hits.clear();
                self.ws_search_truncated = false;
                self.toast(format!("搜索失败：{e}"));
            }
        }
        self.ws_scroll = 0;
    }
    pub(crate) fn toggle_ws_node(&mut self, path: &str) {
        let expanded = self
            .ws_root
            .as_mut()
            .and_then(|root| root.children.as_mut())
            .and_then(|children| workspace::find_node(children, path))
            .map(|node| node.expanded)
            .unwrap_or(false);
        if expanded {
            if let Some(root) = self.ws_root.as_mut() {
                if let Some(children) = root.children.as_mut() {
                    if let Some(node) = workspace::find_node(children, path) {
                        node.expanded = false;
                    }
                }
            }
            return;
        }
        match workspace::read_dir(Path::new(path)) {
            Ok(listing) => {
                if listing.truncated {
                    self.ws_truncated = true;
                }
                if let Some(root) = self.ws_root.as_mut() {
                    if let Some(children) = root.children.as_mut() {
                        if let Some(node) = workspace::find_node(children, path) {
                            node.children = Some(workspace::from_entries(listing.entries));
                            node.expanded = true;
                        }
                    }
                }
            }
            Err(e) => self.toast(format!("读不到目录：{e}")),
        }
    }
    pub(crate) fn start_ws_inline(
        &mut self,
        kind: WsInlineKind,
        dir: String,
        target: Option<String>,
        _is_dir: bool,
        value: String,
    ) {
        self.ws_inline = Some(WsInline {
            kind,
            dir,
            target,
            value,
        });
    }
    pub(crate) fn commit_ws_inline(&mut self) {
        let Some(inline) = self.ws_inline.clone() else {
            return;
        };
        let Some(root_path) = self.ws_root.as_ref().map(|r| r.path.clone()) else {
            self.ws_inline = None;
            return;
        };
        let value = inline.value.trim().to_string();
        if value.is_empty() {
            self.ws_inline = None;
            return;
        }
        match inline.kind {
            WsInlineKind::NewFile => {
                if !workspace::within_root(Path::new(&root_path), Path::new(&inline.dir)) {
                    self.toast("只能在当前工作区内新建文件");
                    return;
                }
                match workspace::create_file(Path::new(&inline.dir), &value) {
                    Ok(entry) => {
                        log::info!("工作区新建文件：{}", entry.path);
                        self.ws_inline = None;
                        self.refresh_workspace();
                        self.open_path(PathBuf::from(&entry.path));
                        self.toast(format!("已新建：{}", entry.name));
                    }
                    Err(e) => {
                        log::warn!("工作区新建文件失败：{e}");
                        self.toast(e);
                    }
                }
            }
            WsInlineKind::NewFolder => {
                if !workspace::within_root(Path::new(&root_path), Path::new(&inline.dir)) {
                    self.toast("只能在当前工作区内新建文件夹");
                    return;
                }
                match workspace::create_folder(Path::new(&inline.dir), &value) {
                    Ok(entry) => {
                        log::info!("工作区新建文件夹：{}", entry.path);
                        self.ws_inline = None;
                        self.refresh_workspace();
                        self.toast(format!("已新建：{}", entry.name));
                    }
                    Err(e) => {
                        log::warn!("工作区新建文件夹失败：{e}");
                        self.toast(e);
                    }
                }
            }
            WsInlineKind::Rename => {
                let Some(old) = inline.target.clone() else {
                    self.ws_inline = None;
                    return;
                };
                if !workspace::inside_root(Path::new(&root_path), Path::new(&old)) {
                    self.toast("只能重命名当前工作区里的项目");
                    return;
                }
                match workspace::rename_entry(Path::new(&old), &value) {
                    Ok(entry) => {
                        log::info!("工作区重命名：{} → {}", old, entry.path);
                        self.rebind_after_rename(Path::new(&old), Path::new(&entry.path));
                        self.ws_inline = None;
                        self.refresh_workspace();
                        self.toast(format!("已重命名：{}", entry.name));
                    }
                    Err(e) => {
                        log::warn!("工作区重命名失败：{e}");
                        self.toast(e);
                    }
                }
            }
        }
    }
    pub(crate) fn rebind_after_rename(&mut self, old: &Path, new: &Path) {
        for doc in &mut self.docs {
            let Some(current) = doc.path.clone() else {
                continue;
            };
            if let Some(target) = workspace::rebased(old, new, &current) {
                let id = doc.id;
                doc.path = Some(target.clone());
                doc.app.path = Some(target.clone());
                doc.fingerprint = support::fingerprint(&target);
                persist::remove_backup(Some(&current), id);
            }
        }
        let mut recent = std::mem::take(&mut self.recent);
        for p in &mut recent {
            if let Some(target) = workspace::rebased(old, new, p) {
                *p = target;
            }
        }
        self.recent = recent;
    }
    pub(crate) fn request_delete_ws(&mut self, path: String, name: String, dir: bool) {
        let target = Path::new(&path);
        for doc in &self.docs {
            if doc.dirty() {
                if let Some(current) = doc.path.as_deref() {
                    if workspace::rebased(target, target, current).is_some() {
                        self.toast(format!(
                            "「{}」还有未保存的修改，请先保存或关闭对应标签再删除",
                            doc.name()
                        ));
                        return;
                    }
                }
            }
        }
        self.confirm = Some(ConfirmState::delete_workspace(path, name, dir));
    }
}
