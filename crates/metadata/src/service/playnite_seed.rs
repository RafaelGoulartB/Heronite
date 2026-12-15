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

use std::path::Path;

use anyhow::Result;
use heronite_data::age_rating;
use heronite_data::field_names::NameRules;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use heronite_data::settings::ALL_FIELDS;
use indexmap::IndexMap;
use serde_json::Value;

use super::MetadataService;
use crate::edit::WEBSITES;
use crate::merge::{has_field_value, merge_metadata, MergeArgs, MergeCandidate, AGE_RATINGS};
use crate::providers::{metadata_from_playnite_game, PlayniteGame, PLAYNITE_LIST_MAX};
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

const PLAYNITE: &str = "playnite";

/// The pictures: copied into the record's folder when seeded, so not again.
const PICTURES: [&str; 5] = ["cover", "hero", "coverSquare", "coverWide", "logo"];

/// Whether `existing` was seeded by these rules already.
fn seeded(existing: &CollectionGameMetadata) -> bool {
    existing.extra.get(PLAYNITE_SEED).and_then(Value::as_u64).is_some_and(|v| v >= PLAYNITE_SEED_VERSION)
}

/// The fields Playnite's data `from_playnite` is put into, by the rules of
/// the module docs (the age ratings apart: [`add_age_ratings`]). Only
/// fields whose order has Playnite (`priority`) are.
fn seed_fields(
    existing: Option<&CollectionGameMetadata>,
    from_playnite: &CollectionGameMetadata,
    priority: &IndexMap<String, Vec<String>>,
) -> Vec<String> {
    let first_seed = existing.is_none_or(|e| !seeded(e));
    ALL_FIELDS
        .into_iter()
        .filter(|field| has_field_value(Some(from_playnite), field))
        .filter(|field| priority.get(*field).is_some_and(|order| order.iter().any(|s| s == PLAYNITE)))
        .filter(|field| {
            let Some(e) = existing else { return true };
            let source = e.field_sources.get(*field).map(String::as_str);
            if source == Some("manual") || crate::record::is_locked(e, field) {
                return false;
            }
            if !has_field_value(Some(e), field) {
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
        // (key, the record as read, the record to store)
        let mut seeded: Vec<(String, Option<Value>, CollectionGameMetadata)> = Vec::new();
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
            let fields = seed_fields(existing, from_playnite, &priority);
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
            let sort_name = game.sort_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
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
        assert_eq!(seed_fields(Some(&seeded_md), &playnite, &pr), ["description", "ageRatings"]);
        assert_eq!(seed_fields(None, &playnite, &pr), ["description", "genres", "ageRatings", "cover"]);
        // Playnite out of a field's order (set so by the user): not seeded.
        let mut no_genres = pr.clone();
        no_genres.insert("genres".into(), vec!["igdb".into()]);
        assert_eq!(seed_fields(None, &playnite, &no_genres), ["description", "ageRatings", "cover"]);
    }
}
