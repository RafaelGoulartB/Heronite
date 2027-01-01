use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use heronite_i18n::tr;
use serde::{Deserialize, Serialize};

use crate::age_rating::AgeFilter;
use crate::library::CollectionGame;
use crate::models::{CollectionGameMetadata, CompletionStatus, GameInfo};
use crate::organize::{compare_keyed, Keyed, Organize};
use crate::protondb::ProtonDbTier;
use crate::status::{resolve_status_id, status_color_of, status_label, UNKNOWN_GROUP_ID};
use crate::text::{facet_key, locale_cmp, split_names, unique_names};

pub type Game = Arc<CollectionGame>;

/// `InstallFilter` (stored as `all` / `installed` / `uninstalled`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallFilter {
    #[default]
    All,
    Installed,
    Uninstalled,
}

impl InstallFilter {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "all" => Some(Self::All),
            "installed" => Some(Self::Installed),
            "uninstalled" => Some(Self::Uninstalled),
            _ => None,
        }
    }

    pub fn matches(self, installed: bool) -> bool {
        match self {
            Self::All => true,
            Self::Installed => installed,
            Self::Uninstalled => !installed,
        }
    }
}

/// `CollectionSort` (stored as `title` / `lastPlayed` / `playtime`), and the
/// sorts this app adds (see [`crate::organize`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SortMode {
    #[default]
    #[serde(rename = "title")]
    Title,
    #[serde(rename = "lastPlayed")]
    LastPlayed,
    #[serde(rename = "playtime")]
    Playtime,
    #[serde(rename = "dateAdded")]
    DateAdded,
    #[serde(rename = "timesPlayed")]
    TimesPlayed,
    #[serde(rename = "installSize")]
    InstallSize,
    #[serde(rename = "releaseDate")]
    ReleaseDate,
    #[serde(rename = "rating")]
    Rating,
    #[serde(rename = "criticScore")]
    CriticScore,
    #[serde(rename = "protonDb")]
    ProtonDb,
    /// The latest of the last play and the day the game was added.
    #[serde(rename = "recentActivity")]
    RecentActivity,
}

impl SortMode {
    pub const ALL: [SortMode; 11] = [
        SortMode::Title,
        SortMode::LastPlayed,
        SortMode::RecentActivity,
        SortMode::Playtime,
        SortMode::DateAdded,
        SortMode::TimesPlayed,
        SortMode::InstallSize,
        SortMode::ReleaseDate,
        SortMode::Rating,
        SortMode::CriticScore,
        SortMode::ProtonDb,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::LastPlayed => "lastPlayed",
            Self::Playtime => "playtime",
            Self::DateAdded => "dateAdded",
            Self::TimesPlayed => "timesPlayed",
            Self::InstallSize => "installSize",
            Self::ReleaseDate => "releaseDate",
            Self::Rating => "rating",
            Self::CriticScore => "criticScore",
            Self::ProtonDb => "protonDb",
            Self::RecentActivity => "recentActivity",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FacetKind {
    Series,
    Developer,
    Publisher,
    Genre,
    Platform,
    Store,
    Theme,
    Feature,
    #[serde(rename = "gameMode")]
    GameMode,
    Tag,
    /// The user's own fields, as `<field id>:<value>` ([`crate::custom_fields::filter_value`]).
    Custom,
    Language,
}

/// How many kinds there are.
pub(crate) const FACET_COUNT: usize = 12;

/// `FACET_KINDS`, in the order the filter menu lists them.
pub const FACET_KINDS: [FacetKind; FACET_COUNT] = [
    FacetKind::Store,
    FacetKind::Series,
    FacetKind::Developer,
    FacetKind::Publisher,
    FacetKind::Genre,
    FacetKind::Theme,
    FacetKind::Feature,
    FacetKind::GameMode,
    FacetKind::Tag,
    FacetKind::Platform,
    FacetKind::Language,
    FacetKind::Custom,
];

impl FacetKind {
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Series => "series",
            Self::Developer => "developer",
            Self::Publisher => "publisher",
            Self::Genre => "genre",
            Self::Platform => "platform",
            Self::Store => "store",
            Self::Theme => "theme",
            Self::Feature => "feature",
            Self::GameMode => "gameMode",
            Self::Tag => "tag",
            Self::Custom => "custom",
            Self::Language => "language",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        FACET_KINDS.into_iter().find(|k| k.as_str() == value)
    }

    /// The shared filter and smart-category field label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Series => tr!("Series"),
            Self::Developer => tr!("Developer"),
            Self::Publisher => tr!("Publisher"),
            Self::Genre => tr!("Genre"),
            Self::Platform => tr!("Platform"),
            Self::Store => tr!("Store"),
            Self::Theme => tr!("Theme"),
            Self::Feature => tr!("Feature"),
            Self::GameMode => tr!("Game mode"),
            Self::Tag => tr!("Steam tag"),
            Self::Custom => tr!("Custom field"),
            Self::Language => tr!("Supported language"),
        }
    }
}

/// `CollectionFacetFilters`, with several values per kind: a game matches a
/// kind when it has any of its values (Heronite kept one per kind).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FacetFilters {
    pub series: Vec<String>,
    pub developer: Vec<String>,
    pub publisher: Vec<String>,
    pub genre: Vec<String>,
    pub platform: Vec<String>,
    pub store: Vec<String>,
    /// "See all" on an extension store selects its owner. The visible
    /// store name is still used for the chip and ordinary manual filters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_owner: Option<String>,
    pub theme: Vec<String>,
    pub feature: Vec<String>,
    #[serde(rename = "gameMode")]
    pub game_mode: Vec<String>,
    pub tag: Vec<String>,
    pub custom: Vec<String>,
    pub language: Vec<String>,
}

impl FacetFilters {
    pub fn get(&self, kind: FacetKind) -> &[String] {
        match kind {
            FacetKind::Series => &self.series,
            FacetKind::Developer => &self.developer,
            FacetKind::Publisher => &self.publisher,
            FacetKind::Genre => &self.genre,
            FacetKind::Platform => &self.platform,
            FacetKind::Store => &self.store,
            FacetKind::Theme => &self.theme,
            FacetKind::Feature => &self.feature,
            FacetKind::GameMode => &self.game_mode,
            FacetKind::Tag => &self.tag,
            FacetKind::Custom => &self.custom,
            FacetKind::Language => &self.language,
        }
    }

    fn slot(&mut self, kind: FacetKind) -> &mut Vec<String> {
        match kind {
            FacetKind::Series => &mut self.series,
            FacetKind::Developer => &mut self.developer,
            FacetKind::Publisher => &mut self.publisher,
            FacetKind::Genre => &mut self.genre,
            FacetKind::Platform => &mut self.platform,
            FacetKind::Store => &mut self.store,
            FacetKind::Theme => &mut self.theme,
            FacetKind::Feature => &mut self.feature,
            FacetKind::GameMode => &mut self.game_mode,
            FacetKind::Tag => &mut self.tag,
            FacetKind::Custom => &mut self.custom,
            FacetKind::Language => &mut self.language,
        }
    }

    pub fn is_active(&self) -> bool {
        FACET_KINDS.iter().any(|k| !self.get(*k).is_empty())
    }

    /// Selected values, all kinds together.
    pub fn len(&self) -> usize {
        FACET_KINDS.iter().map(|k| self.get(*k).len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        !self.is_active()
    }

    /// Whether `value` is selected (same [`facet_key`]).
    pub fn contains(&self, kind: FacetKind, value: &str) -> bool {
        contains_name(self.get(kind), value)
    }

    /// `toggleFacetFilter`: adds the value, or removes it when selected.
    pub fn toggled(&self, kind: FacetKind, value: &str) -> Self {
        let mut next = self.clone();
        toggle_name(next.slot(kind), value);
        if kind == FacetKind::Store {
            next.store_owner = None;
        }
        next
    }

    /// Renames the selected values of `kind` named like `from` (by
    /// [`facet_key`]) to `to`, or drops them (`None`). True when it changed.
    pub fn rename_values(&mut self, kind: FacetKind, from: &[String], to: Option<&str>) -> bool {
        let keys: HashSet<String> = from.iter().map(|v| facet_key(v)).collect();
        let slot = self.slot(kind);
        if !slot.iter().any(|v| keys.contains(&facet_key(v))) {
            return false;
        }
        let mut next: Vec<String> = Vec::with_capacity(slot.len());
        for v in slot.drain(..) {
            let v = if keys.contains(&facet_key(&v)) { to.map(str::to_owned) } else { Some(v) };
            if let Some(v) = v.filter(|v| !next.iter().any(|n| facet_key(n) == facet_key(v))) {
                next.push(v);
            }
        }
        *slot = next;
        if kind == FacetKind::Store {
            self.store_owner = None;
        }
        true
    }

    /// Drops the selected values of `kind` that `gone` accepts. True when one was.
    pub fn forget_values(&mut self, kind: FacetKind, gone: &dyn Fn(&str) -> bool) -> bool {
        let slot = self.slot(kind);
        let before = slot.len();
        slot.retain(|v| !gone(v));
        let changed = slot.len() != before;
        if changed && kind == FacetKind::Store {
            self.store_owner = None;
        }
        changed
    }

    /// The same values per kind, in any order or spelling.
    pub fn same_as(&self, other: &Self) -> bool {
        self.store_owner == other.store_owner && FACET_KINDS.iter().all(|k| same_names(self.get(*k), other.get(*k)))
    }
}

/// Adds `value` to a filter's selected names, or removes it when one with
/// the same [`facet_key`] is selected ([`FacetFilters::toggled`]).
pub fn toggle_name(names: &mut Vec<String>, value: &str) {
    let key = facet_key(value);
    let before = names.len();
    names.retain(|v| facet_key(v) != key);
    if names.len() == before && !key.is_empty() {
        names.push(value.trim().to_owned());
    }
}

/// Whether `value` is one of a filter's selected names (same [`facet_key`]).
pub fn contains_name(names: &[String], value: &str) -> bool {
    let key = facet_key(value);
    names.iter().any(|v| facet_key(v) == key)
}

/// The same selected names, in any order or spelling.
pub fn same_names(a: &[String], b: &[String]) -> bool {
    let keys = |names: &[String]| names.iter().map(|v| facet_key(v)).collect::<HashSet<_>>();
    keys(a) == keys(b)
}

/// Whether `value` passes a filter's selected names: any of them (by
/// [`facet_key`]), or every value while none is selected. A game without a
/// value passes no selection.
pub fn matches_name(selected: &[String], value: Option<&str>) -> bool {
    if selected.is_empty() {
        return true;
    }
    value.is_some_and(|v| contains_name(selected, v))
}

/// Only the explicit "unrated" selection matches a missing tier when filtering.
pub fn matches_protondb(selected: &[String], tier: Option<ProtonDbTier>) -> bool {
    selected.is_empty()
        || selected.iter().any(|s| match tier {
            Some(t) => ProtonDbTier::parse(s) == Some(t),
            None => s.trim().eq_ignore_ascii_case("unrated"),
        })
}

/// One facet value of a game with its normalised key, interned across games
/// so repeated tags, genres and stores share a single allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetItem {
    pub value: Arc<str>,
    pub key: Arc<str>,
}

/// Deduplicates `(value, key)` pairs during a library load so 40k games with
/// repeated Steam tags and genres share a few hundred `Arc<str>` buffers
/// instead of hundreds of thousands of separate heap `String`s.
#[derive(Default)]
pub(crate) struct FacetInterner {
    by_value: HashMap<String, FacetItem>,
}

impl FacetInterner {
    pub(crate) fn get(&mut self, value: &str) -> FacetItem {
        if let Some(item) = self.by_value.get(value) {
            return item.clone();
        }
        let item = FacetItem { key: Arc::from(facet_key(value)), value: Arc::from(value) };
        self.by_value.insert(value.to_owned(), item.clone());
        item
    }

    pub(crate) fn items(&mut self, values: impl IntoIterator<Item = String>) -> Vec<FacetItem> {
        values.into_iter().map(|v| self.get(&v)).collect()
    }
}

/// Facet values of a game, packed contiguously in one exact-sized slice and
/// indexed by [`FacetKind::index`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFacets {
    items: Box<[FacetItem]>,
    ends: [u16; FACET_COUNT],
}

impl Default for GameFacets {
    fn default() -> Self {
        Self { items: Box::new([]), ends: [0; FACET_COUNT] }
    }
}

impl GameFacets {
    pub(crate) fn from_lists(lists: [Vec<FacetItem>; FACET_COUNT]) -> Self {
        let total: usize = lists.iter().map(Vec::len).sum();
        let mut flat = Vec::with_capacity(total);
        let mut ends = [0u16; FACET_COUNT];
        for (i, list) in lists.into_iter().enumerate() {
            let room = usize::from(u16::MAX).saturating_sub(flat.len());
            flat.extend(list.into_iter().take(room));
            ends[i] = flat.len() as u16;
        }
        Self { items: flat.into_boxed_slice(), ends }
    }

    pub(crate) fn set(&mut self, kind: FacetKind, replacement: Vec<FacetItem>) {
        let idx = kind.index();
        let mut lists: [Vec<FacetItem>; FACET_COUNT] = std::array::from_fn(|i| self[i].to_vec());
        lists[idx] = replacement;
        *self = Self::from_lists(lists);
    }

    pub fn get(&self, kind: FacetKind) -> &[FacetItem] {
        &self[kind.index()]
    }
}

impl std::ops::Index<usize> for GameFacets {
    type Output = [FacetItem];

    fn index(&self, idx: usize) -> &Self::Output {
        let start = if idx == 0 { 0 } else { usize::from(self.ends[idx - 1]) };
        let end = usize::from(self.ends[idx]);
        &self.items[start..end]
    }
}

/// The saved filter value for missing or unrecognised language information.
pub const UNKNOWN_LANGUAGE: &str = "unknown";

/// A language filter stores the stable Steam language ID, never its display
/// name. The label can thus change without breaking saved filters.
pub fn language_facet_label(id: &str) -> &str {
    if id == UNKNOWN_LANGUAGE {
        tr!("Language support incomplete or unknown")
    } else {
        crate::models::supported_language_label(id, heronite_i18n::current().code()).unwrap_or(id)
    }
}

fn language_facets(metadata: Option<&CollectionGameMetadata>, interner: &mut FacetInterner) -> Vec<FacetItem> {
    let Some(languages) = metadata.and_then(|m| m.supported_languages.as_ref()) else {
        return vec![interner.get(UNKNOWN_LANGUAGE)];
    };
    // Provider data is normally deduplicated, but old or edited files may not be.
    let mut seen = HashSet::new();
    let mut incomplete = languages.incomplete;
    let mut items = Vec::new();
    for language in &languages.known {
        if crate::models::supported_language_name(&language.id).is_none() {
            incomplete = true;
        } else if seen.insert(language.id.as_str()) {
            items.push(interner.get(&language.id));
        }
    }
    if incomplete || items.is_empty() {
        items.push(interner.get(UNKNOWN_LANGUAGE));
    }
    items
}

/// `gameFacets`: the Collection metadata wins, the store's own info fills the
/// gaps (developer, genres).
pub fn game_facets(game: &GameInfo, metadata: Option<&CollectionGameMetadata>) -> GameFacets {
    let mut interner = FacetInterner::default();
    GameFacets::from_lists(game_facet_lists(game, metadata, &mut interner))
}

pub(crate) fn game_facet_lists(
    game: &GameInfo,
    metadata: Option<&CollectionGameMetadata>,
    interner: &mut FacetInterner,
) -> [Vec<FacetItem>; FACET_COUNT] {
    let series: Vec<String> =
        metadata.and_then(|m| m.series.as_deref()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).into_iter().collect();
    let developers = match metadata.filter(|m| !m.developers.is_empty()) {
        Some(m) => unique_names(m.developers.iter().map(String::as_str)),
        None => unique_names(split_names(game.developer.as_deref()).iter().map(String::as_str)),
    };
    let publishers = unique_names(metadata.map(|m| m.publishers.as_slice()).unwrap_or(&[]).iter().map(String::as_str));
    let genres = match metadata.filter(|m| !m.genres.is_empty()) {
        Some(m) => unique_names(m.genres.iter().map(String::as_str)),
        None => {
            let from_extra: Vec<String> = game
                .extra
                .as_ref()
                .and_then(|e| e.get("genres"))
                .and_then(|g| g.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            unique_names(from_extra.iter().map(String::as_str))
        }
    };
    let listed =
        |list: fn(&CollectionGameMetadata) -> &[String]| unique_names(metadata.map(list).unwrap_or(&[]).iter().map(String::as_str));
    let platforms = listed(|m| &m.platforms);
    // The stores are known from the overlay (`store_facet`).
    [
        interner.items(series),
        interner.items(developers),
        interner.items(publishers),
        interner.items(genres),
        interner.items(platforms),
        Vec::new(),
        interner.items(listed(|m| &m.themes)),
        interner.items(listed(|m| &m.features)),
        interner.items(listed(|m| &m.game_modes)),
        // Filled from the Steam tags cache at load (`steam_tags`).
        Vec::new(),
        // Filled from `custom_fields` at load.
        Vec::new(),
        language_facets(metadata, interner),
    ]
}

/// Values of the Store facet: the game's source (a Steam entry, `steam-uri`,
/// is a Steam game whatever imported it), plus Steam for a game also owned
/// there. Brand names stay in English.
pub fn store_facet(source: Option<&str>, runner: &str, steam_entry: bool, also_on_steam: bool) -> Vec<FacetItem> {
    let mut interner = FacetInterner::default();
    store_facet_interned(source, runner, steam_entry, also_on_steam, &mut interner)
}

pub(crate) fn store_facet_interned(
    source: Option<&str>,
    runner: &str,
    steam_entry: bool,
    also_on_steam: bool,
    interner: &mut FacetInterner,
) -> Vec<FacetItem> {
    let own = match (source.unwrap_or(""), runner) {
        _ if steam_entry => "Steam",
        ("steam", _) => "Steam",
        ("epic", _) | (_, "legendary") => "Epic Games",
        ("gog", _) | (_, "gog") => "GOG",
        ("amazon", _) | (_, "nile") => "Amazon Games",
        ("itch", _) | (_, "itch") => "itch.io",
        ("xbox", _) => "Xbox",
        (crate::software::SOURCE, _) => heronite_i18n::tr!("Software"),
        (crate::sideload::RECOMP_SOURCE, _) => heronite_i18n::tr!("Recomps"),
        (_, "zoom") => "Zoom Platform",
        ("emulator", _) => heronite_i18n::tr!("Emulated"),
        ("lutris", _) => "Lutris",
        ("bottles", _) => "Bottles",
        ("faugus", _) => "Faugus",
        ("playnite", _) => "Playnite",
        ("galaxy", _) => "GOG Galaxy",
        ("battlenet", _) => "Battle.net",
        ("ea", _) => "EA app",
        ("ubisoft", _) => "Ubisoft Connect",
        ("rockstar", _) => "Rockstar Games",
        ("heroic", _) => "Heroic",
        ("other", _) => heronite_i18n::tr!("Other"),
        _ => heronite_i18n::tr!("Added manually"),
    };
    let mut out = vec![interner.get(own)];
    if also_on_steam && own != "Steam" {
        out.push(interner.get("Steam"));
    }
    out
}

/// `matchesFacets`: every active kind must match one of the game's values
/// (any of the selected ones).
pub fn matches_facets(game: &CollectionGame, filters: &FacetFilters) -> bool {
    if !filters.is_active() {
        return true;
    }
    FACET_KINDS.iter().all(|kind| {
        let selected = filters.get(*kind);
        if *kind == FacetKind::Store && selected.len() == 1 {
            if let Some(owner) = filters.store_owner.as_deref() {
                return game.extension_store_owner() == Some(owner);
            }
        }
        selected.is_empty()
            || selected.iter().any(|s| {
                let wanted = facet_key(s);
                game.facets[kind.index()].iter().any(|item| item.key.as_ref() == wanted)
            })
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetOption {
    pub value: String,
    pub count: usize,
}

/// Value lists with counts for the filter menu, per kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FacetOptions {
    pub series: Vec<FacetOption>,
    pub developer: Vec<FacetOption>,
    pub publisher: Vec<FacetOption>,
    pub genre: Vec<FacetOption>,
    pub platform: Vec<FacetOption>,
    pub store: Vec<FacetOption>,
    pub theme: Vec<FacetOption>,
    pub feature: Vec<FacetOption>,
    pub game_mode: Vec<FacetOption>,
    pub tag: Vec<FacetOption>,
    pub custom: Vec<FacetOption>,
    pub language: Vec<FacetOption>,
}

impl FacetOptions {
    pub fn get(&self, kind: FacetKind) -> &[FacetOption] {
        match kind {
            FacetKind::Series => &self.series,
            FacetKind::Developer => &self.developer,
            FacetKind::Publisher => &self.publisher,
            FacetKind::Genre => &self.genre,
            FacetKind::Platform => &self.platform,
            FacetKind::Store => &self.store,
            FacetKind::Theme => &self.theme,
            FacetKind::Feature => &self.feature,
            FacetKind::GameMode => &self.game_mode,
            FacetKind::Tag => &self.tag,
            FacetKind::Custom => &self.custom,
            FacetKind::Language => &self.language,
        }
    }
}

/// `collectFacetOptions`: first spelling wins, sorted with `localeCompare`.
pub fn collect_facet_options(games: &[Game]) -> FacetOptions {
    let mut buckets: [HashMap<&str, (usize, &str)>; FACET_COUNT] = Default::default();
    // Preserve first-seen order only for the spelling; the output is sorted.
    for game in games {
        for kind in FACET_KINDS {
            let bucket = &mut buckets[kind.index()];
            for item in &game.facets[kind.index()] {
                let entry = bucket.entry(item.key.as_ref()).or_insert((0, item.value.as_ref()));
                entry.0 += 1;
            }
        }
    }
    let finish = |kind: FacetKind| -> Vec<FacetOption> {
        let mut out: Vec<FacetOption> =
            buckets[kind.index()].values().map(|(count, value)| FacetOption { value: (*value).to_owned(), count: *count }).collect();
        if kind == FacetKind::Language {
            out.sort_by(|a, b| locale_cmp(language_facet_label(&a.value), language_facet_label(&b.value)));
        } else {
            out.sort_by(|a, b| locale_cmp(&a.value, &b.value));
        }
        out
    };
    FacetOptions {
        series: finish(FacetKind::Series),
        developer: finish(FacetKind::Developer),
        publisher: finish(FacetKind::Publisher),
        genre: finish(FacetKind::Genre),
        platform: finish(FacetKind::Platform),
        store: finish(FacetKind::Store),
        theme: finish(FacetKind::Theme),
        feature: finish(FacetKind::Feature),
        game_mode: finish(FacetKind::GameMode),
        tag: finish(FacetKind::Tag),
        custom: finish(FacetKind::Custom),
        language: finish(FacetKind::Language),
    }
}

/// The names `names` gives the games (by key), with their games, like
/// [`collect_facet_options`]: first spelling wins, sorted with `localeCompare`.
pub fn collect_name_options(games: &[Game], names: &HashMap<String, String>) -> Vec<FacetOption> {
    let mut bucket: HashMap<String, (usize, &str)> = HashMap::new();
    for name in games.iter().filter_map(|g| names.get(&g.key)).map(|n| n.trim()).filter(|n| !n.is_empty()) {
        bucket.entry(facet_key(name)).or_insert((0, name)).0 += 1;
    }
    let mut out: Vec<FacetOption> = bucket.into_values().map(|(count, value)| FacetOption { value: value.to_owned(), count }).collect();
    out.sort_by(|a, b| locale_cmp(&a.value, &b.value));
    out
}

/// Tag kinds of `collectionTags.ts`.
pub const TAG_KINDS: [&str; 8] = ["series", "developers", "publishers", "genres", "themes", "gameModes", "platforms", "features"];

/// `collectTagOptions`: every known value per tag kind (for the tag editors),
/// sorted; in [`TAG_KINDS`] order.
pub fn collect_tag_options(games: &[Game]) -> Vec<(&'static str, Vec<String>)> {
    let mut buckets: Vec<HashMap<String, String>> = vec![HashMap::new(); TAG_KINDS.len()];
    for game in games {
        let md = game.metadata.as_deref();
        let lists: [Vec<String>; 8] = [
            game.facets[0].iter().map(|i| i.value.to_string()).collect(),
            game.facets[1].iter().map(|i| i.value.to_string()).collect(),
            game.facets[2].iter().map(|i| i.value.to_string()).collect(),
            game.facets[3].iter().map(|i| i.value.to_string()).collect(),
            unique_names(md.map(|m| m.themes.as_slice()).unwrap_or(&[]).iter().map(String::as_str)),
            unique_names(md.map(|m| m.game_modes.as_slice()).unwrap_or(&[]).iter().map(String::as_str)),
            unique_names(md.map(|m| m.platforms.as_slice()).unwrap_or(&[]).iter().map(String::as_str)),
            unique_names(md.map(|m| m.features.as_slice()).unwrap_or(&[]).iter().map(String::as_str)),
        ];
        for (bucket, list) in buckets.iter_mut().zip(lists) {
            for value in list {
                bucket.entry(facet_key(&value)).or_insert(value);
            }
        }
    }
    TAG_KINDS
        .iter()
        .zip(buckets)
        .map(|(kind, bucket)| {
            let mut values: Vec<String> = bucket.into_values().collect();
            values.sort_by(|a, b| locale_cmp(a, b));
            (*kind, values)
        })
        .collect()
}

/// The toolbar state that decides which games the list shows.
#[derive(Debug, Clone, Default)]
pub struct ViewQuery {
    pub search: String,
    pub install: InstallFilter,
    pub facets: FacetFilters,
    pub sort: SortMode,
    /// The sort's order turned around (Z-A, least played, played longest ago).
    pub descending: bool,
    pub favourites_only: bool,
    pub offline_only: bool,
    pub age: AgeFilter,
    pub systems: Vec<String>,
    pub emulators: Vec<String>,
    pub protondb: Vec<String>,
}

/// Whether the game plays without a connection: the library's
/// `canRunOffline` (set per game for Epic, always on for GOG, Amazon and
/// local programs, off for browser games). Emulated games, which have no
/// such flag, run offline.
pub fn runs_offline(game: &CollectionGame) -> bool {
    match game.game.rest.get("canRunOffline").and_then(serde_json::Value::as_bool) {
        Some(flag) => flag,
        None => game.launch_kind.as_deref() == Some("emulator"),
    }
}

/// Search of the Collection screen: every word of the query must match the
/// title or the store's own title, ignoring case and accents, with the
/// palette's tiers (exact, prefix, word start, inside a word, letters in
/// order). `None` when it does not match; higher is better.
pub fn search_score(game: &CollectionGame, tokens: &[&str]) -> Option<i32> {
    let title = crate::fuzzy::fold(&game.title);
    let store_title = crate::fuzzy::fold(&game.game.title);
    let alt = if store_title == title { "" } else { store_title.as_str() };
    crate::fuzzy::score_entry(tokens, &crate::fuzzy::Haystack { title: &title, alt, keywords: "" })
}

/// Install filter + search + facets + the "only" switches, then sort
/// (stable).
pub fn filter_games(games: &[Game], query: &ViewQuery) -> Vec<Game> {
    filter_games_where(games, query, &|_| true)
}

/// [`filter_games`] with one more condition from the app (categories, games
/// with an update). While searching, the best matches come first and the
/// sort orders the ties.
pub fn filter_games_where(games: &[Game], query: &ViewQuery, keep: &dyn Fn(&CollectionGame) -> bool) -> Vec<Game> {
    filter_games_organized(games, query, keep, &Organize::default())
}

pub fn filter_games_organized(games: &[Game], query: &ViewQuery, keep: &dyn Fn(&CollectionGame) -> bool, organize: &Organize) -> Vec<Game> {
    filter_games_in_order::<usize>(games, query, keep, organize, None)
}

/// A column's sort key or an extension's rank, lower first, read
/// once per game listed; a game without one goes last in both directions,
/// and equal ranks go by title.
pub struct RankedOrder<'a, K = usize> {
    pub rank: &'a dyn Fn(&CollectionGame) -> Option<K>,
    pub descending: bool,
}

impl<K: Ord> RankedOrder<'_, K> {
    fn compare(&self, a: (&Option<K>, &CollectionGame), b: (&Option<K>, &CollectionGame)) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        let by_rank = match (a.0, b.0) {
            (Some(x), Some(y)) if self.descending => y.cmp(x),
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        by_rank.then_with(|| locale_cmp(&a.1.title, &b.1.title))
    }
}

/// [`filter_games_organized`] with `order` in the place of the query's sort
/// when it is given. While searching, the best matches still come first.
pub fn filter_games_in_order<K: Ord>(
    games: &[Game],
    query: &ViewQuery,
    keep: &dyn Fn(&CollectionGame) -> bool,
    organize: &Organize,
    order: Option<&RankedOrder<'_, K>>,
) -> Vec<Game> {
    let folded = crate::fuzzy::fold(query.search.trim());
    let tokens = crate::fuzzy::tokens(&folded);
    let extras = organize.extras;
    let kept = games
        .iter()
        .filter(|g| {
            query.install.matches(g.installed)
                && (!query.favourites_only || g.favourite)
                && (!query.offline_only || runs_offline(g))
                && query.age.allows(g.age_rating.as_ref().and_then(|r| r.min_age()))
                && matches_facets(g, &query.facets)
                && matches_name(&query.systems, extras.and_then(|e| e.systems.get(&g.key)).map(String::as_str))
                && matches_name(&query.emulators, extras.and_then(|e| e.emulators.get(&g.key)).map(String::as_str))
                && matches_protondb(&query.protondb, organize.protondb(g))
                && keep(g)
        })
        .filter_map(|g| {
            let score = if tokens.is_empty() { Some(0) } else { search_score(g, &tokens) };
            score.map(|s| (s, g))
        });
    // What each game sorts by is read once, not per comparison.
    match order {
        Some(order) => {
            let mut out: Vec<(i32, Option<K>, &Game)> = kept.map(|(s, g)| (s, (order.rank)(g), g)).collect();
            out.sort_by(|(sa, ra, a), (sb, rb, b)| sb.cmp(sa).then_with(|| order.compare((ra, a), (rb, b))));
            out.into_iter().map(|(_, _, g)| g.clone()).collect()
        }
        None => {
            let mut out: Vec<(i32, Keyed, &Game)> = kept.map(|(s, g)| (s, Keyed::of(g, query.sort, organize), g)).collect();
            out.sort_by(|(sa, ka, _), (sb, kb, _)| sb.cmp(sa).then_with(|| compare_keyed(ka, kb, query.sort, query.descending)));
            out.into_iter().map(|(_, _, g)| g.clone()).collect()
        }
    }
}

/// A section of the grouped list.
#[derive(Debug, Clone)]
pub struct StatusGroup {
    /// Status id, or [`UNKNOWN_GROUP_ID`] for the extra "Other" group.
    pub id: String,
    pub name: String,
    /// Status slug; `None` for "Other" (it has no color dot).
    pub slug: Option<String>,
    pub color: Option<String>,
    pub games: Vec<Game>,
}

impl StatusGroup {
    pub fn is_other(&self) -> bool {
        self.id == UNKNOWN_GROUP_ID && self.slug.is_none()
    }
}

/// `grouped` + the render loop of `index.tsx`: one group per status in
/// `statuses` order (empty ones omitted), then "Other" for games whose status
/// id matches no status. Games keep the order of `filtered`. `statuses` must
/// already be in display order ([`crate::status::load_statuses`]).
pub fn group_by_status(filtered: &[Game], statuses: &[CompletionStatus]) -> Vec<StatusGroup> {
    let mut buckets: Vec<Vec<Game>> = vec![Vec::new(); statuses.len()];
    // Same as `new Map(status.id -> [])`: a repeated id shares the last bucket.
    let mut by_id: HashMap<&str, usize> = HashMap::new();
    for (i, s) in statuses.iter().enumerate() {
        by_id.insert(s.id.as_str(), i);
    }
    let mut unknown = Vec::new();
    for game in filtered {
        let id = resolve_status_id(game.status_raw.as_deref(), statuses);
        match by_id.get(id.as_str()) {
            Some(i) => buckets[*i].push(game.clone()),
            None => unknown.push(game.clone()),
        }
    }
    let mut groups = Vec::new();
    for (i, status) in statuses.iter().enumerate() {
        if by_id.get(status.id.as_str()) != Some(&i) || buckets[i].is_empty() {
            continue;
        }
        groups.push(StatusGroup {
            id: status.id.clone(),
            name: status_label(&status.name).to_string(),
            slug: Some(status.slug.clone()),
            color: status_color_of(status),
            games: std::mem::take(&mut buckets[i]),
        });
    }
    if !unknown.is_empty() {
        groups.push(StatusGroup { id: UNKNOWN_GROUP_ID.into(), name: tr!("Other").into(), slug: None, color: None, games: unknown });
    }
    groups
}

/// Items per group.
pub const RELATED_MAX_ITEMS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelatedKind {
    Series,
    Developer,
    /// Shares genres or themes (and neither series nor developer).
    Similar,
}

/// Genres and themes a game must share with the current one to be similar.
pub const SIMILAR_MIN_SHARED: usize = 2;

#[derive(Debug, Clone)]
pub struct RelatedGroup {
    pub kind: RelatedKind,
    pub games: Vec<Game>,
}

fn has_overlap(current_keys: &HashSet<String>, candidates: &[FacetItem]) -> bool {
    !current_keys.is_empty() && candidates.iter().any(|c| current_keys.contains(c.key.as_ref()))
}

/// `collectRelatedGames` with explicit series/developers of the current game
/// (the Focus passes developers that may come from Steam details).
pub fn related_games(current: &CollectionGame, series: &[String], developers: &[String], games: &[Game]) -> Vec<RelatedGroup> {
    let keys =
        |values: &[String]| -> HashSet<String> { values.iter().map(|v| v.trim()).filter(|v| !v.is_empty()).map(facet_key).collect() };
    let series = keys(series);
    let developers = keys(developers);
    let tastes: HashSet<String> =
        [FacetKind::Genre, FacetKind::Theme].iter().flat_map(|k| current.facets[k.index()].iter().map(|f| f.key.to_string())).collect();
    let mut series_items: Vec<Game> = Vec::new();
    let mut developer_items: Vec<Game> = Vec::new();
    let mut similar_items: Vec<(usize, Game)> = Vec::new();
    for game in games {
        if game.key == current.key {
            continue;
        }
        let same_series = has_overlap(&series, &game.facets[FacetKind::Series.index()]);
        let same_developer = has_overlap(&developers, &game.facets[FacetKind::Developer.index()]);
        if same_series {
            series_items.push(game.clone());
        }
        if same_developer {
            developer_items.push(game.clone());
        }
        if !same_series && !same_developer {
            let shared = [FacetKind::Genre, FacetKind::Theme]
                .iter()
                .flat_map(|k| game.facets[k.index()].iter())
                .filter(|f| tastes.contains(f.key.as_ref()))
                .count();
            if shared >= SIMILAR_MIN_SHARED {
                similar_items.push((shared, game.clone()));
            }
        }
    }
    let finish = |mut list: Vec<Game>| {
        list.sort_by(|a, b| crate::organize::title_order(a, b));
        list.truncate(RELATED_MAX_ITEMS);
        list
    };
    let mut groups = Vec::new();
    if !series_items.is_empty() {
        groups.push(RelatedGroup { kind: RelatedKind::Series, games: finish(series_items) });
    }
    if !developer_items.is_empty() {
        groups.push(RelatedGroup { kind: RelatedKind::Developer, games: finish(developer_items) });
    }
    if !similar_items.is_empty() {
        similar_items.sort_by(|(na, a), (nb, b)| nb.cmp(na).then_with(|| crate::organize::title_order(a, b)));
        similar_items.truncate(RELATED_MAX_ITEMS);
        groups.push(RelatedGroup { kind: RelatedKind::Similar, games: similar_items.into_iter().map(|(_, g)| g).collect() });
    }
    groups
}

/// [`related_games`] using the game's own metadata (no Steam fallback).
pub fn related_games_for(current: &CollectionGame, games: &[Game]) -> Vec<RelatedGroup> {
    let series: Vec<String> = current.series().map(str::to_owned).into_iter().collect();
    let developers: Vec<String> = current.developers().into_iter().map(std::borrow::Cow::into_owned).collect();
    related_games(current, &series, &developers, games)
}

/// `formatPlaytimeMinutes`: `0m`, `45m`, `2h`, `2h 5m`.
pub fn format_playtime_minutes(minutes: u64) -> String {
    if minutes == 0 {
        return tr!("0m").into();
    }
    let (hours, mins) = (minutes / 60, minutes % 60);
    match (hours, mins) {
        (0, m) => tr!("{m}m", m),
        (h, 0) => tr!("{h}h", h),
        (h, m) => tr!("{h}h {m}m", h, m),
    }
}

/// Label under a card: the formatted playtime, or "Not Played".
pub fn playtime_label(minutes: u64) -> String {
    if minutes > 0 {
        format_playtime_minutes(minutes)
    } else {
        tr!("Not Played").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests_support::game;

    fn g(app: &str, title: &str, f: impl FnOnce(&mut crate::library::tests_support::Spec)) -> Game {
        game(app, title, f)
    }

    #[test]
    fn protondb_filters_by_any_selected_tier_and_sorts_unrated_last_both_ways() {
        use crate::organize::GameExtras;
        use crate::protondb::ProtonDbRatings;

        let games = ["1", "2", "3", "4"].map(|id| game(id, id, |s| s.steam_launch = Some(id.into())));
        let extras = GameExtras {
            protondb: ProtonDbRatings::from_map([(2, ProtonDbTier::Borked), (3, ProtonDbTier::Native), (4, ProtonDbTier::Gold)].into()),
            ..Default::default()
        };
        let organize = Organize { extras: Some(&extras), ..Default::default() };
        let run = |descending, selected: &[&str]| {
            let query = ViewQuery {
                sort: SortMode::ProtonDb,
                descending,
                protondb: selected.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            };
            filter_games_organized(&games, &query, &|_| true, &organize).iter().map(|g| g.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(run(false, &[]), ["3", "4", "2", "1"]);
        assert_eq!(run(true, &[]), ["2", "4", "3", "1"]);
        assert_eq!(run(false, &[" GOLD ", "native"]), ["3", "4"]);
        assert_eq!(run(false, &["borked", "Unrated"]), ["2", "1"]);
        assert_eq!(run(false, &["unrated"]), ["1"]);
        assert!(run(false, &["unknown"]).is_empty());
        assert_eq!(serde_json::to_value(SortMode::ProtonDb).unwrap(), "protonDb");
    }

    #[test]
    fn a_ranked_order_puts_the_games_without_a_rank_last_both_ways_and_ties_by_title() {
        let games = vec![g("a", "Zelda", |_| {}), g("b", "alpha", |_| {}), g("c", "Beta", |_| {}), g("d", "Delta", |_| {})];
        let rank = |game: &CollectionGame| match game.app_name.as_str() {
            "a" | "c" => Some(1),
            "b" => Some(0),
            _ => None,
        };
        let listed = |descending: bool, search: &str| {
            let query = ViewQuery { search: search.into(), ..ViewQuery::default() };
            let order = RankedOrder { rank: &rank, descending };
            let out = filter_games_in_order(&games, &query, &|_| true, &Organize::default(), Some(&order));
            out.iter().map(|g| g.app_name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(listed(false, ""), ["b", "c", "a", "d"]);
        assert_eq!(listed(true, ""), ["c", "a", "b", "d"], "turned around, ties still by title, the one without last");
        assert_eq!(listed(false, "delta"), ["d"], "the search still filters");
    }

    #[test]
    fn itch_collection_names_are_not_mislabeled_as_steam_tags() {
        let info = GameInfo {
            runner: "itch".into(),
            app_name: "1".into(),
            extra: Some(serde_json::json!({"itchCollections": ["Backlog", "Favourites", "backlog"]})),
            ..Default::default()
        };
        let facets = game_facets(&info, None);
        assert!(facets[FacetKind::Tag.index()].is_empty());
        let details = crate::focus::Details::compute(&info, None, None, None, None);
        assert_eq!(details.itch_collections, ["Backlog", "Favourites"]);
    }

    #[test]
    fn language_choices_are_stable_distinct_and_combine_with_other_facets() {
        use crate::models::{SupportedLanguage, SupportedLanguages};

        let language = |id: &str, full_audio| SupportedLanguage { id: id.to_owned(), full_audio };
        let list = |known, incomplete| Some(SupportedLanguages { known, incomplete });
        let games = vec![
            g("a", "A", |s| {
                s.supported_languages =
                    list(vec![language("japanese", false), language("japanese", true), language("schinese", false)], false);
                s.custom = vec!["mode:favourite".into()];
                s.genres = vec!["Puzzle".into()];
            }),
            g("b", "B", |s| {
                s.supported_languages = list(vec![language("tchinese", true), language("japanese", true)], true);
                s.genres = vec!["RPG".into()];
            }),
            g("c", "C", |_| {}),
            g("d", "D", |s| {
                s.genres = vec!["Puzzle".into()];
                s.supported_languages = list(vec![language("english", false)], false);
            }),
            g("e", "E", |s| s.supported_languages = list(vec![language("bad-id", false)], false)),
            g("f", "F", |s| s.supported_languages = list(vec![language("english", false), language("bad-id", false)], false)),
            g("g", "G", |s| s.supported_languages = list(vec![], true)),
        ];
        let run = |facets| {
            let query = ViewQuery { facets, ..Default::default() };
            filter_games(&games, &query).iter().map(|g| g.app_name.clone()).collect::<Vec<_>>()
        };
        let language = |id| FacetFilters::default().toggled(FacetKind::Language, id);
        assert_eq!(run(FacetFilters::default()), ["a", "b", "c", "d", "e", "f", "g"]);
        assert_eq!(run(language("japanese")), ["a", "b"]);
        assert_eq!(run(language("schinese")), ["a"]);
        assert_eq!(run(language("tchinese")), ["b"]);
        assert_eq!(run(language("english")), ["d", "f"]);
        assert_eq!(run(language(UNKNOWN_LANGUAGE)), ["b", "c", "e", "f", "g"]);
        assert_eq!(run(language("japanese").toggled(FacetKind::Language, UNKNOWN_LANGUAGE)), ["a", "b", "c", "e", "f", "g"]);
        assert_eq!(run(language("schinese").toggled(FacetKind::Language, "tchinese")), ["a", "b"]);
        assert_eq!(run(language("japanese").toggled(FacetKind::Genre, "Puzzle").toggled(FacetKind::Custom, "mode:favourite")), ["a"]);
        let options = collect_facet_options(&games);
        assert_eq!(options.language.iter().find(|o| o.value == "japanese").unwrap().count, 2);
        assert_eq!(options.language.iter().find(|o| o.value == UNKNOWN_LANGUAGE).unwrap().count, 5);
        assert_eq!(options.custom, vec![FacetOption { value: "mode:favourite".into(), count: 1 }]);
        assert_ne!(language_facet_label("schinese"), language_facet_label("tchinese"));
        assert_ne!(language_facet_label("japanese"), "japanese");
    }

    #[test]
    fn sort_modes_follow_the_tie_breaks() {
        let games = vec![
            g("a", "Zelda", |s| {
                s.minutes = 10;
                s.last_played = Some("2026-01-01T00:00:00.000Z".into());
            }),
            g("b", "alpha", |s| {
                s.minutes = 10;
            }),
            g("c", "Beta", |s| {
                s.minutes = 300;
                s.last_played = Some("2026-05-01T00:00:00.000Z".into());
            }),
            g("d", "Delta", |s| {
                s.minutes = 0;
            }),
        ];
        let titles = |sort| {
            let q = ViewQuery { sort, ..Default::default() };
            filter_games(&games, &q).iter().map(|g| g.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(titles(SortMode::Title), ["alpha", "Beta", "Delta", "Zelda"]);
        assert_eq!(titles(SortMode::Playtime), ["Beta", "alpha", "Zelda", "Delta"]);
        assert_eq!(titles(SortMode::LastPlayed), ["Beta", "Zelda", "alpha", "Delta"]);
    }

    #[test]
    fn search_install_and_facet_filters_combine() {
        let games = vec![
            g("a", "Half-Life", |s| {
                s.installed = true;
                s.developers = vec!["Valve".into()];
                s.genres = vec!["Shooter".into()];
            }),
            g("b", "Portal", |s| {
                s.developers = vec!["Valve".into()];
                s.genres = vec!["Puzzle".into()];
            }),
            g("c", "Ōkami", |s| {
                s.installed = true;
                s.developers = vec!["Clover".into()];
            }),
        ];
        let run = |q: ViewQuery| filter_games(&games, &q).iter().map(|g| g.app_name.clone()).collect::<Vec<_>>();
        assert_eq!(run(ViewQuery { search: "  PORT ".into(), ..Default::default() }), ["b"]);
        assert_eq!(run(ViewQuery { install: InstallFilter::Installed, ..Default::default() }), ["a", "c"]);
        assert_eq!(run(ViewQuery { install: InstallFilter::Uninstalled, ..Default::default() }), ["b"]);
        let facets = FacetFilters::default().toggled(FacetKind::Developer, "valve");
        assert_eq!(run(ViewQuery { facets: facets.clone(), ..Default::default() }), ["a", "b"]);
        let both = facets.toggled(FacetKind::Genre, "Puzzle");
        assert_eq!(run(ViewQuery { facets: both.clone(), ..Default::default() }), ["b"]);
        let either = both.toggled(FacetKind::Genre, "Shooter");
        assert_eq!(run(ViewQuery { facets: either.clone(), ..Default::default() }), ["a", "b"]);
        assert_eq!(either.len(), 3);
        assert!(either.contains(FacetKind::Genre, " shooter "));
        assert!(either.same_as(&facets.toggled(FacetKind::Genre, "shooter").toggled(FacetKind::Genre, "PUZZLE")));
        assert!(both.toggled(FacetKind::Genre, " puzzle ").genre.is_empty());
        assert!(!FacetFilters::default().is_active());

        let options = collect_facet_options(&games);
        assert_eq!(
            options.developer,
            vec![FacetOption { value: "Clover".into(), count: 1 }, FacetOption { value: "Valve".into(), count: 2 }]
        );
        assert_eq!(options.genre.len(), 2);
        assert!(options.series.is_empty());
    }

    #[test]
    fn search_forgives_case_accents_and_missing_letters() {
        let games = vec![
            g("w", "The Witcher 3: Wild Hunt", |_| {}),
            g("o", "Ōkami HD", |_| {}),
            g("p", "Pokémon Legends", |_| {}),
            g("h", "Hollow Knight", |s| s.store_title = Some("HK Game of the Year".into())),
            g("x", "Hitman", |_| {}),
        ];
        let run = |q: &str| {
            filter_games(&games, &ViewQuery { search: q.into(), ..Default::default() })
                .iter()
                .map(|g| g.app_name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(run("okami"), ["o"]);
        assert_eq!(run("POKEMON"), ["p"]);
        assert_eq!(run("witcr"), ["w"], "letters in order");
        assert_eq!(run("wild witcher"), ["w"], "every word, any order");
        assert_eq!(run("year"), ["h"], "the store's own title too");
        assert!(run("zzz").is_empty());
        assert_eq!(run("h"), ["x", "h", "o", "w"]);
    }

    #[test]
    fn ages_up_to_hides_older_games_and_maybe_the_unrated() {
        use crate::age_rating::{AgeRating, RatingSystem};
        use crate::library::tests_support::game_with;
        let rated = |app: &str, system, code: &str| {
            let r = AgeRating::new(system, code, Vec::new()).unwrap();
            game_with(app, "sideload", move |_, _, md, _, _| md.age_ratings = vec![r])
        };
        let games = vec![
            rated("teen", RatingSystem::Esrb, "T"),
            rated("pegi7", RatingSystem::Pegi, "7"),
            game_with("none", "sideload", |_, _, _, _, _| {}),
        ];
        let run = |age: AgeFilter| {
            filter_games(&games, &ViewQuery { age, ..Default::default() }).iter().map(|g| g.app_name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(run(AgeFilter::default()), ["none", "pegi7", "teen"]);
        assert_eq!(run(AgeFilter { max: Some(12), unrated: false }), ["pegi7"]);
        assert_eq!(run(AgeFilter { max: Some(12), unrated: true }), ["none", "pegi7"]);
        assert_eq!(run(AgeFilter { max: Some(16), unrated: false }), ["pegi7", "teen"]);
    }

    #[test]
    fn facet_interner_shares_allocations_and_packed_facets_preserve_slots() {
        let mut interner = FacetInterner::default();
        let a = interner.get("Singleplayer");
        let b = interner.get("Singleplayer");
        assert!(Arc::ptr_eq(&a.value, &b.value));
        assert!(Arc::ptr_eq(&a.key, &b.key));

        let mut lists: [Vec<FacetItem>; FACET_COUNT] = Default::default();
        lists[FacetKind::Genre.index()] = vec![interner.get("Action"), interner.get("RPG")];
        lists[FacetKind::Tag.index()] = vec![a.clone()];
        let mut packed = GameFacets::from_lists(lists);
        assert_eq!(packed[FacetKind::Genre.index()].len(), 2);
        assert_eq!(packed[FacetKind::Tag.index()][0].value.as_ref(), "Singleplayer");
        assert!(packed[FacetKind::Series.index()].is_empty());

        packed.set(FacetKind::Store, vec![interner.get("Steam")]);
        assert_eq!(packed[FacetKind::Store.index()][0].value.as_ref(), "Steam");
        assert_eq!(packed[FacetKind::Genre.index()].len(), 2);
        assert_eq!(packed[FacetKind::Tag.index()].len(), 1);
    }

    #[test]
    fn group_by_status_uses_custom_status_color_when_set() {
        let mut statuses = crate::status::default_statuses();
        let playing = statuses.iter_mut().find(|s| s.id == "playing").unwrap();
        playing.color = Some("#FF55AA".into());
        let games = vec![g("a", "Alpha", |s| s.status = Some("playing".into())), g("b", "Beta", |s| s.status = Some("beaten".into()))];
        let groups = group_by_status(&games, &statuses);
        let playing_g = groups.iter().find(|gr| gr.id == "playing").unwrap();
        let beaten_g = groups.iter().find(|gr| gr.id == "beaten").unwrap();
        assert_eq!(playing_g.color.as_deref(), Some("#ff55aa"));
        assert_eq!(beaten_g.color.as_deref(), Some("#f4d35e"));
    }
}
