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
    /// Balance visual weight continuously. Tall boxes keep their height,
    /// wider ones get shorter. Fixed-height strips don't scale with the art.
    fn size(self, source: Option<(u32, u32)>) -> (f32, f32) {
        const PORTRAIT: f32 = 2. / 3.;
        let ratio = source.filter(|&(w, h)| w > 0 && h > 0).map_or(PORTRAIT, |(w, h)| w as f32 / h as f32);
        let height = (self.height - self.strips) * (PORTRAIT / ratio).powf(0.6).min(1.);
        let room = (self.room * self.scale).floor().max(1.) / self.scale;
        let width = (height * ratio).min(room);
        let snap = |v: f32| (v * self.scale).round().max(1.) / self.scale;
        (snap(width), snap(width / ratio) + self.strips)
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

    /// Up/down and page jumps aim for the closest centre in the target row.
    /// On an exact tie prefer the earlier game, including on a ragged last row.
    pub(super) fn vertical(&self, i: usize, delta: isize) -> usize {
        let Some(cell) = self.cells.get(i) else { return i };
        let row = cell.row.saturating_add_signed(delta).min(self.rows.len() - 1);
        let distance = |j: usize| (self.cells[j].centre - cell.centre).abs();
        self.rows[row].clone().min_by(|&a, &b| distance(a).total_cmp(&distance(b))).unwrap_or(i)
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
    fn direction_tracks_centres_including_short_last_row_and_page_edges() {
        let plan = Packing::new(&games(9), SPACE, 0, mixed);
        assert_eq!(plan.rows, [0..2, 2..4, 4..6, 6..8, 8..9]);
        assert_eq!(plan.vertical(1, 1), 3);
        assert_eq!(plan.vertical(3, -1), 1);
        assert_eq!(plan.vertical(0, -1), 0);
        assert_eq!(plan.vertical(1, 3), 7);
        assert_eq!(plan.vertical(7, 1), 8);
        assert_eq!(plan.vertical(8, 1), 8);
        assert_eq!(plan.vertical(8, -3), 2);
        // Three narrow games above two wide games. The middle one goes
        // down to the first (closer) centre, not the second column.
        let varied = Packing::new(&games(5), SPACE, 0, |key| Some(if key.as_ref() < "3" { (1, 2) } else { (7, 5) }));
        assert_eq!(varied.rows, [0..3, 3..5]);
        assert_eq!(varied.vertical(1, 1), 3);
        assert_eq!(varied.vertical(2, 1), 4);
        let empty = Packing::new(&[], SPACE, 0, mixed);
        assert!(empty.rows.is_empty());
        assert_eq!(empty.vertical(0, -1), 0);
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
