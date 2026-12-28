use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::Result;
use chrono::{DateTime, NaiveDate, SecondsFormat, TimeZone, Utc};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json_store;
use crate::models::{Extra, LocalGameSession};
use crate::paths::DataPaths;
use crate::timeline::{days_of_moments, TimelineDay};

/// `source` of an entry written in the Collection.
pub const SOURCE_APP: &str = "app";
/// `source` of an entry written (or marked) in the in-game overlay.
pub const SOURCE_OVERLAY: &str = "overlay";
pub const SOURCE_ACHIEVEMENT: &str = "achievement";

/// A snapshot keeps the moment readable even if the achievement source goes away.
/// The game's journal key, source and id identify the unlock independently of its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementLink {
    pub source: String,
    pub id: String,
    pub name: String,
    pub unlocked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    /// The moment the note is about (RFC 3339).
    pub at: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot: Option<String>,
    /// Path of the replay (a video of the seconds before `at`) it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// Unlocks caught in one frame or replay share one editable entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub achievements: Vec<AchievementLink>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Entry {
    /// A new entry about `at` (now when `None`).
    pub fn new(at: Option<DateTime<Utc>>, text: &str, shot: Option<String>, source: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let now = Utc::now();
        let stamp = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let n = NEXT.fetch_add(1, Ordering::Relaxed) & 0xffff;
        Self {
            id: format!("{:x}-{:04x}-{:x}", now.timestamp_millis(), n, std::process::id() & 0xfff),
            at: at.unwrap_or(now).to_rfc3339_opts(SecondsFormat::Millis, true),
            text: text.trim().to_owned(),
            shot,
            clip: None,
            achievements: Vec::new(),
            source: source.to_owned(),
            created_at: stamp.clone(),
            updated_at: stamp,
            extra: Extra::new(),
        }
    }

    /// The entry about a saved replay.
    pub fn with_clip(mut self, clip: String) -> Self {
        self.clip = Some(clip);
        self
    }

    /// `at` in unix milliseconds.
    pub fn at_ms(&self) -> Option<i64> {
        DateTime::parse_from_rfc3339(&self.at).ok().map(|d| d.timestamp_millis())
    }

    /// A moment marked in-game with no words yet.
    pub fn is_moment(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// A replay or automatic capture counts as a note once the user writes
    /// about it. A manually marked moment still counts on its own.
    pub fn counts_as_note(&self) -> bool {
        !self.is_moment() || (self.clip.is_none() && !self.is_achievement())
    }

    pub fn is_achievement(&self) -> bool {
        self.source == SOURCE_ACHIEVEMENT && !self.achievements.is_empty()
    }

    /// Only open the file linked by the journal. A missing file leaves
    /// the entry and any notes intact.
    pub fn moment_media(&self) -> Option<PathBuf> {
        let path = match (&self.shot, &self.clip) {
            (Some(shot), None) => {
                let path = Path::new(shot);
                if !matches!(path.extension()?.to_str()?, "png" | "webp") {
                    return None;
                }
                path
            }
            (None, Some(clip)) => {
                let path = Path::new(clip);
                if path.extension()? != "mp4" {
                    return None;
                }
                path
            }
            _ => return None,
        };
        (path.is_absolute() && path.is_file()).then(|| path.to_path_buf())
    }

    /// Label for compact views with one line for both the unlock and its note.
    pub fn caption(&self) -> String {
        match (self.is_achievement(), self.is_moment()) {
            (true, true) => self.achievement_names(),
            (true, false) => format!("{} · {}", self.achievement_names(), self.text.trim()),
            _ => self.text.trim().to_owned(),
        }
    }

    pub fn achievement_names(&self) -> String {
        self.achievements.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(" · ")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOff {
    pub text: String,
    #[serde(default)]
    pub at: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// One game's journal.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameJournal {
    pub entries: Vec<Entry>,
    pub left_off: Option<LeftOff>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JournalFile {
    #[serde(default)]
    entries: IndexMap<String, Vec<Value>>,
    #[serde(default)]
    left_off: IndexMap<String, Value>,
    #[serde(flatten)]
    extra: Extra,
}

/// The journal's key of a game: its `CollectionGame.key` (`runner_appName`).
pub fn collection_key(runner: &str, app_name: &str) -> String {
    format!("{runner}_{app_name}")
}

fn parse_entry(v: &Value) -> Option<Entry> {
    serde_json::from_value::<Entry>(v.clone()).ok().filter(|e| !e.id.is_empty() && e.at_ms().is_some())
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The journal of `key`; a missing or broken file gives an empty one.
pub fn load(paths: &DataPaths, key: &str) -> GameJournal {
    let file: JournalFile = json_store::read(&paths.journal()).unwrap_or_default();
    let mut entries: Vec<Entry> = file.entries.get(key).map(|list| list.iter().filter_map(parse_entry).collect()).unwrap_or_default();
    entries.sort_by_key(|e| e.at_ms().unwrap_or(0));
    let left_off =
        file.left_off.get(key).and_then(|v| serde_json::from_value::<LeftOff>(v.clone()).ok()).filter(|l| !l.text.trim().is_empty());
    GameJournal { entries, left_off }
}

/// Adds `entry` to the journal of `key`.
pub fn add(paths: &DataPaths, key: &str, entry: &Entry) -> Result<()> {
    let value = serde_json::to_value(entry)?;
    json_store::update::<JournalFile, _>(&paths.journal(), |file| {
        file.entries.entry(key.to_owned()).or_default().push(value);
        Ok(())
    })
}

/// Read the journal once for a review of the whole library.
pub fn achievement_moments(paths: &DataPaths) -> impl Iterator<Item = (String, Entry)> {
    let file: JournalFile = json_store::read(&paths.journal()).unwrap_or_default();
    file.entries.into_iter().flat_map(|(key, entries)| {
        entries.into_iter().filter_map(move |v| {
            if v.get("source")?.as_str()? != SOURCE_ACHIEVEMENT {
                return None;
            }
            let entry = parse_entry(&v)?;
            entry.is_achievement().then(|| (key.clone(), entry))
        })
    })
}

/// Two live reads may report different unlocks in the same second. If
/// they shared a capture, append to its entry without disturbing edits.
pub fn add_moment(paths: &DataPaths, key: &str, entry: &Entry) -> Result<()> {
    json_store::update::<JournalFile, _>(&paths.journal(), |file| {
        let list = file.entries.entry(key.to_owned()).or_default();
        for value in list.iter_mut().rev() {
            if value.get("source").and_then(Value::as_str) != Some(SOURCE_ACHIEVEMENT)
                || value.get("shot").and_then(Value::as_str) != entry.shot.as_deref()
                || value.get("clip").and_then(Value::as_str) != entry.clip.as_deref()
            {
                continue;
            }
            let Some(links) = value.get_mut("achievements").and_then(Value::as_array_mut) else { continue };
            for link in &entry.achievements {
                if !links.iter().any(|a| a["source"] == link.source && a["id"] == link.id) {
                    links.push(serde_json::to_value(link)?);
                }
            }
            return Ok(());
        }
        list.push(serde_json::to_value(entry)?);
        Ok(())
    })
}

/// Keep the exact name the compressor chose, including a collision suffix.
pub fn follow_conversion(paths: &DataPaths, from: &Path, to: &Path) -> Result<()> {
    let Some(from) = from.to_str().filter(|p| p.ends_with(".moment.png")) else { return Ok(()) };
    let to = to.to_str().ok_or_else(|| anyhow::anyhow!("invalid capture path"))?;
    json_store::update_if_changed::<JournalFile, _>(&paths.journal(), |file| {
        for entry in file.entries.values_mut().flatten().filter(|e| e["source"] == SOURCE_ACHIEVEMENT) {
            if entry["shot"] == from {
                entry["shot"] = Value::from(to);
            }
        }
        Ok(())
    })
}

/// Changes the text of entry `id` (an empty text makes it a marked moment
/// again). `false` when there is no such entry.
pub fn set_text(paths: &DataPaths, key: &str, id: &str, text: &str) -> Result<bool> {
    json_store::update::<JournalFile, _>(&paths.journal(), |file| {
        let Some(list) = file.entries.get_mut(key) else { return Ok(false) };
        let Some(obj) = list.iter_mut().filter_map(Value::as_object_mut).find(|o| o.get("id").and_then(Value::as_str) == Some(id)) else {
            return Ok(false);
        };
        obj.insert("text".into(), Value::from(text.trim()));
        obj.insert("updatedAt".into(), Value::from(now()));
        Ok(true)
    })
}

/// Removes entry `id`; gives it back (for undo).
pub fn remove(paths: &DataPaths, key: &str, id: &str) -> Result<Option<Entry>> {
    json_store::update::<JournalFile, _>(&paths.journal(), |file| {
        let Some(list) = file.entries.get_mut(key) else { return Ok(None) };
        let Some(i) = list.iter().position(|v| v.get("id").and_then(Value::as_str) == Some(id)) else { return Ok(None) };
        let removed = parse_entry(&list.remove(i));
        if list.is_empty() {
            file.entries.shift_remove(key);
        }
        Ok(removed)
    })
}

/// Sets the "where I left off" line of `key` (empty removes it).
pub fn set_left_off(paths: &DataPaths, key: &str, text: &str) -> Result<()> {
    let text = text.trim();
    json_store::update::<JournalFile, _>(&paths.journal(), |file| {
        if text.is_empty() {
            file.left_off.shift_remove(key);
        } else {
            let left = LeftOff { text: text.to_owned(), at: now(), extra: Extra::new() };
            file.left_off.insert(key.to_owned(), serde_json::to_value(left)?);
        }
        Ok(())
    })
}

/// Puts back a "where I left off" line as it was (its `at` included).
pub fn restore_left_off(paths: &DataPaths, key: &str, left: &LeftOff) -> Result<()> {
    json_store::update::<JournalFile, _>(&paths.journal(), |file| {
        file.left_off.insert(key.to_owned(), serde_json::to_value(left)?);
        Ok(())
    })
}

/// Whether the stored `shot` is the screenshot at `path`: the same file, or
/// the same name in the same folder with another extension (the background
/// compression turns `.png` captures into `.webp`).
pub fn is_shot(stored: &str, path: &Path) -> bool {
    let stored = Path::new(stored);
    stored == path || (stored.parent() == path.parent() && stored.file_stem().is_some() && stored.file_stem() == path.file_stem())
}

/// A day of the journal: a timeline day, a day with entries, or both.
#[derive(Debug, Clone, PartialEq)]
pub struct JournalDay {
    pub date: NaiveDate,
    pub timeline: Option<usize>,
    pub entries: Vec<usize>,
}

/// The days of the timeline and the days the entries fall on (by the
/// screenshots' rule), newest first.
pub fn journal_days<Tz: TimeZone>(timeline: &[TimelineDay], entries: &[Entry], sessions: &[LocalGameSession], tz: &Tz) -> Vec<JournalDay> {
    let mut days: std::collections::BTreeMap<NaiveDate, JournalDay> = std::collections::BTreeMap::new();
    for (i, day) in timeline.iter().enumerate() {
        days.insert(day.date, JournalDay { date: day.date, timeline: Some(i), entries: Vec::new() });
    }
    let moments: Vec<(usize, i64)> = entries.iter().enumerate().filter_map(|(i, e)| e.at_ms().map(|ms| (i, ms))).collect();
    let dates = days_of_moments(sessions, &moments.iter().map(|(_, ms)| *ms).collect::<Vec<_>>(), tz);
    let mut placed: Vec<(i64, usize, NaiveDate)> =
        moments.iter().zip(dates).filter_map(|((i, ms), date)| date.map(|d| (*ms, *i, d))).collect();
    placed.sort_unstable();
    for (_, i, date) in placed {
        days.entry(date).or_insert_with(|| JournalDay { date, timeline: None, entries: Vec::new() }).entries.push(i);
    }
    days.into_values().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        (dir, paths)
    }

    fn at(s: &str) -> Option<DateTime<Utc>> {
        Some(DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc))
    }

    #[test]
    fn missing_or_broken_file_is_empty() {
        let (_dir, paths) = paths();
        assert_eq!(load(&paths, "a"), GameJournal::default());
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.journal(), "{ not json").unwrap();
        assert_eq!(load(&paths, "a"), GameJournal::default());
        assert!(add(&paths, "a", &Entry::new(None, "x", None, SOURCE_APP)).is_err(), "a broken file is not overwritten");
    }

    #[test]
    fn add_edit_remove_sorted_by_moment() {
        let (_dir, paths) = paths();
        let late = Entry::new(at("2026-07-06T20:00:00Z"), "  late  ", None, SOURCE_APP);
        let early = Entry::new(at("2026-07-05T20:00:00Z"), "", Some("/c/a.png".into()), SOURCE_OVERLAY);
        add(&paths, "g", &late).unwrap();
        add(&paths, "g", &early).unwrap();
        add(&paths, "other", &Entry::new(None, "x", None, SOURCE_APP)).unwrap();
        let j = load(&paths, "g");
        assert_eq!(j.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [early.id.as_str(), late.id.as_str()]);
        assert_eq!(j.entries[1].text, "late");
        assert!(j.entries[0].is_moment());

        assert!(set_text(&paths, "g", &early.id, " found it ").unwrap());
        assert!(!set_text(&paths, "g", "nope", "x").unwrap());
        assert_eq!(load(&paths, "g").entries[0].text, "found it");

        let gone = remove(&paths, "g", &late.id).unwrap().unwrap();
        assert_eq!(gone.text, "late");
        assert_eq!(load(&paths, "g").entries.len(), 1);
        add(&paths, "g", &gone).unwrap();
        assert_eq!(load(&paths, "g").entries.len(), 2, "a removed entry comes back (undo)");
        assert_eq!(load(&paths, "other").entries.len(), 1);
    }

    #[test]
    fn one_capture_keeps_its_unlocks_notes_and_game_when_reopened_or_compressed() {
        let (dir, p) = paths();
        let local = dir.path().join("frame.moment.png");
        let time = at("2026-12-26T14:00:03Z").unwrap();
        let link = |id: &str| AchievementLink { source: "local".into(), id: id.into(), name: id.into(), unlocked_at: time };
        let key = collection_key("sideload", "sky");
        let mut entry = Entry::new(Some(time), "", Some(local.to_string_lossy().into()), SOURCE_ACHIEVEMENT);
        entry.achievements = vec![link("First")];
        assert!(!entry.counts_as_note());
        let mark = Entry::new(Some(time), "", None, SOURCE_OVERLAY);
        assert!(mark.counts_as_note());
        assert!(!mark.with_clip("replay.mp4".into()).counts_as_note());
        std::fs::write(&local, b"frame").unwrap();
        add_moment(&p, &key, &entry).unwrap();
        set_text(&p, &key, &entry.id, "A note").unwrap();
        entry.achievements.push(link("Second"));
        add_moment(&p, &key, &entry).unwrap();
        add(&p, "other", &Entry::new(None, "unrelated", None, SOURCE_APP)).unwrap();
        let reopened = DataPaths::at(dir.path());
        let journal = load(&reopened, &key);
        assert_eq!(journal.entries.len(), 1);
        let moment = &journal.entries[0];
        assert_eq!(moment.achievements, entry.achievements);
        assert_eq!(moment.achievement_names(), "First · Second");
        assert_eq!(moment.text, "A note");
        assert_eq!(moment.caption(), "First · Second · A note");
        assert!(moment.counts_as_note());
        assert_eq!(moment.moment_media().as_ref(), Some(&local));
        std::fs::write(local.with_extension("webp"), b"unrelated").unwrap();
        let compressed = dir.path().join("frame.moment-2.webp");
        std::fs::rename(&local, &compressed).unwrap();
        assert!(moment.moment_media().is_none(), "never substitute another image");
        follow_conversion(&reopened, &local, &compressed).unwrap();
        let journal = load(&reopened, &key);
        let moment = &journal.entries[0];
        assert_eq!(moment.moment_media().as_ref(), Some(&compressed));
        std::fs::remove_file(compressed).unwrap();
        assert!(moment.moment_media().is_none());
        assert_eq!(achievement_moments(&reopened).collect::<Vec<_>>(), [(key, moment.clone())]);
    }

    #[test]
    fn a_missing_or_invalid_capture_is_never_opened_as_a_moment() {
        let (dir, _) = paths();
        let clip = dir.path().join("replay.mp4");
        let mut entry = Entry::new(None, "", None, SOURCE_ACHIEVEMENT).with_clip(clip.to_string_lossy().into());
        assert!(entry.moment_media().is_none());
        std::fs::write(&clip, b"video").unwrap();
        assert_eq!(entry.moment_media().as_ref(), Some(&clip));
        entry.shot = Some(clip.to_string_lossy().into());
        assert!(entry.moment_media().is_none(), "ambiguous media");
        entry.clip = None;
        assert!(entry.moment_media().is_none(), "not a picture");
        entry.shot = Some("relative.png".into());
        assert!(entry.moment_media().is_none());
    }

    #[test]
    fn broken_entries_are_skipped_and_unknown_fields_survive() {
        let (_dir, paths) = paths();
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(
            paths.journal(),
            r#"{"version":2,"entries":{"g":[{"id":"1","at":"2026-07-05T20:00:00Z","text":"ok","mood":"good"},{"id":"2","at":"later"},7]}}"#,
        )
        .unwrap();
        let j = load(&paths, "g");
        assert_eq!(j.entries.len(), 1);
        assert_eq!(j.entries[0].extra["mood"], "good");
        set_text(&paths, "g", "1", "still ok").unwrap();
        let v = json_store::read_value(&paths.journal()).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["entries"]["g"][0]["mood"], "good");
        assert_eq!(v["entries"]["g"][2], 7);
    }
}
