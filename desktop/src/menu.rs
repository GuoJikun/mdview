use crate::model::*;
use crate::state::State;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuId {
    File,
    Edit,
    Insert,
    View,
    Go,
    Help,
}

pub(crate) const MENU_ORDER: [MenuId; 6] = [
    MenuId::File,
    MenuId::Edit,
    MenuId::Insert,
    MenuId::View,
    MenuId::Go,
    MenuId::Help,
];

pub(crate) fn menu_label(m: MenuId) -> &'static str {
    match m {
        MenuId::File => "文件",
        MenuId::Edit => "编辑",
        MenuId::Insert => "插入",
        MenuId::View => "视图",
        MenuId::Go => "转到",
        MenuId::Help => "帮助",
    }
}

pub(crate) fn menu_anchor_x(m: MenuId) -> f32 {
    let idx = MENU_ORDER.iter().position(|x| *x == m).unwrap_or(0) as f32;
    36.0 + idx * 42.0
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubKind {
    Recent,
    Theme,
}

#[derive(Clone, Copy)]
pub(crate) struct MenuItem {
    pub(crate) label: &'static str,
    pub(crate) acc: &'static str,
    pub(crate) action: &'static str,
    pub(crate) checked: bool,
    pub(crate) danger: bool,
    pub(crate) sub: Option<SubKind>,
    pub(crate) sep: bool,
}

pub(crate) fn mi(label: &'static str, acc: &'static str, action: &'static str) -> MenuItem {
    MenuItem {
        label,
        acc,
        action,
        checked: false,
        danger: false,
        sub: None,
        sep: false,
    }
}

pub(crate) const SEP: MenuItem = MenuItem {
    label: "",
    acc: "",
    action: "",
    checked: false,
    danger: false,
    sub: None,
    sep: true,
};

pub(crate) fn menu_items(s: &State, menu: MenuId) -> Vec<MenuItem> {
    match menu {
        MenuId::File => vec![
            mi("新建", "Ctrl+N", "new-file"),
            mi("新建标签页", "Ctrl+T", "new-tab"),
            mi("新建窗口", "Ctrl+Shift+N", "new-window"),
            mi("打开文件…", "Ctrl+O", "open-file"),
            mi("打开文件夹…", "Ctrl+Shift+O", "open-folder"),
            MenuItem {
                sub: Some(SubKind::Recent),
                ..mi("最近打开", "", "")
            },
            SEP,
            mi("重新加载", "Ctrl+R", "reload-file"),
            SEP,
            mi("保存", "Ctrl+S", "save"),
            mi("另存为…", "Ctrl+Shift+S", "save-as"),
            mi("导出 HTML…", "", "export-html"),
            SEP,
            mi("偏好设置…", "Ctrl+,", "settings"),
            SEP,
            mi("关闭标签页", "Ctrl+W", "close-tab"),
            MenuItem {
                danger: true,
                ..mi("关闭窗口", "Alt+F4", "close-window")
            },
        ],
        MenuId::Edit => vec![
            mi("撤销", "Ctrl+Z", "undo"),
            mi("重做", "Ctrl+Y", "redo"),
            SEP,
            mi("加粗", "Ctrl+B", "bold"),
            mi("斜体", "Ctrl+I", "italic"),
            mi("删除线", "Ctrl+Shift+X", "strike"),
            mi("行内代码", "Ctrl+E", "inline-code"),
            SEP,
            mi("剪切", "Ctrl+X", "cut"),
            mi("复制", "Ctrl+C", "copy"),
            mi("粘贴", "Ctrl+V", "paste"),
            SEP,
            mi("全选", "Ctrl+A", "select-all"),
            SEP,
            mi("查找…", "Ctrl+F", "find"),
            mi("替换…", "Ctrl+H", "replace"),
        ],
        MenuId::Insert => vec![
            mi("图片…", "Ctrl+Shift+I", "insert-image"),
            mi("链接…", "Ctrl+K", "insert-link"),
            mi("表格", "", "insert-table"),
            mi("分隔线", "", "insert-hr"),
            SEP,
            mi("代码块", "", "insert-code"),
            mi("引用", "", "insert-quote"),
            mi("任务列表", "", "insert-task"),
        ],
        MenuId::View => vec![
            MenuItem {
                sub: Some(SubKind::Theme),
                ..mi("主题", "", "")
            },
            SEP,
            MenuItem {
                checked: s.mode == Mode::Wysiwyg,
                ..mi("所见即所得", "Ctrl+1", "mode-wysiwyg")
            },
            MenuItem {
                checked: s.mode == Mode::Reading,
                ..mi("阅读视图", "Ctrl+2", "mode-reading")
            },
            MenuItem {
                checked: s.mode == Mode::Source,
                ..mi("源码视图", "Ctrl+3", "mode-source")
            },
        ],
        MenuId::Go => vec![
            mi("上一个标题", "", "outline-prev"),
            mi("下一个标题", "", "outline-next"),
            SEP,
            mi("文档开头", "Ctrl+Home", "doc-start"),
            mi("文档结尾", "Ctrl+End", "doc-end"),
            SEP,
            mi("上一个标签页", "Ctrl+Shift+Tab", "prev-tab"),
            mi("下一个标签页", "Ctrl+Tab", "next-tab"),
        ],
        MenuId::Help => vec![
            mi("键盘快捷键", "Ctrl+/", "shortcuts"),
            SEP,
            mi("打开日志目录", "", "open-logs-dir"),
            mi("打开备份目录", "", "open-backups-dir"),
            mi("打开配置目录", "", "open-config-dir"),
            SEP,
            mi("关于", "", "about"),
        ],
    }
}
