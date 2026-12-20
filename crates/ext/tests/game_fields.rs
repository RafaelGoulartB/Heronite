//! Run both examples in QuickJS with the real data store, a simulated library and no network.

use std::path::Path;

use heronite_ext::manifest::{DataType, GameFieldTarget};
use heronite_ext::{ops, package, permissions, DataBatch, ExtDataStore, ExtEvent, GameRecord, Manifest};
use heronite_ext_runtime::proto::{GuestToHost, HostToGuest};
use heronite_ext_runtime::PersistentEngine;
use serde_json::{json, Value};

fn example(name: &str) -> (Manifest, PersistentEngine) {
    let pkg = package::read(&Path::new("tests/addons").join(name)).unwrap();
    let m = pkg.manifest;
    let granted = permissions::granted_modules(&m);
    let engine = PersistentEngine::activate_with_ops(&pkg.scripts, &m.main, m.memory as usize, &granted, &ops::ops_for(&granted)).unwrap();
    (m, engine)
}

fn event(req_id: u64, event: ExtEvent) -> HostToGuest {
    HostToGuest::Event { req_id, name: event.name().into(), payload: event.payload(), turn_budget_ms: 500 }
}

fn command(req_id: u64, id: &str, key: &str) -> HostToGuest {
    HostToGuest::Invoke { req_id, handler: "onCommand".into(), args: json!({"command":id, "args":{"gameKey":key}}), turn_budget_ms: 500 }
}

fn refresh(req_id: u64, key: &str) -> HostToGuest {
    command(req_id, "refresh", key)
}

fn publish(data: &ExtDataStore, m: &Manifest, args: &Value) -> Value {
    let games = serde_json::from_value(args["games"].clone()).unwrap();
    let (epoch, changed) = data.set_many(&m.id, DataBatch { games, ..Default::default() }).unwrap();
    json!({ "epoch": epoch, "changed": changed })
}

#[test]
fn steam_players_now_follows_selection_without_a_widget() {
    let (m, mut engine) = example("steam-players-now");
    let [field] = m.contributes.game_fields.as_slice() else { panic!("expected one row") };
    assert_eq!(field.target, GameFieldTarget::QuickFacts);
    let spec = serde_json::to_value(field).unwrap();
    assert_eq!(spec["format"], "grouped");
    assert_eq!(spec["icon"], "dot");
    assert_eq!(spec["tone"], "success");
    assert_eq!(spec["command"], "refresh");
    assert_eq!(spec["tooltip_from"], "updated");
    assert_eq!(m.contributes.commands[0].id, "refresh");
    assert!(m.data.iter().any(|k| k.key == field.from && k.kind == DataType::Number));
    assert!(m.contributes.widgets.is_empty() && m.permissions.background.is_none());
    assert!(ExtEvent::LibraryLoaded.should_deliver_to(&m));
    assert!(ExtEvent::SelectionChanged { keys: vec!["a".into()] }.should_deliver_to(&m));
    let granted = permissions::granted_modules(&m);
    let data = ExtDataStore::new();
    data.register_manifest(&m);
    let count = |key| data.snapshot().get_game(key, &m.id, &field.from).cloned();
    let updated = |key| data.snapshot().get_game(key, &m.id, "updated").cloned();
    let mut run = |mut turn, store: &str, response: Result<Value, String>| {
        let mut http = 0;
        loop {
            let messages = engine.handle(turn);
            let [GuestToHost::Call { call_id, op, args, .. }] = messages.as_slice() else {
                assert!(matches!(messages.as_slice(), [GuestToHost::InvokeResult { result: Ok(_), .. }]), "{messages:?}");
                return http;
            };
            assert!(ops::allowed(&granted, op));
            let result = match op.as_str() {
                "games.selected" => Ok(json!({"keys":["a"]})),
                "games.get" => Ok(json!(GameRecord {
                    key: args["key"].as_str().unwrap().into(),
                    store: store.into(),
                    steam_app_id: Some("620".into()),
                    ..Default::default()
                })),
                "http.get" => {
                    http += 1;
                    assert_eq!(args["url"], "https://api.steampowered.com/ISteamUserStats/GetNumberOfCurrentPlayers/v1/?appid=620");
                    response.clone()
                }
                "data.setMany" => {
                    let games = args["games"].as_object().unwrap();
                    assert_eq!(games.len(), 1);
                    let row = games.values().next().unwrap();
                    assert!(row.get("players").is_some() && row.get("updated").is_some());
                    assert_eq!(row["players"].is_null(), row["updated"].is_null());
                    Ok(publish(&data, &m, args))
                }
                _ => panic!("unexpected call {op}"),
            };
            turn = HostToGuest::CallReply { call_id: *call_id, result };
        }
    };
    let select = |n, key: &str| event(n, ExtEvent::SelectionChanged { keys: vec![key.into()] });
    let zero = json!({"status":200, "body":r#"{"response":{"result":1,"player_count":0}}"#});
    assert_eq!(run(event(1, ExtEvent::LibraryLoaded), "steam", Ok(zero.clone())), 1);
    assert_eq!(count("a"), Some(json!(0)));
    assert!(chrono::DateTime::parse_from_rfc3339(updated("a").unwrap().as_str().unwrap()).is_ok());
    assert_eq!(run(select(2, "a"), "steam", Ok(zero.clone())), 0, "already loaded");
    assert_eq!(run(select(3, "b"), "gog", Ok(zero)), 0, "a Steam metadata match alone is not a Steam game");
    assert_eq!(count("b"), None);
    assert_eq!(count("a"), None, "no stale count on returning to a");
    assert_eq!(updated("a"), None);
    let players = json!({"status":200, "body":r#"{"response":{"result":1,"player_count":12345}}"#});
    assert_eq!(run(select(4, "c"), "steam", Ok(players)), 1);
    assert_eq!(count("c"), Some(json!(12345)));
    assert_eq!(run(refresh(5, "c"), "steam", Err("offline".into())), 1);
    assert_eq!(count("c"), None);
    assert_eq!(updated("c"), None);
    let invalid = json!({"status":200, "body":r#"{"response":{"result":1,"player_count":-1}}"#});
    assert_eq!(run(refresh(6, "c"), "steam", Ok(invalid)), 1);
    assert_eq!(count("c"), None);
    assert_eq!(updated("c"), None);
    let unsafe_int = json!({"status":200, "body":r#"{"response":{"result":1,"player_count":9007199254740993}}"#});
    assert_eq!(run(refresh(7, "c"), "steam", Ok(unsafe_int)), 1);
    assert_eq!(count("c"), None);
    assert_eq!(updated("c"), None);
    let recovered = json!({"status":200, "body":r#"{"response":{"result":1,"player_count":83000}}"#});
    assert_eq!(run(refresh(8, "c"), "steam", Ok(recovered)), 1, "palette retry with no visible row");
    assert_eq!(count("c"), Some(json!(83000)));
    assert!(updated("c").is_some());
    assert_eq!(run(refresh(9, "c"), "steam", Ok(json!({"status":503}))), 1);
    assert_eq!(count("c"), None);
    assert_eq!(updated("c"), None);
}

#[test]
fn a_late_selection_or_count_cannot_override_a_newer_refresh() {
    let (_, mut engine) = example("steam-players-now");
    let startup = engine.handle(event(1, ExtEvent::LibraryLoaded));
    let [GuestToHost::Call { call_id, op, .. }] = startup.as_slice() else { panic!("{startup:?}") };
    assert_eq!(op, "games.selected");
    let newer = engine.handle(refresh(2, "b"));
    let [GuestToHost::Call { call_id: game, op, args, .. }] = newer.as_slice() else { panic!("{newer:?}") };
    assert_eq!(op, "games.get");
    assert_eq!(args["key"], "b");
    let late = engine.handle(HostToGuest::CallReply { call_id: *call_id, result: Ok(json!({"keys":["a"]})) });
    assert!(matches!(late.as_slice(), [GuestToHost::InvokeResult { req_id: 1, result: Ok(_), .. }]), "{late:?}");

    let fetch = engine.handle(HostToGuest::CallReply { call_id: *game, result: Ok(json!({"store":"steam", "steamAppId":"620"})) });
    let [GuestToHost::Call { call_id, op, .. }] = fetch.as_slice() else { panic!("{fetch:?}") };
    assert_eq!(op, "http.get");
    let latest = engine.handle(refresh(3, "b"));
    let [GuestToHost::Call { call_id: retry, op, .. }] = latest.as_slice() else { panic!("{latest:?}") };
    assert_eq!(op, "games.get");
    let result = Ok(json!({"status":200, "body":r#"{"response":{"result":1,"player_count":123}}"#}));
    let late = engine.handle(HostToGuest::CallReply { call_id: *call_id, result });
    assert!(matches!(late.as_slice(), [GuestToHost::InvokeResult { req_id: 2, result: Ok(_), .. }]), "{late:?}");

    // This time the displayed game changes before the manual refresh completes.
    let retry = engine.handle(HostToGuest::CallReply { call_id: *retry, result: Ok(json!({"store":"steam", "steamAppId":"620"})) });
    let [GuestToHost::Call { call_id, op, .. }] = retry.as_slice() else { panic!("{retry:?}") };
    assert_eq!(op, "http.get");
    let next = engine.handle(event(4, ExtEvent::SelectionChanged { keys: vec!["c".into()] }));
    let [GuestToHost::Call { call_id: game, args, .. }] = next.as_slice() else { panic!("{next:?}") };
    assert_eq!(args["key"], "c");
    let done = engine.handle(HostToGuest::CallReply { call_id: *game, result: Ok(json!({"store":"gog"})) });
    assert!(matches!(done.as_slice(), [GuestToHost::InvokeResult { req_id: 4, result: Ok(_), .. }]), "{done:?}");
    let result = Ok(json!({"status":200, "body":r#"{"response":{"result":1,"player_count":890}}"#}));
    let late = engine.handle(HostToGuest::CallReply { call_id: *call_id, result });
    assert!(matches!(late.as_slice(), [GuestToHost::InvokeResult { req_id: 3, result: Ok(_), .. }]), "{late:?}");
}

#[test]
fn playtime_goal_is_offline_and_inspects_the_requested_game() {
    let (m, mut engine) = example("playtime-goal");
    let [fact, detail] = m.contributes.game_fields.as_slice() else { panic!("expected both sections") };
    assert_eq!(fact.target, GameFieldTarget::QuickFacts);
    assert_eq!(detail.target, GameFieldTarget::Details);
    assert_eq!(serde_json::to_value(fact).unwrap()["tone"], "status");
    assert_eq!(serde_json::to_value(detail).unwrap()["command"], "inspect");
    assert!(m.contributes.widgets.is_empty());
    assert_eq!(m.permissions.keys(), ["library.read.games", "library.read.playtime"]);
    let data = ExtDataStore::new();
    data.register_manifest(&m);
    let value = |game, key| data.snapshot().get_game(game, &m.id, key).cloned();
    let granted = permissions::granted_modules(&m);
    let mut run = |mut turn, key: &str, minutes: Option<u64>| {
        let mut notices = Vec::new();
        loop {
            let messages = engine.handle(turn);
            let [GuestToHost::Call { call_id, op, args, .. }] = messages.as_slice() else {
                assert!(matches!(messages.as_slice(), [GuestToHost::InvokeResult { result: Ok(_), .. }]), "{messages:?}");
                return notices;
            };
            assert!(ops::allowed(&granted, op));
            let result = match op.as_str() {
                "games.selected" => json!({"keys":["first"]}),
                "games.get" => {
                    assert_eq!(args["key"], key);
                    json!(GameRecord { key: key.into(), title: format!("Game {key}"), playtime_mins: minutes, ..Default::default() })
                }
                "data.setMany" => {
                    assert!(args["games"].get(key).is_some());
                    publish(&data, &m, args)
                }
                "ui.notify" => {
                    notices.push(args.clone());
                    json!(true)
                }
                _ => panic!("unexpected call {op}"),
            };
            turn = HostToGuest::CallReply { call_id: *call_id, result: Ok(result) };
        }
    };
    assert!(run(event(1, ExtEvent::LibraryLoaded), "first", Some(0)).is_empty());
    assert_eq!(value("first", &fact.from), Some(json!({"tone":"muted", "text":"Not started"})));
    assert_eq!(value("first", &detail.from), Some(json!(6000)));
    let second = |n| event(n, ExtEvent::SelectionChanged { keys: vec!["second".into()] });
    assert!(run(second(2), "second", Some(1234)).is_empty());
    assert_eq!(value("second", &fact.from).unwrap()["tone"], "info");
    assert_eq!(value("second", &detail.from), Some(json!(4766)));
    let notices = run(command(3, "inspect", "second"), "second", Some(6123));
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0]["title"], "Game second");
    assert!(notices[0]["message"].as_str().unwrap().contains("102 h 3 min"));
    assert_eq!(value("second", &fact.from), Some(json!({"tone":"success", "text":"Reached"})));
    assert_eq!(value("second", &detail.from), Some(json!(0)), "keep zero");
    assert!(run(second(4), "second", None).is_empty());
    assert_eq!(value("second", &fact.from), None, "missing playtime is unknown");
    assert_eq!(value("second", &detail.from), None);
}

#[test]
fn inspecting_playtime_cannot_notify_for_a_game_after_leaving_it() {
    let (_, mut engine) = example("playtime-goal");
    let first = engine.handle(command(1, "inspect", "first"));
    let [GuestToHost::Call { call_id, op, args, .. }] = first.as_slice() else { panic!("{first:?}") };
    assert_eq!((op.as_str(), &args["key"]), ("games.get", &json!("first")));
    let writing = engine.handle(HostToGuest::CallReply { call_id: *call_id, result: Ok(json!({"title":"First", "playtimeMins":12})) });
    let [GuestToHost::Call { call_id, op, args, .. }] = writing.as_slice() else { panic!("{writing:?}") };
    assert_eq!(op, "data.setMany");
    assert_eq!(args["games"]["first"]["remaining"], 5988);

    let second = engine.handle(event(2, ExtEvent::SelectionChanged { keys: vec!["second".into()] }));
    let [GuestToHost::Call { call_id: next, args, .. }] = second.as_slice() else { panic!("{second:?}") };
    assert_eq!(args["key"], "second");
    let late = engine.handle(HostToGuest::CallReply { call_id: *call_id, result: Ok(json!({"changed":2})) });
    assert!(matches!(late.as_slice(), [GuestToHost::InvokeResult { req_id: 1, result: Ok(_), .. }]), "{late:?}");

    let clear = engine.handle(event(3, ExtEvent::SelectionChanged { keys: Vec::new() }));
    assert!(matches!(clear.as_slice(), [GuestToHost::InvokeResult { req_id: 3, result: Ok(_), .. }]), "{clear:?}");
    let late = engine.handle(HostToGuest::CallReply { call_id: *next, result: Ok(json!({"title":"Second", "playtimeMins":50})) });
    assert!(matches!(late.as_slice(), [GuestToHost::InvokeResult { req_id: 2, result: Ok(_), .. }]), "{late:?}");
}
