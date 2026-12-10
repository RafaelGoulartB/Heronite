use super::*;
use crate::http::{Endpoints, Http};
use heronite_data::paths::DataPaths;
use serde_json::json;

fn owned(title: &str) -> SourceGame {
    SourceGame { title: title.into(), metadata_store_id: Some("steam-123".into()), language: Some("en".into()), ..Default::default() }
}

pub(super) fn offline_gate() -> Gate {
    // No test should depend on a live static catalogue or silently fetch
    // missing details from outside its bounded candidate set.
    Gate { blocked: Some(Instant::now() + Duration::from_secs(300)), ..Default::default() }
}

pub(super) fn empty_buckets(ctx: &SourceContext<'_>, title: &str) {
    for bucket in aliases::native_buckets(title) {
        save(&root(ctx).join("buckets").join(format!("{bucket}.json")), &Bucket::new());
    }
    save(&root(ctx).join("buckets/@.json"), &Bucket::new());
    // Tests use English Latin-script names only.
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

    // The only native match is after the eight-candidate normal budget.
    let (row, how) = offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().unwrap();
    assert_eq!((row.id, how), (16, MatchedBy::SteamId));

    // The same widened tier is available for an authoritative cached store
    // title, when the library's own display title diverges.
    let differently_named = owned("Different Title");
    let (row, how) = offline_gate().resolve(&ctx, &differently_named, own, Some("DOOM"), "en").unwrap().unwrap();
    assert_eq!((row.id, how), (16, MatchedBy::SteamId));

    seed_game(&ctx, 2, &game.title, true, Some(123));
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
    assert!(offline_gate().resolve(&ctx, &differently_named, own, Some("DOOM"), "en").unwrap().is_none());
}

#[test]
fn oversized_exact_titles_are_neither_truncated_nor_guessed() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let game = owned("DOOM");
    let own = own_id(&game);
    empty_buckets(&ctx, &game.title);

    let entries: Vec<_> = (1..=16).map(|id| (id, game.title.clone())).collect();
    seed_bucket(&ctx, "do", &entries);
    for (id, name) in &entries {
        // Only one PC row, but no native proof, must not become a title
        // guess from the widened tier even though choose() could pick it.
        seed_game(&ctx, *id, name, *id == 16, None);
    }
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
    assert!(offline_gate().resolve(&ctx, &game, None, None, "en").unwrap().is_none());

    let entries: Vec<_> = (1..=25).map(|id| (id, game.title.clone())).collect();
    seed_bucket(&ctx, "do", &entries);
    seed_game(&ctx, 1, &game.title, true, Some(123));
    // No details beyond 16 exist on disk: even attempting an unbounded
    // fetch would error on the cooldown, and truncation would find ID 1.
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
}

#[test]
fn crowded_related_titles_scan_only_the_complete_delimited_subset() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let game = owned("DOOM II");
    let own = own_id(&game);
    empty_buckets(&ctx, &game.title);
    let mut entries: Vec<_> = (1..=30).map(|id| (id, format!("DOOM II Pack {id}"))).collect();
    entries.extend([(31, "DOOM II: Extra A".into()), (32, "DOOM II: Extra B".into()), (33, "DOOM II - Extra C".into())]);
    seed_bucket(&ctx, "do", &entries);
    for (id, name) in &entries[30..] {
        // Only the explicit subset is cached; the broader prefix must not
        // fetch any other games, nor take the first 24 sorted record IDs.
        seed_game(&ctx, *id, name, true, (*id == 33).then_some(123));
    }
    let (row, how) = offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().unwrap();
    assert_eq!((row.id, how), (33, MatchedBy::SteamId));

    seed_game(&ctx, 31, &entries[30].1, true, Some(123));
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());

    // The complete delimiter subset now exceeds the limit itself. Do not
    // pick either matching row or fetch any of the uncached new entries.
    entries.extend((34..=55).map(|id| (id, format!("DOOM II: Extra {id}"))));
    seed_bucket(&ctx, "do", &entries);
    seed_game(&ctx, 31, &entries[30].1, true, None);
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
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
    // A refreshed detail may lose its external store link. Do not reuse
    // the formerly verified decision after the native proof disappears.
    seed_game(&ctx, 1, &game.title, true, None);
    let (row, how) = offline_gate().lookup(&ctx, &game, own).unwrap().unwrap();
    assert_eq!((row.id, how), (1, MatchedBy::FuzzyTitle));
    assert!(root(&ctx).join("matches-v2/steam-123.json").exists() && detail_path(&ctx, 1).exists());
}
