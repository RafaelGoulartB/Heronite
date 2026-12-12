//! Exercise the opt-in source through the same preview, bulk merge and
//! saved preferences used by the application.

use crate::common::{Req, Resp, Server};
use heronite_data::{json_store, paths::DataPaths};
use heronite_metadata::store_media::{shots::ShotsGame, MediaGame};
use heronite_metadata::*;
use indexmap::IndexMap;
use serde_json::json;

fn native_game(id: u64, name: &str, steam: &str, year: i32) -> Resp {
    Resp::json(json!({
        "id":id,"name":name,"platforms":[6],"release_dates":[{"y":year}],
        "external_games":[{"uid":steam,"external_game_source":{"id":1,"name":"Steam"}}]
    }))
}

fn respond(req: &Req) -> Resp {
    match req.path() {
        "/gamedb/buckets/f.json" => Resp::json(json!({
            "514":{"name":"F.E.A.R. 3"},
            "517":{"name":"F.E.A.R."},
            "518":{"name":"F.E.A.R. Extraction Point"},
            "519":{"name":"F.E.A.R. Perseus Mandate"},
            "520":{"name":"F.E.A.R. 2: Project Origin"},
            "202149":{"name":"F.E.A.R."},
            "999000":{"name":"F.I.S.T.: Forged in Shadow Torch"}
        })),
        "/gamedb/games/517.json" => Resp::json(json!({
            "id":517,"name":"F.E.A.R.","platforms":[6],
            "release_dates":[{"y":2005}],"collections":[{"name":"F.E.A.R."}],
            "external_games":[{"uid":"21090","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/games/518.json" => Resp::json(json!({
            "id":518,"name":"F.E.A.R. Extraction Point","platforms":[6],
            "release_dates":[{"y":2006}],"collections":[{"name":"F.E.A.R."}],
            "external_games":[{"uid":"21110","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/games/519.json" => Resp::json(json!({
            "id":519,"name":"F.E.A.R. Perseus Mandate","platforms":[6],
            "release_dates":[{"y":2007}],"collections":[{"name":"F.E.A.R."}],
            "external_games":[{"uid":"21120","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/games/514.json" => Resp::json(json!({
            "id":514,"name":"F.E.A.R. 3","platforms":[6],
            "release_dates":[{"y":2011}],
            "external_games":[{"uid":"21100","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/games/520.json" => Resp::json(json!({
            "id":520,"name":"F.E.A.R. 2: Project Origin","platforms":[6],
            "release_dates":[{"y":2009}],
            "external_games":[{"uid":"16450","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        // A hypothetical same-name PC record without any store ID. The real
        // duplicate is console-only; this stronger fixture prevents unsafe
        // title-only parent selection if the catalogue has a missing link.
        "/gamedb/games/202149.json" => Resp::json(json!({
            "id":202149,"name":"F.E.A.R.","platforms":[6],
            "release_dates":[{"y":2005}],"collections":[{"name":"Wrong parent"}]
        })),
        "/gamedb/buckets/he.json" => Resp::json(json!({"14523":{"name":"Helldivers"}})),
        "/gamedb/games/14523.json" => Resp::json(json!({
            "id":14523,"name":"Helldivers","platforms":[6],
            "release_dates":[{"y":2015}],"collections":[{"name":"Helldivers"}],
            "external_games":[{"uid":"394510","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/buckets/sp.json" => Resp::json(json!({"70680":{"name":"Spore: Creepy and Cute"}})),
        "/gamedb/games/70680.json" => Resp::json(json!({
            "id":70680,"name":"Spore: Creepy and Cute","platforms":[6],
            "release_dates":[{"y":2008}],"collections":[{"name":"Spore"}],
            "external_games":[{"uid":"17440","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/buckets/to.json" => Resp::json(json!({
            "5240":{"name":"Toy Story 3: The Video Game"},
            "912":{"name":"Tomb Raider"},
            "1164":{"name":"Tomb Raider"},
            "1158":{"name":"Tomb Raider: The Last Revelation"},
            "1157":{"name":"Tomb Raider III: Adventures of Lara Croft"},
            "197695":{"name":"Total War: Medieval II"}
        })),
        "/gamedb/games/912.json" => native_game(912, "Tomb Raider", "224960", 1996),
        "/gamedb/games/1164.json" => native_game(1164, "Tomb Raider", "203160", 2013),
        "/gamedb/games/1158.json" => native_game(1158, "Tomb Raider: The Last Revelation", "224980", 1999),
        "/gamedb/games/1157.json" => native_game(1157, "Tomb Raider III: Adventures of Lara Croft", "225320", 1998),
        "/gamedb/games/197695.json" => Resp::json(json!({"id":197695,"name":"Total War: Medieval II","platforms":[6]})),
        "/gamedb/buckets/me.json" => Resp::json(json!({"440":{"name":"Medieval II: Total War"}})),
        "/gamedb/games/440.json" => native_game(440, "Medieval II: Total War", "4700", 2006),
        "/gamedb/buckets/th.json" => Resp::json(json!({"1052":{"name":"The Lord of the Rings: War in the North"}})),
        "/gamedb/games/1052.json" => native_game(1052, "The Lord of the Rings: War in the North", "32800", 2011),
        "/gamedb/buckets/ri.json" => Resp::json(json!({"3173":{"name":"Risk of Rain"}})),
        "/gamedb/games/3173.json" => native_game(3173, "Risk of Rain", "248820", 2013),
        "/gamedb/games/5240.json" => Resp::json(json!({
            "id":5240,"name":"Toy Story 3: The Video Game","platforms":[6],
            "release_dates":[{"y":2010}],"collections":[{"name":"Toy Story"}],
            "external_games":[{"uid":"300820","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/buckets/ni.json" => Resp::json(json!({"62002":{"name":"Nickelodeon Test Racers"}})),
        "/gamedb/games/62002.json" => Resp::json(json!({
            "id":62002,"name":"Nickelodeon Test Racers","platforms":[6],
            "release_dates":[{"y":2021}],"collections":[{"name":"Test Racers"}],
            "external_games":[{"uid":"555101","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/buckets/as.json" => Resp::json(json!({
            "126":{"name":"Assassin's Creed III"},
            "127":{"name":"Assassin's Creed II"},
            "221822":{"name":"Assassin's Creed II"}
        })),
        "/gamedb/games/127.json" => Resp::json(json!({
            "id":127,"name":"Assassin's Creed II","platforms":[6],
            "release_dates":[{"y":2009}],
            "collections":[{"name":"Assassin's Creed"}],
            "external_games":[{"uid":"33230","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/games/221822.json" => Resp::json(json!({
            "id":221822,"name":"Assassin's Creed II","platforms":[6],
            "collections":[{"name":"Different edition"}],
            "external_games":[{"uid":"99999","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/games/126.json" => Resp::json(json!({
            "id":126,"name":"Assassin's Creed III","platforms":[6],
            "release_dates":[{"y":2012}],
            "external_games":[{"uid":"208480","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/buckets/du.json" => Resp::json(json!({"956":{"name":"Duke Nukem II"}})),
        "/gamedb/games/956.json" => Resp::json(json!({
            "id":956,"name":"Duke Nukem II","platforms":[6],
            "release_dates":[{"y":1993}],"collections":[{"name":"Duke Nukem"}],
            "external_games":[{"uid":"240180","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/buckets/de.json" => Resp::json(json!({
            "40":{"name":"Deus Ex"},"41":{"name":"Deus Ex"},
            "37":{"name":"Dead Space"},"159119":{"name":"Dead Space"}
        })),
        "/gamedb/games/37.json" => native_game(37, "Dead Space", "17470", 2008),
        "/gamedb/games/159119.json" => native_game(159119, "Dead Space", "1693980", 2023),
        "/gamedb/games/40.json" => Resp::json(json!({
            "id":40,"name":"Deus Ex","first_release_date":1500000000,"platforms":[6],
            "collections":[{"id":2,"name":"Wrong series"}],
            "external_games":[{"uid":"999999","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/games/41.json" => Resp::json(json!({
            "id":41,"name":"Deus Ex","release_dates":[{"date":961718400,"y":2000,"platform":6}],
            "summary":"An experimental metadata description.","storyline":"An alternate storyline.",
            "url":"https://www.igdb.com/games/deus-ex",
            "aggregated_rating":76.8,"rating":90.0,
            "involved_companies":[{"company":{"name":"Ion Storm"},"developer":true},
                                  {"company":{"name":"Eidos"},"developer":false}],
            "genres":[{"id":5,"name":"Shooter"}],"themes":[{"id":18,"name":"Science fiction"}],
            "game_modes":[{"id":1,"name":"Single player"}],"platforms":[6,3],
            "age_ratings":[{"organization":{"id":1,"name":"ESRB"},"rating_category":{"id":4,"rating":"M"}}],
            "cover":{"url":"//images.igdb.com/igdb/image/upload/t_thumb/co123.jpg"},
            "artworks":[{"url":"//images.igdb.com/igdb/image/upload/t_thumb/ar123.jpg"}],
            "screenshots":[{"url":"//images.igdb.com/igdb/image/upload/t_thumb/sc123.jpg"}],
            "collections":[{"id":1,"name":"Deus Ex"}],
            "franchises":[{"id":2,"name":"Broad franchise"}],
            "external_games":[{"uid":"6910","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        "/gamedb/games/44.json" => Resp::json(json!({
            "id":44,"name":"Deus Ex","platforms":[6],"summary":"A record missing its native ID."
        })),
        "/gamedb/platforms/all.json" => Resp::json(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"},"3":{"id":3,"name":"Linux"}})),
        "/gamedb/buckets/un.json" => Resp::json(json!({})),
        "/gamedb/buckets/po.json" => Resp::json(json!({"43":{"name":"Portal"}})),
        "/gamedb/games/43.json" => Resp::json(json!({
            "id":43,"name":"Portal","platforms":[6],"summary":"A puzzle game.",
            "release_dates":[{"y":2007}],"collections":[{"name":"Portal"}]
        })),
        "/gamedb/buckets/su.json" => Resp::json(json!({"42":{"name":"Supreme Commander"}})),
        "/gamedb/games/42.json" => Resp::json(json!({
            "id":42,"name":"Supreme Commander","platforms":[6],
            "franchises":[{"id":3,"name":"Supreme Commander"}],
            "external_games":[{"uid":"9350","external_game_source":{"id":1,"name":"Steam"}}]
        })),
        _ => Resp::status(404),
    }
}

fn args(id: &str, title: &str) -> MetadataApplyArgs {
    MetadataApplyArgs {
        app_name: format!("steam_{id}"),
        runner: "sideload".into(),
        steam_app_id: Some(id.into()),
        title: title.into(),
        only_sources: Some(vec!["gamedb".into()]),
        only_fields: Some(vec!["series".into(), "releaseDate".into()]),
        overwrite_existing: Some(true),
        preserve_manual: Some(true),
        download_images: Some(false),
        ..Default::default()
    }
}

#[test]
fn opt_in_exact_id_and_manual_fields_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let a = args("6910", "Deus Ex");
    assert!(svc.preview_game_metadata(&a).unwrap().candidates.is_empty());
    assert_eq!(server.count(|_| true), 0);
    svc.set_source_enabled("gamedb", true).unwrap();
    let md = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(md.series.as_deref(), Some("Deus Ex"));
    assert_eq!(md.release_date.as_deref(), Some("2000-06-23"));
    assert_eq!(md.field_sources["series"], "gamedb");
    let count = server.count(|_| true);
    let restarted = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    let preview = restarted.preview_game_metadata(&a).unwrap();
    assert_eq!(preview.proposed.series.as_deref(), Some("Deus Ex"));
    assert_eq!(server.count(|_| true), count);
    json_store::write(
        &paths.metadata(),
        &json!({"games":{"sideload:steam_6910":{
            "appName":"steam_6910","runner":"sideload","series":"My series","releaseDate":"1999",
            "fieldSources":{"series":"manual","releaseDate":"manual"}
        }}}),
    )
    .unwrap();
    let preview = restarted.preview_game_metadata(&a).unwrap();
    assert_eq!(preview.proposed.series.as_deref(), Some("My series"));
    assert_eq!(preview.proposed.release_date.as_deref(), Some("1999"));
    let mut link = args("6910", "Unrelated mod");
    link.app_name = "unrelated-mod".into();
    assert!(restarted.preview_game_metadata(&link).unwrap().candidates.is_empty());
    assert_eq!(server.count(|r| r.path().starts_with("/gamedb/games/")), 2, "a linked Steam ID alone is not identity");
}

#[test]
fn franchise_only_requires_a_deliberate_pick() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let mut a = args("9350", "Supreme Commander");
    let preview = svc.preview_game_metadata(&a).unwrap();
    let candidate = preview.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert!(candidate.series_needs_review);
    assert!(preview.proposed.series.is_none());
    a.field_picks = Some(IndexMap::from([("series".into(), "gamedb".into())]));
    let md = svc.apply_preview(&preview, &a).unwrap();
    assert_eq!(md.series.as_deref(), Some("Supreme Commander"));
    assert_eq!(md.field_sources["series"], "gamedb");
}

#[test]
fn full_metadata_and_screenshots_without_igdb_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let mut a = args("6910", "Deus Ex");
    a.only_fields = None;
    let preview = svc.preview_game_metadata(&a).unwrap();
    let state = preview.sources.iter().find(|s| s.source == "gamedb").unwrap();
    let SourceAnswer::Found { hit, .. } = &state.answer else { panic!("expected GameDB match") };
    assert_eq!(hit.thumb_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_cover_small/co123.jpg"));
    let md = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(md.description.as_deref(), Some("An experimental metadata description."));
    assert_eq!(md.developers, ["Ion Storm"]);
    // An involved company without a publisher flag is not necessarily a publisher.
    assert!(md.publishers.is_empty());
    assert_eq!(md.genres, ["Shooter"]);
    assert_eq!(md.themes, ["Science fiction"]);
    assert_eq!(md.game_modes, ["Single player"]);
    assert!(md.platforms.iter().any(|p| p == "PC (Microsoft Windows)"));
    assert!(md.platforms.iter().any(|p| p == "Linux"));
    assert_eq!(md.release_date.as_deref(), Some("2000-06-23"));
    assert_eq!(md.series.as_deref(), Some("Deus Ex"));
    assert_eq!(md.critic_score.map(|s| s.get()), Some(77.0));
    assert_eq!(md.age_ratings.len(), 1);
    assert_eq!(md.age_ratings[0].rating, "M");
    assert_eq!(md.cover_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_original/co123.jpg"));
    assert_eq!(md.hero_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_original/ar123.jpg"));
    assert!(md.websites.iter().any(|u| u == "https://www.igdb.com/games/deus-ex"));
    assert_eq!(md.field_sources["description"], "gamedb");
    assert_eq!(md.field_sources["ageRatings"], "gamedb");
    assert!(md.igdb_id.is_none(), "GameDB must not create an official IGDB link");
    assert_eq!(heronite_metadata::record::source_match(&md, "gamedb").unwrap().id, "41");

    let count = server.count(|r| r.path() == "/gamedb/games/41.json");
    let game = MediaGame { others: ShotsGame { gamedb_id: Some(41), ..Default::default() }, screenshots: true, ..Default::default() };
    let media = svc.store_media(&dir.path().join("media"), &game).into_option().unwrap().1;
    assert_eq!(media.source, "gamedb");
    assert_eq!(media.screenshots.len(), 1);
    assert_eq!(media.screenshots[0].thumb, "https://images.igdb.com/igdb/image/upload/t_screenshot_med/sc123.jpg");
    assert_eq!(media.screenshots[0].full, "https://images.igdb.com/igdb/image/upload/t_1080p/sc123.jpg");
    assert_eq!(server.count(|r| r.path() == "/gamedb/games/41.json"), count, "reuse the cached detail record");
    svc.set_source_field_enabled("gamedb", "storeMedia", false).unwrap();
    assert!(svc.store_media(&dir.path().join("media"), &game).into_option().is_none());
}

#[test]
fn unlinking_gamedb_preserves_fields_and_igdb_but_disables_lookup_and_media() {
    use heronite_metadata::record;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    json_store::write(
        &paths.metadata(),
        &json!({"games":{"sideload:steam_6910":{
            "appName":"steam_6910","runner":"sideload","igdbId":41
        }}}),
    )
    .unwrap();
    let mut a = args("6910", "Deus Ex");
    a.only_fields = None;
    let md = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(md.igdb_id.map(|id| id.get()), Some(41.0));
    assert_eq!(record::source_match(&md, "gamedb").unwrap().id, "41");
    let count = server.count(|_| true);

    // The dialog's preview leaves the source out even before saving the unlink.
    a.unlinks = Some(vec!["gamedb".into()]);
    assert!(svc.preview_game_metadata(&a).unwrap().candidates.is_empty());
    let md = svc.unlink_sources(&a.runner, &a.app_name, &["gamedb".into()]).unwrap().unwrap();
    assert!(record::is_not_on(&md, "gamedb"));
    assert!(record::source_match(&md, "gamedb").is_none());
    assert_eq!(md.igdb_id.map(|id| id.get()), Some(41.0));
    assert_eq!(md.series.as_deref(), Some("Deus Ex"));
    assert_eq!(md.field_sources["series"], "gamedb");

    // A surviving official id must not bring back GameDB or its screenshots.
    a.unlinks = None;
    assert!(svc.preview_game_metadata(&a).unwrap().candidates.is_empty());
    let game = MediaGame {
        others: ShotsGame { igdb_id: Some(41), gamedb_id: Some(41), ..Default::default() },
        screenshots: true,
        not_on: record::not_on(&md),
        ..Default::default()
    };
    svc.set_source_enabled("igdb", false).unwrap();
    assert!(svc.store_media(&dir.path().join("media"), &game).into_option().is_none());
    assert_eq!(server.count(|_| true), count);

    // Only a deliberate pin relinks it. A locked series field keeps its
    // provenance even when cleared; unlocking and clearing makes it manual.
    a.pins = Some(IndexMap::from([("gamedb".into(), Some("41".into()))]));
    let preview = svc.preview_game_metadata(&a).unwrap();
    let md = svc.apply_preview(&preview, &a).unwrap();
    assert!(!record::is_not_on(&md, "gamedb"));
    assert!(record::source_match(&md, "gamedb").unwrap().pinned);
    svc.set_field_locks(&a.runner, &a.app_name, &IndexMap::from([("series".into(), true)])).unwrap();
    let md = svc.clear_fields(&a.runner, &a.app_name, &["series".into()]).unwrap().unwrap();
    assert_eq!(md.series.as_deref(), Some("Deus Ex"));
    assert_eq!(md.field_sources["series"], "gamedb");
    svc.set_field_locks(&a.runner, &a.app_name, &IndexMap::from([("series".into(), false)])).unwrap();
    let md = svc.clear_fields(&a.runner, &a.app_name, &["series".into()]).unwrap().unwrap();
    assert!(md.series.is_none());
    assert_eq!(md.field_sources["series"], "manual");
}

#[test]
fn explicitly_unlinked_igdb_id_cannot_vouch_for_gamedb() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let mut a = MetadataApplyArgs {
        app_name: "unrelated".into(),
        runner: "legendary".into(),
        title: "Unrelated".into(),
        igdb_id: Some(41),
        only_sources: Some(vec!["gamedb".into()]),
        only_fields: Some(vec!["description".into()]),
        ..Default::default()
    };
    let preview = svc.preview_game_metadata(&a).unwrap();
    assert_eq!(preview.candidates[0].matched_by, Some(MatchedBy::SourceId));
    a.unlinks = Some(vec!["igdb".into()]);
    assert!(svc.preview_game_metadata(&a).unwrap().candidates.is_empty());
}

#[test]
fn exact_pc_title_fallback_and_identity_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let mut a = MetadataApplyArgs {
        app_name: "epic-artifact".into(),
        runner: "legendary".into(),
        title: "Portal".into(),
        only_sources: Some(vec!["gamedb".into()]),
        only_fields: Some(vec!["description".into(), "releaseDate".into()]),
        ..Default::default()
    };
    let md = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(md.description.as_deref(), Some("A puzzle game."));
    assert_eq!(md.release_date.as_deref(), Some("2007"));
    assert_eq!(md.field_sources["description"], "gamedb");
    assert!(md.igdb_id.is_none() && md.steam_app_id.is_none());
    a.title = "Deus Ex".into();
    a.app_name = "epic-another".into();
    let p = svc.preview_game_metadata(&a).unwrap();
    assert!(p.proposed.description.is_none(), "same-name games without a distinguishing ID/year must not be silently assigned");
    let wrong_id = args("6911", "Deus Ex");
    let p = svc.preview_game_metadata(&wrong_id).unwrap();
    assert!(p.proposed.series.is_none(), "contradictory Steam IDs are not silently assigned");
    let search = svc.search_sources("Deus Ex", Some(&["gamedb".into()]));
    let ids: Vec<_> = search.choices.iter().flat_map(|c| &c.hits).filter_map(|h| h.id.as_deref()).collect();
    assert!(ids.contains(&"40") && ids.contains(&"41"), "manual search offers both editions");
    let hit = search.choices.iter().flat_map(|c| &c.hits).find(|h| h.id.as_deref() == Some("41")).unwrap();
    assert_eq!(hit.thumb_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_cover_small/co123.jpg"));
    a.pins = Some(IndexMap::from([("gamedb".into(), Some("41".into()))]));
    let pinned = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(pinned.description.as_deref(), Some("An experimental metadata description."));
    assert!(heronite_metadata::record::source_match(&pinned, "gamedb").unwrap().pinned);
}

#[test]
fn gog_identity_beats_same_name_editions_while_epic_requires_distinguishing_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(|req| match req.path() {
        "/gamedb/buckets/st.json" => Resp::json(json!({
            "101":{"name":"Store Audit Game"}, "102":{"name":"Store Audit Game"}, "103":{"name":"Store Audit Game"}
        })),
        "/gamedb/games/101.json" => Resp::json(json!({
            "id":101,"name":"Store Audit Game","platforms":[6],"release_dates":[{"y":2002}],
            "summary":"Original edition","external_games":[{"uid":"100000001","external_game_source":{"id":5}}]
        })),
        "/gamedb/games/102.json" => Resp::json(json!({
            "id":102,"name":"Store Audit Game","platforms":[6],"release_dates":[{"y":2018}],
            "summary":"Later edition","external_games":[{"uid":"100000002","external_game_source":{"id":5}}]
        })),
        "/gamedb/games/103.json" => Resp::json(json!({
            "id":103,"name":"Store Audit Game","platforms":[6],"release_dates":[{"y":2024}],
            "summary":"Unlinked edition","external_games":[{"uid":"some-offer-id","external_game_source":{"id":26}}]
        })),
        "/gamedb/platforms/all.json" => Resp::json(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"}})),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let game = |runner: &str, id: &str| MetadataApplyArgs {
        app_name: id.into(),
        runner: runner.into(),
        title: "Store Audit Game".into(),
        only_sources: Some(vec!["gamedb".into()]),
        only_fields: Some(vec!["description".into(), "releaseDate".into()]),
        download_images: Some(false),
        ..Default::default()
    };
    for (id, record, year) in [("100000001", "101", "2002"), ("100000002", "102", "2018")] {
        let p = svc.preview_game_metadata(&game("gog", id)).unwrap();
        let c = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
        assert_eq!(c.match_id.as_deref(), Some(record));
        assert_eq!(c.matched_by, Some(MatchedBy::Game));
        assert_eq!(p.proposed.release_date.as_deref(), Some(year));
    }
    // A cold shared title bucket needs one bucket and the three candidate
    // records once, even for two distinct native store IDs.
    assert_eq!(server.count(|r| r.path() == "/gamedb/buckets/st.json"), 1);
    assert_eq!(server.count(|r| r.path().starts_with("/gamedb/games/")), 3);
    let count = server.count(|_| true);
    let restarted = MetadataService::with_endpoints(paths, server.endpoints());
    let p = restarted.preview_game_metadata(&game("gog", "100000002")).unwrap();
    assert_eq!(p.proposed.release_date.as_deref(), Some("2018"));
    assert_eq!(server.count(|_| true), count, "a warm restart reuses disk decisions and details");
    let p = restarted.preview_game_metadata(&game("gog", "100000003")).unwrap();
    assert!(p.proposed.description.is_none(), "do not choose the unlinked edition when native IDs contradict");
    let mut epic = game("legendary", "opaque-artifact-name");
    let p = restarted.preview_game_metadata(&epic).unwrap();
    assert!(p.proposed.description.is_none(), "an opaque Epic artifact is not a native GameDB offer ID");
    epic.igdb_id = Some(103);
    let p = restarted.preview_game_metadata(&epic).unwrap();
    assert_eq!(p.proposed.description.as_deref(), Some("Unlinked edition"));
}

#[test]
fn localized_title_is_resolved_by_native_id_and_can_be_searched_manually() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let encoded: String = url::form_urlencoded::byte_serialize("포털".as_bytes()).collect();
    let locale_path = format!("/gamedb/buckets/localized/ko-kr/{encoded}.json");
    let expected_path = locale_path.clone();
    let server = Server::start(move |req| match req.path() {
        path if path == expected_path => Resp::json(json!({"71":{"name":"포털"}})),
        "/gamedb/games/71.json" => native_game(71, "Portal", "400", 2007),
        "/gamedb/platforms/all.json" => Resp::json(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"}})),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths, server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let p = svc.preview_game_metadata(&args("400", "포털")).unwrap();
    let c = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(c.match_id.as_deref(), Some("71"));
    assert_eq!(c.matched_by, Some(MatchedBy::SteamId));
    assert_eq!(p.proposed.release_date.as_deref(), Some("2007"));
    assert_eq!(server.count(|r| r.path() == locale_path), 1);
    let search = svc.search_sources("포털", Some(&["gamedb".into()]));
    let hit = search.choices.iter().flat_map(|c| &c.hits).find(|h| h.id.as_deref() == Some("71")).unwrap();
    assert_eq!(hit.title.as_deref(), Some("Portal"));
    assert_eq!(hit.alt_title.as_deref(), Some("포털"));
    assert_eq!(hit.matched_by, None, "an explicit search result awaits selection");
    let p = svc.preview_game_metadata(&args("401", "포털")).unwrap();
    assert!(p.proposed.release_date.is_none(), "a localized spelling is not identity proof");
}

#[test]
fn unavailable_localized_search_does_not_discard_canonical_results() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|req| match req.path() {
        "/gamedb/buckets/da.json" => Resp::json(json!({"501":{"name":"Dark Quest"}})),
        "/gamedb/games/501.json" => native_game(501, "Dark Quest", "10001", 2017),
        path if path.starts_with("/gamedb/buckets/localized/") => Resp::status(503),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let search = svc.search_sources("Dark Quest", Some(&["gamedb".into()]));
    assert!(search.choices.iter().flat_map(|c| &c.hits).any(|h| h.id.as_deref() == Some("501")));
    assert!(server.count(|r| r.path().starts_with("/gamedb/buckets/localized/")) > 0);
}

#[test]
fn age_backfill_uses_existing_gamedb_match_without_keys() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    svc.set_source_enabled("igdb", false).unwrap();
    svc.set_source_enabled("steam", false).unwrap();
    json_store::write(
        &paths.metadata(),
        &json!({"games":{"sideload:steam_6910":{
            "appName":"steam_6910","runner":"sideload","description":"Existing text",
            "sourceMatches":{"gamedb":{"id":"41","matchedBy":"steamId"}}
        }}}),
    )
    .unwrap();
    assert_eq!(svc.fill_missing_age_ratings_while(&|| false).unwrap(), 1);
    let md = svc.get_game_metadata("sideload", "steam_6910").unwrap().unwrap();
    assert_eq!(md.description.as_deref(), Some("Existing text"));
    assert_eq!(md.age_ratings[0].rating, "M");
    assert_eq!(md.field_sources["ageRatings"], "gamedb");
    assert_eq!(svc.fill_missing_age_ratings_while(&|| false).unwrap(), 0);
}

#[test]
fn full_bulk_refresh_preserves_manual_description() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    json_store::write(
        &paths.metadata(),
        &json!({"games":{"sideload:steam_6910":{
            "appName":"steam_6910","runner":"sideload","description":"My description",
            "fieldSources":{"description":"manual"}
        }}}),
    )
    .unwrap();
    let bulk = BulkArgs {
        download_images: Some(false),
        ..BulkArgs::update(
            vec![BulkItem {
                app_name: "steam_6910".into(),
                runner: "sideload".into(),
                title: "Deus Ex".into(),
                steam_app_id: Some("6910".into()),
            }],
            UpdateMode::Refresh,
            None,
            Some(vec!["gamedb".into()]),
        )
    };
    let done = svc.run_bulk_metadata(&bulk, &|_| {});
    assert_eq!(done.updated, 1);
    let md = svc.get_game_metadata("sideload", "steam_6910").unwrap().unwrap();
    assert_eq!(md.description.as_deref(), Some("My description"));
    assert_eq!(md.field_sources["description"], "manual");
    assert_eq!(md.field_sources["cover"], "gamedb");
    assert_eq!(md.field_sources["ageRatings"], "gamedb");
}

#[test]
fn native_identity_outweighs_an_incomplete_old_igdb_match() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let mut a = args("6910", "Deus Ex");
    a.igdb_id = Some(44);
    let preview = svc.preview_game_metadata(&a).unwrap();
    let candidate = preview.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(candidate.match_id.as_deref(), Some("41"));
    assert_eq!(candidate.matched_by, Some(MatchedBy::SteamId));
}

#[test]
fn numeral_variant_resolves_verified_native_id() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let a = args("33230", "Assassin's Creed 2");
    let preview = svc.preview_game_metadata(&a).unwrap();
    let candidate = preview.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(candidate.match_id.as_deref(), Some("127"));
    assert_eq!(candidate.matched_by, Some(MatchedBy::SteamId));
    assert_eq!(preview.proposed.series.as_deref(), Some("Assassin's Creed"));
    assert_eq!(preview.proposed.release_date.as_deref(), Some("2009"));
    // Matching the Arabic spelling must not search a different sequel.
    assert_eq!(server.count(|r| r.path() == "/gamedb/games/126.json"), 0);
    let wrong = svc.preview_game_metadata(&args("33231", "Assassin's Creed 2")).unwrap();
    assert!(wrong.proposed.series.is_none());
    let mut non_steam = a.clone();
    non_steam.app_name = "unidentified-epic-game".into();
    non_steam.runner = "legendary".into();
    non_steam.steam_app_id = None;
    let ambiguous = svc.preview_game_metadata(&non_steam).unwrap();
    assert!(ambiguous.proposed.series.is_none(), "ambiguous title-only edition is not accepted");
    let search = svc.search_sources("Assassin's Creed 2", Some(&["gamedb".into()]));
    assert!(search.choices.iter().flat_map(|c| &c.hits).any(|h| h.id.as_deref() == Some("127")));
}

#[test]
fn unique_numeral_alias_without_native_identity_is_review_only() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let mut a = args("240180", "Duke Nukem 2");
    let verified = svc.preview_game_metadata(&a).unwrap();
    assert_eq!(verified.proposed.series.as_deref(), Some("Duke Nukem"));
    a.app_name = "local-duke".into();
    a.steam_app_id = None;
    let unverified = svc.preview_game_metadata(&a).unwrap();
    let candidate = unverified.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(candidate.matched_by, Some(MatchedBy::FuzzyTitle));
    assert!(unverified.proposed.series.is_none());
    assert!(unverified.review.is_some());
}

#[test]
fn identically_named_steam_entries_keep_their_expansion_identity() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    for (steam, gamedb, year) in [("21090", "517", "2005"), ("21110", "518", "2006"), ("21120", "519", "2007")] {
        let p = svc.preview_game_metadata(&args(steam, "F.E.A.R.")).unwrap();
        let candidate = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
        assert_eq!(candidate.match_id.as_deref(), Some(gamedb));
        assert_eq!(candidate.matched_by, Some(MatchedBy::SteamId));
        assert_eq!(p.proposed.release_date.as_deref(), Some(year));
        assert_eq!(p.proposed.series.as_deref(), Some("F.E.A.R."));
    }
    // Neither the actual base game's conflicting ID nor a duplicate without
    // an ID is proof that this other Steam product is the base game.
    let wrong = svc.preview_game_metadata(&args("21199", "F.E.A.R.")).unwrap();
    assert!(wrong.proposed.series.is_none());
    assert_eq!(server.count(|r| r.path() == "/gamedb/games/999000.json"), 0, "other dotted acronyms are unrelated");
    let p = svc.preview_game_metadata(&args("21110", "FEAR Extraction Point")).unwrap();
    assert_eq!(p.proposed.release_date.as_deref(), Some("2006"));
}

#[test]
fn native_id_confirms_brand_punctuation_and_distribution_title_variants() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    for (steam, title, id) in [
        ("394510", "HELLDIVERS™ Dive Harder Edition", "14523"),
        ("17440", "SPORE™ Creepy & Cute Parts Pack", "70680"),
        ("300820", "Disney™•Pixar Toy Story 3: The Video Game", "5240"),
        ("555101", "Test Racers", "62002"),
    ] {
        let p = svc.preview_game_metadata(&args(steam, title)).unwrap();
        let candidate = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
        assert_eq!(candidate.match_id.as_deref(), Some(id), "{title}");
        assert_eq!(candidate.matched_by, Some(MatchedBy::SteamId));
    }
    let mut a = args("300820", "Disney™•Pixar Toy Story 3: The Video Game");
    a.app_name = "unknown-local".into();
    a.steam_app_id = None;
    let p = svc.preview_game_metadata(&a).unwrap();
    assert!(p.proposed.series.is_none(), "a brand-free alias does not establish a match");
}

#[test]
fn cached_steam_store_title_is_used_without_querying_steam_again() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    json_store::write(
        &paths.steam_details("21110", "english"),
        &json!({
            "steamAppId":"21110", "language":"english", "name":"F.E.A.R.: Extraction Point"
        }),
    )
    .unwrap();
    let preview = svc.preview_game_metadata(&args("21110", "F.E.A.R.")).unwrap();
    let candidate = preview.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(candidate.match_id.as_deref(), Some("518"));
    assert!(matches!(candidate.matched_by, Some(MatchedBy::SteamId)));
    assert_eq!(server.count(|r| r.path().starts_with("/steam")), 0);
    assert_eq!(
        server.count(|r| r.path() == "/gamedb/games/519.json" || r.path() == "/gamedb/games/520.json"),
        0,
        "authoritative cached title avoids searching sibling expansions"
    );
}

#[test]
fn native_id_disambiguates_articles_years_ordinals_and_subtitle_order() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    for (steam, title, id, year) in [
        ("17470", "Dead Space (2008)", "37", "2008"),
        ("248820", "Risk of Rain (2013)", "3173", "2013"),
        ("32800", "Lord of the Rings: War in the North", "1052", "2011"),
        ("224960", "Tomb Raider I (1996)", "912", "1996"),
        ("225320", "Tomb Raider III (1998)", "1157", "1998"),
        ("224980", "Tomb Raider IV: The Last Revelation (1999)", "1158", "1999"),
        ("4700", "Total War: MEDIEVAL II – Definitive Edition", "440", "2006"),
    ] {
        let p = svc.preview_game_metadata(&args(steam, title)).unwrap();
        let candidate = p.candidates.iter().find(|c| c.source == "gamedb").unwrap_or_else(|| panic!("no match: {title}"));
        assert_eq!(candidate.match_id.as_deref(), Some(id), "{title}");
        assert_eq!(candidate.matched_by, Some(MatchedBy::SteamId));
        assert_eq!(p.proposed.release_date.as_deref(), Some(year));
    }
    let mut a = args("17470", "Dead Space (2008)");
    a.app_name = "unidentified-local".into();
    a.steam_app_id = None;
    let p = svc.preview_game_metadata(&a).unwrap();
    assert!(p.proposed.release_date.is_none(), "do not choose between identical original/remake names without proof");
}

// These names and native IDs were found during the real-library audit.
// The wire responses are small, independent regression fixtures, not copies
// of the published catalogue records.
#[test]
fn verified_store_ids_recover_numbered_remasters_and_episode_names() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|req| match req.path() {
        "/gamedb/buckets/to.json" => Resp::json(json!({
            "912":{"name":"Tomb Raider"},
            "1164":{"name":"Tomb Raider"},
            "1159":{"name":"Tomb Raider: The Angel of Darkness"},
            "266683":{"name":"Tomb Raider I•II•III Remastered"},
            "319480":{"name":"Tomb Raider IV•V•VI Remastered"}
        })),
        "/gamedb/games/912.json" => native_game(912, "Tomb Raider", "224960", 1996),
        "/gamedb/games/1164.json" => native_game(1164, "Tomb Raider", "203160", 2013),
        "/gamedb/games/1159.json" => native_game(1159, "Tomb Raider: The Angel of Darkness", "225020", 2003),
        "/gamedb/games/266683.json" => native_game(266683, "Tomb Raider I•II•III Remastered", "2478970", 2024),
        "/gamedb/games/319480.json" => native_game(319480, "Tomb Raider IV•V•VI Remastered", "2525380", 2025),
        "/gamedb/buckets/st.json" => Resp::json(json!({
            "28984":{"name":"Strong Bad's Cool Game for Attractive People Episode 1: Homestar Ruiner"},
            "50176":{"name":"Strong Bad's Cool Game for Attractive People Episode 2: Strong Badia the Free"},
            "50175":{"name":"Strong Bad's Cool Game for Attractive People Episode 3: Baddest of the Bands"},
            "81242":{"name":"Strong Bad's Cool Game for Attractive People Episode 4: Dangeresque 3 - The Criminal Projective"},
            "50173":{"name":"Strong Bad's Cool Game for Attractive People Episode 5: 8-Bit is Enough"}
        })),
        "/gamedb/games/28984.json" => {
            native_game(28984, "Strong Bad's Cool Game for Attractive People Episode 1: Homestar Ruiner", "8340", 2008)
        }
        "/gamedb/games/50176.json" => {
            native_game(50176, "Strong Bad's Cool Game for Attractive People Episode 2: Strong Badia the Free", "8350", 2008)
        }
        "/gamedb/games/50175.json" => {
            native_game(50175, "Strong Bad's Cool Game for Attractive People Episode 3: Baddest of the Bands", "8360", 2008)
        }
        "/gamedb/games/81242.json" => native_game(
            81242,
            "Strong Bad's Cool Game for Attractive People Episode 4: Dangeresque 3 - The Criminal Projective",
            "8370",
            2008,
        ),
        "/gamedb/games/50173.json" => {
            native_game(50173, "Strong Bad's Cool Game for Attractive People Episode 5: 8-Bit is Enough", "8380", 2008)
        }
        "/gamedb/buckets/wa.json" => Resp::json(json!({
            "28981":{"name":"Warhammer 40,000: Dawn of War - Game of the Year Edition"},
            "466":{"name":"Warhammer 40,000: Dawn of War II"}
        })),
        "/gamedb/games/28981.json" => native_game(28981, "Warhammer 40,000: Dawn of War - Game of the Year Edition", "4570", 2004),
        "/gamedb/games/466.json" => native_game(466, "Warhammer 40,000: Dawn of War II", "15620", 2009),
        "/gamedb/platforms/all.json" => Resp::json(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"}})),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    for (steam, title, id, year) in [
        ("224960", "Tomb Raider I", "912", "1996"),
        ("225020", "Tomb Raider (VI): The Angel of Darkness (2003)", "1159", "2003"),
        ("2478970", "Tomb Raider I-III Remastered Starring Lara Croft", "266683", "2024"),
        ("2525380", "Tomb Raider IV-VI Remastered", "319480", "2025"),
        ("8340", "Strong Bad Episode 1: Homestar Ruiner", "28984", "2008"),
        ("8350", "Strong Bad Episode 2: Strong Badia the Free", "50176", "2008"),
        ("8360", "Strong Bad Episode 3: Baddest of the Bands", "50175", "2008"),
        ("8370", "Strong Bad Episode 4: Dangeresque 3", "81242", "2008"),
        ("8380", "Strong Bad Episode 5: 8-Bit Is Enough", "50173", "2008"),
        ("4570", "Warhammer 40,000: Dawn of War - Anniversary Edition", "28981", "2004"),
    ] {
        let p = svc.preview_game_metadata(&args(steam, title)).unwrap();
        let candidate = p.candidates.iter().find(|c| c.source == "gamedb").unwrap_or_else(|| panic!("no match: {title}"));
        assert_eq!(candidate.match_id.as_deref(), Some(id), "{title}");
        assert_eq!(candidate.matched_by, Some(MatchedBy::SteamId), "{title}");
        assert_eq!(p.proposed.release_date.as_deref(), Some(year));
    }
    for title in ["Tomb Raider I", "Tomb Raider IV-VI Remastered", "Strong Bad Episode 5: 8-Bit Is Enough"] {
        let mut a = args("1", title);
        a.app_name = format!("unidentified-{title}");
        a.steam_app_id = None;
        let p = svc.preview_game_metadata(&a).unwrap();
        assert!(p.proposed.release_date.is_none(), "no silent title-only alias for {title}");
    }
}

#[test]
fn unlinked_store_title_requires_corroboration_or_explicit_selection() {
    let dir = tempfile::tempdir().unwrap();
    let pack = "Time Gentlemen, Please! and Ben There, Dan That! Special Edition Double Pack";
    let server = Server::start(move |req| match req.path() {
        "/gamedb/buckets/ti.json" => Resp::json(json!({"27846":{"name":pack},"6253":{"name":"Time Gentlemen, Please!"}})),
        "/gamedb/buckets/be.json" => Resp::json(json!({"9541":{"name":"Ben There, Dan That!"}})),
        "/gamedb/games/27846.json" => Resp::json(json!({
            "id":27846,"name":pack,"platforms":[6],"release_dates":[{"y":2009}],"summary":"Two-game pack"
        })),
        "/gamedb/games/9541.json" => native_game(9541, "Ben There, Dan That!", "37420", 2008),
        "/gamedb/games/6253.json" => native_game(6253, "Time Gentlemen, Please!", "37400", 2009),
        "/gamedb/platforms/all.json" => Resp::json(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"}})),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let mut a = args("37420", pack);
    let p = svc.preview_game_metadata(&a).unwrap();
    let candidate = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(candidate.match_id.as_deref(), Some("27846"));
    assert_eq!(candidate.matched_by, Some(MatchedBy::FuzzyTitle));
    assert!(p.review.is_some() && p.proposed.release_date.is_none());
    // The exact individual store product is now available by its actual title.
    a.title = "Ben There, Dan That!".into();
    let p = svc.preview_game_metadata(&a).unwrap();
    assert_eq!(p.candidates[0].match_id.as_deref(), Some("9541"));
    assert_eq!(p.candidates[0].matched_by, Some(MatchedBy::SteamId));
    assert_eq!(p.proposed.release_date.as_deref(), Some("2008"));
    // A deliberate user pin is still a sure source selection.
    a.pins = Some(IndexMap::from([("gamedb".into(), Some("27846".into()))]));
    let pinned = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(pinned.release_date.as_deref(), Some("2009"));
    assert!(heronite_metadata::record::source_match(&pinned, "gamedb").unwrap().pinned);
}

#[test]
fn persisted_library_title_is_a_second_native_id_hint_without_rewriting_the_query() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let pack = "Time Gentlemen, Please! and Ben There, Dan That! Special Edition Double Pack";
    let server = Server::start(move |req| match req.path() {
        "/gamedb/buckets/ti.json" => Resp::json(json!({"27846":{"name":pack},"6253":{"name":"Time Gentlemen, Please!"}})),
        "/gamedb/buckets/be.json" => Resp::json(json!({"9541":{"name":"Ben There, Dan That!"}})),
        "/gamedb/buckets/lo.json" => Resp::json(json!({"90101":{"name":"Local Title Only"}})),
        "/gamedb/games/27846.json" => Resp::json(json!({
            "id":27846,"name":pack,"platforms":[6],"release_dates":[{"y":2009}]
        })),
        "/gamedb/games/9541.json" => native_game(9541, "Ben There, Dan That!", "37420", 2008),
        "/gamedb/games/6253.json" => native_game(6253, "Time Gentlemen, Please!", "37400", 2009),
        "/gamedb/games/90101.json" => Resp::json(json!({
            "id":90101,"name":"Local Title Only","platforms":[6],"release_dates":[{"y":2019}]
        })),
        "/gamedb/platforms/all.json" => Resp::json(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"}})),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let set_title = |title: &str| {
        json_store::write(
            &paths.local_meta(),
            &json!({"games":{"steam_37420":{
                "appName":"steam_37420","runner":"sideload","source":"steam","launchKind":"steam-uri","steamAppId":"37420","title":title
            }}}),
        )
        .unwrap();
    };
    set_title("Local Title Only");
    json_store::write(
        &paths.steam_details("37420", "english"),
        &json!({
            "steamAppId":"37420","language":"english","name":pack
        }),
    )
    .unwrap();
    let a = args("37420", pack);
    let p = svc.preview_game_metadata(&a).unwrap();
    let c = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(c.match_id.as_deref(), Some("27846"), "the alternate cannot become a title-only match");
    assert_eq!(c.matched_by, Some(MatchedBy::FuzzyTitle));
    assert!(p.proposed.release_date.is_none());

    // The application continues to pass the original store label. Only the
    // persisted overlay title for this exact product changes; it must also
    // invalidate the just-created cached decision, without clearing raw caches.
    set_title("Ben There, Dan That!");
    let p = svc.preview_game_metadata(&a).unwrap();
    let c = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(c.match_id.as_deref(), Some("9541"));
    assert_eq!(c.matched_by, Some(MatchedBy::SteamId));
    assert_eq!(p.proposed.release_date.as_deref(), Some("2008"));
    assert!(paths.source_cache_dir("gamedb").join("v1/matches-v1/steam-37420.json").exists());
    assert_eq!(server.count(|r| r.path().starts_with("/steam")), 0);
}

#[test]
fn ascii_spelling_can_find_an_accented_initial_by_verified_store_id() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|req| match req.path() {
        "/gamedb/buckets/@.json" => Resp::json(json!({
            "20744":{"name":"Ōkami HD"},
            "99001":{"name":"Ōkami HD"},
            "99002":{"name":"Ōkami: Unrelated Expansion"}
        })),
        "/gamedb/games/20744.json" => native_game(20744, "Ōkami HD", "587620", 2012),
        "/gamedb/games/99001.json" => native_game(99001, "Ōkami HD", "99999", 2017),
        "/gamedb/games/99002.json" => native_game(99002, "Ōkami: Unrelated Expansion", "587620", 2018),
        "/gamedb/platforms/all.json" => Resp::json(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"}})),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let p = svc.preview_game_metadata(&args("587620", "Okami HD")).unwrap();
    let c = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!(c.match_id.as_deref(), Some("20744"));
    assert_eq!(c.matched_by, Some(MatchedBy::SteamId));
    assert_eq!(p.proposed.release_date.as_deref(), Some("2012"));
    assert_eq!(server.count(|r| r.path() == "/gamedb/buckets/@.json"), 1);
    assert_eq!(server.count(|r| r.path() == "/gamedb/games/99002.json"), 0, "no broad scan of the special bucket");
    let p = svc.preview_game_metadata(&args("99998", "Okami HD")).unwrap();
    assert!(p.proposed.release_date.is_none(), "same normalized spelling without native proof is insufficient");
    assert_eq!(server.count(|r| r.path() == "/gamedb/buckets/@.json"), 1, "reuse the parsed bucket");
}

#[test]
fn store_index_finds_native_records_without_title_buckets() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|req| match req.path() {
        "/gamedb/store-index/v1/manifest.json" => Resp::json(json!({
            "schema_version":1,"shards_per_store":256,"shard_algorithm":"uid-sha256-first-byte-hex","partial":false
        })),
        // Every shard answers the same few uids; the path is checked below.
        p if p.starts_with("/gamedb/store-index/v1/steam/") => Resp::json(json!({"292030":[1942]})),
        p if p.starts_with("/gamedb/store-index/v1/gog/") => Resp::json(json!({"1207664643":[1942]})),
        "/gamedb/games/1942.json" => Resp::json(json!({
            "id":1942,"name":"The Witcher 3: Wild Hunt","platforms":[6],"release_dates":[{"y":2015}],
            "external_games":[{"uid":"292030","external_game_source":{"id":1}},{"uid":"1207664643","external_game_source":{"id":5}}]
        })),
        "/gamedb/buckets/he.json" => Resp::json(json!({"14523":{"name":"Helldivers"}})),
        "/gamedb/games/14523.json" => native_game(14523, "Helldivers", "394510", 2015),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let buckets = || server.count(|r| r.path().starts_with("/gamedb/buckets/"));

    // A store title the catalogue does not use is no obstacle to the index.
    let p = svc.preview_game_metadata(&args("292030", "The Witcher 3: Wild Hunt - Game of the Year Edition")).unwrap();
    let c = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!((c.match_id.as_deref(), c.matched_by), (Some("1942"), Some(MatchedBy::SteamId)));
    assert_eq!(server.count(|r| r.path() == "/gamedb/store-index/v1/steam/97.json"), 1);
    let mut gog = args("1207664643", "The Witcher 3: Wild Hunt");
    (gog.app_name, gog.runner, gog.steam_app_id) = ("1207664643".into(), "gog".into(), None);
    let p = svc.preview_game_metadata(&gog).unwrap();
    let c = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!((c.match_id.as_deref(), c.matched_by), (Some("1942"), Some(MatchedBy::Game)));
    assert_eq!(buckets(), 0);
    assert_eq!(server.count(|r| r.path() == "/gamedb/store-index/v1/manifest.json"), 1, "the manifest is read once");

    // A uid the complete index lacks is on no record: only the plain title
    // bucket is read for a guess, never the native-ID recovery buckets.
    let p = svc.preview_game_metadata(&args("999999", "Helldivers")).unwrap();
    assert!(p.candidates.iter().all(|c| c.source != "gamedb"), "a contradictory store ID is not a title match");
    assert_eq!(buckets(), 1);
}

#[test]
fn an_unusable_store_index_leaves_the_title_search_working() {
    let helldivers = |req: &Req| match req.path() {
        "/gamedb/buckets/he.json" => Some(Resp::json(json!({"14523":{"name":"Helldivers"}}))),
        "/gamedb/games/14523.json" => Some(native_game(14523, "Helldivers", "394510", 2015)),
        "/gamedb/buckets/ri.json" => Some(Resp::json(json!({"3173":{"name":"Risk of Rain"}}))),
        "/gamedb/games/3173.json" => Some(native_game(3173, "Risk of Rain", "248820", 2013)),
        _ => None,
    };
    let found = |svc: &MetadataService, id: &str, title: &str| {
        let p = svc.preview_game_metadata(&args(id, title)).unwrap();
        p.candidates.iter().find(|c| c.source == "gamedb").map(|c| (c.match_id.clone().unwrap(), c.matched_by.unwrap()))
    };

    // A failing index request does not start the cooldown the buckets obey.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(move |req| match req.path() {
        "/gamedb/store-index/v1/manifest.json" => Resp::status(500),
        _ => helldivers(req).unwrap_or_else(|| Resp::status(404)),
    });
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    assert_eq!(found(&svc, "394510", "Helldivers"), Some(("14523".into(), MatchedBy::SteamId)));

    // A manifest of another layout is unsupported, and remembered as such.
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(move |req| match req.path() {
        "/gamedb/store-index/v1/manifest.json" => Resp::json(json!({"schema_version":2,"layout":"other"})),
        _ => helldivers(req).unwrap_or_else(|| Resp::status(404)),
    });
    let svc = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    assert_eq!(found(&svc, "394510", "Helldivers"), Some(("14523".into(), MatchedBy::SteamId)));
    assert_eq!(found(&svc, "248820", "Risk of Rain"), Some(("3173".into(), MatchedBy::SteamId)));
    assert_eq!(server.count(|r| r.path() == "/gamedb/store-index/v1/manifest.json"), 1);
}

#[test]
fn a_new_igdb_pin_replaces_the_records_old_igdb_id_for_gamedb() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    // A game without a store ID of its own, matched before to the wrong IGDB game.
    json_store::write(&paths.metadata(), &json!({"games":{"legendary:fear":{"appName":"fear","runner":"legendary","igdbId":41}}})).unwrap();
    let a = MetadataApplyArgs {
        app_name: "fear".into(),
        runner: "legendary".into(),
        title: "F.E.A.R.".into(),
        pins: Some(IndexMap::from([("igdb".into(), Some("517".into()))])),
        only_fields: Some(vec!["releaseDate".into()]),
        ..Default::default()
    };
    let p = svc.preview_game_metadata(&a).unwrap();
    let c = p.candidates.iter().find(|c| c.source == "gamedb").unwrap();
    assert_eq!((c.match_id.as_deref(), c.matched_by), (Some("517"), Some(MatchedBy::SourceId)));
    assert_eq!(server.count(|r| r.path() == "/gamedb/games/41.json"), 0, "the old IGDB id is not asked");
}

#[test]
fn a_record_no_source_can_rate_is_marked_asked() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    // GameDB off, no IGDB keys: an IGDB id alone cannot be asked.
    json_store::write(&paths.metadata(), &json!({"games":{"legendary:x":{"appName":"x","runner":"legendary","igdbId":41}}})).unwrap();
    assert_eq!(svc.fill_missing_age_ratings_while(&|| false).unwrap(), 0);
    let md = svc.get_game_metadata("legendary", "x").unwrap().unwrap();
    assert!(md.extra.contains_key(heronite_metadata::merge::AGE_CHECKED), "not asked again on every pass");
    assert_eq!(server.count(|_| true), 0);
}
