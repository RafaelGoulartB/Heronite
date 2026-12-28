use heronite_i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::json_store;
use crate::paths::DataPaths;
use crate::text::remove_special_characters;

/// Each HowLongToBeat estimate can be present independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HltbTime {
    MainStory,
    MainExtra,
    Completionist,
}

/// `HeroicHowLongToBeatEntry`, hours.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HltbEntry {
    #[serde(default)]
    pub main_story: f64,
    #[serde(default)]
    pub main_extra: f64,
    #[serde(default)]
    pub completionist: f64,
    #[serde(default)]
    pub game_id: Option<u64>,
    #[serde(default)]
    pub game_name: Option<String>,
    #[serde(default)]
    pub game_image_url: Option<String>,
    #[serde(default)]
    pub game_web_link: Option<String>,
    #[serde(default)]
    pub match_kind: Option<String>,
}

impl HltbEntry {
    /// The Focus shows the card only when this holds.
    pub fn is_displayable(&self) -> bool {
        self.main_story > 0.0 || self.main_extra > 0.0
    }

    /// Matched by a similar name only, worth a look.
    pub fn is_close_match(&self) -> bool {
        self.match_kind.as_deref() == Some("close")
    }

    /// Picked by the user.
    pub fn is_manual_match(&self) -> bool {
        self.match_kind.as_deref() == Some("manual")
    }
}

/// `formatHours` of `CollectionHowLongToBeat.tsx` (`—` for zero).
pub fn format_hours(value: f64) -> String {
    if value <= 0.0 || value.is_nan() {
        return "—".into();
    }
    let total_minutes = (value * 60.0).round() as u64;
    let (hours, mins) = (total_minutes / 60, total_minutes % 60);
    match (hours, mins) {
        (0, m) => tr!("{m}m", m),
        (h, 0) => tr!("{h}h", h),
        (h, m) => tr!("{h}h {m}m", h, m),
    }
}

/// The parts of a cached `WikiInfo` the Collection reads.
#[derive(Debug, Clone, Default)]
pub struct WikiEntry {
    pub hltb: Option<HltbEntry>,
    pub hltb_checked: bool,
    pub pcgw_genres: Vec<String>,
    pub pcgw_release_date: Option<String>,
}

impl WikiEntry {
    fn from_value(v: &Value) -> Self {
        let hltb = v.get("howlongtobeat").filter(|h| h.is_object()).and_then(|h| serde_json::from_value(h.clone()).ok());
        let hltb_checked = v.get("howlongtobeat").is_some();
        let pcgw = v.get("pcgamingwiki").filter(|p| p.is_object());
        let pcgw_genres = pcgw
            .and_then(|p| p.get("genres"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|g| g.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let pcgw_release_date = pcgw
            .and_then(|p| p.get("releaseDate"))
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .map(strip_platform_prefix);
        Self { hltb, hltb_checked, pcgw_genres, pcgw_release_date }
    }
}

fn strip_platform_prefix(value: &str) -> String {
    match value.split_once(':') {
        Some((head, tail)) if !head.is_empty() => tail.trim_start().to_owned(),
        _ => value.to_owned(),
    }
}

/// `store_cache/wikigameinfo.json`, loaded once (about 30 KB).
#[derive(Debug, Clone, Default)]
pub struct WikiCache {
    entries: Map<String, Value>,
}

impl WikiCache {
    pub fn load(paths: &DataPaths) -> Self {
        let entries = match json_store::read_value(&paths.wiki_game_info()) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        Self { entries }
    }

    fn get(&self, title: &str) -> Option<&Value> {
        if title.is_empty() || title == "__timestamp" {
            return None;
        }
        let key = remove_special_characters(title);
        if let Some(v) = self.entries.get(&key).filter(|v| v.is_object()) {
            return Some(v);
        }
        // electron-store (dot-prop) stores `a.b` as nested objects.
        if key.contains('.') {
            let mut parts = key.split('.');
            let mut cur = self.entries.get(parts.next()?)?;
            for part in parts {
                cur = cur.get(part)?;
            }
            return Some(cur).filter(|v| v.is_object());
        }
        None
    }

    /// Cached wiki info for `title` (the Collection title); `store_title` is
    /// the second key Heroic tries (the game's own title) when different.
    pub fn lookup(&self, title: &str, store_title: &str) -> Option<WikiEntry> {
        self.entry(title, store_title).map(WikiEntry::from_value)
    }

    fn entry(&self, title: &str, store_title: &str) -> Option<&Value> {
        self.get(title).or_else(|| {
            let fallback = remove_special_characters(store_title);
            if !fallback.is_empty() && fallback != remove_special_characters(title) {
                self.get(store_title)
            } else {
                None
            }
        })
    }

    /// Just the HowLongToBeat part, shown only when it has times.
    pub fn hltb(&self, title: &str, store_title: &str) -> Option<HltbEntry> {
        self.lookup(title, store_title)?.hltb.filter(HltbEntry::is_displayable)
    }

    /// Read a single estimate for a table column or smart group without
    /// deserializing the entire wiki entry for every game in a sort.
    pub fn hours(&self, title: &str, store_title: &str, time: HltbTime) -> Option<f64> {
        let key = match time {
            HltbTime::MainStory => "mainStory",
            HltbTime::MainExtra => "mainExtra",
            HltbTime::Completionist => "completionist",
        };
        let hours = self.entry(title, store_title)?.get("howlongtobeat")?.get(key)?.as_f64()?;
        (hours > 0.).then_some(hours)
    }

    pub fn main_story(&self, title: &str, store_title: &str) -> Option<f64> {
        self.hours(title, store_title, HltbTime::MainStory)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cache() -> WikiCache {
        let entries = json!({
            "Onimusha Way of the Sword": {
                "pcgamingwiki": {"genres": ["Action"], "releaseDate": ["Windows: Apr 10, 2024"]},
                "howlongtobeat": {"mainStory": 20.56138888888889, "mainExtra": 29.620277777777776,
                    "completionist": 47.873333333333335, "gameId": 160598,
                    "gameWebLink": "https://howlongtobeat.com/game/160598"}
            },
            "Empty Game": {"howlongtobeat": null, "pcgamingwiki": null},
            "__timestamp": {"Empty Game": "x"}
        });
        WikiCache { entries: entries.as_object().unwrap().clone() }
    }

    #[test]
    fn key_is_title_without_special_characters() {
        let c = cache();
        let hit = c.hltb("Onimusha: Way of the Sword", "").unwrap();
        assert_eq!(hit.game_id, Some(160598));
        assert_eq!(format_hours(hit.main_story), "20h 34m");
        assert_eq!(format_hours(hit.main_extra), "29h 37m");
        assert_eq!(format_hours(0.0), "—");
        assert_eq!(format_hours(0.5), "30m");
        assert_eq!(format_hours(3.0), "3h");
        let e = c.lookup("Onimusha: Way of the Sword", "").unwrap();
        assert_eq!(e.pcgw_genres, ["Action"]);
        assert_eq!(e.pcgw_release_date.as_deref(), Some("Apr 10, 2024"));
    }

    #[test]
    fn main_story_matches_the_full_lookup() {
        let c = cache();
        let full = c.hltb("Onimusha: Way of the Sword", "").map(|h| h.main_story);
        assert_eq!(c.main_story("Onimusha: Way of the Sword", ""), full);
        assert_eq!(c.main_story("Custom Name", "Onimusha: Way of the Sword"), full);
        assert_eq!(c.main_story("Empty Game", "Onimusha: Way of the Sword"), None);
        let zero =
            WikiCache { entries: json!({ "Z": {"howlongtobeat": {"mainStory": 0.0, "mainExtra": 3.0}} }).as_object().unwrap().clone() };
        assert_eq!(zero.main_story("Z", ""), None);
    }

    #[test]
    fn checked_entries_and_match_kinds() {
        let entries = json!({
            "A": {"howlongtobeat": {"mainStory": 2.0, "matchKind": "close"}},
            "B": {"howlongtobeat": null},
            "C": {"pcgamingwiki": {}}
        });
        let c = WikiCache { entries: entries.as_object().unwrap().clone() };
        let a = c.lookup("A", "").unwrap();
        assert!(a.hltb_checked && a.hltb.as_ref().unwrap().is_close_match());
        assert!(!a.hltb.unwrap().is_manual_match());
        let b = c.lookup("B", "").unwrap();
        assert!(b.hltb_checked && b.hltb.is_none(), "asked, not found");
        assert!(!c.lookup("C", "").unwrap().hltb_checked, "never asked");
    }
}
