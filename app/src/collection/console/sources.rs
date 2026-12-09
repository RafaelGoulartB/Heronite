//! What a console tab shows: its games (`TabSpec::source`) and, for the
//! layouts that have them, the theme's shelves (`ConsoleTheme::shelves`).
//! Both are kept in a small cache ([`SourceCache`]) shared by the frame, the
//! controller presses and the hints, and rebuilt when anything they read
//! changes (the library, the theme, the categories, the day...), so a theme
//! edit shows at once without a filter and a sort over the library per call.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::categories::Categories;
use heronite_data::console_theme::ShelfSpec;
use heronite_data::hltb::WikiCache;
use heronite_data::organize::{GameExtras, Organize};
use heronite_data::smart_groups::SmartGroups;
use heronite_data::{CollectionGame, Library};
use heronite_ext::ExtSnapshot;

use super::super::CollectionView;
use crate::console::ext_surface::{ext_shelf_game_keys, ext_shelf_surface};
use crate::console::theme_rows;
use crate::ui::hui::cached_snapshot;

/// One row of covers.
#[derive(Clone)]
pub(crate) struct Shelf {
    pub title: SharedString,
    pub keys: Vec<SharedString>,
    /// Its games before the theme's `shelfLimit` cut it (`keys` may hold fewer).
    pub total: usize,
    /// What it shows (`ShelfSpec::kind`, `statuses` already split into `status:<id>`).
    pub kind: SharedString,
    /// An extension shelf's surface `(extension id, surface)`: its last tile
    /// opens it.
    pub surface: Option<(String, String)>,
}

impl Shelf {
    /// A last tile follows its games: the theme's limit left some out, or
    /// the extension has a surface for more.
    pub fn cut(&self) -> bool {
        self.total > self.keys.len() || self.surface.is_some()
    }
}

pub(super) fn by_last_played(mut v: Vec<&CollectionGame>) -> Vec<&CollectionGame> {
    v.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| heronite_data::organize::title_order(a, b)));
    v
}

pub(super) fn by_title(mut v: Vec<&CollectionGame>) -> Vec<&CollectionGame> {
    v.sort_by(|a, b| heronite_data::organize::title_order(a, b));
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

/// A number per game that changes every day, for the daily pick: the lowest
/// is the pick.
pub(super) fn daily_rank(key: &str, day: u64) -> u64 {
    fxhash(key) ^ day.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// The library as the console's lists see it: with "Group copies of a
/// game", dated by each game's latest play ([`CopyGroups::with_latest_play`]),
/// so its default copy can stand for it in a row of recent games.
///
/// [`CopyGroups::with_latest_play`]: heronite_data::copies::CopyGroups::with_latest_play
fn console_view(lib: &Library, group_copies: bool) -> Vec<Arc<CollectionGame>> {
    if group_copies {
        lib.copies.with_latest_play(&lib.games)
    } else {
        lib.games.clone()
    }
}

/// Everything the games and shelves of a source read; they are rebuilt when
/// any of it differs from what the cached ones were built from.
struct Inputs {
    lib: Arc<Library>,
    extras: Arc<GameExtras>,
    wiki: Arc<WikiCache>,
    categories: Categories,
    /// The smart categories' rules (their games follow from them).
    smart: SmartGroups,
    epoch: u64,
    /// What the extensions published (the lists of their shelves).
    ext: Arc<ExtSnapshot>,
    day: i64,
    /// "Group copies of a game" (one cover per game, as on the desktop).
    group_copies: bool,
}

/// The games and shelves of each source seen lately, for [`Inputs`].
#[derive(Default)]
pub(super) struct SourceCache {
    built_from: Option<Inputs>,
    /// The library as the console's lists see it ([`console_view`]).
    view: Option<Arc<Vec<Arc<CollectionGame>>>>,
    games: HashMap<String, Arc<Vec<Arc<CollectionGame>>>>,
    shelves: HashMap<String, Arc<Vec<Shelf>>>,
    /// Lists worked out from a source's games (the Filters panel's stores,
    /// systems and genres), by a key naming the list and the source.
    values: HashMap<String, Arc<Vec<String>>>,
}

impl SourceCache {
    /// Keeps the entries only while the inputs are what they were built from
    /// (the libraries and caches are compared by identity, held so that an
    /// address cannot be reused while it is remembered).
    fn check(&mut self, view: &CollectionView, lib: &Arc<Library>) {
        let (epoch, day, ext) = (crate::console::look::epoch(), today(), cached_snapshot());
        let same = self.built_from.as_ref().is_some_and(|b| {
            Arc::ptr_eq(&b.lib, lib)
                && Arc::ptr_eq(&b.extras, &view.game_extras)
                && Arc::ptr_eq(&b.wiki, &view.wiki)
                && b.epoch == epoch
                && Arc::ptr_eq(&b.ext, &ext)
                && b.day == day
                && b.categories == view.categories
                && b.smart == view.smart_groups
                && b.group_copies == view.ui.group_copies
        });
        if !same {
            self.view = None;
            self.games.clear();
            self.shelves.clear();
            self.values.clear();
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
            });
        }
    }
}

impl CollectionView {
    pub(in crate::collection) fn organize(&self) -> Organize<'_> {
        Organize { extras: Some(&self.game_extras), categories: Some(&self.categories), ..Default::default() }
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
            "platform" => self.organize().platform(g) == value,
            // The games an extension published for `ext:<id>.<name>`.
            "ext" => ext_shelf_game_keys(source).contains(&g.key),
            _ => true,
        }
    }

    /// The games of `source`, in library order: a game with copies once
    /// while they are grouped (see [`console_view`]).
    pub(super) fn console_games(&self, source: &str) -> Vec<Arc<CollectionGame>> {
        self.cached_games(source).to_vec()
    }

    fn cached_games(&self, source: &str) -> Arc<Vec<Arc<CollectionGame>>> {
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

    /// Every copy of the games of `source` (see [`Self::source_copies`]), for
    /// a layout that filters them further and then shows each game once
    /// ([`Self::collapse_copies`] / [`Self::collapse_keys`]).
    pub(in crate::collection::console) fn console_copies(&self, source: &str) -> Vec<Arc<CollectionGame>> {
        self.lib.as_ref().map(|lib| self.source_copies(lib, source)).unwrap_or_default()
    }

    /// Every copy of the games of `source`, before a group shows once: a
    /// shelf picks its games among them, so "Store: GOG" still finds a GOG copy.
    fn source_copies(&self, lib: &Arc<Library>, source: &str) -> Vec<Arc<CollectionGame>> {
        let view = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.view.get_or_insert_with(|| Arc::new(console_view(lib, self.ui.group_copies))).clone()
        };
        view.iter().filter(|g| self.console_in_source(lib, g, source)).cloned().collect()
    }

    /// When `g`'s game was last played: on any of its copies while they are
    /// grouped, as its rows sort it ([`console_view`]).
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

    /// Each game with copies once, by its first copy in `games` in the
    /// group's order (the default first), as the Collection shows them.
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

    /// `build`'s list, kept under `key` while the games of the sources stay
    /// the same ([`SourceCache`]).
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
    pub(super) fn console_shelves(&self, source: &str) -> Vec<Shelf> {
        self.cached_shelves(source).to_vec()
    }

    fn cached_shelves(&self, source: &str) -> Arc<Vec<Shelf>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        let cached = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.shelves.get(source).cloned()
        };
        if let Some(shelves) = cached {
            return shelves;
        }
        let shelves = Arc::new(self.build_shelves(lib, source));
        self.console.sources.borrow_mut().shelves.insert(source.to_string(), shelves.clone());
        shelves
    }

    fn build_shelves(&self, lib: &Arc<Library>, source: &str) -> Vec<Shelf> {
        let theme = crate::console::look::theme();
        let games = self.source_copies(lib, source);
        let games: Vec<&CollectionGame> = games.iter().map(|g| g.as_ref()).collect();
        let limit = if theme.shelf_limit == 0 { usize::MAX } else { theme.shelf_limit as usize };
        // `statuses` stands for one shelf per status of the library, in its order.
        let specs: Vec<ShelfSpec> = theme
            .shelves
            .iter()
            .filter(|s| s.on && !self.ext_shelf_hidden(&s.kind))
            .flat_map(|s| {
                if s.kind == "statuses" {
                    lib.statuses.iter().map(|st| ShelfSpec::new(&format!("status:{}", st.id), true)).collect()
                } else {
                    vec![s.clone()]
                }
            })
            .collect();
        specs
            .iter()
            .filter_map(|spec| {
                let mut keys = keys(self.shelf_games(lib, &games, &spec.kind));
                let total = keys.len();
                keys.truncate(limit);
                (!keys.is_empty()).then(|| Shelf {
                    title: theme_rows::shelf_title(spec, |v| self.shelf_name(lib, v)).into(),
                    keys,
                    total,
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

    fn shelf_games<'a>(&self, lib: &Library, games: &[&'a CollectionGame], kind: &str) -> Vec<&'a CollectionGame> {
        let (k, value) = kind.split_once(':').unwrap_or((kind, ""));
        // A game with copies once, whichever of its copies the shelf picks.
        let pick = |f: &dyn Fn(&CollectionGame) -> bool| self.collapse_copies(lib, games.iter().copied().filter(|g| f(g)).collect());
        match k {
            "recent" => {
                let mut v = by_last_played(pick(&|g| g.last_played.is_some()));
                v.truncate(20);
                v
            }
            "favourites" => by_last_played(pick(&|g| g.favourite)),
            "installed" => by_last_played(pick(&|g| g.installed)),
            "added" => {
                let org = self.organize();
                let mut v: Vec<(&CollectionGame, &str)> =
                    pick(&|g| org.added(g).is_some()).into_iter().filter_map(|g| Some((g, org.added(g)?))).collect();
                v.sort_by(|a, b| b.1.cmp(a.1));
                v.into_iter().take(20).map(|(g, _)| g).collect()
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
                v.into_iter().take(6).map(|(_, g)| g).collect()
            }
            "forgotten" => {
                let today = today();
                by_last_played(pick(&|g| g.installed && g.last_played.as_deref().and_then(day_number).is_none_or(|d| today - d > 90)))
            }
            "status" => by_last_played(pick(&|g| status_is(lib, g, value))),
            "store" => by_last_played(pick(&|g| g.source_label == value)),
            "platform" => {
                let org = self.organize();
                by_last_played(pick(&|g| org.platform(g) == value))
            }
            "genre" => by_last_played(pick(&|g| g.metadata.as_ref().is_some_and(|m| m.genres.iter().any(|x| x == value)))),
            "category" => by_last_played(pick(&|g| self.categories.contains(value, &g.runner, &g.app_name))),
            "smart" => by_last_played(pick(&|g| self.in_smart(value, g))),
            // In the order the extension published them.
            "ext" => {
                let published = ext_shelf_game_keys(kind);
                let by_key: HashMap<&str, &'a CollectionGame> = games.iter().map(|g| (g.key.as_str(), *g)).collect();
                self.collapse_copies(lib, published.iter().filter_map(|k| by_key.get(k.as_str()).copied()).collect())
            }
            _ => Vec::new(),
        }
    }
}

fn fxhash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}
