use super::*;
use serde_json::{json, Value};

fn row(id: u64, name: &str, source: u32, uid: &str) -> Value {
    json!({
        "id": id, "name": name, "slug": "deus-ex", "platforms": [6],
        "external_games": [{"uid": uid, "external_game_source": {"id": source, "name": "store"}}],
        "collections": [{"id": 1, "name": "Deus Ex"}],
        "franchises": [{"id": 2, "name": "Broader franchise"}],
        "release_dates": [{"date": 1325376000, "y": 2012}, {"date": 962323200, "y": 2000}]
    })
}

fn parse(value: Value) -> Game {
    serde_json::from_value(value).unwrap()
}

fn game(title: &str, key: Option<&str>, year: Option<i32>) -> SourceGame {
    SourceGame { title: title.into(), metadata_store_id: key.map(str::to_owned), year, ..Default::default() }
}

#[test]
fn published_bucket_algorithm_and_edition_aliases() {
    for (title, bucket) in [("Deus Ex", "de"), ("A Way Out", "a"), ("!a", "a"), ("Élan", "@"), ("", "@")] {
        assert_eq!(bucket_of(title), bucket);
    }
    assert!(title_keys("Deus Ex™: Game of the Year Edition").contains("deus ex"));
    assert!(!title_keys("Deus Ex: Human Revolution").contains("deus ex"));
}

#[test]
fn numeral_aliases_keep_sequel_numbers_and_whole_words() {
    for (a, b) in [
        ("Assassin's Creed 2", "Assassin's Creed II"),
        ("Duke Nukem 2", "Duke Nukem II"),
        ("The Guild II", "The Guild 2"),
        ("Warhammer 40,000: Space Marine 2", "Warhammer 40,000: Space Marine II"),
        ("Final Fantasy VII: Remake", "Final Fantasy 7: Remake"),
        ("Street Fighter V", "Street Fighter 5"),
        ("Assassin's Creed 2 Deluxe Edition", "Assassin's Creed II"),
    ] {
        assert!(!title_keys(a).is_disjoint(&title_keys(b)), "{a} / {b}");
    }
    for (a, b) in
        [("Final Fantasy VII", "Final Fantasy VIII"), ("Duke Nukem II", "Duke Nukem"), ("Mix II", "M2 II"), ("CIV Arena", "C4 Arena")]
    {
        assert!(title_keys(a).is_disjoint(&title_keys(b)), "{a} / {b}");
    }
    assert_eq!(numeral_key("mega man x", false), "mega man x");
    assert_eq!(numeral_key("i am alive", false), "i am alive");
    assert_eq!(numeral_key("a mix of games", true), "a mix of games");
}

#[test]
fn leading_numerals_have_counterpart_buckets_and_manual_search_ranks_aliases() {
    assert_eq!(title_buckets("7 Days to Die"), BTreeSet::from(["7".to_owned(), "vi".to_owned()]));
    assert_eq!(title_buckets("XIII"), BTreeSet::from(["13".to_owned(), "xi".to_owned()]));
    assert_eq!(title_buckets("Assassin's Creed 2"), BTreeSet::from(["as".to_owned()]));
    assert_eq!(search_score("Assassin's Creed 2", "Assassin's Creed 2"), 100);
    assert_eq!(search_score("Assassin's Creed 2", "Assassin's Creed II"), 99);
    assert_eq!(search_score("Mega Man X", "Mega Man 10"), 99);
    assert!(search_score("Final Fantasy 7", "Final Fantasy VII: Remake") >= MIN_MATCH_SCORE);
    assert!(search_score("Final Fantasy 7", "Final Fantasy VIII") < 99);
}

#[test]
fn numeral_matches_use_native_id_or_review_and_never_override_exact_titles() {
    let own = game("Assassin's Creed 2", Some("steam-33230"), None);
    let exact_wrong = parse(row(1, "Assassin's Creed 2", 1, "111"));
    let alias_right = parse(row(127, "Assassin's Creed II", 1, "33230"));
    let found = choose(&own, own_id(&own), &[exact_wrong.clone(), alias_right.clone()]).unwrap();
    assert_eq!(found.id, 127);
    assert_eq!(found.how, MatchedBy::SteamId);
    let no_id = game("Assassin's Creed 2", None, Some(2000));
    let fuzzy = choose(&no_id, None, std::slice::from_ref(&alias_right)).unwrap();
    assert_eq!(fuzzy.how, MatchedBy::FuzzyTitle); // even a known year does not make it sure
    let exact = choose(&no_id, None, &[exact_wrong, alias_right.clone()]).unwrap();
    assert_eq!(exact.id, 1);
    assert_eq!(exact.how, MatchedBy::ExactTitle);
    assert!(choose(&no_id, None, &[alias_right.clone(), parse(row(128, "Assassin's Creed II", 5, "999"))]).is_none());
    let another_id = game("Assassin's Creed 2", Some("steam-33231"), None);
    assert!(choose(&another_id, own_id(&another_id), std::slice::from_ref(&alias_right)).is_none());
    let another_year = game("Assassin's Creed 2", None, Some(2010));
    assert!(choose(&another_year, None, &[alias_right]).is_none());
    let no_id = game("Mega Man X", None, None);
    let ten = parse(row(10, "Mega Man 10", 1, "42"));
    assert!(choose(&no_id, None, std::slice::from_ref(&ten)).is_none());
    let own = game("Mega Man X", Some("steam-42"), None);
    assert_eq!(choose(&own, own_id(&own), &[ten]).unwrap().how, MatchedBy::SteamId);
    assert!(choose(&game("I Am Alive", None, None), None, &[parse(row(1, "1 Am Alive", 1, "42"))]).is_none());
}

#[test]
fn numeric_alias_reuses_verified_cached_records() {
    use crate::http::{Endpoints, Http};
    use heronite_data::paths::DataPaths;

    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let owned = game("Assassin's Creed 2", Some("steam-33230"), None);
    let id = own_id(&owned);
    save(&root(&ctx).join("buckets/as.json"), &BTreeMap::from([(127, BucketHit { name: "Assassin's Creed II".into() })]));
    save(&detail_path(&ctx, 127), &parse(row(127, "Assassin's Creed II", 1, "33230")));
    // Both raw records come from the existing cache; no service requests.
    let (found, how) = recovery_tests::offline_gate().lookup(&ctx, &owned, id).unwrap().unwrap();
    assert_eq!(found.id, 127);
    assert_eq!(how, MatchedBy::SteamId);
    assert!(root(&ctx).join("matches-v1/steam-33230.json").exists());
    let (cached, how) = recovery_tests::offline_gate().lookup(&ctx, &owned, id).unwrap().unwrap();
    assert_eq!((cached.id, how), (127, MatchedBy::SteamId));
}

#[test]
fn punctuation_brand_and_year_aliases_preserve_substantive_title_words() {
    for (a, b) in [
        ("F.E.A.R.", "FEAR"),
        ("S.T.A.L.K.E.R. 2", "STALKER 2"),
        ("Bio™Shock", "BioShock"),
        ("Disney™•Pixar Toy Story 3: The Video Game", "Toy Story 3: The Video Game"),
        ("Nickelodeon's Test Racers", "Test Racers"),
        ("Spore Creepy & Cute", "Spore: Creepy and Cute"),
        ("Dead Space (2008)", "Dead Space"),
        ("System Shock® 2 [1999]", "System Shock 2"),
        ("Lord of the Rings: War in the North", "The Lord of the Rings: War in the North"),
        ("Witcher 3, The", "The Witcher 3"),
        ("Tomb Raider I (1996)", "Tomb Raider"),
        ("Tomb Raider I", "Tomb Raider"),
        ("Tomb Raider IV: The Last Revelation", "Tomb Raider: The Last Revelation"),
        ("Total War: MEDIEVAL II – Definitive Edition", "Medieval II: Total War"),
    ] {
        assert!(!aliases::native_keys(a).is_disjoint(&aliases::native_keys(b)), "{a} / {b}");
        assert!(aliases::manual_score(a, b) >= 98);
    }
    for (a, b) in [
        ("F.E.A.R.", "Fear 2"),
        ("F.E.A.R.", "F.E.A.R. Extraction Point"),
        ("A B C", "ABC"),
        ("LEGO® 2K Drive", "2K Drive"),
        ("F1 2020", "F1"),
        ("Tomb Raider IV", "Tomb Raider"),
        ("Cave Story+", "Cave Story 2"),
        ("Game (1880)", "Game"),
    ] {
        assert!(aliases::native_keys(a).is_disjoint(&aliases::native_keys(b)), "{a} / {b}");
    }
    assert!(aliases::native_buckets("F.E.A.R.").contains("fe"));
    assert!(aliases::native_buckets("FEAR").contains("f"));
    assert!(aliases::native_buckets("Disney•Pixar Toy Story 3").contains("to"));
    assert!(aliases::native_buckets("Toy Story 3").contains("di"));
    assert!(aliases::native_buckets("Test Racers").contains("ni"));
    assert!(aliases::native_buckets("Lord of the Rings").contains("th"));
    assert!(aliases::native_buckets("The Lord of the Rings").contains("lo"));
    assert!(aliases::native_buckets("Total War: MEDIEVAL II – Definitive Edition").contains("me"));
}

#[test]
fn related_names_are_native_recovery_only_and_keep_sequels_distinct() {
    assert!(aliases::related("F.E.A.R.", "F.E.A.R. Extraction Point"));
    assert!(aliases::related("F.E.A.R.", "F.E.A.R. Perseus Mandate"));
    assert!(aliases::related("HELLDIVERS™ Dive Harder Edition", "Helldivers"));
    assert!(aliases::related("SPORE™ Creepy & Cute Parts Pack", "Spore: Creepy and Cute"));
    assert!(aliases::related("Tomb Raider III (1998)", "Tomb Raider III: Adventures of Lara Croft"));
    assert!(!aliases::related("F.E.A.R.", "F.E.A.R. 2: Project Origin"));
    assert!(!aliases::related("F.E.A.R.", "F.E.A.R. II: Project Origin"));
    assert!(!aliases::related("F.E.A.R.", "Fear: Unrelated"));
    assert!(!aliases::related("F.E.A.R.", "F.E.A.Rsome Quest"));
    let owned = game("F.E.A.R.", Some("steam-21110"), None);
    let mut no_id = row(202149, "F.E.A.R.", 1, "999");
    no_id["external_games"] = json!([]);
    let no_id = parse(no_id);
    assert_eq!(choose(&owned, own_id(&owned), std::slice::from_ref(&no_id)).unwrap().how, MatchedBy::FuzzyTitle);
    assert!(choose(&owned, own_id(&owned), &[no_id.clone(), parse(row(517, "F.E.A.R.", 1, "21090"))]).is_none());
    let not_a_conflict = parse(row(520, "F.E.A.R. 2: Project Origin", 1, "16450"));
    assert_eq!(choose(&owned, own_id(&owned), &[no_id, not_a_conflict]).unwrap().how, MatchedBy::FuzzyTitle);
    assert!(choose(&game("F.E.A.R.", None, None), None, &[parse(row(518, "F.E.A.R. Extraction Point", 1, "21110"))]).is_none());
}

#[test]
fn plus_notation_is_substantive_without_a_verified_id() {
    let base = parse(row(1, "Cave Story", 1, "123"));
    let enhanced = parse(row(2, "Cave Story+", 1, "456"));
    let plain = game("Cave Story+", None, None);
    assert!(choose(&plain, None, std::slice::from_ref(&base)).is_none());
    assert_eq!(choose(&plain, None, &[base.clone(), enhanced]).unwrap().id, 2);
    let verified = game("Cave Story+", Some("steam-123"), None);
    assert_eq!(choose(&verified, own_id(&verified), &[base]).unwrap().how, MatchedBy::SteamId);
    assert!(compatible_plus("DOOM + DOOM II", "Doom＋Doom 2"));
    assert!(!compatible_plus("DOOM + DOOM II", "DOOM DOOM II"));
}

#[test]
fn cached_store_title_is_bound_to_its_own_app_id() {
    use crate::http::{Endpoints, Http};
    use heronite_data::paths::DataPaths;

    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    let game = game("F.E.A.R.", Some("steam-21110"), None);
    let own = own_id(&game);
    assert!(cached_steam_title(&ctx, &game, own).is_none());
    let path = paths.steam_details("21110", "english");
    save(&path, &json!({"steamAppId":"21090","name":"F.E.A.R."}));
    assert!(cached_steam_title(&ctx, &game, own).is_none());
    save(&path, &json!({"steamAppId":"21110","name":"F.E.A.R.: Extraction Point "}));
    assert_eq!(cached_steam_title(&ctx, &game, own).as_deref(), Some("F.E.A.R.: Extraction Point"));
    assert!(cached_steam_title(&ctx, &game, Some(OwnId::Gog(21110))).is_none());
}

#[test]
fn raw_spelling_and_new_cached_store_title_retry_recent_misses() {
    use crate::http::{Endpoints, Http};
    use heronite_data::paths::DataPaths;

    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    save(
        &root(&ctx).join("buckets/f.json"),
        &BTreeMap::from([(517, BucketHit { name: "F.E.A.R.".into() }), (518, BucketHit { name: "F.E.A.R. Extraction Point".into() })]),
    );
    save(&detail_path(&ctx, 517), &parse(row(517, "F.E.A.R.", 1, "21090")));
    save(&detail_path(&ctx, 518), &parse(row(518, "F.E.A.R. Extraction Point", 1, "21110")));
    // Test raw spelling specifically: identical normalized title, but a
    // different match cache key. A verified primary row is enough here.
    let base = game("F.E.A.R.", Some("steam-21090"), None);
    let base_own = own_id(&base);
    let key = MatchKey {
        identity: "steam-21090".into(),
        title: "F E A R".into(),
        year: None,
        igdb_id: None,
        steam_title: None,
        overlay_title: None,
        localized_language: localized::game_language(&base),
    };
    let path = match_path(&ctx, &key, base_own);
    save(&path, &MatchCache { key, value: None });
    assert_eq!(normalize_title("F E A R"), normalize_title(&base.title));
    assert_eq!(recovery_tests::offline_gate().lookup(&ctx, &base, base_own).unwrap().unwrap().0.id, 517);
    // Cache a new miss for this exact raw title, then the ordinary Steam
    // details reader supplies its full store title. No remote Steam calls.
    let owned = game("F.E.A.R.", Some("steam-21110"), None);
    let own = own_id(&owned);
    let key = MatchKey {
        identity: "steam-21110".into(),
        title: owned.title.clone(),
        year: None,
        igdb_id: None,
        steam_title: None,
        overlay_title: None,
        localized_language: localized::game_language(&owned),
    };
    let path = match_path(&ctx, &key, own);
    save(&path, &MatchCache { key, value: None });
    save(&paths.steam_details("21110", "english"), &json!({"steamAppId":"21110","name":"F.E.A.R.: Extraction Point"}));
    let (row, how) = recovery_tests::offline_gate().lookup(&ctx, &owned, own).unwrap().unwrap();
    assert_eq!(row.id, 518);
    assert_eq!(how, MatchedBy::SteamId);
    let new = fresh::<MatchCache>(&path, FRESH).unwrap();
    assert_eq!(new.key.steam_title.as_deref(), Some("F.E.A.R.: Extraction Point"));
}

#[test]
fn stale_detail_name_does_not_override_an_identical_native_id() {
    use crate::http::{Endpoints, Http};
    use heronite_data::paths::DataPaths;

    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(tmp.path());
    let http = Http::new(Endpoints::default());
    let ctx = SourceContext::new(&paths, &http);
    save(&detail_path(&ctx, 517), &parse(row(517, "Previous Title", 1, "21090")));
    let hit = BucketHit { name: "F.E.A.R.".into() };
    let cached = Gate::default().title_detail(&ctx, 517, &hit, Some(OwnId::Steam(21090)), |name| name == "F.E.A.R.").unwrap();
    assert_eq!(cached.id, 517);
    assert_eq!(cached.name, "Previous Title");
}

#[test]
fn native_id_wins_and_same_store_contradictions_are_never_title_matches() {
    let g = game("Deus Ex", Some("steam-6910"), Some(2000));
    let wrong = parse(row(1, "Deus Ex", 1, "999"));
    let other_store = parse(row(2, "Deus Ex", 5, "6910"));
    let correct = parse(row(3, "Deus Ex", 1, "6910"));
    let chosen = choose(&g, own_id(&g), &[wrong.clone(), other_store.clone(), correct.clone()]).unwrap();
    assert_eq!(chosen.id, 3);
    assert_eq!(chosen.how, MatchedBy::SteamId);
    assert!(choose(&g, own_id(&g), &[wrong]).is_none());
    assert_eq!(choose(&g, own_id(&g), &[other_store]).unwrap().how, MatchedBy::FuzzyTitle);
    assert!(choose(&g, own_id(&g), &[correct, parse(row(4, "Deus Ex", 1, "6910"))]).is_none());
    let gog = game("Deus Ex", Some("gog-1207659000"), None);
    let rows = [parse(row(1, "Deus Ex", 1, "1207659000")), parse(row(2, "Deus Ex", 5, "1207659000"))];
    assert_eq!(choose(&gog, own_id(&gog), &rows).unwrap().id, 2);
}

#[test]
fn title_fallback_requires_unique_exact_pc_and_compatible_year() {
    let g = game("Deus Ex", None, Some(2000));
    let right = parse(row(1, "Deus Ex", 5, "100"));
    let mut value = row(2, "Deus Ex", 1, "123");
    value["release_dates"] = json!([{"y": 2016}]);
    let wrong_year = parse(value.clone());
    value["platforms"] = json!([9]);
    value["external_games"] = json!([]);
    value["release_dates"] = json!([{"y": 2000}]);
    let console = parse(value);
    assert_eq!(choose(&g, None, &[right.clone(), wrong_year, console]).unwrap().id, 1);
    assert!(choose(&g, None, &[right.clone(), parse(row(3, "Deus Ex", 5, "200"))]).is_none());
    let alias = game("Deus Ex GOTY Edition", None, None);
    assert!(choose(&alias, None, std::slice::from_ref(&right)).is_none());
    let own = game("Deus Ex GOTY Edition", Some("gog-100"), None);
    assert_eq!(choose(&own, own_id(&own), &[right]).unwrap().how, MatchedBy::Game);
}

#[test]
fn official_id_is_trusted_but_not_when_native_id_disagrees() {
    let mut g = game("Deus Ex", Some("steam-6910"), None);
    g.igdb_id = Some(10);
    let row_by_id = parse(row(10, "Deus Ex", 5, "100"));
    let by_title = parse(row(11, "Deus Ex", 5, "200"));
    assert_eq!(choose(&g, own_id(&g), &[row_by_id, by_title]).unwrap().how, MatchedBy::SourceId);
    assert!(choose(&g, own_id(&g), &[parse(row(10, "Deus Ex", 1, "111"))]).is_none());
}

#[test]
fn own_identity_is_not_a_link_to_some_steam_game() {
    let mut game = SourceGame { steam_app_id: Some("6910".into()), ..Default::default() };
    assert_eq!(own_id(&game), None);
    game.metadata_store_id = Some("steam-6910".into());
    assert_eq!(own_id(&game), Some(OwnId::Steam(6910)));
    game.metadata_store_id = Some("gog-1161825231".into());
    assert_eq!(own_id(&game), Some(OwnId::Gog(1161825231)));
    game.emulated = true;
    assert_eq!(own_id(&game), None);
}

#[test]
fn releases_and_series_respect_uncertainty() {
    let mut value = row(1, "Deus Ex", 1, "6910");
    value["release_dates"] = json!([{"date": 0}, {"y": 1999}, {"date": 962323200, "y": 2000}]);
    value["collections"] = json!([{"name": "Deus Ex"}, {"name": "Other series"}]);
    let ambiguous = parse(value.clone()).candidate("game", "runner", MatchedBy::SteamId, &Platforms::new());
    assert_eq!(ambiguous.metadata.release_date.as_deref(), Some("1999"));
    assert_eq!(ambiguous.metadata.series, None);
    assert_eq!(ambiguous.series_options, ["Deus Ex", "Other series"]);
    assert!(ambiguous.series_needs_review);
    value["collections"] = json!([]);
    let fallback = parse(value).candidate("game", "runner", MatchedBy::SteamId, &Platforms::new());
    assert_eq!(fallback.metadata.series.as_deref(), Some("Broader franchise"));
    assert!(fallback.series_needs_review);
}

#[test]
fn live_shape_maps_available_fields_without_invented_roles_or_ids() {
    let mut value = row(41, "Deus Ex", 1, "6910");
    value["summary"] = json!("An immersive adventure");
    value["involved_companies"] =
        json!([{"company":{"id":10,"name":"Studio"},"developer":true},{"company":{"id":11,"name":"Porting company"},"developer":false}]);
    value["genres"] = json!([{"name":"Shooter"}]);
    value["themes"] = json!([{"name":"Science fiction"}]);
    value["game_modes"] = json!([{"name":"Single player"}]);
    value["aggregated_rating"] = json!(91.2);
    value["rating"] = json!(55.1);
    value["age_ratings"] = json!([{"organization":{"name":"ESRB"},"rating_category":{"rating":"M"}}]);
    value["cover"] = json!({"url":"//images.igdb.com/igdb/image/upload/t_thumb/co123.jpg"});
    value["artworks"] =
        json!([{"url":"https://arbitrary.example/fake.jpg"},{"url":"//images.igdb.com/igdb/image/upload/t_thumb/ar123.jpg"}]);
    value["screenshots"] = json!([{"url":"//images.igdb.com/igdb/image/upload/t_thumb/sc123.jpg"},{"url":"//images.igdb.com/igdb/image/upload/t_thumb/../../bad.jpg"}]);
    let platforms = serde_json::from_value(json!({"6":{"id":6,"name":"PC (Microsoft Windows)"}})).unwrap();
    let row = parse(value.clone());
    let c = row.candidate("owned", "steam", MatchedBy::SteamId, &platforms);
    assert_eq!(c.match_id.as_deref(), Some("41"));
    assert_eq!(c.metadata.title.as_deref(), Some("Deus Ex"));
    assert_eq!(c.metadata.description.as_deref(), Some("An immersive adventure"));
    assert_eq!(c.metadata.release_date.as_deref(), Some("2000-06-30"));
    assert_eq!(c.metadata.developers, ["Studio"]);
    assert!(c.metadata.publishers.is_empty() && c.metadata.features.is_empty());
    assert_eq!(c.metadata.genres, ["Shooter"]);
    assert_eq!(c.metadata.themes, ["Science fiction"]);
    assert_eq!(c.metadata.game_modes, ["Single player"]);
    assert_eq!(c.metadata.platforms, ["PC (Microsoft Windows)"]);
    assert_eq!(c.metadata.series.as_deref(), Some("Deus Ex"));
    assert_eq!(c.metadata.critic_score.unwrap().get(), 91.0);
    assert_eq!(c.metadata.age_ratings.len(), 1);
    assert_eq!(c.metadata.cover_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_original/co123.jpg"));
    assert_eq!(c.metadata.hero_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_original/ar123.jpg"));
    assert_eq!(c.hit().thumb_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_cover_small/co123.jpg"));
    assert_eq!(c.metadata.websites, ["https://www.igdb.com/games/deus-ex"]);
    assert!(c.metadata.steam_app_id.is_none() && c.metadata.igdb_id.is_none() && c.metadata.igdb_slug.is_none());
    let media = row.media(false);
    assert_eq!(media.screenshots.len(), 1);
    assert_eq!(media.screenshots[0].thumb, "https://images.igdb.com/igdb/image/upload/t_screenshot_med/sc123.jpg");
    assert_eq!(media.screenshots[0].full, "https://images.igdb.com/igdb/image/upload/t_1080p/sc123.jpg");
    assert!(media.videos.is_empty());
    value["themes"] = json!([{"id":42,"name":"Erotic"}]);
    let adult = parse(value);
    let candidate = adult.candidate("owned", "steam", MatchedBy::SteamId, &platforms);
    assert_eq!(candidate.adult_pictures, ["cover", "hero"]);
    let mut hit = candidate.hit();
    assert!(hit.thumb_adult);
    hit.drop_adult();
    assert!(hit.thumb_url.is_none());
    assert!(adult.media(false).screenshots.is_empty());
    assert_eq!(adult.media(true).screenshots.len(), 1);
}

#[test]
fn artwork_uses_validated_ids_and_full_screenshot_as_hero_fallback() {
    let mut value = row(41, "Deus Ex", 1, "6910");
    value["cover"] = json!({"image_id":"../invalid","url":"https://untrusted.example/cover.jpg"});
    value["artworks"] = json!([{"image_id":"bad/id"},{"url":"https://images.igdb.com/igdb/image/upload/t_thumb/bad.jpg?x=1"}]);
    value["screenshots"] = json!([{"url":"https://images.igdb.com/igdb/image/upload/t_thumb/../bad.jpg"},{"image_id":"sc_1-2"}]);
    let candidate = parse(value.clone()).candidate("owned", "steam", MatchedBy::SteamId, &Platforms::new());
    assert!(candidate.metadata.cover_url.is_none());
    assert!(candidate.hit().thumb_url.is_none());
    assert_eq!(candidate.metadata.hero_url.as_deref(), Some("https://images.igdb.com/igdb/image/upload/t_original/sc_1-2.jpg"));
    value["screenshots"] = json!([]);
    let candidate = parse(value).candidate("owned", "steam", MatchedBy::SteamId, &Platforms::new());
    assert!(candidate.metadata.hero_url.is_none());
}
