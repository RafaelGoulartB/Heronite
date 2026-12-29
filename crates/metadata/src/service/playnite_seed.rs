//! Playnite's own metadata, put into the records of the games that come over from it
//! (`seedPlayniteMetadata`).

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
use crate::store::as_runner;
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

const PICTURES: [&str; 5] = ["cover", "hero", "coverSquare", "coverWide", "logo"];

fn seeded(existing: &CollectionGameMetadata) -> bool {
    existing.extra.get(PLAYNITE_SEED).and_then(Value::as_u64).is_some_and(|v| v >= PLAYNITE_SEED_VERSION)
}

/// Whether `md`, a record Playnite seeded, still waits for the idle fill's one pass at the details
/// Playnite left empty ([`PLAYNITE_CORE_FIELDS`]).
pub fn needs_playnite_fill(md: &CollectionGameMetadata) -> bool {
    md.extra.contains_key(PLAYNITE_SEED)
        && md.extra.get(PLAYNITE_FILLED) != Some(&Value::Bool(true))
        && PLAYNITE_CORE_FIELDS.iter().any(|f| {
            !has_field_value(Some(md), f) && md.field_sources.get(*f).is_none_or(|s| s != "manual") && !crate::record::is_locked(md, f)
        })
}

fn pictures(game: &PlayniteGame) -> [(&'static str, &'static str, Option<&str>); 2] {
    [("cover", COVER_SIG, game.cover_image.as_deref()), ("hero", HERO_SIG, game.background_image.as_deref())]
}

fn picture_sig(library: &Path, value: Option<&str>, backup: bool) -> Option<String> {
    let path = usable_playnite_file(library, value, PLAYNITE_IMAGE_MAX_BYTES)?;
    if backup {
        // The staging folder is different every time and goes away after the import.
        return Some(format!("zip|{}", path.file_name()?.to_str()?));
    }
    let meta = std::fs::metadata(&path).ok()?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    Some(format!("{}|{}|{mtime}", path.to_string_lossy().replace('\\', "/"), meta.len()))
}

#[derive(Debug, Default)]
struct PictureFiles {
    same: Vec<&'static str>,
    changed: Vec<&'static str>,
}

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

fn add_age_ratings(merged: &mut CollectionGameMetadata, from_playnite: &CollectionGameMetadata) {
    let source = merged.field_sources.get(AGE_RATINGS).map(String::as_str);
    let others = source.is_some_and(|s| s != PLAYNITE && s != "manual") && !merged.age_ratings.is_empty();
    if others && !crate::record::is_locked(merged, AGE_RATINGS) && !from_playnite.age_ratings.is_empty() {
        merged.age_ratings = age_rating::merge([merged.age_ratings.as_slice(), from_playnite.age_ratings.as_slice()]);
    }
}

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

fn content(record: &CollectionGameMetadata) -> Value {
    let mut value = serde_json::to_value(record).unwrap_or(Value::Null);
    if let Some(map) = value.as_object_mut() {
        map.remove("fetchedAt");
    }
    value
}

impl MetadataService {
    /// `seedPlayniteMetadata`: Playnite's own metadata into the records of
    /// many games `(app name, runner, game, library folder)` (see the module
    /// docs): one read and one write of the records, however many games an
    /// import brings, and no write when nothing changed.
    pub fn seed_playnite_games(&self, games: &[(&str, &str, &PlayniteGame, &Path)]) -> Result<()> {
        let all = crate::store::get_all_game_metadata(&self.paths)?;
        let settings = self.metadata_settings();
        let priority = self.sources().field_orders(&settings);
        let names = NameRules::load(&self.paths);
        let overlay: LocalMetaFile = heronite_data::json_store::read(&self.paths.local_meta()).unwrap_or_default();
        let mut seeded: Vec<(String, Option<Value>, CollectionGameMetadata)> = Vec::new();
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
            let sigs = pictures(game).map(|(field, key, value)| (field, key, picture_sig(library_path, value, game.backup_images)));
            let mut files = PictureFiles::default();
            for (field, key, sig) in &sigs {
                let recorded = existing.and_then(|e| e.extra.get(*key)).and_then(Value::as_str);
                match (recorded, sig) {
                    (Some(r), Some(s)) if r == s => files.same.push(field),
                    // A ZIP digest and a live file stamp aren't comparable.
                    // Switching sources alone must not replace another provider's art.
                    (Some(r), Some(s))
                        if r.starts_with("zip|") == s.starts_with("zip|")
                            || existing.and_then(|e| e.field_sources.get(*field)).is_some_and(|source| source == PLAYNITE) =>
                    {
                        files.changed.push(field);
                    }
                    _ => {}
                }
            }
            let fields = seed_fields(existing, from_playnite, &priority, &files);
            let sort_name = game.sort_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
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
                stale: None,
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
                if file.games.get(&key).map(content) != read {
                    continue;
                }
                md.fetched_at = Some(now.clone());
                file.games.insert(key, md);
            }
            Ok(())
        })
    }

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
        assert_eq!(md.age_ratings, [rating(RatingSystem::Esrb, "M"), rating(RatingSystem::Pegi, "18")]);
        assert_eq!(md.field_sources[AGE_RATINGS], "igdb");
        assert_eq!(md.developers, ["Dev"], "empty: filled");

        let mut later = md.clone();
        later.description = Some("From Steam.".into());
        later.field_sources.insert("description".into(), "steam".into());
        write(&svc, later);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).description.as_deref(), Some("From Steam."));
    }

    #[test]
    fn a_seeded_game_follows_playnite_and_a_second_seed_writes_nothing() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let game = playnite_game(&library);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let first = stored(&svc);

        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(svc.paths.metadata()).unwrap().set_modified(old).unwrap();
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(heronite_data::json_store::mtime(&svc.paths.metadata()), Some(old));
        assert_eq!(content(&stored(&svc)), content(&first));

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

    fn age(path: &Path) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(old).unwrap();
    }

    #[test]
    fn switching_between_live_and_backup_preserves_another_providers_art() {
        let (dir, svc) = service();
        let library = dir.path().join("pn");
        let mut game = playnite_game(&library);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        let mut chosen = stored(&svc);
        chosen.cover_url = Some("https://example.com/chosen.jpg".into());
        chosen.field_sources.insert("cover".into(), "igdb".into());
        write(&svc, chosen.clone());
        for backup in [true, false] {
            game.backup_images = backup;
            svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
            let md = stored(&svc);
            assert_eq!(md.extra[COVER_SIG].as_str().unwrap().starts_with("zip|"), backup);
            assert_eq!(md.cover_url, chosen.cover_url);
            assert_eq!(md.field_sources["cover"], "igdb");
        }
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

        std::fs::remove_file(&kept).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
        std::fs::File::options().write(true).open(svc.paths.metadata()).unwrap().set_modified(old).unwrap();
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert!(!kept.exists(), "not copied again");
        assert_eq!(heronite_data::json_store::mtime(&svc.paths.metadata()), Some(old));

        let cover = library.join("files/g1/cover.jpg");
        std::fs::remove_file(&cover).unwrap();
        std::fs::write(&cover, b"\xff\xd8\xff a new cover").unwrap();
        age(&cover);
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(std::fs::read(&kept).unwrap(), b"\xff\xd8\xff a new cover");
        assert_ne!(stored(&svc).extra[COVER_SIG], first.extra[COVER_SIG]);
        assert_eq!(stored(&svc).cover_url, first.cover_url);

        let mut mine = stored(&svc);
        mine.cover_url = Some("https://mine.example/cover.jpg".into());
        mine.field_sources.insert("cover".into(), "manual".into());
        write(&svc, mine);
        std::fs::write(&cover, b"\xff\xd8\xff a third cover!").unwrap();
        svc.seed_playnite_games(&[("a", "sideload", &game, &library)]).unwrap();
        assert_eq!(stored(&svc).cover_url.as_deref(), Some("https://mine.example/cover.jpg"));
    }
}
