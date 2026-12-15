//! What Playnite knows of a game besides how it starts: its details and the
//! user's own (favourite, hidden, status, categories, notes, the day it was
//! added). A game holds the ids of its genres, companies, tags...;
//! their names are in a file of their own beside `games.db` (`genres.db`,
//! `companies.db`...), each item an `_id` and a `Name`. The completion
//! statuses' file also holds Playnite's settings of them
//! (`CompletionStatusSettings`): the status of a game without one.

use std::collections::HashMap;
use std::path::Path;

use heronite_metadata::providers::PlayniteGame;

use super::Install;
use crate::litedb::{self, Bson, Document};
use crate::transfer::{Start, Transfer};

/// The files of named items a game refers to.
const KINDS: [&str; 8] = ["genres", "companies", "tags", "features", "categories", "platforms", "series", "ageratings"];

/// Playnite's library plugin of Steam: its games' `GameId` is their Steam app id.
const STEAM_PLUGIN: &str = "cb91dfc9-b977-43bf-8e70-55f46e410fab";

/// `Guid.Empty`: Playnite's "none" for an id.
const NO_ID: &str = "00000000-0000-0000-0000-000000000000";

/// The names of the items of a library, by kind and id, and its completion
/// statuses. A file that cannot be read gives none (the game then comes
/// without them).
#[derive(Debug, Default)]
pub(super) struct Names {
    kinds: HashMap<&'static str, HashMap<String, String>>,
    statuses: Statuses,
}

/// Playnite's completion statuses (`completionstatuses.db`).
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
    fn read(library: &Path) -> Self {
        let file = library.join("completionstatuses.db");
        match std::fs::read(&file).map_err(anyhow::Error::from).and_then(|b| Self::of(&b)) {
            Ok(statuses) => statuses,
            Err(e) => {
                log::debug!("Reading {}: {e:#}", file.display());
                Self::default()
            }
        }
    }

    /// The statuses of the file `bytes`: its `CompletionStatus` collection,
    /// else (a file with no collection table) all its documents.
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

    /// The status of the game `d`: its own, else the one Playnite's settings
    /// give a game played (`seconds` > 0) or not.
    fn of_game(&self, d: &Document, seconds: i64) -> Option<(String, String)> {
        let named = |id: String| Some((id.clone(), self.name(&id)?.to_string()));
        id(d, "CompletionStatusId").and_then(named).or_else(|| {
            let fallback = if seconds > 0 { self.played.clone().or_else(|| self.default.clone()) } else { self.default.clone() };
            fallback.and_then(named)
        })
    }
}

/// A Guid field, but `Guid.Empty`.
fn id(d: &Document, field: &str) -> Option<String> {
    d.guid(field).filter(|id| id != NO_ID)
}

impl Names {
    pub(super) fn read(library: &Path) -> Self {
        let read = |kind: &str| -> HashMap<String, String> {
            let file = library.join(format!("{kind}.db"));
            let docs = std::fs::read(&file).map_err(anyhow::Error::from).and_then(|b| litedb::documents(&b));
            let docs = docs.unwrap_or_else(|e| {
                log::debug!("Reading {}: {e:#}", file.display());
                Vec::new()
            });
            docs.iter().filter_map(|d| Some((d.guid("_id")?, d.str("Name")?.trim().to_string()))).filter(|(_, n)| !n.is_empty()).collect()
        };
        Names { kinds: KINDS.into_iter().map(|k| (k, read(k))).collect(), statuses: Statuses::read(library) }
    }

    /// The names of the items of `kind` the game's `field` lists, in its order.
    fn of(&self, kind: &str, d: &Document, field: &str) -> Vec<String> {
        let names = self.kinds.get(kind);
        ids(d, field).iter().filter_map(|id| names?.get(id).cloned()).collect()
    }

    /// The name of the first platform of the game.
    pub(super) fn platform(&self, d: &Document) -> Option<String> {
        self.of("platforms", d, "PlatformIds").into_iter().next()
    }
}

/// The ids a game's `field` lists.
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

/// `YYYY-MM-DD` of milliseconds since 1970 (UTC). One before 1900 is .NET's
/// `DateTime.MinValue` (no date).
fn day(ms: i64) -> Option<String> {
    const YEAR_1900: i64 = -2_208_988_800_000;
    chrono::DateTime::from_timestamp_millis(ms).filter(|_| ms >= YEAR_1900).map(|t| t.format("%Y-%m-%d").to_string())
}

/// The day the game was added to Playnite (`Added`, UTC), on this computer's
/// calendar, as Playnite shows it. None before 1970 (`DateTime.MinValue`: no
/// date).
fn added(ms: i64) -> Option<String> {
    let at = chrono::DateTime::from_timestamp_millis(ms).filter(|_| ms > 0)?;
    Some(at.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
}

/// Playnite's release date: `2020-1-5`, `2020-1` or `2020` (its
/// `ReleaseDate.Serialize`), as `2020-01-05`, `2020-01` or `2020`.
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

/// What the game `d` carries over: its details and the user's data, and
/// how it starts here without Playnite (`start`), when it can.
pub(super) fn transfer(
    d: &Document,
    install: &Install,
    names: &Names,
    start: Option<Start>,
    actions: Vec<heronite_data::game_actions::Action>,
) -> Transfer {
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
    // A picture in Playnite's folder (`{PlayniteDir}`): its file, when there,
    // so it is found wherever the library is (an installed Playnite keeps
    // it in AppData, away from its program's folder).
    let picture = |k: &str| {
        text(k).map(|v| match v.get(..13).is_some_and(|p| p.eq_ignore_ascii_case("{PlayniteDir}")) {
            true => super::media(&v, install).unwrap_or(v),
            false => v,
        })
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
        cover_image: picture("CoverImage"),
        background_image: picture("BackgroundImage"),
        age_ratings: names.of("ageratings", d, "AgeRatingIds"),
        // Only when it orders the game otherwise than its name.
        sort_name: text("SortingName").filter(|s| *s != name),
        name,
    };
    let steam_app_id = (d.guid("PluginId").as_deref() == Some(STEAM_PLUGIN))
        .then(|| text("GameId"))
        .flatten()
        .filter(|id| id.bytes().all(|b| b.is_ascii_digit()) && id != "0");
    Transfer {
        start,
        details,
        library: install.library.clone(),
        favourite: d.bool("Favorite").unwrap_or(false),
        hidden: d.bool("Hidden").unwrap_or(false),
        status: names.statuses.of_game(d, d.int("Playtime").unwrap_or(0)),
        notes: text("Notes"),
        added: d.date("Added").and_then(added),
        categories: names.of("categories", d, "CategoryIds"),
        actions,
        install_size: d.int("InstallSize").filter(|b| *b > 0).map(|b| b as u64),
        steam_app_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(value: Bson) -> Document {
        Document(vec![("ReleaseDate".into(), value)])
    }

    #[test]
    fn release_dates_are_padded() {
        assert_eq!(release_date(&with(Bson::String("2020-1-5".into()))).as_deref(), Some("2020-01-05"));
        assert_eq!(release_date(&with(Bson::String("1997-9".into()))).as_deref(), Some("1997-09"));
        assert_eq!(release_date(&with(Bson::String("1998".into()))).as_deref(), Some("1998"));
        assert_eq!(release_date(&with(Bson::DateTime(1_767_323_045_123))).as_deref(), Some("2026-01-02"));
        assert_eq!(release_date(&with(Bson::String("2020-13-1".into()))), None);
        // .NET's `DateTime.MinValue` (0001-01-01): no date.
        assert_eq!(release_date(&with(Bson::DateTime(-62_135_596_800_000))), None);
        assert_eq!(release_date(&with(Bson::String("0-1-1".into()))), None);
        assert_eq!(release_date(&with(Bson::String("soon".into()))), None);
        assert_eq!(release_date(&Document::default()), None);
    }

    #[test]
    fn the_day_a_game_was_added_is_on_this_computers_calendar() {
        // Noon UTC is that day from UTC-11 to UTC+11.
        let noon = 1_622_548_800_000;
        let local = chrono::DateTime::from_timestamp_millis(noon).unwrap().with_timezone(&chrono::Local);
        assert_eq!(added(noon), Some(local.format("%Y-%m-%d").to_string()));
        assert_eq!(added(-62_135_596_800_000), None, "DateTime.MinValue");
        assert_eq!(added(0), None);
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
        // A file with no settings: none.
        let bare = Statuses::of(&crate::litedb::write::file(&[])).unwrap();
        assert_eq!(bare.of_game(&none, 60), None);
    }
}
