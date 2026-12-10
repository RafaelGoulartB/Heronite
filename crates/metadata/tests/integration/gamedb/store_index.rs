//! Wire fixtures for the optional GameDB native store index.

use super::*;

const MANIFEST: &str = "/gamedb/store-index/v1/manifest.json";
const STEAM_SHARD: &str = "/gamedb/store-index/v1/steam/26.json";
const GOG_SHARD: &str = "/gamedb/store-index/v1/gog/26.json";
const PREFIX: &str = "/gamedb/store-index/v1/";

fn manifest() -> serde_json::Value {
    json!({
        "schema_version": 1, "shards_per_store": 256,
        "shard_algorithm": "uid-sha256-first-byte-hex", "partial": false,
        "stores": {
            "steam": { "external_game_source_id": 1, "uid_count": 100 },
            "gog": { "external_game_source_id": 5, "uid_count": 50 }
        }
    })
}

fn gog_args(uid: &str, title: &str) -> MetadataApplyArgs {
    MetadataApplyArgs { app_name: uid.into(), runner: "gog".into(), steam_app_id: None, ..args(uid, title) }
}

fn gog_game(id: u64, uid: &str) -> Resp {
    Resp::json(json!({
        "id": id, "name": "Another catalogue title", "platforms": [6], "release_dates": [{"y": 2004}],
        "external_games": [{"uid": uid, "external_game_source": {"id": 5}}]
    }))
}

fn enabled(paths: &DataPaths, server: &Server) -> MetadataService {
    let svc = MetadataService::with_endpoints(paths.clone(), server.endpoints());
    svc.set_source_enabled("gamedb", true).unwrap();
    svc
}

fn assert_match(svc: &MetadataService, game: &MetadataApplyArgs, id: &str, how: MatchedBy, year: &str) {
    let p = svc.preview_game_metadata(game).unwrap();
    let c = p.candidates.iter().find(|c| c.source == "gamedb").expect("expected GameDB candidate");
    assert_eq!(c.match_id.as_deref(), Some(id), "{game:?}");
    assert_eq!(c.matched_by, Some(how), "{game:?}");
    assert!(how.is_sure());
    assert_eq!(p.proposed.release_date.as_deref(), Some(year));
    assert!(p.review.is_none(), "verified store ID needs no title review");
}

fn count_path(server: &Server, path: &str) -> usize {
    server.count(|r| r.method == "GET" && r.path() == path)
}

fn assert_no_buckets(server: &Server) {
    assert_eq!(server.count(|r| r.path().starts_with("/gamedb/buckets/")), 0);
}

#[test]
fn native_index_ignores_unrelated_titles_and_reuses_only_the_touched_store_shards() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(|req| match req.path() {
        MANIFEST => Resp::json(manifest()),
        // All three Steam IDs share SHA-256 first byte 26.
        STEAM_SHARD => Resp::json(json!({"400":[71,71], "635":[72], "1192":[73]})),
        // Same shard and numeric UID, but a distinct store and record.
        GOG_SHARD => Resp::json(json!({"400":[74]})),
        "/gamedb/store-index/v1/gog/78.json" => Resp::json(json!({"1207664643":[75]})),
        "/gamedb/games/71.json" => native_game(71, "Portal", "400", 2007),
        "/gamedb/games/72.json" => native_game(72, "Different name", "635", 2018),
        "/gamedb/games/73.json" => native_game(73, "Third renamed game", "1192", 2022),
        "/gamedb/games/74.json" => gog_game(74, "400"),
        "/gamedb/games/75.json" => gog_game(75, "1207664643"),
        _ => respond(req),
    });
    let svc = enabled(&paths, &server);
    let first = args("000400", "Old library label");
    assert_match(&svc, &first, "71", MatchedBy::SteamId, "2007");
    assert_match(&svc, &args("635", "Unrelated label"), "72", MatchedBy::SteamId, "2018");
    assert_match(&svc, &gog_args("400", "Same UID, different store"), "74", MatchedBy::Game, "2004");
    assert_match(&svc, &gog_args("1207664643", "Renamed GOG game"), "75", MatchedBy::Game, "2004");
    assert_eq!(count_path(&server, MANIFEST), 1);
    assert_eq!(count_path(&server, STEAM_SHARD), 1);
    assert_eq!(count_path(&server, GOG_SHARD), 1);
    assert_eq!(count_path(&server, "/gamedb/store-index/v1/gog/78.json"), 1);
    assert_eq!(server.count(|r| r.path().starts_with(PREFIX)), 4, "only touched shards are requested");
    assert_eq!(count_path(&server, "/gamedb/platforms/all.json"), 1);
    assert_eq!(server.count(|r| r.path().starts_with("/gamedb/games/")), 4, "deduplicate game IDs");
    assert_eq!(count_path(&server, "/gamedb/games/71.json"), 1);
    assert_no_buckets(&server);
    assert_eq!(server.count(|_| true), 9);

    let count = server.count(|_| true);
    let restart = MetadataService::with_endpoints(paths, server.endpoints());
    assert_match(&restart, &first, "71", MatchedBy::SteamId, "2007");
    assert_eq!(server.count(|_| true), count, "replay a warm native decision without any network");
    assert_match(&restart, &args("1192", "New undiscovered label"), "73", MatchedBy::SteamId, "2022");
    assert_eq!(server.count(|_| true), count + 1, "reuse discovery files across restart for another UID");
    assert_eq!(count_path(&server, "/gamedb/games/73.json"), 1);
    assert_no_buckets(&server);
}

#[test]
fn complete_index_checks_wrong_source_wrong_uid_and_unlinked_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(|req| match req.path() {
        MANIFEST => Resp::json(manifest()),
        STEAM_SHARD => Resp::json(json!({"400":[71,72,73,74,71]})),
        "/gamedb/games/71.json" => native_game(71, "Renamed game", "400", 2007),
        "/gamedb/games/72.json" => gog_game(72, "400"),
        "/gamedb/games/73.json" => native_game(73, "Other Steam product", "401", 2008),
        "/gamedb/games/74.json" => Resp::json(json!({"id":74,"name":"No native links"})),
        _ => respond(req),
    });
    assert_match(&enabled(&paths, &server), &args("400", "Another local spelling"), "71", MatchedBy::SteamId, "2007");
    for id in 71..=74 {
        assert_eq!(count_path(&server, &format!("/gamedb/games/{id}.json")), 1, "candidate {id}");
    }
    assert_no_buckets(&server);
    assert_eq!(count_path(&server, MANIFEST), 1);
    assert_eq!(count_path(&server, STEAM_SHARD), 1);
    assert_eq!(count_path(&server, "/gamedb/platforms/all.json"), 1);
}

#[test]
fn partial_or_missing_manifest_fields_recover_the_full_title_set() {
    let mut cases = Vec::new();
    let mut partial = manifest();
    partial["partial"] = json!(true);
    cases.push(("partial", partial));
    for field in ["schema_version", "shards_per_store", "shard_algorithm", "partial", "stores"] {
        let mut raw = manifest();
        raw.as_object_mut().unwrap().remove(field);
        cases.push((field, raw));
    }
    for coverage in [
        json!(null),
        json!({}),
        json!({"external_game_source_id":1,"uid_count":0}),
        json!({"external_game_source_id":5,"uid_count":2}),
        json!({"external_game_source_id":1,"uid_count":"2"}),
    ] {
        let mut raw = manifest();
        raw["stores"]["steam"] = coverage;
        cases.push(("coverage", raw));
    }
    for (label, raw) in cases {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let server = Server::start(move |req| match req.path() {
            MANIFEST => Resp::json(&raw),
            STEAM_SHARD => Resp::json(json!({"400":[71]})),
            "/gamedb/buckets/po.json" => Resp::json(json!({"71":{"name":"Portal"},"72":{"name":"Portal"}})),
            "/gamedb/games/71.json" => native_game(71, "Portal", "400", 2007),
            "/gamedb/games/72.json" => native_game(72, "Portal", "400", 2017),
            _ => Resp::status(404),
        });
        let p = enabled(&paths, &server).preview_game_metadata(&args("400", "Portal")).unwrap();
        assert!(p.candidates.is_empty(), "{label}: an incomplete singleton hides a second native match");
        assert_eq!(count_path(&server, STEAM_SHARD), 0, "{label}");
        assert_eq!(count_path(&server, "/gamedb/games/71.json"), 1, "{label}");
        assert_eq!(count_path(&server, "/gamedb/games/72.json"), 1, "{label}");
    }
}

#[test]
fn requested_store_coverage_is_independent() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let server = Server::start(|req| match req.path() {
        MANIFEST => {
            let mut raw = manifest();
            raw["stores"]["steam"] = json!({"uid_count":"broken"});
            Resp::json(raw)
        }
        GOG_SHARD => Resp::json(json!({"400":[74]})),
        "/gamedb/games/74.json" => gog_game(74, "400"),
        _ => Resp::status(404),
    });
    assert_match(&enabled(&paths, &server), &gog_args("400", "Unrelated local title"), "74", MatchedBy::Game, "2004");
    assert_no_buckets(&server);
}

#[test]
fn invalid_unrelated_shard_entries_recover_titles_instead_of_claiming_completeness() {
    for bad in
        [json!({"1":[72]}), json!({"0400":[72]}), json!({"4294967296":[72]}), json!({"635":[0]}), json!({"635":[]}), json!({"635":"72"})]
    {
        for positive in [false, true] {
            let mut rows = bad.clone();
            if positive {
                rows["400"] = json!([71]);
            }
            let dir = tempfile::tempdir().unwrap();
            let paths = DataPaths::at(dir.path());
            let catalogue_title = if positive { "Portal" } else { "Portal Expansion" };
            let server = Server::start(move |req| match req.path() {
                MANIFEST => Resp::json(manifest()),
                STEAM_SHARD => Resp::json(&rows),
                "/gamedb/buckets/po.json" => Resp::json(json!({"71":{"name":catalogue_title}})),
                "/gamedb/games/71.json" => native_game(71, catalogue_title, "400", 2007),
                _ => Resp::status(404),
            });
            assert_match(&enabled(&paths, &server), &args("400", "Portal"), "71", MatchedBy::SteamId, "2007");
            assert_eq!(count_path(&server, "/gamedb/buckets/po.json"), 1, "{bad}, positive={positive}");
        }
    }
}

#[test]
fn invalid_targets_do_not_select_a_title_or_cache_a_decision() {
    let mut cases: Vec<String> =
        [json!([71, 0]), json!([71, "72"]), json!([]), json!(null), json!(71), json!([71, -72]), json!((71..80).collect::<Vec<_>>())]
            .into_iter()
            .map(|v| json!({"400":v}).to_string())
            .collect();
    cases.push(r#"{"400":[72],"400":[71]}"#.into());
    for raw in cases {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let server = Server::start(move |req| match req.path() {
            MANIFEST => Resp::json(manifest()),
            STEAM_SHARD => Resp::raw_json(raw.clone()),
            "/gamedb/buckets/po.json" => Resp::json(json!({"71":{"name":"Portal"}})),
            "/gamedb/games/71.json" => native_game(71, "Portal", "400", 2007),
            _ => Resp::status(404),
        });
        for _ in 0..2 {
            let p = enabled(&paths, &server).preview_game_metadata(&args("400", "Portal")).unwrap();
            assert!(p.candidates.is_empty());
            assert_eq!(p.sources.iter().find(|s| s.source == "gamedb").unwrap().answer, SourceAnswer::Unreachable);
            assert!(!paths.source_cache_dir("gamedb").join("v1/matches-v2/steam-400.json").exists());
        }
        assert_no_buckets(&server);
        assert_eq!(server.count(|r| r.path().starts_with("/gamedb/games/")), 0);
        assert_eq!(count_path(&server, STEAM_SHARD), 1, "revalidate disk data too");
    }
}

#[test]
fn complete_candidates_preserve_ambiguity_and_missing_siblings_are_incomplete() {
    for status in [200, 404, 503] {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let server = Server::start(move |req| match req.path() {
            MANIFEST => Resp::json(manifest()),
            STEAM_SHARD => Resp::json(json!({"400":[71,72,71]})),
            "/gamedb/games/71.json" => native_game(71, "Portal", "400", 2007),
            "/gamedb/games/72.json" if status == 200 => native_game(72, "Different title", "400", 2017),
            "/gamedb/games/72.json" => Resp::status(status),
            _ => Resp::status(404),
        });
        let p = enabled(&paths, &server).preview_game_metadata(&args("400", "Portal")).unwrap();
        assert!(p.candidates.is_empty());
        assert_eq!(count_path(&server, "/gamedb/games/71.json"), 1);
        assert_eq!(count_path(&server, "/gamedb/games/72.json"), 1);
        if status != 200 {
            assert_eq!(p.sources.iter().find(|s| s.source == "gamedb").unwrap().answer, SourceAnswer::Unreachable);
            assert!(!paths.source_cache_dir("gamedb").join("v1/matches-v2/steam-400.json").exists());
        }
        assert_no_buckets(&server);
    }
}

#[test]
fn stale_singletons_still_recover_and_old_native_decisions_are_revalidated() {
    for stale in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let server = Server::start(move |req| match req.path() {
            MANIFEST => Resp::json(manifest()),
            STEAM_SHARD => Resp::json(json!({"400":[72]})),
            "/gamedb/games/72.json" if stale => Resp::status(404),
            "/gamedb/games/72.json" => native_game(72, "Wrong source ID", "401", 2007),
            "/gamedb/buckets/po.json" => Resp::json(json!({"71":{"name":"Portal"}})),
            "/gamedb/games/71.json" => native_game(71, "Portal", "400", 2007),
            _ => Resp::status(404),
        });
        assert_match(&enabled(&paths, &server), &args("400", "Portal"), "71", MatchedBy::SteamId, "2007");
        assert_eq!(count_path(&server, "/gamedb/buckets/po.json"), 1);
        let root = paths.source_cache_dir("gamedb").join("v1");
        let cache = root.join("matches-v2/steam-400.json");
        let old = root.join("matches-v1/steam-400.json");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::rename(&cache, &old).unwrap();
        std::fs::remove_dir_all(root.join("store-index-v2")).unwrap();
        json_store::write(&root.join("store-index/manifest.json"), &manifest()).unwrap();
        json_store::write(&root.join("store-index/steam/26.json"), &json!({"400":[71]})).unwrap();
        assert_match(&enabled(&paths, &server), &args("400", "Portal"), "71", MatchedBy::SteamId, "2007");
        assert_eq!(count_path(&server, MANIFEST), 2, "old native decision and discovery caches cannot replay");
        assert!(cache.exists() && old.exists());
        assert_eq!(count_path(&server, "/gamedb/games/71.json"), 1, "detail cache remains reusable");
    }
}
