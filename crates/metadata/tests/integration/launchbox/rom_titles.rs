//! ROM titles through the real catalogue, job, review and undo paths.
use super::*;
use heronite_metadata::service::Resolution;

const SCAN_NAME: &str = "Legend of Zelda, The - A Link to the Past";
const CATALOG_NAME: &str = "The Legend of Zelda: A Link to the Past";

fn rom_setup() -> Setup {
    let s = setup();
    s.svc.download_source("launchbox").unwrap();
    let rom = format!("/games/{SCAN_NAME} (USA).sfc");
    write(
        &s.paths.local_meta(),
        json!({"games": {
            "zelda": {"appName": "zelda", "runner": "sideload", "title": SCAN_NAME, "source": "emulator",
                      "launchKind": "emulator", "platformId": "nintendo_super_nes", "roms": [{"name": SCAN_NAME, "path": rom}]}
        }}),
    );
    write(&s.paths.sideload_library(), json!({"games": [{"runner": "sideload", "app_name": "zelda", "title": SCAN_NAME}]}));
    // As seeded by the ROM scanner, before the first fetch.
    write(
        &s.paths.metadata(),
        json!({"games": {
            "sideload:zelda": {"appName": "zelda", "runner": "sideload", "platforms": ["Super Nintendo Entertainment System"],
                               "fieldSources": {"platforms": "manual"}, "sortName": "Zelda 03"}
        }}),
    );
    heronite_data::settings::update_metadata(&s.paths, |m| {
        m.auto_fill_missing = true;
        m.download_images = false;
        for d in s.svc.sources().descriptors() {
            if !matches!(d.id.as_str(), "store" | "launchbox") {
                heronite_data::source_prefs::set_on(m, &d.id, false);
            }
        }
    })
    .unwrap();
    s
}

fn zelda() -> BulkItem {
    BulkItem { app_name: "zelda".into(), runner: "sideload".into(), title: SCAN_NAME.into(), steam_app_id: None }
}

#[test]
fn title_follows_the_rom_setting_and_the_first_lookup_runs_once() {
    let s = rom_setup();
    assert!(!s.svc.metadata_settings().use_rom_titles);
    let ask = args("zelda", SCAN_NAME);
    let preview = s.svc.preview_game_metadata(&ask).unwrap();
    assert_eq!(preview.rom_titles["launchbox"], CATALOG_NAME);
    assert!(!preview.rom_titles.contains_key("store"));
    assert!(preview.proposed.title.is_none());
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 0);
    let original = fs::read(s.paths.local_meta()).unwrap();
    heronite_data::settings::update_metadata(&s.paths, |m| m.use_rom_titles = true).unwrap();
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 1);
    let md = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    assert_eq!(md.title.as_deref(), Some(CATALOG_NAME));
    assert_eq!(md.field_sources["title"], "launchbox");
    assert_eq!(md.sort_name.as_deref(), Some("Zelda 03"));
    assert_eq!(fs::read(s.paths.local_meta()).unwrap(), original);
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 0);
}

#[test]
fn updating_only_rom_titles_replaces_old_scan_names_and_undo_respects_edits() {
    let s = rom_setup();
    let read = || s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    let mut old = read();
    old.title = Some(SCAN_NAME.into());
    old.description = Some("From another source".into());
    old.fetched_at = Some("2025-01-01T00:00:00Z".into());
    store::upsert_game_metadata(&s.paths, old.clone()).unwrap();
    let pc = BulkItem { app_name: "pc".into(), runner: "steam".into(), title: "PC game".into(), steam_app_id: Some("1".into()) };
    let games = vec![zelda(), pc];
    assert_eq!(s.svc.bulk_counts(&games).unwrap().scanned_roms, 1);
    let run = |mode| s.svc.run_bulk_metadata(&BulkArgs::update(games.clone(), mode, Some(vec!["title".into()]), None), &|_| {});
    let p = run(UpdateMode::Fill);
    assert_eq!(p.results[0].outcome, GameOutcome::Updated, "{:?}", p.results);
    assert_eq!(p.results[0].title, CATALOG_NAME);
    assert_eq!(p.results[0].changes, [FieldChange { field: "title".into(), source: "launchbox".into(), emptied: false }]);
    assert!(s.svc.get_game_metadata("steam", "pc").unwrap().is_none());
    let mut expected = old.clone();
    expected.title = Some(CATALOG_NAME.into());
    expected.field_sources.insert("title".into(), "launchbox".into());
    assert_eq!(json!(read()), json!(expected));
    assert_eq!(s.svc.undo_bulk_metadata().unwrap().unwrap().games, 1);
    assert_eq!(json!(read()), json!(old));

    run(UpdateMode::Refresh);
    let patch = DetailsPatch { app_name: "zelda".into(), runner: "sideload".into(), title: Some("My Hyrule".into()), ..Default::default() };
    edit::update_collection_game_details(&s.paths, &patch).unwrap();
    s.svc.undo_bulk_metadata().unwrap().unwrap();
    let kept = run(UpdateMode::Replace);
    assert_eq!(kept.results[0].outcome, GameOutcome::NoChange(NoChangeReason::CustomTitle));
    assert_eq!(read().title.as_deref(), Some("My Hyrule"));
    assert_eq!(read().field_sources["title"], "manual");
    let reset = DetailsPatch { title: Some(String::new()), ..patch };
    edit::update_collection_game_details(&s.paths, &reset).unwrap();
    assert!(!read().field_sources.contains_key("title"));
    run(UpdateMode::Fill);
    assert_eq!(read().title.as_deref(), Some(CATALOG_NAME));
}

#[test]
fn the_title_can_be_picked_once_or_left_out_even_when_enabled() {
    let s = rom_setup();
    let mut ask = args("zelda", SCAN_NAME);
    let preview = s.svc.preview_game_metadata(&ask).unwrap();
    ask.field_picks = Some([("title".into(), "launchbox".into())].into());
    let saved = s.svc.apply_preview(&preview, &ask).unwrap();
    assert_eq!(saved.title.as_deref(), Some(CATALOG_NAME));
    let mut reset = saved;
    reset.title = Some(SCAN_NAME.into());
    reset.field_sources.shift_remove("title");
    store::upsert_game_metadata(&s.paths, reset).unwrap();
    heronite_data::settings::update_metadata(&s.paths, |m| m.use_rom_titles = true).unwrap();
    let preview = s.svc.preview_game_metadata(&args("zelda", SCAN_NAME)).unwrap();
    assert_eq!(preview.proposed.title.as_deref(), Some(CATALOG_NAME));
    ask.field_picks = Some([("title".into(), "keep".into())].into());
    let saved = s.svc.apply_preview(&preview, &ask).unwrap();
    assert_eq!(saved.title.as_deref(), Some(SCAN_NAME));
    let fields = bulk_fields().into_iter().filter(|f| f != "title").collect();
    s.svc.run_bulk_metadata(&BulkArgs::update(vec![zelda()], UpdateMode::Replace, Some(fields), None), &|_| {});
    let saved = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    assert_eq!(saved.title.as_deref(), Some(SCAN_NAME));
    assert!(!saved.field_sources.contains_key("title"));
}

#[test]
fn an_imported_heroic_title_override_is_also_a_manual_choice() {
    let s = rom_setup();
    write(&s.paths.game_overrides(), json!({"overrides": {"zelda": {"title": "My Hyrule"}}}));
    store::delete_game_metadata(&s.paths, "sideload", "zelda").unwrap();
    let job = BulkArgs::update(vec![zelda()], UpdateMode::Replace, Some(vec!["title".into()]), None);
    let p = s.svc.run_bulk_metadata(&job, &|_| {});
    assert_eq!(p.results[0].outcome, GameOutcome::NoChange(NoChangeReason::CustomTitle));
    assert!(s.svc.get_game_metadata("sideload", "zelda").unwrap().is_none());
    heronite_data::settings::update_metadata(&s.paths, |m| m.use_rom_titles = true).unwrap();
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 1);
    let saved = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    assert!(saved.title.is_none() && saved.description.is_some());
}

#[test]
fn fixing_a_match_updates_a_one_time_title_owned_by_that_source() {
    let s = rom_setup();
    let mut md = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    md.title = Some("Super Metroid".into());
    md.field_sources.insert("title".into(), "launchbox".into());
    store::upsert_game_metadata(&s.paths, md).unwrap();
    let pick = MatchPick { source: "launchbox".into(), id: "1318".into() };
    s.svc.resolve_review(&zelda(), &Resolution::UseMatch(vec![pick])).unwrap();
    let saved = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    assert_eq!(saved.title.as_deref(), Some(CATALOG_NAME));
}

#[test]
fn a_missing_catalogue_entry_does_not_touch_the_existing_title_or_fetch_state() {
    let s = rom_setup();
    let game = BulkItem { title: "Sky Garden Homebrew".into(), ..zelda() };
    write(&s.paths.sideload_library(), json!({"games": [{"runner": "sideload", "app_name": "zelda", "title": game.title}]}));
    write(
        &s.paths.local_meta(),
        json!({"games": {
            "zelda": {"appName":"zelda", "runner":"sideload", "title":game.title, "source":"emulator",
                "launchKind":"emulator", "platformId":"nintendo_super_nes", "roms":[{"path":"Sky Garden Homebrew.sfc"}]}
        }}),
    );
    let mut old = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    old.title = Some(game.title.clone());
    store::upsert_game_metadata(&s.paths, old.clone()).unwrap();
    let job = BulkArgs::update(vec![game], UpdateMode::Replace, Some(vec!["title".into()]), None);
    let p = s.svc.run_bulk_metadata(&job, &|_| {});
    assert_eq!(p.results[0].outcome, GameOutcome::NotFound);
    assert_eq!(json!(s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap()), json!(old));
}

#[test]
fn a_title_only_job_keeps_the_title_if_the_source_is_excluded_or_the_title_is_locked() {
    let s = rom_setup();
    let run = |sources| {
        let job = BulkArgs::update(vec![zelda()], UpdateMode::Replace, Some(vec!["title".into()]), sources);
        s.svc.run_bulk_metadata(&job, &|_| {})
    };
    let before = fs::read(s.paths.metadata()).unwrap();
    run(Some(vec!["store".into()]));
    assert_eq!(fs::read(s.paths.metadata()).unwrap(), before);
    let mut md = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    record::set_locked(&mut md, "title", true);
    store::upsert_game_metadata(&s.paths, md.clone()).unwrap();
    let kept = run(None);
    assert_eq!(kept.results[0].outcome, GameOutcome::NoChange(NoChangeReason::Locked));
    assert_eq!(json!(s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap()), json!(md));
}

fn loose_match() -> (Setup, BulkItem) {
    let s = rom_setup();
    let mut game = zelda();
    game.title = "Legend of Zelda - A Link".into();
    write(
        &s.paths.local_meta(),
        json!({"games": {
            "zelda": {"appName": "zelda", "runner": "sideload", "title": game.title, "source": "emulator",
                      "launchKind": "emulator", "platformId": "nintendo_super_nes", "roms": [{"path": format!("{}.sfc", game.title)}]}
        }}),
    );
    (s, game)
}

#[test]
fn a_loose_match_only_renames_the_game_after_confirmation() {
    let (s, game) = loose_match();
    let job = BulkArgs::update(vec![game.clone()], UpdateMode::Fill, Some(vec!["title".into()]), None);
    let p = s.svc.run_bulk_metadata(&job, &|_| {});
    assert!(matches!(p.results[0].outcome, GameOutcome::ToReview(_)), "{:?}", p.results);
    assert!(s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap().title.is_none());
    let pick = MatchPick { source: "launchbox".into(), id: "1318".into() };
    s.svc.resolve_review(&game, &Resolution::UseMatch(vec![pick])).unwrap();
    let saved = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    assert_eq!(saved.title.as_deref(), Some(CATALOG_NAME));
    assert!(record::source_match(&saved, "launchbox").unwrap().pinned);
    assert!(saved.description.is_none() && saved.cover_url.is_none() && saved.fetched_at.is_none());
    assert!(s.svc.review_queue().is_empty());
}

#[test]
fn the_local_name_does_not_confirm_a_guess_in_idle_or_full_updates() {
    let (s, game) = loose_match();
    heronite_data::settings::update_metadata(&s.paths, |m| m.use_rom_titles = true).unwrap();
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 0);
    let pending = s.svc.review_entry("sideload:zelda").unwrap();
    assert_eq!(pending.reason, ReviewReason::LoneGuess);
    assert_eq!(pending.hits.len(), 1);
    assert_eq!(pending.hits[0].source, "launchbox");
    let p = s.svc.run_bulk_metadata(&BulkArgs::fill_missing(vec![game.clone()]), &|_| {});
    assert_eq!(p.results[0].outcome, GameOutcome::ToReview(ReviewReason::LoneGuess));
    let read = || s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    assert!(read().title.is_none() && read().fetched_at.is_none());
    s.svc.resolve_review(&game, &Resolution::UseMatch(pending.choices()[0].picks())).unwrap();
    assert_eq!(read().title.as_deref(), Some(CATALOG_NAME));
    assert!(read().description.is_some());
}

#[test]
fn an_unrelated_partial_job_still_reviews_all_details_and_keeps_the_scan_name() {
    let (s, game) = loose_match();
    let job = BulkArgs::update(vec![game.clone()], UpdateMode::Refresh, Some(vec!["cover".into()]), Some(vec!["launchbox".into()]));
    let p = s.svc.run_bulk_metadata(&job, &|_| {});
    assert!(matches!(p.results[0].outcome, GameOutcome::ToReview(_)), "{:?}", p.results);
    let pending = s.svc.review_entry("sideload:zelda").unwrap();
    assert!(pending.only_fields.is_none());
    s.svc.resolve_review(&game, &Resolution::UseMatch(pending.choices()[0].picks())).unwrap();
    let saved = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    assert!(saved.title.is_none());
    assert!(saved.description.is_some() && saved.cover_url.is_some());
}

#[test]
fn a_title_request_preserves_pending_details_and_undo_restores_the_queue() {
    let (s, game) = loose_match();
    let full = BulkArgs::update(vec![game.clone()], UpdateMode::Refresh, None, Some(vec!["launchbox".into()]));
    s.svc.run_bulk_metadata(&full, &|_| {});
    let pending = || s.svc.review_entry("sideload:zelda").unwrap();
    let first = pending();
    let title_job = BulkArgs::update(vec![game], UpdateMode::Refresh, Some(vec!["title".into()]), None);
    s.svc.run_bulk_metadata(&title_job, &|_| {});
    let both = pending();
    let fields = both.only_fields.unwrap();
    assert!(fields.iter().any(|f| f == "title") && fields.iter().any(|f| f == "description"));
    assert_eq!(both.hits.len(), first.hits.len());
    assert_eq!(s.svc.undo_bulk_metadata().unwrap().unwrap().reviews, 1);
    assert_eq!(pending(), first);

    // A successful title lookup must not mark the pending details resolved.
    let mut md = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    let matched = SourceMatch { id: "1318".into(), pinned: true, ..Default::default() };
    record::set_source_match(&mut md, "launchbox", matched, None);
    store::upsert_game_metadata(&s.paths, md).unwrap();
    let p = s.svc.run_bulk_metadata(&title_job, &|_| {});
    assert_eq!(p.results[0].outcome, GameOutcome::Updated);
    assert_eq!(pending(), first);
}

#[test]
fn a_cover_job_cannot_discard_a_pending_title_request() {
    let (s, game) = loose_match();
    heronite_data::settings::update_metadata(&s.paths, |m| m.use_rom_titles = true).unwrap();
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 0);
    let queued = || s.svc.review_entry("sideload:zelda").unwrap();
    let initial = queued();
    let mut covers = BulkArgs::update(vec![game.clone()], UpdateMode::Refresh, Some(vec!["cover".into()]), Some(vec!["launchbox".into()]));
    let p = s.svc.run_bulk_metadata(&covers, &|_| {});
    assert!(matches!(p.results[0].outcome, GameOutcome::ToReview(_)));
    assert!(queued().only_fields.unwrap().iter().any(|f| f == "title"));
    covers.sources = None;
    let p = s.svc.run_bulk_metadata(&covers, &|_| {});
    assert!(matches!(p.results[0].outcome, GameOutcome::Updated | GameOutcome::NoChange(_)), "{:?}", p.results);
    assert_eq!(queued().hits, initial.hits);
    s.svc.resolve_review(&game, &Resolution::UseMatch(initial.choices()[0].picks())).unwrap();
    assert_eq!(s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap().title.as_deref(), Some(CATALOG_NAME));
}

#[test]
fn only_versions_on_the_same_system_get_tags_in_either_order() {
    for backwards in [false, true] {
        let s = rom_setup();
        let entry = |id: &str, name: &str, platform: &str, file: &str| {
            json!({
                "appName": id, "runner": "sideload", "title": name, "source": "emulator",
                "launchKind": "emulator", "platformId": platform,
                "roms": [{"name": name, "path": file}]
            })
        };
        write(
            &s.paths.local_meta(),
            json!({"games": {
                "us": entry("us", "Final Fantasy III", "nintendo_super_nes", "Final Fantasy III (USA).sfc"),
                "jp": entry("jp", "Final Fantasy VI", "nintendo_super_nes", "Final Fantasy VI (Japan) (Translated En).sfc"),
                "snes": entry("snes", "Chrono Trigger", "nintendo_super_nes", "Chrono Trigger (USA).sfc"),
                "ps": entry("ps", "Chrono Trigger", "sony_playstation", "Chrono Trigger (USA).cue")
            }}),
        );
        let mut games = vec![
            BulkItem { app_name: "us".into(), title: "Final Fantasy III".into(), ..zelda() },
            BulkItem { app_name: "jp".into(), title: "Final Fantasy VI".into(), ..zelda() },
            BulkItem { app_name: "snes".into(), title: "Chrono Trigger".into(), ..zelda() },
            BulkItem { app_name: "ps".into(), title: "Chrono Trigger".into(), ..zelda() },
        ];
        if backwards {
            games.reverse();
        }
        let job = BulkArgs::update(games, UpdateMode::Fill, Some(vec!["title".into()]), None);
        let p = s.svc.run_bulk_metadata(&job, &|_| {});
        assert!(p.results.iter().all(|r| r.outcome == GameOutcome::Updated), "{:?}", p.results);
        let name = |id| s.svc.get_game_metadata("sideload", id).unwrap().unwrap().title.unwrap();
        assert_eq!(name("us"), "Final Fantasy VI (USA)");
        assert_eq!(name("jp"), "Final Fantasy VI");
        assert_eq!(name("snes"), "Chrono Trigger");
        assert_eq!(name("ps"), "Chrono Trigger");
    }
}

#[test]
fn a_matching_name_is_attributed_once_and_still_gets_details_on_the_next_idle_pass() {
    let s = rom_setup();
    heronite_data::settings::update_metadata(&s.paths, |m| m.use_rom_titles = true).unwrap();
    write(&s.paths.sideload_library(), json!({"games": [{"runner":"sideload", "app_name":"zelda", "title":CATALOG_NAME}]}));
    let mut md = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    md.title = Some(CATALOG_NAME.into());
    store::upsert_game_metadata(&s.paths, md).unwrap();
    let job = BulkArgs::update(vec![zelda()], UpdateMode::Fill, Some(vec!["title".into()]), None);
    let missing = || s.svc.bulk_counts(&job.games).unwrap().missing_by_field.get("title").copied().unwrap_or_default();
    assert_eq!(missing(), 1);
    let p = s.svc.run_bulk_metadata(&job, &|_| {});
    assert_eq!(p.results[0].changes[0].source, "launchbox");
    assert_eq!(missing(), 0);
    let p = s.svc.run_bulk_metadata(&job, &|_| {});
    assert_eq!(p.results[0].outcome, GameOutcome::NoChange(NoChangeReason::NothingMissing));
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 1);
    assert!(s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap().description.is_some());
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 0);
}

#[test]
fn a_one_time_title_does_not_suppress_the_first_fill_of_an_unseeded_game() {
    let s = rom_setup();
    store::delete_game_metadata(&s.paths, "sideload", "zelda").unwrap();
    assert!(!s.svc.metadata_settings().use_rom_titles);
    let job = BulkArgs::update(vec![zelda()], UpdateMode::Fill, Some(vec!["title".into()]), None);
    let p = s.svc.run_bulk_metadata(&job, &|_| {});
    assert_eq!(p.results[0].outcome, GameOutcome::Updated);
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 1);
    let saved = s.svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    assert_eq!(saved.title.as_deref(), Some(CATALOG_NAME));
    assert!(saved.description.is_some() && saved.fetched_at.is_some());
    assert_eq!(s.svc.refresh_missing_collection_metadata().unwrap(), 0);
}

#[test]
fn a_mixed_job_does_not_report_an_ordinary_pc_title_as_a_rom_update() {
    let s = rom_setup();
    write(&s.paths.sideload_library(), json!({"games": [{"runner":"sideload", "app_name":"pc", "title":"A native game"}]}));
    let pc = BulkItem { app_name: "pc".into(), title: "A native game".into(), ..zelda() };
    let job = BulkArgs::update(vec![pc, zelda()], UpdateMode::Refresh, Some(vec!["title".into(), "description".into()]), None);
    let p = s.svc.run_bulk_metadata(&job, &|_| {});
    assert!(!p.results[0].changes.iter().any(|c| c.field == "title"));
    assert!(p.results[1].changes.iter().any(|c| c.field == "title"));
}

#[test]
fn an_edit_during_a_cover_download_survives_the_job_and_its_undo() {
    let s = rom_setup();
    let paths = s.paths.clone();
    let server = Server::start(move |r| {
        if !r.path().starts_with("/lbimages/") {
            return Resp::status(404);
        }
        let patch =
            DetailsPatch { app_name: "zelda".into(), runner: "sideload".into(), title: Some("My Hyrule".into()), ..Default::default() };
        edit::update_collection_game_details(&paths, &patch).unwrap();
        Resp::image(jpeg(600, 900))
    });
    let svc = MetadataService::with_endpoints(s.paths.clone(), server.endpoints());
    let path = s.paths.metadata_art_dir().join("sideload_zelda/cover.jpg");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"original").unwrap();
    let read = || svc.get_game_metadata("sideload", "zelda").unwrap().unwrap();
    let mut md = read();
    md.cover_url = Some("localart://metadata-art/sideload_zelda/cover.jpg".into());
    store::upsert_game_metadata(&s.paths, md).unwrap();
    let mut job = BulkArgs::update(vec![zelda()], UpdateMode::Refresh, Some(vec!["title".into(), "cover".into()]), None);
    job.download_images = Some(true);
    let p = svc.run_bulk_metadata(&job, &|_| {});
    assert_eq!(p.results[0].outcome, GameOutcome::Updated, "{:?}", p.results);
    assert_eq!(p.results[0].changes.iter().map(|c| c.field.as_str()).collect::<Vec<_>>(), ["cover"]);
    assert_eq!(read().title.as_deref(), Some("My Hyrule"));
    assert_eq!(fs::read(&path).unwrap(), jpeg(600, 900));
    svc.undo_bulk_metadata().unwrap().unwrap();
    assert_eq!(fs::read(path).unwrap(), b"original");
    assert_eq!(read().title.as_deref(), Some("My Hyrule"));
    assert_eq!(read().field_sources["title"], "manual");
}
