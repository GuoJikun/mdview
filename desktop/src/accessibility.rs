//! AccessKit 无障碍树：把自绘场景投影成可被屏幕阅读器遍历的语义节点。
//!
//! 节点 ID 采用固定编号，动作请求再按当前 `State` 反查，因此不需要长期保存
//! 一份节点表；每次重绘后只在辅助技术处于激活状态时由适配器索取最新树。

use accesskit::{
    Action, ActionRequest, Live, Node, NodeId, Role, Toggled, TreeId, TreeInfo, TreeUpdate,
};
use winit::keyboard::NamedKey;

use crate::geometry::{Rect, geom};
use crate::menu::{MENU_ORDER, menu_items, menu_label, submenu_items};
use crate::model::*;
use crate::state::State;
use crate::ui::UiHits;

pub(crate) const ROOT: u64 = 1;
const DOCUMENT: u64 = 10;
const TITLE_BAR: u64 = 20;
const MENU_BAR: u64 = 21;
const WIN_MIN: u64 = 22;
const WIN_MAX: u64 = 23;
const WIN_CLOSE: u64 = 24;
const TABS: u64 = 25;
const SIDEBAR: u64 = 26;
const OUTLINE_LIST: u64 = 27;
const STATUS: u64 = 28;
const TOAST: u64 = 29;
const FINDBAR: u64 = 30;
const FIND_FIELD: u64 = 31;
const FIND_REPLACE: u64 = 32;
const MENU_POPUP: u64 = 33;
const SUBMENU: u64 = 34;
const DIALOG: u64 = 35;
const CONFIRM: u64 = 36;
const CONFIRM_MESSAGE: u64 = 37;

const MENU_BTN_BASE: u64 = 40;
const TAB_BASE: u64 = 10_000;
const OUTLINE_BASE: u64 = 20_000;
const MENU_ROW_BASE: u64 = 30_000;
const SUB_ROW_BASE: u64 = 31_000;
const DIALOG_CTL_BASE: u64 = 40_000;
const CONFIRM_BTN_BASE: u64 = 50_000;

fn id(value: u64) -> NodeId {
    NodeId(value)
}

fn bounds_of(r: Rect) -> accesskit::Rect {
    accesskit::Rect {
        x0: r.x as f64,
        y0: r.y as f64,
        x1: (r.x + r.w) as f64,
        y1: (r.y + r.h) as f64,
    }
}

fn button(label: &str) -> Node {
    let mut node = Node::new(Role::Button);
    node.set_label(label);
    node.add_action(Action::Click);
    node
}

pub(crate) fn dialog_focus_ids(kind: DialogKind) -> &'static [&'static str] {
    match kind {
        DialogKind::Settings => &[
            "font",
            "size-dec",
            "size-inc",
            "width-dec",
            "width-inc",
            "autosave",
            "tab-dec",
            "tab-inc",
            "startup-view",
            "reset",
            "ok",
        ],
        DialogKind::Shortcuts | DialogKind::About => &["ok"],
    }
}

pub(crate) fn dialog_control_label(kind: DialogKind, name: &str) -> String {
    if kind == DialogKind::About || kind == DialogKind::Shortcuts {
        return "关闭".into();
    }
    match name {
        "font" => "正文字体".into(),
        "size-dec" => "减小字号".into(),
        "size-inc" => "增大字号".into(),
        "width-dec" => "收窄正文宽度".into(),
        "width-inc" => "加宽正文宽度".into(),
        "autosave" => "自动保存".into(),
        "tab-dec" => "减小 Tab 宽度".into(),
        "tab-inc" => "增大 Tab 宽度".into(),
        "startup-view" => "启动视图".into(),
        "reset" => "恢复默认".into(),
        "ok" => "完成".into(),
        _ => name.into(),
    }
}

pub(crate) fn confirm_button_ids(confirm: &ConfirmState) -> Vec<&'static str> {
    let (_, secondary, cancel) = confirm.buttons();
    let mut ids = vec!["confirm-primary"];
    if secondary.is_some() {
        ids.push("confirm-secondary");
    }
    if cancel {
        ids.push("confirm-cancel");
    }
    ids
}

pub(crate) fn confirm_button_label(confirm: &ConfirmState, name: &str) -> &'static str {
    let (primary, secondary, _) = confirm.buttons();
    match name {
        "confirm-primary" => primary,
        "confirm-secondary" => secondary.unwrap_or(""),
        "confirm-cancel" => "取消",
        _ => "",
    }
}

pub(crate) fn current_dialog_focus(s: &State) -> Option<&'static str> {
    let kind = s.dialog?;
    let ids = dialog_focus_ids(kind);
    let index = s.dialog_focus.min(ids.len().saturating_sub(1));
    ids.get(index).copied()
}

pub(crate) fn current_confirm_focus(s: &State) -> Option<&'static str> {
    let confirm = s.confirm.as_ref()?;
    let ids = confirm_button_ids(confirm);
    let index = s.confirm_focus.min(ids.len().saturating_sub(1));
    ids.get(index).copied()
}

pub(crate) fn cycle_focus(len: usize, current: usize, backwards: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if backwards {
        (current + len - 1) % len
    } else {
        (current + 1) % len
    }
}

pub(crate) enum AccessAction {
    Minimize,
    Maximize,
    CloseWindow,
    MenuButton(usize),
    MenuRow(usize),
    SubRow(usize),
    Dialog(String),
    Confirm(String),
    Tab(usize),
    Outline(usize),
}

pub(crate) fn action_for_request(s: &State, request: &ActionRequest) -> Option<AccessAction> {
    if !matches!(request.action, Action::Click | Action::Focus) {
        return None;
    }
    let n = request.target_node.0;
    match n {
        WIN_MIN => Some(AccessAction::Minimize),
        WIN_MAX => Some(AccessAction::Maximize),
        WIN_CLOSE => Some(AccessAction::CloseWindow),
        MENU_BTN_BASE..=49 => Some(AccessAction::MenuButton((n - MENU_BTN_BASE) as usize)),
        MENU_ROW_BASE..=30_099 => {
            let menu = s.menu_open?;
            let idx = (n - MENU_ROW_BASE) as usize;
            menu_items(s, menu).get(idx)?;
            Some(AccessAction::MenuRow(idx))
        }
        SUB_ROW_BASE..=31_099 => {
            let menu = s.menu_open?;
            let idx = (n - SUB_ROW_BASE) as usize;
            let items = menu_items(s, menu);
            let item = items.get(s.sub_open?)?;
            let kind = item.sub?;
            submenu_items(s, kind).get(idx)?;
            Some(AccessAction::SubRow(idx))
        }
        DIALOG_CTL_BASE..=40_099 => {
            let kind = s.dialog?;
            let idx = (n - DIALOG_CTL_BASE) as usize;
            let name = *dialog_focus_ids(kind).get(idx)?;
            Some(AccessAction::Dialog(name.to_owned()))
        }
        CONFIRM_BTN_BASE..=50_099 => {
            let confirm = s.confirm.as_ref()?;
            let idx = (n - CONFIRM_BTN_BASE) as usize;
            let name = *confirm_button_ids(confirm).get(idx)?;
            Some(AccessAction::Confirm(name.to_owned()))
        }
        TAB_BASE..=19_999 => {
            let idx = (n - TAB_BASE) as usize;
            (idx < s.docs.len()).then_some(AccessAction::Tab(idx))
        }
        OUTLINE_BASE..=29_999 => {
            let idx = (n - OUTLINE_BASE) as usize;
            let n_outline = s.layout.as_ref().map(|l| l.outline.len()).unwrap_or(0);
            (idx < n_outline).then_some(AccessAction::Outline(idx))
        }
        _ => None,
    }
}

pub(crate) fn build_tree_update(s: &State, hits: &UiHits) -> TreeUpdate {
    let g = geom(s, s.window_size.0, s.window_size.1);
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut push = |node_id: u64, node: Node| nodes.push((id(node_id), node));

    let mut root = Node::new(Role::Window);
    root.set_label(s.window_title());
    let mut root_children: Vec<NodeId> = Vec::new();
    let mut focus = id(DOCUMENT);

    // 模态弹窗 / 确认框打开时，辅助技术只暴露对话框内容，形成焦点陷阱。
    if let Some(confirm) = &s.confirm {
        let mut card = Node::new(Role::AlertDialog);
        card.set_label(&confirm.title);
        card.set_description(&confirm.message);
        card.set_modal();
        let mut msg = Node::new(Role::Label);
        msg.set_value(confirm.message.clone());
        push(CONFIRM_MESSAGE, msg);
        let mut children = vec![id(CONFIRM_MESSAGE)];
        let ids = confirm_button_ids(confirm);
        let active = current_confirm_focus(s);
        for (index, name) in ids.iter().enumerate() {
            let mut node = button(confirm_button_label(confirm, name));
            if active == Some(*name) {
                focus = id(CONFIRM_BTN_BASE + index as u64);
            }
            let rect = hits
                .confirm_buttons
                .iter()
                .find(|(b, _)| b == name)
                .map(|(_, r)| *r)
                .unwrap_or_default();
            if rect.w != 0.0 {
                node.set_bounds(bounds_of(rect));
            }
            push(CONFIRM_BTN_BASE + index as u64, node);
            children.push(id(CONFIRM_BTN_BASE + index as u64));
        }
        card.set_children(children);
        if hits.dialog.card.w != 0.0 {
            // 确认框卡片区域由绘制层记录在对话框卡片矩形里。
            card.set_bounds(bounds_of(hits.dialog.card));
        }
        push(CONFIRM, card);
        root_children.push(id(CONFIRM));
    } else if let Some(kind) = s.dialog {
        let title = match kind {
            DialogKind::Settings => "偏好设置",
            DialogKind::Shortcuts => "键盘快捷键",
            DialogKind::About => "关于 mdview",
        };
        let mut dialog = Node::new(Role::Dialog);
        dialog.set_label(title);
        dialog.set_modal();
        if hits.dialog.card.w != 0.0 {
            dialog.set_bounds(bounds_of(hits.dialog.card));
        }
        let ids = dialog_focus_ids(kind);
        let active = current_dialog_focus(s);
        let mut children = Vec::new();
        for (index, name) in ids.iter().enumerate() {
            let label = dialog_control_label(kind, name);
            let binding = match *name {
                "font" => Some(SelectBinding::Font),
                "startup-view" => Some(SelectBinding::StartupView),
                _ => None,
            };
            let mut node = if *name == "autosave" {
                let mut cb = Node::new(Role::CheckBox);
                cb.set_label(label);
                cb.set_toggled(Toggled::from(s.prefs.autosave));
                cb
            } else if let Some(binding) = binding {
                let mut combo = Node::new(Role::ComboBox);
                combo.set_label(label);
                combo.set_value(binding.selected_label(&s.prefs));
                combo.set_expanded(
                    s.open_select
                        .as_ref()
                        .is_some_and(|open| open.binding == binding),
                );
                combo
            } else {
                let mut b = Node::new(Role::Button);
                b.set_label(label);
                b
            };
            node.add_action(Action::Click);
            if active == Some(*name) {
                focus = id(DIALOG_CTL_BASE + index as u64);
            }
            let rect = if *name == "ok" {
                hits.dialog.ok
            } else if *name == "reset" {
                hits.dialog.reset
            } else {
                hits.dialog_buttons
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, r)| *r)
                    .unwrap_or_default()
            };
            if rect.w != 0.0 {
                node.set_bounds(bounds_of(rect));
            }
            push(DIALOG_CTL_BASE + index as u64, node);
            children.push(id(DIALOG_CTL_BASE + index as u64));
        }
        dialog.set_children(children);
        push(DIALOG, dialog);
        root_children.push(id(DIALOG));
    } else {
        // 标题栏与菜单
        let mut titlebar = Node::new(Role::GenericContainer);
        titlebar.set_label("标题栏");
        let mut titlebar_children = Vec::new();
        let mut menu_bar = Node::new(Role::MenuBar);
        menu_bar.set_label("主菜单");
        let mut menu_children = Vec::new();
        for (idx, menu) in MENU_ORDER.iter().enumerate() {
            let mut b = Node::new(Role::MenuItem);
            b.set_label(menu_label(*menu));
            b.add_action(Action::Click);
            if s.menu_open == Some(*menu) {
                b.set_expanded(true);
            }
            if let Some((_, r)) = hits.menu_buttons.iter().find(|(m, _)| m == menu) {
                b.set_bounds(bounds_of(*r));
            }
            push(MENU_BTN_BASE + idx as u64, b);
            menu_children.push(id(MENU_BTN_BASE + idx as u64));
        }
        menu_bar.set_children(menu_children);
        menu_bar.set_bounds(bounds_of(Rect::new(0.0, 0.0, g.w, TITLE_H)));
        push(MENU_BAR, menu_bar);
        titlebar_children.push(id(MENU_BAR));
        let mut min = button("最小化");
        min.set_bounds(bounds_of(hits.tb_min));
        let mut max = button(if s.window_maximized {
            "还原"
        } else {
            "最大化"
        });
        max.set_bounds(bounds_of(hits.tb_max));
        let mut close = button("关闭");
        close.set_bounds(bounds_of(hits.tb_close));
        push(WIN_MIN, min);
        push(WIN_MAX, max);
        push(WIN_CLOSE, close);
        titlebar_children.extend([id(WIN_MIN), id(WIN_MAX), id(WIN_CLOSE)]);
        titlebar.set_children(titlebar_children);
        titlebar.set_bounds(bounds_of(Rect::new(0.0, 0.0, g.w, TITLE_H)));
        push(TITLE_BAR, titlebar);
        root_children.push(id(TITLE_BAR));

        // 标签栏
        if g.show_tabs {
            let mut tabs = Node::new(Role::TabList);
            tabs.set_label("标签页");
            let mut tab_children = Vec::new();
            for (idx, doc) in s.docs.iter().enumerate() {
                let mut tab = Node::new(Role::Tab);
                tab.set_label(doc.name());
                if idx == s.active {
                    tab.set_selected(true);
                }
                tab.add_action(Action::Click);
                if let Some((_, r, _)) = hits.tabs.iter().find(|(i, _, _)| *i == idx) {
                    tab.set_bounds(bounds_of(*r));
                }
                push(TAB_BASE + idx as u64, tab);
                tab_children.push(id(TAB_BASE + idx as u64));
            }
            tabs.set_children(tab_children);
            if let Some((_, r, _)) = hits.tabs.first() {
                tabs.set_bounds(bounds_of(Rect::new(0.0, r.y, g.w, g.tabs_h)));
            }
            push(TABS, tabs);
            root_children.push(id(TABS));
        }

        // 侧栏与大纲
        if g.show_sidebar {
            let mut sidebar = Node::new(Role::GenericContainer);
            sidebar.set_label("侧栏");
            let mut outline = Node::new(Role::List);
            outline.set_label("大纲");
            let mut outline_children = Vec::new();
            if let Some(layout) = &s.layout {
                for (idx, h) in layout.outline.iter().enumerate() {
                    let mut item = Node::new(Role::Link);
                    item.set_label(&h.title);
                    item.add_action(Action::Click);
                    if idx == s.outline_active {
                        item.set_selected(true);
                    }
                    if let Some((_, r, _)) = hits.outline.iter().find(|(i, _, _)| *i == idx) {
                        item.set_bounds(bounds_of(*r));
                    }
                    push(OUTLINE_BASE + idx as u64, item);
                    outline_children.push(id(OUTLINE_BASE + idx as u64));
                }
            }
            outline.set_children(outline_children);
            outline.set_bounds(bounds_of(Rect::new(
                0.0,
                g.body_top,
                g.sidebar_w,
                g.body_bottom - g.body_top,
            )));
            push(OUTLINE_LIST, outline);
            sidebar.set_children(vec![id(OUTLINE_LIST)]);
            sidebar.set_bounds(bounds_of(Rect::new(
                0.0,
                g.body_top,
                g.sidebar_w,
                g.body_bottom - g.body_top,
            )));
            push(SIDEBAR, sidebar);
            root_children.push(id(SIDEBAR));
        }

        // 文档正文
        let mut doc_node = Node::new(if s.mode == Mode::Reading {
            Role::Document
        } else {
            Role::MultilineTextInput
        });
        doc_node.set_label("Markdown 正文");
        doc_node.set_value(s.doc().text.clone());
        doc_node.set_bounds(bounds_of(Rect::new(
            g.sidebar_w,
            g.body_top,
            (g.w - g.sidebar_w).max(0.0),
            (g.body_bottom - g.body_top).max(0.0),
        )));
        push(DOCUMENT, doc_node);
        root_children.push(id(DOCUMENT));

        // 状态栏
        let (block_idx, block_total) = {
            let doc = s.doc();
            let total = doc.app.parsed.blocks.len();
            let stop = doc
                .app
                .layout
                .stop_at_byte(doc.focus, markdown::Gravity::Upstream)
                .unwrap_or(0);
            let block = doc
                .app
                .layout
                .locate(stop)
                .map(|(id, _)| id.0 + 1)
                .unwrap_or(1)
                .min(total.max(1));
            (block, total)
        };
        let mut status = Node::new(Role::Status);
        status.set_label(format!(
            "块 {block_idx}/{block_total}，字数 {}，修订 {}",
            s.doc().app.word_count(),
            s.doc().revision
        ));
        status.set_bounds(bounds_of(Rect::new(
            0.0,
            g.body_bottom,
            g.w,
            (g.h - g.body_bottom).max(0.0),
        )));
        push(STATUS, status);
        root_children.push(id(STATUS));

        // Toast 播报区
        if !s.toast.is_empty() {
            let mut toast = Node::new(Role::Alert);
            toast.set_label(&s.toast);
            toast.set_live(Live::Polite);
            toast.set_live_atomic();
            let tw = s.toast.chars().count() as f32 * 13.0 + 28.0;
            let w = tw.clamp(80.0, (g.w - 32.0).max(80.0));
            let x = (g.w - w) * 0.5;
            let y = (g.h - 64.0 - 30.0).max(TITLE_H);
            toast.set_bounds(bounds_of(Rect::new(x, y, w, 30.0)));
            push(TOAST, toast);
            root_children.push(id(TOAST));
        }

        // 查找栏
        if s.find_open {
            let mut findbar = Node::new(Role::Group);
            findbar.set_label("查找替换");
            let mut children = Vec::new();
            let mut field = Node::new(Role::TextInput);
            field.set_label("查找");
            field.set_value(s.find.text.clone());
            field.set_bounds(bounds_of(hits.find.field));
            push(FIND_FIELD, field);
            children.push(id(FIND_FIELD));
            if s.replace_open {
                let mut replace = Node::new(Role::TextInput);
                replace.set_label("替换");
                replace.set_value(s.replace.text.clone());
                replace.set_bounds(bounds_of(hits.find.replace_field));
                push(FIND_REPLACE, replace);
                children.push(id(FIND_REPLACE));
            }
            findbar.set_children(children);
            if hits.find.bar.w != 0.0 {
                findbar.set_bounds(bounds_of(hits.find.bar));
            }
            push(FINDBAR, findbar);
            root_children.push(id(FINDBAR));
        }

        // 菜单弹层与子菜单
        if let Some(menu) = s.menu_open {
            let items = menu_items(s, menu);
            let mut popup = Node::new(Role::Menu);
            popup.set_label(menu_label(menu));
            popup.set_bounds(bounds_of(hits.menu_popup));
            let mut children = Vec::new();
            for (idx, item) in items.iter().enumerate() {
                if item.sep {
                    continue;
                }
                let mut row = Node::new(if item.checked {
                    Role::MenuItemRadio
                } else {
                    Role::MenuItem
                });
                row.set_label(item.label);
                if item.checked {
                    row.set_toggled(Toggled::True);
                }
                if item.sub.is_some() {
                    row.set_expanded(true);
                }
                row.add_action(Action::Click);
                if let Some(hit) = hits.menu_rows.iter().find(|r| r.idx == idx) {
                    row.set_bounds(bounds_of(hit.rect));
                }
                push(MENU_ROW_BASE + idx as u64, row);
                children.push(id(MENU_ROW_BASE + idx as u64));
                if s.menu_focus == Some(idx) {
                    focus = id(MENU_ROW_BASE + idx as u64);
                }
            }
            popup.set_children(children);
            push(MENU_POPUP, popup);
            root_children.push(id(MENU_POPUP));

            if let Some(idx) = s.sub_open {
                if let Some(item) = items.get(idx) {
                    if let Some(kind) = item.sub {
                        let sub_items = submenu_items(s, kind);
                        let mut submenu = Node::new(Role::Menu);
                        submenu.set_label(item.label);
                        submenu.set_bounds(bounds_of(hits.submenu));
                        let mut sub_children = Vec::new();
                        for (sidx, sub_item) in sub_items.iter().enumerate() {
                            let mut row = Node::new(if sub_item.checked {
                                Role::MenuItemRadio
                            } else {
                                Role::MenuItem
                            });
                            row.set_label(&sub_item.label);
                            if sub_item.checked {
                                row.set_toggled(Toggled::True);
                            }
                            if !sub_item.action.is_empty() {
                                row.add_action(Action::Click);
                            }
                            if let Some(hit) = hits.submenu_rows.iter().find(|r| r.idx == sidx) {
                                row.set_bounds(bounds_of(hit.rect));
                            }
                            push(SUB_ROW_BASE + sidx as u64, row);
                            sub_children.push(id(SUB_ROW_BASE + sidx as u64));
                            if s.sub_focus == Some(sidx) {
                                focus = id(SUB_ROW_BASE + sidx as u64);
                            }
                        }
                        submenu.set_children(sub_children);
                        push(SUBMENU, submenu);
                        root_children.push(id(SUBMENU));
                    }
                }
            }
        }
    }

    root.set_children(root_children);
    push(ROOT, root);
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(id(ROOT))),
        tree_id: TreeId::ROOT,
        focus,
    }
}

/// 把 `NamedKey` 转成可读文本，便于测试和播报。
#[allow(dead_code)]
pub(crate) fn named_key_label(key: NamedKey) -> &'static str {
    match key {
        NamedKey::Enter => "Enter",
        NamedKey::Space => "Space",
        NamedKey::Escape => "Escape",
        NamedKey::Tab => "Tab",
        NamedKey::ArrowUp => "ArrowUp",
        NamedKey::ArrowDown => "ArrowDown",
        NamedKey::ArrowLeft => "ArrowLeft",
        NamedKey::ArrowRight => "ArrowRight",
        NamedKey::F10 => "F10",
        NamedKey::F1 => "F1",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_focus_cycles_within_controls() {
        assert_eq!(dialog_focus_ids(DialogKind::Shortcuts).len(), 1);
        assert_eq!(dialog_focus_ids(DialogKind::Settings).len(), 11);
        assert_eq!(cycle_focus(11, 10, false), 0);
        assert_eq!(cycle_focus(11, 0, true), 10);
    }

    #[test]
    fn confirm_button_ids_match_available_buttons() {
        let close = ConfirmState::close_window(2);
        assert_eq!(
            confirm_button_ids(&close),
            vec!["confirm-primary", "confirm-secondary", "confirm-cancel"]
        );
        let recover = ConfirmState::recover(1);
        assert_eq!(
            confirm_button_ids(&recover),
            vec!["confirm-primary", "confirm-secondary"]
        );
    }

    #[test]
    fn tree_exposes_document_and_dialog_modal_focus() {
        let mut state = State::new();
        let hits = UiHits::default();
        let update = build_tree_update(&state, &hits);
        let root = update.nodes.iter().find(|(id, _)| id.0 == ROOT).unwrap();
        assert_eq!(root.1.role(), Role::Window);
        let doc = update
            .nodes
            .iter()
            .find(|(id, _)| id.0 == DOCUMENT)
            .unwrap();
        assert_eq!(doc.1.role(), Role::MultilineTextInput);
        assert_eq!(update.focus, id(DOCUMENT));

        state.dialog = Some(DialogKind::Settings);
        state.dialog_focus = 10; // 完成
        let update = build_tree_update(&state, &hits);
        assert_eq!(update.focus, id(DIALOG_CTL_BASE + 10));
        let dialog = update.nodes.iter().find(|(id, _)| id.0 == DIALOG).unwrap();
        assert_eq!(dialog.1.role(), Role::Dialog);
        let ok = update
            .nodes
            .iter()
            .find(|(id, _)| id.0 == DIALOG_CTL_BASE + 10)
            .unwrap();
        assert_eq!(ok.1.label(), Some("完成"));

        let request = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: id(DIALOG_CTL_BASE + 10),
            data: None,
        };
        match action_for_request(&state, &request) {
            Some(AccessAction::Dialog(name)) => assert_eq!(name, "ok"),
            _ => panic!("应以对话框动作返回"),
        }
    }
}
