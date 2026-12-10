use super::super::{aliases, detail_path, match_path, root, save, BucketHit, Game, MatchCache, MatchKey};
use super::*;
use crate::http::{Endpoints, Http};
use crate::types::MatchedBy;
use heronite_data::paths::DataPaths;
use serde_json::json;

fn cached_game(ctx: &SourceContext<'_>, id: u64, name: &str, steam: Option<u32>) {
    let external = steam.map_or_else(|| json!([]), |uid| json!([{"uid": uid.to_string(), "external_game_source": {"id": 1}}]));
    let row: Game = serde_json::from_value(json!({
        "id": id, "name": name, "platforms": [6], "external_games": external
    }))
    .unwrap();
    save(&detail_path(ctx, id), &row);
}

fn cached_bucket(ctx: &SourceContext<'_>, locale: &str, prefix: &str, names: &[(u64, &str)]) {
    let bucket: BTreeMap<_, _> = names.iter().map(|(id, name)| (*id, BucketHit { name: (*name).to_owned() })).collect();
    save(&root(ctx).join("buckets/localized").join(locale).join(format!("{prefix}.json")), &bucket);
}

#[test]
fn published_regions_and_unicode_prefixes() {
    assert_eq!(prefix("  ウィッチャー3"), "ウィ");
    assert_eq!(prefix("ポータル"), "ポー");
    assert_eq!(prefix("포털"), "포털");
    assert_eq!(prefix("A B!"), "ab");
    assert_eq!(prefix("İstanbul"), "i\u{0307}");
    assert_eq!(prefix("../%/"), "@");
    assert_eq!(language_tag("JA_JP.UTF-8"), "ja-jp");
    assert_eq!(language_region("ja-jp"), Some(JA));
    assert_eq!(language_region("ko-kr"), Some(KO));
    assert_eq!(language_region("pt-br"), None);
    assert_eq!(regions("ウィッチャー", "en"), [JA]);
    assert_eq!(regions("포털", "en"), [KO]);
    assert_eq!(regions("漢字", "zh-cn"), [JA]); // possible Japanese kanji, native ID still required
    assert_eq!(regions("The Ratchet & Clank Trilogy", "en"), [EU]);
    assert_eq!(plans(&["포털"], "en"), BTreeSet::from([(KO, "포털".to_owned())]));
    assert_eq!(plans(&["ウィッチャー3"], "en"), BTreeSet::from([(JA, "ウィ".to_owned())]));
    assert!(!plans(&["Portal"], "../../unsupported").iter().any(|(locale, _)| ![EU, JA, KO].contains(locale)));
}

#[test]
fn localized_match_requires_unique_verified_native_id_and_manual_search_can_offer_candidates() {
    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    cached_bucket(&ctx, KO, "포털", &[(71, "포털"), (72, "포털"), (73, "포털")]);
    cached_game(&ctx, 71, "Portal", Some(400));
    cached_game(&ctx, 72, "Another Game", Some(777));
    cached_game(&ctx, 73, "Unknown Store Game", None);
    let mut gate = Gate::default();
    let result = recover(&mut gate, &ctx, OwnId::Steam(400), &["포털"], "en", &mut BTreeSet::new()).unwrap();
    assert!(matches!(result, Recovery::Found(row) if row.id == 71));
    let unavailable = recover(&mut gate, &ctx, OwnId::Steam(401), &["포털"], "en", &mut BTreeSet::new()).unwrap();
    assert!(matches!(unavailable, Recovery::Missing));
    let hits = manual_hits(&mut gate, &ctx, "포털", "en").unwrap();
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[&71].name, "포털");
    assert_eq!(hits[&71].score, 100);

    // Two catalogue records with the same own store ID are ambiguous.
    cached_game(&ctx, 73, "Duplicate", Some(400));
    let duplicate = recover(&mut Gate::default(), &ctx, OwnId::Steam(400), &["포털"], "en", &mut BTreeSet::new()).unwrap();
    assert!(matches!(duplicate, Recovery::Ambiguous));
}

#[test]
fn new_language_retries_negative_match_cache_without_discarding_raw_records() {
    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let query = "Portal Local";
    let source = SourceGame {
        title: query.into(),
        metadata_store_id: Some("steam-400".into()),
        language: Some("ja-JP".into()),
        ..Default::default()
    };
    for prefix in aliases::native_buckets(query) {
        save(&root(&ctx).join("buckets").join(format!("{prefix}.json")), &BTreeMap::<u64, BucketHit>::new());
    }
    cached_bucket(&ctx, JA, "po", &[(71, query)]);
    cached_game(&ctx, 71, "Portal", Some(400));
    let own = Some(OwnId::Steam(400));
    let old = MatchCache {
        key: MatchKey {
            identity: "steam-400".into(),
            title: query.into(),
            year: None,
            igdb_id: None,
            steam_title: None,
            overlay_title: None,
            localized_language: "en".into(),
        },
        value: None,
    };
    // A cached miss from another language must not prevent localised lookup.
    save(&match_path(&ctx, &old.key, own), &old);
    let (row, how) = crate::gamedb::recovery_tests::offline_gate().lookup(&ctx, &source, own).unwrap().unwrap();
    assert_eq!(row.id, 71);
    assert_eq!(how, MatchedBy::SteamId);
    assert!(detail_path(&ctx, 71).exists());
}
