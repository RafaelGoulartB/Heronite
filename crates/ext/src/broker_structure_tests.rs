//! The library's structure through the broker: which permission, user
//! action and visibility each call needs, and what reaches the host.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::*;
use crate::fs_broker::DEFAULT_GESTURE_TTL;
use crate::library_host::{GameQuery, GridPolicyPatch, NamedItem, NewSmartGroup, NoopLibraryHost, PeriodStats, SessionRecord};
use crate::manifest::parse;
use crate::net_broker::MemorySecretBackend;
use crate::store_sync::StoreSyncReport;

#[derive(Default)]
struct Fake {
    noop: NoopLibraryHost,
    games: Mutex<Vec<GameRecord>>,
    locked: AtomicBool,
    /// What reached the host, one line each (`rename:Shelf>Later by ext`).
    calls: Mutex<Vec<String>>,
    batches: Mutex<Vec<LibraryChange>>,
}

fn entry(ext_id: &str, label: &str, field: &str) -> UndoEntry {
    let change = crate::FieldDelta { game_key: String::new(), field: field.into(), before: Value::Null, after: Value::Null };
    UndoEntry { id: "1".into(), ext_id: ext_id.into(), label: label.into(), created_at: 0, changes: vec![change] }
}

impl LibraryHost for Fake {
    fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String> {
        Ok(self.games.lock().iter().find(|g| g.key == key).cloned())
    }
    fn query_games(&self, q: &GameQuery) -> Result<Vec<GameRecord>, String> {
        self.noop.query_games(q)
    }
    fn hidden_locked(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
    }
    fn list_statuses(&self) -> Result<Vec<NamedItem>, String> {
        self.noop.list_statuses()
    }
    fn list_categories(&self) -> Result<Vec<NamedItem>, String> {
        self.noop.list_categories()
    }
    fn list_smart_groups(&self) -> Result<Vec<NamedItem>, String> {
        self.noop.list_smart_groups()
    }
    fn game_sessions(&self, key: &str) -> Result<Vec<SessionRecord>, String> {
        self.noop.game_sessions(key)
    }
    fn game_achievements(&self, key: &str, source: Option<&str>) -> Result<Vec<crate::library_host::AchievementRecord>, String> {
        self.noop.game_achievements(key, source)
    }
    fn stats_period(&self, days: u32) -> Result<PeriodStats, String> {
        self.noop.stats_period(days)
    }
    fn cover_path(&self, key: &str) -> Result<Option<PathBuf>, String> {
        self.noop.cover_path(key)
    }
    fn launch_command(&self, key: &str) -> Result<(), String> {
        self.noop.launch_command(key)
    }
    fn stop_command(&self, key: &str) -> Result<(), String> {
        self.noop.stop_command(key)
    }
    fn apply_batch(&self, ext_id: &str, label: &str, changes: Vec<LibraryChange>) -> Result<UndoEntry, String> {
        self.batches.lock().extend(changes);
        Ok(entry(ext_id, label, "hidden"))
    }
    fn undo_batch(&self, e: &str, u: &UndoEntry) -> Result<(), String> {
        self.noop.undo_batch(e, u)
    }
    fn add_local_game(&self, e: &str, s: SideloadSpec) -> Result<String, String> {
        self.noop.add_local_game(e, s)
    }
    fn sync_store_games(&self, e: &str, s: &str, g: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
        self.noop.sync_store_games(e, s, g)
    }
    fn remove_owned_games(&self, e: &str, k: Vec<String>) -> Result<usize, String> {
        self.noop.remove_owned_games(e, k)
    }
    fn create_category(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, String), String> {
        self.calls.lock().push(format!("create:{name} by {ext_id} as {label}"));
        Ok((entry(ext_id, label, "library.category"), name.to_owned()))
    }
    fn rename_category(&self, ext_id: &str, label: &str, from: &str, to: &str) -> Result<(UndoEntry, String), String> {
        self.calls.lock().push(format!("rename:{from}>{to} by {ext_id}"));
        Ok((entry(ext_id, label, "library.category"), to.to_owned()))
    }
    fn delete_category(&self, ext_id: &str, label: &str, name: &str) -> Result<Option<UndoEntry>, String> {
        self.calls.lock().push(format!("delete:{name} by {ext_id}"));
        Ok((name != "Missing").then(|| entry(ext_id, label, "library.category")))
    }
    fn create_smart_group(&self, ext_id: &str, label: &str, group: NewSmartGroup) -> Result<(UndoEntry, String), String> {
        self.calls.lock().push(format!("smart:{}{} by {ext_id}", group.name, if group.pinned { " pinned" } else { "" }));
        Ok((entry(ext_id, label, "library.smartGroup"), "g1".into()))
    }
    fn delete_smart_group(&self, ext_id: &str, label: &str, id: &str) -> Result<Option<UndoEntry>, String> {
        self.calls.lock().push(format!("unsmart:{id} by {ext_id}"));
        Ok((id == "g1").then(|| entry(ext_id, label, "library.smartGroup")))
    }
    fn create_status(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, NamedItem), String> {
        self.calls.lock().push(format!("status:{name} by {ext_id}"));
        Ok((entry(ext_id, label, "library.status"), NamedItem { id: "custom_1".into(), name: name.into() }))
    }
    fn remove_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        self.calls.lock().push(format!("remove:{key} by {ext_id}"));
        Ok(())
    }
    fn open_metadata_editor(&self, k: &str) -> Result<(), String> {
        self.noop.open_metadata_editor(k)
    }
    fn open_covers(&self, k: &str) -> Result<(), String> {
        self.noop.open_covers(k)
    }
    fn open_game_settings(&self, k: &str) -> Result<(), String> {
        self.noop.open_game_settings(k)
    }
    fn fetch_metadata(&self, k: &str) -> Result<(), String> {
        self.noop.fetch_metadata(k)
    }
    fn notify(&self, e: &str, r: NotificationRequest) -> Result<(), String> {
        self.noop.notify(e, r)
    }
    fn navigate(&self, r: &str) -> Result<(), String> {
        self.noop.navigate(r)
    }
    fn set_grid_policy(&self, e: &str, p: GridPolicyPatch) -> Result<(), String> {
        self.noop.set_grid_policy(e, p)
    }
    fn start_web_login(&self, e: &str, r: WebLoginRequest) -> Result<(), String> {
        self.noop.start_web_login(e, r)
    }
}

const ID: &str = "organiser";

struct Rig {
    broker: RuntimeBroker,
    host: Arc<Fake>,
    gestures: Arc<GestureGuard>,
    dir: tempfile::TempDir,
}

fn rig(permissions: &str) -> Rig {
    let manifest =
        format!("api = 1\nid = \"{ID}\"\nname = \"Organiser\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n{permissions}");
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake::default());
    let secrets = Arc::new(MemorySecretBackend::new());
    let gestures = Arc::new(GestureGuard::new());
    let cookies = Arc::new(CookieJarStore::new(secrets.clone()));
    let broker = RuntimeBroker::new(Arc::new(ExtDataStore::new()), host.clone(), gestures.clone(), cookies, secrets);
    broker.register_extension_in(parse(&manifest).unwrap(), dir.path().join("data"), &dir.path().join("undo"), None).unwrap();
    host.games.lock().extend([
        GameRecord { key: "alpha".into(), title: "Alpha Ridge".into(), ..Default::default() },
        GameRecord { key: "secret".into(), title: "Secret".into(), hidden: true, ..Default::default() },
    ]);
    Rig { broker, host, gestures, dir }
}

impl Rig {
    fn call(&self, op: &str, args: Value, invocation: u64) -> Result<Value, String> {
        self.broker.handle_call_in(ID, op, args, invocation)
    }
    fn with_gesture(&self, invocation: u64) {
        self.gestures.mint_for(ID, invocation, DEFAULT_GESTURE_TTL);
    }
    fn undo_entries(&self) -> usize {
        UndoJournal::open(&self.dir.path().join("undo"), ID).list().len()
    }
    fn calls(&self) -> Vec<String> {
        self.host.calls.lock().clone()
    }
}

const CATEGORIES: &str = "[permissions.library]\nread = [\"games\"]\nwrite = [\"categories\"]\n";
const STRUCTURE: &str = "[permissions.library]\nread = [\"games\"]\nwrite = [\"structure\"]\n";

#[test]
fn categories_are_created_without_a_user_action_and_each_is_one_undo_entry() {
    for permissions in [CATEGORIES, STRUCTURE] {
        let r = rig(permissions);
        assert_eq!(r.call("games.createCategory", json!({ "name": " Climbing " }), 0).unwrap(), json!({ "name": "Climbing" }));
        r.call("library.createCategory", json!({ "name": "Shelf", "label": "Shelves" }), 0).unwrap();
        assert_eq!(r.calls(), ["create:Climbing by organiser as New category “Climbing”", "create:Shelf by organiser as Shelves"]);
        assert_eq!(r.undo_entries(), 2);
    }
}

#[test]
fn the_library_s_structure_needs_the_structure_write_scope() {
    // What an extension installed with `categories` or `status` was granted stays all it may do.
    for permissions in [CATEGORIES, "[permissions.library]\nread = [\"games\"]\nwrite = [\"status\"]\n"] {
        let r = rig(permissions);
        r.with_gesture(1);
        for (op, args) in [
            ("games.renameCategory", json!({ "from": "Shelf", "to": "Later" })),
            ("games.deleteCategory", json!({ "name": "Shelf" })),
            ("games.createSmartGroup", json!({ "name": "Long ones", "rule": { "all": [] } })),
            ("games.deleteSmartGroup", json!({ "id": "g1" })),
            ("games.createStatus", json!({ "name": "Shelved" })),
        ] {
            let e = r.call(op, args, 1).unwrap_err();
            assert!(e.contains("library.write.structure permission is not granted"), "{op}: {e}");
        }
        assert!(r.calls().is_empty());
    }
    let r = rig("[permissions.library]\nread = [\"games\"]\nwrite = [\"status\"]\n");
    let e = r.call("games.createCategory", json!({ "name": "Climbing" }), 0).unwrap_err();
    assert!(e.contains("library.write.categories permission is not granted"), "{e}");
}

#[test]
fn renaming_and_deleting_a_category_answer_only_the_user() {
    let r = rig(STRUCTURE);
    for (op, args) in
        [("games.renameCategory", json!({ "from": "Shelf", "to": "Later" })), ("games.deleteCategory", json!({ "name": "Shelf" }))]
    {
        let e = r.call(op, args, 0).unwrap_err();
        assert!(e.contains("requires an active user gesture"), "{op}: {e}");
    }
    assert!(r.calls().is_empty());
    r.with_gesture(1);
    assert_eq!(r.call("games.renameCategory", json!({ "from": "Shelf", "to": " Later" }), 1).unwrap(), json!({ "name": "Later" }));
    assert_eq!(r.call("games.deleteCategory", json!({ "name": "Climbing" }), 1).unwrap(), json!(true));
    assert_eq!(r.call("games.deleteCategory", json!({ "name": "Missing" }), 1).unwrap(), json!(false), "no such category");
    assert_eq!(r.calls(), ["rename:Shelf>Later by organiser", "delete:Climbing by organiser", "delete:Missing by organiser"]);
    assert_eq!(r.undo_entries(), 2, "a category that was not there leaves nothing to undo");
}

#[test]
fn a_category_s_new_name_is_one_clean_line_but_an_existing_one_is_taken_as_it_is() {
    let r = rig(STRUCTURE);
    r.with_gesture(1);
    let e = r.call("games.createCategory", json!({ "name": "Climb\u{200b}ing" }), 1).unwrap_err();
    assert_eq!(e, "name has invisible formatting characters");
    let e = r.call("games.renameCategory", json!({ "from": "Shelf", "to": "x".repeat(65) }), 1).unwrap_err();
    assert_eq!(e, "to is longer than 64 characters");
    let long = "y".repeat(100);
    r.call("games.renameCategory", json!({ "from": long, "to": "Short" }), 1).unwrap();
    assert!(r.call("games.createCategory", json!({}), 1).unwrap_err().contains("\"name\""));
}

#[test]
fn a_smart_category_is_created_from_a_rule_heronite_reads_whole() {
    let r = rig(STRUCTURE);
    let made = r
        .call(
            "games.createSmartGroup",
            json!({ "name": "Long ones", "rule": { "field": "playtime", "op": "gt", "value": 10 }, "pinned": true }),
            0,
        )
        .unwrap();
    assert_eq!(made, json!({ "id": "g1" }));
    let e = r
        .call("games.createSmartGroup", json!({ "name": "Odd", "rule": { "field": "deckVerified", "op": "is", "value": true } }), 0)
        .unwrap_err();
    assert_eq!(e, "rule: \"deckVerified\" is not a field Heronite knows");
    assert_eq!(r.call("games.deleteSmartGroup", json!({ "id": "g1" }), 0).unwrap(), json!(true), "no user action needed");
    assert_eq!(r.call("games.deleteSmartGroup", json!({ "id": "gone" }), 0).unwrap(), json!(false));
    assert_eq!(r.calls(), ["smart:Long ones pinned by organiser", "unsmart:g1 by organiser", "unsmart:gone by organiser"]);
    assert_eq!(r.undo_entries(), 2);
}

#[test]
fn a_status_is_created_with_the_structure_write_scope() {
    let r = rig("[permissions.library]\nwrite = [\"structure\"]\n");
    assert_eq!(r.call("games.createStatus", json!({ "name": "Shelved" }), 0).unwrap(), json!({ "id": "custom_1", "name": "Shelved" }));
    let e = r.call("games.createStatus", json!({ "name": "x".repeat(41) }), 0).unwrap_err();
    assert_eq!(e, "name is longer than 40 characters");
    assert_eq!(r.calls(), ["status:Shelved by organiser"]);
}

const HIDER: &str = "[permissions.library]\nread = [\"games\", \"hidden\"]\nwrite = [\"hidden\"]\n";

#[test]
fn hiding_a_game_needs_the_hidden_write_scope() {
    let r = rig("[permissions.library]\nread = [\"games\", \"hidden\"]\nwrite = [\"favourite\"]\n");
    let e = r.call("games.applyBatch", json!({ "changes": [{ "gameKey": "alpha", "hidden": true }] }), 0).unwrap_err();
    assert!(e.contains("library.write.hidden permission is not granted"), "{e}");
    let r = rig(HIDER);
    r.call("games.applyBatch", json!({ "changes": [{ "gameKey": "alpha", "hidden": true }, { "gameKey": "secret", "hidden": false }] }), 0)
        .unwrap();
    let hidden: Vec<Option<bool>> = r.host.batches.lock().iter().map(|c| c.hidden).collect();
    assert_eq!(hidden, [Some(true), Some(false)], "no user action needed, and a hidden game it sees is shown again");
    assert_eq!(r.undo_entries(), 1);
}

#[test]
fn the_hidden_write_scope_comes_only_with_the_hidden_read_scope() {
    let toml = "api = 1\nid = \"hider\"\nname = \"Hider\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[permissions.library]\nread = [\"games\"]\nwrite = [\"hidden\"]\n";
    let e = parse(toml).unwrap_err().to_string();
    assert!(e.contains("write = [\"hidden\"] needs read = [\"hidden\"] too"), "{e}");
}

#[test]
fn nothing_is_hidden_or_shown_while_the_hidden_games_are_locked() {
    let r = rig(HIDER);
    r.host.locked.store(true, Ordering::SeqCst);
    let e = r.call("games.applyBatch", json!({ "changes": [{ "gameKey": "alpha", "hidden": true }] }), 0).unwrap_err();
    assert!(e.contains("locked behind a PIN"), "{e}");
    let e = r.call("games.applyBatch", json!({ "changes": [{ "gameKey": "secret", "hidden": false }] }), 0).unwrap_err();
    assert!(e.contains("no game secret"), "a locked hidden game is not there at all: {e}");
    assert!(r.host.batches.lock().is_empty());
    r.host.locked.store(false, Ordering::SeqCst);
    r.call("games.applyBatch", json!({ "changes": [{ "gameKey": "alpha", "hidden": true }] }), 0).unwrap();
}

#[test]
fn hidden_asked_for_at_run_time_needs_the_user_s_yes_first() {
    let r = rig(&format!("{HIDER}[permissions.optional]\nlist = [\"library.read.hidden\"]\n"));
    let e = r.call("games.applyBatch", json!({ "changes": [{ "gameKey": "alpha", "hidden": true }] }), 0).unwrap_err();
    assert!(e.contains("\"library.read.hidden\" is an optional permission the user has not allowed yet"), "{e}");
    assert!(r.host.batches.lock().is_empty());
}

#[test]
fn remove_game_needs_its_permission_a_user_action_and_a_game_it_may_see() {
    let r = rig(CATEGORIES);
    r.with_gesture(1);
    let e = r.call("app.removeGame", json!({ "key": "alpha" }), 1).unwrap_err();
    assert!(e.contains("library.remove permission is not granted"), "{e}");

    let r = rig("[permissions.library]\nread = [\"games\"]\nremove = true\n");
    let e = r.call("app.removeGame", json!({ "key": "alpha" }), 0).unwrap_err();
    assert!(e.contains("requires an active user gesture"), "{e}");
    r.with_gesture(1);
    assert!(r.call("app.removeGame", json!({ "key": "secret" }), 1).unwrap_err().contains("no game secret"), "a hidden game is not there");
    assert!(r.call("app.removeGame", json!({ "key": "gone" }), 1).unwrap_err().contains("no game gone"));
    assert!(r.calls().is_empty(), "nothing refused reaches the app");
    assert_eq!(r.call("app.removeGame", json!({ "key": "alpha" }), 1).unwrap(), json!(true));
    assert_eq!(r.calls(), ["remove:alpha by organiser"]);
    assert_eq!(r.undo_entries(), 0, "the user removes it in Heronite's dialog: nothing of the extension's to undo");
}
