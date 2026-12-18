use heronite_data::ui_state::{DrawerMode, GridGap, GridPolicy, UiState};
use heronite_themes::ThemeGridConfig;

use crate::services::extensions::GridProposal;

/// How much [`GridGap`] scales the grid's gaps.
pub(super) fn gap_factor(gap: GridGap) -> f32 {
    match gap {
        GridGap::Tight => 0.5,
        GridGap::Normal => 1.,
        GridGap::Loose => 1.5,
    }
}

/// The grid policy in effect (see the module for the order).
pub(super) fn effective(ui: &UiState, theme: Option<&ThemeGridConfig>, ext: &GridProposal) -> GridPolicy {
    let theme_gap = theme.and_then(|t| t.gap.as_deref()).and_then(GridGap::parse);
    let theme_drawer = theme.and_then(|t| t.drawer.as_deref()).and_then(DrawerMode::parse);
    let columns = ui.grid_columns.or(theme.and_then(|t| t.columns)).or(ext.columns);
    let gap = if ui.grid_gap != GridGap::default() { ui.grid_gap } else { theme_gap.or(ext.gap).unwrap_or_default() };
    let drawer =
        if ui.grid_drawer_mode != DrawerMode::default() { ui.grid_drawer_mode } else { theme_drawer.or(ext.drawer).unwrap_or_default() };
    GridPolicy::new(columns, gap, drawer)
}

pub(super) fn fixed_card_width(avail: f32, columns: u8, gap: f32, min: f32, max: f32) -> Option<f32> {
    let n = f32::from(columns.max(1));
    let card = ((avail - gap * (n - 1.)) / n).floor();
    (card >= min).then(|| card.min(max))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(columns: Option<u8>, gap: Option<&str>, drawer: Option<&str>) -> ThemeGridConfig {
        ThemeGridConfig { columns, gap: gap.map(str::to_owned), drawer: drawer.map(str::to_owned) }
    }

    #[test]
    fn user_then_theme_then_extension_then_default() {
        let ui = UiState::default();
        let ext = GridProposal { columns: Some(8), gap: Some(GridGap::Tight), drawer: Some(DrawerMode::Overlay) };
        assert_eq!(effective(&ui, None, &GridProposal::default()), GridPolicy::default());
        assert_eq!(effective(&ui, None, &ext), GridPolicy::new(Some(8), GridGap::Tight, DrawerMode::Overlay));

        let t = theme(Some(6), Some("loose"), None);
        assert_eq!(effective(&ui, Some(&t), &ext), GridPolicy::new(Some(6), GridGap::Loose, DrawerMode::Overlay));

        let user = UiState { grid_columns: Some(4), grid_gap: GridGap::Tight, grid_drawer_mode: DrawerMode::Overlay, ..Default::default() };
        assert_eq!(effective(&user, Some(&t), &ext), GridPolicy::new(Some(4), GridGap::Tight, DrawerMode::Overlay));
    }

    #[test]
    fn fixed_columns_keep_their_count_and_clamp_the_card() {
        assert_eq!(fixed_card_width(1000., 5, 16., 110., 240.), Some(187.));
        assert_eq!(fixed_card_width(3000., 4, 16., 110., 240.), Some(240.));
        assert_eq!(fixed_card_width(800., 12, 16., 110., 240.), None);
        assert_eq!(gap_factor(GridGap::Tight) * 16., 8.);
        assert_eq!(gap_factor(GridGap::Loose) * 16., 24.);
    }
}
