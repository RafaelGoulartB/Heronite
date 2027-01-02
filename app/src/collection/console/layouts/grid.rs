use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::categories::{Categories, UNCATEGORIZED};
pub(in crate::collection::console) use heronite_data::console_theme::CONSOLE_SORTS as SORT;
use heronite_data::console_theme::{GridPanel, GridPanelArt, KeptFilters, Layout, TabSpec, TileShape, SORT_SERIES_RELEASE};
use heronite_data::smart_groups::SmartGroups;
use heronite_data::{CollectionGame, Library};
use heronite_i18n::{n_, tr};

use super::super::super::CollectionView;
use super::super::choices::Pick;
use super::super::hero::{clip, HeroSize};
use super::super::sources::Shelf;
use super::super::tile::{label_room, strip_height, COMPACT_HEADROOM};
use crate::collection::data::played_ago;
use crate::collection::view_filters::category_label;
use crate::console::kit::{self, u};
use crate::console::look;
use crate::console::motion::{self, Axis, Glide, Goal};
use crate::console::{Btn, Hint, Pad};
use crate::icons::Icon;
use crate::theme;

mod packing;
use packing::{Packing, Space};

pub(crate) const GAP: f32 = 18.;
pub(crate) const SIDE: f32 = 46.;
pub(crate) const PAD: f32 = 10.;
const BOTTOM: f32 = 24.;

pub(crate) struct Nav {
    /// Focused filter chip (`None` = the grid has the focus).
    pub toolbar: Option<usize>,
    pub index: usize,
    pub filters: Filters,
    pub scroll: Glide,
    pub reveal: bool,
    /// The filters changed: back to the top at once.
    pub restart: bool,
    pub cols: usize,
    pub(in crate::collection::console) packed: Option<Rc<Packing>>,
    /// Last vertical destination and the horizontal centre we started from.
    pub(in crate::collection::console) aim: Option<(usize, f32)>,
}

impl Default for Nav {
    fn default() -> Self {
        Self {
            toolbar: None,
            index: 0,
            filters: Filters::default(),
            scroll: Glide::new(Axis::Y),
            reveal: false,
            restart: false,
            cols: 6,
            packed: None,
            aim: None,
        }
    }
}

/// What a Grid shows (its chips and the Filters panel edit it).
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Filters {
    /// Index in [`SHOW`].
    pub show: usize,
    /// Only the favourites (on top of `show`).
    pub favourites: bool,
    /// Index in [`SORT`].
    pub sort: usize,
    /// The theme's starting order, separate from the player's live choice.
    pub(in crate::collection::console) tab_sort: Option<usize>,
    /// 0 = any, else the library's status `status - 1`.
    pub status: usize,
    /// Index in [`category_options`].
    pub category: usize,
    /// 0 = any, else the smart category `group - 1` (`CollectionView::smart_groups`).
    pub group: usize,
    pub store: Option<String>,
    pub system: Option<String>,
    pub genre: Option<String>,
    /// A computed shelf's kind and display title.
    pub shelf: Option<(SharedString, SharedString)>,
    /// Store and genre shelves use the literal source names, not the
    /// Collection's merged facets (e.g. "Epic" vs "Epic Games").
    pub(in crate::collection::console) shelf_pick: Option<Pick>,
}

impl Filters {
    pub(super) fn for_shelf(shelf: &Shelf, lib: &Library, cats: &Categories, smart: &SmartGroups) -> Self {
        let mut f = Self::default();
        let kind = shelf.kind.as_ref();
        let (field, value) = kind.split_once(':').unwrap_or((kind, ""));
        // If a library no longer has a matching status, keep the shelf's
        // membership. Falling back to index 0 would silently show every game.
        let computed = || {
            let mut f = Self { shelf: Some((shelf.kind.clone(), shelf.title.clone())), ..Default::default() };
            f.sort = f.shelf_sort().unwrap_or(f.sort);
            f
        };
        match field {
            "installed" => f.show = 1,
            "favourites" => f.favourites = true,
            "status" => {
                let mut found = lib.statuses.iter().enumerate().filter(|(_, s)| s.id == value || s.slug == value);
                let Some((i, _)) = found.next() else { return computed() };
                if found.next().is_some() {
                    return computed();
                }
                f.status = i + 1;
            }
            "category" => {
                let Some(i) = cats.names().position(|n| n == value) else { return computed() };
                f.category = i + 1;
            }
            "smart" => {
                let Some(i) = smart.groups.iter().position(|g| g.id == value) else { return computed() };
                f.group = i + 1;
            }
            "platform" => f.system = Some(value.to_owned()),
            "store" => {
                f.store = Some(value.to_owned());
                f.shelf_pick = Some(Pick::Store);
            }
            "genre" => {
                f.genre = Some(value.to_owned());
                f.shelf_pick = Some(Pick::Genre);
            }
            _ => return computed(),
        }
        f
    }

    pub(in crate::collection::console) fn shelf_sort(&self) -> Option<usize> {
        self.shelf.as_ref().map(|(kind, _)| match kind.as_ref() {
            "recent" | "forgotten" => heronite_data::console_theme::SORT_LAST_PLAYED,
            "added" => 3,
            _ => SORT.len(),
        })
    }

    pub(in crate::collection::console) fn clear_shelf(&mut self) {
        self.shelf = None;
        if self.sort == SORT.len() {
            self.sort = heronite_data::console_theme::SORT_LAST_PLAYED;
        }
    }

    pub(crate) fn category_pick(&self, category_n: usize) -> usize {
        if self.group > 0 {
            category_n + self.group - 1
        } else {
            self.category
        }
    }

    /// Sets the Category choice to `pick` (see [`category_pick`](Self::category_pick)).
    pub(crate) fn set_category_pick(&mut self, pick: usize, category_n: usize) {
        if pick < category_n {
            (self.category, self.group) = (pick, 0);
        } else {
            (self.category, self.group) = (0, pick - category_n + 1);
        }
    }

    /// Puts the part kept for the next time console mode starts in `k`.
    pub(crate) fn keep_in(&self, k: &mut KeptFilters) {
        (k.show, k.favourites) = (self.show, self.favourites);
        if self.tab_sort.is_none() {
            k.sort = self.sort;
        }
    }

    /// Apply a new tab default once. A subsequent choice in Filters stays
    /// local to this tab, even while the user edits other theme settings.
    pub(in crate::collection::console) fn sync_tab_sort(&mut self, tab: Option<&TabSpec>, kept: &KeptFilters) -> bool {
        let sort = tab
            .filter(|t| matches!(t.layout, Layout::Grid | Layout::Wheel | Layout::Worlds))
            .and_then(|t| t.sort)
            .and_then(|mode| SORT.iter().position(|(m, _)| *m == mode));
        if self.tab_sort == sort {
            return false;
        }
        self.tab_sort = sort;
        self.sort = sort.unwrap_or_else(|| Self::from_kept(kept).sort);
        true
    }

    pub(crate) fn from_kept(k: &KeptFilters) -> Self {
        let pick = |v: usize, n: usize| if v < n { v } else { 0 };
        Self { show: pick(k.show, SHOW.len()), sort: pick(k.sort, SORT.len()), favourites: k.favourites, ..Self::default() }
    }
}

impl Default for Filters {
    /// Every game, the one played last first.
    fn default() -> Self {
        Self {
            show: 0,
            favourites: false,
            sort: heronite_data::console_theme::SORT_LAST_PLAYED,
            tab_sort: None,
            status: 0,
            category: 0,
            group: 0,
            store: None,
            system: None,
            genre: None,
            shelf: None,
            shelf_pick: None,
        }
    }
}

pub(crate) const SHOW: [&str; 3] = [n_!("All games"), n_!("Installed"), n_!("Not installed")];
const SHOW_STEPS: [(usize, bool); 4] = [(0, false), (1, false), (0, true), (2, false)];
/// A chip of the filter bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Chip {
    Shelf,
    Show,
    Sort,
    Status,
    Category,
    More,
    Search,
}

impl Chip {
    /// The chips of the bar over `f`.
    fn all(f: &Filters) -> Vec<Chip> {
        let mut v = Vec::new();
        if f.shelf.is_some() {
            v.push(Chip::Shelf);
        }
        // Keep Show in place while A cycles back to All. The next A should
        // change Show again rather than clear the shelf.
        v.extend([Chip::Show, Chip::Sort, Chip::Status, Chip::Category]);
        if f.store.is_some() || f.system.is_some() || f.genre.is_some() {
            v.push(Chip::More);
        }
        v.push(Chip::Search);
        v
    }
}

pub(crate) fn category_options(cats: &Categories) -> Vec<Option<String>> {
    let mut v = vec![None];
    if !cats.is_empty() {
        v.extend(cats.names().map(|n| Some(n.to_string())));
        v.push(Some(UNCATEGORIZED.to_string()));
    }
    v
}

pub(crate) fn status_options(lib: &Library) -> Vec<SharedString> {
    std::iter::once(SharedString::from(tr!("Any status")))
        .chain(lib.statuses.iter().map(|s| SharedString::from(heronite_data::status::status_label(&s.name).to_string())))
        .collect()
}

impl Nav {
    fn row(&self) -> usize {
        self.packed.as_ref().and_then(|p| p.cells.get(self.index)).map_or(self.index / self.cols.max(1), |c| c.row)
    }

    fn set_rows(&mut self, cols: usize, packed: Option<Rc<Packing>>, count: usize, tile_height: f32) {
        let old_row = self.row();
        let previous = std::mem::replace(&mut self.packed, packed);
        self.cols = cols;
        self.index = self.index.min(count.saturating_sub(1));
        let restart = std::mem::take(&mut self.restart);
        if restart || count == 0 || self.packed.is_none() || self.toolbar.is_some() || self.aim.is_some_and(|(at, _)| at != self.index) {
            self.aim = None;
        }
        if restart {
            self.scroll.reset();
        }
        if count == 0 {
            return;
        }
        let row = self.row();
        let height = self.packed.as_ref().map_or(tile_height, |p| p.space.height);
        let goal = Goal::Reveal { ix: row, margin: height * 0.35 };
        let snap = match (previous.as_ref(), self.packed.as_ref()) {
            (None, None) => false,
            (Some(old), Some(new)) if Rc::ptr_eq(old, new) => false,
            (Some(old), Some(new)) if !restart => {
                let handle = self.scroll.handle();
                let offset = -f32::from(handle.offset().y);
                let view = f32::from(handle.bounds().size.height);
                let pitch = f32::from(u(new.space.line_height()));
                if let Some(top) = new.anchored_offset(old, self.index, offset, view, pitch, u(BOTTOM).into()) {
                    self.scroll.repack(top, goal);
                    // An explicit move with motion off must also wait for the new bounds.
                    self.reveal && !motion::on()
                } else {
                    self.aim = None;
                    old.space != new.space || old_row != row
                }
            }
            _ => !restart,
        };
        if snap {
            self.scroll.after_layout(goal);
        } else if self.reveal {
            self.scroll.go(goal);
        }
        self.reveal = false;
    }

    /// `group`: the name of the smart category picked, shown in the Category chip.
    fn chips(&self, lib: &Library, cats: &Categories, search: &str, group: Option<&str>) -> Vec<(Chip, SharedString, SharedString)> {
        let f = &self.filters;
        let status = status_options(lib);
        let category = match (group, category_options(cats).get(f.category).cloned().flatten()) {
            (Some(name), _) => name.to_string(),
            (None, None) => tr!("Any category").to_string(),
            (None, Some(name)) => category_label(&name),
        };
        let show = match (f.show, f.favourites) {
            (0, false) if f.shelf.is_some() => tr!("All").to_string(),
            (0, true) => tr!("Favourites").to_string(),
            (s, true) => format!("{} \u{b7} {}", heronite_i18n::tr(SHOW[s]), tr!("Favourites")),
            (s, false) => heronite_i18n::tr(SHOW[s]).to_string(),
        };
        let more: Vec<&str> = [&f.store, &f.system, &f.genre].into_iter().flatten().map(String::as_str).collect();
        let field = match (&f.store, &f.system, &f.genre) {
            (Some(_), None, None) => tr!("Store"),
            (None, Some(_), None) => tr!("System"),
            (None, None, Some(_)) => tr!("Genre"),
            _ => tr!("Filters"),
        };
        Chip::all(f)
            .into_iter()
            .map(|chip| {
                let (label, value) = match chip {
                    Chip::Shelf => (tr!("Shelves").into(), f.shelf.as_ref().unwrap().1.clone()),
                    Chip::Show => (tr!("Show").into(), show.clone().into()),
                    Chip::Sort => {
                        (tr!("Sort").into(), SORT.get(f.sort).map_or(tr!("Default order"), |(_, label)| heronite_i18n::tr(label)).into())
                    }
                    Chip::Status => (tr!("Status").into(), status.get(f.status).cloned().unwrap_or_default()),
                    Chip::Category => (tr!("Category").into(), category.clone().into()),
                    Chip::More => (field.into(), more.join(" \u{b7} ").into()),
                    Chip::Search => (tr!("Search").into(), if search.is_empty() { "\u{2014}".into() } else { search.to_string().into() }),
                };
                (chip, label, value)
            })
            .collect()
    }
}

/// Width of the rail of letters on the right edge, design px.
const RAIL: f32 = 30.;

/// The letters of the rail: `#` (digits and symbols), then A to Z.
fn rail_letters() -> impl Iterator<Item = char> {
    std::iter::once('#').chain('A'..='Z')
}

pub(super) fn game_letter(game: &CollectionGame, sort: usize) -> char {
    let name = if sort == SORT_SERIES_RELEASE { heronite_data::organize::series_sort_name(game) } else { &game.sort_key };
    letter_of(name)
}

fn letter_of(key: &str) -> char {
    let first = key.trim_start().chars().next().unwrap_or('#');
    heronite_data::fuzzy::fold(first.encode_utf8(&mut [0; 4]))
        .chars()
        .next()
        .filter(char::is_ascii_alphabetic)
        .map_or('#', |c| c.to_ascii_uppercase())
}

pub(super) fn jump_letter(letters: &[char], i: usize, forward: bool) -> usize {
    let n = letters.len();
    if n == 0 {
        return 0;
    }
    let i = i.min(n - 1);
    if forward {
        return (i + 1..n).find(|&j| letters[j] != letters[i]).unwrap_or(n - 1);
    }
    let mut j = i;
    if j > 0 && letters[j - 1] != letters[i] {
        j -= 1;
    }
    let l = letters[j];
    while j > 0 && letters[j - 1] == l {
        j -= 1;
    }
    j
}

/// Width of the game panel for a window `vw` design px wide.
fn panel_width(vw: f32) -> f32 {
    (vw * 0.31).round().min(380.)
}

/// A "label  value" line of the facts under the art.
pub(super) fn fact(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .gap(u(12.))
        .child(div().flex_none().w(u(112.)).text_color(theme::text_dim()).child(label.into()))
        .child(div().flex_1().min_w_0().truncate().text_color(theme::text_primary()).child(value.into()))
}

/// A small label over its value (the facts of the wheel's panel).
pub(super) fn fact_cell(label: impl Into<SharedString>, value: impl IntoElement) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(u(2.))
        .child(div().text_size(u(12.)).text_color(theme::text_dim()).child(label.into()))
        .child(value)
}

/// "~12 h" for HowLongToBeat's hours.
fn hours_text(hours: f64) -> String {
    let text = if hours < 10. { format!("{hours:.1}").trim_end_matches(".0").to_string() } else { format!("{hours:.0}") };
    tr!("~{hours} h", hours = text).to_string()
}

impl CollectionView {
    /// The keys the Grid of a tab shows now (also for the layouts that reuse its filters).
    pub(crate) fn grid_keys(&mut self, tab: usize, spec: &TabSpec) -> Vec<SharedString> {
        let Some(lib) = self.lib.clone() else { return Vec::new() };
        // Every copy, so a filter that only one copy of a game passes
        // ("Installed", a store's smart category) still shows that copy.
        let filters = self.tab_nav(tab).grid.filters.clone();
        let narrowing = filters.show != 0
            || filters.favourites
            || !self.console.search.trim().is_empty()
            || Pick::FILTERS.iter().any(|p| p.active(&filters));
        let games = self.grid_copies(tab, &spec.source, &filters, narrowing);
        let keys = self.filtered_keys(&filters, &games, &lib);
        self.collapse_keys(&lib, keys)
    }

    fn grid_letters(&self, tab: usize) -> bool {
        look::theme().layouts.jump_letters
            && self.console.search.is_empty()
            && self.console.tab_navs.get(tab).is_none_or(|n| matches!(n.grid.filters.sort, 0 | SORT_SERIES_RELEASE))
    }

    fn grid_packing(&self, tab: usize, keys: &[SharedString], room: f32, window: &Window) -> Option<Rc<Packing>> {
        let theme = look::theme();
        if !theme.compact_grid(tab) {
            return None;
        }
        let height = look::tile_size(TileShape::Portrait, theme.tiles.size, 1.5).1;
        let space = Space {
            room: room.max(1.),
            height,
            strips: strip_height(&theme.tiles),
            scale: kit::scale() * window.scale_factor(),
            labels: label_room(),
            viewport: crate::ui::content_size(window).height.into(),
        };
        let fronts = &self.images.fronts;
        if let Some(plan) = self.console.tab_navs.get(tab).and_then(|n| n.grid.packed.as_ref()) {
            if plan.current(keys, space, fronts.revision) {
                return Some(plan.clone());
            }
        }
        Some(Rc::new(Packing::new(keys, space, fronts.revision, |key| fronts.size(key))))
    }

    pub(super) fn render_grid(&mut self, tab: usize, spec: &TabSpec, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(lib) = self.lib.clone() else { return div().into_any_element() };
        let keys = self.grid_keys(tab, spec);
        let panel = look::theme().layouts.grid_panel == GridPanel::Right;
        let rail = self.grid_letters(tab);
        let (tw, th) = self.console_tile_size();
        let vw = super::body_width(window);
        let taken = if panel { panel_width(vw) + SIDE } else { 0. } + if rail { RAIL } else { 0. };
        let room = vw - 2. * SIDE - taken;
        let cols = (((room + GAP) / (tw + GAP)).floor() as usize).max(2);
        let packed = self.grid_packing(tab, &keys, room, window);
        let bar = self.grid_bar(tab, spec, &lib, vw);
        let nav = &mut self.tab_nav(tab).grid;
        nav.set_rows(cols, packed, keys.len(), th);
        let grid_focus = nav.toolbar.is_none();
        let index = nav.index;
        let sort = nav.filters.sort;
        let focused = keys.get(index).cloned();
        self.console_focus_game(focused.clone(), cx);

        let game = focused.as_ref().and_then(|k| lib.get(k)).cloned();
        // The focused game's name and facts over the grid, where it is in
        // the list at the right end.
        let title_line = game.as_ref().filter(|_| !panel).map(|g| {
            let facts = look::theme().hero.facts.then(|| self.console_fact_line(g, self.console_facts(g), 15.).flex_none());
            let about = div()
                .relative()
                .flex()
                .items_center()
                .gap(u(18.))
                .min_w_0()
                .child(kit::title(g.title.clone(), 28.).min_w_0().truncate())
                .children(facts);
            div()
                .flex()
                .items_center()
                .gap(u(14.))
                .h(u(44.))
                .px(u(SIDE))
                .pb(u(6.))
                .child(div().flex_1().min_w_0().overflow_hidden().child(motion::enter_from(
                    SharedString::from(format!("lib-title-{}", g.key)),
                    about,
                    240,
                    10.,
                    0.,
                    0.3,
                )))
                .child(div().flex_none().text_size(u(15.)).text_color(theme::text_muted()).child(tr!(
                    "{index} of {total}",
                    index = index + 1,
                    total = keys.len()
                )))
        });
        let body = if keys.is_empty() {
            kit::empty(Icon::FaSearch, tr!("No games match"), tr!("Change the filters above or the search (Y).")).into_any_element()
        } else {
            let revision = self.images.fronts.revision;
            let scroller = self.grid_scroller(tab, &keys, cols, grid_focus, window);
            // A hot Whole texture can give us a measurement without a load event.
            if self.images.fronts.revision != revision {
                cx.notify();
            }
            let current = game.as_ref().map_or('#', |g| game_letter(g, sort));
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(scroller.flex_1().min_w_0())
                .when(rail, |d| d.child(letter_rail(current)))
                .into_any_element()
        };
        let list = div().flex().flex_col().flex_1().min_w_0().child(div().flex_none().children(title_line)).child(body);
        let side = game.filter(|_| panel && !keys.is_empty()).map(|g| {
            let w = panel_width(super::body_width(window));
            self.grid_panel(&g, w, window)
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .child(div().flex().flex_1().min_h_0().child(list).children(side.map(|p| div().flex_none().mr(u(SIDE)).pb(u(14.)).child(p))))
            .into_any_element()
    }

    fn grid_bar(&self, tab: usize, spec: &TabSpec, lib: &Library, width: f32) -> Div {
        let nav = &self.console.tab_navs[tab].grid;
        let group = nav.filters.group.checked_sub(1).and_then(|i| self.smart_groups.groups.get(i)).map(|g| g.name.as_str());
        let chips = nav.chips(lib, &self.categories, &self.console.search, group);
        let source = ((self.viewing_scoped_grid() || self.console.worlds.open()) && spec.source != "all")
            .then(|| self.source_label(lib, &spec.source))
            .filter(|s| !s.is_empty());
        let source_w = source.as_ref().map_or(0., |s| (kit::text_w(s.chars().count(), 16.) + 72.).min(width * 0.23));
        let wide: f32 = chips
            .iter()
            .map(|(_, label, value)| kit::text_w(label.chars().count(), 14.) + kit::text_w(value.chars().count(), 16.).min(260.) + 68.)
            .sum();
        let compact = (self.viewing_scoped_grid() || self.console.worlds.open()) && wide + source_w > width - 2. * SIDE;
        let scope = source.map(|name| {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .max_w(u(width * 0.23))
                .gap(u(9.))
                .px(u(14.))
                .h(u(46.))
                .rounded(u(14.))
                .bg(kit::ink(0.13))
                .child(crate::ui::icon(kit::tab_icon(&spec.source, spec.layout), u(19.), kit::strong()))
                .child(div().min_w_0().truncate().font_weight(theme::W_BOLD).text_size(u(16.)).child(name))
        });
        div().flex().items_center().gap(u(if compact { 8. } else { 12. })).px(u(SIDE)).pb(u(16.)).children(scope).children(
            chips.into_iter().enumerate().map(|(i, (chip, label, value))| {
                let on = nav.toolbar == Some(i);
                let click = self.console_click(move |this, window, cx| {
                    this.tab_nav(tab).grid.toolbar = Some(i);
                    this.console_pad(Pad::A, window, cx);
                });
                // "Recently added" can be both the shelf and the order. On
                // a narrow screen identify the order without repeating the title.
                let repeat = chip == Chip::Sort && nav.filters.shelf.as_ref().is_some_and(|(_, title)| title == &value);
                let short_label = value.as_ref() == "—" || (repeat && !on);
                kit::row_base(on)
                    .on_mouse_down(MouseButton::Left, click)
                    .min_w_0()
                    .min_h(u(46.))
                    .px(u(if compact { 12. } else { 18. }))
                    .when(!on, |d| d.bg(kit::ink(0.07)))
                    .when(compact && matches!(chip, Chip::Shelf | Chip::Sort), |d| {
                        let icon = if chip == Chip::Sort { Icon::Sort } else { Icon::ViewList };
                        let ink = if on { theme::console_on_focus() } else { theme::text_primary() };
                        d.gap(u(7.)).child(crate::ui::icon(icon, u(17.), ink))
                    })
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(u(14.))
                                .text_color(if on { theme::console_on_focus() } else { theme::text_muted() })
                                .child(label.clone()),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .text_size(u(16.))
                            .font_weight(theme::W_BOLD)
                            .max_w(u(260.))
                            .truncate()
                            .child(if compact && short_label { label } else { value }),
                    )
            }),
        )
    }

    fn grid_scroller(&mut self, tab: usize, keys: &[SharedString], cols: usize, grid_focus: bool, window: &Window) -> Stateful<Div> {
        let (tw, th) = self.console_tile_size();
        let nav = &self.tab_nav(tab).grid;
        let packed = nav.packed.clone();
        let height = packed.as_ref().map_or(th, |p| p.space.height);
        let line_h = packed.as_ref().map_or_else(|| th + GAP + label_room(), |p| p.space.line_height());
        let index = nav.index;
        let focus_row = nav.row();
        let glide = nav.scroll.clone();
        let scroll = glide.handle().clone();
        let mut grid =
            div().id(("console-grid", tab)).flex().flex_col().overflow_y_scroll().track_scroll(&scroll).px(u(SIDE - PAD)).pb(u(BOTTOM));
        let seen = super::in_sight(scroll.offset().y, line_h, crate::ui::content_size(window).height);
        let rows = packed.as_ref().map_or_else(|| keys.len().div_ceil(cols), |p| p.rows.len());
        let top = if packed.is_some() { COMPACT_HEADROOM } else { PAD };
        for r in 0..rows {
            let near = seen.start().saturating_sub(1) <= r && r <= *seen.end();
            let visible = seen.contains(&r) || r.abs_diff(focus_row) <= 1;
            let mut line = div()
                .flex_none()
                .flex()
                .gap(u(GAP))
                .h(u(line_h))
                .px(u(PAD))
                .pt(u(top))
                .when(packed.is_some(), |line| line.items_end().pb(u(line_h - height - top)));
            if near || r.abs_diff(focus_row) <= 1 {
                let range = packed.as_ref().map_or_else(|| r * cols..((r + 1) * cols).min(keys.len()), |p| p.rows[r].clone());
                for j in range {
                    let key = &keys[j];
                    let click = self.cover_click(move |this| {
                        let nav = &mut this.tab_nav(tab).grid;
                        let moved = nav.toolbar.is_some() || nav.index != j;
                        (nav.toolbar, nav.index, nav.reveal) = (None, j, true);
                        moved
                    });
                    let on = grid_focus && j == index;
                    let tile = if let Some(p) = &packed {
                        let cell = &p.cells[j];
                        self.tile_face(key, TileShape::Portrait, (cell.w, cell.h), Some(height), on, visible, window)
                    } else {
                        self.console_tile(key, tw, th, on, visible, window)
                    }
                    .on_mouse_down(MouseButton::Left, click);
                    // The mouse over a cover moves the focus there (the grid stays still).
                    let tile = if on {
                        tile
                    } else {
                        // No reveal: the grid does not scroll under the pointer.
                        tile.on_mouse_move(self.cover_hover(move |this| {
                            let nav = &mut this.tab_nav(tab).grid;
                            let moved = nav.toolbar.is_some() || nav.index != j;
                            (nav.toolbar, nav.index) = (None, j);
                            moved
                        }))
                    };
                    line = line.child(tile);
                }
            }
            grid = grid.child(line);
        }
        grid.child(glide.driver())
    }

    fn grid_panel(&mut self, g: &CollectionGame, w: f32, window: &Window) -> AnyElement {
        let theme = look::theme();
        let key = SharedString::from(g.key.clone());
        let h = (w * 9. / 16.).round();
        let art = match theme.layouts.grid_panel_art {
            GridPanelArt::Background => self.console_wide_art(&key, w, h, 200, window),
            GridPanelArt::Wide => self
                .console_shaped_art(&key, TileShape::Landscape, w, h, 200, window)
                .src
                .map(|s| look::cover_image(s, theme.tiles.whole_covers())),
        };
        let size = HeroSize { title: 26., logo: (w, 64.), max_w: w, overview: 0 };
        let name = self.console_name(g, size, window);
        let last = self.console_last_played(g).as_deref().and_then(played_ago).unwrap_or_else(|| tr!("Never").to_string());
        let beat =
            self.wiki.hltb(&g.title, &g.game.title).map(|h| h.main_story).filter(|h| *h > 0.).map_or_else(|| "\u{2014}".into(), hours_text);
        let genre_list = g.genres();
        let genres = if genre_list.is_empty() { "\u{2014}".to_string() } else { genre_list.join(", ") };
        let overview = theme.hero.overview.then(|| self.console_overview(&g.key)).flatten();
        let panel = div()
            .relative()
            .w(u(w))
            .flex()
            .flex_col()
            .gap(u(12.))
            .child(
                div()
                    .flex_none()
                    .w(u(w))
                    .h(u(h))
                    .rounded(u(14.))
                    .overflow_hidden()
                    .bg(kit::ink(0.07))
                    .shadow(kit::shadow(0.45, 14., 30.))
                    .children(art.map(|s| s.absolute().inset_0().size_full().rounded(u(14.)))),
            )
            .child(name)
            .when(theme.hero.facts, |d| d.child(self.console_fact_line(g, self.console_facts(g), 14.).flex_wrap().gap(u(10.))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(5.))
                    .text_size(u(13.5))
                    .when(!self.console.worlds.open(), |d| d.child(fact(tr!("Last played"), last)).child(fact(tr!("Time to beat"), beat)))
                    .when(self.console.worlds.open(), |d| {
                        d.children(g.critic_score().map(|s| fact(tr!("Rating"), format!("{s:.0}"))))
                            .children(heronite_data::organize::release_year(g).map(|year| fact(tr!("Release year"), year.to_string())))
                            .children(g.developers().into_iter().next().map(|dev| fact(tr!("Developer"), dev.into_owned())))
                    })
                    .child(fact(tr!("Genre"), genres)),
            )
            .children(overview.map(|o| {
                motion::fade_in(
                    SharedString::from(format!("grid-about-{}", g.key)),
                    kit::body_text(clip(&o, 260)).text_size(u(13.5)).line_height(u(20.)).line_clamp(4),
                    260,
                )
            }));
        motion::enter_from(SharedString::from(format!("grid-panel-{}", g.key)), panel, 280, 0., 10., 0.3)
    }

    pub(super) fn grid_pad(&mut self, tab: usize, spec: &TabSpec, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(lib) = self.lib.clone() else { return false };
        let nav = &self.tab_nav(tab).grid;
        let chips = Chip::all(&nav.filters);
        let chip = nav.toolbar.map(|i| chips[i.min(chips.len() - 1)]);
        // A on Sort, Status or Category lists their values; on the Store,
        // System and Genre picked, the Filters panel.
        let pick = match chip {
            Some(Chip::Sort) => Some(Pick::Sort),
            Some(Chip::Status) => Some(Pick::Status),
            Some(Chip::Category) => Some(Pick::Category),
            _ => None,
        };
        if pad == Pad::A && chip == Some(Chip::More) {
            self.open_console_filters(window, cx);
            return true;
        }
        if let Some(pick) = pick.filter(|_| pad == Pad::A) {
            let restart = |this: &mut Self, tab: usize| {
                let nav = &mut this.tab_nav(tab).grid;
                nav.index = 0;
                nav.restart = true;
            };
            self.open_pick(pick, tab, &spec.source, restart, window, cx);
            return true;
        }
        let keys = self.grid_keys(tab, spec);
        let wrap = look::theme().nav.wrap;
        let by_letter = self.grid_letters(tab);
        let nav = &mut self.tab_nav(tab).grid;
        let cols = nav.cols.max(1);
        let before = (nav.filters.show, nav.filters.favourites);
        if let (Some(at), Some(chip)) = (nav.toolbar, chip) {
            match pad {
                Pad::Left => nav.toolbar = Some(at.min(chips.len() - 1).saturating_sub(1)),
                Pad::Right => nav.toolbar = Some((at + 1).min(chips.len() - 1)),
                Pad::Down if !keys.is_empty() => nav.toolbar = None,
                Pad::A => {
                    let f = &mut nav.filters;
                    match chip {
                        Chip::Shelf => f.clear_shelf(),
                        Chip::Show => {
                            let at = SHOW_STEPS.iter().position(|s| *s == (f.show, f.favourites)).map_or(0, |i| i + 1);
                            (f.show, f.favourites) = SHOW_STEPS[at % SHOW_STEPS.len()];
                        }
                        _ => {
                            self.console_search(window, cx);
                            return true;
                        }
                    }
                }
                Pad::X => {
                    let f = &mut nav.filters;
                    match chip {
                        Chip::Shelf => f.clear_shelf(),
                        Chip::Show => (f.show, f.favourites) = (0, false),
                        Chip::Sort => f.sort = f.tab_sort.unwrap_or(0),
                        Chip::Status => f.status = 0,
                        Chip::Category => (f.category, f.group) = (0, 0),
                        Chip::More => (f.store, f.system, f.genre, f.shelf_pick) = (None, None, None, None),
                        Chip::Search => self.console.search.clear(),
                    }
                }
                Pad::Y => {
                    self.open_console_filters(window, cx);
                    return true;
                }
                _ => return false,
            }
            if !matches!(pad, Pad::Left | Pad::Right | Pad::Down) {
                let nav = &mut self.tab_nav(tab).grid;
                // If clearing a chip removed it, keep the focus on the
                // preceding filter instead of advancing to another action.
                if !Chip::all(&nav.filters).contains(&chip) {
                    nav.toolbar = Some(at.saturating_sub(1));
                }
                nav.index = 0;
                nav.restart = true;
                self.keep_grid_filters(tab, before);
            }
            return true;
        }
        let n = keys.len();
        let i = nav.index.min(n.saturating_sub(1));
        let packed = nav.packed.as_ref().filter(|p| p.matches(&keys));
        let mut vertical = |delta: isize| {
            packed.map_or_else(
                || i.saturating_add_signed(delta * cols as isize).min(n.saturating_sub(1)),
                |p| p.vertical(i, delta, &mut nav.aim),
            )
        };
        match pad {
            Pad::Left | Pad::Right => {
                nav.aim = None;
                nav.index = super::step(i, n, pad.dir(), wrap);
            }
            Pad::Up if packed.map_or(i < cols, |p| p.cells.get(i).is_none_or(|cell| cell.row == 0)) => nav.toolbar = Some(0),
            Pad::Up => nav.index = vertical(-1),
            Pad::Down => nav.index = vertical(1),
            Pad::RT | Pad::LT if by_letter => {
                nav.aim = None;
                let letters: Vec<char> = keys.iter().map(|k| lib.get(k).map_or('#', |g| game_letter(g, nav.filters.sort))).collect();
                nav.index = jump_letter(&letters, i, pad == Pad::RT);
            }
            Pad::ScrollDown | Pad::RT => nav.index = vertical(3),
            Pad::ScrollUp | Pad::LT => nav.index = vertical(-3),
            Pad::A | Pad::X => {
                if let Some(k) = keys.get(i) {
                    self.console_activate(k.clone(), pad, window, cx);
                }
                return true;
            }
            Pad::Y => {
                self.open_console_filters(window, cx);
                return true;
            }
            _ => return false,
        }
        nav.reveal = true;
        true
    }

    pub(super) fn grid_hints(&self, tab: usize, _spec: &TabSpec) -> Vec<Hint> {
        if let Some((nav, at)) = self.console.tab_navs.get(tab).and_then(|n| Some((&n.grid, n.grid.toolbar?))) {
            let chips = Chip::all(&nav.filters);
            // Sort, Status and Category list their values.
            let a = match chips[at.min(chips.len() - 1)] {
                Chip::Shelf => tr!("Clear"),
                Chip::Sort | Chip::Status | Chip::Category => tr!("Choose"),
                _ => tr!("Change"),
            };
            let mut h = vec![
                crate::console::hint(Btn::A, a),
                crate::console::hint(Btn::X, tr!("Reset")),
                crate::console::hint(Btn::Y, tr!("Search")),
            ];
            h.extend(self.console_tab_hints());
            return h;
        }
        let mut h = self.console_cover_hints();
        if self.grid_letters(tab) {
            h.insert(h.len() - self.console_tab_hints().len(), crate::console::hint(Btn::LT, tr!("Letter")));
        }
        h
    }
}

/// The letters down the right edge, the current one lit.
fn letter_rail(current: char) -> Div {
    div().flex_none().w(u(RAIL)).h_full().flex().flex_col().py(u(6.)).children(rail_letters().map(|l| {
        let on = l == current;
        div().flex_1().min_h_0().flex().items_center().justify_center().child(
            div()
                .w(u(20.))
                .h(u(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_size(u(11.))
                .font_weight(theme::W_BOLD)
                .when(on, |d| d.bg(theme::console_focus()).text_color(theme::console_on_focus()))
                .when(!on, |d| d.text_color(theme::text_dim()))
                .child(l.to_string()),
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` above brings gpui's own `test` macro.
    use core::prelude::v1::test;

    #[test]
    fn measured_rows_shift_before_layout_but_a_filter_restart_goes_to_the_top() {
        let keys: Vec<SharedString> = (0..30).map(|i| i.to_string().into()).collect();
        let space = Space { room: 520., height: 225., strips: 0., scale: 1., labels: 0., viewport: 800. };
        let cold = Rc::new(Packing::new(&keys, space, 0, |_| None));
        let wide = Rc::new(Packing::new(&keys, space, 1, |_| Some((7, 5))));
        let mut nav = Nav { packed: Some(cold.clone()), aim: Some((0, 75.)), ..Nav::default() };
        // Focus stays on row zero. Game 6 moves down one row while the handle still has no child bounds.
        let pitch = u(space.line_height());
        let top = pitch * 2. + u(18.);
        nav.scroll.handle().set_offset(point(px(0.), -top));
        nav.set_rows(3, Some(wide), keys.len(), space.height);
        assert_eq!(nav.scroll.handle().offset().y, -(top + pitch));
        assert!(nav.aim.is_some());

        nav.restart = true;
        nav.set_rows(3, Some(cold), keys.len(), space.height);
        assert_eq!(nav.scroll.handle().offset().y, px(0.));
        assert!(nav.aim.is_none());
    }

    #[test]
    fn cycling_show_on_a_computed_shelf_keeps_the_chip_in_place() {
        let mut f = Filters { shelf: Some(("recent".into(), "Recent".into())), ..Default::default() };
        for (show, favourites) in SHOW_STEPS {
            (f.show, f.favourites) = (show, favourites);
            assert_eq!(&Chip::all(&f)[..2], &[Chip::Shelf, Chip::Show]);
        }
    }

    #[test]
    fn a_tab_default_survives_live_filter_changes_without_changing_other_tabs() {
        use heronite_data::SortMode;
        for layout in [Layout::Grid, Layout::Wheel, Layout::Worlds] {
            let mut kept = KeptFilters { sort: SORT_SERIES_RELEASE, ..Default::default() };
            let mut tab = TabSpec::new("Library", layout, "all");
            let mut filters = Filters::from_kept(&kept);
            assert!(!filters.sync_tab_sort(Some(&tab), &kept));
            tab.sort = Some(SortMode::RecentActivity);
            assert!(filters.sync_tab_sort(Some(&tab), &kept));
            assert_eq!(SORT[filters.sort].0, SortMode::RecentActivity);
            filters.sort = 0;
            filters.show = 1;
            assert!(!filters.sync_tab_sort(Some(&tab), &kept));
            assert_eq!(filters.sort, 0);
            filters.keep_in(&mut kept);
            assert_eq!((kept.sort, kept.show), (SORT_SERIES_RELEASE, 1));
            tab.sort = None;
            assert!(filters.sync_tab_sort(Some(&tab), &kept));
            assert_eq!(filters.sort, SORT_SERIES_RELEASE);
        }
    }

    #[test]
    fn kept_filters_round_trip() {
        let f = Filters { show: 1, sort: 3, favourites: true, status: 3, category: 2, genre: Some("RPG".into()), ..Filters::default() };
        let mut k = KeptFilters { carousel: 2, ..KeptFilters::default() };
        f.keep_in(&mut k);
        assert_eq!(k, KeptFilters { show: 1, sort: 3, favourites: true, carousel: 2, ..Default::default() });
        assert_eq!(Filters::from_kept(&k), Filters { status: 0, category: 0, genre: None, ..f.clone() });
        assert_eq!(Filters::from_kept(&KeptFilters::default()), Filters::default());
        let odd = Filters::from_kept(&KeptFilters { show: 9, sort: 7, ..KeptFilters::default() });
        assert_eq!((odd.show, odd.sort), (0, 0));
    }

    #[test]
    fn saved_sort_indices_keep_their_meaning() {
        use heronite_data::console_theme::{SORT_LAST_PLAYED, SORT_SERIES_RELEASE};
        use heronite_data::SortMode::{DateAdded, LastPlayed, Playtime, RecentActivity, SeriesRelease, Title};
        assert_eq!(
            SORT,
            [
                (Title, "A–Z"),
                (LastPlayed, "Last played"),
                (Playtime, "Most played"),
                (DateAdded, "Recently added"),
                (SeriesRelease, "Series A–Z, then release date"),
                (RecentActivity, "Recent activity"),
            ]
        );
        assert_eq!(SORT[SORT_SERIES_RELEASE].1, "Series A–Z, then release date");
        assert_eq!(Filters::default().sort, SORT_LAST_PLAYED);
        for sort in 0..SORT.len() {
            let filters = Filters::from_kept(&KeptFilters { sort, ..KeptFilters::default() });
            assert_eq!(filters.sort, sort);
            let mut kept = KeptFilters::default();
            filters.keep_in(&mut kept);
            assert_eq!(kept.sort, sort);
        }
        assert_eq!(Filters::from_kept(&KeptFilters { sort: SORT.len(), ..KeptFilters::default() }).sort, 0);
    }

    #[test]
    fn series_letter_jumps_follow_the_group_and_standalone_sorting_name() {
        use heronite_data::{json_store, DataPaths};

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let names = ["Zenith", "Dawn", "Quartz", "Venus", "Ivory", "The Witness", "Xenon"];
        let games = names.map(|name| serde_json::json!({"runner":"sideload", "app_name":name, "title":name, "install":{}}));
        json_store::write(&paths.sideload_library(), &serde_json::json!({"games":games})).unwrap();
        json_store::write(
            &paths.metadata(),
            &serde_json::json!({"games":{
                "sideload:Zenith":{"appName":"Zenith","runner":"sideload","series":"  Órbit "},
                "sideload:Dawn":{"appName":"Dawn","runner":"sideload","series":"Orbit"},
                "sideload:Quartz":{"appName":"Quartz","runner":"sideload","sortName":"Tide"},
                "sideload:Ivory":{"appName":"Ivory","runner":"sideload","series":"The Witcher"}
            }}),
        )
        .unwrap();
        let lib = Library::load(&paths).unwrap();
        let letters = |sort| names.map(|name| game_letter(lib.get(&format!("sideload_{name}")).unwrap(), sort));
        assert_eq!(letters(0), ['Z', 'D', 'T', 'V', 'I', 'W', 'X']);
        let series = letters(SORT_SERIES_RELEASE);
        assert_eq!(series, ['O', 'O', 'T', 'V', 'W', 'W', 'X']);
        assert_eq!(jump_letter(&series, 0, true), 2);
        assert_eq!(jump_letter(&series, 3, true), 4);
        assert_eq!(jump_letter(&series, 4, true), 6);
        assert_eq!(jump_letter(&series, 6, false), 4);
    }

    #[test]
    fn letters_ignore_accents_and_jumps_land_on_the_first_game_of_a_letter() {
        for (title, want) in [("Álvaro", 'A'), ("  zelda", 'Z'), ("1942", '#'), ("!Hola", '#'), ("", '#')] {
            assert_eq!(letter_of(title), want, "{title}");
        }
        let l = ['#', 'A', 'A', 'B', 'B', 'B', 'C'];
        assert_eq!(jump_letter(&l, 1, true), 3);
        assert_eq!(jump_letter(&l, 4, true), 6);
        assert_eq!(jump_letter(&l, 6, true), 6);
        assert_eq!(jump_letter(&l, 5, false), 3);
        assert_eq!(jump_letter(&l, 3, false), 1);
        assert_eq!(jump_letter(&l, 2, false), 1);
        assert_eq!(jump_letter(&l, 1, false), 0);
        assert_eq!(jump_letter(&l, 0, false), 0);
        assert_eq!(jump_letter(&[], 0, true), 0);
    }

    #[test]
    fn the_category_choice_runs_through_manual_then_smart() {
        let mut f = Filters { category: 2, ..Default::default() };
        assert_eq!(f.category_pick(4), 2);
        f.set_category_pick(4, 4);
        assert_eq!((f.category, f.group), (0, 1), "the first smart category");
        assert_eq!(f.category_pick(4), 4);
        f.set_category_pick(5, 4);
        assert_eq!((f.category, f.group), (0, 2));
        f.set_category_pick(3, 4);
        assert_eq!((f.category, f.group), (3, 0), "back to a manual one");
    }
}
