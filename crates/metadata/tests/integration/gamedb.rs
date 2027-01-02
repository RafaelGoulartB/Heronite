use super::common::{Req, Resp, Server};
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
fn full_metadata_and_screenshots_without_igdb_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(respond);
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let mut a = args("6910", "Deus Ex");
    a.only_fields = None;
    let md = svc.apply_game_metadata(&a).unwrap();
    assert_eq!(md.description.as_deref(), Some("An experimental metadata description."));
    assert_eq!(md.developers, ["Ion Storm"]);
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
    assert_eq!(md.cover_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_cover_big_2x/co123.jpg"));
    assert_eq!(md.hero_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_720p/ar123.jpg"));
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

    a.unlinks = Some(vec!["gamedb".into()]);
    assert!(svc.preview_game_metadata(&a).unwrap().candidates.is_empty());
    let md = svc.unlink_sources(&a.runner, &a.app_name, &["gamedb".into()]).unwrap().unwrap();
    assert!(record::is_not_on(&md, "gamedb"));
    assert!(record::source_match(&md, "gamedb").is_none());
    assert_eq!(md.igdb_id.map(|id| id.get()), Some(41.0));
    assert_eq!(md.series.as_deref(), Some("Deus Ex"));
    assert_eq!(md.field_sources["series"], "gamedb");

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
fn store_index_finds_native_records_without_title_buckets() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(|req| match req.path() {
        "/gamedb/store-index/v1/manifest.json" => Resp::json(json!({
            "schema_version":1,"shards_per_store":256,"shard_algorithm":"uid-sha256-first-byte-hex","partial":false
        })),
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

    let p = svc.preview_game_metadata(&args("999999", "Helldivers")).unwrap();
    assert!(p.candidates.iter().all(|c| c.source != "gamedb"), "a contradictory store ID is not a title match");
    assert_eq!(buckets(), 1);
}

#[test]
fn nested_series_uses_the_exact_native_match_and_reuses_memberships() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(|req| match req.path() {
        "/gamedb/store-index/v1/manifest.json" => Resp::json(json!({
            "schema_version":1,"shards_per_store":256,"shard_algorithm":"uid-sha256-first-byte-hex","partial":false
        })),
        p if p.starts_with("/gamedb/store-index/v1/steam/") => Resp::json(json!({"201810":[2031]})),
        "/gamedb/games/2031.json" => Resp::json(json!({
            "id":2031,"name":"Wolfenstein: The New Order","release_dates":[{"y":2014}],
            "external_games":[{"uid":"201810","external_game_source":{"id":1}}],
            "collections":[{"id":9768,"name":"Wolfenstein: The New Order"},{"id":47,"name":"Wolfenstein"}],
            "franchises":[{"id":1277,"name":"Wolfenstein"}]
        })),
        p @ ("/gamedb/games/9192.json" | "/gamedb/games/36952.json") => Resp::json(json!({
            "id":if p.contains("9192") { 9192 } else { 36952 }, "name":"Another installment",
            "collections":[{"id":47,"name":"Wolfenstein"},{"id":9768,"name":"Wolfenstein: The New Order"}],
            "franchises":[{"id":1277,"name":"Wolfenstein"}]
        })),
        "/gamedb/collections/47.json" => Resp::json(json!({"id":47,"name":"Wolfenstein","games":[284,2031,9192,36952]})),
        "/gamedb/collections/9768.json" => Resp::json(json!({"id":9768,"name":"Wolfenstein: The New Order","games":[9192,2031,36952]})),
        _ => Resp::status(404),
    });
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    let count = || server.count(|r| r.path().starts_with("/gamedb/collections/"));
    let a = args("201810", "Wolfenstein: The New Order");
    // The startup idle fill shares the import code but has no membership budget.
    let idle_dir = tempfile::tempdir().unwrap();
    let idle_paths = DataPaths::at(idle_dir.path());
    json_store::write(
        &idle_paths.local_meta(),
        &json!({"games":{"steam_201810":{
            "appName":"steam_201810","runner":"sideload","title":a.title,"steamAppId":"201810",
            "source":"steam","playniteId":"","launchKind":"steam-uri"
        }}}),
    )
    .unwrap();
    json_store::write(&idle_paths.collection_settings(), &json!({"metadata":{"autoFillMissing":true,"downloadImages":false}})).unwrap();
    let idle = MetadataService::with_endpoints(idle_paths, server.endpoints());
    idle.set_source_enabled("gamedb", true).unwrap();
    idle.refresh_missing_collection_metadata().unwrap();
    assert_eq!(server.count(|r| r.path() == "/gamedb/games/2031.json"), 1);
    assert_eq!(count(), 0);

    let mut dates = a.clone();
    dates.only_fields = Some(vec!["releaseDate".into()]);
    let preview = svc.preview_game_metadata(&dates).unwrap();
    assert!(preview.candidates[0].series_needs_review);
    assert_eq!(count(), 0);

    let preview = svc.preview_game_metadata(&a).unwrap();
    let candidate = &preview.candidates[0];
    assert_eq!(candidate.series_options, ["Wolfenstein: The New Order", "Wolfenstein"]);
    assert!(!candidate.series_needs_review);
    assert_eq!(preview.proposed.series.as_deref(), Some("Wolfenstein"));
    for id in ["9192", "36952"] {
        let mut pinned = args(id, "Another installment");
        pinned.pins = Some(IndexMap::from([("gamedb".into(), Some(id.into()))]));
        assert_eq!(svc.preview_game_metadata(&pinned).unwrap().proposed.series.as_deref(), Some("Wolfenstein"));
    }
    assert_eq!(count(), 2);
    let item =
        BulkItem { app_name: a.app_name.clone(), runner: a.runner.clone(), title: a.title.clone(), steam_app_id: a.steam_app_id.clone() };
    let job = BulkArgs::update(vec![item], UpdateMode::Fill, Some(vec!["series".into()]), Some(vec!["gamedb".into()]));
    let done = svc.run_bulk_metadata(&job, &|_| {});
    assert_eq!(done.updated, 1, "{done:?}");
    let md = svc.get_game_metadata(&a.runner, &a.app_name).unwrap().unwrap();
    assert_eq!(md.series.as_deref(), Some("Wolfenstein"));
    assert_eq!(md.field_sources["series"], "gamedb");
    let matches = record::source_matches(&md);
    assert_eq!(matches["gamedb"].id, "2031");
    assert_eq!(matches["gamedb"].matched_by, Some(MatchedBy::SteamId));
    assert!(md.igdb_id.is_none());
    json_store::write(
        &paths.metadata(),
        &json!({"games":{"sideload:steam_201810":{
            "appName":"steam_201810","runner":"sideload","series":"Custom","fieldSources":{"series":"manual"}
        }}}),
    )
    .unwrap();
    let restarted = MetadataService::with_endpoints(paths, server.endpoints());
    let kept = restarted.preview_game_metadata(&a).unwrap().proposed;
    assert_eq!(kept.series.as_deref(), Some("Custom"));
    assert_eq!(kept.field_sources["series"], "manual");
    assert_eq!(count(), 2);
}

#[test]
fn optional_collection_failures_keep_the_pinned_game_and_review_options() {
    // Whether a later run asks again: only after a failure, never for an answer it already has.
    for (response, asks_again) in [
        (Resp::status(404), false),
        (Resp::status(503), true),
        (Resp::status(408), true),
        (Resp::json(json!({"id":555,"name":"Shadowrun","games":[3020,8864]})), false),
        (Resp::json(json!({"id":554,"name":"Shadowrun","games":["3020",8864]})), true),
        (Resp::json(json!({"id":554,"name":"Shadowrun","games":[3020,8864],"padding":"a".repeat(65536)})), true),
        (Resp::json(json!({"id":554,"name":"Shadowrun","games":[8864,35842]})), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(move |req| match req.path() {
            "/gamedb/games/3020.json" => Resp::json(json!({
                "id":3020,"name":"Shadowrun Returns",
                "collections":[{"id":554,"name":"Shadowrun"},{"id":9846,"name":"Shadowrun Returns"}],
                "franchises":[{"id":127,"name":"Shadowrun"}]
            })),
            "/gamedb/collections/554.json" => {
                Resp { status: response.status, content_type: response.content_type, body: response.body.clone(), headers: vec![] }
            }
            _ => Resp::status(404),
        });
        let paths = DataPaths::at(dir.path());
        let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
        svc.set_source_enabled("gamedb", true).unwrap();
        let mut a = args("234650", "Shadowrun Returns");
        a.pins = Some(IndexMap::from([("gamedb".into(), Some("3020".into()))]));
        for _ in 0..2 {
            let p = svc.preview_game_metadata(&a).unwrap();
            assert!(p.proposed.series.is_none());
            let c = &p.candidates[0];
            assert_eq!(c.match_id.as_deref(), Some("3020"));
            assert!(c.series_needs_review);
            assert_eq!(c.series_options, ["Shadowrun", "Shadowrun Returns"]);
        }
        let count = || server.count(|r| r.path().starts_with("/gamedb/collections/"));
        assert_eq!(count(), 1);
        let restarted = MetadataService::with_endpoints(paths, server.endpoints());
        assert!(restarted.preview_game_metadata(&a).unwrap().proposed.series.is_none());
        assert_eq!(count(), if asks_again { 2 } else { 1 });
    }
}
