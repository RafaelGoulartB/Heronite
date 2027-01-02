use std::collections::BTreeMap;
use std::sync::Arc;

use heronite_data::collection::{filter_games_in_order, Game, RankedOrder, ViewQuery};
use heronite_data::organize::Organize;
use heronite_data::ui_state::{ExtSlotPrefs, UiState, EXT_SORT_LISTED};
use heronite_data::CollectionGame;
use heronite_ext::manifest::Manifest;
use heronite_ext::{ExtDataStore, ExtSnapshot};
use serde_json::json;

use super::{build, title_case, BuiltFrom, ExtOrder, ExtViews};
use crate::ui::hui::{contribution_slot, Contribution};

const EXT: &str = "capability-test";

const MANIFEST: &str = r#"
api = 1
id = "capability-test"
name = "Capability Test"
version = "0.1.0"
author = "T"
main = "main.js"

[[data]]
key = "handheld"
scope = "game"
type = "enum"
values = ["verified", "playable", "unsupported"]

[[data]]
key = "coop"
scope = "game"
type = "bool"

[[data]]
key = "hours"
scope = "game"
type = "number"

[[data]]
key = "deal"
scope = "game"
type = "status"

[[data]]
key = "ready"
scope = "global"
type = "bool"

[[contributes.collections]]
id = "plan"
label = "Backlog plan"
icon = "list"
from = "plan"

[[contributes.collections]]
id = "later"
label = "Later"
from = "later"
when = "data.ready"

[[contributes.filters]]
id = "handheld"
label = "Handheld"
from = "handheld"

[[contributes.filters]]
id = "coop"
label = "Co-op"
from = "coop"

[[contributes.filters]]
id = "deal"
label = "Deal"
from = "deal"

[[contributes.sorts]]
id = "hours"
label = "Hours to beat"
from = "hours"
"#;

/// The games the Collection shows; `hidden` (hidden from view) and `ghost`
/// (not in the library) are in the published list only.
const SHOWN: [&str; 4] = ["alpha", "bravo", "charlie", "delta"];

/// The test extension's manifest and what it published.
pub(in crate::collection) fn library_views() -> (Vec<Arc<Manifest>>, Arc<ExtSnapshot>) {
    let (manifests, store) = library_store();
    (manifests, store.snapshot())
}

/// [`library_views`], with the store to publish more.
fn library_store() -> (Vec<Arc<Manifest>>, ExtDataStore) {
    let manifest = heronite_ext::manifest::parse(MANIFEST).unwrap();
    let store = ExtDataStore::new();
    store.register_manifest(&manifest);
    store.publish_list(EXT, "plan", ["delta", "ghost", "bravo", "hidden"].map(str::to_owned).to_vec()).unwrap();
    for (game, value) in [("alpha", "verified"), ("bravo", "playable"), ("charlie", "unsupported"), ("hidden", "verified")] {
        store.set_game(EXT, game, "handheld", json!(value)).unwrap();
    }
    for (game, value) in [("alpha", true), ("bravo", false), ("charlie", true)] {
        store.set_game(EXT, game, "coop", json!(value)).unwrap();
    }
    for (game, value) in [("alpha", 40), ("bravo", 6), ("charlie", 12)] {
        store.set_game(EXT, game, "hours", json!(value)).unwrap();
    }
    store.set_game(EXT, "alpha", "deal", json!({ "text": "on sale" })).unwrap();
    store.set_game(EXT, "delta", "deal", json!({ "tone": "success", "text": "free" })).unwrap();
    (vec![Arc::new(manifest)], store)
}

/// [`build`] over `SHOWN`, with no switch turned off.
pub(in crate::collection) fn views_of((manifests, snapshot): &(Vec<Arc<Manifest>>, Arc<ExtSnapshot>)) -> ExtViews {
    build(manifests, snapshot, &BTreeMap::new(), &|key| SHOWN.contains(&key), &ExtViews::default())
}

fn game(key: &str) -> Game {
    let title = title_case(key);
    Arc::new(CollectionGame {
        key: key.to_owned(),
        runner: "sideload".into(),
        app_name: key.to_owned(),
        native_epic: false,
        sort_key: key.to_owned(),
        series_sort_key: None,
        title,
        source_label: "",
        installed: false,
        status_raw: None,
        status_id: String::new(),
        playtime_minutes: 0,
        first_played: None,
        last_played: None,
        favourite: false,
        recent: false,
        hidden: false,
        launch_kind: None,
        steam_app_id: None,
        steam_launch_id: None,
        steam_link: None,
        steam_copy_key: None,
        family: None,
        via_steam: false,
        facets: Default::default(),
        age_rating: None,
        game: Default::default(),
        overrides: None,
        meta: None,
        metadata: None,
        art: None,
        sessions: None,
    })
}

/// The keys of the games `keep` lets through, in `order` (else by title).
fn listed(keep: &dyn Fn(&CollectionGame) -> bool, order: Option<(&ExtOrder<'_>, bool)>) -> Vec<String> {
    let games: Vec<Game> = SHOWN.iter().map(|k| game(k)).collect();
    let rank = order.map(|(o, descending)| (move |g: &CollectionGame| o.rank(&g.key), descending));
    let by = rank.as_ref().map(|(rank, descending)| RankedOrder { rank, descending: *descending });
    filter_games_in_order(&games, &ViewQuery::default(), keep, &Organize::default(), by.as_ref())
        .into_iter()
        .map(|g| g.key.clone())
        .collect()
}

fn id(kind: Contribution, local: &str) -> String {
    contribution_slot(kind, EXT, local).1
}

#[test]
fn a_collection_holds_the_games_of_its_list_the_library_shows_in_the_lists_order() {
    let views = views_of(&library_views());
    let plan = views.collection(&id(Contribution::Collection, "plan")).unwrap();
    assert_eq!((plan.label.as_str(), plan.ext_name.as_str(), plan.offered), ("Backlog plan", "Capability Test", true));
    assert_eq!(plan.count, 2, "the game the library does not have and the hidden one are not counted");
    assert_eq!(listed(&|g| plan.has(&g.key), None), ["bravo", "delta"]);

    let mut ui = UiState::default();
    ui.toggle_smart_group(&plan.id);
    ui.ext_sort = Some(EXT_SORT_LISTED.to_owned());
    let order = views.order(&ui).expect("as listed while it is the one collection picked");
    assert_eq!(order.label(), "As listed");
    assert_eq!(listed(&|g| plan.has(&g.key), Some((&order, false))), ["delta", "bravo"]);
    assert_eq!(listed(&|g| plan.has(&g.key), Some((&order, true))), ["bravo", "delta"]);

    ui.categories.insert("RPG".into());
    assert!(views.order(&ui).is_none(), "a category beside it brings games that are not in its list");
    ui.categories.clear();
    ui.toggle_smart_group("g1");
    assert!(views.listed(&ui).is_none(), "nor with a smart group beside it");
}

#[test]
fn a_pick_narrows_once_its_data_is_published_and_while_it_is_offered() {
    let manifest = Arc::new(heronite_ext::manifest::parse(MANIFEST).unwrap());
    let store = ExtDataStore::new();
    store.register_manifest(&manifest);
    let manifests = vec![manifest];
    let gather = |before: &ExtViews| build(&manifests, &store.snapshot(), &BTreeMap::new(), &|key| SHOWN.contains(&key), before);
    let (plan, later) = (id(Contribution::Collection, "plan"), id(Contribution::Collection, "later"));
    let picked = BTreeMap::from([(id(Contribution::Filter, "coop"), "true".to_owned())]);
    let kept = |views: &ExtViews| SHOWN.into_iter().filter(|k| views.filters_keep(&picked, k)).collect::<Vec<_>>();

    // Started, its startup handler not run yet: offered (and shown picked),
    // but the Collection is not emptied meanwhile.
    let views = gather(&ExtViews::default());
    assert!(views.collection(&plan).is_some_and(|c| c.offered));
    assert!(views.narrowing(&plan).is_none());
    assert_eq!(kept(&views), SHOWN);

    store.set_game(EXT, "alpha", "coop", json!(true)).unwrap();
    store.publish_list(EXT, "plan", vec!["bravo".into()]).unwrap();
    store.publish_list(EXT, "later", vec!["bravo".into()]).unwrap();
    let views = gather(&views);
    assert_eq!(views.narrowing(&plan).map(|c| c.count), Some(1));
    assert_eq!(kept(&views), ["alpha"]);
    assert!(views.narrowing(&later).is_none(), "its when does not hold: it narrows nothing");

    // Emptied since: as strict as before, with no game.
    store.publish_list(EXT, "plan", Vec::new()).unwrap();
    store.set_game(EXT, "alpha", "coop", serde_json::Value::Null).unwrap();
    let views = gather(&views);
    assert_eq!(views.narrowing(&plan).map(|c| c.count), Some(0));
    assert!(kept(&views).is_empty());

    // Its extension does not run (off, stopped, safe mode): nothing narrows.
    assert_eq!(kept(&ExtViews::default()), SHOWN);
}

#[test]
fn a_collection_offered_once_its_when_holds() {
    let (manifests, snapshot) = library_views();
    let later = id(Contribution::Collection, "later");
    assert!(!views_of(&(manifests.clone(), snapshot.clone())).collection(&later).unwrap().offered);
    let mut ready = (*snapshot).clone();
    std::sync::Arc::make_mut(&mut ready.global).insert(format!("{EXT}.ready"), json!(true));
    assert!(build(&manifests, &ready, &BTreeMap::new(), &|_| true, &ExtViews::default()).collection(&later).unwrap().offered);
}

#[test]
fn a_switch_keeps_the_games_whose_value_is_true() {
    let views = views_of(&library_views());
    let coop = views.filter(&id(Contribution::Filter, "coop")).unwrap();
    assert!(coop.switch);
    assert_eq!(coop.choices.iter().map(|c| (c.value.as_str(), c.label.as_str(), c.count)).collect::<Vec<_>>(), [("true", "Co-op", 2)]);
    assert_eq!(coop.pick_label("true"), "Co-op");
    assert_eq!(listed(&|g| coop.keeps(&g.key, "true"), None), ["alpha", "charlie"]);
}

#[test]
fn an_enum_or_a_status_offers_one_choice_per_value() {
    let views = views_of(&library_views());
    let handheld = views.filter(&id(Contribution::Filter, "handheld")).unwrap();
    assert!(!handheld.switch);
    let choices: Vec<_> = handheld.choices.iter().map(|c| (c.value.as_str(), c.label.as_str(), c.count)).collect();
    assert_eq!(choices, [("verified", "Verified", 1), ("playable", "Playable", 1), ("unsupported", "Unsupported", 1)]);
    assert_eq!(handheld.pick_label("playable"), "Handheld: Playable");
    assert_eq!(listed(&|g| handheld.keeps(&g.key, "verified"), None), ["alpha"]);
    assert_eq!(listed(&|g| handheld.keeps(&g.key, "unsupported"), None), ["charlie"]);

    let deal = views.filter(&id(Contribution::Filter, "deal")).unwrap();
    let texts: Vec<_> = deal.choices.iter().map(|c| (c.value.as_str(), c.label.as_str())).collect();
    assert_eq!(texts, [("free", "Free"), ("on sale", "On Sale")], "a status's texts as published, sorted");
    assert_eq!(listed(&|g| deal.keeps(&g.key, "free"), None), ["delta"]);
}

#[test]
fn a_status_offers_its_most_frequent_texts_only() {
    let (manifests, store) = library_store();
    // "text 0" for 41 games, "text 1" for 40, ... "text 39" for 2.
    for t in 0..40 {
        for n in 0..41 - t {
            store.set_game(EXT, &format!("game-{t}-{n}"), "deal", json!({ "text": format!("text {t}") })).unwrap();
        }
    }
    let views = build(&manifests, &store.snapshot(), &BTreeMap::new(), &|key| key != "game-0-0", &ExtViews::default());
    let deal = views.filter(&id(Contribution::Filter, "deal")).unwrap();
    assert_eq!(deal.choices.len(), super::MAX_STATUS_CHOICES);
    let mut kept: Vec<String> = (0..32).map(|t| format!("text {t}")).collect();
    kept.sort_by(|a, b| heronite_data::text::locale_cmp(a, b));
    assert_eq!(deal.choices.iter().map(|c| c.value.clone()).collect::<Vec<_>>(), kept, "the 32 most frequent, in the texts' order");
    let count = |text: &str| deal.choices.iter().find(|c| c.value == text).map(|c| c.count);
    assert_eq!((count("text 0"), count("text 5"), count("text 31")), (Some(40), Some(36), Some(10)), "the library's games");
    assert!(deal.keeps("game-39-0", "text 39"), "a text left out of the choices still filters");
}

#[test]
fn a_sort_order_puts_the_games_without_a_value_last_both_ways() {
    let views = views_of(&library_views());
    let mut ui = UiState { ext_sort: Some(id(Contribution::Sort, "hours")), ..UiState::default() };
    let order = views.order(&ui).unwrap();
    assert_eq!(
        (order.label(), order.direction(false), order.direction(true)),
        ("Hours to beat".to_owned(), "Lowest first", "Highest first")
    );
    assert_eq!(listed(&|_| true, Some((&order, false))), ["bravo", "charlie", "alpha", "delta"]);
    assert_eq!(listed(&|_| true, Some((&order, true))), ["alpha", "charlie", "bravo", "delta"]);
    ui.ext_sort = Some("ext:gone.hours".into());
    assert!(views.order(&ui).is_none(), "one that is not offered gives the built-in sort back");
}

#[test]
fn what_the_user_switched_off_is_not_offered() {
    let (manifests, snapshot) = library_views();
    let plan = id(Contribution::Collection, "plan");
    let hours = id(Contribution::Sort, "hours");
    let off = BTreeMap::from([
        (contribution_slot(Contribution::Collection, "", "").0.to_owned(), ExtSlotPrefs { hidden: vec![plan.clone()], order: Vec::new() }),
        (contribution_slot(Contribution::Sort, "", "").0.to_owned(), ExtSlotPrefs { hidden: vec![hours.clone()], order: Vec::new() }),
        (
            contribution_slot(Contribution::Filter, "", "").0.to_owned(),
            ExtSlotPrefs { hidden: Vec::new(), order: vec![id(Contribution::Filter, "deal")] },
        ),
    ]);
    let views = build(&manifests, &snapshot, &off, &|_| true, &ExtViews::default());
    assert!(views.collection(&plan).is_none() && views.sort(&hours).is_none());
    assert!(views.collection(&id(Contribution::Collection, "later")).is_some());
    assert_eq!(views.filters.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(), ["Deal", "Handheld", "Co-op"], "in the user's order");
    let mut ui = UiState::default();
    ui.toggle_smart_group(&plan);
    ui.ext_sort = Some(hours);
    assert!(views.narrowing(&plan).is_none() && views.order(&ui).is_none(), "its pick applies nothing");
}

/// An extension that contributes nothing to the Collection.
const OTHER: &str = r#"
api = 1
id = "other"
name = "Other"
version = "0.1.0"
author = "T"
main = "main.js"

[[data]]
key = "noise"
scope = "game"
type = "number"
"#;

#[test]
fn a_publish_of_what_the_contributions_do_not_read_gathers_nothing_again() {
    let (mut manifests, store) = library_store();
    let other = Arc::new(heronite_ext::manifest::parse(OTHER).unwrap());
    store.register_manifest(&other);
    manifests.push(other);
    let mut from = BuiltFrom::default();
    let mut changed = || from.update(&manifests, &store.snapshot(), 0, 1);
    assert!(changed(), "gathered the first time");
    assert!(!changed(), "nothing moved");

    store.set_game("other", "alpha", "noise", json!(1)).unwrap();
    assert!(!changed(), "an other extension's values");
    store.publish_list(EXT, "elsewhere", vec!["alpha".into()]).unwrap();
    assert!(!changed(), "a list no collection reads");
    store.set_global(EXT, "ready", json!(false)).unwrap();
    assert!(!changed(), "a global value that leaves every when as it was");

    store.set_global(EXT, "ready", json!(true)).unwrap();
    assert!(changed(), "a when that holds now");
    store.set_game(EXT, "bravo", "coop", json!(true)).unwrap();
    assert!(changed(), "a value a filter reads");
    store.publish_list(EXT, "plan", vec!["alpha".into()]).unwrap();
    assert!(changed(), "a list a collection reads");
    assert!(from.update(&manifests, &store.snapshot(), 1, 1), "a switch of the user");
    assert!(from.update(&manifests, &store.snapshot(), 1, 2), "an other library");
    assert!(from.update(&manifests[..1], &store.snapshot(), 1, 2), "an other set of running extensions");
}

#[test]
fn only_a_change_of_what_is_picked_lists_the_games_again() {
    let (manifests, store) = library_store();
    let gather = |before: &ExtViews| build(&manifests, &store.snapshot(), &BTreeMap::new(), &|key| SHOWN.contains(&key), before);
    let before = gather(&ExtViews::default());
    let mut ui = UiState::default();
    ui.set_ext_filter(&id(Contribution::Filter, "coop"), Some("true"));
    ui.ext_sort = Some(id(Contribution::Sort, "hours"));
    ui.toggle_smart_group(&id(Contribution::Collection, "plan"));
    assert!(!gather(&before).changes_list(&before, &ui), "gathered again from the same data");

    store.set_game(EXT, "alpha", "handheld", json!("playable")).unwrap();
    store.publish_list(EXT, "later", vec!["alpha".into()]).unwrap();
    let after = gather(&before);
    assert!(!after.changes_list(&before, &ui), "a filter and a collection not picked");
    ui.set_ext_filter(&id(Contribution::Filter, "handheld"), Some("verified"));
    assert!(after.changes_list(&before, &ui), "the games of a picked filter");

    let before = after;
    store.set_game(EXT, "bravo", "hours", json!(60)).unwrap();
    let after = gather(&before);
    assert!(after.changes_list(&before, &ui), "the values of the sort order picked");
    ui.ext_sort = None;
    assert!(!after.changes_list(&before, &ui), "the same values, not picked");

    let before = after;
    store.publish_list(EXT, "plan", vec!["charlie".into()]).unwrap();
    assert!(gather(&before).changes_list(&before, &ui), "the list of a picked collection");
}

#[test]
fn games_with_equal_values_go_by_title_both_ways() {
    let (manifests, store) = library_store();
    store.set_game(EXT, "bravo", "hours", json!(12)).unwrap();
    let views = build(&manifests, &store.snapshot(), &BTreeMap::new(), &|key| SHOWN.contains(&key), &ExtViews::default());
    let ui = UiState { ext_sort: Some(id(Contribution::Sort, "hours")), ..UiState::default() };
    let order = views.order(&ui).unwrap();
    assert_eq!((order.rank("bravo"), order.rank("charlie"), order.rank("alpha"), order.rank("delta")), (Some(0), Some(0), Some(1), None));
    assert_eq!(listed(&|_| true, Some((&order, false))), ["bravo", "charlie", "alpha", "delta"]);
    assert_eq!(listed(&|_| true, Some((&order, true))), ["alpha", "bravo", "charlie", "delta"]);
}

#[test]
fn a_value_reads_title_cased() {
    assert_eq!(title_case("verified"), "Verified");
    assert_eq!(title_case("not yet played"), "Not Yet Played");
    assert_eq!(title_case("éclair"), "Éclair");
    assert_eq!(title_case(""), "");
}
