use super::*;
use crate::http::{Endpoints, Http};
use heronite_data::paths::DataPaths;
use serde_json::json;

fn owned(title: &str) -> SourceGame {
    SourceGame { title: title.into(), metadata_store_id: Some("steam-123".into()), language: Some("en".into()), ..Default::default() }
}

pub(super) fn offline_gate() -> Gate {
    Gate { blocked: Some(Instant::now() + Duration::from_secs(300)), ..Default::default() }
}

pub(super) fn empty_buckets(ctx: &SourceContext<'_>, title: &str) {
    for bucket in aliases::native_buckets(title) {
        save(&root(ctx).join("buckets").join(format!("{bucket}.json")), &Bucket::new());
    }
    save(&root(ctx).join("buckets/@.json"), &Bucket::new());
    let bucket: String = title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).take(2).collect();
    save(&root(ctx).join("buckets/localized/eu").join(format!("{bucket}.json")), &Bucket::new());
}

pub(super) fn seed_bucket(ctx: &SourceContext<'_>, bucket: &str, entries: &[(u64, String)]) {
    let hits: Bucket = entries.iter().map(|(id, name)| (*id, BucketHit { name: name.clone() })).collect();
    save(&root(ctx).join("buckets").join(format!("{bucket}.json")), &hits);
}

pub(super) fn seed_game(ctx: &SourceContext<'_>, id: u64, name: &str, pc: bool, native_id: Option<u32>) {
    let links = native_id.map_or(json!([]), |uid| json!([{"uid": uid.to_string(), "external_game_source": 1}]));
    let row: Game = serde_json::from_value(json!({
        "id": id, "name": name, "platforms": [if pc { 6 } else { 9 }], "external_games": links
    }))
    .unwrap();
    save(&detail_path(ctx, id), &row);
}

#[test]
fn crowded_exact_titles_search_the_complete_native_set() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let game = owned("DOOM");
    let own = own_id(&game);
    let entries: Vec<_> = (1..=16).map(|id| (id, game.title.clone())).collect();
    empty_buckets(&ctx, &game.title);
    empty_buckets(&ctx, "Different Title");
    seed_bucket(&ctx, "do", &entries);
    for (id, name) in &entries {
        seed_game(&ctx, *id, name, true, (*id == 16).then_some(123));
    }

    let (row, how) = offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().unwrap();
    assert_eq!((row.id, how), (16, MatchedBy::SteamId));

    let differently_named = owned("Different Title");
    let (row, how) = offline_gate().resolve(&ctx, &differently_named, own, Some("DOOM"), "en").unwrap().unwrap();
    assert_eq!((row.id, how), (16, MatchedBy::SteamId));

    seed_game(&ctx, 2, &game.title, true, Some(123));
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
    assert!(offline_gate().resolve(&ctx, &differently_named, own, Some("DOOM"), "en").unwrap().is_none());
}

#[test]
fn cached_native_decision_is_rechecked_when_detail_loses_store_link() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let game = owned("DOOM");
    let own = own_id(&game);
    empty_buckets(&ctx, &game.title);
    seed_bucket(&ctx, "do", &[(1, game.title.clone())]);
    seed_game(&ctx, 1, &game.title, true, Some(123));
    let (row, how) = offline_gate().lookup(&ctx, &game, own).unwrap().unwrap();
    assert_eq!((row.id, how), (1, MatchedBy::SteamId));
    seed_game(&ctx, 1, &game.title, true, None);
    let (row, how) = offline_gate().lookup(&ctx, &game, own).unwrap().unwrap();
    assert_eq!((row.id, how), (1, MatchedBy::FuzzyTitle));
    assert!(root(&ctx).join("matches-v1/steam-123.json").exists() && detail_path(&ctx, 1).exists());
}
