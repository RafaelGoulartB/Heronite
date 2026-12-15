//! Playnite's own metadata, put into the records of the games that come
//! over from it (`seedPlayniteMetadata`).
//!
//! Playnite's data is the user's: they curated it there, so it goes into a
//! record like a fresh import would put it, without ever undoing what the
//! user did here. Field by field, when Playnite has a value:
//!
//! - a field the user set or emptied here (source `manual`) or locked stays;
//! - an empty field takes Playnite's;
//! - a field Playnite filled before takes its value again (the user may
//!   have changed it in Playnite since), but a picture, which was copied
//!   already;
//! - a field another source filled stays, but on the record's first seed by
//!   these rules ([`PLAYNITE_SEED`]): a game brought over before Playnite's
//!   data was read whole (descriptions cut, pictures over 2 MB, ages left
//!   out) or by a build that skipped it got those fields from the web;
//!   Playnite's take their place, as on a fresh import.
//!
//! The age ratings add up instead: Playnite's fill the boards the record
//! lacks. So do the links on the record's first seed: Playnite's first,
//! then the ones the record had (the user's or the web's), unless the user
//! edited or locked them here; later, Playnite's fill a record without any.
//! The name the user sorts the game by in Playnite fills an empty one on
//! the record's first seed only (it is the user's alone, so one cleared
//! here stays cleared). A second seed with the same data changes nothing
//! and writes nothing.
//!
//! A game Playnite knows nothing of (no field at all) gets no record: the
//! idle fill looks it up like any game without one. One Playnite knows in
//! part is seeded, and the idle fill completes the rest once
//! ([`needs_playnite_fill`]), never over a field that has a value.
//!
//! The title follows a rename in Playnite while it is still the name
//! Playnite gave ([`PLAYNITE_NAME`]): one the user changed here stays. The
//! cover and the background follow a new file in Playnite ([`picture_sig`]);
//! the same file is never copied (or, when it is no picture this app can
//! keep, tried) again.

use std::path::Path;
use std::time::UNIX_EPOCH;

use anyhow::Result;
use heronite_data::age_rating;
use heronite_data::field_names::NameRules;
use heronite_data::launchers::brought_over;
use heronite_data::models::{CollectionGameMetadata, LocalMetaFile, MetadataFile};
use heronite_data::settings::ALL_FIELDS;
use indexmap::IndexMap;
use serde_json::Value;

use super::MetadataService;
use crate::edit::WEBSITES;
use crate::merge::{has_field_value, merge_metadata, MergeArgs, MergeCandidate, AGE_RATINGS};
use crate::providers::{metadata_from_playnite_game, usable_playnite_file, PlayniteGame, PLAYNITE_IMAGE_MAX_BYTES, PLAYNITE_LIST_MAX};
use crate::store::{as_runner, get_game_metadata};
use crate::types::{MatchedBy, MetadataCandidate};
use crate::util::unique_names;

/// Key in a record's `extra`: the version of the rules below its last
/// Playnite seed followed. A record without it (or with an older one) gets
/// the first seed's pass once more.
pub(crate) const PLAYNITE_SEED: &str = "playniteSeed";
/// The version of the seed rules; raise it when a change must reach the
/// records seeded before.
pub(crate) const PLAYNITE_SEED_VERSION: u64 = 1;

/// Key in a record's `extra`: the game's name in Playnite at its last seed.
/// A title that is still that name follows Playnite's renames.
pub(crate) const PLAYNITE_NAME: &str = "playniteName";
/// Keys in a record's `extra`: the file behind Playnite's cover and
/// background at the last seed ([`picture_sig`]).
pub(crate) const COVER_SIG: &str = "playniteCoverSig";
pub(crate) const HERO_SIG: &str = "playniteHeroSig";
/// Key in a record's `extra`: the idle fill had its one pass at the details
/// Playnite left empty ([`needs_playnite_fill`]).
pub const PLAYNITE_FILLED: &str = "playniteFilled";
/// The details a record Playnite seeded gets one idle fill for when it
/// lacks any of them.
pub const PLAYNITE_CORE_FIELDS: [&str; 5] = ["description", "releaseDate", "developers", "genres", "cover"];

const PLAYNITE: &str = "playnite";

/// The pictures: copied into the record's folder when seeded, so not again.
const PICTURES: [&str; 5] = ["cover", "hero", "coverSquare", "coverWide", "logo"];

/// Whether `existing` was seeded by these rules already.
fn seeded(existing: &CollectionGameMetadata) -> bool {
    existing.extra.get(PLAYNITE_SEED).and_then(Value::as_u64).is_some_and(|v| v >= PLAYNITE_SEED_VERSION)
}

/// Whether `md`, a record Playnite seeded, still waits for the idle fill's
/// one pass at the details Playnite left empty ([`PLAYNITE_CORE_FIELDS`]):
/// one the user emptied or locked here is not missing. The pass fills only
/// empty fields, and marks the record ([`PLAYNITE_FILLED`]) whatever it
/// found.
pub fn needs_playnite_fill(md: &CollectionGameMetadata) -> bool {
    md.extra.contains_key(PLAYNITE_SEED)
        && md.extra.get(PLAYNITE_FILLED) != Some(&Value::Bool(true))
        && PLAYNITE_CORE_FIELDS.iter().any(|f| {
            !has_field_value(Some(md), f) && md.field_sources.get(*f).is_none_or(|s| s != "manual") && !crate::record::is_locked(md, f)
        })
}

/// The pictures a record follows Playnite's files for: field, its key in
/// `extra`, and the game's picture.
fn pictures(game: &PlayniteGame) -> [(&'static str, &'static str, Option<&str>); 2] {
    [("cover", COVER_SIG, game.cover_image.as_deref()), ("hero", HERO_SIG, game.background_image.as_deref())]
}

/// What tells the file of Playnite's picture `value` from another (its
/// path, size and modification time), when it is a file of this computer.
fn picture_sig(library: &Path, value: Option<&str>) -> Option<String> {
    let path = usable_playnite_file(library, value, PLAYNITE_IMAGE_MAX_BYTES)?;
    let meta = std::fs::metadata(&path).ok()?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    Some(format!("{}|{}|{mtime}", path.to_string_lossy().replace('\\', "/"), meta.len()))
}

/// How Playnite's pictures of a game stand against the record's last seed.
#[derive(Debug, Default)]
struct PictureFiles {
    /// The same file as at the last seed: copied then, or no picture this
    /// app can keep. Not taken again.
    same: Vec<&'static str>,
    /// Another file than at the last seed: the user changed the picture in
    /// Playnite. Taken, unless the user set or locked the field here.
    changed: Vec<&'static str>,
}

/// The fields Playnite's data `from_playnite` is put into, by the rules of
/// the module docs (the age ratings apart: [`add_age_ratings`]). Only
/// fields whose order has Playnite (`priority`) are.
fn seed_fields(
    existing: Option<&CollectionGameMetadata>,
    from_playnite: &CollectionGameMetadata,
    priority: &IndexMap<String, Vec<String>>,
    files: &PictureFiles,
) -> Vec<String> {
    let first_seed = existing.is_none_or(|e| !seeded(e));
    ALL_FIELDS
        .into_iter()
        .filter(|field| has_field_value(Some(from_playnite), field))
        .filter(|field| priority.get(*field).is_some_and(|order| order.iter().any(|s| s == PLAYNITE)))
        .filter(|field| {
            let Some(e) = existing else { return true };
            let source = e.field_sources.get(*field).map(String::as_str);
            if source == Some("manual") || crate::record::is_locked(e, field) || files.same.contains(field) {
                return false;
            }
            if !has_field_value(Some(e), field) || files.changed.contains(field) {
                return true;
            }
            match source {
                Some(PLAYNITE) => first_seed || !PICTURES.contains(field),
                _ => first_seed && *field != AGE_RATINGS,
            }
        })
        .map(str::to_owned)
        .collect()
}

/// The title of `merged` follows the game's rename in Playnite (to `name`)
/// while it is empty or the name Playnite gave at the last seed, unless the
/// user set or locked it, or the game was brought over (`own`: it is the
/// user's, `heronite_data::launchers::brought_over`); the name is recorded
/// for the next seed.
fn follow_name(merged: &mut CollectionGameMetadata, existing: Option<&CollectionGameMetadata>, name: &str, own: bool) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    if let Some(e) = existing.filter(|_| !own) {
        let users = e.field_sources.get("title").is_some_and(|s| s == "manual") || crate::record::is_locked(e, "title");
        let last = e.extra.get(PLAYNITE_NAME).and_then(Value::as_str).map(str::trim);
        let title = merged.title.as_deref().map(str::trim).unwrap_or_default();
        if !users && (title.is_empty() || last == Some(title)) {
            merged.title = Some(name.to_owned());
        }
    }
    merged.extra.insert(PLAYNITE_NAME.into(), Value::from(name));
}

/// Playnite's age ratings for the boards `merged` lacks, when another
/// source rated the game (its source stays).
fn add_age_ratings(merged: &mut CollectionGameMetadata, from_playnite: &CollectionGameMetadata) {
    let source = merged.field_sources.get(AGE_RATINGS).map(String::as_str);
    let others = source.is_some_and(|s| s != PLAYNITE && s != "manual") && !merged.age_ratings.is_empty();
    if others && !crate::record::is_locked(merged, AGE_RATINGS) && !from_playnite.age_ratings.is_empty() {
        merged.age_ratings = age_rating::merge([merged.age_ratings.as_slice(), from_playnite.age_ratings.as_slice()]);
    }
}

/// Playnite's links into `merged` (links are no merged field): on the
/// record's first seed ahead of the ones it had, up to
/// [`PLAYNITE_LIST_MAX`], unless the user edited (source `manual`) or locked
/// them; else when it has none.
fn add_websites(merged: &mut CollectionGameMetadata, existing: Option<&CollectionGameMetadata>, from_playnite: &CollectionGameMetadata) {
    if from_playnite.websites.is_empty() {
        return;
    }
    let first_seed = existing.is_none_or(|e| !seeded(e));
    let users =
        existing.is_some_and(|e| e.field_sources.get(WEBSITES).is_some_and(|s| s == "manual") || crate::record::is_locked(e, WEBSITES));
    if first_seed && !users {
        let had = existing.map(|e| e.websites.as_slice()).unwrap_or_default();
        let links = from_playnite.websites.iter().chain(had).map(|l| Some(l.as_str()));
        merged.websites = unique_names(links, PLAYNITE_LIST_MAX);
        merged.field_sources.insert(WEBSITES.into(), PLAYNITE.into());
    } else if merged.websites.is_empty() && !users {
        merged.websites = from_playnite.websites.clone();
        merged.field_sources.insert(WEBSITES.into(), PLAYNITE.into());
    }
}

/// `record` as JSON, without when it was fetched: what a seed compares.
fn content(record: &CollectionGameMetadata) -> Value {
    let mut value = serde_json::to_value(record).unwrap_or(Value::Null);
    if let Some(map) = value.as_object_mut() {
        map.remove("fetchedAt");
    }
    value
}

impl MetadataService {
    /// `seedPlayniteMetadata`: Playnite's own metadata into the record of
    /// one game (see the module docs); the record as stored after.
    pub fn seed_playnite_metadata(
        &self,
        app_name: &str,
        runner: &str,
        game: &PlayniteGame,
        library_path: &Path,
    ) -> Result<CollectionGameMetadata> {
        self.seed_playnite_games(&[(app_name, runner, game, library_path)])?;
        let runner = as_runner(runner);
        Ok(get_game_metadata(&self.paths, runner, app_name)?.unwrap_or_else(|| crate::util::blank_metadata(app_name, runner)))
    }

    /// [`Self::seed_playnite_metadata`] for many games `(app name, runner,
    /// game, library folder)`: one read and one write of the records, however
    /// many games an import brings, and no write when nothing changed.
    pub fn seed_playnite_games(&self, games: &[(&str, &str, &PlayniteGame, &Path)]) -> Result<()> {
        let all = crate::store::get_all_game_metadata(&self.paths)?;
        let settings = self.metadata_settings();
        let priority = self.sources().field_orders(&settings);
        let names = NameRules::load(&self.paths);
        // The games brought over keep their title ([`follow_name`]).
        let overlay: LocalMetaFile = heronite_data::json_store::read(&self.paths.local_meta()).unwrap_or_default();
        // (key, the record as read, the record to store)
        let mut seeded: Vec<(String, Option<Value>, CollectionGameMetadata)> = Vec::new();
        // The games Playnite has details of: a review of theirs is stale.
        let mut detailed: Vec<String> = Vec::new();
        for (app_name, runner, game, library_path) in games {
            let runner = as_runner(runner);
            let key = heronite_data::library::metadata_key(runner, app_name);
            let existing = all.get(&key);
            let from_playnite = MetadataCandidate::new(
                PLAYNITE,
                metadata_from_playnite_game(app_name, runner, game, library_path),
                Some(MatchedBy::SourceId),
            );
            let usable = Self::usable(&settings, std::slice::from_ref(&from_playnite));
            let Some((_, from_playnite)) = usable.first() else { continue };
            let sigs = pictures(game).map(|(field, key, value)| (field, key, picture_sig(library_path, value)));
            let mut files = PictureFiles::default();
            for (field, key, sig) in &sigs {
                let recorded = existing.and_then(|e| e.extra.get(*key)).and_then(Value::as_str);
                match (recorded, sig) {
                    (Some(r), Some(s)) if r == s => files.same.push(field),
                    (Some(_), Some(_)) => files.changed.push(field),
                    _ => {}
                }
            }
            let fields = seed_fields(existing, from_playnite, &priority, &files);
            let sort_name = game.sort_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
            // Nothing to seed a new record with: none is made, so the idle
            // fill looks the game up like any game without one.
            if existing.is_none() && fields.is_empty() && from_playnite.websites.is_empty() && sort_name.is_none() {
                continue;
            }
            if ALL_FIELDS.iter().any(|f| has_field_value(Some(from_playnite), f)) {
                detailed.push(key.clone());
            }
            let mut merged = merge_metadata(MergeArgs {
                app_name,
                runner,
                current: existing,
                candidates: &[MergeCandidate { source: PLAYNITE, metadata: from_playnite }],
                priority: &priority,
                overwrite_existing: true,
                preserve_manual: true,
                field_picks: None,
                fields: Some(&fields),
            });
            if priority.get(AGE_RATINGS).is_some_and(|order| order.iter().any(|s| s == PLAYNITE)) {
                add_age_ratings(&mut merged, from_playnite);
            }
            names.apply_metadata(&mut merged);
            for field in existing.map(crate::record::locked_fields).unwrap_or_default() {
                crate::merge::copy_field(existing, &mut merged, &field);
            }
            add_websites(&mut merged, existing, from_playnite);
            let own = overlay.games.get(*app_name).is_some_and(|m| m.runner == runner && brought_over(m));
            follow_name(&mut merged, existing, &game.name, own);
            for (_, key, sig) in sigs {
                if let Some(sig) = sig {
                    merged.extra.insert(key.into(), Value::String(sig));
                }
            }
            if let Some(sort_name) = sort_name.filter(|_| existing.is_none_or(|e| !self::seeded(e))) {
                if merged.sort_name.as_deref().is_none_or(|s| s.trim().is_empty()) {
                    merged.sort_name = Some(sort_name.to_owned());
                }
            }
            merged.extra.insert(PLAYNITE_SEED.into(), Value::from(PLAYNITE_SEED_VERSION));
            if let Some(e) = existing {
                // Nothing new: the record stays as it is, fetch time included.
                merged.fetched_at = e.fetched_at.clone();
                if content(&merged) == content(e) {
                    continue;
                }
            }
            let stored = self.persist_images(merged, false);
            seeded.push((key, existing.map(content), stored));
        }
        self.unqueue_reviews(&detailed);
        if seeded.is_empty() {
            return Ok(());
        }
        let now = crate::util::now_iso();
        heronite_data::json_store::update::<MetadataFile, _>(&self.paths.metadata(), |file| {
            for (key, read, mut md) in seeded {
                // A record changed since it was read (a fetch stored while the
                // pictures were copied) wins: the next import seeds it.
                if file.games.get(&key).map(content) != read {
                    continue;
                }
                md.fetched_at = Some(now.clone());
                file.games.insert(key, md);
            }
            Ok(())
        })
    }

    /// Takes the games of `keys` out of the review queue: what Playnite
    /// knows of them is the user's, and resolving a review queued before
    /// (by 2.2, which looked them up on the web) would put the web's over it.
    fn unqueue_reviews(&self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        let queued = crate::review::load(&self.paths).games;
        for key in keys.iter().filter(|k| queued.contains_key(*k)) {
            if let Err(e) = self.unqueue(key) {
                log::warn!("Taking {key} out of the review queue: {e:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::age_rating::{AgeRating, RatingSystem};
    use heronite_data::num::JsNum;
    use heronite_data::paths::DataPaths;

    fn service() -> (tempfile::TempDir, MetadataService) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.local_library()).unwrap();
        (dir, MetadataService::new(paths))
    }

    fn playnite_game(library: &Path) -> PlayniteGame {
        std::fs::create_dir_all(library.join("files/g1")).unwrap();
        std::fs::write(library.join("files/g1/cover.jpg"), b"\xff\xd8\xff cover").unwrap();
        std::fs::write(library.join("files/g1/bg.png"), vec![0x89u8; 3 * 1024 * 1024]).unwrap();
        PlayniteGame {
            id: "g1".into(),
            name: "Game".into(),
            description: Some("<p>From Playnite.</p><p>Second paragraph.</p>".into()),
            release_date: Some("2001-02-03".into()),
            developers: vec!["Dev".into()],
            genres: vec!["Action".into()],
            tags: vec!["Tag".into()],
            critic_score: Some(80),
            links: vec!["https://example.com/game".into()],
            cover_image: Some("g1\\cover.jpg".into()),
            background_image: Some("g1\\bg.png".into()),
            age_ratings: vec!["PEGI 16".into()],
            ..Default::default()
        }
    }

    fn stored(svc: &MetadataService) -> CollectionGameMetadata {
        svc.get_game_metadata("sideload", "a").unwrap().unwrap()
    }

    fn write(svc: &MetadataService, md: CollectionGameMetadata) {
        crate::store::upsert_game_metadata(&svc.paths, md).unwrap();
    }

    fn rating(system: RatingSystem, raw: &str) -> AgeRating {
        AgeRating::new(system, raw, Vec::new()).unwrap()
    }

    #[test]
    fn a_new_game_takes_all_of_playnites_data() {
        let (dir, svc) = service();
        let game = playnite_game(&dir.path().join("pn"));
        svc.seed_playnite_games(&[("a", "sideload", &game, &dir.path().join("pn"))]).unwrap();
        let md = stored(&svc);
        assert_eq!(md.description.as_deref(), Some("From Playnite.\n\nSecond paragraph."));
        assert_eq!(md.field_sources["description"], PLAYNITE);
        assert_eq!(md.critic_score, Some(JsNum(80.0)));
        assert_eq!(md.age_ratings, [rating(RatingSystem::Pegi, "16")]);
        assert_eq!(md.field_sources[AGE_RATINGS], PLAYNITE);
        assert!(md.cover_url.as_deref().is_some_and(|u| u.starts_with("localart://metadata-art/")), "{:?}", md.cover_url);
        assert!(md.hero_url.as_deref().is_some_and(|u| u.starts_with("localart://metadata-art/")), "a 3 MB background is taken");
        assert_eq!(md.websites, ["https://example.com/game"]);
        assert_eq!(md.extra[PLAYNITE_SEED], PLAYNITE_SEED_VERSION);
    }

    #[test]
    fn a_game_filled_from_the_web_gets_playnites_data_but_keeps_the_users() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = playnite_game(&library);
        // Brought over by a build that skipped Playnite's data: the
        // automatic fill found it on the web, and the user wrote the series
        // and emptied the genres by hand, and locked the release date.
        let mut web = crate::util::blank_metadata("a", "sideload");
        web.description = Some("From IGDB.".into());
        web.release_date = Some("1999-01-01".into());
        web.series = Some("My series".into());
        web.cover_url = Some("https://images.igdb.example/cover.jpg".into());
        web.age_ratings = vec![rating(RatingSystem::Esrb, "M"), rating(RatingSystem::Pegi, "18")];
        web.fetched_at = Some("2024-01-01T00:00:00.000Z".into());
        for (field, source) in [
            ("description", "igdb"),
            ("releaseDate", "igdb"),
            ("series", "manual"),
            ("genres", "manual"),
            ("cover", "igdb"),
            (AGE_RATINGS, "igdb"),
        ] {
            web.field_sources.insert(field.into(), source.into());
        }
        crate::record::set_locked(&mut web, "releaseDate", true);
        write(&svc, web);

        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let md = stored(&svc);
        assert_eq!(md.description.as_deref(), Some("From Playnite.\n\nSecond paragraph."));
        assert_eq!(md.field_sources["description"], PLAYNITE);
        assert!(md.cover_url.as_deref().is_some_and(|u| u.starts_with("localart://")), "Playnite's own cover");
        assert!(md.hero_url.is_some());
        assert_eq!(md.release_date.as_deref(), Some("1999-01-01"), "locked");
        assert_eq!(md.series.as_deref(), Some("My series"), "the user's");
        assert!(md.genres.is_empty(), "emptied by the user");
        // The web's ratings stay; Playnite's add no board here (PEGI is rated).
        assert_eq!(md.age_ratings, [rating(RatingSystem::Esrb, "M"), rating(RatingSystem::Pegi, "18")]);
        assert_eq!(md.field_sources[AGE_RATINGS], "igdb");
        assert_eq!(md.developers, ["Dev"], "empty: filled");

        // Fetched again from the web afterwards: the web's value stays now.
        let mut later = md.clone();
        later.description = Some("From Steam.".into());
        later.field_sources.insert("description".into(), "steam".into());
        write(&svc, later);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).description.as_deref(), Some("From Steam."));
    }

    #[test]
    fn playnites_ratings_fill_the_boards_another_source_lacks() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = PlayniteGame { age_ratings: vec!["PEGI 16".into(), "USK ab 16".into()], ..playnite_game(&library) };
        let mut web = crate::util::blank_metadata("a", "sideload");
        web.age_ratings = vec![rating(RatingSystem::Esrb, "M")];
        web.field_sources.insert(AGE_RATINGS.into(), "steam".into());
        write(&svc, web);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let md = stored(&svc);
        let systems: Vec<&str> = md.age_ratings.iter().map(|r| r.system.as_str()).collect();
        assert_eq!(systems, ["esrb", "pegi", "usk"]);
        assert_eq!(md.field_sources[AGE_RATINGS], "steam");
    }

    #[test]
    fn a_seeded_game_follows_playnite_and_a_second_seed_writes_nothing() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = playnite_game(&library);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let first = stored(&svc);

        // The same data: nothing is written.
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(svc.paths.metadata()).unwrap().set_modified(old).unwrap();
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(heronite_data::json_store::mtime(&svc.paths.metadata()), Some(old));
        assert_eq!(content(&stored(&svc)), content(&first));

        // Changed in Playnite: its fields follow, the user's edit here stays.
        let mut edited = first.clone();
        edited.developers = vec!["My studio".into()];
        edited.field_sources.insert("developers".into(), "manual".into());
        write(&svc, edited);
        let changed = PlayniteGame {
            description: Some("Rewritten.".into()),
            developers: vec!["Other".into()],
            genres: (0..30).map(|i| format!("Genre {i}")).collect(),
            ..game
        };
        svc.seed_playnite_games(&[("a", "sideload", &changed, &library)]).unwrap();
        let md = stored(&svc);
        assert_eq!(md.description.as_deref(), Some("Rewritten."));
        assert_eq!(md.genres.len(), 30, "more than twelve");
        assert_eq!(md.developers, ["My studio"]);
        assert_eq!(md.cover_url, first.cover_url);
    }

    #[test]
    fn a_record_seeded_by_an_older_build_gets_the_pictures_it_missed() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = playnite_game(&library);
        // Seeded by 2.2 (no marker): the background was over 2 MB, so the web filled it.
        let mut old = crate::util::blank_metadata("a", "sideload");
        old.description = Some("From Playnite.".into());
        old.hero_url = Some("https://cdn.steam.example/hero.jpg".into());
        old.field_sources.insert("description".into(), PLAYNITE.into());
        old.field_sources.insert("hero".into(), "steam".into());
        write(&svc, old);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let md = stored(&svc);
        assert_eq!(md.field_sources["hero"], PLAYNITE);
        assert!(md.hero_url.as_deref().is_some_and(|u| u.starts_with("localart://")));
        assert_eq!(md.description.as_deref(), Some("From Playnite.\n\nSecond paragraph."), "read whole now");
        assert_eq!(md.age_ratings, [rating(RatingSystem::Pegi, "16")]);
    }

    /// A record filled from the web before its first seed gets Playnite's
    /// links ahead of its own, each once; the user's links stay as they are.
    #[test]
    fn playnites_links_come_first_on_the_first_seed() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game =
            PlayniteGame { links: vec!["https://example.com/game".into(), "https://wiki.example/game".into()], ..playnite_game(&library) };
        let mut web = crate::util::blank_metadata("a", "sideload");
        web.websites = vec!["https://store.steampowered.com/app/1".into(), "https://EXAMPLE.com/game".into()];
        write(&svc, web);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let md = stored(&svc);
        assert_eq!(md.websites, ["https://example.com/game", "https://wiki.example/game", "https://store.steampowered.com/app/1"]);
        assert_eq!(md.field_sources[WEBSITES], PLAYNITE);

        // Seeded: the user's edit stays, and a second seed writes nothing.
        let mut edited = md.clone();
        edited.websites = vec!["https://mine.example".into()];
        write(&svc, edited);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).websites, ["https://mine.example"]);

        // Up to fifty, Playnite's first.
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let many = PlayniteGame { links: (0..40).map(|i| format!("https://pn.example/{i}")).collect(), ..playnite_game(&library) };
        let mut web = crate::util::blank_metadata("a", "sideload");
        web.websites = (0..20).map(|i| format!("https://web.example/{i}")).collect();
        write(&svc, web);
        svc.seed_playnite_games(&[("a", "sideload", &many, &library)]).unwrap();
        let sites = stored(&svc).websites;
        assert_eq!(sites.len(), PLAYNITE_LIST_MAX);
        assert_eq!((sites[0].as_str(), sites[40].as_str()), ("https://pn.example/0", "https://web.example/0"));

        // Edited or locked by the user before the first seed: theirs alone.
        for lock in [false, true] {
            let (dir, svc) = service();
            let library = dir.path().join("pn");
            let game = playnite_game(&library);
            let mut mine = crate::util::blank_metadata("a", "sideload");
            mine.websites = vec!["https://mine.example".into()];
            match lock {
                true => crate::record::set_locked(&mut mine, WEBSITES, true),
                false => {
                    mine.field_sources.insert(WEBSITES.into(), "manual".into());
                }
            }
            write(&svc, mine);
            svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
            assert_eq!(stored(&svc).websites, ["https://mine.example"], "locked: {lock}");
        }
    }

    /// Playnite's sorting name fills an empty one on the first seed only: one
    /// the user set or cleared here stays.
    #[test]
    fn the_sorting_name_fills_an_empty_one_once() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = PlayniteGame { sort_name: Some("Game 1".into()), ..playnite_game(&library) };
        let mut mine = crate::util::blank_metadata("a", "sideload");
        mine.sort_name = Some("Mine".into());
        write(&svc, mine);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).sort_name.as_deref(), Some("Mine"));

        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = PlayniteGame { sort_name: Some("Game 1".into()), ..playnite_game(&library) };
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).sort_name.as_deref(), Some("Game 1"));
        let mut cleared = stored(&svc);
        cleared.sort_name = None;
        write(&svc, cleared);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).sort_name, None);
    }

    /// The mtime of `path` set back a day, so a rewrite of the same size
    /// still has another signature.
    fn age(path: &Path) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(old).unwrap();
    }

    #[test]
    fn a_game_playnite_knows_nothing_of_gets_no_record() {
        let (dir, svc) = service();
        let blank = PlayniteGame { id: "g1".into(), name: "Blank".into(), ..Default::default() };
        svc.seed_playnite_games(&[("a", "sideload", &blank, &dir.path().join("pn"))]).unwrap();
        assert!(svc.get_game_metadata("sideload", "a").unwrap().is_none(), "no shell record: the idle fill looks it up");
        assert!(!svc.paths.metadata().exists(), "nothing written");
        // Its pictures Playnite cannot keep count for nothing either.
        let library = dir.path().join("pn");
        std::fs::create_dir_all(library.join("files/g1")).unwrap();
        std::fs::write(library.join("files/g1/empty.jpg"), b"").unwrap();
        let broken = PlayniteGame { cover_image: Some("g1\\empty.jpg".into()), ..blank.clone() };
        svc.seed_playnite_games(&[("a", "sideload", &broken, &library)]).unwrap();
        assert!(svc.get_game_metadata("sideload", "a").unwrap().is_none());
        // A record the game had already gets the seed's marks.
        write(&svc, crate::util::blank_metadata("a", "sideload"));
        svc.seed_playnite_games(&[("a", "sideload", &blank, &library)]).unwrap();
        assert_eq!(stored(&svc).extra[PLAYNITE_SEED], PLAYNITE_SEED_VERSION);
    }

    #[test]
    fn a_game_playnite_knows_in_part_waits_for_one_fill() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let full = playnite_game(&library);
        let partial = PlayniteGame { release_date: None, genres: Vec::new(), developers: Vec::new(), ..full.clone() };
        svc.seed_playnite_games(&[("a", "sideload", &partial, &library)]).unwrap();
        let md = stored(&svc);
        assert_eq!(md.description.as_deref(), Some("From Playnite.\n\nSecond paragraph."));
        assert!(md.cover_url.is_some() && md.genres.is_empty());
        assert!(needs_playnite_fill(&md));
        // Once filled, never again.
        let mut filled = md.clone();
        filled.extra.insert(PLAYNITE_FILLED.into(), true.into());
        assert!(!needs_playnite_fill(&filled));
        // A later seed keeps the mark.
        write(&svc, filled);
        svc.seed_playnite_games(&[("a", "sideload", &partial, &library)]).unwrap();
        assert_eq!(stored(&svc).extra[PLAYNITE_FILLED], true);

        // A game Playnite knows whole needs no fill.
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        svc.seed_playnite_games(&[("a", "sideload", &playnite_game(&library), &library)]).unwrap();
        assert!(!needs_playnite_fill(&stored(&svc)));
    }

    #[test]
    fn playnites_mode_features_fill_the_game_modes() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let features = ["Single Player", "Co-Operative", "Full Controller Support"].map(String::from).to_vec();
        let game = PlayniteGame { features: features.clone(), ..playnite_game(&library) };
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let md = stored(&svc);
        assert_eq!(md.game_modes, ["Single Player", "Co-Operative"]);
        assert_eq!(md.features, features);
        assert_eq!(md.field_sources["gameModes"], PLAYNITE);
    }

    #[test]
    fn the_title_follows_playnites_renames_but_not_the_users() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = playnite_game(&library);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!((stored(&svc).title.as_deref(), &stored(&svc).extra[PLAYNITE_NAME]), (Some("Game"), &Value::from("Game")));

        let renamed = PlayniteGame { name: "Game: Remastered".into(), ..game.clone() };
        svc.seed_playnite_games(&[("a", "sideload", &renamed, &library)]).unwrap();
        assert_eq!(stored(&svc).title.as_deref(), Some("Game: Remastered"));

        // Renamed here: the user's stays, whatever Playnite calls it next.
        let mut mine = stored(&svc);
        mine.title = Some("My Game".into());
        write(&svc, mine);
        let again = PlayniteGame { name: "Game (2025)".into(), ..game.clone() };
        svc.seed_playnite_games(&[("a", "sideload", &again, &library)]).unwrap();
        assert_eq!(stored(&svc).title.as_deref(), Some("My Game"));
        assert_eq!(stored(&svc).extra[PLAYNITE_NAME], "Game (2025)");

        // A game brought over is the user's: its title stays.
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        std::fs::write(
            svc.paths.local_meta(),
            r#"{"games":{"a":{"appName":"a","runner":"sideload","source":"playnite","launchKind":"executable","title":"Game"}}}"#,
        )
        .unwrap();
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        svc.seed_playnite_games(&[("a", "sideload", &renamed, &library)]).unwrap();
        assert_eq!(stored(&svc).title.as_deref(), Some("Game"));
    }

    #[test]
    fn a_new_picture_in_playnite_is_taken_and_the_same_one_never_again() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = playnite_game(&library);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let first = stored(&svc);
        let sig = first.extra[COVER_SIG].as_str().unwrap();
        assert!(sig.contains("files/g1/cover.jpg|9|"), "path, size and time: {sig}");
        let kept = svc.paths.metadata_art_dir().join("sideload_a/cover.jpg");
        assert_eq!(std::fs::read(&kept).unwrap(), b"\xff\xd8\xff cover");

        // The same file: nothing copied, nothing written.
        std::fs::remove_file(&kept).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(svc.paths.metadata()).unwrap().set_modified(old).unwrap();
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert!(!kept.exists(), "not copied again");
        assert_eq!(heronite_data::json_store::mtime(&svc.paths.metadata()), Some(old));

        // The user picked another cover in Playnite: it is taken.
        let cover = library.join("files/g1/cover.jpg");
        std::fs::remove_file(&cover).unwrap();
        std::fs::write(&cover, b"\xff\xd8\xff a new cover").unwrap();
        age(&cover);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(std::fs::read(&kept).unwrap(), b"\xff\xd8\xff a new cover");
        assert_ne!(stored(&svc).extra[COVER_SIG], first.extra[COVER_SIG]);
        assert_eq!(stored(&svc).cover_url, first.cover_url);

        // Set by the user here: a new one in Playnite does not replace it.
        let mut mine = stored(&svc);
        mine.cover_url = Some("https://mine.example/cover.jpg".into());
        mine.field_sources.insert("cover".into(), "manual".into());
        write(&svc, mine);
        std::fs::write(&cover, b"\xff\xd8\xff a third cover!").unwrap();
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).cover_url.as_deref(), Some("https://mine.example/cover.jpg"));
    }

    #[test]
    fn a_picture_this_app_cannot_keep_is_not_tried_again() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        std::fs::create_dir_all(library.join("files/g1")).unwrap();
        std::fs::write(library.join("files/g1/icon.ico"), b"\x00\x00\x01\x00 an icon").unwrap();
        std::fs::write(library.join("files/g1/empty.png"), b"").unwrap();
        let game = PlayniteGame {
            cover_image: Some("g1\\icon.ico".into()),
            background_image: Some("g1\\empty.png".into()),
            ..playnite_game(&library)
        };
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let md = stored(&svc);
        assert_eq!((md.cover_url.as_deref(), md.hero_url.as_deref()), (None, None));
        assert!(!md.field_sources.contains_key("cover") && !md.field_sources.contains_key("hero"));
        assert!(md.extra.contains_key(COVER_SIG) && md.extra.contains_key(HERO_SIG));
        // Again and again: nothing written (no rewrite at every import).
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(svc.paths.metadata()).unwrap().set_modified(old).unwrap();
        for _ in 0..3 {
            svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        }
        assert_eq!(heronite_data::json_store::mtime(&svc.paths.metadata()), Some(old));
        // The web's cover filled it since: it stays, as long as Playnite's is the same file.
        let mut web = stored(&svc);
        web.cover_url = Some("https://images.igdb.example/cover.jpg".into());
        web.field_sources.insert("cover".into(), "igdb".into());
        write(&svc, web);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).cover_url.as_deref(), Some("https://images.igdb.example/cover.jpg"));
    }

    #[test]
    fn a_seeded_game_leaves_the_review_queue() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let queue = |key: &str, app: &str| {
            let entry = crate::review::ReviewEntry::new(app, "sideload", "Game", crate::review::ReviewReason::LoneGuess, &[]);
            crate::review::update(&svc.paths, |f| Ok(f.games.insert(key.into(), entry))).unwrap();
        };
        queue("sideload:a", "a");
        queue("sideload:b", "b");
        let blank = PlayniteGame { id: "g2".into(), name: "Blank".into(), ..Default::default() };
        svc.seed_playnite_games(&[("a", "sideload", &playnite_game(&library), &library), ("b", "sideload", &blank, &library)]).unwrap();
        let left: Vec<String> = crate::review::load(&svc.paths).games.keys().cloned().collect();
        assert_eq!(left, ["sideload:b"], "the game Playnite knows nothing of still waits");
    }

    #[test]
    fn fields_follow_the_rules() {
        let pr: IndexMap<String, Vec<String>> =
            ALL_FIELDS.iter().map(|f| (f.to_string(), heronite_data::settings::default_field_priority(f))).collect();
        let mut playnite = crate::util::blank_metadata("a", "sideload");
        playnite.description = Some("d".into());
        playnite.cover_url = Some("/c.jpg".into());
        playnite.genres = vec!["g".into()];
        playnite.age_ratings = vec![rating(RatingSystem::Pegi, "3")];
        let mut seeded_md = crate::util::blank_metadata("a", "sideload");
        seeded_md.extra.insert(PLAYNITE_SEED.into(), Value::from(PLAYNITE_SEED_VERSION));
        seeded_md.description = Some("old".into());
        seeded_md.cover_url = Some("localart://metadata-art/x/cover.jpg".into());
        seeded_md.genres = vec!["web".into()];
        seeded_md.age_ratings = vec![rating(RatingSystem::Pegi, "7")];
        for (f, s) in [("description", PLAYNITE), ("cover", PLAYNITE), ("genres", "igdb"), (AGE_RATINGS, PLAYNITE)] {
            seeded_md.field_sources.insert(f.into(), s.into());
        }
        let none = PictureFiles::default();
        assert_eq!(seed_fields(Some(&seeded_md), &playnite, &pr, &none), ["description", "ageRatings"]);
        assert_eq!(seed_fields(None, &playnite, &pr, &none), ["description", "genres", "ageRatings", "cover"]);
        // A new file in Playnite: its cover again; the same file: never.
        let changed = PictureFiles { changed: vec!["cover"], ..Default::default() };
        assert_eq!(seed_fields(Some(&seeded_md), &playnite, &pr, &changed), ["description", "ageRatings", "cover"]);
        let same = PictureFiles { same: vec!["cover"], ..Default::default() };
        let mut no_cover = seeded_md.clone();
        no_cover.cover_url = None;
        assert_eq!(seed_fields(Some(&no_cover), &playnite, &pr, &same), ["description", "ageRatings"]);
        // Playnite out of a field's order (set so by the user): not seeded.
        let mut no_genres = pr.clone();
        no_genres.insert("genres".into(), vec!["igdb".into()]);
        assert_eq!(seed_fields(None, &playnite, &no_genres, &none), ["description", "ageRatings", "cover"]);
    }
}
