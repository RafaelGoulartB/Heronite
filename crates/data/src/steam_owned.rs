use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::models::{Extra, LocalGameMeta, LocalMetaFile};
use crate::paths::DataPaths;

/// Set (`true`) in the overlay meta of the Steam entries this app adds by
/// itself (library import, games installed outside the Collection). Such an
/// entry, while untouched, gives way to a matching local executable.
pub const AUTO_KEY: &str = "heroniteSteamAuto";

/// Set (`true`) in the overlay meta of the Steam entries the library import
/// adds for games the Steam Family shares: those are removed once the game
/// is neither shared nor owned any more.
pub const FAMILY_KEY: &str = "heroniteSteamFamily";

const STEAMID64_BASE: u64 = 76_561_197_960_265_728;

/// The 64-bit Steam id of a Steam account id.
pub fn steamid64(account_id: u32) -> String {
    (STEAMID64_BASE + account_id as u64).to_string()
}

/// The account id (the name of its `userdata` folder) of a 64-bit Steam id.
pub fn account_id(steamid64: &str) -> Option<u32> {
    let id = steamid64.trim().parse::<u64>().ok()?.checked_sub(STEAMID64_BASE)?;
    u32::try_from(id).ok()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamOwnedFile {
    /// Identifies the account whose private library details can be reused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steam_id: Option<String>,
    #[serde(default)]
    pub games: Vec<SteamOwnedGame>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub family: Vec<SteamOwnedGame>,
    /// Earlier versions skipped Steam entries for games owned in other stores.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub store_copies: bool,
    /// When the library was last read (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SteamSource>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Where the Steam library was read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SteamSource {
    #[default]
    Client,
    /// The account's own games, read through Steam's Web API.
    Account,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteamOwnedGame {
    pub app_id: String,
    pub name: String,
    /// Kept current from the `appmanifest_*.acf` files between reads.
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub playtime_minutes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_played: Option<i64>,
    /// When the account got the game (Unix seconds): never set on a shared game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchased: Option<i64>,
    /// Who shares the game: only set on the games of [`SteamOwnedFile::family`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<FamilyShare>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A game the Steam Family shares, as the client last showed it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FamilyShare {
    /// 64-bit Steam id of the member who owns it.
    pub owner_id: String,
    /// The owner's Steam name (empty when the client did not know it).
    #[serde(default)]
    pub owner_name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_use: bool,
}

impl FamilyShare {
    /// The owner's name, else their Steam id.
    pub fn owner(&self) -> &str {
        if self.owner_name.trim().is_empty() {
            &self.owner_id
        } else {
            self.owner_name.trim()
        }
    }
}

impl SteamOwnedFile {
    pub fn read(paths: &DataPaths) -> Self {
        json_store::read(&paths.steam_owned()).unwrap_or_else(|e| {
            log::warn!("{}: {e:#}", paths.steam_owned().display());
            Self::default()
        })
    }

    /// Whether the library was ever read (until then nothing counts as owned).
    pub fn known(&self) -> bool {
        self.updated_at.is_some()
    }

    pub fn get(&self, app_id: &str) -> Option<&SteamOwnedGame> {
        self.games.iter().find(|g| g.app_id == app_id)
    }

    /// The game as the Steam Family shares it, unless the account owns it.
    pub fn shared(&self, app_id: &str) -> Option<&SteamOwnedGame> {
        // Asked for every Steam entry at each load: no search without a Family.
        if self.family.is_empty() || self.get(app_id).is_some() {
            return None;
        }
        self.family.iter().find(|g| g.app_id == app_id && g.share.is_some())
    }

    /// The game, owned or shared.
    pub fn owned_or_shared(&self, app_id: &str) -> Option<&SteamOwnedGame> {
        self.get(app_id).or_else(|| self.shared(app_id))
    }
}

/// The title as twins are matched: lower case, letters and digits only,
/// without trademark signs (`DOOM™ Eternal` = `Doom Eternal`).
pub fn title_key(title: &str) -> String {
    title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// One Collection entry, as the twin search sees it.
#[derive(Debug, Clone)]
pub struct Candidate<'a> {
    pub key: &'a str,
    pub title: &'a str,
    /// Steam app ids the entry already names (its meta, its metadata).
    pub steam_ids: Vec<&'a str>,
    /// The Steam app id of a Steam entry (`steam-uri`); those are not twins.
    pub steam_entry: Option<&'a str>,
    /// Emulated and browser games never join Steam games.
    pub joinable: bool,
    /// The year the entry's game came out, when its record knows it.
    pub year: Option<i32>,
}

/// The shortest title (as [`title_key`] reads it) a match by title alone
/// trusts: shorter ones are shared by too many games (`uni`, `ico`, `abe`).
pub const MIN_TITLE_LEN: usize = 4;

/// Years further apart than this are two games of one title (a remake, a
/// game named like an older one), never twins by title.
const MAX_YEAR_GAP: i32 = 1;

/// Steam app id → key of its twin entry. An id goes to the first entry that
/// names it; a title match only counts when the title is unique on both
/// sides, no entry names that id, the title is not too short to tell games
/// apart ([`MIN_TITLE_LEN`]) and the two games did not come out years apart
/// (the Steam game's year is its Steam entry's, when the Collection has one).
pub fn twins(candidates: &[Candidate<'_>], owned: &SteamOwnedFile) -> HashMap<String, String> {
    let owned_ids: HashSet<&str> = owned.games.iter().map(|g| g.app_id.as_str()).collect();
    let mut out: HashMap<String, String> = HashMap::new();
    let mut linked_keys: HashSet<&str> = HashSet::new();
    for c in candidates.iter().filter(|c| c.joinable && c.steam_entry.is_none()) {
        if let Some(id) = c.steam_ids.iter().find(|id| owned_ids.contains(**id) && !out.contains_key(**id)) {
            out.insert(id.to_string(), c.key.to_string());
            linked_keys.insert(c.key);
        }
    }
    let mut owned_by_title: HashMap<String, Option<&str>> = HashMap::new();
    for g in &owned.games {
        owned_by_title.entry(title_key(&g.name)).and_modify(|v| *v = None).or_insert(Some(g.app_id.as_str()));
    }
    let mut entries_by_title: HashMap<String, Option<&Candidate<'_>>> = HashMap::new();
    for c in candidates.iter().filter(|c| c.joinable && c.steam_entry.is_none()) {
        entries_by_title.entry(title_key(c.title)).and_modify(|v| *v = None).or_insert(Some(c));
    }
    let steam_years: HashMap<&str, i32> = candidates.iter().filter_map(|c| Some((c.steam_entry?, c.year?))).collect();
    for (title, entry) in entries_by_title {
        let (Some(c), Some(Some(id))) = (entry, owned_by_title.get(&title)) else { continue };
        if title.chars().count() < MIN_TITLE_LEN || linked_keys.contains(c.key) || out.contains_key(*id) {
            continue;
        }
        if let (Some(a), Some(b)) = (c.year, steam_years.get(*id)) {
            if (a - b).abs() > MAX_YEAR_GAP {
                continue;
            }
        }
        out.insert(id.to_string(), c.key.to_string());
    }
    out
}

/// A local executable can be the Steam installation itself. A different
/// store or launcher has its own install and launch actions.
pub fn separate_store(runner: &str, meta: Option<&LocalGameMeta>) -> bool {
    runner != "sideload"
        || meta.is_some_and(|m| {
            m.source.starts_with("ext:")
                || matches!(m.source.as_str(), "epic" | "gog" | "amazon" | "itch" | "xbox")
                || matches!(m.launch_kind.as_str(), crate::clients::LAUNCH_KIND | crate::xbox::LAUNCH_KIND | crate::launchers::LAUNCH_KIND)
        })
}

/// A status can have created a placeholder before the library entry
/// existed. Fill in its Steam launch details without losing the status.
pub fn insert_meta(file: &mut LocalMetaFile, meta: &LocalGameMeta) {
    let saved = file.games.entry(meta.app_name.clone()).or_insert_with(|| meta.clone());
    if saved.launch_kind == "unavailable" && saved.source == "manual" && saved.steam_app_id.is_none() {
        let status = saved.completion_status_id.take();
        *saved = meta.clone();
        if status.is_some() {
            saved.completion_status_id = status;
        }
    }
}

/// Whether this app added the entry by itself: a Steam game from the library
/// or found installed. A Steam game the user added, or a Playnite import's,
/// is not.
pub fn added_by_app(meta: &LocalGameMeta) -> bool {
    if meta.launch_kind != "steam-uri" {
        return false;
    }
    if meta.extra.get(AUTO_KEY) == Some(&serde_json::Value::Bool(true)) {
        return true;
    }
    let id = meta.steam_app_id.as_deref().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    id.is_some_and(|id| meta.app_name == format!("steam_{id}") && meta.playnite_id == meta.app_name && meta.source == "steam")
}

/// The app names of the Steam entries this app added to the Collection:
/// what "Remove Steam games" takes out.
pub fn added_entries(metas: &LocalMetaFile) -> Vec<String> {
    metas.games.values().filter(|m| added_by_app(m)).map(|m| m.app_name.clone()).collect()
}

/// Empties the cached library, as if it was never read: no game of the
/// Collection joins a Steam copy any more.
pub fn forget(paths: &DataPaths) -> anyhow::Result<()> {
    crate::steam_dlc::forget(paths)?;
    json_store::update::<SteamOwnedFile, _>(&paths.steam_owned(), |f| {
        f.games.clear();
        f.family.clear();
        f.updated_at = None;
        f.source = None;
        f.steam_id = None;
        Ok(())
    })
}

/// Unix seconds as the timestamps file writes dates.
pub fn unix_to_iso(secs: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(games: &[(&str, &str)]) -> SteamOwnedFile {
        SteamOwnedFile {
            games: games
                .iter()
                .map(|(id, name)| SteamOwnedGame { app_id: id.to_string(), name: name.to_string(), ..Default::default() })
                .collect(),
            updated_at: Some("x".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_library_cached_before_the_source_was_kept_reads_as_the_client_s() {
        let old = r#"{"games":[{"appId":"620","name":"Portal 2","installed":true,"playtimeMinutes":60}],"updatedAt":"2026-11-01T10:00:00.000Z","other":1}"#;
        let f: SteamOwnedFile = serde_json::from_str(old).unwrap();
        assert_eq!((f.games.len(), f.source.unwrap_or_default()), (1, SteamSource::Client));
        assert!(f.known());
        let again = serde_json::to_value(&f).unwrap();
        assert!(again.get("source").is_none());
        assert_eq!(again["other"], 1);
    }

    fn cand<'a>(key: &'a str, title: &'a str, ids: &[&'a str]) -> Candidate<'a> {
        Candidate { key, title, steam_ids: ids.to_vec(), steam_entry: None, joinable: true, year: None }
    }

    #[test]
    fn ids_win_over_titles_and_titles_must_be_unique() {
        let o = owned(&[("1", "Control"), ("2", "Portal"), ("3", "Hades"), ("4", "Hades")]);
        let c = [
            cand("legendary_a", "Control Ultimate Edition", &["1"]),
            cand("gog_b", "Portal", &[]),
            cand("sideload_c", "Hades", &[]),
            cand("sideload_d", "Portal", &["9"]),
            Candidate {
                key: "sideload_steam_2",
                title: "Portal",
                steam_ids: vec!["2"],
                steam_entry: Some("2"),
                joinable: true,
                year: None,
            },
            Candidate { key: "sideload_emu", title: "Control", steam_ids: vec![], steam_entry: None, joinable: false, year: None },
        ];
        let t = twins(&c, &o);
        assert_eq!(t.get("1").map(String::as_str), Some("legendary_a"));
        assert_eq!(t.get("2"), None);
        assert_eq!(t.get("3"), None);
        assert_eq!(t.len(), 1);
        assert!(twins(&c, &SteamOwnedFile::default()).is_empty());
    }

    /// #527: a title too short to tell games apart (`uni`), or a game that came out years
    /// after the Steam game of its title, joins nothing by its title; an id still joins.
    #[test]
    fn short_titles_and_years_apart_join_nothing_by_title() {
        let o = owned(&[("1", "uni"), ("2", "Control"), ("3", "Hades"), ("4", "DOOM"), ("5", "ICO")]);
        let steam = |key, id, year| Candidate { key, title: "", steam_ids: vec![id], steam_entry: Some(id), joinable: true, year };
        let c = [
            Candidate { year: Some(2026), ..cand("sideload_uni", "UNI", &[]) },
            Candidate { year: Some(2026), ..cand("sideload_control", "Control", &[]) },
            steam("sideload_steam_2", "2", Some(2019)),
            Candidate { year: Some(2021), ..cand("gog_hades", "HADES", &[]) },
            steam("sideload_steam_3", "3", Some(2020)),
            cand("gog_doom", "DOOM™", &[]),
            cand("gog_ico", "ICO", &["5"]),
        ];
        let t = twins(&c, &o);
        assert_eq!(t.get("1"), None, "a three-letter title");
        assert_eq!(t.get("2"), None, "2026 is not 2019");
        assert_eq!(t.get("3").map(String::as_str), Some("gog_hades"), "a year apart is the same game");
        assert_eq!(t.get("4").map(String::as_str), Some("gog_doom"));
        assert_eq!(t.get("5").map(String::as_str), Some("gog_ico"), "an id joins whatever the title");
    }

    #[test]
    fn family_games_are_apart_from_owned_ones() {
        let mut o = owned(&[("1", "Control")]);
        let share = |name: &str| Some(FamilyShare { owner_id: steamid64(42), owner_name: name.into(), in_use: false });
        o.family = vec![
            SteamOwnedGame { app_id: "2".into(), name: "Portal".into(), share: share("Riley"), ..Default::default() },
            SteamOwnedGame { app_id: "1".into(), name: "Control".into(), share: share("Riley"), ..Default::default() },
        ];
        assert_eq!(o.shared("2").map(|g| g.name.as_str()), Some("Portal"));
        assert_eq!(o.shared("1"), None);
        assert_eq!(o.owned_or_shared("1").map(|g| g.share.is_none()), Some(true));
        assert_eq!(o.shared("3"), None);
        let c = [cand("legendary_p", "Portal", &["2"])];
        assert!(twins(&c, &o).is_empty());
        assert_eq!(steamid64(42), "76561197960265770");
        assert_eq!(account_id("76561197960265770"), Some(42));
        assert_eq!((account_id("42"), account_id("x")), (None, None));
        assert_eq!(share("").unwrap().owner(), "76561197960265770");
        assert_eq!(share(" Riley ").unwrap().owner(), "Riley");
    }

    #[test]
    fn older_files_read_without_family_games_and_stay_the_same() {
        let old = r#"{"games":[{"appId":"620","name":"Portal 2","installed":true,"playtimeMinutes":5}],"updatedAt":"x","zz":1}"#;
        let f: SteamOwnedFile = serde_json::from_str(old).unwrap();
        assert!(f.family.is_empty());
        assert_eq!((&f.games[0].share, f.games[0].hidden, f.games[0].purchased), (&None, false, None));
        let back: serde_json::Value = serde_json::to_value(&f).unwrap();
        assert_eq!(back, serde_json::from_str::<serde_json::Value>(old).unwrap());
    }

    fn meta(app: &str, launch_kind: &str, auto: bool) -> LocalGameMeta {
        let mut m = LocalGameMeta { app_name: app.into(), launch_kind: launch_kind.into(), ..Default::default() };
        if auto {
            m.extra.insert(AUTO_KEY.into(), serde_json::Value::Bool(true));
        }
        m
    }

    fn old_scan(app: &str, playnite_id: &str) -> LocalGameMeta {
        let id = app.strip_prefix("steam_").unwrap();
        let mut m = meta(app, "steam-uri", false);
        m.source = "steam".into();
        m.steam_app_id = Some(id.into());
        m.playnite_id = playnite_id.into();
        m
    }

    #[test]
    fn only_the_steam_entries_the_app_added_are_selected() {
        let mut file = LocalMetaFile::default();
        for m in [
            meta("steam_620", "steam-uri", true),
            meta("steam_400", "steam-uri", false),
            meta("legendary_a", "", false),
            meta("sideload_b", "executable", false),
            meta("sideload_c", "executable", true),
            old_scan("steam_730", "steam_730"),
            old_scan("steam_900", "2960f4cd-04a7-4847-a6f5-debcc7e11da3"),
        ] {
            file.games.insert(m.app_name.clone(), m);
        }
        assert_eq!(added_entries(&file), ["steam_620", "steam_730"]);
        assert!(added_entries(&LocalMetaFile::default()).is_empty());
    }
}
