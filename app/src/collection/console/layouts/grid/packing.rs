//! Compact Whole covers. Rows never reorder games or change height, so scroll
//! virtualization stays independent of decoding and indices still refer to games.
use std::ops::Range;

use gpui_kit::SharedString;

use super::GAP;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Space {
    pub room: f32,
    pub height: f32,
    pub strips: f32,
    pub scale: f32,
    // Title room and viewport changes can move the focused row out of view
    // even when they don't affect the width of a single cover.
    pub labels: f32,
    pub viewport: f32,
}

impl Space {
    pub(super) fn line_height(self) -> f32 {
        self.height + GAP + self.labels
    }

    fn size(self, source: Option<(u32, u32)>) -> (f32, f32) {
        let (w, h) = crate::collection::whole_cover::adaptive_size(source, self.height - self.strips, self.room, self.scale);
        (w, h + self.strips)
    }
}

pub(super) struct Cell {
    pub w: f32,
    pub h: f32,
    pub row: usize,
    centre: f32,
}

pub(in crate::collection::console) struct Packing {
    pub(super) space: Space,
    pub(super) rows: Vec<Range<usize>>,
    pub(super) cells: Vec<Cell>,
    keys: Vec<SharedString>,
    revision: u64,
}

impl Packing {
    pub(super) fn matches(&self, keys: &[SharedString]) -> bool {
        self.keys == keys
    }

    pub(super) fn current(&self, keys: &[SharedString], space: Space, revision: u64) -> bool {
        self.space == space && self.revision == revision && self.matches(keys)
    }

    pub(super) fn new(keys: &[SharedString], space: Space, revision: u64, size: impl Fn(&SharedString) -> Option<(u32, u32)>) -> Self {
        let mut rows = Vec::new();
        let mut cells = Vec::with_capacity(keys.len());
        let (mut start, mut x) = (0, 0.);
        for (i, key) in keys.iter().enumerate() {
            let (w, h) = space.size(size(key));
            if i > start && x + w > space.room {
                rows.push(start..i);
                (start, x) = (i, 0.);
            }
            cells.push(Cell { w, h, row: rows.len(), centre: x + w * 0.5 });
            x += w + GAP;
        }
        if start < keys.len() {
            rows.push(start..keys.len());
        }
        Self { space, rows, cells, keys: keys.to_vec(), revision }
    }

    /// Keep a visible game at the same screen height as covers arrive. All distances are
    /// scroll pixels. The handle still has the previous frame's child bounds and scroll limit.
    pub(super) fn anchored_offset(&self, old: &Self, focus: usize, offset: f32, view: f32, pitch: f32, bottom: f32) -> Option<f32> {
        if self.space != old.space || self.keys != old.keys || old.rows.is_empty() {
            return None;
        }
        let row = old.cells.get(focus)?.row;
        let anchor = if (row + 1) as f32 * pitch > offset && (row as f32) * pitch < offset + view {
            focus
        } else {
            // During a long glide, focus can still be several screens away.
            let first = (offset / pitch).floor().max(0.) as usize;
            old.rows[first.min(old.rows.len() - 1)].start
        };
        let shift = (self.cells[anchor].row as f32 - old.cells[anchor].row as f32) * pitch;
        let max = (self.rows.len() as f32 * pitch + bottom - view).max(0.);
        Some((offset + shift).clamp(0., max))
    }

    /// Up/down and page jumps aim for the closest centre in the target row.
    /// On an exact tie prefer the earlier game, including on a ragged last row.
    pub(super) fn vertical(&self, i: usize, delta: isize, aim: &mut Option<(usize, f32)>) -> usize {
        let Some(cell) = self.cells.get(i) else { return i };
        // Keep the starting column through uneven rows. A pointer or letter jump can change i between presses.
        let x = aim.filter(|(at, _)| *at == i).map_or(cell.centre, |(_, x)| x);
        let row = cell.row.saturating_add_signed(delta).min(self.rows.len() - 1);
        // Loading covers may have moved the selection away from the starting
        // column. At the edge, do not turn a vertical press into a sideways move.
        if row == cell.row {
            return i;
        }
        let distance = |j: usize| (self.cells[j].centre - x).abs();
        let next = self.rows[row].clone().min_by(|&a, &b| distance(a).total_cmp(&distance(b))).unwrap_or(i);
        *aim = Some((next, x));
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACE: Space = Space { room: 520., height: 225., strips: 0., scale: 1., labels: 0., viewport: 800. };
    const MIX: [(u32, u32); 6] = [(2, 3), (1, 1), (7, 5), (1, 2), (16, 9), (142, 125)];

    fn games(n: usize) -> Vec<SharedString> {
        (0..n).map(|i| i.to_string().into()).collect()
    }

    fn mixed(key: &SharedString) -> Option<(u32, u32)> {
        Some(MIX[key.parse::<usize>().unwrap() % MIX.len()])
    }

    #[test]
    fn balance_the_art_not_the_header_or_name_bar() {
        assert_eq!(SPACE.size(None), (150., 225.));
        assert_eq!(SPACE.size(Some((0, 1))), SPACE.size(None));
        assert_eq!(SPACE.size(Some((1, 0))), SPACE.size(None));
        assert_eq!(SPACE.size(Some((1, 1))), (176., 176.));
        assert_eq!(SPACE.size(Some((7, 5))), (202., 144.));
        assert_eq!(SPACE.size(Some((1, 2))), (113., 225.));
        let small = Space { strips: 50., room: 98., ..SPACE };
        assert_eq!(small.size(Some((7, 5))), (98., 120.));
    }

    #[test]
    fn unknown_then_measured_and_resized_keep_the_game_index() {
        let keys = games(10);
        let cold = Packing::new(&keys, SPACE, 0, |_| None);
        let ready = Packing::new(&keys, SPACE, 1, mixed);
        let narrow = Space { room: 248., ..SPACE };
        let resized = Packing::new(&keys, narrow, 1, mixed);
        assert_eq!(cold.rows[0], 0..3);
        assert_eq!(ready.rows[0], 0..2);
        assert_eq!(resized.rows[0], 0..1);
        for (plan, row) in [(&cold, 0), (&ready, 1), (&resized, 2)] {
            assert_eq!(plan.cells[2].row, row);
            assert!(plan.rows[row].contains(&2));
            assert_eq!(plan.keys[2], keys[2]);
        }
        assert!(ready.current(&keys, SPACE, 1));
        assert!(!cold.current(&keys, SPACE, 1));
        assert!(!ready.current(&keys, narrow, 1));
        assert!(!ready.current(&keys, Space { labels: 26., ..SPACE }, 1));
        assert!(!ready.current(&keys, Space { viewport: 560., ..SPACE }, 1));
        let mut other = keys.clone();
        other.swap(2, 3);
        assert!(!ready.current(&other, SPACE, 1));
    }

    #[test]
    fn measurements_anchor_visible_focus_or_the_first_visible_game() {
        let keys = games(30);
        let cold = Packing::new(&keys, SPACE, 0, |_| None);
        let wide = Packing::new(&keys, SPACE, 1, |_| Some((7, 5)));
        let pitch = SPACE.line_height();
        let at = |i, offset| wide.anchored_offset(&cold, i, offset, 2. * pitch, pitch, 24.);
        // Three fronts per row become two. The top row is partially clipped.
        assert_eq!(at(12, 3. * pitch + 18.), Some(5. * pitch + 18.));
        assert_eq!(at(8, 2. * pitch + 18.), Some(4. * pitch + 18.));
        // Focus stays on row zero while the view starts at game 6.
        assert_eq!(at(0, 2. * pitch + 18.), Some(3. * pitch + 18.));
        // A row touching the bottom edge isn't visible.
        assert_eq!(at(12, 2. * pitch), Some(3. * pitch));
        assert_eq!(at(0, 0.), Some(0.));
        assert_eq!(at(29, 8. * pitch + 24.), Some(13. * pitch + 24.));
    }

    #[test]
    fn repacking_clamps_to_the_new_content_and_never_anchors_another_list() {
        let keys = games(30);
        let wide = Packing::new(&keys, SPACE, 0, |_| Some((7, 5)));
        let slim = Packing::new(&keys, SPACE, 1, |_| None);
        let pitch = SPACE.line_height() * 1.25;
        let shift = |new: &Packing, old: &Packing| new.anchored_offset(old, 0, 12.5 * pitch + 30., 2.5 * pitch, pitch, 30.);
        assert_eq!(shift(&slim, &wide), Some(7.5 * pitch + 30.));
        assert_eq!(slim.anchored_offset(&wide, 2, 0., pitch * 2., pitch, 30.), Some(0.));
        assert_eq!(slim.anchored_offset(&wide, 29, 0., pitch * 20., pitch, 30.), Some(0.));
        let empty = Packing::new(&[], SPACE, 2, mixed);
        assert_eq!(shift(&empty, &empty), None);
        let mut other = keys.clone();
        other.swap(0, 1);
        assert_eq!(shift(&Packing::new(&other, SPACE, 2, mixed), &wide), None);
        let resized = Space { labels: 26., ..SPACE };
        assert_eq!(shift(&Packing::new(&keys, resized, 2, mixed), &wide), None);
    }

    #[test]
    fn direction_tracks_centres_including_short_last_row_and_page_edges() {
        let plan = Packing::new(&games(9), SPACE, 0, mixed);
        assert_eq!(plan.rows, [0..2, 2..4, 4..6, 6..8, 8..9]);
        assert_eq!(plan.vertical(1, 1, &mut None), 3);
        assert_eq!(plan.vertical(3, -1, &mut None), 1);
        assert_eq!(plan.vertical(0, -1, &mut None), 0);
        assert_eq!(plan.vertical(1, 3, &mut None), 7);
        assert_eq!(plan.vertical(7, 1, &mut None), 8);
        assert_eq!(plan.vertical(8, 1, &mut None), 8);
        assert_eq!(plan.vertical(8, -3, &mut None), 2);
        // Three narrow games above two wide games. The middle one goes
        // down to the first (closer) centre, not the second column.
        let varied = Packing::new(&games(5), SPACE, 0, |key| Some(if key.as_ref() < "3" { (1, 2) } else { (7, 5) }));
        assert_eq!(varied.rows, [0..3, 3..5]);
        assert_eq!(varied.vertical(1, 1, &mut None), 3);
        assert_eq!(varied.vertical(2, 1, &mut None), 4);
        let empty = Packing::new(&[], SPACE, 0, mixed);
        assert!(empty.rows.is_empty());
        assert_eq!(empty.vertical(0, -1, &mut None), 0);
    }

    #[test]
    fn pressing_down_at_the_bottom_after_reflow_keeps_the_selected_game() {
        let keys = games(4);
        let cold = Packing::new(&keys, SPACE, 0, |_| None);
        let wide = Packing::new(&keys, SPACE, 1, |_| Some((7, 5)));
        let mut aim = None;
        let last = cold.vertical(0, 1, &mut aim);
        assert_eq!(last, 3);
        // The last game was alone, then moved to the right of game 3.
        assert_eq!(wide.rows, [0..2, 2..4]);
        assert_eq!(wide.vertical(last, 1, &mut aim), last);
        assert_eq!(wide.vertical(last, 3, &mut aim), last);
        assert_eq!(wide.vertical(last, -1, &mut aim), 0);
    }

    #[test]
    fn directions_and_pages_hold_the_starting_column_until_a_horizontal_move() {
        // Alternate three narrow fronts and two wide ones. The middle game's
        // nearest neighbour is on the left, but the return should reach the middle.
        let plan = Packing::new(&games(30), SPACE, 0, |key| Some(if key.parse::<usize>().unwrap() % 5 < 3 { (1, 2) } else { (7, 5) }));
        let mut aim = None;
        let mut i = 6;
        for delta in [1, 1, 1, -1, -1, -1] {
            i = plan.vertical(i, delta, &mut aim);
        }
        assert_eq!(i, 6);
        let page = plan.vertical(i, 3, &mut aim);
        assert_eq!(page, 13);
        assert_eq!(plan.vertical(page, -3, &mut aim), 6);
        let left = plan.vertical(6, 1, &mut aim);
        assert_eq!(left, 8);
        assert_eq!(plan.vertical(left + 1, -1, &mut aim), 7);
        assert_eq!(plan.vertical(6, 1, &mut aim), 8);
    }

    #[test]
    fn mixed_fronts_use_the_available_width_in_order_at_fractional_scale() {
        let keys = games(10_000);
        for (width, scale) in [(1920., 1.35), (3840., 2.7), (1536., 1.25)] {
            for strips in [0., 22., 28., 50.] {
                let space = Space { room: width / scale - 92., strips, scale, ..SPACE };
                let p = Packing::new(&keys, space, 0, mixed);
                assert!(p.rows.iter().cloned().flatten().eq(0..keys.len()));
                for row in &p.rows {
                    let cells = &p.cells[row.clone()];
                    let used = cells.iter().map(|c| c.w + GAP).sum::<f32>() - GAP;
                    assert!(used <= space.room + 0.001);
                    if let Some(next) = p.cells.get(row.end) {
                        assert!(used + GAP + next.w > space.room);
                    }
                    for c in cells {
                        for v in [c.w, c.h - strips] {
                            assert!((v * scale - (v * scale).round()).abs() < 0.001);
                        }
                        assert!(c.h <= space.height + 0.5 / scale);
                    }
                }
            }
        }
    }
}
