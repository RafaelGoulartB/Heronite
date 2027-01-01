//! Covers of the library's games on the pages beside the Collection: the row
//! of a store's or an emulator's games, and the tiles Settings → Library is
//! made of. All of them share one texture cache.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Weak};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::FacetKind;
use heronite_data::ui_state::UiState;
use heronite_data::{AppPaths, CollectionGame, DataPaths, Library};
use heronite_i18n::tr;
use heronite_images::ImageRef;

use super::PageEvent;
use crate::icons::Icon;
use crate::images::ArtChains;
use crate::services::widgets::Covers;
use crate::theme;
use crate::ui::controls::{card, ROW_LABEL_MIN_W};
use crate::ui::icon;

/// The narrowest cover of a [`Shelf`]; they grow to fill the row.
const TILE_MIN: f32 = 92.;
/// The width its covers are asked for: the widest they get, so that resizing
/// the window loads nothing again.
const TILE_ART: f32 = 116.;
const GAP: f32 = 12.;

/// How many covers at least `min` wide go in a row of `room`, and the width
/// that fills it.
pub fn fit(room: f32, min: f32, gap: f32) -> (usize, f32) {
    let n = ((room + gap) / (min + gap)).floor().max(2.);
    (n as usize, ((room - gap * (n - 1.)) / n).floor())
}

/// Height of a cover `w` wide.
fn cover_h(w: f32) -> f32 {
    (w * 4. / 3.).round()
}

/// Where the cover of each game asked for is looked for, by its key; empty for
/// one the library does not have or has no picture of.
pub type Chains = Arc<HashMap<String, Vec<ImageRef>>>;

/// The keys asked for last, and the library ([`GameArt::seen`]) `chains` is of.
struct Asked {
    seen: u64,
    keys: BTreeSet<String>,
    chains: Chains,
}

/// The library on screen in the Collection, for the pages' covers.
pub struct GameArt {
    /// Weak: a reload in the Collection must not leave the old library in memory.
    lib: Weak<Library>,
    /// Grows with each library handed over.
    seen: u64,
    rows: HashMap<Of, Read>,
    asked: Option<Asked>,
    paths: (DataPaths, AppPaths),
    /// Made for the first cover: a window that shows none starts no loader.
    covers: Option<Covers>,
}

struct GameArtGlobal {
    art: Entity<GameArt>,
    /// Filled once per library, only if a store extension is shown.
    extension_counts: OnceCell<HashMap<String, (usize, usize)>>,
}
impl Global for GameArtGlobal {}

impl GameArt {
    pub fn get(data_paths: &DataPaths, app: &AppPaths, cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GameArtGlobal>() {
            return g.art.clone();
        }
        let entity = cx.new(|_| Self {
            lib: Weak::new(),
            seen: 0,
            rows: HashMap::new(),
            asked: None,
            paths: (data_paths.clone(), app.clone()),
            covers: None,
        });
        cx.set_global(GameArtGlobal { art: entity.clone(), extension_counts: OnceCell::new() });
        entity
    }

    /// The Collection loaded `lib`: pages that show games look again.
    pub fn share(lib: &Arc<Library>, app: &AppPaths, cx: &mut App) {
        Self::get(&lib.paths, app, cx).update(cx, |a, cx| {
            a.lib = Arc::downgrade(lib);
            a.seen += 1;
            if let Some(covers) = &mut a.covers {
                covers.library_changed();
            }
            cx.notify();
        });
        cx.global_mut::<GameArtGlobal>().extension_counts.take();
    }

    /// The store list needs fresh counts on a reload, even on pages without a shelf.
    pub fn watch_library<V: 'static>(cx: &mut Context<V>) {
        cx.observe_global::<GameArtGlobal>(|_, cx| cx.notify()).detach();
    }

    /// Games visible on this extension's shelf and how many are installed.
    pub fn extension_counts(ext_id: &str, cx: &App) -> Option<(usize, usize)> {
        let lib = Self::library(cx)?;
        let counts = cx.global::<GameArtGlobal>().extension_counts.get_or_init(|| count_extensions(&lib));
        Some(counts.get(ext_id).copied().unwrap_or_default())
    }

    /// The games of `of`: read off the UI thread (a picture on a slow disk is
    /// looked for there). Until then, the ones of the library before that are
    /// still in this one and not hidden since.
    fn row(&mut self, of: &Of, cx: &mut Context<Self>) -> Option<Arc<Row>> {
        let read = self.rows.get(of);
        if read.is_none_or(|r| r.seen != self.seen) {
            if let Some(lib) = self.lib.upgrade() {
                let row = read.and_then(|r| r.row.as_deref()).map(|r| Arc::new(r.still_in(&lib)));
                let (of, seen) = (of.clone(), self.seen);
                self.rows.insert(of.clone(), Read { seen, row });
                cx.spawn(async move |this, cx| {
                    let (of, row) = cx.background_spawn(async move { (of.clone(), Row::read(&of, lib)) }).await;
                    this.update(cx, |this, cx| {
                        if let Some(read) = this.rows.get_mut(&of).filter(|r| r.seen == seen) {
                            read.row = Some(Arc::new(row));
                            // The row before was asked for its pictures meanwhile, with the old sources.
                            if let Some(covers) = &mut this.covers {
                                covers.library_changed();
                            }
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        self.rows.get(of)?.row.clone()
    }

    /// The library on screen in the Collection; `None` while it loads.
    pub fn library(cx: &App) -> Option<Arc<Library>> {
        cx.try_global::<GameArtGlobal>()?.art.read(cx).lib.upgrade()
    }

    /// Where to look for the covers of `keys` (`runner_appName`), read off the
    /// UI thread: a key that is not there yet was not looked for so far.
    pub fn chains(&mut self, keys: BTreeSet<String>, cx: &mut Context<Self>) -> Chains {
        if self.asked.as_ref().is_none_or(|a| a.seen != self.seen || a.keys != keys) {
            if let Some(lib) = self.lib.upgrade() {
                let chains = self.asked.take().map(|a| a.chains).unwrap_or_default();
                self.asked = Some(Asked { seen: self.seen, keys: keys.clone(), chains });
                let seen = self.seen;
                cx.spawn(async move |this, cx| {
                    let (keys, chains) = cx
                        .background_spawn(async move {
                            let art = ArtChains::new(lib);
                            let chains: HashMap<_, _> = keys.iter().map(|key| (key.clone(), art.cover(key))).collect();
                            (keys, chains)
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        if let Some(asked) = this.asked.as_mut().filter(|a| a.seen == seen && a.keys == keys) {
                            asked.chains = Arc::new(chains);
                            // The games had their old sources meanwhile (as in `row`).
                            if let Some(covers) = &mut this.covers {
                                covers.library_changed();
                            }
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        self.asked.as_ref().map(|a| a.chains.clone()).unwrap_or_default()
    }

    /// The cover found through `chain` (`key` names its game), `w` wide;
    /// `None` while it loads.
    pub fn cover(&mut self, key: &str, chain: &[ImageRef], w: f32, scale: f32, cx: &mut Context<Self>) -> Option<ImageSource> {
        self.covers(cx).get_chain(key, chain, w, cover_h(w), scale)
    }

    fn covers(&mut self, cx: &mut Context<Self>) -> &mut Covers {
        let (data_paths, app) = &self.paths;
        self.covers.get_or_insert_with(|| Covers::new(data_paths, app, cx, |a: &mut Self| a.covers.as_mut().expect("made with its loader")))
    }

    /// [`Self::cover`], blurred beyond recognition.
    pub fn veiled(&mut self, key: &str, chain: &[ImageRef], w: f32, cx: &mut Context<Self>) -> Option<ImageSource> {
        self.covers(cx).get_blurred(key, chain, w, cover_h(w), 13., 0.9)
    }

    /// Frees the covers no longer drawn.
    pub fn trim(&mut self, window: &mut Window) {
        if let Some(covers) = &mut self.covers {
            covers.drop_evicted(window);
        }
    }

    /// The page that showed covers went out of sight: frees them all.
    pub fn release(window: &mut Window, cx: &mut App) {
        if let Some(art) = cx.try_global::<GameArtGlobal>().map(|g| g.art.clone()) {
            art.update(cx, |a, _| {
                if let Some(covers) = &mut a.covers {
                    covers.forget(window);
                }
            });
        }
    }
}

/// A game's cover, `w` wide, with rounded corners; without one, a tile with
/// its `title`, or a faint mark where the name is under it already (`None`).
pub fn cover_tile(src: Option<ImageSource>, title: Option<&str>, w: f32) -> Div {
    let radius = px(theme::r_item());
    let tile = div().relative().flex_none().w(px(w)).h(px(cover_h(w))).rounded(radius).overflow_hidden().bg(theme::ink_a(0.07));
    let empty = |tile: Div| tile.flex().items_center().justify_center().p(px(8.));
    match (src, title) {
        (Some(src), _) => tile.child(img(src).size_full().object_fit(ObjectFit::Cover).rounded(radius)),
        (None, None) => empty(tile).child(icon(Icon::SportsEsports, px(w * 0.3), theme::ink_a(0.22))),
        (None, Some(title)) => empty(tile).child(
            div()
                .w_full()
                .text_center()
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(theme::W_BOLD)
                .text_color(theme::text_muted())
                .child(title.to_string()),
        ),
    }
}

fn count_extensions(lib: &Library) -> HashMap<String, (usize, usize)> {
    let mut counts = HashMap::new();
    for game in lib.games.iter().filter(|g| !g.hidden) {
        if let Some(id) = game.extension_store_owner() {
            let (total, installed) = counts.entry(id.to_owned()).or_insert((0, 0));
            *total += 1;
            *installed += usize::from(game.installed);
        }
    }
    counts
}

/// Which games a [`Shelf`] shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Of {
    /// The ones the Collection's Store filter lists under this name, the games
    /// of other stores linked to Steam included.
    Store(&'static str),
    /// The extension's own games, even if another store shares its name.
    Extension { id: String, name: &'static str },
    /// The ones one emulator starts.
    Emulator(String),
    /// Every emulated game.
    Emulated,
}

impl Of {
    fn has(&self, g: &CollectionGame) -> bool {
        let emulated = g.launch_kind.as_deref() == Some("emulator");
        let emulator = || g.meta.as_deref().filter(|_| emulated)?.emulator_id.as_deref().filter(|id| !id.is_empty());
        match self {
            Of::Store(name) => g.facets[FacetKind::Store.index()].iter().any(|i| i.value.as_ref() == *name),
            Of::Extension { id, .. } => g.extension_store_owner() == Some(id.as_str()),
            Of::Emulator(id) => emulator() == Some(id.as_str()),
            Of::Emulated => emulator().is_some(),
        }
    }

    /// Makes `ui` filter the Collection by these games and by nothing else.
    /// `emulators`: the name of the emulator of each game, by its key.
    pub fn filter(&self, lib: &Library, emulators: &HashMap<String, String>, ui: &mut UiState) {
        ui.clear_filters();
        match self {
            Of::Store(name) => ui.facet_filters.store = vec![name.to_string()],
            Of::Extension { id, name } => {
                ui.facet_filters.store = vec![name.to_string()];
                ui.facet_filters.store_owner = Some(id.clone());
            }
            Of::Emulator(_) | Of::Emulated => {
                let names = lib.games.iter().filter(|g| self.has(g)).filter_map(|g| emulators.get(&g.key).cloned());
                ui.emulators = names.collect::<BTreeSet<_>>().into_iter().collect();
            }
        }
    }
}

#[derive(Clone)]
struct Shown {
    key: String,
    title: String,
    installed: bool,
    chain: Vec<ImageRef>,
}

/// The first games of an [`Of`], and how many there are.
struct Row {
    games: Vec<Shown>,
    total: usize,
}

/// The row last read, and the library ([`GameArt::seen`]) it is of.
struct Read {
    seen: u64,
    row: Option<Arc<Row>>,
}

/// The most covers a row can need (an ultrawide window's column is not wider).
const MOST: usize = 16;

/// How many covers fit, reserving the last tile for "See all" when needed.
fn layout(total: usize, width: f32) -> (usize, f32) {
    let (per, w) = fit(width, TILE_MIN, GAP);
    let per = per.min(MOST);
    (if total > per { per - 1 } else { per }, w)
}

pub(super) fn has_more_tile(total: usize, width: f32) -> bool {
    total > layout(total, width).0
}

impl Row {
    /// The installed games of `of`, then the ones played last, then by name.
    /// Hidden games are never in it.
    fn read(of: &Of, lib: Arc<Library>) -> Self {
        let mut games: Vec<&Arc<CollectionGame>> = lib.games.iter().filter(|g| !g.hidden && of.has(g)).collect();
        let total = games.len();
        games.sort_by(|a, b| {
            b.installed.cmp(&a.installed).then_with(|| b.last_played.cmp(&a.last_played)).then_with(|| a.sort_key.cmp(&b.sort_key))
        });
        let chains = ArtChains::new(lib.clone());
        let shown = |g: &Arc<CollectionGame>| Shown {
            key: g.key.clone(),
            title: g.title.clone(),
            installed: g.installed,
            chain: chains.cover(&g.key),
        };
        Self { games: games.into_iter().take(MOST).map(shown).collect(), total }
    }

    /// The row without the games `lib` does not have, or hides.
    fn still_in(&self, lib: &Library) -> Self {
        let games: Vec<Shown> = self.games.iter().filter(|g| lib.get(&g.key).is_some_and(|g| !g.hidden)).cloned().collect();
        Self { total: self.total - (self.games.len() - games.len()), games }
    }
}

/// A row of the games of a store or an emulator.
pub struct Shelf {
    of: Of,
    art: Entity<GameArt>,
}

impl Shelf {
    pub fn new<V: 'static>(of: Of, data_paths: &DataPaths, app: &AppPaths, cx: &mut Context<V>) -> Self {
        let art = GameArt::get(data_paths, app, cx);
        cx.observe(&art, |_, _, cx| cx.notify()).detach();
        Self { of, art }
    }

    /// Shows these games from now on.
    pub fn set(&mut self, of: Of) {
        self.of = of;
    }

    /// Whether the Collection shows the game `key` now: it is there, and not
    /// hidden while hidden games do not show.
    pub fn in_sight(&self, key: &str, cx: &App) -> bool {
        self.art.read(cx).lib.upgrade().is_some_and(|lib| lib.get(key).is_some())
    }

    /// How many of its games are in the Collection, once they were read.
    pub fn count(&self, cx: &mut App) -> Option<usize> {
        self.art.update(cx, |a, cx| a.row(&self.of, cx)).map(|r| r.total)
    }

    /// The row, `width` wide; nothing while the library has none of its games.
    pub fn render<V: EventEmitter<PageEvent> + 'static>(&self, width: f32, window: &mut Window, cx: &mut Context<V>) -> Option<Div> {
        let games = self.art.update(cx, |a, cx| a.row(&self.of, cx)).filter(|r| !r.games.is_empty())?;
        let (shown, w) = layout(games.total, width);
        let scale = window.scale_factor();
        let mut row = div().flex().gap(px(GAP));
        for g in games.games.iter().take(shown) {
            let src = self.art.update(cx, |a, cx| a.cover(&g.key, &g.chain, TILE_ART, scale, cx));
            let key = g.key.clone();
            let tip = if g.installed { format!("{} \u{b7} {}", g.title, tr!("Installed")) } else { g.title.clone() };
            row = row.child(
                div()
                    .id(SharedString::from(format!("shelf-{}", g.key)))
                    .cursor_pointer()
                    .rounded(px(theme::r_item()))
                    .hover(|s| s.opacity(0.85))
                    .tooltip(crate::ui::tooltip(tip))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(PageEvent::ShowGame(key.clone()))))
                    .child(cover_tile(src, Some(&g.title), w)),
            );
        }
        if games.total > shown {
            let of = self.of.clone();
            row = row.child(
                div()
                    .id("shelf-more")
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .w(px(w))
                    .h(px(cover_h(w)))
                    .rounded(px(theme::r_item()))
                    .bg(theme::ink_a(0.06))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ink_a(0.11)))
                    .text_size(px(13.))
                    .text_color(theme::text_primary())
                    .child(icon(Icon::GridView, px(20.), theme::accent()))
                    .child(div().px(px(6.)).text_center().child(tr!("See all")))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(PageEvent::ShowGames(of.clone())))),
            );
        }
        self.art.update(cx, |a, _| a.trim(window));
        Some(row)
    }
}

/// The card a store or an emulator page opens with: `title` and how many
/// games there are, what to do with them, a row of their covers, and `rows`.
pub fn games_card(
    title: &'static str,
    line: impl Into<SharedString>,
    actions: impl IntoElement,
    settings: Option<Stateful<Div>>,
    covers: Option<Div>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(16.))
        .gap_y(px(10.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_grow(1.)
                .flex_basis(px(ROW_LABEL_MIN_W))
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .text_size(px(17.))
                        .line_height(px(22.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::text_primary())
                        .child(title),
                )
                .child(div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(line.into())),
        )
        .child(div().flex_none().max_w_full().child(actions));
    // Keep settings in the top right even when the actions wrap below the title.
    let head = match settings {
        Some(gear) => div().flex().items_start().gap(px(8.)).child(head.flex_1().min_w_0()).child(gear.mt(px(5.))),
        None => head,
    };
    let first =
        div().flex().flex_col().gap(px(14.)).pt(px(14.)).pb(px(if covers.is_some() { 16. } else { 14. })).child(head).children(covers);
    card(std::iter::once(first.into_any_element()).chain(rows)).mt(px(12.))
}

/// The room of a [`games_card`]'s covers in a column `width` wide.
pub fn covers_width(width: f32) -> f32 {
    width - 34.
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use heronite_data::collection::InstallFilter;
    use heronite_data::ui_state::UiState;
    use heronite_data::{json_store, DataPaths, Library};
    use serde_json::{json, Value};

    use super::{fit, Of};

    #[test]
    fn covers_fill_the_row_they_are_in_and_never_wrap() {
        for room in 250..2000 {
            let room = room as f32;
            let (n, w) = fit(room, 92., 12.);
            let taken = n as f32 * w + (n - 1) as f32 * 12.;
            assert!(w >= 92. && taken <= room && room - taken < n as f32, "{room}: {n} of {w}");
            let full = n.min(super::MOST);
            assert!(!super::has_more_tile(full, room));
            assert!(super::has_more_tile(full + 1, room));
        }
    }

    #[test]
    fn extension_counts_and_covers_follow_the_owner_and_skip_hidden_games_and_plain_sideloads() {
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let ids = ["installed", "listed", "hidden", "other", "manual"];
        let games: Vec<_> = ids.iter().map(|id| json!({"runner": "sideload", "app_name": id, "title": id})).collect();
        json_store::write(&paths.sideload_library(), &json!({ "games": games })).unwrap();
        let mut meta = json!({"games": {}});
        for id in ids {
            let owner = if id == "other" { "other-library" } else { "my-library" };
            let source = if id == "manual" { "manual" } else { "ext:mine" };
            meta["games"][id] = json!({"appName": id, "runner": "sideload", "pluginId": owner, "source": source});
        }
        json_store::write(&paths.local_meta(), &meta).unwrap();
        let mut lib = Library::load(&paths).unwrap();
        for game in &mut lib.games {
            let g = Arc::make_mut(game);
            g.installed = g.app_name == "installed";
            g.hidden = g.app_name == "hidden";
        }
        let counts = super::count_extensions(&lib);
        assert_eq!(counts["my-library"], (2, 1));
        assert_eq!(counts["other-library"], (1, 0));
        let of = Of::Extension { id: "my-library".into(), name: "My Store" };
        let visible: Vec<_> = lib.games.iter().filter(|g| !g.hidden && of.has(g)).map(|g| g.app_name.as_str()).collect();
        assert_eq!(visible, ["installed", "listed"]);
        let mut ui = UiState::default();
        of.filter(&lib, &HashMap::new(), &mut ui);
        assert_eq!(ui.facet_filters.store, ["My Store"]);
        // Both extensions have the same source and neither needs to agree
        // with the name that was loaded for the store facet.
        let saved = heronite_data::ui_state::ViewFilters::from_value(&ui.view_filters().to_value());
        for game in &lib.games {
            assert_eq!(heronite_data::collection::matches_facets(game, &saved.facet_filters), of.has(game));
        }
        ui.toggle_facet(heronite_data::collection::FacetKind::Store, "My Store");
        assert!(ui.facet_filters.store_owner.is_none());
        assert!(!ui.facet_filters.is_active());
    }

    #[test]
    fn see_all_filters_by_every_game_of_the_shelf_and_by_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let ids = ["a", "b", "c", "native"];
        let games: Vec<Value> = ids.iter().map(|id| json!({"runner": "sideload", "app_name": id, "title": id})).collect();
        json_store::write(&paths.sideload_library(), &json!({ "games": games })).unwrap();
        // The last one was an emulator's before: it starts its own program now.
        let meta =
            |id: &str, emulator: &str, kind: &str| json!({"appName": id, "runner": "sideload", "launchKind": kind, "emulatorId": emulator});
        let metas = json!({"games": {
            "a": meta("a", "pcsx2", "emulator"),
            "b": meta("b", "rpcs3", "emulator"),
            "c": meta("c", "rpcs3", "emulator"),
            "native": meta("native", "xemu", "executable"),
        }});
        json_store::write(&paths.local_meta(), &metas).unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.games.len(), 4);
        let names = [("a", "PCSX2"), ("b", "RPCS3"), ("c", "RPCS3"), ("native", "xemu")];
        let emulators: HashMap<String, String> = names.map(|(id, name)| (format!("sideload_{id}"), name.to_string())).into();
        let mut ui = UiState { install_filter: InstallFilter::Installed, systems: vec!["Wii".into()], ..Default::default() };
        Of::Emulated.filter(&lib, &emulators, &mut ui);
        assert_eq!(ui.emulators, ["PCSX2", "RPCS3"]);
        assert!(ui.systems.is_empty() && ui.install_filter == InstallFilter::All);
        Of::Emulator("rpcs3".into()).filter(&lib, &emulators, &mut ui);
        assert_eq!(ui.emulators, ["RPCS3"]);
        Of::Store("GOG").filter(&lib, &emulators, &mut ui);
        assert!(ui.emulators.is_empty() && ui.facet_filters.store == ["GOG"]);
    }
}
