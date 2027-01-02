use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::categories::Categories;
use heronite_data::console_theme::{Layout, ShelfSpec, TabSpec, WorldAxis};
use heronite_data::hltb::WikiCache;
use heronite_data::organize::{GameExtras, Organize};
use heronite_data::smart_groups::SmartGroups;
use heronite_data::{CollectionGame, Library, SortMode};
use heronite_ext::ExtSnapshot;

use super::super::CollectionView;
use super::worlds;
use crate::console::ext_surface::{ext_shelf_game_keys, ext_shelf_surface};
use crate::console::order::main_sort;
use crate::console::theme_rows;
use crate::ui::hui::cached_snapshot;

/// One row of covers.
#[derive(Clone)]
pub(crate) struct Shelf {
    pub title: SharedString,
    /// Keep the ordered membership, including games beyond the theme's display limit.
    pub all: Arc<[SharedString]>,
    pub limit: usize,
    /// What it shows (`ShelfSpec::kind`, `statuses` already split into `status:<id>`).
    pub kind: SharedString,
    pub surface: Option<(String, String)>,
}

impl Shelf {
    pub fn keys(&self) -> &[SharedString] {
        &self.all[..self.limit.min(self.all.len())]
    }

    pub fn total(&self) -> usize {
        self.all.len()
    }

    pub fn cut(&self) -> bool {
        self.total() > self.limit || self.surface.is_some()
    }
}

/// The shelf's exact representatives before any extra filters, and all their
/// eligible copies for refining the results. Both lists follow the shelf order.
struct ShelfCopies {
    keys: Arc<[SharedString]>,
    shown: Vec<Arc<CollectionGame>>,
    expanded: Vec<Arc<CollectionGame>>,
}

impl ShelfCopies {
    fn new(keys: Arc<[SharedString]>, source: &[Arc<CollectionGame>], eligible: &[&CollectionGame], lib: &Library) -> Self {
        let matches: std::collections::HashSet<_> = eligible.iter().map(|g| g.key.as_str()).collect();
        let by_key: HashMap<_, _> = source.iter().filter(|g| matches.contains(g.key.as_str())).map(|g| (g.key.as_str(), g)).collect();
        let shown: Vec<_> = keys.iter().filter_map(|k| by_key.get(k.as_ref()).copied().cloned()).collect();
        let mut expanded = Vec::new();
        for g in &shown {
            if let Some(group) = lib.copies.get(&g.key) {
                expanded.extend(group.members.iter().filter_map(|k| by_key.get(k.as_str()).copied().cloned()));
            } else {
                expanded.push(g.clone());
            }
        }
        Self { keys, shown, expanded }
    }
}

fn forgotten(g: &CollectionGame, now: i64) -> bool {
    g.installed && g.last_played.as_deref().and_then(day_number).is_none_or(|d| now - d > 90)
}

pub(super) fn by_last_played(mut v: Vec<&CollectionGame>) -> Vec<&CollectionGame> {
    v.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| heronite_data::organize::title_order(a, b)));
    v
}

pub(super) fn keys(v: Vec<&CollectionGame>) -> Vec<SharedString> {
    v.into_iter().map(|g| SharedString::from(g.key.clone())).collect()
}

/// The status of `id` by its slug or id (`plan-to-play`, `beaten`...).
fn status_is(lib: &Library, g: &CollectionGame, slug: &str) -> bool {
    g.status_id == slug || lib.statuses.iter().any(|s| s.id == g.status_id && s.slug == slug)
}

/// The name of the status `value` (its slug or id) in the library.
fn status_name(lib: &Library, value: &str) -> String {
    lib.statuses
        .iter()
        .find(|s| s.id == value || s.slug == value)
        .map_or_else(|| value.to_string(), |s| heronite_data::status::status_label(&s.name).to_string())
}

/// A day number for "YYYY-MM-DD..." (enough to compare ages).
fn day_number(date: &str) -> Option<i64> {
    let d = chrono::NaiveDate::parse_from_str(date.get(..10)?, "%Y-%m-%d").ok()?;
    Some(i64::from(d.num_days_from_ce()))
}

use chrono::Datelike as _;

/// Today, as a [`day_number`].
fn today() -> i64 {
    i64::from(chrono::Local::now().date_naive().num_days_from_ce())
}

pub(super) fn daily_rank(key: &str, day: u64) -> u64 {
    fxhash(key) ^ day.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

fn console_view(lib: &Library, group_copies: bool) -> Vec<Arc<CollectionGame>> {
    if group_copies {
        lib.copies.with_latest_play(&lib.games)
    } else {
        lib.games.clone()
    }
}

struct Inputs {
    lib: Arc<Library>,
    extras: Arc<GameExtras>,
    wiki: Arc<WikiCache>,
    categories: Categories,
    /// The smart categories' rules (their games follow from them).
    smart: SmartGroups,
    epoch: u64,
    /// What the extensions published: the shelves read only its lists
    /// (and which extensions run).
    ext: Arc<ExtSnapshot>,
    day: i64,
    /// "Group copies of a game" (one cover per game, as on the desktop).
    group_copies: bool,
    combine_pc_linux: bool,
    world: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    /// A row of games, with its ordering and built-in count.
    Shelf,
    /// Every copy that passes the same rule, to refine an already selected game.
    Candidates,
}

#[derive(Hash, PartialEq, Eq)]
struct RowKey {
    source: String,
    layout: Layout,
    sort: SortMode,
    series: bool,
    carousel_filter: usize,
}

/// The games and shelves of each source seen lately, for [`Inputs`].
#[derive(Default)]
pub(super) struct SourceCache {
    built_from: Option<Inputs>,
    /// The library as the console's lists see it ([`console_view`]).
    view: Option<Arc<Vec<Arc<CollectionGame>>>>,
    games: HashMap<String, Arc<Vec<Arc<CollectionGame>>>>,
    main_rows: HashMap<RowKey, Arc<[SharedString]>>,
    shelves: HashMap<(Option<usize>, String), Arc<Vec<Shelf>>>,
    values: HashMap<String, Arc<Vec<String>>>,
    /// Only the currently open computed shelf needs a copy lookup.
    copies: Option<ShelfCopies>,
    worlds: HashMap<(WorldAxis, String), Arc<Vec<worlds::Group>>>,
}

impl super::ConsoleUi {
    pub(in crate::collection) fn clear_sources(&self) {
        self.sources.borrow_mut().clear();
    }
}

impl SourceCache {
    fn clear(&mut self) {
        self.built_from = None;
        self.view = None;
        self.games.clear();
        self.main_rows.clear();
        self.shelves.clear();
        self.values.clear();
        self.copies = None;
        self.worlds.clear();
    }

    fn check(&mut self, view: &CollectionView, lib: &Arc<Library>) {
        let (epoch, day, ext) = (crate::console::look::epoch(), today(), cached_snapshot());
        let same = self.built_from.as_ref().is_some_and(|b| {
            Arc::ptr_eq(&b.lib, lib)
                && Arc::ptr_eq(&b.extras, &view.game_extras)
                && Arc::ptr_eq(&b.wiki, &view.wiki)
                && b.epoch == epoch
                && same_lists(&b.ext, &ext)
                && b.day == day
                && b.categories == view.categories
                && b.smart == view.smart_groups
                && b.group_copies == view.ui.group_copies
                && b.combine_pc_linux == view.combines_pc_linux()
                && b.world.as_deref() == view.console.worlds.source()
        });
        if !same {
            self.clear();
            self.built_from = Some(Inputs {
                lib: lib.clone(),
                extras: view.game_extras.clone(),
                wiki: view.wiki.clone(),
                categories: view.categories.clone(),
                smart: view.smart_groups.clone(),
                epoch,
                ext,
                day,
                group_copies: view.ui.group_copies,
                combine_pc_linux: view.combines_pc_linux(),
                world: view.console.worlds.source().map(str::to_owned),
            });
        }
    }
}

/// `a` and `b` publish the same lists for the same extensions. The lists'
/// map is shared between snapshots and copied by any change to it while a
/// snapshot (the cache's own) still holds it, so the same map is the same lists.
fn same_lists(a: &Arc<ExtSnapshot>, b: &Arc<ExtSnapshot>) -> bool {
    Arc::ptr_eq(a, b) || (Arc::ptr_eq(&a.game_lists, &b.game_lists) && a.installed_ids == b.installed_ids)
}

impl CollectionView {
    pub(in crate::collection) fn organize(&self) -> Organize<'_> {
        Organize {
            extras: Some(&self.game_extras),
            ratings: self.facts.ratings(),
            categories: Some(&self.categories),
            combine_pc_linux: self.combines_pc_linux(),
            ..Default::default()
        }
    }

    /// `g` is in the smart category `id`.
    fn in_smart(&self, id: &str, g: &CollectionGame) -> bool {
        self.smart_groups.get(id).is_some_and(|s| self.group_members(s).contains(&g.key))
    }

    /// The name of a status key, or of a whole `smart:<id>` kind.
    fn shelf_name(&self, lib: &Library, value: &str) -> String {
        match value.strip_prefix("smart:") {
            Some(id) => self.smart_groups.get(id).map_or_else(|| id.to_owned(), |g| g.name.clone()),
            None => status_name(lib, value),
        }
    }

    pub(super) fn source_label(&self, lib: &Library, source: &str) -> String {
        match source {
            "not-installed" => heronite_i18n::tr!("Not installed").into(),
            "pc" => heronite_i18n::tr!("PC games").into(),
            "emulated" => heronite_i18n::tr!("Emulated games").into(),
            "recent" => heronite_i18n::tr!("Recently played").into(),
            _ => theme_rows::kind_label(source, |v| self.shelf_name(lib, v)),
        }
    }

    /// Whether `g` belongs to a tab's `source` (see `TabSpec::source`).
    pub(super) fn console_in_source(&self, lib: &Library, g: &CollectionGame, source: &str) -> bool {
        let (kind, value) = source.split_once(':').unwrap_or((source, ""));
        match kind {
            "installed" => g.installed,
            "not-installed" => !g.installed,
            "favourites" => g.favourite,
            "recent" => g.last_played.is_some(),
            "pc" => !self.game_extras.systems.contains_key(&g.key),
            "emulated" => self.game_extras.systems.contains_key(&g.key),
            "status" => status_is(lib, g, value),
            "category" => self.categories.contains(value, &g.runner, &g.app_name),
            "smart" => self.in_smart(value, g),
            "store" => g.source_label == value,
            "platform" => self.organize().in_system(g, value),
            "genre" => has_genre(g, value),
            // The games an extension published for `ext:<id>.<name>`.
            "ext" => ext_shelf_game_keys(source).contains(&g.key),
            _ => true,
        }
    }

    pub(super) fn console_games(&self, source: &str) -> Vec<Arc<CollectionGame>> {
        self.cached_games(source).to_vec()
    }

    /// Rendering, controller input and hints must all refer to the same games.
    /// Reuse the order until the library, dates or theme change.
    pub(super) fn main_row(&self, spec: &TabSpec) -> Arc<[SharedString]> {
        self.cached_row(spec, 0, || {
            let games = self.cached_games(&spec.source);
            let games = games.iter().map(Arc::as_ref).collect();
            super::layouts::ordered_row(spec, games, &self.console.kept_filters, &self.organize())
        })
    }

    pub(super) fn cached_row(
        &self,
        spec: &TabSpec,
        carousel_filter: usize,
        build: impl FnOnce() -> Vec<SharedString>,
    ) -> Arc<[SharedString]> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        let key = RowKey {
            source: spec.source.clone(),
            layout: spec.layout,
            sort: main_sort(spec),
            series: self.console.kept_filters.series_in(spec),
            carousel_filter,
        };
        {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            if let Some(row) = cache.main_rows.get(&key) {
                return row.clone();
            }
        }
        let row: Arc<[_]> = build().into();
        self.console.sources.borrow_mut().main_rows.insert(key, row.clone());
        row
    }

    pub(super) fn cached_games(&self, source: &str) -> Arc<Vec<Arc<CollectionGame>>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            if let Some(games) = cache.games.get(source) {
                return games.clone();
            }
        }
        let games = Arc::new(self.collapse_copies(lib, self.source_copies(lib, source)));
        self.console.sources.borrow_mut().games.insert(source.to_string(), games.clone());
        games
    }

    pub(in crate::collection::console) fn console_copies(&self, source: &str) -> Vec<Arc<CollectionGame>> {
        self.lib.as_ref().map(|lib| self.source_copies(lib, source)).unwrap_or_default()
    }

    /// Computed shelves (the daily pick, recent games, extension lists) have
    /// their own order and limits. Refetch from the cache after library changes.
    pub(super) fn grid_copies(
        &self,
        tab: usize,
        source: &str,
        filters: &super::layouts::Filters,
        expand: bool,
    ) -> Vec<Arc<CollectionGame>> {
        let Some((kind, _)) = &filters.shelf else { return self.console_copies(source) };
        let Some(lib) = self.lib.as_ref() else { return Vec::new() };
        let shelves = self.cached_shelves(tab, source);
        let Some(shelf) = shelves.iter().find(|s| s.kind == *kind) else { return Vec::new() };
        if !self.ui.group_copies || lib.copies.is_empty() {
            return shelf.all.iter().filter_map(|key| lib.get(key).cloned()).collect();
        }
        if !self.console.sources.borrow().copies.as_ref().is_some_and(|c| Arc::ptr_eq(&c.keys, &shelf.all)) {
            // Apply the row's predicate to each copy before grouping. An
            // uninstalled copy, for example, cannot be "Installed and forgotten".
            let source = self.source_copies(lib, source);
            let games: Vec<_> = source.iter().map(Arc::as_ref).collect();
            let eligible = self.shelf_games(lib, &games, kind, Selection::Candidates);
            let copies = ShelfCopies::new(shelf.all.clone(), &source, &eligible, lib);
            self.console.sources.borrow_mut().copies = Some(copies);
        }
        let cache = self.console.sources.borrow();
        let copies = cache.copies.as_ref().expect("built above");
        if expand {
            copies.expanded.clone()
        } else {
            copies.shown.clone()
        }
    }

    pub(super) fn world_groups(&self, source: &str, axis: WorldAxis) -> Arc<Vec<worlds::Group>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        let key = (axis, source.to_owned());
        {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            if let Some(groups) = cache.worlds.get(&key) {
                return groups.clone();
            }
        }
        // The same cache as the shelves. Entering or leaving a world
        // invalidates both before reading the next set of games.
        let groups = Arc::new(worlds::groups(axis, &self.source_copies(lib, source), lib, &self.organize(), self.ui.group_copies, |k| {
            self.art.has_stage(k)
        }));
        self.console.sources.borrow_mut().worlds.insert(key, groups.clone());
        groups
    }

    fn source_copies(&self, lib: &Arc<Library>, source: &str) -> Vec<Arc<CollectionGame>> {
        self.copies_in(lib, source, self.console.worlds.source())
    }

    /// The screen saver's source is a user preference for the whole library.
    pub(super) fn idle_games(&self, source: &str) -> Vec<Arc<CollectionGame>> {
        let Some(lib) = self.lib.as_ref() else { return Vec::new() };
        self.collapse_copies(lib, self.copies_in(lib, source, None))
    }

    fn copies_in(&self, lib: &Arc<Library>, source: &str, world: Option<&str>) -> Vec<Arc<CollectionGame>> {
        let view = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.view.get_or_insert_with(|| Arc::new(console_view(lib, self.ui.group_copies))).clone()
        };
        view.iter()
            .filter(|g| self.console_in_source(lib, g, source) && world.is_none_or(|s| self.console_in_source(lib, g, s)))
            .cloned()
            .collect()
    }

    pub(in crate::collection::console) fn console_last_played(&self, g: &CollectionGame) -> Option<String> {
        match self.lib.as_ref().filter(|_| self.ui.group_copies) {
            Some(lib) if lib.copies.get(&g.key).is_some() => {
                lib.copies_of(&g.key).into_iter().filter_map(|c| c.last_played.as_deref()).max().map(str::to_owned)
            }
            _ => g.last_played.clone(),
        }
    }

    /// How many copies the game `key` has while they are grouped (1 alone).
    pub(in crate::collection::console) fn console_copy_count(&self, key: &str) -> usize {
        match self.lib.as_ref().filter(|_| self.ui.group_copies) {
            Some(lib) => lib.copies.get(key).map_or(1, |g| g.members.len()),
            None => 1,
        }
    }

    pub(in crate::collection::console) fn collapse_copies<G: std::borrow::Borrow<CollectionGame>>(
        &self,
        lib: &Library,
        games: Vec<G>,
    ) -> Vec<G> {
        if self.ui.group_copies {
            lib.copies.collapse(games)
        } else {
            games
        }
    }

    /// [`Self::collapse_copies`] for a list of keys, in their order.
    pub(in crate::collection::console) fn collapse_keys(&self, lib: &Library, keys: Vec<SharedString>) -> Vec<SharedString> {
        if !self.ui.group_copies {
            return keys;
        }
        let games: Vec<&CollectionGame> = keys.iter().filter_map(|k| lib.get(k).map(|g| g.as_ref())).collect();
        let kept: std::collections::HashSet<String> = lib.copies.collapse(games).into_iter().map(|g| g.key.clone()).collect();
        keys.into_iter().filter(|k| kept.contains(k.as_ref())).collect()
    }

    pub(super) fn cached_values(&self, key: String, build: impl FnOnce() -> Vec<String>) -> Arc<Vec<String>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            if let Some(values) = cache.values.get(&key) {
                return values.clone();
            }
        }
        // Not borrowed while it builds: `build` reads the sources' games.
        let values = Arc::new(build());
        self.console.sources.borrow_mut().values.insert(key, values.clone());
        values
    }

    /// The theme's shelves over `source`, empty ones left out.
    pub(super) fn console_shelves(&self, tab: usize, source: &str) -> Vec<Shelf> {
        self.cached_shelves(tab, source).to_vec()
    }

    fn cached_shelves(&self, tab: usize, source: &str) -> Arc<Vec<Shelf>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        let theme = crate::console::look::theme();
        // Two tabs can show the same games in different rows. Only tabs
        // inheriting the shared rows can reuse the same cache entry.
        let custom = theme.tabs.get(tab).and_then(|t| t.shelves.as_ref()).map(|_| tab);
        let key = (custom, source.to_owned());
        let cached = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.shelves.get(&key).cloned()
        };
        if let Some(shelves) = cached {
            return shelves;
        }
        let shelves = Arc::new(self.build_shelves(lib, source, theme.shelves_for(tab)));
        self.console.sources.borrow_mut().shelves.insert(key, shelves.clone());
        shelves
    }

    fn build_shelves(&self, lib: &Arc<Library>, source: &str, rows: &[ShelfSpec]) -> Vec<Shelf> {
        let theme = crate::console::look::theme();
        let games = self.source_copies(lib, source);
        let games: Vec<&CollectionGame> = games.iter().map(|g| g.as_ref()).collect();
        let limit = if theme.shelf_limit == 0 { usize::MAX } else { theme.shelf_limit as usize };
        let org = self.organize();
        // `statuses` stands for one shelf per status of the library, in its order;
        // `systems` for one per emulated system of the games shown, by name.
        let specs: Vec<ShelfSpec> = rows
            .iter()
            .filter(|s| s.on && !self.ext_shelf_hidden(&s.kind))
            .flat_map(|s| {
                if s.kind == "statuses" {
                    lib.statuses.iter().map(|st| ShelfSpec::new(&format!("status:{}", st.id), true)).collect()
                } else if s.kind == "systems" {
                    system_shelves(org.systems_of(&games), rows)
                } else {
                    vec![s.clone()]
                }
            })
            .collect();
        specs
            .iter()
            .filter_map(|spec| {
                let keys = keys(self.shelf_games(lib, &games, &spec.kind, Selection::Shelf));
                (!keys.is_empty()).then(|| Shelf {
                    title: theme_rows::shelf_title(spec, |v| self.shelf_name(lib, v)).into(),
                    all: keys.into(),
                    limit,
                    kind: spec.kind.clone().into(),
                    surface: ext_shelf_surface(&spec.kind),
                })
            })
            .collect()
    }

    /// `kind` is an extension's shelf the user switched off (Settings → Extensions).
    fn ext_shelf_hidden(&self, kind: &str) -> bool {
        let Some((ext_id, shelf_id)) = heronite_data::console_theme::parse_ext_ref(kind) else { return false };
        let (slot, key) = crate::ui::hui::contribution_slot(crate::ui::hui::Contribution::ConsoleShelf, ext_id, shelf_id);
        self.ui.ext_slots.get(slot).is_some_and(|p| p.hidden.contains(&key))
    }

    fn shelf_games<'a>(&self, lib: &Library, games: &[&'a CollectionGame], kind: &str, selection: Selection) -> Vec<&'a CollectionGame> {
        let (k, value) = kind.split_once(':').unwrap_or((kind, ""));
        let collapse = |v| if selection == Selection::Shelf { self.collapse_copies(lib, v) } else { v };
        let limit = |n| if selection == Selection::Shelf { n } else { usize::MAX };
        let pick = |f: &dyn Fn(&CollectionGame) -> bool| collapse(games.iter().copied().filter(|g| f(g)).collect());
        match k {
            "recent" => {
                let mut v = by_last_played(pick(&|g| g.last_played.is_some()));
                v.truncate(limit(20));
                v
            }
            "favourites" => by_last_played(pick(&|g| g.favourite)),
            "installed" => by_last_played(pick(&|g| g.installed)),
            "added" => {
                let org = self.organize();
                let mut v: Vec<(&CollectionGame, &str)> =
                    pick(&|g| org.added(g).is_some()).into_iter().filter_map(|g| Some((g, org.added(g)?))).collect();
                v.sort_by(|a, b| b.1.cmp(a.1));
                v.into_iter().take(limit(20)).map(|(g, _)| g).collect()
            }
            "backlog-short" => {
                let mut v: Vec<(&CollectionGame, f64)> =
                    pick(&|g| status_is(lib, g, "plan-to-play") || (g.playtime_minutes == 0 && g.last_played.is_none()))
                        .into_iter()
                        .filter_map(|g| Some((g, self.wiki.hltb(&g.title, &g.game.title)?.main_story)))
                        .filter(|(_, h)| *h > 0. && *h <= 15.)
                        .collect();
                v.sort_by(|a, b| a.1.total_cmp(&b.1));
                v.into_iter().map(|(g, _)| g).collect()
            }
            "random" => {
                // A different pick each day, the same all day long.
                let day = today() as u64;
                let mut v: Vec<(u64, &CollectionGame)> = pick(&|g| status_is(lib, g, "plan-to-play") || g.playtime_minutes == 0)
                    .into_iter()
                    .map(|g| (daily_rank(&g.key, day), g))
                    .collect();
                v.sort_by_key(|(h, _)| *h);
                v.into_iter().take(limit(6)).map(|(_, g)| g).collect()
            }
            "forgotten" => {
                let today = today();
                by_last_played(pick(&|g| forgotten(g, today)))
            }
            "status" => by_last_played(pick(&|g| status_is(lib, g, value))),
            "store" => by_last_played(pick(&|g| g.source_label == value)),
            "platform" => {
                let org = self.organize();
                by_last_played(pick(&|g| org.in_system(g, value)))
            }
            "genre" => by_last_played(pick(&|g| has_genre(g, value))),
            "category" => by_last_played(pick(&|g| self.categories.contains(value, &g.runner, &g.app_name))),
            "smart" => by_last_played(pick(&|g| self.in_smart(value, g))),
            // In the order the extension published them.
            "ext" => {
                let published = ext_shelf_game_keys(kind);
                let by_key: HashMap<&str, &'a CollectionGame> = games.iter().map(|g| (g.key.as_str(), *g)).collect();
                collapse(published.iter().filter_map(|k| by_key.get(k.as_str()).copied()).collect())
            }
            _ => Vec::new(),
        }
    }
}

/// An explicit shelf keeps its position and custom title, even after the automatic ones.
fn system_shelves<'a>(systems: impl IntoIterator<Item = &'a str>, shelves: &[ShelfSpec]) -> Vec<ShelfSpec> {
    systems
        .into_iter()
        .map(|name| format!("platform:{name}"))
        .filter(|kind| !shelves.iter().any(|s| s.on && s.kind == *kind))
        .map(|kind| ShelfSpec::new(&kind, true))
        .collect()
}

pub(super) fn has_genre(g: &CollectionGame, genre: &str) -> bool {
    g.metadata.as_ref().is_some_and(|m| m.genres.iter().any(|x| x == genre))
}

fn fxhash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::{console_view, day_number, forgotten, system_shelves, Arc, Library, ShelfCopies, ShelfSpec};
    use heronite_data::{copies, json_store, DataPaths};

    #[test]
    fn computed_shelves_keep_order_and_only_expand_copies_in_the_tab() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let games: Vec<_> = ["first", "other", "third", "outside"]
            .into_iter()
            .map(|name| serde_json::json!({"runner":"sideload","app_name":name,"title":name,"install":{}}))
            .collect();
        json_store::write(&paths.sideload_library(), &serde_json::json!({"games":games})).unwrap();
        let mut lib = Library::load(&paths).unwrap();
        let group = vec!["sideload_first".into(), "sideload_other".into(), "sideload_outside".into()];
        lib.copies = copies::groups(&lib.games, &copies::CopiesFile { links: vec![group], ..Default::default() });
        let other = lib.games.iter_mut().find(|g| g.key == "sideload_other").unwrap();
        Arc::make_mut(other).last_played = Some("2026-10-01".into());
        let mut source = console_view(&lib, true);
        source.retain(|g| g.key != "sideload_outside");
        for g in &mut source {
            let installed = g.key != "sideload_other";
            Arc::make_mut(g).installed = installed;
        }
        let games: Vec<_> = source.iter().map(Arc::as_ref).collect();
        let rows = ShelfCopies::new(Arc::from(["sideload_third".into(), "sideload_first".into()]), &source, &games, &lib);
        assert_eq!(rows.shown.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(), ["sideload_third", "sideload_first"]);
        assert_eq!(rows.shown[1].last_played.as_deref(), Some("2026-10-01"));
        assert_eq!(rows.expanded.len(), 3);
        assert_eq!(rows.expanded[0].key, "sideload_third");
        let now = day_number("2027-01-01").unwrap();
        let matches: Vec<_> = games.into_iter().filter(|g| forgotten(g, now)).collect();
        let installed = ShelfCopies::new(rows.keys.clone(), &source, &matches, &lib);
        assert_eq!(installed.expanded.len(), 2);
        assert!(installed.expanded.iter().all(|g| g.key != "sideload_other"));
        let other_only = rows.expanded.into_iter().filter(|g| g.key == "sideload_other").collect();
        let matching = lib.copies.collapse(other_only);
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].key, "sideload_other");
    }

    #[test]
    fn automatic_system_shelves_skip_systems_with_a_visible_shelf() {
        let shelves = [
            ShelfSpec::new("systems", true),
            ShelfSpec::new("platform:Game Boy Advance", true),
            ShelfSpec::new("platform:PlayStation", false),
        ];
        let automatic = system_shelves(["Game Boy Advance", "PlayStation", "Super Nintendo"], &shelves);
        assert_eq!(automatic, [ShelfSpec::new("platform:PlayStation", true), ShelfSpec::new("platform:Super Nintendo", true)]);
    }
}
