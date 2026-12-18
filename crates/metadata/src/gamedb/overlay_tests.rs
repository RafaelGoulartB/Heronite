use super::recovery_tests::{empty_buckets, offline_gate, seed_bucket, seed_game};
use super::*;
use crate::http::{Endpoints, Http};
use heronite_data::paths::DataPaths;
use serde_json::json;

fn owned(id: u32, primary: &str, overlay: Option<&str>) -> SourceGame {
    SourceGame {
        title: primary.into(),
        overlay_title: overlay.map(str::to_owned),
        metadata_store_id: Some(format!("steam-{id}")),
        language: Some("en".into()),
        ..Default::default()
    }
}

#[test]
fn real_library_labels_recover_renamed_products_with_native_proof() {
    for (native, primary, overlay, id, catalogue) in [
        (221380, "Age of Empires II (Retired)", "Age of Empires II (2013)", 2950, "Age of Empires II: HD Edition"),
        (
            8340,
            "Strong Bad's Cool Game for Attractive People: Season 1",
            "Strong Bad Episode 1: Homestar Ruiner",
            28984,
            "Strong Bad's Cool Game for Attractive People Episode 1: Homestar Ruiner",
        ),
        (
            4570,
            "Warhammer 40,000: Dawn of War - Anniversary Edition (Classic)",
            "Warhammer 40,000: Dawn of War - Anniversary Edition",
            28981,
            "Warhammer 40,000: Dawn of War - Game of the Year Edition",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path());
        let http = Http::new(Endpoints::default());
        let ctx = SourceContext::new(&paths, &http);
        let game = owned(native, primary, Some(overlay));
        let own = own_id(&game);
        empty_buckets(&ctx, primary);
        empty_buckets(&ctx, overlay);
        seed_bucket(&ctx, &bucket_of(catalogue), &[(id, catalogue.to_owned())]);
        seed_game(&ctx, id, catalogue, true, Some(native));
        save(&paths.steam_details(&native.to_string(), "english"), &json!({"steamAppId":native.to_string(),"name":primary}));
        let (row, how) = offline_gate().lookup(&ctx, &game, own).unwrap().unwrap();
        assert_eq!((row.id, how), (id, MatchedBy::SteamId));
        let path = root(&ctx).join("matches-v1").join(format!("steam-{native}.json"));
        let cache = fresh::<MatchCache>(&path, FRESH).unwrap();
        assert_eq!(cache.key.overlay_title.as_deref(), Some(overlay));
        assert_eq!(cache.key.steam_title.as_deref(), Some(primary));
        assert!(detail_path(&ctx, id).exists());
        assert_eq!(offline_gate().lookup(&ctx, &game, own).unwrap().unwrap().0.id, id);
    }
}

#[test]
fn overlay_hint_is_raw_distinct_and_never_used_as_a_title_guess() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let mut game = owned(123, "Parent Label", Some("Actual Expansion"));
    let own = own_id(&game);
    empty_buckets(&ctx, &game.title);
    empty_buckets(&ctx, "Actual Expansion");
    seed_bucket(&ctx, "ac", &[(1, "Actual Expansion".into())]);
    seed_game(&ctx, 1, "Actual Expansion", true, Some(456));
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
    seed_game(&ctx, 1, "Actual Expansion", true, None);
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
    seed_game(&ctx, 1, "Actual Expansion", true, Some(123));
    assert!(offline_gate().resolve(&ctx, &game, None, None, "en").unwrap().is_none());
    assert_eq!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().unwrap().0.id, 1);

    game.overlay_title = Some(" Parent Label ".into());
    assert!(alternate_overlay_title(&game, own, None).is_none());
    game.overlay_title = Some(" Actual Expansion ".into());
    assert!(alternate_overlay_title(&game, own, Some("Actual Expansion")).is_none());
    assert!(alternate_overlay_title(&game, None, None).is_none());
    game.title = "F.E.A.R.".into();
    game.overlay_title = Some(" F E A R ".into());
    assert_eq!(normalize_title(&game.title), normalize_title("F E A R"));
    assert_eq!(alternate_overlay_title(&game, own, None), Some("F E A R"));
}

#[test]
fn accented_bucket_recovers_only_a_complete_exact_native_set() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let game = owned(587620, "Okami HD", None);
    let own = own_id(&game);
    let catalogue = "Ōkami HD";
    assert_eq!(bucket_of(catalogue), "@");
    assert_eq!(normalize_title(catalogue), normalize_title(&game.title));
    empty_buckets(&ctx, &game.title);
    seed_bucket(&ctx, "@", &[(1, "Ōkami HD Deluxe Edition".into()), (2, "Ōkami HD".into()), (3, "Æther Test".into())]);
    seed_game(&ctx, 2, catalogue, true, Some(587620));
    assert_eq!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().unwrap().0.id, 2);
    seed_game(&ctx, 2, catalogue, true, None);
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
    assert!(offline_gate().resolve(&ctx, &game, None, None, "en").unwrap().is_none());
    seed_game(&ctx, 2, catalogue, true, Some(123));
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());

    let mut entries: Vec<_> = (1..=24).map(|id| (id, catalogue.to_owned())).collect();
    seed_bucket(&ctx, "@", &entries);
    for id in 1..=24 {
        seed_game(&ctx, id, catalogue, true, (id == 24).then_some(587620));
    }
    assert_eq!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().unwrap().0.id, 24);
    seed_game(&ctx, 1, catalogue, true, Some(587620));
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
    entries.push((25, catalogue.into()));
    seed_bucket(&ctx, "@", &entries);
    seed_game(&ctx, 24, catalogue, true, None);
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
}
