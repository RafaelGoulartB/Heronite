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
