//! Explicit upgrades of already matched GameDB artwork, distinct from the
//! ordinary metadata Fill / Refresh / Replace jobs.
use std::fs;
use std::path::PathBuf;

use crate::common::{png_of, Resp, Server};
use heronite_data::{
    json_store,
    models::{CollectionGameMetadata, MetadataFile},
    paths::DataPaths,
};
use heronite_images::{thumbs, ImageRef, Opts, Variant};
use heronite_metadata::{
    images::gamedb_art_source,
    record::{self, SourceMatch},
    ArtKind, BulkArgs, BulkItem, BulkProgress, GameOutcome, MetadataApplyArgs, MetadataService, UpdateMode,
};
use indexmap::IndexMap;
use serde_json::json;

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    server: Server,
    service: MetadataService,
}

fn png_low() -> Vec<u8> {
    include_bytes!("../fixtures/gamedb-art/cover-528x748.png").to_vec()
}

fn png_high() -> Vec<u8> {
    include_bytes!("../fixtures/gamedb-art/cover-761x1080.png").to_vec()
}

fn hero_low() -> Vec<u8> {
    include_bytes!("../fixtures/gamedb-art/hero-1280x720.png").to_vec()
}

fn hero_high() -> Vec<u8> {
    include_bytes!("../fixtures/gamedb-art/hero-1920x1080.png").to_vec()
}

fn over_pixel_limit() -> Vec<u8> {
    // Keep a valid PNG header/CRC so rejection specifically exercises the
    // decoded-pixel bound, before the decoder allocates its raster.
    let mut bytes = png_low();
    bytes[16..20].copy_from_slice(&12_001u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&10_000u32.to_be_bytes());
    let mut crc = flate2::Crc::new();
    crc.update(&bytes[12..29]);
    bytes[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    bytes
}

fn url(size: &str, image: &str) -> String {
    format!("https://images.igdb.com/igdb/image/upload/t_{size}/{image}.jpg")
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let server = Server::start(|req| match req.path() {
            "/gamedb/buckets/ga.json" => Resp::json(json!({"1":{"name":"Game"}})),
            "/gamedb/platforms/all.json" => Resp::json(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"}})),
            "/cdn/igdb/image/upload/t_original/cover.jpg" => Resp::image(png_high()),
            "/cdn/igdb/image/upload/t_original/hero.jpg" => Resp::image(hero_high()),
            "/cdn/igdb/image/upload/t_original/bad.jpg" => Resp::status(404),
            "/cdn/igdb/image/upload/t_original/small.jpg" => Resp::image(png_low()),
            "/cdn/igdb/image/upload/t_original/oversize.jpg" => Resp::image(vec![0; 8 * 1024 * 1024 + 1]),
            "/cdn/igdb/image/upload/t_original/pixel_limit.jpg" => Resp::image(over_pixel_limit()),
            "/cdn/igdb/image/upload/t_cover_big_2x/fallback.jpg"
            | "/cdn/igdb/image/upload/t_cover_big_2x/oversize.jpg"
            | "/cdn/igdb/image/upload/t_cover_big_2x/pixel_limit.jpg" => Resp::image(png_low()),
            "/cdn/igdb/image/upload/t_original/invalid.jpg" => {
                Resp::html("<html>This is not an image, even though its HTTP status is 200</html>")
            }
            // A recognisable image header with dimensions, but no valid
            // image data. A size/header check alone would accept this.
            "/cdn/igdb/image/upload/t_original/broken.jpg" => Resp::image(png_of(761, 1080, 1024)),
            _ => Resp::status(404),
        });
        let mut endpoints = server.endpoints();
        endpoints.origins.push(("https://images.igdb.com".into(), format!("{}/cdn", server.base)));
        json_store::write(&paths.collection_settings(), &json!({"metadata":{"downloadImages":false}})).unwrap();
        let service = MetadataService::with_endpoints(paths.clone(), endpoints);
        service.set_source_enabled("gamedb", true).unwrap();
        Self { _dir: dir, paths, server, service }
    }

    fn detail(&self, id: u64, cover: &str, adult: bool) {
        let themes = if adult { json!([{"id":42,"name":"Erotic"}]) } else { json!([]) };
        let entry = json!({
            "id":id,"name":"Game", "platforms":[6], "summary":"new description",
            "cover":{"image_id":cover}, "screenshots":[{"image_id":"hero"}], "themes":themes,
            "external_games":[{"uid":"123","external_game_source":{"id":1,"name":"Steam"}}],
        });
        let path = self.paths.source_cache_dir("gamedb").join(format!("v1/games/{id}.json"));
        json_store::write(&path, &entry).unwrap();
    }

    fn md(&self, app: &str, id: u64) -> CollectionGameMetadata {
        let mut md: CollectionGameMetadata = serde_json::from_value(json!({
            "appName":app,"runner":"sideload","title":"Game","description":"old description",
            "fetchedAt":"2020-01-01T00:00:00.000Z","steamAppId":"123",
            "fieldSources":{"description":"manual"},
        }))
        .unwrap();
        record::set_source_match(&mut md, "gamedb", SourceMatch { id: id.to_string(), ..Default::default() }, None);
        md
    }

    fn local(&self, md: &mut CollectionGameMetadata, kind: ArtKind, provider: &str, bytes: &[u8]) -> PathBuf {
        let folder = format!("sideload_{}", md.app_name);
        let file = format!("{}.png", kind.file_stem());
        let path = self.paths.metadata_art_dir().join(&folder).join(&file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        *kind.of_record_mut(md) = Some(format!("localart://metadata-art/{folder}/{file}"));
        md.field_sources.insert(kind.as_str().into(), provider.into());
        path
    }

    fn put(&self, md: &CollectionGameMetadata) {
        json_store::update::<MetadataFile, _>(&self.paths.metadata(), |f| {
            f.games.insert(format!("sideload:{}", md.app_name), md.clone());
            Ok(())
        })
        .unwrap();
    }

    fn get(&self, app: &str) -> CollectionGameMetadata {
        self.service.get_game_metadata("sideload", app).unwrap().unwrap()
    }

    fn games(apps: &[&str]) -> Vec<BulkItem> {
        apps.iter()
            .map(|a| BulkItem { app_name: (*a).into(), runner: "sideload".into(), title: "Game".into(), steam_app_id: None })
            .collect()
    }

    fn art_job(apps: &[&str], mode: UpdateMode) -> BulkArgs {
        BulkArgs::update(Self::games(apps), mode, Some(vec!["cover".into(), "hero".into()]), Some(vec!["gamedb".into()]))
    }

    fn run(&self, args: &BulkArgs) -> BulkProgress {
        self.service.run_bulk_metadata(args, &|_| {})
    }

    fn upgrade(&self, apps: &[&str]) -> BulkProgress {
        self.run(&BulkArgs::gamedb_artwork_upgrade(Self::games(apps), vec!["cover".into(), "hero".into()]))
    }

    fn pinned(&self, app: &str) -> CollectionGameMetadata {
        let mut md = self.md(app, 1);
        record::set_source_match(&mut md, "gamedb", SourceMatch { id: "1".into(), pinned: true, ..Default::default() }, None);
        md
    }
}

fn thumb_key(path: &std::path::Path) -> thumbs::ThumbKey {
    let identity = thumbs::source_identity(&ImageRef::File(path.into())).unwrap();
    thumbs::thumb_key(&identity, Variant::Cover, 500, 700, &Opts::new(PathBuf::new(), None))
}

#[test]
fn explicitly_sharpen_cached_gamedb_art_without_rescraping_or_replacing_other_art() {
    let s = Setup::new();
    s.detail(1, "cover", false);
    let mut cover = s.md("cover", 1);
    let old_cover = s.local(&mut cover, ArtKind::Cover, "gamedb", &png_low());
    let steam_hero = s.local(&mut cover, ArtKind::Hero, "steam", b"Steam hero bytes");
    s.put(&cover);
    let before = serde_json::to_value(&cover).unwrap();
    let old_key = thumb_key(&old_cover);
    let mut opts = Opts::new(s.paths.root.join("images-cache"), Some(s.paths.root.join("thumbs")));
    opts.allow_network = false;
    // Render the same sized thumb before/after using the persistent cache,
    // not just the source key or the image's first bytes.
    let thumb = || heronite_images::load_cover(&[ImageRef::File(old_cover.clone())], 80, 110, &opts).unwrap();
    let old_thumb = thumb();

    let mut hero = s.md("hero", 1);
    let steam_cover = s.local(&mut hero, ArtKind::Cover, "steam", b"Steam cover bytes");
    let old_hero = s.local(&mut hero, ArtKind::Hero, "gamedb", &hero_low());
    s.put(&hero);
    let mut remote = s.md("remote", 1);
    remote.hero_url = Some(url("screenshot_huge", "hero"));
    remote.field_sources.insert("hero".into(), "gamedb".into());
    s.put(&remote);

    // None of these should even ask for the catalogue, whose ID has no
    // cached record. A GameDB match does not make Steam or manual art eligible.
    let mut unchanged = Vec::new();
    for (app, provider) in [("steam", "steam"), ("manual", "manual"), ("locked", "gamedb"), ("custom", "gamedb"), ("already", "gamedb")] {
        let mut md = s.md(app, 99);
        let path = s.local(&mut md, ArtKind::Cover, provider, &png_low());
        if app == "locked" {
            record::set_locked(&mut md, "cover", true);
        }
        if app == "already" {
            md.extra.insert("gamedbCoverSource".into(), json!(url("original", "small-original")));
        }
        unchanged.push((app, serde_json::to_value(&md).unwrap(), path));
        s.put(&md);
    }
    // The saved match's artwork may have changed. With recorded source
    // provenance, an upgrade must keep the exact picture rather than use
    // the catalogue's current, different cover ID.
    let mut mismatch = s.md("different_picture", 1);
    let mismatch_path = s.local(&mut mismatch, ArtKind::Cover, "gamedb", &png_low());
    mismatch.extra.insert("gamedbCoverSource".into(), json!(url("cover_big_2x", "different_cover")));
    unchanged.push(("different_picture", serde_json::to_value(&mismatch).unwrap(), mismatch_path));
    s.put(&mismatch);
    // A saved GameDB match with no chosen artwork is not an upgrade target.
    let missing = s.md("no_art", 1);
    s.put(&missing);
    let art = json!({"games":{"sideload:custom":{"coverUrl":"localart://art/custom/cover.png"}}});
    json_store::write(&s.paths.art(), &art).unwrap();
    let apps = ["cover", "hero", "remote", "steam", "manual", "locked", "custom", "already", "different_picture", "no_art"];
    let done = s.upgrade(&apps);
    assert_eq!(done.tally().updated, 3);
    assert_eq!(s.server.count(|_| true), 3, "only the three eligible pictures need network requests");
    assert_eq!(s.server.count(|r| r.path().starts_with("/gamedb/")), 0, "reuse the exact cached catalogue record");
    assert_eq!(fs::read(&old_cover).unwrap(), png_high());
    assert_ne!(
        thumb_key(&old_cover),
        old_key,
        "the localart URL stays the same, but resized thumbnails are keyed by the new source identity"
    );
    let new_thumb = thumb();
    assert_eq!((new_thumb.width, new_thumb.height), (80, 110));
    assert_ne!(new_thumb.bgra, old_thumb.bgra);
    assert_eq!(fs::read(&old_hero).unwrap(), hero_high());
    assert_eq!(fs::read(steam_cover).unwrap(), b"Steam cover bytes");
    assert_eq!(fs::read(steam_hero).unwrap(), b"Steam hero bytes");
    let saved = s.get("cover");
    assert_eq!(saved.cover_url, cover.cover_url);
    assert_eq!(gamedb_art_source(&saved, ArtKind::Cover), Some(url("original", "cover").as_str()));
    assert_eq!(s.get("remote").hero_url, Some(url("original", "hero")));
    let mut saved_json = serde_json::to_value(&saved).unwrap();
    saved_json.as_object_mut().unwrap().remove("gamedbCoverSource");
    assert_eq!(saved_json, before, "other fields, sources, matches and fetchedAt remain byte-for-byte equal as JSON values");
    for (app, old, path) in &unchanged {
        assert_eq!(serde_json::to_value(s.get(app)).unwrap(), *old);
        assert_eq!(fs::read(path).unwrap(), png_low());
    }
    assert_eq!(serde_json::to_value(s.get("no_art")).unwrap(), serde_json::to_value(&missing).unwrap());
    assert_eq!(json_store::read_value(&s.paths.art()).unwrap(), art);

    assert!(s.service.undo_bulk_metadata().unwrap().is_some());
    assert_eq!(fs::read(&old_cover).unwrap(), png_low());
    assert_eq!(thumb(), old_thumb);
    assert_eq!(serde_json::to_value(s.get("cover")).unwrap(), before);
    assert_eq!(s.get("remote").hero_url, remote.hero_url);

    s.upgrade(&apps);
    let requests = s.server.count(|_| true);
    s.upgrade(&apps);
    assert_eq!(s.server.count(|_| true), requests, "once upgraded, no repeated CDN or catalogue requests (even a small source)");
}

#[test]
fn failed_or_filtered_refresh_leaves_offline_art_and_identity_intact() {
    let s = Setup::new();
    assert_eq!(heronite_metadata::picture_size::picture_size(&png_of(761, 1080, 1024)), Some((761, 1080)));
    for (id, name, adult) in [(1, "bad", false), (2, "invalid", false), (3, "adult", true), (4, "broken", false)] {
        s.detail(id, name, adult);
    }
    for (id, app) in [(1, "error"), (2, "invalid"), (3, "adult"), (4, "broken")] {
        let mut md = s.md(app, id);
        let path = s.local(&mut md, ArtKind::Cover, "gamedb", &png_low());
        s.put(&md);
        let before = serde_json::to_value(&md).unwrap();
        let old_key = thumb_key(&path);
        let done = s.upgrade(&[app]);
        if app != "adult" {
            assert!(matches!(done.results[0].outcome, GameOutcome::Failed(_)));
        }
        assert_eq!(fs::read(&path).unwrap(), png_low());
        assert_eq!(thumb_key(&path), old_key);
        assert_eq!(serde_json::to_value(s.get(app)).unwrap(), before);
    }
    assert_eq!(s.server.count(|_| true), 3, "adult artwork never reaches the CDN");
    s.service.set_source_field_enabled("gamedb", "cover", false).unwrap();
    s.upgrade(&["error"]);
    assert_eq!(s.server.count(|_| true), 3);
    s.service.set_source_field_enabled("gamedb", "cover", true).unwrap();
    s.service.set_source_enabled("gamedb", false).unwrap();
    s.upgrade(&["error"]);
    assert_eq!(s.server.count(|_| true), 3);
}

#[test]
fn a_missing_upgraded_file_is_retried() {
    let s = Setup::new();
    s.detail(1, "cover", false);
    let mut md = s.md("missing", 1);
    let path = s.local(&mut md, ArtKind::Cover, "gamedb", &png_low());
    md.extra.insert("gamedbCoverSource".into(), json!(url("original", "cover")));
    s.put(&md);
    fs::remove_file(&path).unwrap();
    s.upgrade(&["missing"]);
    assert_eq!(s.server.count(|_| true), 1);
    assert_eq!(fs::read(path).unwrap(), png_high());
}

#[test]
fn ordinary_gamedb_refresh_fetches_missing_art_and_replaces_provider_art() {
    let s = Setup::new();
    s.detail(1, "cover", false);
    // A fetched game with no art and no previously saved GameDB match must
    // still use the ordinary lookup (here verified by its own Steam ID).
    let mut missing = s.md("steam_123", 1);
    record::clear_source_match(&mut missing, "gamedb");
    s.put(&missing);
    assert!(record::source_match(&missing, "gamedb").is_none());

    // Refresh can replace another provider's chosen artwork under the normal
    // merge rules when GameDB is the only source requested.
    let mut other_provider = s.pinned("other_provider");
    let old_cover = s.local(&mut other_provider, ArtKind::Cover, "steam", &png_low());
    let old_hero = s.local(&mut other_provider, ArtKind::Hero, "igdb", &hero_low());
    s.put(&other_provider);
    // Normal Refresh can also follow a changed artwork ID in GameDB, unlike
    // the narrower upgrade path for known source IDs.
    let mut current_provider = s.pinned("current_provider");
    current_provider.cover_url = Some(url("cover_big_2x", "old_cover_id"));
    current_provider.field_sources.insert("cover".into(), "gamedb".into());
    s.put(&current_provider);

    let apps = ["steam_123", "other_provider", "current_provider"];
    // A serialized request from before the opt-in flag was introduced has
    // exactly the same normal Refresh semantics as a newly constructed job.
    let args: BulkArgs = serde_json::from_value(json!({
        "games": Setup::games(&apps), "mode": "refresh", "fields": ["cover", "hero"],
        "sources": ["gamedb"], "downloadImages": true
    }))
    .unwrap();
    assert!(!args.gamedb_artwork_upgrade);
    let done = s.run(&args);
    assert_eq!(done.tally().updated, apps.len());
    assert_eq!(s.server.count(|r| r.path() == "/gamedb/buckets/ga.json"), 1, "ordinary lookup still discovers a new match");
    assert_eq!(s.server.count(|r| r.path().starts_with("/cdn/igdb/image/upload/t_original/")), 6);
    for app in apps {
        let saved = s.get(app);
        assert_eq!(saved.field_sources["cover"], "gamedb");
        assert_eq!(saved.field_sources["hero"], "gamedb");
        assert_eq!(saved.description.as_deref(), Some("old description"));
        assert_eq!(saved.field_sources["description"], "manual");
        assert_eq!(record::source_match(&saved, "gamedb").unwrap().id, "1");
        assert_eq!(gamedb_art_source(&saved, ArtKind::Cover), Some(url("original", "cover").as_str()));
        assert_eq!(gamedb_art_source(&saved, ArtKind::Hero), Some(url("original", "hero").as_str()));
        assert_eq!(fs::read(s.paths.metadata_art_dir().join(format!("sideload_{app}/cover.png"))).unwrap(), png_high());
        assert_eq!(fs::read(s.paths.metadata_art_dir().join(format!("sideload_{app}/hero.png"))).unwrap(), hero_high());
    }
    assert!(s.service.undo_bulk_metadata().unwrap().is_some());
    assert_eq!(s.get("steam_123").cover_url, missing.cover_url);
    assert_eq!(s.get("steam_123").hero_url, missing.hero_url);
    assert!(record::source_match(&s.get("steam_123"), "gamedb").is_none());
    assert_eq!(s.get("other_provider").field_sources["cover"], "steam");
    assert_eq!(s.get("other_provider").field_sources["hero"], "igdb");
    assert_eq!(fs::read(&old_cover).unwrap(), png_low());
    assert_eq!(fs::read(&old_hero).unwrap(), hero_low());
    assert_eq!(s.get("current_provider").cover_url, current_provider.cover_url);
}

#[test]
fn ordinary_art_modes_keep_their_fill_refresh_and_replace_rules() {
    let s = Setup::new();
    s.detail(1, "cover", false);
    let mut md = s.pinned("normal_modes");
    md.cover_url = Some("https://example.com/steam-cover.jpg".into());
    md.field_sources.insert("cover".into(), "steam".into());
    s.put(&md);
    let fill = Setup::art_job(&["normal_modes"], UpdateMode::Fill);
    assert!(!fill.gamedb_artwork_upgrade);
    assert_eq!(s.run(&fill).tally().updated, 1);
    let mut saved = s.get("normal_modes");
    assert_eq!(saved.cover_url, md.cover_url, "Fill never replaces an existing picture");
    assert_eq!(saved.field_sources["cover"], "steam");
    assert_eq!(saved.hero_url, Some(url("original", "hero")));
    assert_eq!(saved.field_sources["hero"], "gamedb");

    saved.cover_url = Some("https://example.com/custom-cover.jpg".into());
    saved.field_sources.insert("cover".into(), "manual".into());
    saved.hero_url = Some("https://example.com/custom-hero.jpg".into());
    saved.field_sources.insert("hero".into(), "manual".into());
    record::set_locked(&mut saved, "hero", true);
    s.put(&saved);
    let refresh = Setup::art_job(&["normal_modes"], UpdateMode::Refresh);
    assert!(!refresh.gamedb_artwork_upgrade);
    s.run(&refresh);
    assert_eq!(s.get("normal_modes").cover_url, saved.cover_url, "Refresh preserves edits by hand");
    assert_eq!(s.get("normal_modes").field_sources["cover"], "manual");

    let replace = Setup::art_job(&["normal_modes"], UpdateMode::Replace);
    assert!(!replace.gamedb_artwork_upgrade);
    assert_eq!(s.run(&replace).tally().updated, 1);
    let replaced = s.get("normal_modes");
    assert_eq!(replaced.cover_url, Some(url("original", "cover")), "Replace may overwrite unlocked manual art");
    assert_eq!(replaced.field_sources["cover"], "gamedb");
    assert_eq!(replaced.hero_url, saved.hero_url, "Replace still respects explicit locks");
    assert_eq!(replaced.field_sources["hero"], "manual");
    assert!(record::is_locked(&replaced, "hero"));
    assert_eq!(s.server.count(|r| r.path().starts_with("/cdn/")), 0, "the normal download setting still applies");
}

#[test]
fn incompatible_explicit_upgrades_are_rejected_without_requests_or_side_effects() {
    let s = Setup::new();
    s.detail(1, "cover", false);
    let mut md = s.md("upgrade_first", 1);
    let previous = s.local(&mut md, ArtKind::Cover, "gamedb", &png_low());
    s.put(&md);
    assert_eq!(s.upgrade(&["upgrade_first"]).tally().updated, 1);
    assert_eq!(fs::read(&previous).unwrap(), png_high());

    let mut target = s.pinned("invalid_target");
    let target_cover = s.local(&mut target, ArtKind::Cover, "steam", &png_low());
    s.put(&target);
    json_store::update_value(&s.paths.collection_settings(), |v| {
        v["metadata"]["steamTags"] = json!(true);
        Ok(())
    })
    .unwrap();
    let before = serde_json::to_value(&target).unwrap();
    let requests = s.server.count(|_| true);
    // Test the raw payload rather than the validated constructor, as old or
    // external callers can create incompatible combinations. A malformed
    // upgrade must never fall back to an ordinary metadata or tag job.
    let cases = [
        (Some(UpdateMode::Fill), Some(vec!["cover"]), Some(vec!["gamedb"])),
        (Some(UpdateMode::Replace), Some(vec!["cover"]), Some(vec!["gamedb"])),
        (None, Some(vec!["cover"]), Some(vec!["gamedb"])),
        (Some(UpdateMode::Refresh), Some(vec!["cover", "description"]), Some(vec!["gamedb"])),
        (Some(UpdateMode::Refresh), Some(vec!["cover", "steamTags"]), None),
        (Some(UpdateMode::Refresh), Some(vec!["cover", "unknown_field"]), Some(vec!["gamedb"])),
        (Some(UpdateMode::Refresh), Some(vec![]), Some(vec!["gamedb"])),
        (Some(UpdateMode::Refresh), None, Some(vec!["gamedb"])),
        (Some(UpdateMode::Refresh), Some(vec!["cover"]), None),
        (Some(UpdateMode::Refresh), Some(vec!["cover"]), Some(vec!["gamedb", "steam"])),
    ];
    for (mode, fields, sources) in cases {
        let args: BulkArgs = serde_json::from_value(json!({
            "games": Setup::games(&["invalid_target"]), "mode": mode, "fields": fields, "sources": sources,
            "downloadImages":true,"gamedbArtworkUpgrade":true
        }))
        .unwrap();
        assert!(matches!(s.run(&args).results[0].outcome, GameOutcome::Failed(_)), "invalid job: {args:?}");
        assert_eq!(s.server.count(|_| true), requests);
        assert_eq!(serde_json::to_value(s.get("invalid_target")).unwrap(), before);
        assert_eq!(fs::read(&target_cover).unwrap(), png_low());
    }
    // Rejected requests also must not consume the previous valid Undo.
    assert!(s.service.undo_bulk_metadata().unwrap().is_some());
    assert_eq!(fs::read(&previous).unwrap(), png_low());
}

#[test]
fn new_gamedb_art_is_kept_offline_in_original_and_failed_download_keeps_its_url() {
    let s = Setup::new();
    s.detail(1, "cover", false);
    s.detail(2, "bad", false);
    let fetch = |app: &str, id: &str| {
        s.service
            .apply_game_metadata(&MetadataApplyArgs {
                app_name: app.into(),
                runner: "sideload".into(),
                title: "Game".into(),
                only_sources: Some(vec!["gamedb".into()]),
                only_fields: Some(vec!["cover".into(), "hero".into()]),
                pins: Some(IndexMap::from([("gamedb".into(), Some(id.into()))])),
                download_images: Some(true),
                ..Default::default()
            })
            .unwrap()
    };
    let saved = fetch("new", "1");
    assert_eq!(saved.cover_url.as_deref(), Some("localart://metadata-art/sideload_new/cover.png"));
    assert_eq!(saved.hero_url.as_deref(), Some("localart://metadata-art/sideload_new/hero.png"));
    assert_eq!(saved.extra["gamedbCoverSource"], json!(url("original", "cover")));
    assert_eq!(saved.extra["gamedbHeroSource"], json!(url("original", "hero")));
    assert_eq!(fs::read(s.paths.metadata_art_dir().join("sideload_new/cover.png")).unwrap(), png_high());
    assert_eq!(fs::read(s.paths.metadata_art_dir().join("sideload_new/hero.png")).unwrap(), hero_high());
    let failed = fetch("new_failed", "2");
    assert_eq!(failed.cover_url, Some(url("cover_big_2x", "bad")));
    assert!(!failed.extra.contains_key("gamedbCoverSource"));
    assert!(!s.paths.metadata_art_dir().join("sideload_new_failed/cover.png").exists());
    assert_eq!(s.server.count(|r| r.path().starts_with("/cdn/igdb/image/upload/t_original/")), 4);
    assert_eq!(s.server.count(|r| r.path().starts_with("/cdn/") && !r.path().contains("/t_original/")), 1);
}

#[test]
fn original_resolution_and_missing_original_fallback_are_real() {
    let s = Setup::new();
    s.detail(1, "small", false);
    s.detail(2, "fallback", false);
    s.detail(3, "oversize", false);
    s.detail(4, "pixel_limit", false);
    assert!(heronite_images::validate_image(&over_pixel_limit()).unwrap_err().to_string().contains("image too large"));
    let mut old = s.md("not_larger", 1);
    let path = s.local(&mut old, ArtKind::Cover, "gamedb", &png_low());
    s.put(&old);
    s.upgrade(&["not_larger"]);
    assert_eq!(fs::read(path).unwrap(), png_low(), "an equal-sized original is not an upgrade");
    assert_eq!(serde_json::to_value(s.get("not_larger")).unwrap(), serde_json::to_value(old).unwrap());
    let mut remote = s.md("remote_small", 1);
    remote.cover_url = Some(url("cover_big_2x", "small"));
    remote.field_sources.insert("cover".into(), "gamedb".into());
    s.put(&remote);
    s.upgrade(&["remote_small"]);
    assert_eq!(s.get("remote_small").cover_url, remote.cover_url);
    for (app, id) in [("fallback", "2"), ("oversize", "3"), ("pixel_limit", "4")] {
        let saved = s
            .service
            .apply_game_metadata(&MetadataApplyArgs {
                app_name: app.into(),
                runner: "sideload".into(),
                title: "Game".into(),
                only_sources: Some(vec!["gamedb".into()]),
                only_fields: Some(vec!["cover".into()]),
                pins: Some(IndexMap::from([("gamedb".into(), Some(id.into()))])),
                download_images: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(gamedb_art_source(&saved, ArtKind::Cover), Some(url("cover_big_2x", app).as_str()));
        assert_eq!(fs::read(s.paths.metadata_art_dir().join(format!("sideload_{app}/cover.png"))).unwrap(), png_low());
    }
}

#[test]
fn remote_only_gamedb_chains_draw_the_legacy_picture_when_originals_cannot_load() {
    use heronite_data::{art, ArtContext, Library};

    let s = Setup::new();
    let mut md = s.md("remote_fallback", 1);
    md.cover_url = Some(url("original", "cover"));
    md.hero_url = Some(url("original", "hero"));
    md.field_sources.insert("cover".into(), "gamedb".into());
    md.field_sources.insert("hero".into(), "gamedb".into());
    s.put(&md);
    json_store::write(
        &s.paths.sideload_library(),
        &json!({"games":[{"runner":"sideload","app_name":"remote_fallback","title":"Game","install":{}}]}),
    )
    .unwrap();
    let lib = Library::load(&s.paths).unwrap();
    let game = lib.get("sideload_remote_fallback").unwrap();
    let ctx = ArtContext::new(&s.paths, None);
    let opts = Opts { allow_network: false, ..Opts::new(s.paths.images_cache_dir(), None) };
    fs::create_dir_all(&opts.images_cache_dir).unwrap();
    for (chain, original, fallback, picture) in [
        (art::card_cover(&ctx, game), url("original", "cover"), url("cover_big_2x", "cover"), png_low()),
        (art::stage_art(&ctx, game), url("original", "hero"), url("720p", "hero"), hero_low()),
    ] {
        let chain: Vec<_> = chain
            .into_iter()
            .filter_map(|r| match r {
                art::ImageRef::Url(u) => Some(ImageRef::Url(u)),
                _ => None,
            })
            .collect();
        fs::write(heronite_images::cache_path(&opts.images_cache_dir, &fallback), picture).unwrap();
        let expected = heronite_images::load_cover(&[ImageRef::Url(fallback)], 64, 64, &opts).unwrap();
        assert_eq!(heronite_images::load_cover(&chain, 64, 64, &opts).unwrap(), expected, "uncached original");
        for bad in [b"<html>unavailable</html>".to_vec(), over_pixel_limit()] {
            fs::write(heronite_images::cache_path(&opts.images_cache_dir, &original), bad).unwrap();
            assert_eq!(heronite_images::load_cover(&chain, 64, 64, &opts).unwrap(), expected);
        }
    }
    assert_eq!(s.server.count(|_| true), 0, "the actual Collection chains and decoder need no live requests");
}
