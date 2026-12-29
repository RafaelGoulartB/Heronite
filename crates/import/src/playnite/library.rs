//! What Playnite knows of a game besides how it starts: its details and the
//! user's own (favourite, hidden, status, categories, notes, the day it was
//! added).

use std::collections::HashMap;

use heronite_data::store_libraries::usable_epic_app_name;
use heronite_metadata::providers::PlayniteGame;

use crate::litedb::{self, Bson, Document};
use crate::transfer::Transfer;

const KINDS: [&str; 8] = ["genres", "companies", "tags", "features", "categories", "platforms", "series", "ageratings"];

const STEAM_PLUGIN: &str = "cb91dfc9-b977-43bf-8e70-55f46e410fab";

const NO_ID: &str = "00000000-0000-0000-0000-000000000000";

#[derive(Debug, Default)]
pub(super) struct Names {
    kinds: HashMap<&'static str, HashMap<String, String>>,
    statuses: Statuses,
}

#[derive(Debug, Default, Clone, PartialEq)]
struct Statuses {
    /// `(id, name)`, in the file's order.
    pub all: Vec<(String, String)>,
    /// The status of a game never played that has none (`DefaultStatus`).
    pub default: Option<String>,
    /// The status of a game played that has none (`PlayedStatus`).
    pub played: Option<String>,
}

impl Statuses {
    fn of(bytes: &[u8]) -> anyhow::Result<Self> {
        let mut docs = litedb::collection_documents(bytes, "CompletionStatus").unwrap_or_default();
        if docs.is_empty() {
            docs = litedb::documents(bytes)?;
        }
        let all: Vec<(String, String)> =
            docs.iter().filter_map(|d| Some((id(d, "_id")?, d.str("Name")?.trim().to_string()))).filter(|(_, n)| !n.is_empty()).collect();
        let settings = litedb::collection_documents(bytes, "CompletionStatusSettings").unwrap_or_default();
        // Only a status of the list counts.
        let setting = |field: &str| settings.first().and_then(|s| id(s, field)).filter(|i| all.iter().any(|(id, _)| id == i));
        Ok(Statuses { default: setting("DefaultStatus"), played: setting("PlayedStatus"), all: all.clone() })
    }

    fn name(&self, id: &str) -> Option<&str> {
        self.all.iter().find(|(i, _)| i == id).map(|(_, n)| n.as_str())
    }

    fn of_game(&self, d: &Document, seconds: i64) -> Option<(String, String)> {
        let named = |id: String| Some((id.clone(), self.name(&id)?.to_string()));
        id(d, "CompletionStatusId").and_then(named).or_else(|| {
            let fallback = if seconds > 0 { self.played.clone().or_else(|| self.default.clone()) } else { self.default.clone() };
            fallback.and_then(named)
        })
    }
}

fn id(d: &Document, field: &str) -> Option<String> {
    d.guid(field).filter(|id| id != NO_ID)
}

impl Names {
    pub(super) fn from_files(mut read: impl FnMut(&str) -> anyhow::Result<Option<Vec<u8>>>) -> anyhow::Result<Self> {
        let mut kinds = HashMap::new();
        for kind in KINDS {
            let Some(bytes) = read(&format!("{kind}.db"))? else { continue };
            let docs = litedb::documents(&bytes).unwrap_or_else(|e| {
                log::debug!("Reading {kind}.db: {e:#}");
                Vec::new()
            });
            let items =
                docs.iter().filter_map(|d| Some((d.guid("_id")?, d.str("Name")?.trim().to_string()))).filter(|(_, n)| !n.is_empty());
            kinds.insert(kind, items.collect());
        }
        let statuses = read("completionstatuses.db")?.and_then(|b| Statuses::of(&b).ok()).unwrap_or_default();
        Ok(Names { kinds, statuses })
    }

    fn of(&self, kind: &str, d: &Document, field: &str) -> Vec<String> {
        let names = self.kinds.get(kind);
        ids(d, field).iter().filter_map(|id| names?.get(id).cloned()).collect()
    }

    pub(super) fn platform(&self, d: &Document) -> Option<String> {
        self.of("platforms", d, "PlatformIds").into_iter().next()
    }
}

fn ids(d: &Document, field: &str) -> Vec<String> {
    match d.get(field) {
        Some(Bson::Array(items)) => items
            .iter()
            .filter_map(|b| match b {
                Bson::Binary(4, bytes) => litedb::guid(bytes),
                Bson::String(s) => Some(s.to_ascii_lowercase()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn day(ms: i64) -> Option<String> {
    const YEAR_1900: i64 = -2_208_988_800_000;
    chrono::DateTime::from_timestamp_millis(ms).filter(|_| ms >= YEAR_1900).map(|t| t.format("%Y-%m-%d").to_string())
}

fn added(ms: i64) -> Option<String> {
    let at = chrono::DateTime::from_timestamp_millis(ms).filter(|_| ms > 0)?;
    Some(at.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
}

pub(super) fn release_date(d: &Document) -> Option<String> {
    match d.get("ReleaseDate")? {
        Bson::String(s) => {
            let parts: Vec<u32> = s.trim().split('-').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
            match parts.as_slice() {
                [y] if *y > 0 => Some(format!("{y:04}")),
                [y, m] if *y > 0 && (1..=12).contains(m) => Some(format!("{y:04}-{m:02}")),
                [y, m, d] if *y > 0 && (1..=12).contains(m) && (1..=31).contains(d) => Some(format!("{y:04}-{m:02}-{d:02}")),
                _ => None,
            }
        }
        Bson::DateTime(ms) => day(*ms),
        _ => None,
    }
}

pub(super) fn transfer(d: &Document, names: &Names) -> Transfer {
    let text = |k: &str| d.str(k).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let links = match d.get("Links") {
        Some(Bson::Array(items)) => items
            .iter()
            .filter_map(|l| match l {
                Bson::Document(l) => l.str("Url").map(str::trim).filter(|u| !u.is_empty()).map(str::to_string),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let name = text("Name").unwrap_or_default();
    let details = PlayniteGame {
        id: d.guid("_id").unwrap_or_default(),
        description: text("Description"),
        release_date: release_date(d),
        developers: names.of("companies", d, "DeveloperIds"),
        publishers: names.of("companies", d, "PublisherIds"),
        genres: names.of("genres", d, "GenreIds"),
        tags: names.of("tags", d, "TagIds"),
        platforms: names.of("platforms", d, "PlatformIds"),
        series: names.of("series", d, "SeriesIds").into_iter().next(),
        features: names.of("features", d, "FeatureIds"),
        critic_score: d.int("CriticScore"),
        links,
        cover_image: text("CoverImage"),
        background_image: text("BackgroundImage"),
        age_ratings: names.of("ageratings", d, "AgeRatingIds"),
        // Only when it orders the game otherwise than its name.
        sort_name: text("SortingName").filter(|s| *s != name),
        name,
        ..Default::default()
    };
    let plugin = d.guid("PluginId");
    let steam_app_id = (plugin.as_deref() == Some(STEAM_PLUGIN))
        .then(|| text("GameId"))
        .flatten()
        .filter(|id| id.bytes().all(|b| b.is_ascii_digit()) && id != "0");
    // The official Epic library plugin uses the store's AppName for both
    // installed and owned games. GameId is scoped by the plugin, not by title,
    // and its value is opaque (case-sensitive).
    let epic_app_name = (plugin.as_deref() == Some(super::EPIC_PLUGIN))
        .then(|| d.str("GameId"))
        .flatten()
        .filter(|id| usable_epic_app_name(id))
        .map(str::to_owned);
    Transfer {
        details,
        favourite: d.bool("Favorite").unwrap_or(false),
        hidden: d.bool("Hidden").unwrap_or(false),
        status: names.statuses.of_game(d, d.int("Playtime").unwrap_or(0)),
        notes: text("Notes"),
        added: d.date("Added").and_then(added),
        categories: names.of("categories", d, "CategoryIds"),
        install_size: d.int("InstallSize").filter(|b| *b > 0).map(|b| b as u64),
        steam_app_id,
        epic_app_name,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epic_app_name_is_exact_and_scoped_to_the_official_plugin() {
        let names = Names::default();
        let app = |plugin: Bson, game_id: Bson| {
            let d = Document(vec![("PluginId".into(), plugin), ("GameId".into(), game_id)]);
            transfer(&d, &names).epic_app_name
        };
        let epic = Bson::Binary(4, crate::litedb::write::guid_bytes(super::super::EPIC_PLUGIN));
        let game = |id: &str| Bson::String(id.into());
        assert_eq!(app(epic.clone(), game("CaseSensitiveID")), Some("CaseSensitiveID".into()));
        assert_eq!(app(epic.clone(), game("casesensitiveid")), Some("casesensitiveid".into()));
        assert_eq!(app(game("00000002-DBD1-46C6-B5D0-B1BA559D10E4"), game("CaseSensitiveID")), Some("CaseSensitiveID".into()));
        assert!(app(game(STEAM_PLUGIN), game("CaseSensitiveID")).is_none());
        assert!(app(Bson::Null, game("CaseSensitiveID")).is_none());
        assert!(app(epic.clone(), Bson::Int32(123)).is_none());
        for bad in ["", " ", " CaseSensitiveID", "CaseSensitiveID ", "Bad\u{0}ID"] {
            assert!(app(epic.clone(), game(bad)).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn the_status_settings_give_a_game_without_one_its_status() {
        let statuses = Statuses::of(include_bytes!("../../tests/fixtures/playnite10/library/completionstatuses.db")).unwrap();
        assert_eq!(statuses.all.len(), 13);
        let name = |id: &Option<String>| statuses.name(id.as_deref().unwrap()).map(str::to_owned);
        assert_eq!((name(&statuses.default).as_deref(), name(&statuses.played).as_deref()), (Some("Not Played"), Some("Played")));
        let none = Document::default();
        assert_eq!(statuses.of_game(&none, 0).map(|s| s.1).as_deref(), Some("Not Played"));
        assert_eq!(statuses.of_game(&none, 60).map(|s| s.1).as_deref(), Some("Played"));
        let bare = Statuses::of(&crate::litedb::write::file(&[])).unwrap();
        assert_eq!(bare.of_game(&none, 60), None);
    }
}
