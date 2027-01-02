//! A Worlds tab has a picker, then three pages inside a system or genre.
//! The world restricts the tab's source before the usual shelves, filters
//! and copy grouping. Only the second choice is an editable grid filter.

mod catalog;
mod picker;

use gpui_kit::*;
use heronite_data::console_theme::{Layout, TabSpec, WorldAxis, WorldStyle};
use heronite_i18n::tr;

use super::choices::Pick;
use super::layouts::{self, Filters};
use super::{CollectionView, ConsoleUi};
use crate::console::{hint, look, Btn, Hint, Pad};

pub(super) use catalog::{groups, Group};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Page {
    #[default]
    Home,
    Games,
    Browse,
    /// A grid opened from Browse. Back goes to the same picker.
    Selection,
}

impl Page {
    fn index(self) -> usize {
        match self {
            Self::Home => 0,
            Self::Games | Self::Selection => 1,
            Self::Browse => 2,
        }
    }

    fn step(self, dir: isize) -> Self {
        [Self::Home, Self::Games, Self::Browse][layouts::step(self.index(), 3, dir, true)]
    }

    fn layout(self) -> Layout {
        match self {
            Self::Home => Layout::Shelves,
            Self::Games | Self::Selection => Layout::Grid,
            Self::Browse => Layout::Worlds,
        }
    }
}

#[derive(Default)]
struct Picker {
    positions: [usize; 2],
    axis: Option<WorldAxis>,
}

#[derive(Default)]
pub(super) struct Nav {
    /// A short list in another tab must not clamp this tab's cursors.
    pickers: std::collections::HashMap<usize, Picker>,
    style: Option<WorldStyle>,
    preferences: (WorldAxis, WorldStyle),
    inside: Option<World>,
}

struct World {
    tab: usize,
    base: String,
    axis: WorldAxis,
    name: SharedString,
    source: String,
    page: Page,
    at: usize,
    previous_search: String,
    previous_tab: Box<layouts::TabNav>,
}

fn other(axis: WorldAxis) -> WorldAxis {
    match axis {
        WorldAxis::Systems => WorldAxis::Genres,
        WorldAxis::Genres => WorldAxis::Systems,
    }
}

fn axis_label(axis: WorldAxis) -> &'static str {
    match axis {
        WorldAxis::Systems => tr!("Systems"),
        WorldAxis::Genres => tr!("Genres"),
    }
}

fn by_label(axis: WorldAxis) -> &'static str {
    match axis {
        WorldAxis::Systems => tr!("By system"),
        WorldAxis::Genres => tr!("By genre"),
    }
}

fn group_filter(axis: WorldAxis, name: &str, base: Filters) -> Filters {
    match axis {
        WorldAxis::Systems => Filters { system: Some(name.into()), ..base },
        WorldAxis::Genres => Filters { genre: Some(name.into()), shelf_pick: Some(Pick::Genre), ..base },
    }
}

impl Nav {
    /// Temporary picker choices survive unrelated theme edits. Changing
    /// the configured starting view applies that setting immediately.
    pub(super) fn sync_preferences(&mut self, axis: WorldAxis, style: WorldStyle) {
        if self.preferences.0 != axis {
            for picker in self.pickers.values_mut() {
                picker.axis = None;
            }
        }
        if self.preferences.1 != style {
            self.style = None;
        }
        self.preferences = (axis, style);
    }

    pub(super) fn open(&self) -> bool {
        self.inside.is_some()
    }

    pub(super) fn source(&self) -> Option<&str> {
        self.inside.as_ref().map(|w| w.source.as_str())
    }

    pub(super) fn layout(&self) -> Layout {
        self.inside.as_ref().map_or(Layout::Worlds, |w| w.page.layout())
    }

    fn axis(&self, tab: usize) -> WorldAxis {
        self.inside.as_ref().map_or_else(|| self.pickers.get(&tab).and_then(|p| p.axis).unwrap_or(self.preferences.0), |w| other(w.axis))
    }

    fn choose_axis(&mut self, tab: usize, pad: Pad) {
        // D-pad and stick presses repeat. A held direction must settle
        // on one list, while either trigger toggles the two.
        let axis = match pad {
            Pad::Up | Pad::ScrollUp => WorldAxis::Systems,
            Pad::Down | Pad::ScrollDown => WorldAxis::Genres,
            _ => other(self.axis(tab)),
        };
        self.pickers.entry(tab).or_default().axis = Some(axis);
    }

    fn style(&self) -> WorldStyle {
        self.style.unwrap_or(self.preferences.1)
    }

    fn position(&mut self, tab: usize) -> &mut usize {
        let axis = self.axis(tab);
        match &mut self.inside {
            Some(w) => &mut w.at,
            None => &mut self.pickers.entry(tab).or_default().positions[usize::from(axis == WorldAxis::Genres)],
        }
    }

    pub(super) fn changed(&self, current: usize, tabs: &[TabSpec]) -> bool {
        self.inside
            .as_ref()
            .is_some_and(|w| w.tab != current || tabs.get(current).is_none_or(|t| t.layout != Layout::Worlds || t.source != w.base))
    }

    pub(super) fn show_games(&mut self) {
        if let Some(w) = &mut self.inside {
            // A search from the second picker has the same Back target as a selection.
            w.page = match w.page {
                Page::Browse | Page::Selection => Page::Selection,
                Page::Home | Page::Games => Page::Games,
            };
        }
    }
}

impl ConsoleUi {
    /// A world inherits the tab's order, falling back to the library's.
    pub(super) fn world_filters(&self, spec: &TabSpec) -> Filters {
        let mut filters = Filters { sort: Filters::from_kept(&self.kept_filters).sort, ..Filters::default() };
        filters.sync_tab_sort(Some(spec), &self.kept_filters);
        filters
    }

    pub(super) fn exit_world(&mut self) {
        if let Some(w) = self.worlds.inside.take() {
            // Customize can change the tab while View all is still open.
            // Unwind the shelf first, then restore the outer picker.
            self.close_results();
            self.search = w.previous_search;
            if let Some(nav) = self.tab_navs.get_mut(w.tab) {
                *nav = *w.previous_tab;
            }
        }
    }
}

impl ConsoleUi {
    /// The systems were joined or split: the world open now, and the places
    /// kept by their position among the systems, belong to the old list.
    pub(in crate::collection) fn systems_regrouped(&mut self) {
        self.exit_world();
        for picker in self.worlds.pickers.values_mut() {
            picker.positions[0] = 0;
        }
        for nav in &mut self.tab_navs {
            nav.wheel = Default::default();
        }
    }
}

impl CollectionView {
    fn open_world(&mut self, spec: &TabSpec, group: &Group) {
        let tab = self.console.tab;
        let axis = self.console.worlds.axis(tab);
        let previous_search = std::mem::take(&mut self.console.search);
        let previous_tab = Box::new(std::mem::take(self.tab_nav(tab)));
        let prefix = if axis == WorldAxis::Systems { "platform" } else { "genre" };
        self.console.worlds.inside = Some(World {
            tab,
            base: spec.source.clone(),
            axis,
            name: group.name.clone(),
            source: format!("{prefix}:{}", group.name),
            page: Page::Home,
            at: 0,
            previous_search,
            previous_tab,
        });
        self.tab_nav(tab).grid.filters = self.console.world_filters(spec);
        // A new system may have no play history or matching shelves yet.
        if self.console_shelves(tab, &spec.source).is_empty() {
            self.console.worlds.show_games();
        }
    }

    fn reset_world_grid(&mut self, filters: Filters) {
        self.console.search.clear();
        self.tab_nav(self.console.tab).grid = layouts::GridNav { filters, ..Default::default() };
    }

    pub(super) fn world_back(&mut self) {
        if let Some(w) = &mut self.console.worlds.inside {
            if w.page == Page::Selection {
                w.page = Page::Browse;
                self.reset_world_grid(self.console.world_filters(&self.console_tab_spec().1));
                return;
            }
        }
        self.console.exit_world();
    }

    pub(super) fn world_step(&mut self, delta: isize) {
        if let Some(w) = &mut self.console.worlds.inside {
            let selection = w.page == Page::Selection;
            w.page = w.page.step(delta);
            self.console.tab_dir = delta.signum() as f32;
            if selection {
                self.reset_world_grid(self.console.world_filters(&self.console_tab_spec().1));
            }
        }
    }

    pub(super) fn world_pad(&mut self, spec: &TabSpec, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tab = self.console.tab;
        let axis = self.console.worlds.axis(tab);
        let groups = self.world_groups(&spec.source, axis);
        let wrap = look::theme().nav.wrap;
        let nav = &mut self.console.worlds;
        let i = (*nav.position(tab)).min(groups.len().saturating_sub(1));
        match pad {
            Pad::Left | Pad::Right => *nav.position(tab) = layouts::step(i, groups.len(), pad.dir(), wrap),
            Pad::LT | Pad::RT | Pad::ScrollUp | Pad::ScrollDown | Pad::Up | Pad::Down if !nav.open() => nav.choose_axis(tab, pad),
            Pad::LT | Pad::RT | Pad::ScrollUp | Pad::ScrollDown | Pad::Up | Pad::Down => {
                *nav.position(tab) = layouts::step(i, groups.len(), pad.dir() * 4, false);
            }
            Pad::X => {
                nav.style = Some(match nav.style() {
                    WorldStyle::Panorama => WorldStyle::Gallery,
                    WorldStyle::Gallery => WorldStyle::Panorama,
                })
            }
            Pad::Y => self.open_console_filters(window, cx),
            Pad::A if groups.is_empty() => {
                if nav.open() {
                    nav.show_games();
                } else {
                    nav.choose_axis(tab, pad);
                }
            }
            Pad::A => {
                let Some(group) = groups.get(i) else { return true };
                if let Some(w) = &mut nav.inside {
                    w.page = Page::Selection;
                    self.reset_world_grid(group_filter(axis, &group.name, self.console.world_filters(spec)));
                } else {
                    self.open_world(spec, group);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn world_hints(&self) -> Vec<Hint> {
        let nav = &self.console.worlds;
        let mut h = vec![hint(Btn::A, tr!("Open")), hint(Btn::X, tr!("View"))];
        h.push(hint(Btn::Y, tr!("Search")));
        if !nav.open() {
            h.push(hint(Btn::LT, axis_label(other(nav.axis(self.console.tab)))));
        }
        h.extend(self.console_tab_hints());
        h
    }
}

#[cfg(test)]
mod tests {
    use super::{group_filter, other, Layout, Nav, Page, Pick, World, WorldAxis, WorldStyle};

    #[test]
    fn each_picker_remembers_its_place_and_respects_edited_defaults() {
        let mut nav = Nav::default();
        let tab = 0;
        *nav.position(tab) = 7;
        nav.choose_axis(tab, super::Pad::Down);
        *nav.position(tab) = 2;
        nav.style = Some(WorldStyle::Gallery);
        nav.sync_preferences(WorldAxis::Systems, WorldStyle::Panorama);
        assert_eq!(nav.style(), WorldStyle::Gallery);
        assert_eq!(nav.axis(tab), WorldAxis::Genres);
        nav.sync_preferences(WorldAxis::Genres, WorldStyle::Gallery);
        nav.sync_preferences(WorldAxis::Systems, WorldStyle::Panorama);
        assert_eq!(nav.style(), WorldStyle::Panorama);
        assert_eq!(*nav.position(tab), 7);
        nav.choose_axis(tab, super::Pad::Down);
        assert_eq!(*nav.position(tab), 2);
    }

    #[test]
    fn two_worlds_tabs_keep_their_axis_and_cursor_across_repeated_input() {
        use super::Pad;
        let mut nav = Nav::default();
        *nav.position(0) = 19;
        for _ in 0..6 {
            nav.choose_axis(1, Pad::Down);
        }
        *nav.position(1) = 2;
        assert_eq!(nav.axis(1), WorldAxis::Genres);
        assert_eq!(nav.axis(0), WorldAxis::Systems);
        assert_eq!(*nav.position(0), 19);
        nav.choose_axis(1, Pad::LT);
        assert_eq!(nav.axis(1), WorldAxis::Systems);
        nav.choose_axis(1, Pad::RT);
        assert_eq!(*nav.position(1), 2);
    }

    #[test]
    fn a_world_keeps_its_scope_across_pages_but_expires_if_the_tab_changes() {
        use heronite_data::console_theme::TabSpec;
        let tab = TabSpec::new("Worlds", Layout::Worlds, "installed");
        let mut nav = Nav {
            inside: Some(World {
                tab: 0,
                base: tab.source.clone(),
                axis: WorldAxis::Genres,
                source: "genre:RPG".into(),
                name: "RPG".into(),
                page: Page::Home,
                at: 0,
                previous_search: String::new(),
                previous_tab: Box::default(),
            }),
            ..Default::default()
        };
        assert_eq!(nav.layout(), Layout::Shelves);
        assert_eq!(nav.axis(0), WorldAxis::Systems);
        nav.show_games();
        assert_eq!(nav.layout(), Layout::Grid);
        assert_eq!(nav.source(), Some("genre:RPG"));
        assert!(!nav.changed(0, std::slice::from_ref(&tab)));
        assert!(nav.changed(0, &[TabSpec { source: "all".into(), ..tab }]));
        assert!(nav.changed(0, &[]));
    }

    #[test]
    fn leaving_with_view_all_still_open_restores_the_picker_and_its_original_search() {
        use super::super::filters::{Results, Scope};
        use super::{ConsoleUi, TabSpec};
        let mut console = ConsoleUi::default();
        console.tab_navs.push(Default::default());
        console.kept_filters.sort = 0;
        console.kept_filters.favourites = true;
        console.kept_filters.show = 2;
        let mut tab = TabSpec::new("Worlds", Layout::Worlds, "all");
        let filters = group_filter(WorldAxis::Genres, "Adventure", console.world_filters(&tab));
        assert_eq!(filters.sort, 0, "the A–Z preference applies to the second picker");
        assert_eq!(filters.show, 0);
        assert!(!filters.favourites);
        tab.sort = Some(heronite_data::SortMode::RecentActivity);
        let filters = group_filter(WorldAxis::Genres, "Adventure", console.world_filters(&tab));
        assert_eq!(super::layouts::SORT[filters.sort].0, heronite_data::SortMode::RecentActivity);
        assert_eq!(filters.genre.as_deref(), Some("Adventure"));
        console.tab_navs[0].grid.index = 14;
        console.worlds.inside = Some(World {
            tab: 0,
            base: "all".into(),
            axis: WorldAxis::Systems,
            source: "platform:PS2".into(),
            name: "PS2".into(),
            page: Page::Browse,
            at: 3,
            previous_search: "library".into(),
            previous_tab: Box::new(std::mem::take(&mut console.tab_navs[0])),
        });
        console.worlds.show_games();
        assert_eq!(console.worlds.inside.as_ref().unwrap().page, Page::Selection, "Back must return to Browse");
        console.tab_navs[0].grid.filters = filters;
        console.results = Some(Results::Scoped {
            origin: TabSpec::new("Worlds", Layout::Worlds, "all"),
            scope: Scope::Shelf,
            previous_search: "in-world".into(),
            previous_grid: Box::new(std::mem::take(&mut console.tab_navs[0].grid)),
        });
        assert!(!console.follows_tab_sort(0));
        console.search = "on the shelf".into();
        console.exit_world();
        assert!(!console.worlds.open());
        assert!(console.results.is_none());
        assert_eq!(console.search, "library");
        assert_eq!(console.tab_navs[0].grid.index, 14);
        assert_eq!(console.tab_navs[0].grid.filters.genre, None);
    }

    #[test]
    fn regrouping_the_systems_leaves_the_open_world_and_forgets_the_place_among_them() {
        use super::{ConsoleUi, TabSpec};
        let mut console = ConsoleUi::default();
        console.tab_navs.push(Default::default());
        *console.worlds.position(0) = 3;
        console.worlds.choose_axis(0, super::Pad::Down);
        *console.worlds.position(0) = 2;
        console.tab_navs[0].grid.index = 14;
        console.worlds.inside = Some(World {
            tab: 0,
            base: TabSpec::new("Worlds", Layout::Worlds, "all").source,
            axis: WorldAxis::Systems,
            source: "platform:Linux".into(),
            name: "Linux".into(),
            page: Page::Games,
            at: 0,
            previous_search: String::new(),
            previous_tab: Box::new(std::mem::take(&mut console.tab_navs[0])),
        });
        console.systems_regrouped();
        assert!(!console.worlds.open());
        assert_eq!(console.tab_navs[0].grid.index, 14);
        assert_eq!(*console.worlds.position(0), 2, "the genres did not change");
        console.worlds.choose_axis(0, super::Pad::Up);
        assert_eq!(*console.worlds.position(0), 0);
    }

    #[test]
    fn a_world_loops_between_its_own_three_pages() {
        let home = Page::Home;
        assert_eq!(home.step(-1), Page::Browse);
        assert_eq!(home.step(1).layout(), Layout::Grid);
        assert_eq!(home.step(1).step(1).step(1), home);
        assert_eq!(Page::Selection.step(-1), home);
        assert_eq!(Page::Selection.step(1), Page::Browse);
    }

    #[test]
    fn the_second_axis_becomes_a_regular_removable_filter() {
        let genre = group_filter(other(WorldAxis::Systems), "Action: RPG", Default::default());
        assert_eq!(genre.genre.as_deref(), Some("Action: RPG"));
        assert_eq!(genre.shelf_pick, Some(Pick::Genre));
        assert_eq!(genre.system, None);
        let console = group_filter(other(WorldAxis::Genres), "Super Nintendo", Default::default());
        assert_eq!(console.system.as_deref(), Some("Super Nintendo"));
        assert_eq!(console.genre, None);
    }
}
