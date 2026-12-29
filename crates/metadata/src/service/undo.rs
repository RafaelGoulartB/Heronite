//! Undo of the last bulk job.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Result;
use heronite_data::cover_family::CoverFamily;
use heronite_data::json_store;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::paths::DataPaths;
use heronite_data::settings::ALL_FIELDS;
use indexmap::IndexMap;
use serde_json::{Map, Value};

use super::MetadataService;
use crate::job::UndoReport;
use crate::review::ReviewEntry;
use crate::sources::extra_fields::{ROM_TITLE, SUPPORTED_LANGUAGES};
use crate::types::ArtKind;
use crate::util::{blank_metadata, folder_name, local_art_url};

const FIELD_SOURCES: &str = "fieldSources";
const DESCRIPTION_HTML: &str = "descriptionIsHtml";
const STEAM_APP_ID: &str = "steamAppId";

pub(super) struct Pictures {
    folder: String,
    existed: bool,
    kept: Vec<String>,
    created: Vec<String>,
    replaced: Vec<(String, Stamp)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    id: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = fs::metadata(path).ok()?;
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let id = 0;
    Some(Stamp { len: m.len(), modified: m.modified().ok(), id })
}

impl Pictures {
    /// Call after the write: notes the files the job added and those it
    /// replaced.
    pub(super) fn after(mut self, paths: &DataPaths) -> Self {
        let dir = paths.metadata_art_dir().join(&self.folder);
        let backup = paths.metadata_undo_dir().join(&self.folder);
        let before: HashSet<&String> = self.kept.iter().collect();
        self.created = files_in(&dir).into_iter().filter(|f| !before.contains(f)).collect();
        self.replaced = self
            .kept
            .iter()
            .filter_map(|name| {
                let (now, was) = (dir.join(name), backup.join(name));
                let left = stamp(&now)?;
                if stamp(&was) == Some(left) {
                    return None;
                }
                (fs::read(&now).ok()? != fs::read(&was).ok()?).then(|| (name.clone(), left))
            })
            .collect();
        self
    }

    pub(super) fn rewrote(&self, url: Option<&str>) -> bool {
        url.is_some_and(|url| self.replaced.iter().any(|(name, _)| local_art_url("metadata-art", &[&self.folder, name]) == url))
    }
}

struct Entry {
    before: Option<CollectionGameMetadata>,
    after: CollectionGameMetadata,
    pictures: Option<Pictures>,
}

pub(super) struct UndoLog {
    job: u64,
    entries: IndexMap<String, Entry>,
    reviews: IndexMap<String, (Option<ReviewEntry>, Option<ReviewEntry>)>,
}

impl UndoLog {
    pub(super) fn new(job: u64) -> Self {
        Self { job, entries: IndexMap::new(), reviews: IndexMap::new() }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.reviews.is_empty()
    }

    pub(super) fn record_review(&mut self, key: String, before: Option<ReviewEntry>, after: Option<ReviewEntry>) {
        self.reviews.entry(key).and_modify(|e| e.1 = after.clone()).or_insert((before, after));
    }

    pub(super) fn pictures_before(&self, paths: &DataPaths, runner: &str, app_name: &str) -> Pictures {
        let folder = folder_name(runner, app_name);
        let dir = paths.metadata_art_dir().join(&folder);
        let kept = files_in(&dir);
        let backup = paths.metadata_undo_dir().join(&folder);
        for name in &kept {
            let to = backup.join(name);
            if to.exists() {
                continue;
            }
            let linked = fs::create_dir_all(&backup)
                .and_then(|_| fs::hard_link(dir.join(name), &to).or_else(|_| fs::copy(dir.join(name), &to).map(|_| ())));
            if let Err(e) = linked {
                log::warn!("Undo cannot keep {}: {e}", dir.join(name).display());
            }
        }
        Pictures { folder, existed: dir.is_dir(), kept, created: Vec::new(), replaced: Vec::new() }
    }

    pub(super) fn record(
        &mut self,
        key: String,
        before: Option<CollectionGameMetadata>,
        after: CollectionGameMetadata,
        pictures: Option<Pictures>,
    ) {
        match self.entries.get_mut(&key) {
            Some(entry) => {
                entry.after = after;
                let Some(again) = pictures else { return };
                if let Some(first) = &mut entry.pictures {
                    let new: Vec<String> =
                        again.created.into_iter().filter(|f| !first.kept.contains(f) && !first.created.contains(f)).collect();
                    first.created.extend(new);
                    for (name, left) in again.replaced {
                        match first.replaced.iter_mut().find(|(n, _)| *n == name) {
                            Some(r) => r.1 = left,
                            None => first.replaced.push((name, left)),
                        }
                    }
                } else {
                    entry.pictures = Some(again);
                }
            }
            None => {
                self.entries.insert(key, Entry { before, after, pictures });
            }
        }
    }
}

fn files_in(dir: &Path) -> Vec<String> {
    let Ok(read) = fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = read
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.ends_with(".part"))
        .collect();
    names.sort();
    names
}

pub(super) fn clear_backups(paths: &DataPaths) {
    let dir = paths.metadata_undo_dir();
    if dir.exists() {
        if let Err(e) = fs::remove_dir_all(&dir) {
            log::warn!("Could not remove {}: {e}", dir.display());
        }
    }
}

fn to_map(md: &CollectionGameMetadata) -> Result<Map<String, Value>> {
    match serde_json::to_value(md)? {
        Value::Object(map) => Ok(map),
        _ => anyhow::bail!("a metadata record is not an object"),
    }
}

fn json_key(field: &str) -> &str {
    match field {
        "hero" => "heroUrl",
        "logo" => "logoUrl",
        f => match CoverFamily::from_field(f) {
            Some(family) => family.json_key(),
            None => f,
        },
    }
}

// Undo the format together with the description, including after a later edit.
#[derive(PartialEq)]
struct PartValue {
    value: Option<Value>,
    source: Option<Value>,
    html: Option<Value>,
}

enum Part {
    Field(&'static str),
    Key(String),
    Source(String),
}

impl Part {
    fn get(&self, map: &Map<String, Value>) -> PartValue {
        let source = |name: &str| map.get(FIELD_SOURCES).and_then(|s| s.get(name)).cloned();
        let (value, source) = match self {
            Self::Field(f) => (map.get(json_key(f)).cloned(), source(f)),
            Self::Key(k) => (map.get(k).cloned(), None),
            Self::Source(name) => (None, source(name)),
        };
        let html = if matches!(self, Self::Field("description")) { map.get(DESCRIPTION_HTML).cloned() } else { None };
        PartValue { value, source, html }
    }

    fn set(&self, map: &mut Map<String, Value>, PartValue { value, source, html }: PartValue) {
        let set = |map: &mut Map<String, Value>, key: &str, v: Option<Value>| match v {
            Some(v) => {
                map.insert(key.to_owned(), v);
            }
            None => {
                map.remove(key);
            }
        };
        let set_source = |map: &mut Map<String, Value>, name: &str, v: Option<Value>| {
            if let Value::Object(sources) = map.entry(FIELD_SOURCES).or_insert_with(|| Value::Object(Map::new())) {
                set(sources, name, v);
            }
        };
        match self {
            Self::Field(f) => {
                set(map, json_key(f), value);
                set_source(map, f, source);
                if *f == "description" {
                    set(map, DESCRIPTION_HTML, html);
                }
            }
            Self::Key(k) => set(map, k, value),
            Self::Source(name) => set_source(map, name, source),
        }
    }
}

fn parts(maps: [&Map<String, Value>; 3]) -> Vec<Part> {
    let fields = ALL_FIELDS.into_iter().chain([ROM_TITLE]);
    let field_keys: HashSet<&str> = fields.clone().map(json_key).chain([DESCRIPTION_HTML]).collect();
    let mut out: Vec<Part> = fields.map(Part::Field).collect();
    let mut keys: Vec<&String> = maps.iter().flat_map(|m| m.keys()).collect();
    keys.sort();
    keys.dedup();
    out.extend(keys.into_iter().filter(|k| k.as_str() != FIELD_SOURCES && !field_keys.contains(k.as_str())).map(|k| Part::Key(k.clone())));
    let mut sources: Vec<&String> =
        maps.iter().filter_map(|m| m.get(FIELD_SOURCES).and_then(Value::as_object)).flat_map(|s| s.keys()).collect();
    sources.sort();
    sources.dedup();
    out.extend(
        sources.into_iter().filter(|s| s.as_str() != ROM_TITLE && !ALL_FIELDS.contains(&s.as_str())).map(|s| Part::Source(s.clone())),
    );
    out
}

/// Apply a fetch to a record edited while the sources were answering.
/// This is the same three-way merge as undo, in the other direction.
pub(super) fn apply_fetched(
    original: &CollectionGameMetadata,
    proposed: &CollectionGameMetadata,
    latest: &CollectionGameMetadata,
) -> Result<CollectionGameMetadata> {
    let (mut merged, _) = revert(proposed, original, latest)?;
    for field in crate::record::locked_fields(latest) {
        if !crate::record::is_locked(original, &field) {
            crate::merge::copy_field(Some(latest), &mut merged, &field);
        }
    }
    Ok(merged)
}

/// `now` with every part the job changed and that still holds the job's
/// value put back as in `before`. Returns it and how many changed parts
/// were left because they changed after the job. The languages are those of
/// the record's Steam game: they go back, or stay, with its id.
fn revert(
    before: &CollectionGameMetadata,
    after: &CollectionGameMetadata,
    now: &CollectionGameMetadata,
) -> Result<(CollectionGameMetadata, usize)> {
    let (a, mut n) = (to_map(after)?, to_map(now)?);
    // The usual case for both fetch and undo: nobody edited the record in between.
    if a == n {
        return Ok((before.clone(), 0));
    }
    let b = to_map(before)?;
    let steam_ids = [&b, &a, &n].map(|m| m.get(STEAM_APP_ID).cloned());
    let (linked_by_job, linked_since) = (steam_ids[0] != steam_ids[1], steam_ids[1] != steam_ids[2]);
    let mut kept = 0;
    for part in parts([&b, &a, &n]) {
        let (was, wrote) = (part.get(&b), part.get(&a));
        let with_id = (linked_by_job || linked_since) && matches!(&part, Part::Key(k) if k == SUPPORTED_LANGUAGES);
        if was == wrote && !with_id {
            continue;
        }
        let untouched = if with_id { !linked_since } else { part.get(&n) == wrote };
        if untouched {
            part.set(&mut n, was);
        } else if was != wrote {
            kept += 1;
        }
    }
    Ok((serde_json::from_value(Value::Object(n))?, kept))
}

impl MetadataService {
    /// Undoes the last finished or stopped job (see the module docs): every
    /// record it changed, as one write. `None` when there is nothing to undo
    /// (no job yet, undone already, or a job runs or waits). Blocking.
    pub fn undo_bulk_metadata(&self) -> Result<Option<UndoReport>> {
        let _gate = self.undo_gate.lock();
        let log = {
            let mut jobs = self.jobs.lock();
            if jobs.running {
                return Ok(None);
            }
            let Some(log) = jobs.undo.take() else { return Ok(None) };
            jobs.progress.can_undo = false;
            log
        };
        match undo(&self.paths, &log) {
            Ok(mut report) => {
                clear_backups(&self.paths);
                let reviews: Vec<_> = log.reviews.iter().map(|(k, (b, a))| (k.clone(), b.clone(), a.clone())).collect();
                match self.restore_queue(&reviews) {
                    Ok(n) => report.reviews = n,
                    Err(e) => log::warn!("Undo could not restore the review queue: {e:#}"),
                }
                Ok(Some(report))
            }
            Err(e) => {
                let mut jobs = self.jobs.lock();
                jobs.progress.can_undo = !jobs.running;
                jobs.undo = Some(log);
                Err(e)
            }
        }
    }
}

fn undo(paths: &DataPaths, log: &UndoLog) -> Result<UndoReport> {
    let mut report = UndoReport { job: log.job, ..Default::default() };
    let records: Vec<(&String, Option<CollectionGameMetadata>)> = json_store::update::<MetadataFile, _>(&paths.metadata(), |file| {
        let mut out = Vec::new();
        for (key, entry) in &log.entries {
            let Some(now) = file.games.get(key) else { continue };
            let untouched = to_map(now)? == to_map(&entry.after)?;
            let restored = match (&entry.before, untouched) {
                (None, true) => None,
                (Some(before), true) => Some(before.clone()),
                (before, false) => {
                    let blank = blank_metadata(&entry.after.app_name, &entry.after.runner);
                    let (restored, kept) = revert(before.as_ref().unwrap_or(&blank), &entry.after, now)?;
                    report.kept += kept;
                    Some(restored)
                }
            };
            match &restored {
                Some(md) => file.games.insert(key.clone(), md.clone()),
                None => file.games.shift_remove(key),
            };
            report.games += 1;
            out.push((key, restored));
        }
        Ok(out)
    })?;
    let by_key: IndexMap<&String, Option<CollectionGameMetadata>> = records.into_iter().collect();
    for (key, entry) in &log.entries {
        let (Some(pictures), Some(record)) = (&entry.pictures, by_key.get(key)) else { continue };
        restore_pictures(paths, pictures, record.as_ref(), &mut report);
    }
    Ok(report)
}

fn restore_pictures(paths: &DataPaths, p: &Pictures, record: Option<&CollectionGameMetadata>, report: &mut UndoReport) {
    let dir = paths.metadata_art_dir().join(&p.folder);
    let backup: PathBuf = paths.metadata_undo_dir().join(&p.folder);
    let used = |name: &str| {
        let url = local_art_url("metadata-art", &[&p.folder, name]);
        record.is_some_and(|r| ArtKind::ALL.iter().any(|k| k.of_record(r) == Some(url.as_str())))
    };
    for name in p.created.iter().filter(|n| !used(n)) {
        match fs::remove_file(dir.join(name)) {
            Ok(()) => report.files_removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("Undo could not remove {}: {e}", dir.join(name).display()),
        }
    }
    for (name, left) in p.replaced.iter().filter(|(n, _)| p.kept.contains(n) && used(n)) {
        let (from, to) = (backup.join(name), dir.join(name));
        if stamp(&to) != Some(*left) {
            continue;
        }
        let Ok(old) = fs::read(&from) else { continue };
        let part = dir.join(format!("{name}.part"));
        match fs::create_dir_all(&dir)
            .and_then(|_| fs::write(&part, &old))
            .and_then(|_| heronite_platform::fs::rename_replacing(&part, &to))
        {
            Ok(()) => report.files_restored += 1,
            Err(e) => log::warn!("Undo could not put back {}: {e}", to.display()),
        }
    }
    if !p.existed && files_in(&dir).is_empty() {
        let _ = fs::remove_dir(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(f: impl FnOnce(&mut CollectionGameMetadata)) -> CollectionGameMetadata {
        let mut m = blank_metadata("a", "sideload");
        f(&mut m);
        m
    }

    #[test]
    fn a_part_goes_back_only_while_it_holds_the_jobs_value() {
        let before = md(|m| {
            m.genres = vec!["Old".into()];
            m.field_sources.insert("genres".into(), "steam".into());
            m.fetched_at = Some("then".into());
        });
        let after = md(|m| {
            m.description = Some("job".into());
            m.field_sources.insert("description".into(), "igdb".into());
            m.genres = vec!["New".into()];
            m.field_sources.insert("genres".into(), "igdb".into());
            m.fetched_at = Some("now".into());
            m.igdb_id = Some(heronite_data::num::JsNum(7.0));
        });
        let mut now = after.clone();
        now.genres = vec!["Mine".into()];
        now.field_sources.insert("genres".into(), "manual".into());
        now.notes = Some("n".into());

        let (out, kept) = revert(&before, &after, &now).unwrap();
        assert!(out.description.is_none() && !out.field_sources.contains_key("description"));
        assert_eq!((out.genres.as_slice(), out.field_sources["genres"].as_str()), (["Mine".to_string()].as_slice(), "manual"));
        assert_eq!(out.notes.as_deref(), Some("n"));
        assert_eq!(out.fetched_at.as_deref(), Some("then"));
        assert!(out.igdb_id.is_none());
        assert_eq!(kept, 1);
    }

    #[test]
    fn undo_keeps_the_format_with_its_description() {
        let formatted = md(|m| {
            m.description = Some("<div>Story</div>".into());
            m.description_is_html = true;
            m.field_sources.insert("description".into(), "exampledb".into());
        });
        let plain = md(|m| m.description = Some("Plain".into()));
        let edited = md(|m| {
            m.description = Some("Mine".into());
            m.field_sources.insert("description".into(), "manual".into());
        });
        let (restored, kept) = revert(&formatted, &plain, &plain).unwrap();
        assert_eq!(kept, 0);
        assert!(restored.description_is_html);
        assert_eq!(restored.description, formatted.description);
        let (out, kept) = revert(&formatted, &plain, &edited).unwrap();
        assert_eq!(kept, 1);
        assert_eq!(out.description, edited.description);
        assert!(!out.description_is_html);
    }

    #[test]
    fn languages_stay_with_the_steam_game_they_are_of() {
        use heronite_data::models::{SupportedLanguage, SupportedLanguages};

        let record = |id: Option<&str>, language: Option<&str>| {
            md(|m| {
                m.steam_app_id = id.map(Into::into);
                m.supported_languages = language
                    .map(|l| SupportedLanguages { known: vec![SupportedLanguage { id: l.into(), full_audio: false }], incomplete: false });
            })
        };
        let none = record(None, None);
        let (en_620, ja_620) = (record(Some("620"), Some("english")), record(Some("620"), Some("japanese")));
        let (en_400, ja_400, blank_400) =
            (record(Some("400"), Some("english")), record(Some("400"), Some("japanese")), record(Some("400"), None));
        let blank_7 = record(Some("7"), None);
        for (case, before, after, now, expected) in [
            ("linked since to a game with the same languages", &none, &en_620, &en_400, &en_400),
            ("linked since to a game of unknown languages", &en_620, &blank_400, &blank_7, &blank_7),
            ("linked since, after a refresh", &record(Some("620"), None), &en_620, &en_400, &en_400),
            ("languages read again since the job linked the game", &en_620, &en_400, &ja_400, &en_620),
            ("languages read again since a refresh", &record(Some("620"), None), &en_620, &ja_620, &ja_620),
            ("nothing since a refresh", &en_620, &ja_620, &ja_620, &en_620),
        ] {
            assert_eq!(to_map(&revert(before, after, now).unwrap().0).unwrap(), to_map(expected).unwrap(), "{case}");
        }
    }

    #[test]
    fn same_value_typed_by_hand_is_a_later_edit() {
        let before = md(|_| {});
        let after = md(|m| {
            m.series = Some("S".into());
            m.field_sources.insert("series".into(), "igdb".into());
        });
        let mut now = after.clone();
        now.field_sources.insert("series".into(), "manual".into());
        let (out, kept) = revert(&before, &after, &now).unwrap();
        assert_eq!((out.series.as_deref(), out.field_sources["series"].as_str()), (Some("S"), "manual"));
        assert_eq!(kept, 1);
    }
}
