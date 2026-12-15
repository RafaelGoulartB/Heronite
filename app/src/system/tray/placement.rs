/// A rectangle in physical screen pixels; `right` and `bottom` are outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[cfg_attr(not(windows), allow(dead_code, reason = "the sizes are read by the Windows menu"))]
impl Rect {
    pub fn at(left: i32, top: i32, width: i32, height: i32) -> Rect {
        Rect { left, top, right: left + width, bottom: top + height }
    }

    pub fn width(self) -> i32 {
        self.right - self.left
    }

    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
}

/// `start`, moved so that `len` from it stays within `lo..hi`; at `lo` when it is longer than that.
fn fit(start: i32, len: i32, lo: i32, hi: i32) -> i32 {
    start.min(hi - len).max(lo)
}

/// A menu `width × height` asked for at `(x, y)`.
pub fn menu_at(x: i32, y: i32, width: i32, height: i32, work: Rect) -> Rect {
    let left = if x + width <= work.right { x } else { x - width };
    let top = if y - height >= work.top { y - height } else { y };
    Rect::at(fit(left, width, work.left, work.right), fit(top, height, work.top, work.bottom), width, height)
}

/// A submenu `width × height` beside `menu`, `gap` apart: right of it, or left where there is no room; its first row level with the row it opens from, whose top is `row_top` (the submenu's own padding, `inset`, above that); inside the work area.
pub fn submenu_beside(menu: Rect, row_top: i32, inset: i32, gap: i32, width: i32, height: i32, work: Rect) -> Rect {
    let right = menu.right + gap;
    let left = if right + width <= work.right { right } else { menu.left - gap - width };
    Rect::at(fit(left, width, work.left, work.right), fit(row_top - inset, height, work.top, work.bottom), width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1920 × 1080 with a 48 px taskbar at the bottom.
    const WORK: Rect = Rect { left: 0, top: 0, right: 1920, bottom: 1032 };

    #[test]
    fn menus_stay_on_the_work_area() {
        let top_bar = Rect { left: 0, top: 48, right: 1920, bottom: 1080 };
        let left_bar = Rect { left: 60, top: 0, right: 1920, bottom: 1080 };
        let second = Rect { left: -1920, top: 0, right: 0, bottom: 1032 };
        for (x, y, h, work, want) in [
            (1500, 1050, 300, WORK, Rect::at(1500, 732, 260, 300)),
            (1800, 1050, 300, WORK, Rect::at(1540, 732, 260, 300)),
            (1500, 20, 300, top_bar, Rect::at(1500, 48, 260, 300)),
            (30, 1000, 300, left_bar, Rect::at(60, 700, 260, 300)),
            (-10, 1050, 300, second, Rect::at(-270, 732, 260, 300)),
            (100, 1050, 2000, WORK, Rect::at(100, 0, 260, 2000)),
        ] {
            assert_eq!(menu_at(x, y, 260, h, work), want, "({x}, {y})");
        }
    }

    #[test]
    fn submenus_open_beside_their_row() {
        let menu = Rect::at(1000, 700, 260, 300);
        assert_eq!(submenu_beside(menu, 800, 6, 4, 260, 200, WORK), Rect::at(1264, 794, 260, 200));
        let right = Rect::at(1600, 700, 260, 300);
        assert_eq!(submenu_beside(right, 800, 6, 4, 260, 200, WORK), Rect::at(1336, 794, 260, 200));
        assert_eq!(submenu_beside(menu, 950, 6, 4, 260, 400, WORK), Rect::at(1264, 632, 260, 400));
    }
}
