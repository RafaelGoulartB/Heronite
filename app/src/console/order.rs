use heronite_data::console_theme::{Layout, TabSpec};
use heronite_data::organize::{last_activity, title_order, Organize};
use heronite_data::{CollectionGame, SortMode};

/// Shelves define their own order. Dashboard tiles have separate roles.
pub(crate) fn has_tab_sort(layout: Layout) -> bool {
    match layout {
        Layout::Cinema | Layout::Spotlight | Layout::Carousel | Layout::Xbox | Layout::Grid | Layout::Wheel | Layout::Worlds => true,
        Layout::Shelves | Layout::Dashboard => false,
    }
}

pub(crate) fn main_sort(spec: &TabSpec) -> SortMode {
    let alphabetical = spec.layout == Layout::Carousel || (spec.layout == Layout::Cinema && spec.source.starts_with("status:not-played"));
    spec.sort.unwrap_or(if alphabetical { SortMode::Title } else { SortMode::LastPlayed })
}

/// Grid results and the main row of a tab use the same order. Compute each
/// activity timestamp once, keeping title order for ties and missing dates.
pub(crate) fn sort_games(games: &mut [&CollectionGame], sort: SortMode, org: &Organize) {
    let by_title = |a: &&CollectionGame, b: &&CollectionGame| title_order(a, b);
    match sort {
        SortMode::LastPlayed => games.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| title_order(a, b))),
        SortMode::Playtime => games.sort_by(|a, b| b.playtime_minutes.cmp(&a.playtime_minutes).then_with(|| title_order(a, b))),
        SortMode::SeriesRelease => heronite_data::organize::sort_series_release(games, org),
        SortMode::DateAdded => {
            games.sort_by(by_title);
            games.sort_by_cached_key(|g| std::cmp::Reverse(org.added(g)));
        }
        SortMode::RecentActivity => {
            games.sort_by(by_title);
            games.sort_by_cached_key(|g| std::cmp::Reverse(last_activity(g, org)));
        }
        _ => games.sort_by(by_title),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cinema_keeps_its_unplayed_default_until_the_tab_overrides_it() {
        use super::*;
        let mut tab = TabSpec::new("Backlog", Layout::Cinema, "status:not-played");
        assert_eq!(main_sort(&tab), SortMode::Title);
        tab.sort = Some(SortMode::DateAdded);
        assert_eq!(main_sort(&tab), SortMode::DateAdded);
        tab.sort = None;
        tab.layout = Layout::Spotlight;
        assert_eq!(main_sort(&tab), SortMode::LastPlayed);
    }
}
