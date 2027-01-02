use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime};
use heronite_i18n::tr;

use crate::categories::Categories;
use crate::collection::{group_by_status, FacetKind, Game, SortMode};
use crate::library::CollectionGame;
use crate::models::CompletionStatus;
use crate::protondb::{ProtonDbRatings, ProtonDbTier};
use crate::ratings;
use crate::text::{facet_key, locale_cmp, parse_calendar_date};

/// The field the Collection's list is split into sections by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GroupBy {
    None,
    #[default]
    Status,
    Category,
    Store,
    /// Where the game runs: the emulated system, Linux, Mac or PC.
    Platform,
    /// The emulator an emulated game is played with.
    Emulator,
    Genre,
    Developer,
    Series,
    /// How the game is played (single player, co-operative...).
    GameMode,
    Year,
    Playtime,
    InstallSize,
    Installed,
    /// The month of the latest activity ([`last_activity`]) in the current
    /// year, its year before.
    Activity,
    /// The user's own rating, in the sections of the scale it is given in.
    Rating,
    ProtonDb,
}

impl GroupBy {
    pub const ALL: [GroupBy; 17] = [
        GroupBy::None,
        GroupBy::Status,
        GroupBy::Category,
        GroupBy::Store,
        GroupBy::Platform,
        GroupBy::Emulator,
        GroupBy::Installed,
        GroupBy::Genre,
        GroupBy::Developer,
        GroupBy::Series,
        GroupBy::GameMode,
        GroupBy::Year,
        GroupBy::Rating,
        GroupBy::ProtonDb,
        GroupBy::Activity,
        GroupBy::Playtime,
        GroupBy::InstallSize,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Status => "status",
            Self::Category => "category",
            Self::Store => "store",
            Self::Platform => "platform",
            Self::Emulator => "emulator",
            Self::Genre => "genre",
            Self::Developer => "developer",
            Self::Series => "series",
            Self::GameMode => "gameMode",
            Self::Year => "year",
            Self::Playtime => "playtime",
            Self::InstallSize => "installSize",
            Self::Installed => "installed",
            Self::Activity => "activity",
            Self::Rating => "rating",
            Self::ProtonDb => "protonDb",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.as_str() == value)
    }

    /// A game may sit in several of its sections (one per genre...).
    pub fn many_per_game(self) -> bool {
        matches!(self, Self::Category | Self::Store | Self::Genre | Self::Developer | Self::GameMode)
    }
}

/// Values kept outside the library, keyed by game unless noted.
#[derive(Debug, Clone, Default)]
pub struct GameExtras {
    pub added: HashMap<String, String>,
    /// Size on disk of installed games, in bytes.
    pub sizes: HashMap<String, u64>,
    /// Name of the system an emulated game runs on.
    pub systems: HashMap<String, String>,
    pub system_ids: HashMap<String, String>,
    pub emulators: HashMap<String, String>,
    /// Compatibility ratings by Steam app id.
    pub protondb: ProtonDbRatings,
}

/// Everything sorting and grouping read besides the games themselves.
#[derive(Clone, Copy, Default)]
pub struct Organize<'a> {
    pub extras: Option<&'a GameExtras>,
    /// The user's ratings, `1..=100` ([`crate::ratings`]).
    pub ratings: Option<&'a HashMap<String, u8>>,
    pub categories: Option<&'a Categories>,
    pub statuses: &'a [CompletionStatus],
    /// Group native Linux games with the PC ones.
    pub combine_pc_linux: bool,
}

impl Organize<'_> {
    pub fn added<'g>(&'g self, g: &CollectionGame) -> Option<&'g str> {
        self.extras?.added.get(&g.key).map(String::as_str)
    }

    pub fn size(&self, g: &CollectionGame) -> Option<u64> {
        self.extras?.sizes.get(&g.key).copied().filter(|b| *b > 0)
    }

    pub fn rating(&self, g: &CollectionGame) -> Option<u8> {
        self.ratings?.get(&g.key).copied().filter(|r| *r > 0)
    }

    pub fn protondb(&self, g: &CollectionGame) -> Option<ProtonDbTier> {
        let emulated = self.system_id(g).is_some()
            || g.launch_kind.as_deref() == Some("emulator")
            || self.extras.is_some_and(|e| e.systems.contains_key(&g.key));
        self.extras?.protondb.for_game(g, emulated)
    }

    /// The local emulated system's id, for consumers that need a stable
    /// platform identity rather than the display name or catalog metadata.
    pub fn system_id<'g>(&'g self, g: &CollectionGame) -> Option<&'g str> {
        if g.launch_kind.as_deref() != Some("emulator") {
            return None;
        }
        Some(self.extras.and_then(|e| e.system_ids.get(&g.key)).map(String::as_str).filter(|id| !id.trim().is_empty()).unwrap_or("other"))
    }

    /// The emulated system's name, `None` for any other game and for a ROM of an unknown system.
    pub fn system<'g>(&'g self, g: &CollectionGame) -> Option<&'g str> {
        let extras = self.extras?;
        let name = extras.systems.get(&g.key).map(String::as_str).filter(|s| !s.is_empty())?;
        // "other" is also the id of a system the user named, which keeps its name.
        let unknown = name == "Other" && extras.system_ids.get(&g.key).is_none_or(|id| id == "other");
        (!unknown).then_some(name)
    }

    /// Where a game comes from, in a word: the emulated system, else the store
    /// (the store of every ROM is "Emulator", which says little).
    pub fn origin<'g>(&'g self, g: &'g CollectionGame) -> &'g str {
        self.system(g).unwrap_or(g.source_label)
    }

    /// The emulated systems among `games`, by name.
    pub fn systems_of<'g>(&'g self, games: &[&CollectionGame]) -> Vec<&'g str> {
        let mut names: Vec<&str> = games.iter().filter_map(|g| self.system(g)).collect();
        names.sort_by(|a, b| locale_cmp(a, b));
        names.dedup();
        names
    }

    /// The emulated system, else Linux / Mac for a native game, else PC.
    pub fn platform(&self, g: &CollectionGame) -> String {
        if let Some(system) = self.extras.and_then(|e| e.systems.get(&g.key)).filter(|s| !s.is_empty()) {
            return system.clone();
        }
        if g.launch_kind.as_deref() == Some("emulator") {
            return "Other".into();
        }
        let native = g.game.install.platform.as_deref().map(str::to_ascii_lowercase);
        match native.as_deref() {
            Some("linux") => "Linux".into(),
            Some("osx" | "mac") => "Mac".into(),
            _ => "PC".into(),
        }
    }

    /// The system a game is grouped under: its [`Self::platform`], with Linux
    /// as PC when the user combines them.
    pub fn system_group(&self, g: &CollectionGame) -> String {
        let platform = self.platform(g);
        if self.combine_pc_linux && platform == "Linux" {
            return "PC".into();
        }
        platform
    }

    /// Whether `g` belongs to the system `name`. Linux keeps matching its own
    /// games when combined, so a tab or shelf made for it is never emptied.
    pub fn in_system(&self, g: &CollectionGame, name: &str) -> bool {
        self.platform(g) == name || self.system_group(g) == name
    }
}

/// Times the game was played (sessions recorded).
pub fn times_played(g: &CollectionGame) -> usize {
    g.sessions.as_ref().map_or(0, |s| s.len())
}

/// `(year, month, day)` of a release date as stores write it (ISO date or
/// instant, "19 Sep, 2022", "Apr 22, 2013", a bare year); month and day are
/// `0` when only the year is known.
pub fn release_ymd(raw: &str) -> Option<(i32, u32, u32)> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(instant) = DateTime::parse_from_rfc3339(value) {
        let local = instant.with_timezone(&Local);
        return Some((local.year(), local.month(), local.day()));
    }
    if let Some(date) = parse_calendar_date(value) {
        return Some(date);
    }
    // "2022", "Q3 2024", "Sep 2022": a plausible year in the text.
    value
        .split(|c: char| !c.is_ascii_digit())
        .filter(|w| w.len() == 4)
        .filter_map(|w| w.parse::<i32>().ok())
        .find(|y| (1950..=2100).contains(y))
        .map(|y| (y, 0, 0))
}

pub fn release_year(g: &CollectionGame) -> Option<i32> {
    g.release_date().and_then(release_ymd).map(|(y, _, _)| y)
}

/// When the player last did something with the game: its last play, or the
/// day it was added (bought, for the stores that tell it) when that is later.
/// Local time; a day alone counts from its start.
pub fn last_activity(g: &CollectionGame, o: &Organize) -> Option<NaiveDateTime> {
    let played = g.last_played.as_deref().and_then(|t| DateTime::parse_from_rfc3339(t.trim()).ok());
    let played = played.map(|t| t.with_timezone(&Local).naive_local());
    let added = o.added(g).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).map(|d| d.and_time(NaiveTime::MIN));
    played.max(added)
}

/// The [`GroupBy::Activity`] section of a time: its month in `this_year`, its
/// year before (`(key, label)`; the keys sort newest first).
fn activity_section(at: NaiveDateTime, this_year: i32) -> (String, String) {
    if at.year() >= this_year {
        let month = at.month();
        (format!("{:04}-{month:02}", at.year()), heronite_i18n::month_name(month).to_owned())
    } else {
        (at.year().to_string(), at.year().to_string())
    }
}

/// A key the sort compares; games without one go last.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SortValue {
    Num(i64),
    Text(String),
}

/// Played timestamps can have different UTC offsets, or just a calendar date.
pub(crate) fn played_time(raw: &str) -> Option<SortValue> {
    if let Ok(t) = DateTime::parse_from_rfc3339(raw.trim()) {
        return Some(SortValue::Num(t.timestamp_millis()));
    }
    let (y, m, d) = parse_calendar_date(raw)?;
    let day = NaiveDate::from_ymd_opt(y, m, d)?;
    Some(SortValue::Num(day.and_time(NaiveTime::MIN).and_utc().timestamp_millis()))
}

/// The value `sort` orders `g` by (bigger and newer first); `None` when the
/// game has none (never played, no rating...). Not used for the title.
pub fn sort_value(g: &CollectionGame, sort: SortMode, o: &Organize) -> Option<SortValue> {
    use SortValue::{Num, Text};
    match sort {
        SortMode::Title => None,
        SortMode::Playtime => (g.playtime_minutes > 0).then_some(Num(g.playtime_minutes as i64)),
        SortMode::LastPlayed => g.last_played.as_deref().and_then(played_time),
        SortMode::DateAdded => o.added(g).map(|d| Text(d.to_owned())),
        SortMode::TimesPlayed => Some(times_played(g)).filter(|n| *n > 0).map(|n| Num(n as i64)),
        SortMode::InstallSize => o.size(g).filter(|_| g.installed).map(|b| Num(b as i64)),
        // Dates only order games within one series, never standalone games.
        SortMode::SeriesRelease if series_key(g).is_none() => None,
        SortMode::ReleaseDate | SortMode::SeriesRelease => {
            g.release_date().and_then(release_ymd).map(|(y, m, d)| Num(i64::from(y) * 10_000 + i64::from(m) * 100 + i64::from(d)))
        }
        SortMode::Rating => o.rating(g).map(|r| Num(i64::from(r))),
        SortMode::ProtonDb => o.protondb(g).map(|t| Num(t.sort_rank())),
        SortMode::CriticScore => g.critic_score().filter(|s| *s > 0.).map(|s| Num((s * 100.).round() as i64)),
        SortMode::RecentActivity => last_activity(g, o).map(|t| Num(t.and_utc().timestamp())),
    }
}

fn roman(word: &str) -> Option<u32> {
    if word.len() < 2 || !word.bytes().all(|b| matches!(b, b'I' | b'V' | b'X')) {
        return None;
    }
    let digit = |b: u8| match b {
        b'I' => 1,
        b'V' => 5,
        _ => 10,
    };
    let bytes = word.as_bytes();
    let mut total = 0i32;
    for (i, &b) in bytes.iter().enumerate() {
        let v = digit(b);
        if bytes.get(i + 1).is_some_and(|&n| digit(n) > v) {
            total -= v;
        } else {
            total += v;
        }
    }
    // Only well-formed numerals: writing the value back gives the word.
    let value = u32::try_from(total).ok().filter(|v| (2..40).contains(v))?;
    (to_roman(value) == word).then_some(value)
}

fn to_roman(mut n: u32) -> String {
    let mut out = String::new();
    for (v, s) in [(10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")] {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

/// What titles are ordered by, as Playnite's sorting name: without a leading
/// "The", "A" or "An", Roman numerals from II up read as numbers and numbers
/// padded so 2 comes before 10 ("Final Fantasy VII" before "IX", "THE
/// FINALS" under F).
pub fn sort_name(title: &str) -> String {
    let t = title.trim();
    let mut rest = t;
    for article in ["the ", "a ", "an "] {
        if t.len() > article.len() && t.get(..article.len()).is_some_and(|p| p.eq_ignore_ascii_case(article)) {
            rest = t[article.len()..].trim_start();
            break;
        }
    }
    let mut out = String::with_capacity(rest.len() + 8);
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.is_empty() {
            return;
        }
        match roman(word) {
            Some(n) => out.push_str(&format!("{n:0>8}")),
            None if word.bytes().all(|b| b.is_ascii_digit()) => {
                let digits = word.trim_start_matches('0');
                out.push_str(&format!("{digits:0>8}"));
            }
            None => out.push_str(word),
        }
        word.clear();
    };
    for c in rest.chars() {
        // Words are runs of letters, or runs of digits ("Hitman3" → "Hitman" "3").
        let same = word.chars().last().is_none_or(|last| last.is_ascii_digit() == c.is_ascii_digit());
        if c.is_alphanumeric() && same {
            word.push(c);
        } else if c.is_alphanumeric() {
            flush(&mut word, &mut out);
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// A section of the grouped list.
#[derive(Debug, Clone)]
pub struct GameGroup {
    /// Status id for status groups; `<field>:<value>` for the others.
    pub id: String,
    pub name: String,
    /// Colour of a status or ProtonDB tier.
    pub color: Option<String>,
    pub games: Vec<Game>,
}

const GB: u64 = 1024 * 1024 * 1024;

fn playtime_ranges() -> [(&'static str, &'static str, u64); 6] {
    [
        ("100h", tr!("100 hours or more"), 100 * 60),
        ("50h", tr!("50 to 100 hours"), 50 * 60),
        ("10h", tr!("10 to 50 hours"), 10 * 60),
        ("1h", tr!("1 to 10 hours"), 60),
        ("0h", tr!("Under 1 hour"), 1),
        ("never", tr!("Never played"), 0),
    ]
}

fn size_ranges() -> [(&'static str, &'static str, u64); 4] {
    [
        ("50gb", tr!("50 GB or more"), 50 * GB),
        ("10gb", tr!("10 to 50 GB"), 10 * GB),
        ("1gb", tr!("1 to 10 GB"), GB),
        ("0gb", tr!("Under 1 GB"), 1),
    ]
}

fn values_of(g: &CollectionGame, by: GroupBy, o: &Organize) -> Vec<(String, String)> {
    let facet = |kind: FacetKind| g.facets[kind.index()].iter().map(|f| (f.key.to_string(), f.value.to_string())).collect();
    match by {
        GroupBy::None | GroupBy::Status => Vec::new(),
        GroupBy::Store => facet(FacetKind::Store),
        GroupBy::Genre => facet(FacetKind::Genre),
        GroupBy::Developer => facet(FacetKind::Developer),
        GroupBy::GameMode => facet(FacetKind::GameMode),
        GroupBy::Series => facet(FacetKind::Series).into_iter().take(1).collect(),
        GroupBy::Category => o
            .categories
            .map(|c| c.of_game(&g.runner, &g.app_name).into_iter().map(|n| (facet_key(n), n.to_owned())).collect())
            .unwrap_or_default(),
        GroupBy::Platform => {
            let p = o.system_group(g);
            vec![(facet_key(&p), p)]
        }
        GroupBy::Emulator => o
            .extras
            .and_then(|e| e.emulators.get(&g.key))
            .filter(|s| !s.is_empty())
            .map(|e| vec![(facet_key(e), e.clone())])
            .unwrap_or_default(),
        GroupBy::Year => release_year(g).map(|y| vec![(y.to_string(), y.to_string())]).unwrap_or_default(),
        GroupBy::Activity => last_activity(g, o).map(|at| vec![activity_section(at, Local::now().year())]).unwrap_or_default(),
        GroupBy::Playtime => {
            let (id, label, _) = playtime_ranges().into_iter().find(|(_, _, least)| g.playtime_minutes >= *least).expect("0 matches");
            vec![(id.into(), label.into())]
        }
        GroupBy::InstallSize => {
            if !g.installed {
                return vec![("none".into(), tr!("Not installed").into())];
            }
            match o.size(g) {
                Some(bytes) => {
                    let (id, label, _) = size_ranges().into_iter().find(|(_, _, least)| bytes >= *least).expect("1 byte matches");
                    vec![(id.into(), label.into())]
                }
                None => vec![("unknown".into(), tr!("Size unknown").into())],
            }
        }
        GroupBy::Installed if g.installed => vec![("yes".into(), tr!("Installed").into())],
        GroupBy::Installed => vec![("no".into(), tr!("Not installed").into())],
        GroupBy::ProtonDb => o.protondb(g).map(|t| vec![(t.as_str().into(), t.label().into())]).unwrap_or_default(),
        GroupBy::Rating => o.rating(g).map(|r| vec![ratings::scale().section(r)]).unwrap_or_default(),
    }
}

fn empty_label(by: GroupBy) -> &'static str {
    match by {
        GroupBy::Category => tr!("Uncategorized"),
        GroupBy::Store => tr!("Unknown store"),
        GroupBy::Genre => tr!("No genre"),
        GroupBy::Developer => tr!("Unknown developer"),
        GroupBy::Series => tr!("No series"),
        GroupBy::Emulator => tr!("Not emulated"),
        GroupBy::GameMode => tr!("No game mode"),
        GroupBy::Year => tr!("Unknown year"),
        GroupBy::Activity => tr!("No activity"),
        GroupBy::Rating => tr!("Not rated"),
        GroupBy::ProtonDb => tr!("No ProtonDB rating"),
        _ => tr!("Other"),
    }
}

pub fn group_games(filtered: &[Game], by: GroupBy, o: &Organize) -> Vec<GameGroup> {
    match by {
        GroupBy::None => {
            return vec![GameGroup { id: "all".into(), name: String::new(), color: None, games: filtered.to_vec() }];
        }
        GroupBy::Status => {
            return group_by_status(filtered, o.statuses)
                .into_iter()
                .map(|s| GameGroup { id: s.id, name: s.name, color: s.color, games: s.games })
                .collect();
        }
        _ => {}
    }
    // key -> (label, games), in first-seen order
    let mut sections: Vec<(String, String, Vec<Game>)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut without = Vec::new();
    for g in filtered {
        let values = values_of(g, by, o);
        if values.is_empty() {
            without.push(g.clone());
        }
        for (key, label) in values {
            let i = *index.entry(key.clone()).or_insert_with(|| {
                sections.push((key, label, Vec::new()));
                sections.len() - 1
            });
            if sections[i].2.last().is_none_or(|last| last.key != g.key) {
                sections[i].2.push(g.clone());
            }
        }
    }
    let rank = |key: &str| -> usize {
        let ids: Vec<&str> = match by {
            GroupBy::Playtime => playtime_ranges().iter().map(|r| r.0).collect(),
            GroupBy::InstallSize => size_ranges().iter().map(|r| r.0).chain(["unknown", "none"]).collect(),
            GroupBy::Installed => vec!["yes", "no"],
            GroupBy::ProtonDb => return ProtonDbTier::ALL.iter().position(|t| t.as_str() == key).unwrap_or(usize::MAX),
            _ => Vec::new(),
        };
        ids.iter().position(|id| *id == key).unwrap_or(usize::MAX)
    };
    sections.sort_by(|a, b| match by {
        GroupBy::Year | GroupBy::Activity | GroupBy::Rating => b.0.cmp(&a.0),
        GroupBy::Playtime | GroupBy::InstallSize | GroupBy::Installed | GroupBy::ProtonDb => rank(&a.0).cmp(&rank(&b.0)),
        _ => locale_cmp(&a.1, &b.1).then_with(|| a.0.cmp(&b.0)),
    });
    let field = by.as_str();
    let mut out: Vec<GameGroup> = sections
        .into_iter()
        .map(|(key, name, games)| GameGroup {
            id: format!("{field}:{key}"),
            name,
            color: if by == GroupBy::ProtonDb { ProtonDbTier::parse(&key).map(|t| t.color_hex().to_owned()) } else { None },
            games,
        })
        .collect();
    if !without.is_empty() {
        out.push(GameGroup { id: format!("{field}:"), name: empty_label(by).into(), color: None, games: without });
    }
    out
}

/// Start of the id of a smart category's section in [`group_games_with`]
/// (manual ones start with `category:`).
pub const SMART_SECTION: &str = "smart-category:";

/// A smart category for [`group_games_with`]: its id, its name and the
/// keys of the games in it.
#[derive(Debug, Clone, Default)]
pub struct SmartSection {
    pub id: String,
    pub name: String,
    /// Shared with the caller's cache: no copy per list build.
    pub games: std::rc::Rc<HashSet<String>>,
}

/// [`group_games`], with [`GroupBy::Category`] also splitting by the
/// `smart` categories: the manual ones A-Z, then the smart ones in their
/// order, then "Uncategorized" (the games in no manual category, as the
/// filter of that name).
pub fn group_games_with(filtered: &[Game], by: GroupBy, o: &Organize, smart: &[SmartSection]) -> Vec<GameGroup> {
    let mut out = group_games(filtered, by, o);
    if by != GroupBy::Category || smart.is_empty() {
        return out;
    }
    let without = out.pop_if(|g| g.id == "category:");
    for s in smart {
        let games: Vec<Game> = filtered.iter().filter(|g| s.games.contains(&g.key)).cloned().collect();
        if !games.is_empty() {
            out.push(GameGroup { id: format!("{SMART_SECTION}{}", s.id), name: s.name.clone(), color: None, games });
        }
    }
    out.extend(without);
    out
}

/// The A-Z order of the Collection's title sort, for lists sorted outside
/// it (console mode, the palette, a game page's related games): by
/// [`CollectionGame::sort_key`], then by title.
pub fn title_order(a: &CollectionGame, b: &CollectionGame) -> Ordering {
    locale_cmp(&a.sort_key, &b.sort_key).then_with(|| locale_cmp(&a.title, &b.title))
}

/// The same name drives the flat Series order and the Grid letter rail.
pub fn series_sort_name(g: &CollectionGame) -> &str {
    g.series_sort_key.as_deref().unwrap_or(&g.sort_key)
}

fn series_key(g: &CollectionGame) -> Option<&str> {
    g.facets[FacetKind::Series.index()].first().map(|f| f.key.as_ref())
}

/// Prepare dates once per sort, as in the desktop Collection.
pub fn sort_series_release(games: &mut [&CollectionGame], org: &Organize) {
    let mut keyed: Vec<_> = games.iter().map(|&g| Keyed::of(g, SortMode::SeriesRelease, org)).collect();
    keyed.sort_unstable_by(|a, b| compare_series(a, b, false));
    for (game, entry) in games.iter_mut().zip(keyed) {
        *game = entry.game;
    }
}

/// Reverse only the alphabet. Within a series keep the oldest game first and unknown dates last.
fn compare_series(a: &Keyed<'_>, b: &Keyed<'_>, descending: bool) -> Ordering {
    // Equal sorting names can belong to different series, or to a standalone game.
    let names = locale_cmp(series_sort_name(a.game), series_sort_name(b.game)).then_with(|| series_key(a.game).cmp(&series_key(b.game)));
    let names = if descending { names.reverse() } else { names };
    names
        .then_with(|| a.value.is_none().cmp(&b.value.is_none()))
        .then_with(|| a.value.cmp(&b.value))
        .then_with(|| title_order(a.game, b.game))
        .then_with(|| a.game.key.cmp(&b.game.key))
}

pub(crate) fn compare_keyed(a: &Keyed<'_>, b: &Keyed<'_>, sort: SortMode, descending: bool) -> Ordering {
    let turn = |o: Ordering| if descending { o.reverse() } else { o };
    let by_name = || title_order(a.game, b.game);
    if sort == SortMode::Title {
        return turn(by_name());
    }
    if sort == SortMode::SeriesRelease {
        return compare_series(a, b, descending);
    }
    match (&a.value, &b.value) {
        (None, None) => by_name(),
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => turn(y.cmp(x)).then_with(by_name),
    }
}

pub(crate) struct Keyed<'a> {
    value: Option<SortValue>,
    game: &'a CollectionGame,
}

impl<'a> Keyed<'a> {
    pub fn of(g: &'a CollectionGame, sort: SortMode, o: &Organize) -> Self {
        Self { value: sort_value(g, sort, o), game: g }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests_support::{game, game_with};

    #[test]
    fn protondb_sections_use_tier_order_and_colors_then_unrated_games() {
        let tiers = ProtonDbTier::ALL;
        let mut games = vec![game("rom", "ROM", |s| s.steam_launch = Some("1".into())), game("unknown", "Unknown", |_| {})];
        let mut by_app = HashMap::new();
        for (id, tier) in (1..).zip(tiers.into_iter().rev()) {
            by_app.insert(id, tier);
            games.push(game(tier.as_str(), tier.label(), |s| s.steam_launch = Some(id.to_string())));
        }
        let extras = GameExtras {
            systems: [(games[0].key.clone(), "Super Nintendo".into())].into(),
            protondb: ProtonDbRatings::from_map(by_app),
            ..Default::default()
        };
        let o = Organize { extras: Some(&extras), ..Default::default() };
        let groups = group_games(&games, GroupBy::ProtonDb, &o);
        assert_eq!(groups.len(), tiers.len() + 1);
        for (group, tier) in groups.iter().zip(tiers) {
            assert_eq!(group.id, format!("protonDb:{}", tier.as_str()));
            assert_eq!(group.name, tier.label());
            assert_eq!(group.color.as_deref(), Some(tier.color_hex()));
            assert_eq!(group.games.len(), 1);
            assert_eq!(group.games[0].app_name, tier.as_str());
        }
        let unrated = groups.last().unwrap();
        assert_eq!(unrated.id, "protonDb:");
        assert_eq!(unrated.name, "No ProtonDB rating");
        assert_eq!(unrated.color, None);
        assert_eq!(unrated.games.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["ROM", "Unknown"]);
    }

    #[test]
    fn sort_names_drop_articles_and_read_numbers() {
        assert_eq!(sort_name("THE FINALS"), "FINALS");
        assert_eq!(sort_name("A Plague Tale: Innocence"), "Plague Tale: Innocence");
        assert_eq!(sort_name("An Untitled Story"), "Untitled Story");
        assert_eq!(sort_name("The"), "The");
        assert_eq!(sort_name("Anno 1800"), "Anno 00001800");
        assert_eq!(sort_name("Final Fantasy VII"), "Final Fantasy 00000007");
        assert_eq!(sort_name("Final Fantasy X"), "Final Fantasy X", "one letter stays");
        assert_eq!(sort_name("Hitman3"), "Hitman00000003");
        assert_eq!(sort_name("Civilization VI"), "Civilization 00000006");
        assert_eq!(sort_name("Mix IIV"), "Mix IIV", "not a numeral");
        let mut titles = ["Final Fantasy IX", "Street Fighter 30th Anniversary", "Final Fantasy VII", "THE FINALS", "Street Fighter 6"];
        titles.sort_by(|a, b| locale_cmp(&sort_name(a), &sort_name(b)));
        assert_eq!(titles, ["Final Fantasy VII", "Final Fantasy IX", "THE FINALS", "Street Fighter 6", "Street Fighter 30th Anniversary"]);
    }

    #[test]
    fn a_rom_comes_from_its_system_and_other_games_from_their_store() {
        let rom = |key: &str| game(key, key, |_| {});
        let games = [rom("snes"), rom("mega"), rom("mega2"), rom("unknown"), rom("named"), rom("pc")];
        let of = |list: &[(&str, &str)]| list.iter().map(|(k, v)| (games_key(&games, k), v.to_string())).collect();
        let extras = GameExtras {
            systems: of(&[
                ("snes", "Super Nintendo"),
                ("mega", "Mega Drive"),
                ("mega2", "Mega Drive"),
                ("unknown", "Other"),
                ("named", "My Arcade"),
            ]),
            system_ids: of(&[
                ("snes", "nintendo_super_nes"),
                ("mega", "sega_genesis"),
                ("mega2", "sega_genesis"),
                ("unknown", "other"),
                ("named", "other"),
            ]),
            ..Default::default()
        };
        let o = Organize { extras: Some(&extras), ..Default::default() };
        let store = games[0].source_label;
        let origins: Vec<_> = games.iter().map(|g| o.origin(g)).collect();
        assert_eq!(origins, ["Super Nintendo", "Mega Drive", "Mega Drive", store, "My Arcade", store]);
        let all: Vec<&CollectionGame> = games.iter().map(|g| g.as_ref()).collect();
        assert_eq!(o.systems_of(&all), ["Mega Drive", "My Arcade", "Super Nintendo"]);
        assert!(Organize::default().system(&games[0]).is_none());
    }

    fn games_key(games: &[Game], title: &str) -> String {
        games.iter().find(|g| g.title == title).unwrap().key.clone()
    }

    fn series_game(title: &str, series: Option<&str>, date: Option<&str>, sorting_name: Option<&str>) -> Game {
        game_with(title, "sideload", |info, _, metadata, _, _| {
            info.title = title.into();
            metadata.series = series.map(str::to_owned);
            metadata.release_date = date.map(str::to_owned);
            metadata.sort_name = sorting_name.map(str::to_owned);
        })
    }

    fn in_series_order<const N: usize>(games: &[Game; N]) -> [&CollectionGame; N] {
        let mut ordered = games.each_ref().map(AsRef::as_ref);
        sort_series_release(&mut ordered, &Organize::default());
        ordered
    }

    #[test]
    fn series_sort_keeps_sequels_in_release_order_among_standalone_games() {
        let series = Some("Orion");
        let games = [
            series_game("Quartz", None, Some("2023"), None),
            series_game("Orion: Dawn", series, Some("2011-08-23"), None),
            series_game("Orion: Undated", series, None, None),
            series_game("Orion: Twilight", Some("  ÓRION  "), Some("2003"), Some("Twilight")),
            series_game("Orion", series, Some("2000-06-23"), None),
            series_game("The Zoo", Some(" "), None, Some("Alpha")),
        ];
        assert_eq!(
            in_series_order(&games).map(|g| g.title.as_str()),
            ["The Zoo", "Orion", "Orion: Twilight", "Orion: Dawn", "Orion: Undated", "Quartz"]
        );
    }

    #[test]
    fn series_sort_uses_title_rules_for_articles_numbers_and_roman_numerals() {
        let games = [
            series_game("The Witness", None, None, None),
            series_game("Ivory", Some("The Witcher"), Some("2002"), None),
            series_game("Tide", None, None, None),
            series_game("Venus", None, None, None),
            series_game("Seven", Some("A Saga VII"), Some("2001"), None),
            series_game("Ten", Some("Saga 10"), None, None),
            series_game("Two", Some("Saga 2"), None, None),
            series_game("Last", Some("An Unwritten Story"), None, None),
            series_game("Xenon", None, None, None),
        ];
        assert_eq!(
            in_series_order(&games).map(|g| g.title.as_str()),
            ["Two", "Seven", "Ten", "Tide", "Last", "Venus", "Ivory", "The Witness", "Xenon"]
        );
    }

    #[test]
    fn series_sort_keeps_equal_sorting_names_separate_and_each_facet_together() {
        use crate::collection::{filter_games, ViewQuery};

        let games = [
            series_game("Late", Some("Forest"), Some("2010"), None),
            series_game("Unknown", Some("The Forest"), None, None),
            series_game("Middle", Some("The Forest"), Some("2005"), None),
            series_game("Early", Some(" FÓREST "), Some("2002"), None),
            series_game("Sequel", Some("Saga VII"), Some("1999"), None),
            series_game("Original", Some("  Sága   vii "), Some("1995"), None),
            series_game("Between", Some("Saga 10"), None, None),
        ];
        let titles = |descending| {
            let query = ViewQuery { sort: SortMode::SeriesRelease, descending, ..Default::default() };
            filter_games(&games, &query).into_iter().map(|g| g.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(titles(false), ["Early", "Late", "Middle", "Unknown", "Original", "Sequel", "Between"]);
        assert_eq!(titles(true), ["Between", "Original", "Sequel", "Middle", "Unknown", "Early", "Late"]);
    }

    #[test]
    fn series_sort_uses_partial_dates_and_title_order_for_ties_and_unknown_dates() {
        let series = Some("Series");
        let games = [
            series_game("Alpha", series, Some("2020-02-01"), None),
            series_game("Zeta", series, Some("Feb 1, 2020"), Some("Aardvark")),
            series_game("Year only", series, Some("Q3 2020"), None),
            series_game("Episode 10", series, None, None),
            series_game("Episode 2", series, None, None),
            series_game("Invalid date", series, Some("Coming soon"), Some("Zebra")),
        ];
        assert_eq!(
            in_series_order(&games).map(|g| g.title.as_str()),
            ["Year only", "Zeta", "Alpha", "Episode 2", "Episode 10", "Invalid date"]
        );
    }

    #[test]
    fn series_sort_never_uses_dates_to_order_standalone_games_with_the_same_sorting_name() {
        let games = [series_game("Zulu", None, Some("1999"), Some("Echo")), series_game("Alpha", None, Some("2002"), Some("Echo"))];
        assert_eq!(in_series_order(&games).map(|g| g.title.as_str()), ["Alpha", "Zulu"]);
    }

    #[test]
    fn series_sort_breaks_identical_title_and_date_ties_by_game_key() {
        let copy = |app| game(app, "Echo", |s| s.series = Some("Orion".into()));
        let games = [copy("snes"), copy("gba")];
        assert_eq!(in_series_order(&games).map(|g| g.app_name.as_str()), ["gba", "snes"]);
    }

    #[test]
    fn desktop_series_sort_reverses_names_only_and_keeps_search_and_custom_orders_first() {
        use crate::collection::{filter_games, filter_games_in_order, RankedOrder, ViewQuery};

        let games = [
            series_game("Orbit", None, None, Some("Zulu")),
            series_game("Orbit: Alpha", Some("Orion"), None, None),
            series_game("Orbit: Beta", Some("Orion"), Some("2011"), None),
            series_game("Orbit: Dawn", Some("  ÓRION "), Some("2000"), None),
            series_game("Amber", None, None, None),
        ];
        let titles = |ordered: Vec<Game>| ordered.into_iter().map(|g| g.title.clone()).collect::<Vec<_>>();
        let mut query = ViewQuery { sort: SortMode::SeriesRelease, ..Default::default() };
        assert_eq!(titles(filter_games(&games, &query)), ["Amber", "Orbit: Dawn", "Orbit: Beta", "Orbit: Alpha", "Orbit"]);
        query.descending = true;
        assert_eq!(titles(filter_games(&games, &query)), ["Orbit", "Orbit: Dawn", "Orbit: Beta", "Orbit: Alpha", "Amber"]);
        query.descending = false;
        query.search = "orbit".into();
        assert_eq!(titles(filter_games(&games, &query))[0], "Orbit");
        query.search.clear();
        let order = RankedOrder { rank: &|g| Some(g.title.len()), descending: false };
        let ranked = filter_games_in_order(&games, &query, &|g| g.title != "Amber", &Organize::default(), Some(&order));
        assert_eq!(titles(ranked), ["Orbit", "Orbit: Beta", "Orbit: Dawn", "Orbit: Alpha"]);
    }

    #[test]
    fn groups_by_genre_year_and_ranges() {
        let games = vec![
            game("a", "Alpha", |s| {
                s.genres = vec!["RPG".into(), "Action".into()];
                s.minutes = 6000;
            }),
            game("b", "Beta", |s| {
                s.genres = vec!["rpg".into()];
                s.minutes = 30;
            }),
            game("c", "Gamma", |_| {}),
        ];
        let o = Organize::default();
        let genre = group_games(&games, GroupBy::Genre, &o);
        let summary: Vec<_> = genre.iter().map(|g| (g.name.as_str(), g.games.len())).collect();
        assert_eq!(summary, [("Action", 1), ("RPG", 2), ("No genre", 1)]);
        assert_eq!(genre[1].id, "genre:rpg");
        let time = group_games(&games, GroupBy::Playtime, &o);
        let summary: Vec<_> = time.iter().map(|g| (g.id.as_str(), g.games.len())).collect();
        assert_eq!(summary, [("playtime:100h", 1), ("playtime:0h", 1), ("playtime:never", 1)]);
        let size = group_games(&games, GroupBy::InstallSize, &o);
        assert_eq!(size.len(), 1);
        assert_eq!(size[0].id, "installSize:none");
        let all = group_games(&games, GroupBy::None, &o);
        assert_eq!(all[0].games.len(), 3);
    }

    fn at(y: i32, m: u32, d: u32, h: u32) -> String {
        let local = NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap().and_local_timezone(Local).unwrap();
        local.to_rfc3339()
    }

    #[test]
    fn recent_activity_takes_the_later_of_the_last_play_and_the_day_added() {
        let year = Local::now().year();
        let games = vec![
            game("played", "Played", |s| s.last_played = Some(at(year, 1, 10, 20))),
            game("bought", "Bought", |_| {}),
            game("both", "Both", |s| s.last_played = Some(at(year - 3, 5, 1, 20))),
            game("old", "Old", |s| s.last_played = Some(at(year - 1, 12, 31, 23))),
            game("none", "None", |_| {}),
        ];
        let added = [("sideload_bought", format!("{year}-01-11")), ("sideload_both", format!("{}-02-01", year - 2))];
        let extras = GameExtras { added: added.into_iter().map(|(k, d)| (k.to_owned(), d)).collect(), ..Default::default() };
        let o = Organize { extras: Some(&extras), ..Default::default() };
        let mut order: Vec<_> = games.iter().filter_map(|g| last_activity(g, &o).map(|t| (t, g.title.as_str()))).collect();
        order.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let titles: Vec<_> = order.iter().map(|(_, t)| *t).collect();
        assert_eq!(titles, ["Bought", "Played", "Old", "Both"], "an added day counts from its start, after a play the day before");
        assert_eq!(sort_value(&games[4], SortMode::RecentActivity, &o), None);

        let groups = group_games(&games, GroupBy::Activity, &o);
        let summary: Vec<_> = groups.iter().map(|g| (g.id.clone(), g.name.clone(), g.games.len())).collect();
        let (last, two) = ((year - 1).to_string(), (year - 2).to_string());
        assert_eq!(
            summary,
            [
                (format!("activity:{year}-01"), "January".to_string(), 2),
                (format!("activity:{last}"), last.clone(), 1),
                (format!("activity:{two}"), two.clone(), 1),
                ("activity:".to_string(), "No activity".to_string(), 1),
            ]
        );
    }

    #[test]
    fn activity_sections_are_months_this_year_and_years_before() {
        let day = |y, m| NaiveDate::from_ymd_opt(y, m, 15).unwrap().and_time(NaiveTime::MIN);
        assert_eq!(activity_section(day(2026, 12), 2026), ("2026-12".into(), "December".into()));
        assert_eq!(activity_section(day(2026, 3), 2026), ("2026-03".into(), "March".into()));
        assert_eq!(activity_section(day(2025, 12), 2026), ("2025".into(), "2025".into()));
        let mut keys = vec!["2025", "2026-03", "2026-12", "2019"];
        keys.sort_by_key(|k| std::cmp::Reverse(*k));
        assert_eq!(keys, ["2026-12", "2026-03", "2025", "2019"]);
    }

    #[test]
    fn ratings_sort_and_split_the_list() {
        let games = ["a", "b", "c", "d"].map(|k| game(k, k, |_| {}));
        let ratings: HashMap<String, u8> = [("sideload_a", 100), ("sideload_b", 87), ("sideload_c", 80)].map(|(k, r)| (k.into(), r)).into();
        let o = Organize { ratings: Some(&ratings), ..Default::default() };
        let split: Vec<_> = group_games(&games, GroupBy::Rating, &o).iter().map(|g| (g.name.clone(), g.games.len())).collect();
        assert_eq!(split, [("5 \u{2605}", 1), ("4\u{2013}4.5 \u{2605}", 2), ("Not rated", 1)].map(|(n, c)| (n.to_owned(), c)));
        let mut order: Vec<_> = games.iter().map(|g| (sort_value(g, SortMode::Rating, &o), g.title.as_str())).collect();
        order.sort_by(|a, b| b.0.cmp(&a.0));
        assert_eq!(order.iter().map(|(_, t)| *t).collect::<String>(), "abcd", "87 comes before 80, though both show in one section");
    }
}
