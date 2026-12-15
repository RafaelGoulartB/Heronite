use super::*;
use crate::http::{Endpoints, Http};
use heronite_data::paths::DataPaths;
use serde_json::json;
use std::time::{Instant, SystemTime};

fn manifest() -> Value {
    json!({
        "schema_version":1,"shards_per_store":256,"shard_algorithm":"uid-sha256-first-byte-hex","partial":false,
        "stores":{"steam":{"external_game_source_id":1,"uid_count":2},"gog":{"external_game_source_id":5,"uid_count":1}}
    })
}

fn parse_manifest(raw: &Value) -> Option<Manifest> {
    serde_json::from_str::<Manifest>(&raw.to_string()).ok().filter(Manifest::supported)
}

#[test]
fn manifest_requires_explicit_complete_v1_and_independent_coverage() {
    for field in ["schema_version", "shards_per_store", "shard_algorithm", "partial", "stores"] {
        let mut raw = manifest();
        raw.as_object_mut().unwrap().remove(field);
        assert!(parse_manifest(&raw).is_none(), "{field}");
    }
    for (field, bad) in [
        ("schema_version", json!(2)),
        ("shards_per_store", json!(128)),
        ("shard_algorithm", json!("modulo")),
        ("partial", json!(true)),
        ("partial", json!(null)),
        ("stores", json!([])),
    ] {
        let mut raw = manifest();
        raw[field] = bad;
        assert!(parse_manifest(&raw).is_none(), "{field}");
    }
    for bad in [
        json!(null),
        json!({}),
        json!({"external_game_source_id":5,"uid_count":0}),
        json!({"external_game_source_id":1,"uid_count":4}),
        json!({"external_game_source_id":5,"uid_count":"4"}),
    ] {
        let mut raw = manifest();
        raw["stores"]["gog"] = bad;
        let parsed = parse_manifest(&raw).unwrap();
        assert!(parsed.covers(Store::Steam));
        assert!(!parsed.covers(Store::Gog));
    }
    let mut raw = manifest();
    raw["stores"] = json!({});
    let parsed = parse_manifest(&raw).unwrap();
    assert!(!parsed.covers(Store::Steam) && !parsed.covers(Store::Gog));
    // Duplicate store or coverage keys cannot be last-wins evidence.
    let raw = r#"{"schema_version":1,"shards_per_store":256,"shard_algorithm":"uid-sha256-first-byte-hex","partial":false,"stores":{"steam":{"external_game_source_id":1,"uid_count":2,"uid_count":3},"gog":{"external_game_source_id":5,"uid_count":1}}}"#;
    let parsed: Manifest = serde_json::from_str(raw).unwrap();
    assert!(!parsed.covers(Store::Steam) && parsed.covers(Store::Gog));
    let raw = raw.replace(
        r#""steam":{"external_game_source_id":1,"uid_count":2,"uid_count":3}"#,
        r#""steam":{"external_game_source_id":1,"uid_count":2},"steam":{"external_game_source_id":1,"uid_count":3}"#,
    );
    let parsed: Manifest = serde_json::from_str(&raw).unwrap();
    assert!(!parsed.covers(Store::Steam) && parsed.covers(Store::Gog));
}

#[test]
fn duplicate_uid_keys_and_malformed_values_do_not_hide_candidates() {
    let shard: Shard = serde_json::from_str(r#"{"400":[71],"400":[72],"635":[73,73],"1192":[74,0]}"#).unwrap();
    assert!(ids(&shard.0["400"]).is_none());
    assert_eq!(ids(&shard.0["635"]).unwrap().into_iter().collect::<Vec<_>>(), [73]);
    assert!(ids(&shard.0["1192"]).is_none());
    assert!(!shard.complete(Store::Steam, "26"));
    assert!(matches!(shard.candidates("400", false), Indexed::Invalid));
    assert!(matches!(shard.candidates("635", false), Indexed::Unknown));
    assert!(matches!(shard.candidates("5560", false), Indexed::Unknown));
    let roundtrip: Shard = serde_json::from_str(&serde_json::to_string(&shard).unwrap()).unwrap();
    assert!(matches!(roundtrip.candidates("400", false), Indexed::Invalid));
}

#[test]
fn shard_completeness_and_bounded_candidate_sets() {
    for key in ["1", "0400", "+400", "400 ", "０４００", "4294967296", "18446744073709551616", "0", ""] {
        let shard: Shard = serde_json::from_value(json!({"400":[71],(key):[73]})).unwrap();
        assert!(!shard.complete(Store::Steam, "26"), "{key}");
        assert!(matches!(shard.candidates("400", false), Indexed::Unknown));
        assert!(matches!(shard.candidates("635", false), Indexed::Unknown));
    }
    let shard: Shard = serde_json::from_value(json!({"400":[71,71,72],"635":[73]})).unwrap();
    assert!(shard.complete(Store::Steam, "26"));
    assert!(matches!(shard.candidates("400", true), Indexed::Ids(ids) if ids == vec![71,72]));
    assert!(matches!(shard.candidates("1192", true), Indexed::Absent));
    let empty: Shard = serde_json::from_value(json!({})).unwrap();
    assert!(empty.complete(Store::Steam, "26"));
    assert!(matches!(empty.candidates("400", true), Indexed::Absent));
    let over: Shard = serde_json::from_value(json!({"400":(1..=MAX_CANDIDATES+1).collect::<Vec<_>>()})).unwrap();
    assert!(matches!(over.candidates("400", true), Indexed::Invalid));
    let repeated: Shard = serde_json::from_value(json!({"400":vec![71;MAX_CANDIDATES+1]})).unwrap();
    assert!(matches!(repeated.candidates("400", true), Indexed::Ids(ids) if ids == vec![71]));
    let empty_target: Shard = serde_json::from_value(json!({"400":[]})).unwrap();
    assert!(!empty_target.complete(Store::Steam, "26"));
    assert!(matches!(empty_target.candidates("400", false), Indexed::Invalid));
}

#[test]
fn shards_by_the_first_byte_of_the_uid_sha256_and_store_bounds() {
    assert_eq!(shard_of("292030"), "97");
    for (uid, shard) in [("400", "26"), ("1207664643", "78"), ("4294967295", "f8"), ("18446744073709551615", "2c"), ("39", "0b")] {
        assert_eq!(shard_of(uid), shard);
    }
    assert!(Store::Steam.valid_uid("4294967295"));
    assert!(!Store::Steam.valid_uid("4294967296"));
    assert!(Store::Gog.valid_uid("4294967296"));
    assert!(Store::Gog.valid_uid("18446744073709551615"));
    assert!(!Store::Gog.valid_uid("18446744073709551616"));
    for uid in ["", "0", "00400", "+400", "４００", "400 "] {
        assert!(!Store::Steam.valid_uid(uid) && !Store::Gog.valid_uid(uid), "{uid}");
    }
}

#[test]
fn cache_versions_limits_and_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let mut gate = Gate { blocked: Some(Instant::now() + Duration::from_secs(300)), ..Default::default() };
    save(&root(&ctx).join("store-index/manifest.json"), &manifest());
    save(&root(&ctx).join("store-index/steam/26.json"), &json!({"400":[71]}));
    assert!(gate.try_indexed(&ctx, OwnId::Steam(400)).is_err(), "ignore permissive discovery caches");
    let dir = cache_dir(&ctx);
    let manifest_path = dir.join("manifest.json");
    let steam = dir.join("steam/26.json");
    let gog = dir.join("gog/26.json");
    save(&manifest_path, &manifest());
    save(&steam, &json!({"400":[71,71],"635":[72]}));
    assert!(matches!(gate.try_indexed(&ctx, OwnId::Steam(400)).unwrap(), Indexed::Ids(ids) if ids == vec![71]));
    assert!(matches!(gate.try_indexed(&ctx, OwnId::Steam(1192)).unwrap(), Indexed::Absent));
    assert!(gate.try_indexed(&ctx, OwnId::Gog(400)).is_err(), "stores cannot share shards");
    save(&gog, &json!({"400":[74]}));
    assert!(matches!(gate.try_indexed(&ctx, OwnId::Gog(400)).unwrap(), Indexed::Ids(ids) if ids == vec![74]));
    save(&steam, &json!({"400":[71],"635":[0]}));
    assert!(matches!(gate.try_indexed(&ctx, OwnId::Steam(400)).unwrap(), Indexed::Unknown));
    assert!(matches!(gate.try_indexed(&ctx, OwnId::Steam(635)).unwrap(), Indexed::Invalid));
    assert!(matches!(gate.try_indexed(&ctx, OwnId::Steam(1192)).unwrap(), Indexed::Unknown));
    let age = |path: &Path, duration: Duration| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - duration - Duration::from_secs(1))
            .unwrap();
    };
    age(&steam, RETRY);
    assert!(gate.try_indexed(&ctx, OwnId::Steam(400)).is_err(), "damaged shard retries promptly");
    save(&steam, &json!({"400":[71]}));
    age(&steam, MISS_FRESH);
    assert!(gate.try_indexed(&ctx, OwnId::Steam(400)).is_err(), "complete shard keeps its expiry");
    assert!(matches!(gate.try_indexed(&ctx, OwnId::Gog(400)).unwrap(), Indexed::Ids(_)));
    for bad in ["not JSON", "[]"] {
        std::fs::write(&steam, bad).unwrap();
        assert!(gate.try_indexed(&ctx, OwnId::Steam(400)).is_err());
    }
    std::fs::File::create(&steam).unwrap().set_len(16 * 1024 * 1024 + 1).unwrap();
    assert!(gate.try_indexed(&ctx, OwnId::Steam(400)).is_err(), "bounded disk shard read");
    save(&manifest_path, &manifest());
    age(&manifest_path, RECHECK);
    assert!(gate.try_indexed(&ctx, OwnId::Gog(400)).is_err(), "expired manifest retries network");
    std::fs::File::create(&manifest_path).unwrap().set_len(256 * 1024 + 1).unwrap();
    assert!(gate.try_indexed(&ctx, OwnId::Gog(400)).is_err(), "bounded disk manifest read");
    save(&manifest_path, &Option::<Manifest>::None);
    assert!(matches!(gate.try_indexed(&ctx, OwnId::Gog(400)).unwrap(), Indexed::Unknown));
    age(&manifest_path, RECHECK);
    assert!(gate.try_indexed(&ctx, OwnId::Gog(400)).is_err(), "unavailable manifest keeps its recheck interval");
}

#[test]
fn native_decision_cache_keeps_positive_and_negative_expiry() {
    use super::super::{detail_path, match_path, Game, MatchCache, FRESH};
    use crate::sources::SourceGame;
    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let game = SourceGame { title: "Portal".into(), metadata_store_id: Some("steam-400".into()), ..Default::default() };
    let own = Some(OwnId::Steam(400));
    let mut gate = Gate { blocked: Some(Instant::now() + Duration::from_secs(300)), ..Default::default() };
    save(&cache_dir(&ctx).join("manifest.json"), &manifest());
    let shard = cache_dir(&ctx).join("steam/26.json");
    save(&shard, &json!({"400":[71]}));
    let row: Game =
        serde_json::from_value(json!({"id":71,"name":"Portal","external_games":[{"uid":"400","external_game_source":{"id":1}}]})).unwrap();
    save(&detail_path(&ctx, 71), &row);
    assert!(gate.lookup(&ctx, &game, own).unwrap().is_some());
    let path = root(&ctx).join("matches-v2/steam-400.json");
    let mut decision: MatchCache = super::super::fresh(&path, FRESH).unwrap();
    assert!(match_path(&ctx, &decision.key, None).starts_with(root(&ctx).join("matches-v1")));
    save(&shard, &json!({"400":[0]}));
    assert!(gate.lookup(&ctx, &game, own).unwrap().is_some(), "fresh positive decision is reusable");
    let age = |duration: Duration| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - duration - Duration::from_secs(1))
            .unwrap();
    };
    age(FRESH);
    assert!(gate.lookup(&ctx, &game, own).is_err(), "expired decision must revalidate discovery");
    decision.value = None;
    save(&path, &decision);
    assert!(gate.lookup(&ctx, &game, own).unwrap().is_none(), "fresh miss is reusable");
    age(MISS_FRESH);
    assert!(gate.lookup(&ctx, &game, own).is_err(), "miss expires sooner than a positive decision");
}
