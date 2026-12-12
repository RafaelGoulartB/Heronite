//! Where the tray's own menu (Windows) and its submenu go, in physical
//! screen pixels: next to the point it was asked for, as Windows' tray menus
//! open, and never past the work area (the screen without the taskbar).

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

/// `start`, moved so that `len` from it stays within `lo..hi`; at `lo` when
/// it is longer than that.
fn fit(start: i32, len: i32, lo: i32, hi: i32) -> i32 {
    start.min(hi - len).max(lo)
}

/// A menu `width × height` asked for at `(x, y)`. Right of the point and
/// above it, as from a taskbar at the bottom; left of it where it would
/// leave the work area on the right, below it where there is no room above
/// (a taskbar at the top); then moved inside the work area (a taskbar at a
/// side puts the point outside it).
pub fn menu_at(x: i32, y: i32, width: i32, height: i32, work: Rect) -> Rect {
    let left = if x + width <= work.right { x } else { x - width };
    let top = if y - height >= work.top { y - height } else { y };
    Rect::at(fit(left, width, work.left, work.right), fit(top, height, work.top, work.bottom), width, height)
}

/// A submenu `width × height` beside `menu`, `gap` apart: right of it, or
/// left where there is no room; its first row level with the row it opens
/// from, whose top is `row_top` (the submenu's own padding, `inset`, above
/// that); inside the work area.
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
    fn a_menu_opens_above_and_right_of_the_point() {
        assert_eq!(menu_at(1500, 1050, 260, 300, WORK), Rect::at(1500, 732, 260, 300));
    }

    #[test]
    fn near_the_right_edge_it_opens_to_the_left() {
        assert_eq!(menu_at(1800, 1050, 260, 300, WORK), Rect::at(1540, 732, 260, 300));
    }

    #[test]
    fn from_a_taskbar_at_the_top_it_opens_below() {
        let work = Rect { left: 0, top: 48, right: 1920, bottom: 1080 };
        assert_eq!(menu_at(1500, 20, 260, 300, work), Rect::at(1500, 48, 260, 300));
    }

    #[test]
    fn from_a_taskbar_at_the_left_it_stays_off_it() {
        let work = Rect { left: 60, top: 0, right: 1920, bottom: 1080 };
        assert_eq!(menu_at(30, 1000, 260, 300, work), Rect::at(60, 700, 260, 300));
    }

    #[test]
    fn on_a_second_screen_left_of_the_main_one() {
        let work = Rect { left: -1920, top: 0, right: 0, bottom: 1032 };
        assert_eq!(menu_at(-10, 1050, 260, 300, work), Rect::at(-270, 732, 260, 300));
    }

    #[test]
    fn a_menu_taller_than_the_screen_starts_at_its_top() {
        assert_eq!(menu_at(100, 1050, 260, 2000, WORK), Rect::at(100, 0, 260, 2000));
    }

    #[test]
    fn a_submenu_opens_right_of_the_menu_level_with_its_row() {
        let menu = Rect::at(1000, 700, 260, 300);
        assert_eq!(submenu_beside(menu, 800, 6, 4, 260, 200, WORK), Rect::at(1264, 794, 260, 200));
    }

    #[test]
    fn a_submenu_with_no_room_on_the_right_opens_left() {
        let menu = Rect::at(1600, 700, 260, 300);
        assert_eq!(submenu_beside(menu, 800, 6, 4, 260, 200, WORK), Rect::at(1336, 794, 260, 200));
    }

    #[test]
    fn a_long_submenu_moves_up_to_stay_above_the_taskbar() {
        let menu = Rect::at(1000, 700, 260, 300);
        assert_eq!(submenu_beside(menu, 950, 6, 4, 260, 400, WORK), Rect::at(1264, 632, 260, 400));
    }
}
