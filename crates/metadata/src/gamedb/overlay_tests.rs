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
        let path = root(&ctx).join("matches-v2").join(format!("steam-{native}.json"));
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
    // Without an owned Steam/GOG ID, do not search the overlay at all.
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
fn an_extra_title_cannot_overflow_the_original_native_alias_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let game = owned(123, "Test Racers", Some("Zombie Sled"));
    let steam = "Alpha Runner";
    let own = own_id(&game);
    let original: BTreeSet<_> = [&game.title[..], steam].into_iter().flat_map(aliases::native_buckets).collect();
    let enlarged: BTreeSet<_> = [&game.title[..], steam, "Zombie Sled"].into_iter().flat_map(aliases::native_buckets).collect();
    assert!(original.len() <= MAX_ALIAS_BUCKETS && enlarged.len() > MAX_ALIAS_BUCKETS);
    empty_buckets(&ctx, &game.title);
    empty_buckets(&ctx, steam);
    seed_bucket(&ctx, "ni", &[(1, "Nickelodeon Test Racers".into())]);
    seed_game(&ctx, 1, "Nickelodeon Test Racers", true, Some(123));
    // All overlay buckets are deliberately not seeded. Earlier verified
    // native recovery should work without requesting any of them.
    assert_eq!(offline_gate().resolve(&ctx, &game, own, Some(steam), "en").unwrap().unwrap().0.id, 1);
}

#[test]
fn changing_overlay_title_retries_a_current_negative_decision() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let mut game = owned(123, "Parent Label", Some("Old Label"));
    let own = own_id(&game);
    empty_buckets(&ctx, &game.title);
    empty_buckets(&ctx, "Old Label");
    empty_buckets(&ctx, "Actual Expansion");
    seed_bucket(&ctx, "ac", &[(1, "Actual Expansion".into())]);
    seed_game(&ctx, 1, "Actual Expansion", true, Some(123));
    let mut gate = offline_gate();
    assert!(gate.lookup(&ctx, &game, own).unwrap().is_none());
    game.overlay_title = Some("Actual Expansion".into());
    assert_eq!(gate.lookup(&ctx, &game, own).unwrap().unwrap().0.id, 1);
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
    // Unrelated rows intentionally lack detail caches. Prefix or fuzzy
    // scanning the @ bucket would attempt to fetch one and error.
    seed_bucket(&ctx, "@", &[(1, "Ōkami HD Deluxe Edition".into()), (2, "Ōkami HD".into()), (3, "Æther Test".into())]);
    seed_game(&ctx, 2, catalogue, true, Some(587620));
    assert_eq!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().unwrap().0.id, 2);
    // Exact normalized spelling alone is not native proof and the fallback
    // must not become a title match, even for a PC game.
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
    // ID 1 still matches, but the complete candidate set is oversized;
    // no truncation and no attempt to fetch uncached ID 25.
    assert!(offline_gate().resolve(&ctx, &game, own, None, "en").unwrap().is_none());
}

#[test]
fn supplementary_outage_is_not_a_negative_or_title_only_decision() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let mut game = owned(123, "Unlinked Game", None);
    let own = own_id(&game);
    empty_buckets(&ctx, &game.title);
    seed_bucket(&ctx, "un", &[(1, "Unlinked Game".into())]);
    seed_game(&ctx, 1, "Unlinked Game", true, None);
    std::fs::remove_file(root(&ctx).join("buckets/@.json")).unwrap();
    // Earlier tiers complete, but uncached @ would be unavailable on
    // cooldown. Don't cache a fuzzy title or a negative decision.
    assert!(offline_gate().lookup(&ctx, &game, own).is_err());
    let path = root(&ctx).join("matches-v2/steam-123.json");
    assert!(!path.exists());
    // A previously matched authoritative ID still works; a fuzzy title
    // is not independently authoritative.
    game.igdb_id = Some(1);
    let (row, how) = offline_gate().lookup(&ctx, &game, own).unwrap().unwrap();
    assert_eq!((row.id, how), (1, MatchedBy::SourceId));
}
