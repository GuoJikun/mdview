//! 可复用的布局组件：顺序排布器、标题栏 / 标签栏 / 模态框的几何划分。
//!
//! 绘制函数只消费这些几何结果，不再各自手算同一套坐标；需要完整弹性布局时使用
//! [`crate::flex::Flex`]（方向、换行、主轴/交叉轴对齐、grow/shrink/basis、gap、margin/padding）。

use crate::Rect;

// ---- 顺序排布 --------------------------------------------------------------

/// 水平排布器：从左到右依次放置等高的子元素。
#[derive(Clone, Copy)]
pub struct Row {
    x: f32,
    y: f32,
    h: f32,
    gap: f32,
}

impl Row {
    pub fn new(x: f32, y: f32, h: f32, gap: f32) -> Self {
        Self { x, y, h, gap }
    }

    pub fn place(&mut self, w: f32) -> Rect {
        let r = Rect::new(self.x, self.y, w, self.h);
        self.x += w + self.gap;
        r
    }
}

/// 垂直排布器：从上到下依次放置等宽的行。
#[derive(Clone, Copy)]
pub struct Column {
    x: f32,
    y: f32,
    w: f32,
    gap: f32,
}

impl Column {
    pub fn new(x: f32, y: f32, w: f32, gap: f32) -> Self {
        Self { x, y, w, gap }
    }

    pub fn place(&mut self, h: f32) -> Rect {
        let r = Rect::new(self.x, self.y, self.w, h);
        self.y += h + self.gap;
        r
    }

    pub fn skip(&mut self, dy: f32) {
        self.y += dy;
    }

    pub fn y(&self) -> f32 {
        self.y
    }
}

// ---- 标题栏 ----------------------------------------------------------------

pub struct Header {
    pub logo: Rect,
    pub menus: Vec<Rect>,
    pub title_clip: Rect,
    pub min: Rect,
    pub max: Rect,
    pub close: Rect,
}

impl Header {
    /// `menu_anchors` 是每个菜单按钮的左边界；菜单按钮固定 40×26、间距 2。
    pub fn new(width: f32, height: f32, menu_anchors: &[f32]) -> Self {
        let logo = Rect::new(10.0, (height - 16.0) * 0.5, 16.0, 16.0);
        let menu_y = ((height - 26.0) * 0.5).max(0.0);
        let menus = menu_anchors
            .iter()
            .map(|ax| Rect::new(*ax, menu_y, 40.0, 26.0))
            .collect::<Vec<_>>();
        let left_w = 36.0 + menu_anchors.len() as f32 * 42.0;
        let title_clip = Rect::new(left_w, 0.0, (width - left_w - 138.0).max(40.0), height);
        let mut controls = Row::new(width - 138.0, 0.0, height, 0.0);
        let min = controls.place(46.0);
        let max = controls.place(46.0);
        let close = controls.place(46.0);
        Self {
            logo,
            menus,
            title_clip,
            min,
            max,
            close,
        }
    }
}

// ---- 标签栏 ----------------------------------------------------------------

pub struct NavItem {
    pub index: usize,
    pub rect: Rect,
    pub name_clip: Rect,
    pub dirty: Option<Rect>,
    pub close: Rect,
}

pub struct Nav {
    pub bar: Rect,
    pub slots: Vec<NavItem>,
    pub new_tab: Rect,
}

impl Nav {
    pub fn new(bar: Rect, name_widths: &[f32], dirty: &[bool]) -> Self {
        let mut tx = bar.x + 6.0;
        let mut slots = Vec::with_capacity(name_widths.len());
        for (index, raw_tw) in name_widths.iter().enumerate() {
            let tw = raw_tw.min(150.0);
            let is_dirty = dirty.get(index).copied().unwrap_or(false);
            let w = (12.0 + tw + 6.0 + if is_dirty { 6.0 } else { 0.0 } + 8.0 + 18.0 + 4.0)
                .max(80.0)
                .min(200.0);
            let rect = Rect::new(tx, bar.y, w, bar.h);
            let name_clip = Rect::new(tx, bar.y, (w - 40.0).max(10.0), bar.h);
            let dirty_rect =
                is_dirty.then(|| Rect::new(tx + 12.0 + tw + 6.0, bar.y + 14.0, 6.0, 6.0));
            let close = Rect::new(tx + w - 24.0, bar.y + 8.0, 18.0, 18.0);
            slots.push(NavItem {
                index,
                rect,
                name_clip,
                dirty: dirty_rect,
                close,
            });
            tx += w;
        }
        let new_tab = Rect::new(tx + 4.0, bar.y + 4.0, 26.0, 26.0);
        Self {
            bar,
            slots,
            new_tab,
        }
    }
}

// ---- 模态框 ----------------------------------------------------------------

pub struct Dialog {
    pub scrim: Rect,
    pub card: Rect,
}

impl Dialog {
    pub fn centered(view_w: f32, view_h: f32, w: f32, h: f32) -> Self {
        Self {
            scrim: Rect::new(0.0, 0.0, view_w, view_h),
            card: Rect::new((view_w - w) * 0.5, (view_h - h) * 0.5, w, h),
        }
    }

    pub fn actions_y(&self) -> f32 {
        self.card.y + self.card.h - 44.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_and_column_place_in_sequence() {
        let mut row = Row::new(10.0, 0.0, 24.0, 4.0);
        let a = row.place(20.0);
        let b = row.place(30.0);
        assert_eq!((a.x, a.w, b.x, b.w), (10.0, 20.0, 34.0, 30.0));

        let mut col = Column::new(0.0, 10.0, 100.0, 2.0);
        let a = col.place(20.0);
        let b = col.place(30.0);
        assert_eq!((a.y, a.h, b.y, b.h), (10.0, 20.0, 32.0, 30.0));
        col.skip(8.0);
        assert_eq!(col.y(), 72.0);
    }

    #[test]
    fn titlebar_layout_keeps_menu_and_controls_disjoint() {
        let anchors = [36.0, 78.0, 120.0, 162.0, 204.0, 246.0];
        let layout = Header::new(1000.0, 30.0, &anchors);
        assert_eq!(layout.logo, Rect::new(10.0, 7.0, 16.0, 16.0));
        assert_eq!(layout.menus[0], Rect::new(36.0, 2.0, 40.0, 26.0));
        assert_eq!(layout.min, Rect::new(862.0, 0.0, 46.0, 30.0));
        assert_eq!(layout.max.x, 908.0);
        assert_eq!(layout.close.x, 954.0);
        assert!(layout.title_clip.x >= 36.0 + 6.0 * 42.0);
        assert!(layout.title_clip.w >= 40.0);
    }

    #[test]
    fn tabbar_layout_accounts_for_dirty_dot_and_close() {
        let bar = Rect::new(0.0, 30.0, 900.0, 34.0);
        let layout = Nav::new(bar, &[40.0, 300.0], &[true, false]);
        assert_eq!(layout.slots.len(), 2);
        let first = &layout.slots[0];
        assert_eq!(first.rect.x, 6.0);
        assert_eq!(first.rect.w, 94.0);
        assert!(first.dirty.is_some());
        assert_eq!(
            first.close.x + first.close.w,
            first.rect.x + first.rect.w - 6.0
        );
        let second = &layout.slots[1];
        assert_eq!(
            second.rect.w, 198.0,
            "超长文件名封顶 150，标签宽度随内容增长"
        );
        assert!(second.dirty.is_none());
        assert_eq!(layout.new_tab.x, second.rect.x + second.rect.w + 4.0);
    }

    #[test]
    fn modal_layout_centers_card_and_places_actions() {
        let layout = Dialog::centered(1000.0, 800.0, 440.0, 404.0);
        assert_eq!(layout.scrim, Rect::new(0.0, 0.0, 1000.0, 800.0));
        assert_eq!(layout.card, Rect::new(280.0, 198.0, 440.0, 404.0));
        assert_eq!(layout.actions_y(), 198.0 + 404.0 - 44.0);
    }
}
