use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Steam,
    Gog,
    Epic,
    #[serde(rename = "retroachievements")]
    RetroAchievements,
    /// Local files alongside the game (e.g. Steam API emulator).
    Local,
    Rpcs3,
    #[serde(rename = "shadps4")]
    ShadPs4,
    Xenia,
    /// Extension-imported achievements (`games.setAchievements`); never refreshed or uploaded,
    /// and used as default totals only when the game's own sources are empty ([`crate::imported`]).
    Extension,
}

impl Source {
    pub const ALL: [Source; 9] = [
        Source::Steam,
        Source::Gog,
        Source::Epic,
        Source::RetroAchievements,
        Source::Local,
        Source::Rpcs3,
        Source::ShadPs4,
        Source::Xenia,
        Source::Extension,
    ];

    /// Name shown in the UI (a brand: never translated).
    pub fn label(self) -> &'static str {
        match self {
            Source::Steam => "Steam",
            Source::Gog => "GOG",
            Source::Epic => "Epic Games",
            Source::RetroAchievements => "RetroAchievements",
            Source::Local => "Game files",
            Source::Rpcs3 => "RPCS3",
            Source::ShadPs4 => "shadPS4",
            Source::Xenia => "Xenia",
            Source::Extension => "Imported",
        }
    }

    pub fn is_localized(self) -> bool {
        matches!(self, Source::Steam | Source::Gog | Source::Epic | Source::Local | Source::ShadPs4)
    }

    /// False for [`Source::Extension`], which refreshes never touch.
    pub fn is_read(self) -> bool {
        self != Source::Extension
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Grade {
    Platinum,
    Gold,
    Silver,
    Bronze,
}

impl Grade {
    /// Parses a PlayStation trophy `ttype` (`P`, `G`, `S`, `B`).
    pub fn from_ttype(ttype: &str) -> Option<Grade> {
        match ttype.trim().chars().next()?.to_ascii_uppercase() {
            'P' => Some(Grade::Platinum),
            'G' => Some(Grade::Gold),
            'S' => Some(Grade::Silver),
            'B' => Some(Grade::Bronze),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Progression,
    WinCondition,
    Missable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub current: u32,
    pub max: u32,
}

impl Progress {
    /// `0.0..=1.0`.
    pub fn fraction(&self) -> f32 {
        if self.max == 0 {
            0.
        } else {
            (self.current.min(self.max) as f32) / self.max as f32
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Achievement {
    /// Source-specific stable ID matched across refreshes.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub icon_locked: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unlocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hardcore: bool,
    /// Unlock percentage, `0.0..=100.0`; `None` = unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rarity: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<Grade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    /// When Heronite first observed the unlock (`None` for pre-existing unlocks on initial fetch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noticed_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Unknown fields preserved across refreshes.
    #[serde(flatten)]
    pub unknown: Map<String, Value>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Achievement {
    pub fn icon_now(&self) -> &str {
        if !self.unlocked && !self.icon_locked.is_empty() {
            &self.icon_locked
        } else {
            &self.icon
        }
    }

    pub fn is_secret(&self) -> bool {
        self.hidden && !self.unlocked
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AchievementGroup {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    /// Steam DLC app ID (`Some(0)` = base game, `None` = unspecified).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dlc_app_id: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    #[serde(flatten)]
    pub unknown: Map<String, Value>,
}

impl AchievementGroup {
    pub fn is_dlc(&self) -> bool {
        self.dlc_app_id.is_some_and(|id| id != 0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section<'a> {
    pub group: Option<&'a AchievementGroup>,
    pub achievements: Vec<&'a Achievement>,
}

impl Section<'_> {
    pub fn total(&self) -> usize {
        self.achievements.len()
    }

    pub fn unlocked(&self) -> usize {
        self.achievements.iter().filter(|a| a.unlocked).count()
    }

    pub fn group_id(&self) -> Option<&str> {
        self.group.map(|g| g.id.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementSet {
    pub source: Source,
    /// Source-specific game ID (or extension ID for [`Source::Extension`]).
    pub external_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub fetched_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    pub achievements: Vec<Achievement>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<AchievementGroup>,
    #[serde(flatten)]
    pub unknown: Map<String, Value>,
}

impl AchievementSet {
    pub fn group_of(&self, a: &Achievement) -> Option<&AchievementGroup> {
        let id = a.group.as_deref()?;
        self.groups.iter().find(|g| g.id == id)
    }

    /// Groups achievements in `self.groups` order with ungrouped last; returns empty
    /// (flat list) unless at least two known groups are non-empty.
    pub fn sections(&self) -> Vec<Section<'_>> {
        let mut sections: Vec<Section> = self.groups.iter().map(|g| Section { group: Some(g), achievements: Vec::new() }).collect();
        let mut other = Section { group: None, achievements: Vec::new() };
        for a in &self.achievements {
            match self.group_of(a).and_then(|g| sections.iter_mut().find(|s| s.group_id() == Some(g.id.as_str()))) {
                Some(section) => section.achievements.push(a),
                None => other.achievements.push(a),
            }
        }
        sections.retain(|s| !s.achievements.is_empty());
        if sections.len() < 2 {
            return Vec::new();
        }
        if !other.achievements.is_empty() {
            sections.push(other);
        }
        sections
    }

    pub fn total(&self) -> usize {
        self.achievements.len()
    }

    pub fn unlocked(&self) -> usize {
        self.achievements.iter().filter(|a| a.unlocked).count()
    }

    pub fn is_complete(&self) -> bool {
        !self.achievements.is_empty() && self.unlocked() == self.total()
    }

    /// `(unlocked_points, total_points)`, or `None` if no achievement carries points.
    pub fn points(&self) -> Option<(u32, u32)> {
        if self.achievements.iter().all(|a| a.points.is_none()) {
            return None;
        }
        let total = self.achievements.iter().filter_map(|a| a.points).sum();
        let got = self.achievements.iter().filter(|a| a.unlocked).filter_map(|a| a.points).sum();
        Some((got, total))
    }

    pub fn last_unlocked_at(&self) -> Option<DateTime<Utc>> {
        self.achievements.iter().filter_map(|a| a.unlocked_at).max()
    }

    /// Unlocked achievements, newest first (`unlocked_at == None` last).
    pub fn recent(&self) -> Vec<&Achievement> {
        let mut v: Vec<&Achievement> = self.achievements.iter().filter(|a| a.unlocked).collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.unlocked_at));
        v
    }

    /// Locked non-hidden achievements ordered by progress fraction, then rarity.
    pub fn up_next(&self) -> Vec<&Achievement> {
        let mut v: Vec<&Achievement> = self.achievements.iter().filter(|a| !a.unlocked && !a.hidden).collect();
        let progress = |a: &Achievement| a.progress.filter(|p| p.current > 0).map_or(-1., |p| p.fraction());
        v.sort_by(|a, b| progress(b).total_cmp(&progress(a)).then_with(|| b.rarity.unwrap_or(0.).total_cmp(&a.rarity.unwrap_or(0.))));
        v
    }

    /// Rarity percentage threshold below which an achievement counts as rare.
    pub const RARE_BELOW: f32 = 15.;

    pub fn rare_unlocked(&self) -> usize {
        self.achievements.iter().filter(|a| a.unlocked && a.rarity.is_some_and(|r| r < Self::RARE_BELOW)).count()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GameAchievements {
    pub sets: Vec<AchievementSet>,
    pub retro_game_id: Option<u32>,
    /// Negative-cache timestamps for sources that reported no achievements.
    pub empty_at: BTreeMap<Source, DateTime<Utc>>,
    pub local: Option<LocalPin>,
    pub unknown: Unknown,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalPin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

/// Forward-compatibility bag preserving sets and fields written by newer versions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Unknown {
    sets: Vec<Value>,
    empty_at: Map<String, Value>,
    fields: Map<String, Value>,
}

impl Unknown {
    pub fn is_empty(&self) -> bool {
        self.sets.is_empty() && self.empty_at.is_empty() && self.fields.is_empty()
    }
}

fn known_source(name: &Value) -> Option<Source> {
    Source::deserialize(name).ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredGame {
    #[serde(default)]
    sets: Vec<Value>,
    #[serde(default)]
    retro_game_id: Option<u32>,
    #[serde(default)]
    empty_at: Map<String, Value>,
    #[serde(default)]
    local: Option<LocalPin>,
    #[serde(flatten)]
    fields: Map<String, Value>,
}

impl<'de> Deserialize<'de> for GameAchievements {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = StoredGame::deserialize(deserializer)?;
        let mut game = GameAchievements { retro_game_id: stored.retro_game_id, local: stored.local, ..Default::default() };
        game.unknown.fields = stored.fields;
        for set in stored.sets {
            if set.get("source").and_then(known_source).is_some() {
                game.sets.push(AchievementSet::deserialize(set).map_err(de::Error::custom)?);
            } else {
                game.unknown.sets.push(set);
            }
        }
        for (name, at) in stored.empty_at {
            match known_source(&Value::String(name.clone())) {
                Some(source) => {
                    game.empty_at.insert(source, DateTime::deserialize(at).map_err(de::Error::custom)?);
                }
                None => {
                    game.unknown.empty_at.insert(name, at);
                }
            }
        }
        Ok(game)
    }
}

impl Serialize for GameAchievements {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Either<'a, K, U> {
            Known(&'a K),
            Unknown(&'a U),
        }

        struct Sets<'a>(&'a GameAchievements);
        impl Serialize for Sets<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let g = self.0;
                serializer.collect_seq(g.sets.iter().map(Either::<_, Value>::Known).chain(g.unknown.sets.iter().map(Either::Unknown)))
            }
        }

        struct EmptyAt<'a>(&'a GameAchievements);
        impl Serialize for EmptyAt<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let g = self.0;
                let known = g.empty_at.iter().map(|(k, v)| (Either::<_, String>::Known(k), Either::<_, Value>::Known(v)));
                let unknown = g.unknown.empty_at.iter().map(|(k, v)| (Either::Unknown(k), Either::Unknown(v)));
                serializer.collect_map(known.chain(unknown))
            }
        }

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Out<'a> {
            sets: Sets<'a>,
            #[serde(skip_serializing_if = "Option::is_none")]
            retro_game_id: Option<u32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            empty_at: Option<EmptyAt<'a>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            local: Option<&'a LocalPin>,
            #[serde(flatten)]
            fields: &'a Map<String, Value>,
        }

        let empty = self.empty_at.is_empty() && self.unknown.empty_at.is_empty();
        Out {
            sets: Sets(self),
            retro_game_id: self.retro_game_id,
            empty_at: (!empty).then_some(EmptyAt(self)),
            local: self.local.as_ref(),
            fields: &self.unknown.fields,
        }
        .serialize(serializer)
    }
}

impl GameAchievements {
    pub fn set(&self, source: Source) -> Option<&AchievementSet> {
        self.sets.iter().find(|s| s.source == source)
    }

    pub fn primary(&self, order: &[Source]) -> Option<&AchievementSet> {
        order.iter().filter_map(|s| self.set(*s)).find(|s| !s.achievements.is_empty())
    }

    /// Latest timestamp of either a fetched set or a negative-cache entry for `source`.
    pub fn checked_at(&self, source: Source) -> Option<DateTime<Utc>> {
        let set = self.set(source).map(|s| s.fetched_at);
        let none = self.empty_at.get(&source).copied();
        set.max(none)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn a(id: &str, unlocked_day: Option<u32>, rarity: f32) -> Achievement {
        Achievement {
            id: id.into(),
            name: id.into(),
            unlocked: unlocked_day.is_some(),
            unlocked_at: unlocked_day.map(|d| Utc.with_ymd_and_hms(2026, 9, d, 20, 0, 0).unwrap()),
            rarity: Some(rarity),
            ..Default::default()
        }
    }

    fn set(items: Vec<Achievement>) -> AchievementSet {
        AchievementSet {
            source: Source::Steam,
            external_id: "1".into(),
            title: None,
            fetched_at: Utc::now(),
            lang: None,
            achievements: items,
            groups: Vec::new(),
            unknown: Map::new(),
        }
    }

    #[test]
    fn recent_puts_the_latest_first() {
        let s = set(vec![a("x", Some(3), 50.), a("y", Some(9), 2.), a("z", None, 70.)]);
        let ids: Vec<_> = s.recent().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["y", "x"]);
        assert_eq!(s.unlocked(), 2);
        assert_eq!(s.rare_unlocked(), 1);
        assert!(!s.is_complete());
    }

    fn grouped(id: &str, unlocked_day: Option<u32>, group: Option<&str>) -> Achievement {
        Achievement { group: group.map(str::to_string), ..a(id, unlocked_day, 10.) }
    }

    fn g(id: &str, name: &str, dlc: Option<u32>) -> AchievementGroup {
        AchievementGroup { id: id.into(), name: name.into(), dlc_app_id: dlc, ..Default::default() }
    }

    fn view<'a>(sections: &'a [Section<'a>]) -> Vec<(Option<&'a str>, Vec<&'a str>, usize, usize)> {
        sections.iter().map(|s| (s.group_id(), s.achievements.iter().map(|a| a.id.as_str()).collect(), s.unlocked(), s.total())).collect()
    }

    #[test]
    fn sections_follow_the_groups_with_the_ungrouped_last() {
        let mut s = set(vec![
            grouped("dlc1", Some(2), Some("1")),
            grouped("base1", Some(1), Some("0")),
            grouped("base2", None, Some("0")),
            grouped("dlc2", None, Some("1")),
            grouped("old", Some(3), Some("9")),
            grouped("loose", None, None),
        ]);
        s.groups = vec![g("0", "", Some(0)), g("1", "The Pale Reach", Some(2561440)), g("5", "Empty", None)];
        let sections = s.sections();
        assert_eq!(
            view(&sections),
            [(Some("0"), vec!["base1", "base2"], 1, 2), (Some("1"), vec!["dlc1", "dlc2"], 1, 2), (None, vec!["old", "loose"], 1, 2),]
        );
        assert_eq!(sections.iter().map(Section::total).sum::<usize>(), s.total());
        assert_eq!(sections.iter().map(Section::unlocked).sum::<usize>(), s.unlocked());
        assert!(sections[1].group.unwrap().is_dlc() && !sections[0].group.unwrap().is_dlc());
        assert_eq!(s.group_of(&s.achievements[4]), None);
    }
}
