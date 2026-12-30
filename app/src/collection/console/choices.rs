use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::collection::{search_score, FacetKind};
use heronite_data::console_theme::SORT_SERIES_RELEASE;
use heronite_data::organize::{series_release_order, title_order, Organize};
use heronite_data::text::{facet_key, locale_cmp};
use heronite_data::{CollectionGame, Library};
use heronite_i18n::tr;

use super::super::CollectionView;
use super::layouts::{category_options, status_options, Filters, SORT};
use super::sources::{has_genre, keys};
use crate::collection::view_filters::category_label;
use crate::console::picker::{Choice, Picked, Picker};
use crate::icons::Icon;

/// A filter whose value is one of a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Pick {
    Sort,
    Status,
    Category,
    Store,
    System,
    Genre,
}

impl Pick {
    /// The ones the Filters panel lists under "Filter by", in its order.
    pub(super) const FILTERS: [Pick; 5] = [Pick::Status, Pick::Category, Pick::Store, Pick::System, Pick::Genre];

    pub(super) fn label(self) -> &'static str {
        match self {
            Pick::Sort => tr!("Sort"),
            Pick::Status => tr!("Status"),
            Pick::Category => tr!("Category"),
            Pick::Store => tr!("Store"),
            Pick::System => tr!("System"),
            Pick::Genre => tr!("Genre"),
        }
    }

    pub(super) fn icon(self) -> Icon {
        match self {
            Pick::Sort => Icon::ViewList,
            Pick::Status => Icon::Flag,
            Pick::Category => Icon::Folder,
            Pick::Store => Icon::Storefront,
            Pick::System => Icon::SportsEsports,
            Pick::Genre => Icon::Label,
        }
    }

    /// Whether it narrows the games in `f` (Sort never does).
    pub(super) fn active(self, f: &Filters) -> bool {
        match self {
            Pick::Sort => false,
            Pick::Status => f.status > 0,
            Pick::Category => f.category > 0 || f.group > 0,
            _ => self.named(f).is_some(),
        }
    }

    fn facet(self) -> Option<FacetKind> {
        match self {
            Pick::Store => Some(FacetKind::Store),
            Pick::Genre => Some(FacetKind::Genre),
            _ => None,
        }
    }

    /// The name picked for a Store, System or Genre.
    fn named(self, f: &Filters) -> Option<&str> {
        match self {
            Pick::Store => f.store.as_deref(),
            Pick::System => f.system.as_deref(),
            Pick::Genre => f.genre.as_deref(),
            _ => None,
        }
    }

    fn named_mut(self, f: &mut Filters) -> Option<&mut Option<String>> {
        match self {
            Pick::Store => Some(&mut f.store),
            Pick::System => Some(&mut f.system),
            Pick::Genre => Some(&mut f.genre),
            _ => None,
        }
    }
}

/// Which filters [`CollectionView::passing`] checks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    All,
    /// All but one (a list counting its own values).
    AllBut(Pick),
    /// That one alone (Show and Favourites are not checked).
    Only(Pick),
}

impl Check {
    /// Whether the filter `pick` is checked (`None`: Show and Favourites).
    fn on(self, pick: Option<Pick>) -> bool {
        match self {
            Check::All => true,
            Check::AllBut(p) => pick != Some(p),
            Check::Only(p) => pick == Some(p),
        }
    }
}

fn search_tokens(search: &str) -> Vec<String> {
    let folded = heronite_data::fuzzy::fold(search.trim());
    heronite_data::fuzzy::tokens(&folded).into_iter().map(str::to_owned).collect()
}

/// Orders `games` as [`Filters::sort`] asks (see [`SORT`]); ties A–Z.
pub(super) fn sort_games(games: &mut [&CollectionGame], sort: usize, org: &Organize) {
    match sort {
        1 => games.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| title_order(a, b))),
        2 => games.sort_by(|a, b| b.playtime_minutes.cmp(&a.playtime_minutes).then_with(|| title_order(a, b))),
        // The day each game entered the library (`heronite_data::added`), newest first; none last.
        3 => {
            games.sort_by(|a, b| title_order(a, b));
            // Stable: the same day stays A–Z.
            games.sort_by_cached_key(|g| std::cmp::Reverse(org.added(g)));
        }
        SORT_SERIES_RELEASE => games.sort_by(|a, b| series_release_order(a, b)),
        _ => games.sort_by(|a, b| title_order(a, b)),
    }
}

/// Order the filtered copies, preserving a shelf's own order until another
/// sort is chosen. Search relevance takes precedence over either order.
fn ordered_keys(mut games: Vec<&CollectionGame>, f: &Filters, org: &Organize, search: &str) -> Vec<SharedString> {
    if f.shelf_sort() != Some(f.sort) {
        sort_games(&mut games, f.sort, org);
    }
    let tokens = search_tokens(search);
    if !tokens.is_empty() {
        // Same search as the desktop Collection; stable, so the sort orders ties.
        let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
        let mut scored: Vec<(i32, &CollectionGame)> = games.into_iter().filter_map(|g| search_score(g, &tokens).map(|s| (s, g))).collect();
        scored.sort_by_key(|s| std::cmp::Reverse(s.0));
        games = scored.into_iter().map(|(_, g)| g).collect();
    }
    keys(games)
}

/// The stores, systems or genres of `games`, A–Z, each once (as first spelt).
fn names_of(pick: Pick, games: &[Arc<CollectionGame>], org: &Organize) -> Vec<String> {
    let mut seen: HashMap<String, String> = HashMap::new();
    for g in games {
        match pick.facet() {
            Some(kind) => {
                for i in &g.facets[kind.index()] {
                    seen.entry(i.key.to_string()).or_insert_with(|| i.value.to_string());
                }
            }
            // The systems are the app's own names: one spelling each.
            None => {
                let system = org.platform(g);
                seen.entry(system.clone()).or_insert(system);
            }
        }
    }
    let mut names: Vec<String> = seen.into_values().collect();
    names.sort_by(|a, b| locale_cmp(a, b));
    names
}

/// The store, system and genre a list asks for (those `check` checks).
struct Named<'f> {
    store: Option<String>,
    genre: Option<String>,
    system: Option<&'f str>,
    shelf: Option<(Pick, &'f str)>,
}

impl<'f> Named<'f> {
    fn new(f: &'f Filters, check: Check) -> Self {
        let on = |p: Pick| check.on(Some(p)) && f.shelf_pick != Some(p);
        Self {
            store: f.store.as_deref().filter(|_| on(Pick::Store)).map(facet_key),
            genre: f.genre.as_deref().filter(|_| on(Pick::Genre)).map(facet_key),
            system: f.system.as_deref().filter(|_| on(Pick::System)),
            shelf: f.shelf_pick.filter(|&p| check.on(Some(p))).and_then(|p| Some((p, p.named(f)?))),
        }
    }

    fn passes(&self, g: &CollectionGame, org: &Organize) -> bool {
        let has = |kind: FacetKind, key: &Option<String>| {
            key.as_ref().is_none_or(|k| g.facets[kind.index()].iter().any(|i| i.key.as_ref() == k.as_str()))
        };
        let shelf = match self.shelf {
            Some((Pick::Store, name)) => g.source_label == name,
            Some((Pick::Genre, name)) => has_genre(g, name),
            _ => true,
        };
        shelf
            && has(FacetKind::Store, &self.store)
            && has(FacetKind::Genre, &self.genre)
            && self.system.is_none_or(|s| org.platform(g) == s)
    }
}

impl CollectionView {
    pub(super) fn pick_values(&self, pick: Pick, source: &str, f: &Filters) -> Vec<SharedString> {
        let Some(lib) = self.lib.as_ref() else { return Vec::new() };
        let any = |text: &'static str, names: Arc<Vec<String>>| -> Vec<SharedString> {
            std::iter::once(SharedString::from(text)).chain(names.iter().map(|n| SharedString::from(n.clone()))).collect()
        };
        match pick {
            Pick::Sort => SORT
                .iter()
                .map(|s| SharedString::from(heronite_i18n::tr(s)))
                .chain((f.shelf_sort() == Some(SORT.len())).then(|| SharedString::from(tr!("Default order"))))
                .collect(),
            Pick::Status => status_options(lib),
            Pick::Category => category_options(&self.categories)
                .into_iter()
                .map(|c| match c {
                    None => SharedString::from(tr!("Any category")),
                    Some(name) => category_label(&name).into(),
                })
                .chain(self.smart_groups.groups.iter().map(|g| SharedString::from(g.name.clone())))
                .collect(),
            Pick::Store | Pick::Genre if f.shelf_pick == Some(pick) => {
                let names = self.cached_values(format!("shelf:{pick:?}:{source}"), || {
                    let games = self.console_copies(source);
                    let names: BTreeSet<&str> = if pick == Pick::Store {
                        games.iter().map(|g| g.source_label).collect()
                    } else {
                        games
                            .iter()
                            .filter_map(|g| g.metadata.as_ref())
                            .flat_map(|m| m.genres.iter().map(String::as_str))
                            .filter(|g| !g.trim().is_empty())
                            .collect()
                    };
                    names.into_iter().map(str::to_owned).collect()
                });
                any(if pick == Pick::Store { tr!("Any store") } else { tr!("Any genre") }, names)
            }
            Pick::Store => any(tr!("Any store"), self.named_values(pick, source)),
            Pick::System => any(tr!("Any system"), self.named_values(pick, source)),
            Pick::Genre => any(tr!("Any genre"), self.named_values(pick, source)),
        }
    }

    pub(super) fn pick_shown(&self, pick: Pick, f: &Filters, source: &str) -> bool {
        let Some(lib) = self.lib.as_ref() else { return false };
        match pick {
            Pick::Sort => true,
            Pick::Status => !lib.statuses.is_empty(),
            Pick::Category => category_options(&self.categories).len() > 1 || !self.smart_groups.is_empty(),
            _ => pick.named(f).is_some() || self.named_values(pick, source).len() > 1,
        }
    }

    /// The stores, systems or genres of the games of `source` ([`names_of`]).
    fn named_values(&self, pick: Pick, source: &str) -> Arc<Vec<String>> {
        self.cached_values(format!("{pick:?}:{source}"), || names_of(pick, &self.console_copies(source), &self.organize()))
    }

    pub(super) fn pick_index(&self, pick: Pick, f: &Filters, values: &[SharedString]) -> usize {
        let i = match pick {
            Pick::Sort => f.sort,
            Pick::Status => f.status,
            Pick::Category => f.category_pick(category_options(&self.categories).len()),
            _ => pick.named(f).and_then(|name| values.iter().skip(1).position(|v| v.as_ref() == name)).map_or(0, |i| i + 1),
        };
        i.min(values.len().saturating_sub(1))
    }

    pub(super) fn pick_text(&self, pick: Pick, f: &Filters, values: &[SharedString]) -> SharedString {
        let i = self.pick_index(pick, f, values);
        match pick.named(f) {
            Some(name) if i == 0 => SharedString::from(name.to_string()),
            _ => values.get(i).cloned().unwrap_or_default(),
        }
    }

    /// Gives `pick` the value `i` of `values` in `f`.
    pub(super) fn set_pick(&self, pick: Pick, f: &mut Filters, i: usize, values: &[SharedString]) {
        match pick {
            Pick::Sort => f.sort = i,
            Pick::Status => f.status = i,
            Pick::Category => f.set_category_pick(i, category_options(&self.categories).len()),
            _ => {
                if let Some(slot) = pick.named_mut(f) {
                    *slot = values.get(i).filter(|_| i > 0).map(|v| v.to_string());
                }
            }
        }
    }

    pub(crate) fn filtered_keys(&self, f: &Filters, games: &[Arc<CollectionGame>], lib: &Library) -> Vec<SharedString> {
        let games = self.passing(f, Check::All, games.iter().map(|g| g.as_ref()), lib);
        ordered_keys(games, f, &self.organize(), &self.console.search)
    }

    fn passing<'g>(
        &self,
        f: &Filters,
        check: Check,
        games: impl Iterator<Item = &'g CollectionGame>,
        lib: &Library,
    ) -> Vec<&'g CollectionGame> {
        let on = |p: Pick| check.on(Some(p));
        let basic = check.on(None);
        let status = f.status.checked_sub(1).and_then(|i| lib.statuses.get(i)).map(|s| s.id.as_str()).filter(|_| on(Pick::Status));
        let category: BTreeSet<String> =
            category_options(&self.categories).get(f.category).cloned().flatten().filter(|_| on(Pick::Category)).into_iter().collect();
        let group = f.group.checked_sub(1).and_then(|i| self.smart_groups.groups.get(i)).filter(|_| on(Pick::Category));
        let members = group.map(|g| self.group_members(g));
        let org = self.organize();
        let named = Named::new(f, check);
        games
            .filter(|g| {
                !basic
                    || match f.show {
                        1 => g.installed,
                        2 => !g.installed,
                        _ => true,
                    }
            })
            .filter(|g| !basic || !f.favourites || g.favourite)
            .filter(|g| status.is_none_or(|s| g.status_id == s))
            .filter(|g| self.categories.matches(&category, &g.runner, &g.app_name))
            .filter(|g| members.as_ref().is_none_or(|keys| keys.contains(&g.key)))
            .filter(|g| named.passes(g, &org))
            .collect()
    }

    fn pick_counts(
        &self,
        pick: Pick,
        f: &Filters,
        values: &[SharedString],
        games: &[Arc<CollectionGame>],
        lib: &Library,
    ) -> Option<Vec<usize>> {
        if pick == Pick::Sort {
            return None;
        }
        let tokens = search_tokens(&self.console.search);
        let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
        let base: Vec<&CollectionGame> = self
            .passing(f, Check::AllBut(pick), games.iter().map(|g| g.as_ref()), lib)
            .into_iter()
            .filter(|g| tokens.is_empty() || search_score(g, &tokens).is_some())
            .collect();
        let counts = (0..values.len()).map(|i| {
            let mut one = f.clone();
            self.set_pick(pick, &mut one, i, values);
            self.collapse_copies(lib, self.passing(&one, Check::Only(pick), base.iter().copied(), lib)).len()
        });
        Some(counts.collect())
    }

    pub(super) fn open_pick(
        &mut self,
        pick: Pick,
        target: usize,
        source: &str,
        then: fn(&mut Self, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(lib) = self.lib.clone() else { return };
        let f = self.tab_nav(target).grid.filters.clone();
        let values = self.pick_values(pick, source, &f);
        let current = self.pick_index(pick, &f, &values);
        let counts = self.pick_counts(pick, &f, &values, &self.grid_copies(target, source, &f, true), &lib);
        let choices = values
            .iter()
            .enumerate()
            .map(|(i, label)| Choice { label: label.clone(), count: counts.as_ref().and_then(|c| c.get(i).copied()) })
            .collect();
        let picker = cx.new(|_| Picker::new(pick.label(), choices, current));
        let sub = cx.subscribe_in(&picker, window, move |this, _, ev: &Picked, _, cx| {
            this.close_console_overlay(cx);
            let before = this.tab_nav(target).grid.filters.clone();
            let mut f = before.clone();
            this.set_pick(pick, &mut f, ev.0, &values);
            if f != before {
                this.tab_nav(target).grid.filters = f;
                this.keep_grid_filters(target, (before.show, before.favourites));
                then(this, target);
            }
        });
        self.open_console_overlay(&picker, sub, cx);
    }

    pub(super) fn step_pick(&self, pick: Pick, f: &mut Filters, source: &str, dir: isize) {
        let values = self.pick_values(pick, source, f);
        let i = self.pick_index(pick, f, &values);
        // A name the games no longer have reads as "any": ◀ clears it.
        if i == 0 && dir < 0 && pick.named(f).is_some() {
            self.set_pick(pick, f, 0, &values);
            return;
        }
        let j = super::layouts::step(i, values.len(), dir, false);
        if j != i {
            self.set_pick(pick, f, j, &values);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;

    use heronite_data::organize::{GameExtras, Organize};
    use heronite_data::{CollectionGame, DataPaths, Library};

    use super::{names_of, ordered_keys, sort_games, Check, Filters, Named, Pick, SORT, SORT_SERIES_RELEASE};

    fn library() -> Library {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"alpha","title":"Alpha","install":{"platform":"linux"},"extra":{"releaseDate":"1999"}},
              {"runner":"sideload","app_name":"beta","title":"Beta","install":{}},
              {"runner":"sideload","app_name":"gamma","title":"Gamma","install":{},"extra":{"releaseDate":"2001"}}]}"#,
        );
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"delta","title":"Delta","install":{}}],"__timestamp":{"library":"x"}}"#,
        );
        w(
            paths.metadata(),
            r#"{"games":{
              "sideload:alpha":{"appName":"alpha","runner":"sideload","genres":["Action","Puzzle"],"series":"Orbit","releaseDate":"2002"},
              "sideload:gamma":{"appName":"gamma","runner":"sideload","series":"Orbit"},
              "legendary:delta":{"appName":"delta","runner":"legendary","genres":["action"],"series":"Orbit","releaseDate":"2000"}}}"#,
        );
        Library::load(&paths).unwrap()
    }

    fn extras() -> GameExtras {
        let map = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<HashMap<_, _>>();
        GameExtras {
            systems: map(&[("sideload_gamma", "Super Nintendo")]),
            added: map(&[("sideload_alpha", "2026-11-01"), ("sideload_beta", "2026-12-01"), ("legendary_delta", "2026-12-01")]),
            ..Default::default()
        }
    }

    fn titles(games: &[&CollectionGame]) -> Vec<String> {
        games.iter().map(|g| g.title.clone()).collect()
    }

    #[test]
    fn lists_each_store_system_and_genre_once_a_to_z() {
        let lib = library();
        let extras = extras();
        let org = Organize { extras: Some(&extras), ..Default::default() };
        assert_eq!(names_of(Pick::Store, &lib.games, &org), ["Added manually", "Epic Games"]);
        assert_eq!(names_of(Pick::Genre, &lib.games, &org), ["Action", "Puzzle"], "one Action, as first spelt");
        assert_eq!(names_of(Pick::System, &lib.games, &org), ["Linux", "PC", "Super Nintendo"]);
    }

    #[test]
    fn the_store_system_and_genre_picked_narrow_the_games() {
        let lib = library();
        let extras = extras();
        let org = Organize { extras: Some(&extras), ..Default::default() };
        let passing = |f: &Filters, check: Check| {
            let named = Named::new(f, check);
            titles(&lib.games.iter().map(|g| g.as_ref()).filter(|g| named.passes(g, &org)).collect::<Vec<_>>())
        };
        let f = |store: Option<&str>, system: Option<&str>, genre: Option<&str>| Filters {
            store: store.map(str::to_owned),
            system: system.map(str::to_owned),
            genre: genre.map(str::to_owned),
            ..Filters::default()
        };
        assert_eq!(passing(&f(Some("Epic Games"), None, None), Check::All), ["Delta"]);
        assert_eq!(passing(&f(None, None, Some("Action")), Check::All), ["Alpha", "Delta"], "any spelling");
        assert_eq!(passing(&f(None, Some("Super Nintendo"), None), Check::All), ["Gamma"]);
        assert_eq!(passing(&f(None, Some("PC"), None), Check::All), ["Beta", "Delta"]);
        let both = f(Some("Epic Games"), Some("Linux"), Some("Puzzle"));
        assert_eq!(passing(&both, Check::All), Vec::<String>::new());
        assert_eq!(passing(&both, Check::AllBut(Pick::Store)), ["Alpha"]);
        assert_eq!(passing(&both, Check::Only(Pick::Genre)), ["Alpha"]);
    }

    #[test]
    fn a_shelf_uses_the_source_name_even_if_the_store_or_genre_facet_differs() {
        let lib = library();
        let org = Organize::default();
        let epic = lib.get("legendary_delta").unwrap();
        let mut f = Filters { store: Some("Epic".into()), shelf_pick: Some(Pick::Store), ..Default::default() };
        assert!(Named::new(&f, Check::All).passes(epic, &org));
        let local = lib.get("sideload_alpha").unwrap();
        assert!(!Named::new(&f, Check::All).passes(local, &org));
        assert!(Named::new(&f, Check::AllBut(Pick::Store)).passes(local, &org));
        f = Filters { genre: Some("Action".into()), shelf_pick: Some(Pick::Genre), ..Default::default() };
        assert!(!Named::new(&f, Check::All).passes(epic, &org));
        f.shelf_pick = None;
        assert!(Named::new(&f, Check::All).passes(epic, &org));
    }

    #[test]
    fn reliquary_game_boy_systems_agree_across_desktop_console_and_smart_categories() {
        use heronite_data::json_store;
        use heronite_data::organize::{group_games, GroupBy};
        use heronite_data::smart_groups::{Cond, Facts, Field, Op, Rule};
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        json_store::write(
            &paths.emulators(),
            &json!({"emulators": [{
                "id":"retroarch-instance", "definitionId":"retroarch", "name":"RetroArch", "profiles":[
                    {"id":"gb", "platformId":"nintendo_gameboy", "platformName":"Game Boy"},
                    {"id":"gbc", "platformId":"nintendo_gameboycolor", "platformName":"Game Boy Color"},
                    {"id":"gba", "platformId":"nintendo_gameboyadvance", "platformName":"Game Boy Advance"}
                ]
            }]}),
        )
        .unwrap();
        let mut games = Vec::new();
        let mut meta = serde_json::Map::new();
        let mut add = |app: &str, launch: &str, profile: &str, platform: &str, extension: &str| {
            games.push(json!({"runner":"sideload", "app_name":app, "title":app, "install":{"platform":"linux"}}));
            let source = if launch == "emulator" { "emulator" } else { "manual" };
            meta.insert(
                app.into(),
                json!({"appName":app, "runner":"sideload", "launchKind":launch, "source":source,
                    "emulatorId":"retroarch-instance", "emulatorProfileId":profile, "platformId":platform,
                    "selectedRomPath":format!("/roms/{app}.{extension}")}),
            );
        };
        for n in 0..554 {
            add(&format!("gbc-{n:03}"), "emulator", "gbc", "nintendo_gameboycolor", "gbc");
        }
        add("gb", "emulator", "gb", "nintendo_gameboy", "gb");
        add("gba", "emulator", "gba", "nintendo_gameboyadvance", "gba");
        add("orphan", "emulator", "deleted", "unrecognised_console", "chd");
        add("native-with-stale-link", "executable", "gbc", "nintendo_gameboycolor", "bin");
        games.push(json!({"runner":"sideload", "app_name":"native-linux", "title":"Native Linux", "install":{"platform":"linux"}}));
        meta.insert(
            "native-linux".into(),
            json!({"appName":"native-linux", "runner":"sideload", "launchKind":"executable", "source":"manual"}),
        );
        let record: serde_json::Map<_, _> = meta
            .keys()
            .map(|app| {
                (
                    format!("sideload:{app}"),
                    json!({"appName":app, "runner":"sideload", "platforms":["Game Boy", "Game Boy Color", "Game Boy Advance", "Linux"]}),
                )
            })
            .collect();
        json_store::write(&paths.sideload_library(), &json!({"games":games})).unwrap();
        json_store::write(&paths.local_meta(), &json!({"games":meta})).unwrap();
        json_store::write(&paths.metadata(), &json!({"games":record})).unwrap();
        let files = [paths.sideload_library(), paths.local_meta(), paths.metadata(), paths.emulators()];
        let before = files.each_ref().map(|path| fs::read(path).unwrap());

        let lib = Library::load(&paths).unwrap();
        let extras = crate::collection::organize::game_extras(&lib, &paths, dir.path());
        let settings = crate::collection::organize::system_extras(&lib);
        assert_eq!(extras.systems, settings.systems);
        assert_eq!(extras.system_ids, settings.system_ids);
        assert_eq!(before, files.each_ref().map(|path| fs::read(path).unwrap()));
        let org = Organize { extras: Some(&extras), ..Default::default() };
        let groups = group_games(&lib.games, GroupBy::Platform, &org);
        let counts: HashMap<_, _> = groups.iter().map(|g| (g.name.as_str(), g.games.len())).collect();
        let expected = [("Game Boy", 1), ("Game Boy Advance", 1), ("Game Boy Color", 554), ("Linux", 2), ("Other", 1)];
        assert_eq!(counts, HashMap::from(expected));

        let facts = Facts { organize: org, wiki: None, updates: None, today: chrono::Local::now().date_naive() };
        assert_eq!(names_of(Pick::System, &lib.games, &org), expected.map(|(name, _)| name));
        let settings_org = Organize { extras: Some(&settings), ..Default::default() };
        let theme_facts =
            crate::console::theme_rows::Facts::build(&lib, &Default::default(), &Default::default(), |g| settings_org.platform(g));
        assert_eq!(theme_facts.platforms, expected.map(|(name, _)| name));
        for (name, count) in expected {
            let filters = Filters { system: Some(name.into()), ..Default::default() };
            let named = Named::new(&filters, Check::All);
            let group = groups.iter().find(|g| g.name == name).unwrap();
            let console: Vec<_> = lib.games.iter().filter(|g| named.passes(g, &org)).map(|g| &g.key).collect();
            assert_eq!(console, group.games.iter().map(|g| &g.key).collect::<Vec<_>>(), "console filter {name}");
            assert_eq!(console.len(), count);
            let expected_id = match name {
                "Game Boy" => Some("nintendo_gameboy"),
                "Game Boy Advance" => Some("nintendo_gameboyadvance"),
                "Game Boy Color" => Some("nintendo_gameboycolor"),
                "Other" => Some("other"),
                _ => None,
            };
            assert!(group.games.iter().all(|g| org.system_id(g) == expected_id));
            let rule = Rule::Cond(Cond::new(Field::System, Op::In(vec![name.into()])));
            let smart: Vec<_> = lib.games.iter().filter(|g| rule.matches(g, &facts)).map(|g| &g.key).collect();
            if name == "Linux" {
                assert!(smart.is_empty(), "native titles have no emulated System");
                assert!(console.iter().all(|key| !extras.systems.contains_key(*key)));
            } else {
                assert_eq!(smart, console, "smart category {name}");
            }
        }
    }

    #[test]
    fn series_sort_respects_the_current_shelf_and_its_default_order() {
        let lib = library();
        let extras = extras();
        let org = Organize { extras: Some(&extras), ..Default::default() };
        let mut f = Filters { sort: SORT_SERIES_RELEASE, ..Default::default() };
        let games = || lib.games.iter().map(|g| g.as_ref()).collect();
        // Alpha's saved date overrides its store date. Gamma has only a store date.
        assert_eq!(ordered_keys(games(), &f, &org, ""), ["sideload_beta", "legendary_delta", "sideload_gamma", "sideload_alpha"]);
        assert_eq!(ordered_keys(games(), &f, &org, "a")[0], "sideload_alpha");

        // View all keeps a computed or published order, with no Beta on this shelf.
        let keys = ["sideload_gamma", "sideload_alpha", "legendary_delta"];
        let shelf = || keys.iter().map(|k| lib.get(k).unwrap().as_ref()).collect();
        for kind in ["random", "ext:demo.list"] {
            f.shelf = Some((kind.into(), "Picks".into()));
            f.sort = f.shelf_sort().unwrap();
            assert_eq!(f.sort, SORT.len());
            assert_eq!(ordered_keys(shelf(), &f, &org, ""), keys);
            f.sort = SORT_SERIES_RELEASE;
            assert_eq!(ordered_keys(shelf(), &f, &org, ""), ["legendary_delta", "sideload_gamma", "sideload_alpha"]);
            f.sort = f.shelf_sort().unwrap();
            assert_eq!(ordered_keys(shelf(), &f, &org, ""), keys);
        }
    }

    #[test]
    fn recently_added_puts_the_newest_first_and_the_undated_last() {
        let lib = library();
        let extras = extras();
        let org = Organize { extras: Some(&extras), ..Default::default() };
        let mut games: Vec<&CollectionGame> = lib.games.iter().map(|g| g.as_ref()).collect();
        sort_games(&mut games, 3, &org);
        assert_eq!(titles(&games), ["Beta", "Delta", "Alpha", "Gamma"]);
        sort_games(&mut games, 0, &org);
        assert_eq!(titles(&games), ["Alpha", "Beta", "Delta", "Gamma"]);
    }
}
