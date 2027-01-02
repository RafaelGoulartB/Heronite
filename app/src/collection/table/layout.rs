//! One layout for the header and the virtual rows, including the horizontal
//! scroll position. No game data is needed to size or resize a column.

use heronite_data::appearance::LIST_ROW_HEIGHT_RANGE;
use heronite_data::table::{Column, ColumnSpec};

const COVER_ASPECT: f32 = 0.7;
const COVER_PADDING: f32 = 6.;
/// A single thumbnail per scale, even while dragging the row height or column edge.
pub(super) const COVER_SAMPLE: (f32, f32) = {
    let h = LIST_ROW_HEIGHT_RANGE.1 - COVER_PADDING;
    (h * COVER_ASPECT, h)
};

/// GPUI clips child layers to a rectangle. Inset that rectangle to where
/// the diagonal meets the corner arc, including at fractional UI scales.
pub(super) fn corner_inset(radius: f32) -> f32 {
    (radius * (1. - std::f32::consts::FRAC_1_SQRT_2)).ceil()
}

/// Narrowest and widest widths a user can drag a column to.
pub(super) fn clamp_width(field: &Column, width: f32) -> f32 {
    match field {
        Column::Cover => width.clamp(36., 96.),
        _ => width.clamp(64., 720.),
    }
}

/// (Minimum, preferred) for an automatic column. When space is tight keep
/// readable widths, and let the table scroll instead of dropping fields.
fn sizes(spec: &ColumnSpec) -> (f32, f32) {
    use Column::*;
    if let Some(width) = spec.width {
        let w = clamp_width(&spec.field, f32::from(width));
        return (w, w);
    }
    match spec.field {
        Cover => (46., 46.),
        Title => (166., 274.),
        OriginalTitle | SortName | Description | Notes | InstallPath | OtherInstalls | Executable | LaunchArguments | Websites => {
            (230., 340.)
        }
        Genres | GameModes | Platforms | Developers | Publishers | Series | Themes | Features | SteamTags | ItchCollections
        | Categories | AppName | PlayniteId | GameKey | PluginId | PlatformId | EmulatorId | EmulatorProfileId | FolderName => (150., 218.),
        Custom(_) => (120., 198.),
        Store => (112., 152.),
        Status => (112., 148.),
        LastPlayed | FirstPlayed | ReleaseDate | DateAdded | RecentActivity => (110., 148.),
        Playtime => (94., 114.),
        Hltb(_) => (134., 172.),
        Rating | InstallSize => (96., 120.),
        _ => (124., 152.),
    }
}

#[derive(Debug)]
pub(super) struct Slot {
    pub index: usize,
    pub field: Column,
    pub left: f32,
    pub width: f32,
    auto: bool,
}

#[derive(Default)]
pub(super) struct Layout {
    pub slots: Vec<Slot>,
    pub width: f32,
    pub pinned: f32,
    pub offset: f32,
    pub max: f32,
}

impl Layout {
    pub fn fit(specs: Vec<ColumnSpec>, width: f32, offset: f32) -> Self {
        let (min, preferred) = specs.iter().map(sizes).fold((0., 0.), |(m, p), (a, b)| (m + a, p + b));
        let scale = ((width - min) / (preferred - min).max(1.)).clamp(0., 1.);
        let mut slots: Vec<_> = specs
            .into_iter()
            .enumerate()
            .map(|(index, s)| {
                let (low, high) = sizes(&s);
                let width = (low + (high - low) * scale).floor();
                Slot { index, field: s.field, left: 0., width, auto: s.width.is_none() }
            })
            .collect();
        let extra = (width - slots.iter().map(|s| s.width).sum::<f32>()).max(0.);
        // Share extra room, favouring the title. Explicit widths stay put.
        let flexible = |s: &Slot| match s.field {
            _ if !s.auto => 0.,
            Column::Cover => 0.,
            Column::Title => 4.,
            _ => 1.,
        };
        let weight: f32 = slots.iter().map(flexible).sum();
        let mut total = 0.;
        let mut used = 0.;
        let mut distributed = 0.;
        for slot in &mut slots {
            slot.left = total;
            used += flexible(slot);
            let right = (used / weight.max(1.) * extra).round();
            slot.width += right - distributed;
            distributed = right;
            total += slot.width;
        }
        let max = if total > width + 0.5 { total - width } else { 0. };
        let mut pinned = 0.;
        if max > 0. {
            // Only freeze an initial title (with an optional cover), never a
            // column moved to the middle, and always leave usable scroll room.
            let title = usize::from(slots.first().is_some_and(|s| s.field == Column::Cover));
            if let Some(s) = slots.get(title).filter(|s| s.field == Column::Title && s.left + s.width <= width * 0.55) {
                pinned = s.left + s.width;
            }
        }
        Self { slots, width, pinned, offset: offset.clamp(0., max), max }
    }

    pub fn scroll_to(&mut self, value: f32) {
        self.offset = value.clamp(0., self.max);
    }

    pub fn reveal(&mut self, i: usize) {
        let Some(slot) = self.slots.get(i) else { return };
        if slot.left < self.pinned {
            return;
        }
        let start = slot.left - self.pinned;
        let end = slot.left + slot.width - self.width;
        self.scroll_to(self.offset.max(end).min(start));
    }

    pub fn visible(&self, slot: &Slot) -> bool {
        slot.left < self.pinned || (slot.left + slot.width > self.pinned + self.offset && slot.left < self.width + self.offset)
    }

    pub fn shows(&self, field: &Column) -> bool {
        self.slots.iter().any(|slot| &slot.field == field && self.visible(slot))
    }

    pub(super) fn cover_size(&self, row_h: f32, icons: bool) -> Option<(f32, f32)> {
        let slot = self.slots.iter().find(|s| s.field == Column::Cover && self.visible(s))?;
        if icons {
            let side = (row_h - COVER_PADDING).min(slot.width - 4.).min(32.);
            return Some((side, side));
        }
        // A tall row can still have a manually narrowed cover column.
        let h = (row_h - COVER_PADDING).min((slot.width - 4.) / COVER_ASPECT);
        Some((h * COVER_ASPECT, h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::table::ListColumns;

    #[test]
    fn the_inner_rectangle_clears_the_arc_at_every_theme_radius() {
        assert_eq!(corner_inset(0.), 0.);
        for step in 1..=84 {
            let radius = step as f32 / 4.;
            let inset = corner_inset(radius);
            let reach = (radius - inset).max(0.);
            assert!(2. * reach.powi(2) <= radius.powi(2));
            assert!(super::super::OPTIONS_W - inset * 2. >= 24.);
        }
    }

    #[test]
    fn the_default_table_fills_a_wide_window_and_keeps_its_title_at_the_left_in_a_drawer() {
        let fit = |w, x| Layout::fit(ListColumns::default().0, w, x);
        let wide = fit(1250., 432.);
        assert_eq!(wide.offset, 0.);
        assert_eq!(wide.max, 0.);
        assert_eq!(wide.slots.iter().map(|s| s.width).sum::<f32>(), 1250.);
        let mut small = fit(604., 0.);
        assert_eq!(small.pinned, small.slots[2].left);
        assert!(small.max > 0.);
        assert!(!small.visible(small.slots.last().unwrap()));
        small.reveal(small.slots.len() - 1);
        assert_eq!(small.offset, small.max);
        assert!(small.visible(&small.slots[1]));
        assert!(!small.visible(&small.slots[2]));
        small.reveal(2);
        assert_eq!(small.offset, 0.);
        assert_eq!(fit(264., 9000.).pinned, 0.);
    }

    #[test]
    fn default_columns_fit_at_900_and_allow_a_custom_field_next_to_the_drawer() {
        let mut columns = ListColumns::default();
        // Insets and the picker reserve 62 px. A reflow drawer uses another 500 px.
        assert_eq!(Layout::fit(columns.0.clone(), 900. - 62., 0.).max, 0.);
        columns.toggle(Column::Custom("engine".into()));
        let wide = Layout::fit(columns.0, 1524. - 500. - 62., 0.);
        assert_eq!(wide.max, 0.);
        assert!(wide.visible(wide.slots.last().unwrap()));
    }

    #[test]
    fn covers_fit_both_the_row_and_a_narrow_column() {
        let mut columns = ListColumns::default();
        columns.0[0].width = Some(36);
        let layout = Layout::fit(columns.0, 900., 0.);
        for height in [24., 32., 46., 64.] {
            let (side, h) = layout.cover_size(height, true).unwrap();
            assert_eq!(side, h);
            assert!(side <= 32. && side <= height - COVER_PADDING);
            let (w, h) = layout.cover_size(height, false).unwrap();
            assert!(w <= 32. && h <= height - 6.);
            assert!((w / h - 0.7).abs() < 0.001);
        }
    }

    #[test]
    fn manual_sizes_and_custom_order_survive_reflow() {
        let mut columns = ListColumns::default();
        columns.move_to(1, 4);
        columns.0[3].width = Some(192);
        for width in [300., 760., 1100., 1834.] {
            let layout = Layout::fit(columns.0.clone(), width, 100.);
            assert_eq!(layout.slots[3].width, 192.);
            assert_eq!(layout.pinned, 0.);
            assert!(layout.offset <= layout.max);
            for pair in layout.slots.windows(2) {
                assert_eq!(pair[0].left + pair[0].width, pair[1].left);
            }
        }
        assert_eq!(clamp_width(&Column::Title, 0.), 64.);
        assert_eq!(clamp_width(&Column::Title, 4200.), 720.);
    }
}
