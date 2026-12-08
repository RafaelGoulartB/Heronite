use super::super::{choose, own_id, Game};
use super::*;
use crate::sources::SourceGame;
use crate::types::MatchedBy;
use serde_json::json;

fn aliases(a: &str, b: &str) -> bool {
    !native_keys(a).is_disjoint(&native_keys(b))
}

#[test]
fn first_only_and_wrapped_subtitle_ordinals_are_native_aliases() {
    for (a, b) in [
        ("Tomb Raider I", "Tomb Raider"),
        ("Tomb Raider 1", "Tomb Raider"),
        ("Tomb Raider (I)", "Tomb Raider"),
        ("Tomb Raider (VI): The Angel of Darkness (2003)", "Tomb Raider: The Angel of Darkness"),
        ("Tomb Raider (4) - The Last Revelation", "Tomb Raider: The Last Revelation"),
        ("Wasteland 1 - The Original Classic", "Wasteland"),
        ("Warhammer 40,000: Dawn of War - Anniversary Edition", "Warhammer 40,000: Dawn of War - Game of the Year Edition"),
    ] {
        assert!(aliases(a, b), "{a} / {b}");
        assert!(manual_score(a, b) >= 98);
    }
    for (a, b) in [
        ("Tomb Raider II", "Tomb Raider"),
        ("Tomb Raider X", "Tomb Raider"),
        ("Tomb Raider (VI): The Angel of Darkness", "Tomb Raider"),
        ("Wasteland 2 - The Original Classic", "Wasteland"),
        ("Wasteland 1 - A Different Subtitle", "Wasteland"),
        ("Doom III-I", "Doom III"),
    ] {
        assert!(!aliases(a, b), "{a} / {b}");
    }
}

#[test]
fn explicit_short_ranges_retain_all_installments() {
    assert!(aliases("Tomb Raider I-III Remastered", "Tomb Raider I•II•III Remastered"));
    assert!(aliases("Tomb Raider IV-VI Remastered", "Tomb Raider IV•V•VI Remastered"));
    assert!(aliases("Tomb Raider 4–6 Remastered", "Tomb Raider IV•V•VI Remastered"));
    let longer = "Tomb Raider I-III Remastered Starring Lara Croft";
    let provider = "Tomb Raider I•II•III Remastered";
    assert!(related(longer, provider));
    assert!(related(provider, longer));
    assert!(manual_score(longer, provider) >= 97);
    for other in ["Tomb Raider I•II Remastered", "Tomb Raider I•II•IV Remastered", "Tomb Raider I-IV Remastered"] {
        assert!(!aliases("Tomb Raider I-III Remastered", other));
        assert!(!related("Tomb Raider I-III Remastered", other));
    }
    assert!(!aliases("Tomb Raider I-III: Remastered", "Tomb Raider I: Remastered"));
    assert!(expanded_range("F1 2000–2003").is_none());
    assert!(expanded_range("Series I-VI").is_none());
    assert!(expanded_range("Series III-I").is_none());
}

#[test]
fn episode_structure_retains_franchise_number_and_subtitle() {
    for (a, b) in [
        ("Strong Bad Episode 1: Homestar Ruiner", "Strong Bad's Cool Game for Attractive People Episode 1: Homestar Ruiner"),
        ("Strong Bad Episode 2: Strong Badia the Free", "Strong Bad's Cool Game for Attractive People Episode 2: Strong Badia the Free"),
        ("Strong Bad Episode 3: Baddest of the Bands", "Strong Bad's Cool Game for Attractive People Episode 3: Baddest of the Bands"),
        (
            "Strong Bad Episode 4: Dangeresque 3",
            "Strong Bad's Cool Game for Attractive People Episode 4: Dangeresque 3 - The Criminal Projective",
        ),
        ("Strong Bad Episode 5: 8-Bit Is Enough", "Strong Bad's Cool Game for Attractive People Episode 5: 8-Bit is Enough"),
        ("Back to the Future: Ep 2 - Get Tannen!", "Back to the Future: The Game Episode 2: Get Tannen!"),
    ] {
        assert!(related(a, b), "{a} / {b}");
        assert!(related(b, a));
        assert!(manual_score(a, b) >= 97);
    }
    let shortened = "Strong Bad Episode 4: Dangeresque 3";
    for other in [
        "Strong Bad's Cool Game for Attractive People Episode 5: Dangeresque 3",
        "Strong Bad's Cool Game for Attractive People Episode 4: Dangeresque 2",
        "Strong Bad's Cool Game for Attractive People Episode 4: Dangeresque 3 Unmarked Extension",
        "Another Franchise Episode 4: Dangeresque 3",
        "Strong Bad's Cool Game for Attractive People Season 1: Dangeresque 3",
    ] {
        assert!(!related(shortened, other), "{other}");
    }
}

#[test]
fn overflow_subset_requires_a_real_subtitle_delimiter() {
    assert!(explicit_delimiter_related("DOOM II", "Doom II: Hell on Earth"));
    assert!(explicit_delimiter_related("Doom 2 - Hell on Earth", "DOOM II"));
    assert!(!explicit_delimiter_related("DOOM II", "Doom II Enhanced"));
    assert!(!explicit_delimiter_related("DOOM II", "Doom II + Master Levels"));
    assert!(!explicit_delimiter_related("DOOM", "Doom II: Hell on Earth"));
    assert!(!explicit_delimiter_related("DOOM II", "Doom III: Hell on Earth"));
}

#[test]
fn new_retrieval_aliases_are_not_automatic_unverified_title_matches() {
    for (store_title, catalogue_title, app, game) in [
        ("Tomb Raider I", "Tomb Raider", 224960, 912),
        ("Tomb Raider (VI): The Angel of Darkness (2003)", "Tomb Raider: The Angel of Darkness", 225020, 1159),
        ("Tomb Raider I-III Remastered Starring Lara Croft", "Tomb Raider I•II•III Remastered", 2478970, 266683),
        ("Strong Bad Episode 5: 8-Bit Is Enough", "Strong Bad's Cool Game for Attractive People Episode 5: 8-Bit is Enough", 8380, 50173),
        ("Warhammer 40,000: Dawn of War - Anniversary Edition", "Warhammer 40,000: Dawn of War - Game of the Year Edition", 4570, 28981),
    ] {
        let row: Game = serde_json::from_value(json!({"id":game,"name":catalogue_title,"platforms":[6],"external_games":[{"uid":app.to_string(),"external_game_source":{"id":1}}]})).unwrap();
        let mut source = SourceGame { title: store_title.into(), ..Default::default() };
        assert!(choose(&source, None, std::slice::from_ref(&row)).is_none());
        source.metadata_store_id = Some(format!("steam-{app}"));
        assert_eq!(choose(&source, own_id(&source), std::slice::from_ref(&row)).unwrap().how, MatchedBy::SteamId);
        source.metadata_store_id = Some("steam-99999".into());
        assert!(choose(&source, own_id(&source), &[row]).is_none());
    }
}
