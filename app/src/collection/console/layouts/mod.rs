mod carousel;
mod cinema;
mod dashboard;
mod grid;
mod shelves;
mod spotlight;
mod wheel;
mod xbox;

use std::ops::RangeInclusive;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{GridPanel, HintStyle, Hints, KeptFilters, Layout, TabBar, TabSpec};
use heronite_data::organize::{sort_series_release, Organize};
use heronite_data::CollectionGame;
use heronite_i18n::tr;

pub(super) use grid::{category_options, status_options, Filters, Nav as GridNav, SHOW, SORT};
pub(super) use spotlight::{Host as SpotHost, Nav as SpotNav};

use super::super::CollectionView;
use super::backdrop::Scrim;
use super::filters::{Results, Scope};
use super::sources::{keys, Shelf};
use crate::console::kit::{self, u};
use crate::console::motion::{Axis, Glide, Goal};
use crate::console::order::{main_sort, sort_games};
use crate::console::pointer;
use crate::console::{look, Btn, Hint, Pad};
use crate::icons::Icon;

/// Focus of one tab in every layout.
#[derive(Default)]
pub(crate) struct TabNav {
    pub shelves: ShelfNav,
    pub spotlight: spotlight::Nav,
    pub cinema: cinema::Nav,
    pub dashboard: dashboard::Nav,
    pub grid: grid::Nav,
    pub wheel: wheel::Nav,
    pub carousel: carousel::Nav,
    pub xbox: xbox::Nav,
    /// Move the focus with the selected game when its row is sorted.
    pub row_focus: Option<SharedString>,
}

impl TabNav {
    pub(super) fn can_sort_row(&self, layout: Layout) -> bool {
        match layout {
            Layout::Carousel => true,
            Layout::Cinema => self.cinema.on_row(),
            Layout::Spotlight => self.spotlight.on_row(),
            Layout::Xbox => self.xbox.on_row(),
            _ => false,
        }
    }

    fn sorted_position(&mut self, games: &[SharedString], index: usize) -> Option<usize> {
        let key = self.row_focus.take()?;
        // "My games" and "All games" use the first game's art but stay at the end.
        games.get(index)?;
        games.iter().position(|k| *k == key)
    }
}

/// The background shading a layout wants under it.
pub(super) fn scrim(layout: Layout) -> Scrim {
    match layout {
        Layout::Shelves => Scrim::Classic,
        Layout::Spotlight => Scrim::Home,
        Layout::Xbox => Scrim::Spot,
        Layout::Cinema => Scrim::Cinema,
        Layout::Carousel => Scrim::Carousel,
        Layout::Dashboard | Layout::Wheel => Scrim::Full,
        Layout::Worlds => Scrim::Cinema,
        // The game panel sits over the art: evenly dark, like the lists.
        Layout::Grid if look::theme().layouts.grid_panel == GridPanel::Right => Scrim::Full,
        Layout::Grid => Scrim::Library,
    }
}

pub(super) fn hints_float(layout: Layout) -> bool {
    let hints = look::theme().controls.hints;
    // Cinema's bar floats over the art whether it fades or stays.
    (layout == Layout::Spotlight && hints == Hints::Auto) || (layout == Layout::Cinema && hints != Hints::Off)
}

/// `i` moved by `delta` in `0..n`, going round when `wrap`.
pub(crate) fn step(i: usize, n: usize, delta: isize, wrap: bool) -> usize {
    if n == 0 {
        return 0;
    }
    let j = i as isize + delta;
    if wrap {
        j.rem_euclid(n as isize) as usize
    } else {
        j.clamp(0, n as isize - 1) as usize
    }
}

impl CollectionView {
    /// The focus state of tab `tab` (created on first use).
    pub(super) fn tab_nav(&mut self, tab: usize) -> &mut TabNav {
        let follows_tab = self.console.follows_tab_sort(tab);
        let theme = look::theme();
        let kept = &self.console.kept_filters;
        let navs = &mut self.console.tab_navs;
        if navs.len() <= tab {
            let grids = theme.tabs.iter().any(|t| t.layout == Layout::Grid);
            let carousels = theme.tabs.iter().any(|t| t.layout == Layout::Carousel);
            let pill_show = if !grids && carousels { carousel::show_for(carousel::Nav::from_kept(kept).filter()) } else { None };
            // Grids and carousels start with the filters kept from last time.
            while navs.len() <= tab {
                let mut nav = TabNav::default();
                nav.grid.filters = Filters::from_kept(kept);
                if let Some((show, favourites)) = pill_show.filter(|_| navs.len() >= theme.tabs.len()) {
                    (nav.grid.filters.show, nav.grid.filters.favourites) = (show, favourites);
                }
                nav.carousel = carousel::Nav::from_kept(kept);
                navs.push(nav);
            }
        }
        let nav = &mut navs[tab];
        if follows_tab && nav.grid.filters.sync_tab_sort(theme.tabs.get(tab), kept) {
            nav.grid.index = 0;
            nav.grid.restart = true;
            nav.wheel.restart_list();
        }
        nav
    }

    pub(super) fn keep_grid_filters(&mut self, tab: usize, before: (usize, bool)) {
        if self.viewing_scoped_grid() || self.console.worlds.open() {
            return;
        }
        let f = self.tab_nav(tab).grid.filters.clone();
        let pill = if (f.show, f.favourites) != before && tab >= look::theme().tabs.len() {
            let (i, spec) = self.console_tab_spec();
            (spec.layout == Layout::Carousel).then(|| carousel::pill_for(f.show, f.favourites).map(|p| (i, spec, p))).flatten()
        } else {
            None
        };
        if let Some((i, spec, p)) = &pill {
            self.move_carousel_pill(*i, spec, *p);
        }
        let pill = pill.map(|(_, _, p)| p);
        self.keep_console_filters(|k| {
            f.keep_in(k);
            if let Some(pill) = pill {
                k.carousel = pill;
            }
        });
    }

    /// Changes the kept filters (in memory and in `console.json`).
    pub(super) fn keep_console_filters(&mut self, change: impl FnOnce(&mut KeptFilters)) {
        change(&mut self.console.kept_filters);
        crate::console::themes::remember_filters(&self.app_paths, self.console.kept_filters.clone());
    }

    pub(super) fn render_layout(&mut self, tab: usize, spec: &TabSpec, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.lib.is_none() {
            return kit::empty(Icon::GridView, tr!("Loading your library\u{2026}"), "").into_any_element();
        }
        match spec.layout {
            Layout::Shelves => self.render_shelves(tab, spec, window, cx),
            Layout::Spotlight => self.render_spotlight(tab, spec, window, cx),
            Layout::Cinema => self.render_cinema(tab, spec, window, cx),
            Layout::Dashboard => self.render_dashboard(tab, spec, window, cx),
            Layout::Grid => self.render_grid(tab, spec, window, cx),
            Layout::Wheel => self.render_wheel(tab, spec, window, cx),
            Layout::Carousel => self.render_carousel(tab, spec, window, cx),
            Layout::Xbox => self.render_xbox(tab, spec, window, cx),
            Layout::Worlds => self.render_world_picker(spec, window, cx),
        }
    }

    /// `false` lets the shell use the press (LB / RB switch tabs, B opens the menu).
    pub(super) fn layout_pad(&mut self, tab: usize, spec: &TabSpec, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match spec.layout {
            Layout::Shelves => self.shelf_pad(tab, spec, pad, window, cx, |n| &mut n.shelves),
            Layout::Spotlight => self.spotlight_pad(tab, spec, pad, window, cx),
            Layout::Cinema => self.cinema_pad(tab, spec, pad, window, cx),
            Layout::Dashboard => self.dashboard_pad(tab, spec, pad, window, cx),
            Layout::Grid => self.grid_pad(tab, spec, pad, window, cx),
            Layout::Wheel => self.wheel_pad(tab, spec, pad, window, cx),
            Layout::Carousel => self.carousel_pad(tab, spec, pad, window, cx),
            Layout::Xbox => self.xbox_pad(tab, spec, pad, window, cx),
            Layout::Worlds => self.world_pad(spec, pad, window, cx),
        }
    }

    pub(super) fn layout_tabs(&self, names: &[SharedString], active: usize, room: f32) -> Div {
        let lift = self.spotlight_lift();
        if lift.is_none() && !look::theme().uses(Layout::Cinema) {
            return kit::tabs_within(names, active, room);
        }
        // The same centred pill for Spotlight and Cinema, keeping the
        // current tab visible even with a system or genre per tab.
        let (first, last) = cinema_tab_window(names, active, kit::vw(), self.console_status_width());
        let idle = if lift.is_some() { crate::theme::text_muted().into() } else { kit::ink(0.72) };
        spotlight::spotlight_tabs_in(&names[first..last], active - first, lift.unwrap_or(0.), idle, (first, names.len() - last))
    }

    pub(super) fn layout_hint_side(&self, window: &Window) -> Option<f32> {
        (self.console_shown_tab().1.layout == Layout::Cinema).then(|| cinema::side(body_width(window)))
    }

    pub(super) fn layout_clock(&self) -> Div {
        match self.spotlight_lift() {
            Some(lift) => spotlight::spotlight_clock(lift),
            // A Carousel with its filters in the bar, and Cinema: the larger one too.
            None if self.top_filter_tab().is_some() || look::theme().tabs.iter().any(|t| t.layout == Layout::Cinema) => {
                spotlight::spotlight_clock(0.)
            }
            None => kit::clock(),
        }
    }

    fn top_filter_tab(&self) -> Option<usize> {
        let (tab, spec) = self.console_shown_tab();
        (spec.layout == Layout::Carousel && self.console.results.is_none() && self.carousel_pills_in_bar()).then_some(tab)
    }

    pub(super) fn layout_top_filters(&self, room: Option<f32>) -> Option<Div> {
        self.top_filter_tab().map(|tab| self.carousel_bar_pills(tab, room))
    }

    pub(super) fn layout_wheel_row(&self) -> bool {
        let (tab, spec) = self.console_shown_tab();
        match spec.layout {
            Layout::Carousel | Layout::Worlds => true,
            Layout::Spotlight => self.console.tab_navs.get(tab).is_none_or(|n| n.spotlight.on_row()),
            Layout::Cinema => self.console.tab_navs.get(tab).is_none_or(|n| n.cinema.on_row()),
            _ => false,
        }
    }

    /// Whether the tabs, the name of the one shown or a Carousel's filters are in the middle of the top bar.
    pub(super) fn tabs_centred(&self) -> bool {
        let theme = look::theme();
        if self.top_filter_tab().is_some() {
            return true;
        }
        match theme.interface.tab_bar {
            TabBar::Title => true,
            TabBar::Top => {
                theme.tabs.len() > 1 && (self.spotlight_lift().is_some() || theme.tabs.iter().any(|t| t.layout == Layout::Cinema))
            }
            _ => false,
        }
    }

    /// How far the page of the Spotlight tab on screen has risen (`None` for other layouts).
    pub(super) fn spotlight_lift(&self) -> Option<f32> {
        let (tab, spec) = self.console_shown_tab();
        (spec.layout == Layout::Spotlight).then(|| self.console.tab_navs.get(tab).map_or(0., |n| n.spotlight.lift()))
    }

    pub(super) fn layout_hints(&self, tab: usize, spec: &TabSpec) -> Vec<Hint> {
        let mut hints = match spec.layout {
            Layout::Shelves => self.shelves_hints(tab, spec),
            Layout::Cinema => self.cinema_hints(tab, spec),
            Layout::Spotlight => self.spotlight_hints(tab, spec),
            Layout::Dashboard => self.dashboard_hints(tab, spec),
            Layout::Grid => self.grid_hints(tab, spec),
            Layout::Wheel => self.wheel_hints(tab, spec),
            Layout::Carousel => self.carousel_hints(tab, spec),
            Layout::Xbox => self.xbox_hints(tab, spec),
            Layout::Worlds => self.world_hints(),
        };
        if self.console.tab_navs.get(tab).is_some_and(|nav| nav.can_sort_row(spec.layout)) {
            if let Some(y) = hints.iter_mut().find(|hint| hint.btn == Btn::Y) {
                y.label = format!("{} · {}", y.label, tr!("Sort")).into();
            }
        }
        hints
    }
}

fn shelf_click(si: usize, cols: &[usize], i: usize, c: usize) -> Vec<Pad> {
    let mut pads = pointer::along(si, i, Pad::Up, Pad::Down);
    pads.extend(pointer::along(cols.get(i).copied().unwrap_or(0), c, Pad::Left, Pad::Right));
    pointer::focus_or_activate(pads)
}

/// What a layout shows when the tab has no games.
fn no_games() -> AnyElement {
    kit::empty(Icon::GridView, tr!("No games yet"), tr!("Add a game from the menu (\u{2630}).")).into_any_element()
}

fn in_sight(scroll: Pixels, step: f32, view: Pixels) -> RangeInclusive<usize> {
    let step = f32::from(u(step));
    let first = (-f32::from(scroll) / step).floor().max(0.) as usize;
    first..=first + (f32::from(view) / step).ceil() as usize + 1
}

/// Whether item `i` of a row loads its picture: in sight (`seen`) or near the focus.
fn loads(seen: &RangeInclusive<usize>, i: usize, focus: usize) -> bool {
    seen.contains(&i) || i.abs_diff(focus) <= 2
}

/// The bar's end without the status icons: its margin, the clock, and the space around them.
const CINEMA_CLOCK_W: f32 = 46. + 180.;
const CINEMA_TABS_CLEAR: f32 = 48.;

fn cinema_tab_window(names: &[SharedString], active: usize, vw: f32, status_w: f32) -> (usize, usize) {
    let room = vw - 2. * (CINEMA_CLOCK_W + status_w + CINEMA_TABS_CLEAR) - 2. * 40.;
    let widths: Vec<f32> = names.iter().map(|n| kit::text_w(n.chars().count(), 14.5) + 30.).collect();
    kit::fit_row(&widths, 4., active, room)
}

pub(in crate::collection::console) fn body_width(window: &Window) -> f32 {
    let rail = super::sidebar::rail_inset().map_or(0., |(_, w)| f32::from(w));
    (f32::from(crate::ui::content_size(window).width) - rail) / kit::scale()
}

/// Height of the body under the shell's top bar (and above its hint bar), design px.
pub(in crate::collection::console) fn body_height(window: &Window, hints: bool) -> f32 {
    /// Height of the shell's top bar and hint bar around the body, design px.
    const TOP_BAR: f32 = 76.;
    const HINT_BAR: f32 = 60.;
    let bar = hints && look::theme().controls.hint_style == HintStyle::Bar;
    f32::from(crate::ui::content_size(window).height) / kit::scale() - TOP_BAR - if bar { HINT_BAR } else { 0. }
}

/// The tab selects the games first. The series toggle only rearranges that
/// selection, so it never changes which games fit in the row.
pub(super) fn ordered_row(spec: &TabSpec, mut games: Vec<&CollectionGame>, kept: &KeptFilters, org: &Organize) -> Vec<SharedString> {
    let series = kept.series_in(spec);
    let limit = match spec.layout {
        Layout::Spotlight => spotlight::ROW_GAMES,
        Layout::Xbox => xbox::ROW_GAMES,
        _ => usize::MAX,
    };
    if !series || games.len() > limit {
        sort_games(&mut games, main_sort(spec), org);
        games.truncate(limit);
    }
    if series {
        sort_series_release(&mut games, org);
    }
    keys(games)
}

fn top_recent(games: &[Arc<CollectionGame>], k: usize) -> Vec<Arc<CollectionGame>> {
    let order = |a: &&Arc<CollectionGame>, b: &&Arc<CollectionGame>| {
        b.last_played.cmp(&a.last_played).then_with(|| heronite_data::organize::title_order(a, b))
    };
    let mut v: Vec<&Arc<CollectionGame>> = games.iter().collect();
    if v.len() > k {
        v.select_nth_unstable_by(k, order);
        v.truncate(k);
    }
    v.sort_by(order);
    v.into_iter().cloned().collect()
}

#[derive(Default)]
pub(crate) struct ShelfLines {
    cols: Vec<usize>,
    glides: Vec<Glide>,
}

impl ShelfLines {
    /// Room for `n` shelves.
    fn fit(&mut self, n: usize) {
        self.cols.resize(n, 0);
        while self.glides.len() < n {
            self.glides.push(Glide::new(Axis::X));
        }
    }

    /// Room for the (non-empty) `shelves`, the columns inside them.
    fn sync(&mut self, shelves: &[Shelf]) {
        self.sync_with(shelves, false);
    }

    fn sync_with(&mut self, shelves: &[Shelf], more: bool) {
        self.fit(shelves.len());
        for (col, s) in self.cols.iter_mut().zip(shelves) {
            *col = (*col).min(columns(s, more) - 1);
        }
    }
}

fn columns(shelf: &Shelf, more: bool) -> usize {
    shelf.keys().len() + usize::from(more && shelf.cut())
}

/// The focus of a layout of shelves of covers (Shelves and Cinema).
pub(crate) struct ShelfNav {
    pub shelf: usize,
    lines: ShelfLines,
    shelves: Glide,
    from: (f32, f32),
    /// Counts the moves (part of the slide's id: every move replays it).
    moves: u64,
}

impl Default for ShelfNav {
    fn default() -> Self {
        Self { shelf: 0, lines: ShelfLines::default(), shelves: Glide::new(Axis::Y), from: (1., 0.), moves: 0 }
    }
}

impl ShelfNav {
    fn sync_more(&mut self, shelves: &[Shelf]) -> (SharedString, bool) {
        self.shelf = self.shelf.min(shelves.len() - 1);
        self.lines.sync_with(shelves, true);
        let s = &shelves[self.shelf];
        let col = self.lines.cols[self.shelf];
        (s.keys()[col.min(s.keys().len() - 1)].clone(), col >= s.keys().len())
    }
}

impl CollectionView {
    fn shelf_pad(
        &mut self,
        tab: usize,
        spec: &TabSpec,
        pad: Pad,
        window: &mut Window,
        cx: &mut Context<Self>,
        nav: fn(&mut TabNav) -> &mut ShelfNav,
    ) -> bool {
        if pad == Pad::Y {
            self.open_console_filters(window, cx);
            return true;
        }
        let shelves = self.console_shelves(tab, &spec.source);
        if shelves.is_empty() {
            return false;
        }
        let (tw, _) = self.console_tile_size();
        let wrap = look::theme().nav.wrap;
        // Shelves end a cut shelf with a "View all" tile.
        let more = spec.layout == Layout::Shelves;
        let nav = nav(self.tab_nav(tab));
        nav.lines.fit(shelves.len());
        let si = nav.shelf.min(shelves.len() - 1);
        let n = columns(&shelves[si], more);
        let ci = nav.lines.cols[si].min(n - 1);
        let key = shelves[si].keys().get(ci).cloned();
        let (before, before_shelf) = (ci, si);
        match pad {
            Pad::Left | Pad::Right => nav.lines.cols[si] = step(ci, n, pad.dir(), wrap),
            Pad::Up => nav.shelf = si.saturating_sub(1),
            Pad::Down => nav.shelf = (si + 1).min(shelves.len() - 1),
            // A page along the shelf (LT / RT), ends included.
            Pad::LT | Pad::RT if more => {
                let page = ((f32::from(crate::ui::content_size(window).width) / kit::scale() / (tw + 18.)).floor() as isize - 1).max(1);
                let back = pad == Pad::LT;
                nav.lines.cols[si] = step(ci, n, if back { -page } else { page }, false);
            }
            Pad::A | Pad::X => {
                match key {
                    Some(key) => self.console_activate(key, pad, window, cx),
                    None => self.console_open_shelf(&shelves[si], window, cx),
                }
                return true;
            }
            _ => return false,
        }
        let si = nav.shelf;
        let ci = nav.lines.cols[si].min(columns(&shelves[si], more) - 1);
        if (si, ci) != (before_shelf, before) {
            nav.moves += 1;
            nav.from = match pad {
                Pad::Up => (0., -1.),
                Pad::Down => (0., 1.),
                _ => ((ci as f32 - before as f32).signum(), 0.),
            };
        }
        nav.shelves.go(Goal::Start(si));
        // +1: a shelves row leads with its SIDE spacer (see shelves.rs), so
        // tile `ci` is scroll child `ci + 1`; revealing `ci` stops one tile
        // short, leaving the last tile half off the right edge.
        nav.lines.glides[si].go(Goal::Reveal { ix: ci + 1, margin: tw * 0.6 });
        true
    }

    fn console_open_shelf(&mut self, shelf: &Shelf, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some((ext_id, surface)) = &shelf.surface {
            self.open_ext_surface_by_name(ext_id, surface, serde_json::json!({}), cx);
            return;
        }
        let Some(lib) = self.lib.as_ref() else { return };
        let filters = Filters::for_shelf(shelf, lib, &self.categories, &self.smart_groups);
        self.open_scoped_grid(self.console_tab_spec().1, Scope::Shelf, filters);
        self.console_show_filtered();
    }

    /// Opens the library: the first Grid tab, else the results grid.
    pub(super) fn console_open_library(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        let (i, _) = self.filters_target();
        if i < look::theme().tabs.len() {
            self.console.tab = i;
            self.console.tab_dir = 1.;
        } else {
            self.console.results = Some(Results::Search);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::sources::by_last_played;
    use super::{columns, ordered_row, step, Filters, KeptFilters, Layout, Organize, Shelf, ShelfLines, TabNav, TabSpec};
    use heronite_data::categories::Categories;
    use heronite_data::console_theme::SORT_SERIES_RELEASE;
    use heronite_data::smart_groups::{SmartGroup, SmartGroups};
    use heronite_data::{json_store, DataPaths, Library};
    use serde_json::json;

    fn shelf(shown: usize, total: usize) -> Shelf {
        Shelf {
            title: "s".into(),
            all: (0..total).map(|i| i.to_string().into()).collect(),
            limit: shown,
            kind: "installed".into(),
            surface: None,
        }
    }

    #[test]
    fn spotlight_and_series_x_rank_all_games_before_cutting_the_row() {
        use heronite_data::organize::GameExtras;
        use heronite_data::SortMode;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let games: Vec<_> =
            (0..41).map(|i| serde_json::json!({"runner":"sideload","app_name":i.to_string(),"title":format!("Game {i}")})).collect();
        json_store::write(&paths.sideload_library(), &serde_json::json!({"games":games})).unwrap();
        let mut lib = Library::load(&paths).unwrap();
        for g in &mut lib.games {
            if g.app_name != "40" {
                let day = if g.app_name == "8" { 5 } else { 1 };
                Arc::make_mut(g).last_played = Some(format!("2026-12-{day:02}T12:00:00Z"));
            }
        }
        let mut extras = GameExtras::default();
        extras.added.insert("sideload_40".into(), "2026-12-10".into());
        let org = Organize { extras: Some(&extras), ..Default::default() };
        for (layout, limit) in [(Layout::Spotlight, 40), (Layout::Xbox, 12)] {
            let mut tab = TabSpec::new("Home", layout, "all");
            let mut kept = KeptFilters::default();
            let games = || lib.games.iter().map(Arc::as_ref).collect();
            let played = ordered_row(&tab, games(), &kept, &org);
            assert_eq!(played[0].as_ref(), "sideload_8");
            assert!(!played.iter().any(|key| key.as_ref() == "sideload_40"));
            tab.sort = Some(SortMode::RecentActivity);
            let activity = ordered_row(&tab, games(), &kept, &org);
            assert_eq!(activity.len(), limit);
            assert_eq!(activity[0].as_ref(), "sideload_40");
            assert_eq!(activity[1].as_ref(), "sideload_8");
            assert_eq!(activity[2].as_ref(), "sideload_0");

            kept.set_series_in(&tab, true);
            let by_series = ordered_row(&tab, games(), &kept, &org);
            assert_ne!(by_series, activity);
            assert_eq!(by_series.len(), activity.len());
            assert!(activity.iter().all(|key| by_series.contains(key)));
            kept.set_series_in(&tab, false);
            assert_eq!(ordered_row(&tab, games(), &kept, &org), activity);
        }
    }

    #[test]
    fn series_on_a_main_row_retains_its_games_focus_and_default_order() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let names = ["Hollow", "Xenon", "Tide", "Valley", "The Witness", "Berry", "Thronebreaker"];
        let games = names.map(|name| json!({"runner":"sideload", "app_name":name, "title":name, "install":{}}));
        json_store::write(&paths.sideload_library(), &json!({"games":games})).unwrap();
        json_store::write(
            &paths.metadata(),
            &json!({"games":{
                "sideload:Thronebreaker":{"runner":"sideload","appName":"Thronebreaker","series":"The Witcher","releaseDate":"2018"},
                "sideload:Berry":{"runner":"sideload","appName":"Berry","series":"THÉ WITCHER","releaseDate":"2019"},
                "sideload:Hollow":{"runner":"sideload","appName":"Hollow","series":"The Witcher"}
            }}),
        )
        .unwrap();
        let lib = Library::load(&paths).unwrap();
        let games = names.map(|n| lib.get(&format!("sideload_{n}")).unwrap().as_ref());
        let mut kept = KeptFilters { sort: SORT_SERIES_RELEASE, ..Default::default() };
        let mut nav = TabNav::default();
        for &layout in Layout::ALL {
            let row = matches!(layout, Layout::Cinema | Layout::Carousel | Layout::Xbox | Layout::Spotlight);
            assert_eq!(nav.can_sort_row(layout), row);
            if !row {
                continue;
            }
            let spec = TabSpec::new("Browse", layout, "genre:Quest");
            let order = |k: &KeptFilters| ordered_row(&spec, games.to_vec(), k, &Organize::default());
            let before = order(&kept);
            kept.set_series_in(&spec, true);
            let sorted = order(&kept);
            assert_eq!(sorted, [2, 3, 6, 5, 0, 4, 1].map(|i| games[i].key.as_str()));
            nav.row_focus = Some("sideload_Hollow".into());
            assert_eq!(nav.sorted_position(&sorted, 0), Some(4));
            nav.row_focus = Some(sorted[0].clone());
            assert_eq!(nav.sorted_position(&sorted, sorted.len()), None);
            kept.set_series_in(&spec, false);
            assert_eq!(order(&kept), before);
        }
    }

    #[test]
    fn recent_rows_choose_members_before_series_sort_and_leave_home_in_last_played_order() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let mut times = json!({});
        let games: Vec<_> = (1..=31)
            .map(|i| {
                let name = format!("Game {i}");
                times[&name] = json!({"lastPlayed": format!("2026-08-{i:02}T12:00:00Z")});
                json!({"runner":"sideload", "app_name":name, "title":name, "is_installed":true, "install":{}})
            })
            .collect();
        json_store::write(&paths.sideload_library(), &json!({"games":games})).unwrap();
        json_store::write(&paths.timestamps(), &times).unwrap();
        let lib = Library::load(&paths).unwrap();
        let mut kept = KeptFilters { sort: SORT_SERIES_RELEASE, ..Default::default() };
        let cinema = TabSpec::new("Cinema", Layout::Cinema, "all");
        let xbox = TabSpec::new("Xbox", Layout::Xbox, "all");
        let games: Vec<_> = lib.games.iter().filter(|g| g.installed).map(|g| g.as_ref()).collect();
        let home = Shelf { all: super::keys(by_last_played(games.clone())).into(), ..shelf(20, 31) };
        let keys = |range: std::ops::RangeInclusive<i32>| range.map(|n| format!("sideload_Game {n}")).collect::<Vec<_>>();
        let most_recent: Vec<_> = keys(12..=31).into_iter().rev().collect();
        assert_eq!(home.keys(), most_recent);
        let org = Organize::default();
        assert_eq!(ordered_row(&cinema, games.clone(), &kept, &org), &*home.all);
        assert_eq!(ordered_row(&xbox, games.clone(), &kept, &org), keys(20..=31).into_iter().rev().collect::<Vec<_>>());
        kept.set_series_in(&xbox, true);
        assert_eq!(ordered_row(&xbox, games.clone(), &kept, &org), keys(20..=31));
        assert_eq!(ordered_row(&cinema, games.clone(), &kept, &org), &*home.all);
        let mut carousel = TabSpec::new("Carousel", Layout::Carousel, "all");
        assert_eq!(ordered_row(&carousel, games.clone(), &kept, &org), keys(1..=31));
        carousel.sort = Some(heronite_data::SortMode::LastPlayed);
        assert_eq!(ordered_row(&carousel, games.clone(), &kept, &org), &*home.all);
        kept.set_series_in(&cinema, true);
        assert_eq!(ordered_row(&cinema, games, &kept, &org), keys(1..=31));
        assert_eq!(home.keys(), most_recent);
        let f = Filters::for_shelf(&home, &lib, &Categories::default(), &SmartGroups::default());
        assert_eq!(f.sort, heronite_data::console_theme::SORT_LAST_PLAYED);
    }

    #[test]
    fn view_all_preselects_editable_filters_by_value_and_status_slug() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        heronite_data::json_store::write(
            &paths.store_config(),
            &serde_json::json!({
                "games":{"customCategories":{"Solo":[],"Weekend":[]}}
            }),
        )
        .unwrap();
        let cats = Categories::load(&paths);
        let smart = SmartGroups { groups: vec![SmartGroup::new("s1", "New", Default::default())] };
        let mut lib = Library::load(&paths).unwrap();
        let i = lib.statuses.iter().position(|s| s.slug == "playing").unwrap();
        lib.statuses[i].id = "custom-id".into();
        let filter = |kind: &str| Filters::for_shelf(&Shelf { kind: kind.to_owned().into(), ..shelf(1, 2) }, &lib, &cats, &smart);
        assert_eq!(filter("installed").show, 1);
        assert!(filter("favourites").favourites);
        assert_eq!(filter("status:playing").status, i + 1);
        assert_eq!(filter("status:custom-id").status, i + 1);
        assert!(filter("status:removed").shelf.is_some());
        assert_eq!(filter("smart:s1").group, 1);
        assert_eq!(filter("category:Weekend").category, 2);
        assert_eq!(filter("store:Epic").store.as_deref(), Some("Epic"));
        assert_eq!(filter("genre:Action: RPG").genre.as_deref(), Some("Action: RPG"));
        assert_eq!(filter("platform:PlayStation 2").system.as_deref(), Some("PlayStation 2"));
    }

    #[test]
    fn computed_shelves_keep_their_order_title_and_full_membership_until_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::load(&DataPaths::at(dir.path())).unwrap();
        for (kind, sort) in [
            ("added", 3),
            ("recent", 1),
            ("forgotten", 1),
            ("random", super::SORT.len()),
            ("backlog-short", super::SORT.len()),
            ("ext:demo.list", super::SORT.len()),
        ] {
            let row = Shelf { kind: kind.into(), title: "My shelf".into(), ..shelf(2, 6) };
            assert_eq!(row.keys().len(), 2);
            assert_eq!(row.all.len(), 6);
            let mut f = Filters::for_shelf(&row, &lib, &Categories::default(), &SmartGroups::default());
            assert_eq!(f.shelf, Some((row.kind, row.title)));
            assert_eq!(f.shelf_sort(), Some(sort));
            assert_eq!(f.sort, sort);
            f.clear_shelf();
            assert!(f.shelf.is_none());
            assert!(f.sort < super::SORT.len());
        }
    }

    #[test]
    fn long_tab_bars_keep_the_active_tab_inside_the_window() {
        let names: Vec<_> = (0..42).map(|i| gpui_kit::SharedString::from(format!("PlayStation {i}"))).collect();
        for active in 0..names.len() {
            for w in [640., 900., 1280., 1920.] {
                let (first, end) = super::cinema_tab_window(&names, active, w, 82.);
                assert!((first..end).contains(&active));
                assert!(end <= names.len() && end - first < names.len());
            }
        }
    }

    #[test]
    fn a_cut_shelf_ends_with_view_all() {
        assert_eq!(columns(&shelf(20, 28), true), 21);
        assert_eq!(columns(&shelf(20, 28), false), 20);
        assert_eq!(columns(&shelf(5, 5), true), 5);
        let mut lines = ShelfLines::default();
        lines.sync_with(&[shelf(20, 28)], true);
        lines.cols[0] = 20;
        lines.sync_with(&[shelf(20, 28)], true);
        assert_eq!(lines.cols[0], 20);
        lines.sync_with(&[shelf(20, 20)], true);
        assert_eq!(lines.cols[0], 19);
    }

    #[test]
    fn a_click_on_a_shelf_goes_there_then_opens() {
        use super::shelf_click;
        use crate::console::Pad;
        let cols = [2, 0, 5];
        assert_eq!(shelf_click(0, &cols, 0, 2), [Pad::A]);
        assert_eq!(shelf_click(0, &cols, 0, 4), [Pad::Right, Pad::Right]);
        assert_eq!(shelf_click(0, &cols, 2, 3), [Pad::Down, Pad::Down, Pad::Left, Pad::Left]);
        assert_eq!(shelf_click(2, &cols, 1, 0), [Pad::Up]);
    }

    #[test]
    fn steps_clamp_or_wrap() {
        assert_eq!(step(0, 5, -1, false), 0);
        assert_eq!(step(0, 5, -1, true), 4);
        assert_eq!(step(4, 5, 1, true), 0);
        assert_eq!(step(2, 5, 7, false), 4);
        assert_eq!(step(0, 0, 1, true), 0);
    }
}
