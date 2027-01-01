use std::path::Path;
use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use heronite_data::library::Library;
use heronite_data::models::LocalGameMeta;
use heronite_data::sideload::{self, SideloadPlatform};
use heronite_data::{json_store, DataPaths};
use heronite_ext::library_host::{GameQuery, GameRecord, LibraryChange, LibraryHost};
use serde_json::{json, Value};

use super::*;

fn synthetic_host(dir: &Path, n: usize) -> AppLibraryHost {
    let paths = DataPaths::at(dir);
    let spec = sideload::SideloadSpec {
        app_name: "Base".into(),
        title: "Base".into(),
        executable: "/opt/base/run".into(),
        platform: SideloadPlatform::Linux,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: String::new(),
        command: String::new(),
    };
    sideload::save_games(&paths, &[spec]).unwrap();
    let (tx, _rx) = unbounded();
    let host = AppLibraryHost::new(paths.clone(), tx);
    host.set_library(Arc::new(Library::load(&paths).unwrap()));
    let seed = LibraryChange {
        game_key: "sideload_Base".into(),
        metadata: BTreeMap::from([
            ("description".to_owned(), json!("A game about things.")),
            ("developers".to_owned(), json!(["Quail Works"])),
            ("genres".to_owned(), json!(["Platformer", "Puzzle"])),
            ("series".to_owned(), json!("Base")),
            ("platforms".to_owned(), json!(["Linux"])),
        ]),
        ..Default::default()
    };
    host.write_batch("tester", "Seed", vec![seed]).unwrap();

    let mut lib = Library::load(&paths).unwrap();
    let base = lib.games.iter().find(|g| g.key == "sideload_Base").unwrap().clone();
    let status = lib.statuses.first().map(|s| s.id.clone()).unwrap_or_else(|| "playing".into());
    let cover = dir.join("cover.png");
    std::fs::write(&cover, b"png").unwrap();
    lib.games = (0..n)
        .map(|i| {
            let mut g = (*base).clone();
            g.app_name = format!("g{i}");
            g.key = format!("sideload_g{i}");
            g.title = format!("{} Game {i}", ["Alpha", "beta", "Gamma Quest"][i % 3]);
            g.installed = i % 3 == 0;
            g.favourite = i % 5 == 0;
            g.hidden = i % 7 == 0;
            g.status_raw = (i % 4 == 0).then(|| status.clone());
            if let Some(md) = &mut g.metadata {
                Arc::make_mut(md).platforms = vec![if i % 2 == 0 { "Linux" } else { "Windows" }.to_owned()];
            }
            if i % 6 == 0 {
                let mut meta = g.meta.as_deref().cloned().unwrap_or_else(LocalGameMeta::default);
                meta.source = "ext:shop".into();
                g.meta = Some(Arc::new(meta));
            }
            let mut art = g.art.as_deref().cloned().unwrap_or_default();
            art.cover_url = (i % 2 == 0).then(|| format!("file://{}", cover.display()));
            g.art = Some(Arc::new(art));
            Arc::new(g)
        })
        .collect();
    let refs = |m: usize| -> Vec<String> { (0..n).filter(|i| i % m == 0).map(|i| format!("g{i}_sideload")).collect() };
    let (rpg, puzzle) = (refs(9), refs(11));
    json_store::update_value(&paths.store_config(), |v| {
        v["games"]["customCategories"] = json!({ "RPG": rpg, "Puzzle": puzzle });
        Ok(())
    })
    .unwrap();
    for i in (0..n).step_by(13) {
        heronite_data::ratings::set(&paths, [(format!("sideload_g{i}").as_str(), Some(60))]).unwrap();
    }
    host.set_library(Arc::new(lib));
    host
}

fn record_matches(rec: &GameRecord, filter: &Value) -> bool {
    let Some(f) = filter.as_object() else { return true };
    let flag = |k: &str, v: bool| f.get(k).and_then(Value::as_bool).is_none_or(|want| want == v);
    let text = |k: &str| f.get(k).and_then(Value::as_str);
    flag("installed", rec.installed)
        && flag("favourite", rec.favourite)
        && flag("hidden", rec.hidden)
        && text("status").is_none_or(|s| rec.status.as_deref() == Some(s))
        && text("store").is_none_or(|s| rec.store.eq_ignore_ascii_case(s))
        && text("category").is_none_or(|c| rec.categories.iter().any(|x| x == c))
        && text("platform").is_none_or(|p| rec.platforms.iter().any(|x| x.eq_ignore_ascii_case(p)))
        && text("search").is_none_or(|q| rec.title.to_lowercase().contains(&q.trim().to_lowercase()))
        && f.get("keys").and_then(Value::as_array).is_none_or(|keys| keys.iter().any(|k| k.as_str() == Some(rec.key.as_str())))
}

fn reference(host: &AppLibraryHost, query: &GameQuery) -> Vec<GameRecord> {
    let lib = host.library().unwrap();
    let (cats, ratings) = (Categories::load(&host.paths), heronite_data::ratings::load(&host.paths));
    let filter = query.filter.clone().unwrap_or(Value::Null);
    lib.games
        .iter()
        .map(|g| host.record(g, &cats, &ratings))
        .filter(|rec| record_matches(rec, &filter))
        .skip(query.offset)
        .take(query.limit.max(1))
        .map(|mut rec| {
            if let Some(projection) = &query.projection {
                project(&mut rec, projection);
            }
            rec
        })
        .collect()
}

fn filters(status: &str) -> Vec<Value> {
    vec![
        Value::Null,
        json!({}),
        json!("not an object"),
        json!({ "installed": true }),
        json!({ "hidden": false }),
        json!({ "hidden": "yes" }),
        json!({ "favourite": true, "hidden": false }),
        json!({ "status": status }),
        json!({ "store": "EXT:SHOP" }),
        json!({ "store": "sideload", "installed": false }),
        json!({ "category": "RPG" }),
        json!({ "category": "Puzzle", "hidden": false }),
        json!({ "category": "None" }),
        json!({ "platform": "linux" }),
        json!({ "search": "  GAMMA quest " }),
        json!({ "search": "" }),
        json!({ "keys": ["sideload_g3", "sideload_g10", 7, "sideload_g20", "nope"] }),
        json!({ "keys": [] }),
        json!({ "keys": "sideload_g3" }),
        json!({ "installed": true, "platform": "Linux", "search": "alpha", "category": "RPG" }),
    ]
}

#[test]
fn extensions_only_see_the_selected_steam_players_unlocks() {
    use heronite_achievements::{accounts, store};

    let dir = tempfile::tempdir().unwrap();
    let host = synthetic_host(dir.path(), 1);
    let mut game = (*host.library().unwrap().games[0]).clone();
    game.meta = Some(Arc::new(LocalGameMeta { source: "steam".into(), ..Default::default() }));
    game.steam_app_id = Some("620".into());
    let mut set: heronite_achievements::AchievementSet = serde_json::from_value(json!({
        "source":"steam", "externalId":"620", "fetchedAt":"2026-01-01T00:00:00Z", "steamAccountId":"7",
        "achievements":[{"id":"A", "name":"Alpha", "unlocked":true}]
    }))
    .unwrap();
    let save = |set| {
        store::update(&host.paths, &game.runner, &game.app_name, &[Source::Steam], |copy| copy.sets = vec![set]).unwrap();
    };
    accounts::write(
        &host.paths,
        &serde_json::from_value(json!({
            "steamWeb": {"steamId":"76561197960287930", "library":true, "slot":1}
        }))
        .unwrap(),
    )
    .unwrap();
    save(set.clone());
    assert!(achievements_of(&host.paths, &game, None).unwrap().is_empty());
    assert!(achievements_of(&host.paths, &game, Some("steam")).unwrap().is_empty());
    set.unknown.insert("steamAccountId".into(), "22202".into());
    save(set);
    assert!(achievements_of(&host.paths, &game, Some("steam")).unwrap()[0].unlocked);
}

#[test]
fn a_page_of_games_is_the_slice_of_the_whole_list() {
    let dir = tempfile::tempdir().unwrap();
    let host = synthetic_host(dir.path(), 300);
    let status = host.library().unwrap().games[0].status_raw.clone().unwrap();
    let projections = [None, Some(vec!["status".to_owned(), "categories".to_owned(), "metadata.genres".to_owned()])];
    for filter in filters(&status) {
        for projection in &projections {
            let all =
                GameQuery { filter: Some(filter.clone()), projection: projection.clone(), limit: 10_000, offset: 0, smart_group: None };
            let whole = host.query_games(&all).unwrap();
            assert_eq!(whole, reference(&host, &all), "{filter}");
            let mut paged = Vec::new();
            for offset in (0..300).step_by(47) {
                let got = host.query_games(&GameQuery { limit: 47, offset, ..all.clone() }).unwrap();
                assert_eq!(got.len(), whole.len().saturating_sub(offset).min(47), "{filter} at {offset}");
                paged.extend(got);
            }
            assert_eq!(paged, whole, "{filter}");
        }
    }
    let count = |f: Value| host.query_games(&GameQuery { filter: Some(f), limit: 10_000, ..Default::default() }).unwrap().len();
    assert_eq!(count(json!({})), 300);
    assert_eq!(count(json!({ "installed": true })), 100);
    assert_eq!(count(json!({ "hidden": false })), 300 - 43);
    assert_eq!(count(json!({ "status": status })), 75);
    assert_eq!(count(json!({ "store": "EXT:SHOP" })), 50);
    assert_eq!(count(json!({ "category": "RPG" })), 34);
    assert_eq!(count(json!({ "platform": "linux" })), 150);
    assert_eq!(count(json!({ "search": "  GAMMA quest " })), 100);
    assert_eq!(count(json!({ "keys": ["sideload_g3", "sideload_g10", 7, "sideload_g20", "nope"] })), 3);
    let first = &host.query_games(&GameQuery::default()).unwrap()[0];
    assert_eq!(
        (first.categories.as_slice(), first.rating, first.cover_path.is_some()),
        (&["Puzzle".to_owned(), "RPG".to_owned()][..], Some(3.), true)
    );
    assert_eq!(first.metadata.get("series"), Some(&json!("Base")));

    let past = GameQuery { offset: 1_000, ..Default::default() };
    assert!(host.query_games(&past).unwrap().is_empty());
    let none = GameQuery { limit: 0, ..Default::default() };
    assert_eq!(host.query_games(&none).unwrap(), reference(&host, &none));
    assert_eq!(host.query_games(&none).unwrap().len(), 1);
}

#[test]
fn the_library_read_by_the_host_itself_has_the_hidden_games() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let spec = |name: &str| sideload::SideloadSpec {
        app_name: name.into(),
        title: name.into(),
        executable: format!("/opt/{name}/run"),
        platform: SideloadPlatform::Linux,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: String::new(),
        command: String::new(),
    };
    sideload::save_games(&paths, &[spec("Shown"), spec("Secret")]).unwrap();
    heronite_data::config_games::set_hidden(&paths, &[("Secret".into(), "Secret".into(), true)]).unwrap();
    let (tx, _rx) = unbounded();
    let host = AppLibraryHost::new(paths, tx);
    let secret = host.get_game("sideload_Secret").unwrap().expect("the hidden game is in the library");
    assert!(secret.hidden);
    assert!(host.is_hidden("sideload_Secret") && !host.is_hidden("sideload_Shown") && !host.is_hidden("sideload_Nope"), "as get_game says");
    let all = host.query_games(&GameQuery { limit: 10, ..Default::default() }).unwrap();
    assert_eq!(all.iter().filter(|g| g.hidden).count(), 1, "the broker, not the host, leaves hidden games out");
    assert!(!host.hidden_locked(), "no PIN: the hidden games are not locked");
}

#[test]
fn a_question_goes_to_the_interface_and_closing_it_unanswered_cancels_it() {
    use futures::StreamExt;
    use heronite_ext::library_host::{Question, QuestionAnswer, QuestionKind};

    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = unbounded();
    let host = AppLibraryHost::new(DataPaths::at(dir.path()), tx);
    let question = Question {
        title: "Remove 12 tags?".into(),
        message: None,
        kind: QuestionKind::Confirm { confirm: None, cancel: None, danger: true },
    };
    std::thread::scope(|s| {
        let interface = s.spawn(move || {
            let mut shown = Vec::new();
            for answer in [Some(QuestionAnswer::Confirmed), None] {
                match futures::executor::block_on(rx.next()) {
                    Some(ExtAppAction::AskUser { ext_id, question, reply }) => {
                        shown.push((ext_id, question.title));
                        // `None`: the dialog closed without an answer (the reply dropped).
                        if let Some(answer) = answer {
                            reply.send(Ok(answer));
                        }
                    }
                    other => panic!("not a question: {other:?}"),
                }
            }
            shown
        });
        assert_eq!(host.ask_user("capability-test", question.clone()), Ok(QuestionAnswer::Confirmed));
        assert_eq!(host.ask_user("capability-test", question), Ok(QuestionAnswer::Cancelled));
        let shown = interface.join().unwrap();
        assert_eq!(shown, vec![("capability-test".to_owned(), "Remove 12 tags?".to_owned()); 2]);
    });
}

#[test]
fn a_question_of_an_extension_that_goes_away_is_cancelled_at_once() {
    use futures::StreamExt;
    use heronite_ext::library_host::{Question, QuestionAnswer, QuestionKind};

    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = unbounded();
    let host = AppLibraryHost::new(DataPaths::at(dir.path()), tx);
    let question =
        Question { title: "Sync now?".into(), message: None, kind: QuestionKind::Confirm { confirm: None, cancel: None, danger: false } };
    std::thread::scope(|s| {
        let asked = s.spawn(|| host.ask_user("leaving", question));
        // The dialog is open and keeps its reply; the extension is turned off.
        let Some(ExtAppAction::AskUser { reply, .. }) = futures::executor::block_on(rx.next()) else { panic!("not a question") };
        let started = std::time::Instant::now();
        host.dismiss_user_waits("other");
        host.dismiss_user_waits("leaving");
        assert_eq!(asked.join().unwrap(), Ok(QuestionAnswer::Cancelled));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        reply.send(Ok(QuestionAnswer::Confirmed));
    });
}

#[test]
fn install_and_uninstall_go_to_the_interface_which_answers_the_call() {
    use futures::StreamExt;

    let dir = tempfile::tempdir().unwrap();
    let paths = synthetic_host(dir.path(), 0).paths.clone();
    let (tx, mut rx) = unbounded();
    let host = AppLibraryHost::new(paths, tx);
    assert!(host.install_game("capability-test", "sideload_Gone").unwrap_err().contains("no game sideload_Gone"));
    std::thread::scope(|s| {
        let interface = s.spawn(move || {
            let mut shown = Vec::new();
            for answer in [Some(Ok(())), Some(Err("Base has no Uninstall in Heronite".to_owned())), None] {
                let (what, ext_id, key, reply) = match futures::executor::block_on(rx.next()) {
                    Some(ExtAppAction::Install { ext_id, key, reply }) => ("install", ext_id, key, reply),
                    Some(ExtAppAction::Uninstall { ext_id, key, reply }) => ("uninstall", ext_id, key, reply),
                    other => panic!("not an install or uninstall: {other:?}"),
                };
                shown.push(format!("{what}:{key} by {ext_id}"));
                // `None`: nobody answered (the Collection was gone).
                if let Some(answer) = answer {
                    reply.send(answer);
                }
            }
            shown
        });
        assert_eq!(host.install_game("capability-test", "sideload_Base"), Ok(()));
        assert_eq!(host.uninstall_game("capability-test", "sideload_Base"), Err("Base has no Uninstall in Heronite".to_owned()));
        assert!(host.install_game("capability-test", "sideload_Base").unwrap_err().contains("could not show"));
        let shown = interface.join().unwrap();
        assert_eq!(
            shown,
            [
                "install:sideload_Base by capability-test",
                "uninstall:sideload_Base by capability-test",
                "install:sideload_Base by capability-test"
            ]
        );
    });
}

#[test]
fn the_games_running_are_those_started_and_not_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let host = synthetic_host(dir.path(), 0);
    crate::services::extensions::game_running("sideload_TestRunA", true);
    crate::services::extensions::game_running("sideload_TestRunB", true);
    crate::services::extensions::game_running("sideload_TestRunA", false);
    let running = host.running_games().unwrap();
    assert!(running.iter().any(|k| k == "sideload_TestRunB") && !running.iter().any(|k| k == "sideload_TestRunA"), "{running:?}");
    crate::services::extensions::game_running("sideload_TestRunB", false);
    assert!(!host.running_games().unwrap().iter().any(|k| k.starts_with("sideload_TestRun")));
}
