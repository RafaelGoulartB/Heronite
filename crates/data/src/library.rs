use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use anyhow::Result;
use heronite_i18n::tr;
use serde_json::Value;

use crate::age_rating::{self, AgeRating, RatingSystem};
use crate::collection::{game_facet_lists, store_facet_interned, FacetInterner, FacetKind, GameFacets};
use crate::copies::{CopiesFile, CopyGroups, Totals};
use crate::custom_fields::CustomFields;
use crate::field_names::NameRules;
use crate::focus::Details;
use crate::json_store;
use crate::models::*;
use crate::paths::DataPaths;
use crate::settings::EffectiveSettings;
use crate::status::{resolve_status_id, sorted_or_default};
use crate::steam_owned::{self, Candidate, FamilyShare, SteamOwnedFile};
use crate::steam_tags::SteamTags;

/// Everything the UI needs about one game. Cheap to share: keep it in an
/// `Arc` ([`Game`](crate::collection::Game)).
#[derive(Debug, Clone)]
pub struct CollectionGame {
    /// `runner_appName`: the key the screen uses for focus and de-duplication.
    pub key: String,
    pub runner: String,
    pub app_name: String,
    /// Came from Epic’s own library cache, not a sideload or another store.
    pub native_epic: bool,
    pub title: String,
    pub sort_key: String,
    pub series_sort_key: Option<Box<str>>,
    pub source_label: &'static str,
    pub installed: bool,
    pub status_raw: Option<String>,
    pub status_id: String,
    pub playtime_minutes: u64,
    pub first_played: Option<String>,
    pub last_played: Option<String>,
    pub favourite: bool,
    pub recent: bool,
    pub hidden: bool,
    pub launch_kind: Option<String>,
    pub steam_app_id: Option<String>,
    pub steam_launch_id: Option<String>,
    /// The same game owned on Steam, for an entry of another source.
    pub steam_link: Option<Box<SteamLink>>,
    /// Key of a separate Steam copy. It has its own launch action and store facet.
    pub steam_copy_key: Option<Box<str>>,
    pub family: Option<Box<FamilyShare>>,
    pub via_steam: bool,
    pub facets: GameFacets,
    pub age_rating: Option<Box<AgeRating>>,

    // Raw models, shared with the stores they came from.
    pub game: Arc<GameInfo>,
    pub overrides: Option<Box<GameOverride>>,
    pub meta: Option<Arc<LocalGameMeta>>,
    pub metadata: Option<Arc<CollectionGameMetadata>>,
    pub art: Option<Arc<CollectionGameArt>>,
    pub sessions: Option<Arc<Vec<LocalGameSession>>>,
}

/// The Steam copy of a game from another source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamLink {
    pub app_id: String,
    pub installed: bool,
}

pub(crate) struct BuildInputs<'a> {
    pub game: GameInfo,
    pub native_epic: bool,
    pub steam: Option<SteamLink>,
    pub family: Option<FamilyShare>,
    pub overrides: Option<GameOverride>,
    pub meta: Option<Arc<LocalGameMeta>>,
    pub metadata: Option<Arc<CollectionGameMetadata>>,
    pub art: Option<Arc<CollectionGameArt>>,
    pub timestamp: Option<&'a TimestampEntry>,
    pub sessions: Option<Arc<Vec<LocalGameSession>>>,
    pub favourite: bool,
    pub recent: bool,
    pub hidden: bool,
    pub statuses: &'a [CompletionStatus],
    pub age_order: &'a [RatingSystem],
    /// What it has in the user's own fields ([`CustomFields::filters_of`]).
    pub custom: Vec<String>,
}

/// Library and Store of a game the Steam Family shares (Valve's name, kept
/// in English like the other store names).
pub const FAMILY_LABEL: &str = "Steam Family";

static EXT_STORE_LABELS: RwLock<BTreeMap<String, &'static str>> = RwLock::new(BTreeMap::new());

/// Sets the name shown for the games of each store extension (`(store, name)`;
/// the source of its games is `ext:<store>`), replacing the earlier ones.
pub fn set_ext_store_labels(labels: &[(String, String)]) -> bool {
    let mut map = EXT_STORE_LABELS.write().unwrap_or_else(|e| e.into_inner());
    let mut next: BTreeMap<String, &'static str> = BTreeMap::new();
    for (store, name) in labels {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        // The same name is not leaked again at each call.
        let label = match map.get(store) {
            Some(old) if *old == name => *old,
            _ => Box::leak(name.to_owned().into_boxed_str()),
        };
        next.insert(store.clone(), label);
    }
    let changed = *map != next;
    *map = next;
    changed
}

/// The name of the store extension a game's `source` (`ext:<store>`) names, while it is installed.
pub fn ext_store_label(source: &str) -> Option<&'static str> {
    let store = source.strip_prefix("ext:")?;
    EXT_STORE_LABELS.read().unwrap_or_else(|e| e.into_inner()).get(store).copied()
}

fn source_label(meta: Option<&LocalGameMeta>, runner: &str) -> &'static str {
    if let Some(source) = meta.map(|m| m.source.as_str()) {
        if let Some(label) = ext_store_label(source) {
            return label;
        }
        match source {
            "steam" => return "Steam",
            "epic" => return "Epic",
            "gog" => return "GOG",
            "amazon" => return "Amazon",
            "xbox" => return "Xbox",
            "emulator" => return tr!("Emulator"),
            "heroic" => return "Heroic",
            "lutris" => return "Lutris",
            "bottles" => return "Bottles",
            "faugus" => return "Faugus",
            "playnite" => return "Playnite",
            "galaxy" => return "GOG Galaxy",
            "itch" => return "itch.io",
            crate::software::SOURCE => return tr!("Software"),
            crate::sideload::RECOMP_SOURCE => return tr!("Recomps"),
            "manual" => return tr!("Local"),
            "other" => return tr!("Other"),
            other => {
                if let Some(client) = crate::clients::Client::from_id(other) {
                    return client.store();
                }
            }
        }
    }
    match runner {
        "legendary" => "Epic",
        "gog" => "GOG",
        "nile" => "Amazon",
        "itch" => "itch.io",
        _ => tr!("Local"),
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|s| !s.is_empty())
}

impl CollectionGame {
    #[cfg(test)]
    pub(crate) fn build(input: BuildInputs<'_>) -> Self {
        let mut interner = FacetInterner::default();
        Self::build_with(input, &mut interner, None, None)
    }

    pub(crate) fn build_with(
        input: BuildInputs<'_>,
        interner: &mut FacetInterner,
        tags: Option<&SteamTags>,
        names: Option<&NameRules>,
    ) -> Self {
        let BuildInputs {
            game,
            native_epic,
            steam,
            family,
            overrides,
            meta,
            metadata,
            art,
            timestamp,
            sessions,
            favourite,
            recent,
            hidden,
            statuses,
            age_order,
            custom,
        } = input;
        let title = display_title(&game, overrides.as_ref(), metadata.as_deref());
        let status_raw = meta.as_deref().and_then(|m| m.completion_status_id.clone()).filter(|s| !s.is_empty());
        let via_steam = !game.is_installed && steam.as_ref().is_some_and(|s| s.installed);
        let steam_app_id = meta
            .as_deref()
            .and_then(|m| m.steam_app_id.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| steam.as_ref().map(|s| s.app_id.clone()));
        let launch_kind = if via_steam {
            Some("steam-uri".to_string())
        } else {
            meta.as_deref().map(|m| m.launch_kind.clone()).filter(|s| !s.is_empty())
        };
        let steam_launch_id = match &steam {
            Some(s) if via_steam => Some(s.app_id.clone()),
            _ if launch_kind.as_deref() == Some("steam-uri") => steam_app_id.clone(),
            _ => None,
        };
        let age_rating = metadata.as_deref().and_then(|m| age_rating::shown(&m.age_ratings, age_order)).cloned().map(Box::new);
        let mut facet_lists = game_facet_lists(&game, metadata.as_deref(), interner);
        facet_lists[FacetKind::Store.index()] = if family.is_some() {
            vec![interner.get(FAMILY_LABEL)]
        } else if let Some(label) = meta.as_deref().and_then(|m| ext_store_label(&m.source)) {
            vec![interner.get(label)]
        } else {
            store_facet_interned(
                meta.as_deref().map(|m| m.source.as_str()),
                &game.runner,
                meta.as_deref().is_some_and(|m| m.launch_kind == "steam-uri"),
                steam.is_some(),
                interner,
            )
        };
        if let Some(tags) = tags {
            let tag_id = steam_app_id
                .as_deref()
                .or_else(|| metadata.as_deref().filter(|m| !not_on_steam(m)).and_then(|m| m.steam_app_id.as_deref()))
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
            tags.apply_into(tag_id, &mut facet_lists);
        }
        if let Some(names) = names {
            names.apply_facet_lists(&mut facet_lists, interner);
        }
        facet_lists[FacetKind::Custom.index()] = interner.items(custom);
        let facets = GameFacets::from_lists(facet_lists);
        let minutes = timestamp.map(|t| t.total_played.get()).filter(|m| *m > 0.0).unwrap_or(0.0);
        let non_empty_owned = |s: &Option<String>| s.clone().filter(|v| !v.is_empty());
        // What Xbox network counted (every device, Heronite's sessions
        // included): the larger total and the later play win.
        let (store_minutes, store_last) = crate::xbox::played(meta.as_deref());
        // Without the time the sessions here left out in the background.
        let store_minutes = crate::models::store_minutes_played(store_minutes, timestamp.map_or(0.0, |t| t.away_minutes()));
        let minutes = minutes.max(store_minutes as f64);
        let last_played = crate::xbox::later(timestamp.and_then(|t| non_empty_owned(&t.last_played)), store_last);
        Self {
            key: format!("{}_{}", game.runner, game.app_name),
            runner: game.runner.clone(),
            app_name: game.app_name.clone(),
            native_epic,
            sort_key: crate::organize::sort_name(sorting_name(metadata.as_deref()).unwrap_or(&title)),
            // The folded facet keeps spellings together. sort_name recognises uppercase Roman numerals.
            series_sort_key: facets[FacetKind::Series.index()]
                .first()
                .map(|s| crate::organize::sort_name(&s.key.to_ascii_uppercase()).into_boxed_str()),
            title,
            source_label: if family.is_some() { FAMILY_LABEL } else { source_label(meta.as_deref(), &game.runner) },
            installed: game.is_installed || via_steam,
            status_id: resolve_status_id(status_raw.as_deref(), statuses),
            status_raw,
            playtime_minutes: minutes.round() as u64,
            first_played: timestamp.and_then(|t| non_empty_owned(&t.first_played)),
            last_played,
            favourite,
            recent,
            hidden,
            launch_kind,
            steam_app_id,
            steam_launch_id,
            steam_link: steam.map(Box::new),
            steam_copy_key: None,
            family: family.map(Box::new),
            via_steam,
            facets,
            age_rating,
            game: Arc::new(game),
            overrides: overrides.map(Box::new),
            meta,
            metadata,
            art,
            sessions,
        }
    }

    /// Computes full Focus details on demand from the underlying store/metadata records.
    pub fn details(&self) -> Details {
        Details::compute(&self.game, self.meta.as_deref(), self.metadata.as_deref(), None, None)
    }

    /// Case-insensitive substring match against `title` (expects `needle_lower`
    /// to already be lowercase). Avoids allocating for ASCII titles.
    pub fn title_contains_lower(&self, needle_lower: &str) -> bool {
        if needle_lower.is_empty() {
            return true;
        }
        if self.title.is_ascii() && needle_lower.is_ascii() {
            let hay = self.title.as_bytes();
            let pat = needle_lower.as_bytes();
            return hay.windows(pat.len()).any(|w| w.eq_ignore_ascii_case(pat));
        }
        self.title.to_lowercase().contains(needle_lower)
    }

    pub fn release_date(&self) -> Option<&str> {
        non_empty(self.metadata.as_deref().and_then(|m| m.release_date.as_deref()))
            .or_else(|| non_empty(self.game.extra.as_ref().and_then(|e| e.get("releaseDate")).and_then(Value::as_str)))
    }

    pub fn critic_score(&self) -> Option<f64> {
        self.metadata.as_deref().and_then(|m| m.critic_score).map(|n| n.get())
    }

    pub fn notes(&self) -> Option<&str> {
        non_empty(self.metadata.as_deref().and_then(|m| m.notes.as_deref()))
            .or_else(|| non_empty(self.meta.as_deref().and_then(|m| m.notes.as_deref())))
    }

    pub fn series(&self) -> Option<&str> {
        non_empty(self.metadata.as_deref().and_then(|m| m.series.as_deref()))
    }

    pub fn install_path(&self) -> Option<&str> {
        crate::focus::effective_install_path(&self.game, self.meta.as_deref())
    }

    pub fn install_size(&self) -> Option<&str> {
        non_empty(self.game.install.install_size.as_deref()).filter(|s| *s != "0")
    }

    pub fn genres(&self) -> Vec<&str> {
        if let Some(m) = self.metadata.as_deref().filter(|m| !m.genres.is_empty()) {
            return m.genres.iter().map(String::as_str).filter(|g| !g.is_empty()).collect();
        }
        self.game
            .extra
            .as_ref()
            .and_then(|e| e.get("genres"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).filter(|g| !g.is_empty()).collect())
            .unwrap_or_default()
    }

    pub fn developers(&self) -> Vec<Cow<'_, str>> {
        if let Some(m) = self.metadata.as_deref().filter(|m| !m.developers.is_empty()) {
            return m.developers.iter().map(|s| Cow::Borrowed(s.as_str())).collect();
        }
        crate::text::split_names(self.game.developer.as_deref()).into_iter().map(Cow::Owned).collect()
    }

    pub fn platforms(&self) -> Vec<String> {
        if let Some(m) = self.metadata.as_deref().filter(|m| !m.platforms.is_empty()) {
            return m.platforms.clone();
        }
        let platform = non_empty(self.game.install.platform.as_deref())
            .map(|p| match p {
                "windows" => "Windows",
                "linux" => "Linux",
                "osx" => "Mac",
                other => other,
            })
            .unwrap_or("PC");
        vec![platform.to_owned()]
    }

    /// The Steam app id whose store tags the game shows: its own (a Steam
    /// game, or one joined to its Steam copy), else the one its metadata
    /// matched (a game from another store that is also on Steam), unless the game was unlinked
    /// from Steam (an older record may still name one).
    pub fn tag_steam_id(&self) -> Option<&str> {
        self.steam_app_id
            .as_deref()
            .or_else(|| self.metadata_steam_id())
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    }

    /// The Steam app id the game's metadata record names, unless the user unlinked the game from
    /// Steam (an older record may still name one): the id every reader of the record uses.
    pub fn metadata_steam_id(&self) -> Option<&str> {
        self.metadata.as_deref().filter(|m| !not_on_steam(m)).and_then(|m| m.steam_app_id.as_deref())
    }

    /// `collectionMetadataKey`: `runner:appName`, with `zoom` stored as
    /// `sideload`.
    pub fn metadata_key(&self) -> String {
        metadata_key(&self.runner, &self.app_name)
    }

    /// `collectionArtKey`: `runner:appName`.
    pub fn art_key(&self) -> String {
        format!("{}:{}", self.runner, self.app_name)
    }

    /// Label under the card cover ("Not Played", "2h 5m").
    pub fn playtime_label(&self) -> String {
        crate::collection::playtime_label(self.playtime_minutes)
    }

    /// The game's own copy is installed (not only its Steam copy): what its
    /// store's actions (update, verify, move, uninstall) go by.
    pub fn store_installed(&self) -> bool {
        self.installed && !self.via_steam
    }

    /// A local Galaxy library entry, including games from its linked platforms.
    pub fn galaxy_release_key(&self) -> Option<&str> {
        let meta = self.meta.as_deref()?;
        if meta.source != crate::launchers::Launcher::Galaxy.id() || meta.launch_kind != crate::launchers::LAUNCH_KIND {
            return None;
        }
        meta.store_game_id.as_deref()
    }

    /// The store records the game's own install at a folder that is no
    /// longer there (deleted, moved or renamed outside the app). One `stat`.
    pub fn install_folder_missing(&self) -> bool {
        matches!(self.runner.as_str(), "legendary" | "gog" | "nile" | "itch")
            && self.store_installed()
            && self.game.install.install_path.as_deref().map(str::trim).is_some_and(|p| !p.is_empty() && !std::path::Path::new(p).exists())
    }

    /// The store client (Battle.net, the EA app...) that installs and starts
    /// the game: it is one of the client's Collection entries.
    pub fn client(&self) -> Option<crate::clients::Client> {
        let meta = self.meta.as_deref().filter(|m| m.launch_kind == crate::clients::LAUNCH_KIND)?;
        crate::clients::Client::from_id(&meta.source)
    }

    /// The game is one of the Xbox app's (a Microsoft Store or PC Game Pass
    /// package, which Windows starts and the Xbox app uninstalls).
    pub fn is_xbox(&self) -> bool {
        self.launch_kind.as_deref() == Some(crate::xbox::LAUNCH_KIND)
    }

    /// A software tool the user has listed with the games: not a game.
    pub fn is_software(&self) -> bool {
        self.launch_kind.as_deref() == Some(crate::software::LAUNCH_KIND)
    }

    /// The Steam app id of the game's installed Steam copy, if any (a Steam
    /// entry, or the Steam twin of another entry).
    pub fn steam_installed_id(&self) -> Option<&str> {
        match &self.steam_link {
            Some(l) if l.installed => Some(&l.app_id),
            Some(_) => None,
            None => self.steam_launch_id.as_deref().filter(|_| self.installed),
        }
    }

    /// Both copies are installed: the game plays its own, and Steam's on request.
    pub fn steam_also_playable(&self) -> Option<&str> {
        self.steam_link.as_ref().filter(|l| l.installed && self.store_installed()).map(|l| l.app_id.as_str())
    }

    /// The game is owned on Steam from another entry and Steam's copy is not installed.
    pub fn steam_installable(&self) -> Option<&str> {
        self.steam_link.as_ref().filter(|l| !l.installed).map(|l| l.app_id.as_str())
    }

    /// The `runner` to store in the overlay for this game
    /// (`zoom` becomes `sideload`).
    pub fn overlay_runner(&self) -> &str {
        if self.runner == "zoom" {
            "sideload"
        } else {
            &self.runner
        }
    }
}

fn display_title(game: &GameInfo, overrides: Option<&GameOverride>, metadata: Option<&CollectionGameMetadata>) -> String {
    metadata
        .and_then(|m| m.title.as_deref())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .or_else(|| overrides.and_then(|o| o.title.clone()).filter(|t| !t.is_empty()))
        .unwrap_or_else(|| game.title.clone())
}

fn sorting_name(metadata: Option<&CollectionGameMetadata>) -> Option<&str> {
    metadata.and_then(|m| m.sort_name.as_deref()).map(str::trim).filter(|t| !t.is_empty())
}

pub fn metadata_key(runner: &str, app_name: &str) -> String {
    format!("{}:{app_name}", if runner == "zoom" { "sideload" } else { runner })
}

#[derive(Debug, Default, serde::Deserialize)]
struct RawGame {
    #[serde(default)]
    runner: String,
    #[serde(default)]
    app_name: String,
    #[serde(default)]
    title: String,
    art_cover: Option<String>,
    art_square: Option<String>,
    art_background: Option<String>,
    art_logo: Option<String>,
    developer: Option<String>,
    #[serde(default)]
    is_installed: bool,
    #[serde(default)]
    install: RawInstall,
    folder_name: Option<String>,
    /// Epic: a game and its DLCs have the same one.
    namespace: Option<String>,
    #[serde(default, rename = "catalogItemId", deserialize_with = "crate::models::lenient::opt_string")]
    catalog_item_id: Option<String>,
    is_linux_native: Option<bool>,
    description: Option<String>,
    extra: Option<Value>,
    acquired: Option<String>,
    /// Kept in `GameInfo::rest` (the game settings show the Cloud saves tab).
    cloud_save_enabled: Option<bool>,
    #[serde(rename = "thirdPartyManagedApp")]
    third_party_managed_app: Option<String>,
    /// Kept in `GameInfo::rest`: the View menu's "Run offline".
    #[serde(rename = "canRunOffline")]
    can_run_offline: Option<bool>,
    #[serde(rename = "heroniteCommand")]
    command: Option<String>,
    #[serde(rename = "heroniteWorkingDir")]
    working_dir: Option<String>,
    /// Kept in `GameInfo::rest`: the address a browser game (or a store extension's `uri` or `steam` game) opens.
    #[serde(rename = "browserUrl")]
    browser_url: Option<String>,
    /// Kept in `GameInfo::rest`: [`crate::models::OTHER_INSTALLS`].
    #[serde(rename = "heroniteOtherInstalls")]
    other_installs: Option<Value>,
    #[serde(default, rename = "heroniteGalaxyAbsent")]
    galaxy_absent: bool,
}

#[derive(Debug, Default, serde::Deserialize)]
struct RawInstall {
    executable: Option<String>,
    platform: Option<String>,
    is_dlc: Option<bool>,
    install_path: Option<String>,
    install_size: Option<String>,
    /// Kept in `InstallInfo::rest`: [`crate::models::ITCH_APP`].
    #[serde(rename = "itchApp")]
    itch_app: Option<Value>,
}

impl From<RawGame> for GameInfo {
    fn from(g: RawGame) -> Self {
        GameInfo {
            runner: g.runner,
            app_name: g.app_name,
            title: g.title,
            art_cover: g.art_cover,
            art_square: g.art_square,
            art_background: g.art_background,
            art_logo: g.art_logo,
            developer: g.developer,
            is_installed: g.is_installed,
            install: InstallInfo {
                executable: g.install.executable,
                platform: g.install.platform,
                is_dlc: g.install.is_dlc,
                install_path: g.install.install_path,
                install_size: g.install.install_size,
                rest: g.install.itch_app.map(|mark| (crate::models::ITCH_APP.to_string(), mark)).into_iter().collect(),
            },
            folder_name: g.folder_name,
            is_linux_native: g.is_linux_native,
            description: g.description,
            extra: g.extra,
            acquired: g.acquired,
            rest: {
                let mut rest = crate::models::Extra::new();
                // Epic's protocol addresses a game by namespace, item and app.
                if let (Some(namespace), Some(item)) = (g.namespace, g.catalog_item_id) {
                    rest.insert("namespace".into(), Value::String(namespace));
                    rest.insert("catalogItemId".into(), Value::String(item));
                }
                if let Some(b) = g.cloud_save_enabled {
                    rest.insert("cloud_save_enabled".to_string(), Value::Bool(b));
                }
                if let Some(app) = g.third_party_managed_app.filter(|s| !s.is_empty()) {
                    rest.insert("thirdPartyManagedApp".to_string(), Value::String(app));
                }
                if let Some(b) = g.can_run_offline {
                    rest.insert("canRunOffline".to_string(), Value::Bool(b));
                }
                if let Some(c) = g.command.filter(|s| !s.trim().is_empty()) {
                    rest.insert(crate::sideload::COMMAND_KEY.to_string(), Value::String(c));
                }
                if let Some(d) = g.working_dir.filter(|s| !s.trim().is_empty()) {
                    rest.insert(crate::sideload::WORKING_DIR_KEY.to_string(), Value::String(d));
                }
                if let Some(url) = g.browser_url.filter(|s| !s.trim().is_empty()) {
                    rest.insert("browserUrl".to_string(), Value::String(url));
                }
                if let Some(folders) = g.other_installs {
                    rest.insert(crate::models::OTHER_INSTALLS.to_string(), folders);
                }
                if g.galaxy_absent {
                    rest.insert(crate::launchers::GALAXY_ABSENT_KEY.into(), Value::Bool(true));
                }
                rest
            },
        }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct RawStore {
    #[serde(default)]
    library: Vec<RawGame>,
    #[serde(default)]
    games: Vec<RawGame>,
    #[serde(default, rename = "__timestamp")]
    timestamp: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp(Vec<Option<(SystemTime, u64)>>);

fn stamp_files(paths: &DataPaths) -> Vec<PathBuf> {
    vec![
        paths.sideload_library(),
        paths.legendary_library(),
        paths.gog_library(),
        paths.nile_library(),
        paths.itch_library(),
        paths.zoom_library(),
        paths.gog_installed(),
        paths.zoom_installed(),
        paths.game_overrides(),
        paths.local_meta(),
        paths.metadata(),
        paths.field_names(),
        paths.art(),
        paths.statuses(),
        paths.collection_settings(),
        paths.sessions(),
        paths.timestamps(),
        paths.store_config(),
        paths.steam_owned(),
        paths.copies(),
        paths.steam_tags(),
        paths.custom_fields(),
    ]
}

fn take_stamp(files: &[PathBuf]) -> FileStamp {
    FileStamp(files.iter().map(|p| std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())))).collect())
}

/// The loaded Collection.
pub struct Library {
    pub paths: DataPaths,
    /// In screen order (sideload, Epic, GOG, Amazon, Zoom), not sorted.
    pub games: Vec<Arc<CollectionGame>>,
    pub statuses: Vec<CompletionStatus>,
    pub settings: EffectiveSettings,
    pub copies: CopyGroups,
    pub age_order: Vec<RatingSystem>,
    /// The user's own fields and what each game has in them.
    pub custom_fields: CustomFields,
    index: HashMap<String, usize>,
    files: Vec<PathBuf>,
    stamp: FileStamp,
    /// Games hidden in Heroic were left out of [`Self::games`] (loaded
    /// without them, and there are some).
    hidden_left_out: bool,
    /// The `app_name`s no list may show because of it: the hidden games, also
    /// the ones no store has now, and their DLCs.
    left_out: HashSet<String>,
}

/// `hidden` and the DLCs of its Epic games, which share their namespace.
fn with_dlcs(hidden: &HashSet<&str>, epic: &[RawGame]) -> HashSet<String> {
    let of = |g: &RawGame| g.namespace.clone().filter(|n| !n.is_empty());
    let spaces: HashSet<String> = epic.iter().filter(|g| hidden.contains(g.app_name.as_str())).filter_map(of).collect();
    let dlcs = epic.iter().filter(|g| g.install.is_dlc == Some(true) && of(g).is_some_and(|n| spaces.contains(&n)));
    hidden.iter().map(|app| app.to_string()).chain(dlcs.map(|g| g.app_name.clone())).collect()
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn cache_list(file: RawStore, key: &str) -> Vec<GameInfo> {
    // `CacheStore.get(key)` answers the fallback (empty) without `__timestamp.<key>`.
    let stamped = file.timestamp.as_ref().and_then(|t| t.get(key)).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    if !stamped {
        return Vec::new();
    }
    let list = if key == "library" { file.library } else { file.games };
    list.into_iter().map(GameInfo::from).collect()
}

fn apply_installed(games: &mut [GameInfo], installed: Vec<InstalledGame>) {
    if installed.is_empty() {
        return;
    }
    let by_name: HashMap<&str, &InstalledGame> = installed.iter().map(|i| (i.app_name.as_str(), i)).collect();
    for game in games {
        if let Some(i) = by_name.get(game.app_name.as_str()) {
            game.install = i.info.clone();
            game.is_installed = true;
        }
    }
}

fn arcs<T>(map: indexmap::IndexMap<String, T>) -> HashMap<String, Arc<T>> {
    map.into_iter().map(|(k, v)| (k, Arc::new(v))).collect()
}

#[derive(Default)]
struct SteamJoins {
    links: HashMap<String, SteamLink>,
    /// Steam entries added by this app, never used, whose game has a twin.
    gone: HashSet<String>,
    /// A store and its Steam entry remain two actionable copies.
    pairs: HashMap<String, String>,
}

/// Whether the record's Steam id is a link to a Steam page: pinned by the user, or found by the
/// exact title (`sourceMatches.steam`, written by the metadata service), as opposed to an id a
/// source such as IGDB reports for the game.
pub fn steam_id_is_a_link(md: &CollectionGameMetadata) -> bool {
    let Some(id) = md.steam_app_id.as_deref().filter(|s| !s.is_empty()) else { return false };
    let Some(m) = md.extra.get("sourceMatches").and_then(|v| v.get("steam")) else { return false };
    m.get("id").and_then(|v| v.as_str()) == Some(id)
        && (m.get("pinned").and_then(|v| v.as_bool()) == Some(true) || m.get("matchedBy").and_then(|v| v.as_str()) == Some("exactTitle"))
}

/// Whether the user unlinked the record's game from Steam (`notOn`, written by the metadata
/// service's Unlink): the game is not on Steam, whatever its title.
pub fn not_on_steam(md: &CollectionGameMetadata) -> bool {
    md.extra.get("notOn").and_then(Value::as_array).is_some_and(|list| list.iter().any(|s| s.as_str() == Some("steam")))
}

fn steam_entry_id<'a>(game: &'a GameInfo, meta: Option<&'a LocalGameMeta>) -> Option<&'a str> {
    let meta = meta.filter(|m| m.launch_kind == "steam-uri")?;
    meta.steam_app_id.as_deref().filter(|s| !s.is_empty()).or_else(|| game.app_name.strip_prefix("steam_"))
}

fn steam_joins(
    games: &[GameInfo],
    owned: &SteamOwnedFile,
    metas: &HashMap<String, Arc<LocalGameMeta>>,
    metadatas: &HashMap<String, Arc<CollectionGameMetadata>>,
    overrides: &indexmap::IndexMap<String, GameOverride>,
    timestamps: &TimestampFile,
    sessions: &HashMap<String, Arc<Vec<LocalGameSession>>>,
    favourites: &HashSet<&str>,
) -> SteamJoins {
    if !owned.known() {
        return SteamJoins::default();
    }
    let titles: Vec<String> = games
        .iter()
        .map(|g| display_title(g, overrides.get(&g.app_name), metadatas.get(&metadata_key(&g.runner, &g.app_name)).map(|m| &**m)))
        .collect();
    let keys: Vec<String> = games.iter().map(|g| format!("{}_{}", g.runner, g.app_name)).collect();
    let candidates: Vec<Candidate<'_>> = games
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let meta = metas.get(&g.app_name).map(|m| &**m);
            let metadata = metadatas.get(&metadata_key(&g.runner, &g.app_name));
            // A link the user made by hand, or a search by name made, is metadata: it never joins
            // the game to a Steam copy (a hand-added Enderal linked to Skyrim's page is not Skyrim).
            let record_id = metadata.filter(|m| !steam_id_is_a_link(m)).and_then(|m| m.steam_app_id.as_deref());
            let steam_ids =
                [meta.and_then(|m| m.steam_app_id.as_deref()), record_id].into_iter().flatten().filter(|s| !s.is_empty()).collect();
            let browser = g.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser"));
            // A game unlinked from Steam joins no Steam copy, not even one of the same title (#606).
            let unlinked = metadata.is_some_and(|m| not_on_steam(m));
            let year = metadata.and_then(|m| m.release_date.as_deref()).and_then(crate::organize::release_ymd).map(|(y, _, _)| y);
            Candidate {
                key: &keys[i],
                title: &titles[i],
                steam_ids,
                steam_entry: steam_entry_id(g, meta),
                // Galaxy's linked games are mirrors. Let copies::groups
                // keep the real Steam entry and its tracked Play action.
                joinable: !browser
                    && !unlinked
                    && meta.is_none_or(|m| {
                        m.launch_kind != "emulator"
                            && m.launch_kind != crate::software::LAUNCH_KIND
                            && m.source != crate::launchers::Launcher::Galaxy.id()
                    }),
                year,
            }
        })
        .collect();
    let mut joins = SteamJoins::default();
    let mut twins = steam_owned::twins(&candidates, owned);
    let stores: HashSet<_> = games
        .iter()
        .zip(&keys)
        .filter(|(g, _)| steam_owned::separate_store(&g.runner, metas.get(&g.app_name).map(AsRef::as_ref)))
        .map(|(_, key)| key.as_str())
        .collect();
    for (g, c) in games.iter().zip(&candidates) {
        let Some(id) = c.steam_entry else { continue };
        let Some(key) = twins.remove(id) else { continue };
        let auto = metas.get(&g.app_name).is_some_and(|m| m.extra.get(steam_owned::AUTO_KEY) == Some(&Value::Bool(true)));
        if !auto {
            // A Steam entry added by hand or by a launcher stays independent.
            continue;
        }
        if stores.contains(key.as_str()) {
            joins.pairs.insert(key, c.key.to_string());
            continue;
        }
        let played = timestamps.get(&g.app_name).is_some_and(|t| t.total_played.get() > 0.0)
            || sessions.get(&g.app_name).is_some_and(|s| !s.is_empty())
            || favourites.contains(g.app_name.as_str());
        if !played {
            joins.gone.insert(c.key.to_string());
            twins.insert(id.to_owned(), key);
        }
    }
    for game in &owned.games {
        if let Some(key) = twins.remove(&game.app_id) {
            joins.links.insert(key, SteamLink { app_id: game.app_id.clone(), installed: game.installed });
        }
    }
    joins
}

impl Library {
    /// Reads every store and builds the Collection list (hidden games left out).
    pub fn load(paths: &DataPaths) -> Result<Library> {
        Self::load_with(paths, false)
    }

    /// Like [`Library::load`]; with `include_hidden` the games hidden in
    /// Heroic stay in the list, flagged [`CollectionGame::hidden`] ("Show
    /// hidden games").
    pub fn load_with(paths: &DataPaths, include_hidden: bool) -> Result<Library> {
        let files = stamp_files(paths);
        let stamp = take_stamp(&files);

        // The two big files (Epic library, sessions/metadata) are parsed on
        // their own threads while the small ones are read here.
        let (legendary, metadata_file, sessions_file, local_meta, rest) = std::thread::scope(|scope| {
            let legendary = scope.spawn(|| json_store::read::<RawStore>(&paths.legendary_library()));
            let metadata_file = scope.spawn(|| json_store::read::<MetadataFile>(&paths.metadata()));
            let sessions_file = scope.spawn(|| json_store::read::<SessionsFile>(&paths.sessions()));
            let local_meta = scope.spawn(|| json_store::read::<LocalMetaFile>(&paths.local_meta()));
            let rest = (|| -> Result<_> {
                let config: StoreConfigFile = json_store::read(&paths.store_config())?;
                let sideload: RawStore = json_store::read(&paths.sideload_library())?;
                let nile: RawStore = json_store::read(&paths.nile_library())?;
                let itch: RawStore = json_store::read(&paths.itch_library())?;
                let gog: RawStore = json_store::read(&paths.gog_library())?;
                let gog_installed: InstalledGamesFile = json_store::read(&paths.gog_installed())?;
                let overrides: GameOverridesFile = json_store::read(&paths.game_overrides())?;
                let art: ArtFile = json_store::read(&paths.art())?;
                let timestamps: TimestampFile = json_store::read(&paths.timestamps())?;
                let statuses: StatusesFile = json_store::read(&paths.statuses())?;
                let settings: CollectionSettingsFile = json_store::read(&paths.collection_settings())?;
                Ok((config, sideload, nile, itch, gog, gog_installed, overrides, art, timestamps, statuses, settings))
            })();
            (
                legendary.join().expect("legendary thread"),
                metadata_file.join().expect("metadata thread"),
                sessions_file.join().expect("sessions thread"),
                local_meta.join().expect("library thread"),
                rest,
            )
        });
        let (config, sideload, nile, itch, gog, mut gog_installed, overrides, art, timestamps, statuses_file, settings_file) = rest?;
        let legendary = legendary?;
        let metadata_file = metadata_file?;
        let sessions_file = sessions_file?;
        let local_meta = local_meta?;

        let zoom_enabled =
            config.settings.as_ref().and_then(|s| s.get("experimentalFeatures")).and_then(|e| e.get("zoomPlatform")).is_some_and(js_truthy);

        let mut gog_games = cache_list(gog, "games");
        apply_installed(&mut gog_games, std::mem::take(&mut gog_installed.installed));
        let mut zoom_games = Vec::new();
        if zoom_enabled {
            let zoom: RawStore = json_store::read(&paths.zoom_library())?;
            let zoom_installed: InstalledGamesFile = json_store::read(&paths.zoom_installed())?;
            zoom_games = cache_list(zoom, "games");
            apply_installed(&mut zoom_games, zoom_installed.installed);
        }

        let statuses = sorted_or_default(statuses_file.statuses);
        let settings = EffectiveSettings::for_paths(paths, &settings_file, &config);
        let age_order = age_rating::board_order(&settings.metadata.age_rating_system, heronite_i18n::current());

        let config_games = config.games.unwrap_or_default();
        let hidden: HashSet<&str> = config_games.hidden.iter().map(|g| g.app_name.as_str()).collect();
        let names_left_out = if include_hidden { HashSet::new() } else { with_dlcs(&hidden, &legendary.library) };
        let favourites: HashSet<&str> = config_games.favourites.iter().map(|g| g.app_name.as_str()).collect();
        let recent: HashSet<&str> = config_games.recent.iter().map(|g| g.app_name.as_str()).collect();

        let metas = arcs(local_meta.games);
        let mut metadata_games = metadata_file.games;
        // Stored records may still say "Macintosh".
        for md in metadata_games.values_mut() {
            md.platforms = crate::text::platform_names(std::mem::take(&mut md.platforms));
        }
        let metadatas = arcs(metadata_games);
        let arts = arcs(art.games);
        let sessions = arcs(sessions_file.sessions);
        let overrides = overrides.overrides;

        // Keep the cache of origin alongside each record until it is built:
        // the runner string alone is not proof of a native Epic record.
        let all = sideload
            .games
            .into_iter()
            .map(GameInfo::from)
            .map(|g| (g, false))
            .chain(cache_list(legendary, "library").into_iter().map(|g| (g, true)))
            .chain(gog_games.into_iter().map(|g| (g, false)))
            .chain(cache_list(nile, "library").into_iter().map(|g| (g, false)))
            .chain(cache_list(itch, "library").into_iter().map(|g| (g, false)))
            .chain(zoom_games.into_iter().map(|g| (g, false)));

        let mut seen: HashSet<String> = HashSet::new();
        let (all, from_epic): (Vec<_>, Vec<_>) =
            all.filter(|(game, _)| game.install.is_dlc != Some(true) && seen.insert(format!("{}_{}", game.runner, game.app_name))).unzip();
        let owned = SteamOwnedFile::read(paths);
        // Match before filtering hidden games. Otherwise a hidden Steam entry looks
        // missing and the other store can pick up its Steam install and badge again.
        let mut joins = steam_joins(&all, &owned, &metas, &metadatas, &overrides, &timestamps, &sessions, &favourites);
        let (kept, left_out): (Vec<_>, Vec<_>) =
            all.into_iter().zip(from_epic).partition(|(game, _)| include_hidden || !hidden.contains(game.app_name.as_str()));

        let names = NameRules::load(paths);
        let custom_fields = CustomFields::load(paths);
        let mut interner = FacetInterner::default();
        let tags = SteamTags::load_interned(
            paths,
            settings.metadata.steam_tags,
            settings.metadata.steam_tag_limit,
            crate::focus::steam_language(heronite_i18n::current().code()),
            &mut interner,
        );
        // Pre-index owned/family Steam app ids so per-game lookup is O(1) instead of O(N).
        let family_shares: HashMap<&str, &FamilyShare> = if owned.known() && !owned.family.is_empty() {
            let owned_ids: HashSet<&str> = owned.games.iter().map(|g| g.app_id.as_str()).collect();
            owned
                .family
                .iter()
                .filter(|g| !owned_ids.contains(g.app_id.as_str()))
                .filter_map(|g| g.share.as_ref().map(|s| (g.app_id.as_str(), s)))
                .collect()
        } else {
            HashMap::new()
        };
        let purchased: HashMap<&str, i64> = owned.games.iter().filter_map(|g| Some((g.app_id.as_str(), g.purchased?))).collect();
        let mut games: Vec<Arc<CollectionGame>> = Vec::with_capacity(kept.len().saturating_sub(joins.gone.len()));
        for (mut game, from_epic_cache) in kept {
            let key = format!("{}_{}", game.runner, game.app_name);
            if joins.gone.contains(&key) {
                continue;
            }
            let app = game.app_name.clone();
            let runner = game.runner.clone();
            let steam_id = steam_entry_id(&game, metas.get(&app).map(|m| &**m));
            let family = steam_id.and_then(|id| family_shares.get(id).copied().cloned());
            let bought = steam_id.and_then(|id| purchased.get(id)).and_then(|at| steam_owned::unix_to_iso(*at));
            game.acquired = game.acquired.or(bought);
            let mut built = CollectionGame::build_with(
                BuildInputs {
                    native_epic: from_epic_cache && runner == "legendary",
                    steam: joins.links.get(&key).cloned(),
                    family,
                    overrides: overrides.get(&app).cloned(),
                    meta: metas.get(&app).cloned(),
                    metadata: metadatas.get(&metadata_key(&runner, &app)).cloned(),
                    art: arts.get(&format!("{runner}:{app}")).cloned(),
                    timestamp: timestamps.get(&app),
                    sessions: sessions.get(&app).cloned(),
                    favourite: favourites.contains(app.as_str()),
                    recent: recent.contains(app.as_str()),
                    hidden: hidden.contains(app.as_str()),
                    statuses: &statuses,
                    age_order: &age_order,
                    custom: custom_fields.filters_of(&key),
                    game,
                },
                &mut interner,
                Some(&tags),
                Some(&names),
            );
            built.steam_copy_key = joins.pairs.remove(&key).map(String::into_boxed_str);
            games.push(Arc::new(built));
        }

        let mut index = HashMap::with_capacity(games.len());
        for (i, g) in games.iter().enumerate() {
            index.insert(g.key.clone(), i);
        }
        let copies = crate::copies::groups(&games, &CopiesFile::read(paths));
        Ok(Library {
            hidden_left_out: !left_out.is_empty(),
            left_out: names_left_out,
            copies,
            paths: paths.clone(),
            games,
            statuses,
            settings,
            age_order,
            custom_fields,
            index,
            files,
            stamp,
        })
    }

    /// Whether games hidden in Heroic were left out (see [`Library::load_with`]):
    /// a reader that must see every game loads it again with them.
    pub fn hidden_left_out(&self) -> bool {
        self.hidden_left_out
    }

    /// Whether `app_name` is hidden here, or a DLC of a game that is.
    pub fn leaves_out(&self, app_name: &str) -> bool {
        self.left_out.contains(app_name)
    }

    /// A game by its `runner_appName` key.
    pub fn get(&self, key: &str) -> Option<&Arc<CollectionGame>> {
        self.index.get(key).map(|i| &self.games[*i])
    }

    /// The copies of the game `key` in their play order (the default first);
    /// just the game when it has no other copy.
    pub fn copies_of(&self, key: &str) -> Vec<&Arc<CollectionGame>> {
        match self.copies.get(key) {
            Some(group) => group.members.iter().filter_map(|k| self.get(k)).collect(),
            None => self.get(key).into_iter().collect(),
        }
    }

    /// The copy that Play starts for the game `key`: the first installed copy
    /// in the play order, else the game itself (whose Play installs it).
    pub fn launch_copy(&self, key: &str) -> Option<&Arc<CollectionGame>> {
        let copies = self.copies_of(key);
        copies.iter().find(|g| g.installed).or_else(|| copies.iter().find(|g| g.key == key)).copied()
    }

    /// The game's figures with every copy (see [`crate::copies::totals`]).
    pub fn copy_totals(&self, key: &str) -> Totals {
        crate::copies::totals(self.copies_of(key).into_iter().map(|g| &**g))
    }

    /// True when any file the library was built from changed since [`Library::load`]
    /// (about 18 `stat` calls; nothing is read).
    pub fn changed_on_disk(&self) -> bool {
        take_stamp(&self.files) != self.stamp
    }

    /// The settings on disk and the files as they are now, when the look of
    /// the background is all that changed since the library was read.
    pub fn background_change(&self) -> Option<(LibraryStamp, EffectiveSettings)> {
        // Before the read, so a later write still counts as a change.
        let now = LibraryStamp { files: self.files.clone(), stamp: take_stamp(&self.files) };
        let settings_file = self.paths.collection_settings();
        let others_same = self.files.iter().zip(self.stamp.0.iter().zip(&now.stamp.0)).all(|(f, (a, b))| a == b || *f == settings_file);
        if !others_same {
            return None;
        }
        let settings = crate::settings::load(&self.paths).ok()?;
        settings.same_but_background(&self.settings).then_some((now, settings))
    }

    /// The state of the files the library was built from, to tell later
    /// whether they changed without keeping the library.
    pub fn stamp(&self) -> LibraryStamp {
        LibraryStamp { files: self.files.clone(), stamp: self.stamp.clone() }
    }
}

/// Games that can appear in the Collection, including hidden ones. The
/// sideload list is the only one that needs no cache timestamp.
pub(crate) fn store_names(file: &std::path::Path, key: Option<&str>) -> Result<impl Iterator<Item = String>> {
    #[derive(Debug, Default, serde::Deserialize)]
    struct SlimInstall {
        is_dlc: Option<bool>,
    }
    #[derive(Debug, Default, serde::Deserialize)]
    struct SlimGame {
        #[serde(default)]
        app_name: String,
        #[serde(default)]
        install: SlimInstall,
    }
    #[derive(Debug, Default, serde::Deserialize)]
    struct SlimStore {
        #[serde(default)]
        library: Vec<SlimGame>,
        #[serde(default)]
        games: Vec<SlimGame>,
        #[serde(default, rename = "__timestamp")]
        timestamp: Option<Value>,
    }

    fn slim_cache(file: SlimStore, key: &str) -> Vec<SlimGame> {
        let stamped = file.timestamp.as_ref().and_then(|t| t.get(key)).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
        if !stamped {
            return Vec::new();
        }
        if key == "library" {
            file.library
        } else {
            file.games
        }
    }

    let store: SlimStore = json_store::read(file)?;
    let list = match key {
        Some(key) => slim_cache(store, key),
        None => store.games,
    };
    Ok(list.into_iter().filter(|g| g.install.is_dlc != Some(true) && !g.app_name.is_empty()).map(|g| g.app_name))
}

/// Reads only the `app_name`s of visible (non-hidden, non-DLC) games across
/// every store. Used by the Linux system tray so refreshing the tray menu does
/// not load the full library, metadata, sessions, or Steam tags into memory.
pub fn load_app_names(paths: &DataPaths) -> Result<HashSet<String>> {
    let config: StoreConfigFile = json_store::read(&paths.store_config())?;
    let zoom_enabled =
        config.settings.as_ref().and_then(|s| s.get("experimentalFeatures")).and_then(|e| e.get("zoomPlatform")).is_some_and(js_truthy);
    let hidden: HashSet<String> = config.games.unwrap_or_default().hidden.into_iter().map(|g| g.app_name).collect();

    let mut names = HashSet::new();
    names.extend(store_names(&paths.sideload_library(), None)?);
    for (file, key) in [
        (paths.legendary_library(), "library"),
        (paths.gog_library(), "games"),
        (paths.nile_library(), "library"),
        (paths.itch_library(), "library"),
    ] {
        names.extend(store_names(&file, Some(key))?);
    }
    if zoom_enabled {
        names.extend(store_names(&paths.zoom_library(), Some("games"))?);
    }
    names.retain(|app| !hidden.contains(app));
    Ok(names)
}

/// [`Library::stamp`]: the library's files as they were when it was loaded.
#[derive(Debug, Clone)]
pub struct LibraryStamp {
    files: Vec<PathBuf>,
    stamp: FileStamp,
}

impl LibraryStamp {
    /// Like [`Library::changed_on_disk`].
    pub fn changed_on_disk(&self) -> bool {
        take_stamp(&self.files) != self.stamp
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use crate::num::JsNum;

    pub fn game_with(
        app: &str,
        runner: &str,
        f: impl FnOnce(&mut GameInfo, &mut CollectionGameArt, &mut CollectionGameMetadata, &mut LocalGameMeta, &mut GameOverride),
    ) -> Arc<CollectionGame> {
        let mut info = GameInfo { runner: runner.into(), app_name: app.into(), title: app.into(), ..Default::default() };
        let mut art = CollectionGameArt::default();
        let mut metadata = CollectionGameMetadata { app_name: app.into(), runner: runner.into(), ..Default::default() };
        let mut meta = LocalGameMeta { app_name: app.into(), runner: runner.into(), ..Default::default() };
        let mut overrides = GameOverride::default();
        f(&mut info, &mut art, &mut metadata, &mut meta, &mut overrides);
        let statuses = crate::status::default_statuses();
        Arc::new(CollectionGame::build(BuildInputs {
            native_epic: info.runner == "legendary",
            game: info,
            steam: None,
            family: None,
            overrides: Some(overrides),
            meta: Some(Arc::new(meta)),
            metadata: Some(Arc::new(metadata)),
            art: Some(Arc::new(art)),
            timestamp: None,
            sessions: None,
            favourite: false,
            recent: false,
            hidden: false,
            statuses: &statuses,
            age_order: &crate::age_rating::board_order(crate::age_rating::AUTO, heronite_i18n::Lang::En),
            custom: Vec::new(),
        }))
    }

    #[derive(Default)]
    pub struct Spec {
        pub installed: bool,
        pub minutes: u64,
        pub last_played: Option<String>,
        pub first_played: Option<String>,
        pub developers: Vec<String>,
        pub genres: Vec<String>,
        pub game_modes: Vec<String>,
        pub supported_languages: Option<crate::models::SupportedLanguages>,
        pub custom: Vec<String>,
        pub series: Option<String>,
        pub sort_name: Option<String>,
        pub status: Option<String>,
        pub runner: Option<String>,
        pub favourite: bool,
        pub offline: Option<bool>,
        pub store_title: Option<String>,
        pub steam_launch: Option<String>,
        pub acquired: Option<String>,
    }

    pub fn game(app: &str, title: &str, f: impl FnOnce(&mut Spec)) -> Arc<CollectionGame> {
        let mut spec = Spec::default();
        f(&mut spec);
        let mut info = GameInfo {
            runner: spec.runner.clone().unwrap_or_else(|| "sideload".into()),
            app_name: app.into(),
            title: spec.store_title.clone().unwrap_or_else(|| title.into()),
            is_installed: spec.installed,
            acquired: spec.acquired.clone(),
            ..Default::default()
        };
        if let Some(offline) = spec.offline {
            info.rest.insert("canRunOffline".into(), offline.into());
        }
        let overrides = spec.store_title.is_some().then(|| GameOverride { title: Some(title.into()), ..Default::default() });
        let has_metadata = !spec.developers.is_empty()
            || !spec.genres.is_empty()
            || !spec.game_modes.is_empty()
            || spec.supported_languages.is_some()
            || spec.series.is_some()
            || spec.sort_name.is_some();
        let metadata = has_metadata.then(|| {
            Arc::new(CollectionGameMetadata {
                app_name: app.into(),
                runner: "sideload".into(),
                developers: spec.developers.clone(),
                genres: spec.genres.clone(),
                game_modes: spec.game_modes.clone(),
                supported_languages: spec.supported_languages,
                series: spec.series.clone(),
                sort_name: spec.sort_name.clone(),
                ..Default::default()
            })
        });
        let meta = (spec.status.is_some() || spec.steam_launch.is_some()).then(|| {
            Arc::new(LocalGameMeta {
                app_name: app.into(),
                runner: "sideload".into(),
                completion_status_id: spec.status.clone(),
                launch_kind: if spec.steam_launch.is_some() { "steam-uri".into() } else { String::new() },
                steam_app_id: spec.steam_launch.clone(),
                ..Default::default()
            })
        });
        let timestamp = TimestampEntry {
            first_played: spec.first_played.clone(),
            last_played: spec.last_played.clone(),
            total_played: JsNum(spec.minutes as f64),
            extra: Default::default(),
        };
        let statuses = crate::status::default_statuses();
        Arc::new(CollectionGame::build(BuildInputs {
            native_epic: info.runner == "legendary",
            game: info,
            steam: None,
            family: None,
            overrides,
            meta,
            metadata,
            art: None,
            timestamp: Some(&timestamp),
            sessions: None,
            favourite: spec.favourite,
            recent: false,
            hidden: false,
            statuses: &statuses,
            age_order: &crate::age_rating::board_order(crate::age_rating::AUTO, heronite_i18n::Lang::En),
            custom: spec.custom,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn empty_directory_loads_an_empty_library() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::load(&DataPaths::at(dir.path())).unwrap();
        assert!(lib.games.is_empty());
        assert_eq!(lib.statuses.len(), 9);
        assert!(!lib.changed_on_disk());
    }

    #[test]
    fn a_new_look_of_the_background_needs_no_reload() {
        use crate::settings::{save_ui, PartialBackground};
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let lib = Library::load(&paths).unwrap();
        let look = |dim| PartialBackground { dimming: Some(dim), ..Default::default() };

        save_ui(&paths, None, Some(&look(41.))).unwrap();
        assert!(lib.changed_on_disk());
        let (seen, settings) = lib.background_change().expect("only the background");
        assert_eq!(settings.background.dimming.get(), 41.);
        assert!(!seen.changed_on_disk());

        // Other settings and other files still ask for a reload.
        save_ui(&paths, Some(!lib.settings.grey_uninstalled_games), Some(&look(42.5))).unwrap();
        assert!(seen.changed_on_disk());
        assert!(lib.background_change().is_none());
        let lib = Library::load(&paths).unwrap();
        fs::create_dir_all(paths.sideload_library().parent().unwrap()).unwrap();
        fs::write(paths.sideload_library(), r#"{"games":[]}"#).unwrap();
        save_ui(&paths, None, Some(&look(43.))).unwrap();
        assert!(lib.background_change().is_none());
    }

    #[test]
    fn a_browser_game_keeps_its_address() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        fs::create_dir_all(paths.sideload_library().parent().unwrap()).unwrap();
        fs::write(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"web","title":"Web","install":{"platform":"Browser"},"browserUrl":"https://play.example.org"},
              {"runner":"sideload","app_name":"none","title":"None","install":{"platform":"Browser"},"browserUrl":""}]}"#,
        )
        .unwrap();
        let lib = Library::load(&paths).unwrap();
        let url = |key: &str| lib.get(key).unwrap().game.rest.get("browserUrl").cloned();
        assert_eq!(url("sideload_web"), Some(Value::String("https://play.example.org".into())));
        assert_eq!(url("sideload_none"), None);
    }

    #[test]
    fn an_itch_game_keeps_the_folders_of_its_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        fs::create_dir_all(paths.itch_library().parent().unwrap()).unwrap();
        fs::write(
            paths.itch_library(),
            r#"{"__timestamp":{"library":"now"},"library":[
              {"runner":"itch","app_name":"10","title":"TIC-80","is_installed":true,"install":{"install_path":"/g/tic80"},"heroniteOtherInstalls":["/g/tic80 2"]},
              {"runner":"itch","app_name":"20","title":"One","is_installed":true,"install":{"install_path":"/g/one"}}]}"#,
        )
        .unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.get("itch_10").unwrap().game.other_installs(), ["/g/tic80 2"]);
        assert!(lib.get("itch_20").unwrap().game.other_installs().is_empty());
    }

    #[test]
    fn small_library_rules() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"a","title":"A","is_installed":true,"install":{}},
              {"runner":"sideload","app_name":"a","title":"A dup","install":{}},
              {"runner":"sideload","app_name":"h","title":"Hidden","install":{}},
              {"runner":"sideload","app_name":"d","title":"Dlc","install":{"is_dlc":true}}]}"#,
        );
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"a","title":"Epic A","namespace":"na","install":{}},
              {"runner":"legendary","app_name":"a-dlc","title":"A DLC","namespace":"na","install":{"is_dlc":true}},
              {"runner":"legendary","app_name":"eh","title":"Epic hidden","namespace":"nh","install":{}},
              {"runner":"legendary","app_name":"eh-dlc","title":"Its DLC","namespace":"nh","install":{"is_dlc":true}}],
                "__timestamp":{"library":"Fri Sep 18 2026"}}"#,
        );
        w(paths.nile_library(), r#"{"library":[{"runner":"nile","app_name":"n","title":"N","install":{}}]}"#);
        w(paths.gog_library(), r#"{"games":[{"runner":"gog","app_name":"g","title":"G","install":{}}],"__timestamp":{"games":"x"}}"#);
        w(paths.gog_installed(), r#"{"installed":[{"appName":"g","install_path":"/games/g","platform":"linux"}]}"#);
        w(
            paths.store_config(),
            r#"{"games":{"hidden":[{"appName":"h","title":"Hidden"},{"appName":"eh","title":"Epic hidden"},{"appName":"gone","title":"Of no store now"}],"favourites":[{"appName":"a","title":"A"}]}}"#,
        );
        w(paths.game_overrides(), r#"{"overrides":{"a":{"title":"Custom A"}}}"#);
        let lib = Library::load(&paths).unwrap();
        let keys: Vec<_> = lib.games.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, ["sideload_a", "legendary_a", "gog_g"]);
        assert_eq!(lib.games[0].title, "Custom A");
        assert!(lib.games[0].favourite);
        assert!(lib.games[0].installed);
        assert_eq!(lib.games[1].source_label, "Epic");
        assert!(lib.games[2].installed);
        assert_eq!(lib.games[2].install_path(), Some("/games/g"));
        assert_eq!(lib.games[2].source_label, "GOG");
        assert!(lib.get("gog_g").is_some());
        assert!(lib.get("sideload_h").is_none());
        assert!(lib.games.iter().all(|g| !g.hidden));
        let with_hidden = Library::load_with(&paths, true).unwrap();
        let keys: Vec<_> = with_hidden.games.iter().map(|g| (g.key.as_str(), g.hidden)).collect();
        assert_eq!(keys, [("sideload_a", false), ("sideload_h", true), ("legendary_a", false), ("legendary_eh", true), ("gog_g", false)]);
        assert!(lib.hidden_left_out(), "the hidden games were left out");
        assert!(["h", "eh", "eh-dlc", "gone"].iter().all(|app| lib.leaves_out(app)) && !lib.leaves_out("a") && !lib.leaves_out("a-dlc"));
        assert!(!with_hidden.hidden_left_out() && !with_hidden.leaves_out("h"));
        assert!(!lib.changed_on_disk());
        let stamp = lib.stamp();
        drop(with_hidden);
        assert!(!stamp.changed_on_disk());
        w(paths.store_config(), r#"{"games":{"hidden":[]}}"#);
        assert!(lib.changed_on_disk());
        drop(lib);
        assert!(stamp.changed_on_disk());
        assert!(!Library::load(&paths).unwrap().hidden_left_out(), "nothing hidden, nothing left out");
    }

    #[test]
    fn steam_store_copies_can_be_separated_before_either_has_been_played() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"Salt","title":"Celeste"}],"__timestamp":{"library":"x"}}"#,
        );
        w(paths.steam_owned(), r#"{"games":[{"appId":"504230","name":"Celeste"}],"updatedAt":"x"}"#);
        w(paths.sideload_library(), r#"{"games":[{"runner":"sideload","app_name":"steam_504230","title":"Celeste"}]}"#);
        w(
            paths.local_meta(),
            r#"{"games":{"steam_504230":{"appName":"steam_504230","runner":"sideload","source":"steam","launchKind":"steam-uri","steamAppId":"504230","heroniteSteamAuto":true}}}"#,
        );

        let (epic, steam) = ("legendary_Salt", "sideload_steam_504230");
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.games.len(), 2);
        assert_eq!(lib.copies.collapse(lib.games.clone()).len(), 1);
        assert!(lib.get(epic).unwrap().steam_link.is_none());
        assert_eq!(lib.get(steam).unwrap().steam_launch_id.as_deref(), Some("504230"));

        crate::copies::unlink(&paths, &lib.copies.get(epic).unwrap().members).unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.copies.collapse(lib.games.clone()).len(), 2);
        crate::config_games::add_favourite(&paths, "steam_504230", "Celeste").unwrap();
        crate::config_games::set_hidden(&paths, &[("Salt".into(), "Celeste".into(), true)]).unwrap();
        let lib = Library::load(&paths).unwrap();
        assert!(lib.get(steam).unwrap().favourite);
        assert!(lib.get(epic).is_none());
        let lib = Library::load_with(&paths, true).unwrap();
        assert!(lib.get(epic).unwrap().hidden && !lib.get(epic).unwrap().favourite);
        assert!(lib.copies.is_empty());
    }

    #[test]
    fn steam_twins_join_other_sources() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"steam_1","title":"Control","is_installed":true,"install":{}},
              {"runner":"sideload","app_name":"steam_2","title":"Hades","install":{}},
              {"runner":"sideload","app_name":"steam_3","title":"Celeste","install":{}},
              {"runner":"sideload","app_name":"manual","title":"Celeste","install":{}},
              {"runner":"sideload","app_name":"portal","title":"Portal","is_installed":true,"install":{}}]}"#,
        );
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"ctl","title":"Control Ultimate Edition","install":{}},
                           {"runner":"legendary","app_name":"hds","title":"HADES™","install":{}}],
                "__timestamp":{"library":"x"}}"#,
        );
        w(
            paths.local_meta(),
            r#"{"games":{
              "steam_1":{"appName":"steam_1","runner":"sideload","launchKind":"steam-uri","steamAppId":"1","heroniteSteamAuto":true},
              "steam_2":{"appName":"steam_2","runner":"sideload","launchKind":"steam-uri","steamAppId":"2","heroniteSteamAuto":true},
              "steam_3":{"appName":"steam_3","runner":"sideload","launchKind":"steam-uri","steamAppId":"3"},
              "ctl":{"appName":"ctl","runner":"legendary","steamAppId":"1"}}}"#,
        );
        w(
            paths.steam_owned(),
            r#"{"games":[{"appId":"1","name":"Control","installed":true},{"appId":"2","name":"Hades"},
                         {"appId":"3","name":"Celeste"},{"appId":"4","name":"Portal","installed":false}],
                "updatedAt":"2026-10-13T00:00:00Z"}"#,
        );
        let lib = Library::load(&paths).unwrap();
        let keys: Vec<_> = lib.games.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "sideload_steam_1",
                "sideload_steam_2",
                "sideload_steam_3",
                "sideload_manual",
                "sideload_portal",
                "legendary_ctl",
                "legendary_hds"
            ]
        );
        let ctl = lib.get("legendary_ctl").unwrap();
        assert!(!ctl.installed && !ctl.via_steam && ctl.steam_link.is_none());
        let launch = lib.launch_copy("legendary_ctl").unwrap();
        assert!(launch.installed && launch.store_installed());
        assert_eq!(launch.launch_kind.as_deref(), Some("steam-uri"));
        assert_eq!(launch.steam_launch_id.as_deref(), Some("1"));
        let hds = lib.get("legendary_hds").unwrap();
        assert!(!hds.installed && hds.steam_launch_id.is_none());
        assert_eq!(lib.copies.get("legendary_hds").unwrap().members, ["legendary_hds", "sideload_steam_2"]);
        assert!(lib.get("sideload_manual").unwrap().steam_link.is_none());
        let portal = lib.get("sideload_portal").unwrap();
        assert!(portal.installed && !portal.via_steam && portal.store_installed());
        assert_eq!(portal.steam_link.as_ref().map(|l| l.app_id.as_str()), Some("4"));

        let stores = |key: &str| {
            lib.get(key).unwrap().facets[crate::collection::FacetKind::Store.index()].iter().map(|i| i.value.as_ref()).collect::<Vec<_>>()
        };
        assert_eq!(stores("legendary_ctl"), ["Epic Games"]);
        assert_eq!(stores("sideload_steam_1"), ["Steam"]);
        assert_eq!(stores("sideload_steam_3"), ["Steam"]);
        assert_eq!(stores("sideload_portal"), ["Added manually", "Steam"]);
        let only_manual = crate::collection::filter_games(
            &lib.games,
            &crate::collection::ViewQuery {
                facets: crate::collection::FacetFilters::default().toggled(crate::collection::FacetKind::Store, "added manually"),
                ..Default::default()
            },
        );
        assert_eq!(only_manual.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(), ["sideload_manual", "sideload_portal"]);

        w(paths.timestamps(), r#"{"steam_2":{"totalPlayed":5}}"#);
        let lib = Library::load(&paths).unwrap();
        assert!(lib.get("sideload_steam_2").is_some());
        assert!(lib.get("legendary_hds").unwrap().steam_link.is_none());

        w(paths.store_config(), r#"{"games":{"hidden":[{"appName":"ctl","title":"Control Ultimate Edition"}]}}"#);
        let lib = Library::load(&paths).unwrap();
        assert!(lib.get("legendary_ctl").is_none());
        assert!(lib.get("sideload_steam_1").is_some());
        let lib = Library::load_with(&paths, true).unwrap();
        assert!(lib.get("legendary_ctl").unwrap().hidden);
        assert_eq!(lib.copies_of("legendary_ctl").len(), 2);
    }

    #[test]
    fn steam_entries_get_the_purchase_time_and_games_linked_to_steam_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"steam_1","title":"Hades","install":{}},
              {"runner":"sideload","app_name":"steam_2","title":"Celeste","install":{}},
              {"runner":"sideload","app_name":"portal","title":"Portal","install":{}}]}"#,
        );
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"ctl","title":"Control","install":{},"acquired":"2022-06-01T12:00:00Z"}],
                "__timestamp":{"library":"x"}}"#,
        );
        w(
            paths.local_meta(),
            r#"{"games":{
              "steam_1":{"appName":"steam_1","runner":"sideload","launchKind":"steam-uri","steamAppId":"1"},
              "steam_2":{"appName":"steam_2","runner":"sideload","launchKind":"steam-uri","steamAppId":"2"}}}"#,
        );
        w(
            paths.steam_owned(),
            r#"{"games":[{"appId":"1","name":"Hades","purchased":1303214400},{"appId":"2","name":"Celeste"},
                         {"appId":"3","name":"Portal","purchased":1303214400},{"appId":"4","name":"Control","purchased":1303214400}],
                "updatedAt":"2026-10-13T00:00:00Z"}"#,
        );
        let lib = Library::load(&paths).unwrap();
        let acquired = |key: &str| lib.get(key).unwrap().game.acquired.as_deref();
        assert_eq!(acquired("sideload_steam_1"), Some("2011-04-19T12:00:00.000Z"));
        assert_eq!(acquired("sideload_steam_2"), None, "cached without a purchase time");
        for (key, own) in [("sideload_portal", None), ("legendary_ctl", Some("2022-06-01T12:00:00Z"))] {
            assert!(lib.get(key).unwrap().steam_link.is_some(), "{key}");
            assert_eq!(acquired(key), own, "{key}");
        }
    }

    #[test]
    fn a_link_to_a_steam_page_does_not_join_a_steam_copy_by_its_id_but_an_id_a_source_reports_does() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"enderal","title":"Enderal","is_installed":true,"install":{}},
              {"runner":"sideload","app_name":"igdb","title":"Cyber Heist","is_installed":true,"install":{}}]}"#,
        );
        w(
            paths.local_meta(),
            r#"{"games":{
              "enderal":{"appName":"enderal","runner":"sideload","source":"manual","launchKind":"executable"},
              "igdb":{"appName":"igdb","runner":"sideload","source":"manual","launchKind":"executable"}}}"#,
        );
        w(
            paths.metadata(),
            r#"{"games":{
              "sideload:enderal":{"appName":"enderal","runner":"sideload","steamAppId":"72850",
                "sourceMatches":{"steam":{"id":"72850","pinned":true}}},
              "sideload:igdb":{"appName":"igdb","runner":"sideload","steamAppId":"72850"}}}"#,
        );
        w(paths.steam_owned(), r#"{"games":[{"appId":"72850","name":"Skyrim"}],"updatedAt":"2026-10-13T00:00:00Z"}"#);
        let lib = Library::load(&paths).unwrap();
        let enderal = lib.get("sideload_enderal").unwrap();
        assert!(enderal.steam_link.is_none() && enderal.steam_app_id.is_none() && !enderal.via_steam);
        assert_eq!(enderal.tag_steam_id(), Some("72850"), "the metadata still reads the page");
        assert_eq!(lib.get("sideload_igdb").unwrap().steam_link.as_ref().map(|l| l.app_id.as_str()), Some("72850"));
    }

    /// #606: a game the user unlinked from Steam joins no Steam copy, by title or by an id, so it
    /// is no longer under "Steam" in the store facet (Group by Store), has no Steam app id (the
    /// Store media's trailers) and no Steam copy to play, and the Steam game it was mistaken for
    /// is back as a game of its own.
    #[test]
    fn a_game_unlinked_from_steam_joins_no_steam_copy() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"steam_9","title":"Unbound","install":{}},
              {"runner":"sideload","app_name":"uni","title":"Unbound","is_installed":true,"install":{}}]}"#,
        );
        w(
            paths.local_meta(),
            r#"{"games":{
              "steam_9":{"appName":"steam_9","runner":"sideload","launchKind":"steam-uri","steamAppId":"9","heroniteSteamAuto":true},
              "uni":{"appName":"uni","runner":"sideload","source":"manual","launchKind":"executable"}}}"#,
        );
        w(paths.steam_owned(), r#"{"games":[{"appId":"9","name":"Unbound"}],"updatedAt":"2026-10-13T00:00:00Z"}"#);
        let stores = |lib: &Library, key: &str| {
            lib.get(key).unwrap().facets[crate::collection::FacetKind::Store.index()]
                .iter()
                .map(|i| i.value.to_string())
                .collect::<Vec<_>>()
        };

        // Joined by its title alone: the Steam entry stands in for it.
        let lib = Library::load(&paths).unwrap();
        let uni = lib.get("sideload_uni").unwrap();
        assert_eq!(uni.steam_link.as_ref().map(|l| l.app_id.as_str()), Some("9"));
        assert_eq!(uni.steam_app_id.as_deref(), Some("9"));
        assert_eq!(stores(&lib, "sideload_uni"), ["Added manually", "Steam"]);
        assert!(lib.get("sideload_steam_9").is_none());

        // Unlinked from Steam in the Metadata dialog (the record says so; an id an old record
        // still names does not join it either).
        w(paths.metadata(), r#"{"games":{"sideload:uni":{"appName":"uni","runner":"sideload","steamAppId":"9","notOn":["steam"]}}}"#);
        let lib = Library::load(&paths).unwrap();
        let uni = lib.get("sideload_uni").unwrap();
        assert!(uni.steam_link.is_none() && uni.steam_app_id.is_none() && !uni.via_steam);
        assert!(uni.steam_installable().is_none() && uni.tag_steam_id().is_none());
        assert_eq!(stores(&lib, "sideload_uni"), ["Added manually"]);
        assert!(lib.get("sideload_steam_9").is_some(), "the Steam game is a game of its own again");
        assert!(lib.copies.get("sideload_uni").is_none(), "and not a copy of the unlinked game");
    }

    /// #527: a hand-added game joins no Steam game the account owns by a short title (`uni`), or
    /// by the title of a Steam game that came out years before it.
    #[test]
    fn a_short_title_or_another_year_joins_no_steam_copy_by_title() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"steam_9","title":"uni","install":{}},
              {"runner":"sideload","app_name":"steam_8","title":"Control","install":{}},
              {"runner":"sideload","app_name":"uni","title":"UNI","install":{}},
              {"runner":"sideload","app_name":"control","title":"Control","install":{}}]}"#,
        );
        w(
            paths.local_meta(),
            r#"{"games":{
              "steam_9":{"appName":"steam_9","runner":"sideload","launchKind":"steam-uri","steamAppId":"9","heroniteSteamAuto":true},
              "steam_8":{"appName":"steam_8","runner":"sideload","launchKind":"steam-uri","steamAppId":"8","heroniteSteamAuto":true},
              "uni":{"appName":"uni","runner":"sideload","source":"manual","launchKind":"executable"},
              "control":{"appName":"control","runner":"sideload","source":"manual","launchKind":"executable"}}}"#,
        );
        w(
            paths.metadata(),
            r#"{"games":{
              "sideload:steam_8":{"appName":"steam_8","runner":"sideload","releaseDate":"2019-08-27"},
              "sideload:control":{"appName":"control","runner":"sideload","releaseDate":"2026-03-02"}}}"#,
        );
        w(
            paths.steam_owned(),
            r#"{"games":[{"appId":"9","name":"uni"},{"appId":"8","name":"Control"}],"updatedAt":"2026-10-13T00:00:00Z"}"#,
        );
        let lib = Library::load(&paths).unwrap();
        for key in ["sideload_uni", "sideload_control"] {
            let g = lib.get(key).unwrap();
            assert!(g.steam_link.is_none() && g.steam_app_id.is_none(), "{key}");
        }
        assert!(lib.get("sideload_steam_9").is_some() && lib.get("sideload_steam_8").is_some());

        // The same year (or none known): the same game.
        w(paths.metadata(), r#"{"games":{"sideload:control":{"appName":"control","runner":"sideload","releaseDate":"2019"}}}"#);
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.get("sideload_control").unwrap().steam_link.as_ref().map(|l| l.app_id.as_str()), Some("8"));
    }

    #[test]
    fn load_app_names_matches_visible_non_dlc_games() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let w = |p: PathBuf, s: &str| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            paths.sideload_library(),
            r#"{"games":[
              {"runner":"sideload","app_name":"a","title":"A","install":{}},
              {"runner":"sideload","app_name":"h","title":"Hidden","install":{}},
              {"runner":"sideload","app_name":"d","title":"Dlc","install":{"is_dlc":true}}]}"#,
        );
        w(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"e","title":"E","install":{}}],
                "__timestamp":{"library":"x"}}"#,
        );
        w(paths.store_config(), r#"{"games":{"hidden":[{"appName":"h","title":"Hidden"}]}}"#);
        let lib = Library::load(&paths).unwrap();
        let expected: HashSet<String> = lib.games.iter().map(|g| g.app_name.clone()).collect();
        let names = load_app_names(&paths).unwrap();
        assert_eq!(names, expected);
        assert!(names.contains("a") && names.contains("e"));
        assert!(!names.contains("h") && !names.contains("d"));
    }
}
