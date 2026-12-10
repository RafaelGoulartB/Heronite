use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;
use crate::fs_broker::DEFAULT_GESTURE_TTL;
use crate::library_host::{
    AchievementRecord, CpuInfo, GameQuery, GpuInfo, GridPolicyPatch, HardwareInfo, NamedItem, NoopLibraryHost, OsInfo, PeriodStats,
    SessionRecord, WebLoginRequest,
};
use crate::manifest::parse;
use crate::net_broker::MemorySecretBackend;
use crate::store_sync::StoreSyncReport;

/// A library that records what it was asked and answers what the test set.
#[derive(Default)]
struct Fake {
    noop: NoopLibraryHost,
    /// What `request_permission` answers.
    allow: AtomicUsize,
    asked: Mutex<Vec<String>>,
    opened: Mutex<Vec<String>>,
    started: Mutex<Vec<String>>,
    notified: AtomicUsize,
    picks: Mutex<Vec<PickRequest>>,
    pick_answer: Mutex<Option<PathBuf>>,
    save_answer: Mutex<Option<PathBuf>>,
    /// The games `get_game` knows.
    games: Mutex<Vec<GameRecord>>,
    /// What `find_games_by_path` answers, and the paths it was asked.
    by_path: Mutex<Vec<String>>,
    paths_asked: Mutex<Vec<PathBuf>>,
    added: Mutex<Vec<SideloadSpec>>,
    /// What `hardware` answers.
    hardware: Mutex<Option<HardwareInfo>>,
}

impl LibraryHost for Fake {
    fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String> {
        Ok(self.games.lock().iter().find(|g| g.key == key).cloned())
    }
    fn query_games(&self, q: &GameQuery) -> Result<Vec<GameRecord>, String> {
        self.noop.query_games(q)
    }
    fn list_statuses(&self) -> Result<Vec<NamedItem>, String> {
        Ok(Vec::new())
    }
    fn list_categories(&self) -> Result<Vec<NamedItem>, String> {
        Ok(Vec::new())
    }
    fn list_smart_groups(&self) -> Result<Vec<NamedItem>, String> {
        Ok(Vec::new())
    }
    fn game_sessions(&self, _: &str) -> Result<Vec<SessionRecord>, String> {
        Ok(Vec::new())
    }
    fn game_achievements(&self, _: &str) -> Result<Vec<AchievementRecord>, String> {
        Ok(Vec::new())
    }
    fn stats_period(&self, days: u32) -> Result<PeriodStats, String> {
        Ok(PeriodStats { days, ..Default::default() })
    }
    fn cover_path(&self, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    fn find_games_by_path(&self, path: &Path) -> Result<Vec<String>, String> {
        self.paths_asked.lock().push(path.to_path_buf());
        Ok(self.by_path.lock().clone())
    }
    fn launch_command(&self, key: &str) -> Result<(), String> {
        self.started.lock().push(key.to_owned());
        Ok(())
    }
    fn stop_command(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn hardware(&self) -> Result<Option<HardwareInfo>, String> {
        Ok(self.hardware.lock().clone())
    }
    fn apply_batch(&self, e: &str, l: &str, c: Vec<LibraryChange>) -> Result<UndoEntry, String> {
        self.noop.apply_batch(e, l, c)
    }
    fn undo_batch(&self, e: &str, u: &UndoEntry) -> Result<(), String> {
        self.noop.undo_batch(e, u)
    }
    fn add_local_game(&self, _: &str, s: SideloadSpec) -> Result<String, String> {
        self.added.lock().push(s);
        Ok("sideload_new".into())
    }
    fn sync_store_games(&self, e: &str, s: &str, g: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
        self.noop.sync_store_games(e, s, g)
    }
    fn remove_owned_games(&self, e: &str, k: Vec<String>) -> Result<usize, String> {
        self.noop.remove_owned_games(e, k)
    }
    fn open_metadata_editor(&self, key: &str) -> Result<(), String> {
        self.opened.lock().push(format!("editor:{key}"));
        Ok(())
    }
    fn open_covers(&self, key: &str) -> Result<(), String> {
        self.opened.lock().push(format!("covers:{key}"));
        Ok(())
    }
    fn open_game_settings(&self, key: &str) -> Result<(), String> {
        self.opened.lock().push(format!("settings:{key}"));
        Ok(())
    }
    fn fetch_metadata(&self, key: &str) -> Result<(), String> {
        self.opened.lock().push(format!("fetch:{key}"));
        Ok(())
    }
    fn notify(&self, _: &str, _: NotificationRequest) -> Result<(), String> {
        self.notified.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn navigate(&self, route: &str) -> Result<(), String> {
        self.opened.lock().push(format!("navigate:{route}"));
        Ok(())
    }
    fn set_grid_policy(&self, _: &str, _: GridPolicyPatch) -> Result<(), String> {
        Ok(())
    }
    fn start_web_login(&self, _: &str, req: WebLoginRequest) -> Result<(), String> {
        self.opened.lock().push(format!("login:{}", req.login_id));
        Ok(())
    }
    fn open_surface(&self, _: &str, surface: &str, props: Value) -> Result<(), String> {
        self.opened.lock().push(format!("surface:{surface}:{props}"));
        Ok(())
    }
    fn open_url(&self, _: &str, url: &str) -> Result<(), String> {
        self.opened.lock().push(format!("url:{url}"));
        Ok(())
    }
    fn pick_path(&self, _: &str, req: PickRequest) -> Result<Option<PathBuf>, String> {
        self.picks.lock().push(req);
        Ok(self.pick_answer.lock().clone())
    }
    fn save_as(&self, _: &str, _: SaveAsRequest) -> Result<Option<PathBuf>, String> {
        Ok(self.save_answer.lock().clone())
    }
    fn request_permission(&self, _: &str, req: PermissionRequest) -> Result<bool, String> {
        self.asked.lock().push(req.key);
        Ok(self.allow.load(Ordering::SeqCst) == 1)
    }
}

const BASE: &str = r#"
api = 1
id = "gate-demo"
name = "Gate Demo"
version = "1.0.0"
author = "Tests"
main = "main.js"
"#;

struct Rig {
    broker: RuntimeBroker,
    host: Arc<Fake>,
    gestures: Arc<GestureGuard>,
    dir: tempfile::TempDir,
}

fn rig(manifest_extra: &str) -> Rig {
    rig_with(&format!("{BASE}{manifest_extra}"), None)
}

fn rig_with(manifest: &str, package_dir: Option<PathBuf>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake::default());
    let secrets = Arc::new(MemorySecretBackend::new());
    let gestures = Arc::new(GestureGuard::new());
    let cookies = Arc::new(CookieJarStore::new(secrets.clone()));
    let broker = RuntimeBroker::new(Arc::new(ExtDataStore::new()), host.clone(), gestures.clone(), cookies, secrets);
    let m = parse(manifest).unwrap();
    broker.register_extension_in(m, dir.path().join("data"), &dir.path().join("undo"), package_dir).unwrap();
    Rig { broker, host, gestures, dir }
}

impl Rig {
    fn call(&self, op: &str, args: Value, invocation: u64) -> Result<Value, String> {
        self.broker.handle_call_in("gate-demo", op, args, invocation)
    }
    fn with_gesture(&self, invocation: u64) {
        self.gestures.mint_for("gate-demo", invocation, DEFAULT_GESTURE_TTL);
    }
}

#[test]
fn the_call_budget_is_one_per_request_and_ends_with_it() {
    let r = rig("");
    let a = r.broker.budget_for("gate-demo", 7);
    assert!(Arc::ptr_eq(&a, &r.broker.budget_for("gate-demo", 7)), "the calls of a request share one budget");
    assert!(!Arc::ptr_eq(&a, &r.broker.budget_for("gate-demo", 8)));
    for _ in 0..crate::net_broker::DEFAULT_MAX_REQUESTS_PER_CALL {
        a.take_request().unwrap();
    }
    assert!(a.take_request().unwrap_err().contains("request budget"), "the 33rd request of one request is refused");
    assert!(r.broker.budget_for("gate-demo", 8).take_request().is_ok(), "another request starts fresh");
    r.broker.invocation_ended("gate-demo", 7);
    assert!(r.broker.budget_for("gate-demo", 7).take_request().is_ok(), "a new one after the request ended");
}

#[test]
fn a_gesture_belongs_to_one_request() {
    let r = rig("");
    // No gesture: nothing that opens something for the user.
    for (op, args) in [
        ("app.openMetadataEditor", json!({ "key": "g" })),
        ("app.openCovers", json!({ "key": "g" })),
        ("app.openGameSettings", json!({ "key": "g" })),
        ("app.fetchMetadata", json!({ "key": "g" })),
        ("app.navigate", json!({ "route": "/x" })),
        ("ui.openSurface", json!({ "surface": "home" })),
    ] {
        let e = r.call(op, args.clone(), 1).unwrap_err();
        assert!(e.contains("requires an active user gesture"), "{op}: {e}");
        assert!(r.call(op, args, 0).is_err());
    }
    r.with_gesture(1);
    assert_eq!(r.call("app.navigate", json!({ "route": "/x" }), 1).unwrap(), json!(true));
    assert!(r.call("app.navigate", json!({ "route": "/x" }), 2).is_err(), "another request has no gesture");
    r.with_gesture(2);
    r.broker.invocation_ended("gate-demo", 1);
    assert!(r.call("app.navigate", json!({ "route": "/x" }), 1).is_err(), "it ends with its request");
    assert!(r.call("app.openCovers", json!({ "key": "g" }), 2).is_ok(), "and does not take another's with it");
    assert_eq!(r.call("ui.openSurface", json!({ "surface": "home", "props": { "a": 1 } }), 2).unwrap(), json!(true));
    assert!(r.host.opened.lock().iter().any(|o| o == "surface:home:{\"a\":1}"));
    assert!(r.call("ui.openSurface", json!({ "surface": "bad name!" }), 2).is_err());
    assert!(r.call("ui.openSurface", json!({ "surface": "home", "props": "x".repeat(70_000) }), 2).is_err());
}

#[test]
fn notifications_and_logs_are_rate_limited() {
    let r = rig("");
    let sent = (0..20).filter(|_| r.call("ui.notify", json!({ "message": "hi" }), 0).is_ok()).count();
    assert_eq!(sent, 5, "a burst of five, then wait");
    assert_eq!(r.host.notified.load(Ordering::SeqCst), 5);
    assert!(r.call("ui.notify", json!({ "message": "again" }), 0).unwrap_err().contains("too many"));
    // Log lines past the burst are dropped, not errors.
    for _ in 0..500 {
        assert_eq!(r.call("log.info", json!("x"), 0).unwrap(), Value::Null);
    }
}

const LAUNCH_OPTIONAL: &str = r#"
[permissions.launch]
control = true
[permissions.optional]
list = ["launch.control"]
"#;

#[test]
fn an_optional_permission_is_asked_once_and_kept() {
    let r = rig(LAUNCH_OPTIONAL);
    // Not from a background turn: it cannot ask.
    let e = r.call("launch.start", json!({ "key": "g" }), 0).unwrap_err();
    assert!(e.contains("requires an active user gesture"), "{e}");
    r.with_gesture(1);
    // Refused by the user: an error, remembered for a while (not asked again at once).
    let e = r.call("launch.start", json!({ "key": "g" }), 1).unwrap_err();
    assert!(e.contains("did not allow"), "{e}");
    assert!(r.call("launch.start", json!({ "key": "g" }), 1).is_err());
    assert_eq!(*r.host.asked.lock(), ["launch.control"], "asked once");
    assert!(r.host.started.lock().is_empty());
    // Allowed (the memo is for a while only: forget it as time would).
    r.host.allow.store(1, Ordering::SeqCst);
    r.broker.denied.lock().clear();
    assert_eq!(r.call("launch.start", json!({ "key": "g" }), 1).unwrap(), json!(true));
    let ctx = r.broker.context("gate-demo").unwrap();
    assert!(ctx.grants.is_optional_approved("launch.control"), "kept");
    assert_eq!(*r.host.started.lock(), ["g"]);
    // Kept: not asked again, and revoking it (the Permissions tab) asks again.
    assert!(r.call("launch.stop", json!({ "key": "g" }), 1).is_ok());
    assert_eq!(r.host.asked.lock().len(), 2);
    assert!(ctx.grants.entries().iter().any(|e| e.id == "optional:launch.control"));
    assert!(ctx.grants.revoke("optional:launch.control").unwrap());
    r.host.allow.store(0, Ordering::SeqCst);
    assert!(r.call("launch.start", json!({ "key": "g" }), 1).is_err());
}

#[test]
fn a_permission_that_is_not_optional_is_not_asked() {
    let r = rig("[permissions.launch]\ncontrol = true\n");
    r.with_gesture(1);
    assert!(r.call("launch.start", json!({ "key": "g" }), 1).is_ok());
    assert!(r.host.asked.lock().is_empty());
    // And a permission the manifest never asked for is refused outright.
    let r = rig("");
    r.with_gesture(1);
    assert!(r.call("launch.start", json!({ "key": "g" }), 1).unwrap_err().contains("not granted"));
    assert!(r.call("games.get", json!({ "key": "g" }), 1).unwrap_err().contains("not granted"));
}

#[test]
fn an_optional_read_scope_counts_only_once_approved() {
    let manifest = format!(
        "{BASE}[permissions.library]\nread = [\"games\", \"playtime\"]\n[permissions.optional]\nlist = [\"library.read.playtime\"]\n"
    );
    let m = parse(&manifest).unwrap();
    let grants = GrantStore::open(tempfile::tempdir().unwrap().path());
    assert!(read_active(&m, &grants, LibraryReadScope::Games));
    assert!(!read_active(&m, &grants, LibraryReadScope::Playtime), "declared but optional and not approved");
    grants.approve_optional(&m, "library.read.playtime").unwrap();
    assert!(read_active(&m, &grants, LibraryReadScope::Playtime));
    let game = GameRecord { playtime_mins: Some(5), ..Default::default() };
    let without = redact_for(&m, &GrantStore::open(tempfile::tempdir().unwrap().path()), game.clone()).unwrap();
    assert_eq!(without.playtime_mins, None);
    assert_eq!(redact_for(&m, &grants, game).unwrap().playtime_mins, Some(5));
}

const PICK: &str = r#"
[permissions.files]
export = true
pick = [{ id = "work", kind = "folder", access = "read-write", purpose = "Test" }, { id = "archive", kind = "file", access = "read", purpose = "Test" }]
"#;

#[test]
fn files_pick_grants_a_handle_of_the_right_kind() {
    let r = rig(PICK);
    let e = r.call("files.pick", json!({ "pickId": "work" }), 0).unwrap_err();
    assert!(e.contains("gesture"), "{e}");
    r.with_gesture(1);
    assert!(r.call("files.pick", json!({ "pickId": "nope" }), 1).unwrap_err().contains("declares no pick"));
    // The user cancels.
    assert_eq!(r.call("files.pick", json!({ "pickId": "work" }), 1).unwrap(), Value::Null);
    // A folder for a folder pick.
    let folder = r.dir.path().join("work");
    std::fs::create_dir_all(&folder).unwrap();
    *r.host.pick_answer.lock() = Some(folder.clone());
    let got = r.call("files.pick", json!({ "pickId": "work", "title": "Choose\nit", "filters": [".ZIP"] }), 1).unwrap();
    assert_eq!(got["kind"], "folder");
    let handle = got["handle"].as_str().unwrap().to_owned();
    let seen = r.host.picks.lock().last().cloned().unwrap();
    assert_eq!((seen.pick_id.as_str(), seen.kind, seen.filters.clone()), ("work", PickKind::Folder, vec!["zip".to_owned()]));
    assert!(seen.title.as_deref().is_some_and(|t| t.starts_with("Choose") && !t.contains('\n')), "{:?}", seen.title);
    // The handle works with the files operations.
    std::fs::write(folder.join("a.txt"), "hello").unwrap();
    assert_eq!(r.call("files.readText", json!({ "handle": handle, "rel": "a.txt" }), 1).unwrap(), json!("hello"));
    // A folder for a file pick (and the reverse) is refused.
    let e = r.call("files.pick", json!({ "pickId": "archive" }), 1).unwrap_err();
    assert!(e.contains("is for a file"), "{e}");
    *r.host.pick_answer.lock() = Some(folder.join("a.txt"));
    assert!(r.call("files.pick", json!({ "pickId": "work" }), 1).unwrap_err().contains("is for a folder"));
    assert_eq!(r.call("files.pick", json!({ "pickId": "archive" }), 1).unwrap()["kind"], "file");
    assert!(r.call("files.pick", json!({ "pickId": "archive", "filters": ["a b"] }), 1).is_err());
}

#[test]
fn a_parent_pick_grants_the_files_folder_and_says_where_the_file_is() {
    let r = rig(r#"
[permissions.files]
pick = [{ id = "exe", kind = "file", access = "read", grant = "parent", purpose = "The game's executable" }]
"#);
    r.with_gesture(1);
    let game = r.dir.path().join("Games/Hades");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::write(game.join("Hades.exe"), "MZ").unwrap();
    std::fs::write(game.join("data.pak"), "pak").unwrap();
    *r.host.pick_answer.lock() = Some(game.join("Hades.exe"));
    let got = r.call("files.pick", json!({ "pickId": "exe", "title": "Pick it" }), 1).unwrap();
    assert_eq!((got["kind"].as_str(), got["rel"].as_str(), got["name"].as_str()), (Some("folder"), Some("Hades.exe"), Some("Hades")));
    assert_eq!(got["access"], "read");
    let seen = r.host.picks.lock().last().cloned().unwrap();
    assert!(seen.grant_parent && seen.kind == PickKind::File, "the dialog is told the folder is shared");
    // The whole folder is reachable through the handle, the file by `rel`.
    let handle = got["handle"].clone();
    assert_eq!(r.call("files.readText", json!({ "handle": handle, "rel": "data.pak" }), 1).unwrap(), json!("pak"));
    assert_eq!(r.call("files.readText", json!({ "handle": handle, "rel": got["rel"] }), 1).unwrap(), json!("MZ"));
    // A folder chosen for it is still refused.
    *r.host.pick_answer.lock() = Some(game.clone());
    assert!(r.call("files.pick", json!({ "pickId": "exe" }), 1).unwrap_err().contains("is for a file"));
}

#[test]
fn save_as_needs_export_and_writes_where_the_user_chose() {
    let r = rig(PICK);
    r.with_gesture(1);
    assert_eq!(r.call("files.saveAs", json!({ "suggestedName": "out.txt", "text": "hi" }), 1).unwrap(), Value::Null, "cancelled");
    let dest = r.dir.path().join("out.txt");
    *r.host.save_answer.lock() = Some(dest.clone());
    let got = r.call("files.saveAs", json!({ "suggestedName": "out.txt", "text": "hi" }), 1).unwrap();
    assert_eq!(got["name"], "out.txt");
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "hi");
    let bytes = BASE64.encode([0u8, 1, 2, 255]);
    r.call("files.saveAs", json!({ "suggestedName": "b.bin", "bytes": bytes }), 1).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), [0, 1, 2, 255]);
    for bad in [
        json!({ "suggestedName": "../x", "text": "" }),
        json!({ "suggestedName": "a/b", "text": "" }),
        json!({ "suggestedName": "a.txt" }),
        json!({ "suggestedName": "a.txt", "text": "x", "bytes": "AA==" }),
        json!({ "suggestedName": "a.txt", "bytes": "not base64!" }),
    ] {
        assert!(r.call("files.saveAs", bad.clone(), 1).is_err(), "{bad}");
    }
    r.with_gesture(2);
    let none = rig("");
    none.with_gesture(1);
    assert!(none.call("files.saveAs", json!({ "suggestedName": "a", "text": "x" }), 1).unwrap_err().contains("files.export"));
}

#[test]
fn open_browser_is_https_oauth_and_a_gesture() {
    let r = rig("[permissions.auth]\noauth = true\n");
    assert!(r.call("auth.openBrowser", json!({ "url": "https://example.org/auth" }), 0).unwrap_err().contains("gesture"));
    r.with_gesture(1);
    assert_eq!(r.call("auth.openBrowser", json!({ "url": "https://example.org/auth?x=1" }), 1).unwrap(), json!(true));
    assert_eq!(*r.host.opened.lock(), ["url:https://example.org/auth?x=1"]);
    for bad in ["http://example.org/", "file:///etc/passwd", "javascript:alert(1)", "https://user:pw@example.org/", "ftp://x/", "nonsense"]
    {
        assert!(r.call("auth.openBrowser", json!({ "url": bad }), 1).is_err(), "{bad}");
    }
    let none = rig("");
    none.with_gesture(1);
    assert!(none.call("auth.openBrowser", json!({ "url": "https://example.org/" }), 1).unwrap_err().contains("auth.oauth"));
}

#[test]
fn assets_are_the_packages_own() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(pkg.join("assets/img")).unwrap();
    std::fs::write(pkg.join("assets/data.json"), "{\"a\":1}").unwrap();
    std::fs::write(pkg.join("assets/img/pic.png"), b"\x89PNG\r\n\x1a\nxx").unwrap();
    std::fs::write(pkg.join("assets/notes.exe"), "no").unwrap();
    std::fs::write(pkg.join("secret.txt"), "outside").unwrap();
    let r = rig_with(BASE, Some(pkg));
    let list = r.call("assets.list", Value::Null, 0).unwrap();
    let names: Vec<&str> = list.as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["data.json", "img/pic.png"], "only known kinds");
    assert_eq!(list[1]["kind"], "image");
    assert_eq!(r.call("assets.readText", json!({ "name": "data.json" }), 0).unwrap(), json!("{\"a\":1}"));
    assert_eq!(r.call("assets.readText", json!("data.json"), 0).unwrap(), json!("{\"a\":1}"));
    assert_eq!(r.call("assets.readBytes", json!({ "name": "img/pic.png" }), 0).unwrap(), json!(BASE64.encode(b"\x89PNG\r\n\x1a\nxx")));
    for bad in ["../secret.txt", "/etc/passwd", "notes.exe", "missing.json", "..\\x"] {
        assert!(r.call("assets.readText", json!({ "name": bad }), 0).is_err(), "{bad}");
    }
    // Not UTF-8 as text.
    assert!(r.call("assets.readText", json!({ "name": "img/pic.png" }), 0).is_err());
    // Without a package folder there is nothing to list.
    assert_eq!(rig("").call("assets.list", Value::Null, 0).unwrap(), json!([]));
}

#[test]
fn a_secret_setting_is_readable_without_the_secrets_permission() {
    let r = rig("[[settings]]\nkey = \"token\"\nlabel = \"Token\"\ntype = \"secret\"\n[[settings]]\nkey = \"name\"\nlabel = \"Name\"\ntype = \"text\"\n");
    let ctx = r.broker.context("gate-demo").unwrap();
    ctx.settings.set(&ctx.manifest.settings, "token", json!("s3cret")).unwrap();
    assert_eq!(r.call("settings.getSecret", json!({ "key": "token" }), 0).unwrap(), json!("s3cret"));
    assert!(r.call("settings.getSecret", json!({ "key": "name" }), 0).unwrap_err().contains("not a secret setting"));
    assert!(r.call("settings.getSecret", json!({ "key": "other" }), 0).is_err());
    // `settings.get` still refuses it, and the free-form secrets need the permission.
    assert!(r.call("settings.get", json!({ "key": "token" }), 0).is_err());
    assert!(r.call("secrets.get", json!({ "key": "token" }), 0).unwrap_err().contains("auth.secrets"));
}

#[test]
fn secrets_an_extension_wrote_are_all_registered() {
    let r = rig("[permissions.auth]\nsecrets = true\n");
    r.call("secrets.set", json!({ "key": "adhoc", "value": "v" }), 0).unwrap();
    r.call("secrets.set", json!({ "key": "another", "value": "w" }), 0).unwrap();
    let ctx = r.broker.context("gate-demo").unwrap();
    assert_eq!(ctx.settings.registered_secrets(), ["adhoc", "another"]);
    r.call("secrets.delete", json!({ "key": "adhoc" }), 0).unwrap();
    assert_eq!(ctx.settings.registered_secrets(), ["another"]);
    ctx.settings.delete_all_secrets(&ctx.manifest.settings).unwrap();
    assert!(ctx.settings.registered_secrets().is_empty());
    assert_eq!(r.call("secrets.has", json!({ "key": "another" }), 0).unwrap(), json!(false));
}

#[test]
fn synced_data_survives_a_restart_and_takes_what_arrives() {
    let manifest = format!(
        "{BASE}[[data]]\nkey = \"rank\"\nscope = \"game\"\ntype = \"string\"\nsync = true\n[[data]]\nkey = \"theme\"\nscope = \"global\"\ntype = \"string\"\nsync = true\n[[data]]\nkey = \"local_only\"\nscope = \"global\"\ntype = \"string\"\n"
    );
    let r = rig_with(&manifest, None);
    r.call("data.set", json!({ "key": "theme", "value": "neon" }), 0).unwrap();
    r.call("data.setGame", json!({ "gameKey": "g1", "key": "rank", "value": "S" }), 0).unwrap();
    r.call("data.set", json!({ "key": "local_only", "value": "x" }), 0).unwrap();
    let ctx = r.broker.context("gate-demo").unwrap();
    let kept = ctx.synced.snapshot();
    assert_eq!(kept.global.keys().collect::<Vec<_>>(), ["theme"], "only what syncs is kept");
    assert_eq!(kept.games["g1"]["rank"], json!("S"));
    // What another PC brought is taken for sync keys only, and kept.
    assert!(r.broker.apply_synced_value("gate-demo", None, "theme", json!("calm")));
    assert!(r.broker.apply_synced_value("gate-demo", Some("g2"), "rank", json!("A")));
    assert!(!r.broker.apply_synced_value("gate-demo", None, "local_only", json!("y")), "not a sync key");
    assert!(!r.broker.apply_synced_value("gate-demo", Some("g2"), "theme", json!("y")), "wrong scope");
    assert!(!r.broker.apply_synced_value("gate-demo", None, "theme", json!(5)), "wrong type");
    assert!(!r.broker.apply_synced_value("nobody", None, "theme", json!("y")));
    assert!(r.broker.apply_synced_value("gate-demo", Some("g1"), "rank", Value::Null), "null clears");
    // A second broker over the same folder: published again at registration.
    let store = Arc::new(ExtDataStore::new());
    let again = RuntimeBroker::new(
        store.clone(),
        r.host.clone(),
        r.gestures.clone(),
        Arc::new(CookieJarStore::new(Arc::new(MemorySecretBackend::new()))),
        Arc::new(MemorySecretBackend::new()),
    );
    again.register_extension_in(parse(&manifest).unwrap(), r.dir.path().join("data"), &r.dir.path().join("undo"), None).unwrap();
    let snap = store.snapshot();
    assert_eq!(snap.get_global("gate-demo", "theme"), Some(&json!("calm")));
    assert_eq!(snap.get_game("g2", "gate-demo", "rank"), Some(&json!("A")));
    assert_eq!(snap.get_game("g1", "gate-demo", "rank"), None, "cleared");
    assert_eq!(snap.get_global("gate-demo", "local_only"), None, "only sync keys come back");
}

fn a_computer() -> HardwareInfo {
    HardwareInfo {
        os: OsInfo { family: "linux".into(), name: "Arch Linux".into(), version: "6.17.1".into() },
        cpu: CpuInfo { name: "AMD Ryzen 7 5800X 8-Core Processor".into(), threads: 16 },
        memory_bytes: 32 << 30,
        gpus: vec![GpuInfo { vendor: "NVIDIA".into(), name: "GeForce RTX 4070".into(), vram_bytes: None }],
    }
}

#[test]
fn system_hardware_needs_its_permission() {
    let r = rig("");
    *r.host.hardware.lock() = Some(a_computer());
    let err = r.call("system.hardware", Value::Null, 0).unwrap_err();
    assert!(err.contains("system"), "{err}");

    let r = rig("[permissions.system]\nhardware = true\n");
    // A host that cannot tell answers null.
    assert_eq!(r.call("system.hardware", Value::Null, 0).unwrap(), Value::Null);
    *r.host.hardware.lock() = Some(a_computer());
    let v = r.call("system.hardware", Value::Null, 0).unwrap();
    assert_eq!(v["os"], json!({ "family": "linux", "name": "Arch Linux", "version": "6.17.1" }));
    assert_eq!(v["cpu"], json!({ "name": "AMD Ryzen 7 5800X 8-Core Processor", "threads": 16 }));
    assert_eq!(v["memoryBytes"], json!(32u64 << 30));
    assert_eq!(v["gpus"], json!([{ "vendor": "NVIDIA", "name": "GeForce RTX 4070", "vramBytes": null }]));
}

#[test]
fn system_hardware_as_an_optional_permission_is_asked_first() {
    let r = rig("[permissions.system]\nhardware = true\n[permissions.optional]\nlist = [\"system.hardware\"]\n");
    *r.host.hardware.lock() = Some(a_computer());
    // Asked only after something the user did.
    let e = r.call("system.hardware", Value::Null, 0).unwrap_err();
    assert!(e.contains("optional permission"), "{e}");
    assert!(r.host.asked.lock().is_empty());
    r.with_gesture(1);
    let e = r.call("system.hardware", Value::Null, 1).unwrap_err();
    assert!(e.contains("did not allow"), "{e}");
    assert_eq!(*r.host.asked.lock(), ["system.hardware"]);
    // Allowed (the refusal is remembered for a while: forget it as time would).
    r.host.allow.store(1, Ordering::SeqCst);
    r.broker.denied.lock().clear();
    assert_eq!(r.call("system.hardware", Value::Null, 1).unwrap()["cpu"]["threads"], json!(16));
    // Kept: later calls need no gesture.
    assert_eq!(r.call("system.hardware", Value::Null, 0).unwrap()["memoryBytes"], json!(32u64 << 30));
}

#[test]
fn a_bad_method_on_a_module_is_refused_by_the_call_table() {
    // The broker answers only what the table lists.
    let r = rig("");
    assert!(r.call("nope.nothing", Value::Null, 0).unwrap_err().contains("unknown host operation"));
    for op in crate::ops::OPS {
        // Every listed operation is routed (an error about its arguments or permissions, never "unknown").
        if let Err(e) = r.call(op, Value::Null, 0) {
            assert!(!e.contains("unknown host operation"), "{op} is listed but not answered");
        }
    }
}

const LOCAL: &str = r#"
[permissions.library]
read = ["games"]
create = ["sideload"]

[permissions.files]
pick = [{ id = "work", kind = "folder", access = "read", purpose = "Test" }]
"#;

/// A rig with `extra` in the manifest and a handle on a granted `work` folder.
fn rig_with_folder(extra: &str) -> (Rig, PathBuf, String) {
    let r = rig(extra);
    let folder = r.dir.path().join("work");
    std::fs::create_dir_all(folder.join("Game/bin")).unwrap();
    std::fs::write(folder.join("Game/bin/game.exe"), b"MZ").unwrap();
    std::fs::create_dir_all(r.dir.path().join("outside")).unwrap();
    *r.host.pick_answer.lock() = Some(folder.clone());
    r.with_gesture(1);
    let handle = r.call("files.pick", json!({ "pickId": "work" }), 1).unwrap()["handle"].as_str().unwrap().to_owned();
    (r, std::fs::canonicalize(folder).unwrap(), handle)
}

#[test]
fn add_local_resolves_work_dir_inside_the_handle() {
    let (r, folder, handle) = rig_with_folder(LOCAL);
    let spec = |work_dir: Value| json!({ "title": "Game", "exePath": "Game/bin/game.exe", "workDir": work_dir, "handleId": handle });
    assert_eq!(r.call("games.addLocal", spec(json!("Game")), 1).unwrap(), json!({ "key": "sideload_new" }));
    let added = r.host.added.lock().last().cloned().unwrap();
    assert_eq!(PathBuf::from(&added.exe_path), folder.join("Game/bin/game.exe"));
    assert_eq!(added.work_dir.map(PathBuf::from), Some(folder.join("Game")));
    // Empty or left out: no working folder.
    r.call("games.addLocal", spec(json!("")), 1).unwrap();
    assert_eq!(r.host.added.lock().last().unwrap().work_dir.as_deref(), Some(""));
    r.call("games.addLocal", spec(Value::Null), 1).unwrap();
    assert_eq!(r.host.added.lock().last().unwrap().work_dir, None);
    // Outside the handle, absolute, missing or a file: refused before the library hears of it.
    let before = r.host.added.lock().len();
    for bad in ["../outside", "/tmp", r.dir.path().join("outside").to_str().unwrap(), "Game/nope", "Game/bin/game.exe"] {
        let e = r.call("games.addLocal", spec(json!(bad)), 1).unwrap_err();
        assert!(!e.is_empty(), "{bad}");
    }
    assert!(r.call("games.addLocal", spec(json!("Game/bin/game.exe")), 1).unwrap_err().contains("must be a folder"));
    assert_eq!(r.host.added.lock().len(), before);
}

#[test]
fn find_by_path_needs_games_and_keeps_hidden_games_hidden() {
    let (r, folder, handle) = rig_with_folder(LOCAL);
    r.host.games.lock().extend([
        GameRecord { key: "shown".into(), ..Default::default() },
        GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
    ]);
    *r.host.by_path.lock() = vec!["shown".into(), "secret".into()];
    let found = r.call("games.findByPath", json!({ "handle": handle, "rel": "Game" }), 1).unwrap();
    assert_eq!(found, json!(["shown"]), "a hidden game is not told without library.read.hidden");
    assert_eq!(r.host.paths_asked.lock().last(), Some(&folder.join("Game")));
    // No rel: the handle's root; a path out of it is refused before the library is asked.
    r.call("library.findByPath", json!({ "handle": handle }), 1).unwrap();
    assert_eq!(r.host.paths_asked.lock().last(), Some(&folder));
    let asked = r.host.paths_asked.lock().len();
    assert!(r.call("games.findByPath", json!({ "handle": handle, "rel": "../outside" }), 1).is_err());
    assert!(r.call("games.findByPath", json!({ "handle": "nope" }), 1).is_err());
    assert_eq!(r.host.paths_asked.lock().len(), asked);

    let (r, _, handle) = rig_with_folder(&LOCAL.replace(r#"read = ["games"]"#, r#"read = ["games", "hidden"]"#));
    r.host.games.lock().push(GameRecord { key: "secret".into(), hidden: true, ..Default::default() });
    *r.host.by_path.lock() = vec!["secret".into()];
    assert_eq!(r.call("games.findByPath", json!({ "handle": handle }), 1).unwrap(), json!(["secret"]));

    let (r, _, handle) = rig_with_folder(&LOCAL.replace(r#"read = ["games"]"#, "read = []"));
    let e = r.call("games.findByPath", json!({ "handle": handle }), 1).unwrap_err();
    assert!(e.contains("library.read.games"), "{e}");
}

#[test]
fn files_space_and_find_programs_take_their_limits() {
    let (r, _, handle) = rig_with_folder(LOCAL);
    let space = r.call("files.space", json!({ "handle": handle }), 1).unwrap();
    assert!(space["total"].as_u64().unwrap() > 0 && space["free"].as_u64().is_some(), "{space}");
    assert_eq!(r.call("fs.space", json!({ "handle": handle }), 1).unwrap()["total"], space["total"]);
    assert!(r.call("files.space", json!({ "handle": "nope" }), 1).is_err());
    for i in 0..3 {
        std::fs::write(r.dir.path().join(format!("work/Tool{i}.exe")), b"MZ").unwrap();
    }
    let all = r.call("files.findPrograms", json!({ "handle": handle }), 1).unwrap();
    assert_eq!(all.as_array().unwrap().len(), 4);
    let two = r.call("fs.findPrograms", json!({ "handle": handle, "max": 2 }), 1).unwrap();
    assert_eq!(two.as_array().unwrap().len(), 2);
    let shallow = r.call("files.findPrograms", json!({ "handle": handle, "depth": 1 }), 1).unwrap();
    assert_eq!(shallow.as_array().unwrap().len(), 3, "game.exe is two folders down");
}
