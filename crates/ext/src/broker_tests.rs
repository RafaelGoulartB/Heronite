use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde_json::json;

use super::*;
use crate::fs_broker::DEFAULT_GESTURE_TTL;
use crate::library_host::{
    AchievementImport, AchievementRecord, AchievementUpdate, AppInfo, AppMode, ArtGift, ArtOutcome, ColorScheme, EmulatorInfo,
    EmulatorProfileInfo, GameQuery, GridPolicyPatch, HardwareInfo, HistoryCount, ImportCount, NamedItem, NoopLibraryHost, PeriodStats,
    PlayHistory, SessionRecord, UnlockCount, WebLoginRequest,
};
use crate::manifest::parse;
use crate::net_broker::MemorySecretBackend;
use crate::store_sync::StoreSyncReport;

#[derive(Default)]
struct Fake {
    noop: NoopLibraryHost,
    allow: AtomicUsize,
    asked: Mutex<Vec<String>>,
    opened: Mutex<Vec<String>>,
    started: Mutex<Vec<String>>,
    /// `install:<key>` / `uninstall:<key>`, as the extensions asked.
    flows: Mutex<Vec<String>>,
    running: Mutex<Vec<String>>,
    notified: AtomicUsize,
    picks: Mutex<Vec<PickRequest>>,
    pick_answer: Mutex<Option<PathBuf>>,
    save_answer: Mutex<Option<PathBuf>>,
    games: Mutex<Vec<GameRecord>>,
    by_path: Mutex<Vec<String>>,
    paths_asked: Mutex<Vec<PathBuf>>,
    added: Mutex<Vec<SideloadSpec>>,
    hardware: Mutex<Option<HardwareInfo>>,
    locked: AtomicBool,
    synced: Mutex<Vec<StoreGameEntry>>,
    selected: Mutex<Vec<String>>,
    route: Mutex<Option<String>>,
    notes: Mutex<Vec<NotificationRequest>>,
    questions: Mutex<Vec<Question>>,
    answer: Mutex<Option<QuestionAnswer>>,
    /// When set, the next question waits for a message on it before it is answered.
    hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    holding: AtomicBool,
    /// What `games.setAchievements` handed the host, and the refusal it answers with when set.
    imports: Mutex<Vec<AchievementImport>>,
    import_refusal: Mutex<Option<String>>,
    /// What `games.updateAchievements` handed the host (each update's game key and ids).
    updates: Mutex<Vec<(String, Vec<String>)>>,
    /// What `games.addSessions` handed the host.
    histories: Mutex<Vec<PlayHistory>>,
    /// What `games.setArt` handed the host.
    art: Mutex<Vec<ArtGift>>,
    /// What `ui.copy` handed the host.
    copies: Mutex<Vec<CopyRequest>>,
    /// The download queue `downloads.list` reads, and `pause:<ext>` /
    /// `resume:<ext>` as the extensions asked.
    downloads: Mutex<crate::downloads::DownloadQueue>,
    download_calls: Mutex<Vec<String>>,
}

impl LibraryHost for Fake {
    fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String> {
        Ok(self.games.lock().iter().find(|g| g.key == key).cloned())
    }
    fn query_games(&self, q: &GameQuery) -> Result<Vec<GameRecord>, String> {
        let hidden = q.filter.as_ref().and_then(|f| f.get("hidden")).and_then(Value::as_bool);
        Ok(self.games.lock().iter().filter(|g| hidden.is_none_or(|h| g.hidden == h)).cloned().collect())
    }
    fn hidden_locked(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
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
    fn game_achievements(&self, _: &str, source: Option<&str>) -> Result<Vec<AchievementRecord>, String> {
        Ok(vec![AchievementRecord {
            source: source.unwrap_or("primary").to_string(),
            id: "A".into(),
            name: "Alpha".into(),
            progress: Some((3, 4)),
            unlocked: false,
            unlocked_at: None,
        }])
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
    fn install_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        self.flows.lock().push(format!("install:{key} by {ext_id}"));
        Ok(())
    }
    fn uninstall_game(&self, ext_id: &str, key: &str) -> Result<(), String> {
        self.flows.lock().push(format!("uninstall:{key} by {ext_id}"));
        Ok(())
    }
    fn running_games(&self) -> Result<Vec<String>, String> {
        Ok(self.running.lock().clone())
    }
    fn hardware(&self) -> Result<Option<HardwareInfo>, String> {
        Ok(self.hardware.lock().clone())
    }
    fn downloads(&self) -> Result<crate::downloads::DownloadQueue, String> {
        Ok(self.downloads.lock().clone())
    }
    fn pause_downloads(&self, ext_id: &str) -> Result<bool, String> {
        self.download_calls.lock().push(format!("pause:{ext_id}"));
        Ok(!self.downloads.lock().queue.is_empty())
    }
    fn resume_downloads(&self, ext_id: &str) -> Result<bool, String> {
        self.download_calls.lock().push(format!("resume:{ext_id}"));
        Ok(self.downloads.lock().state == crate::downloads::QueueState::Paused)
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
    fn sync_store_games(&self, _: &str, _: &str, g: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
        let added = g.len();
        self.synced.lock().extend(g);
        Ok(StoreSyncReport { added, ..Default::default() })
    }
    fn list_emulators(&self) -> Result<Vec<EmulatorInfo>, String> {
        let profile = EmulatorProfileInfo {
            id: "p1".into(),
            name: "SNES".into(),
            platform_id: Some("nintendo_super_nes".into()),
            ..Default::default()
        };
        Ok(vec![EmulatorInfo { id: "e1".into(), name: "RetroArch".into(), definition_id: "retroarch".into(), profiles: vec![profile] }])
    }
    fn selected_games(&self) -> Result<Vec<String>, String> {
        Ok(self.selected.lock().clone())
    }
    fn app_info(&self) -> Result<AppInfo, String> {
        Ok(AppInfo {
            version: "2.3.0".into(),
            language: "pt-BR".into(),
            mode: AppMode::Desktop,
            scheme: ColorScheme::Light,
            os: "linux".into(),
            route: self.route.lock().clone(),
        })
    }
    fn remove_owned_games(&self, e: &str, k: Vec<String>) -> Result<usize, String> {
        self.noop.remove_owned_games(e, k)
    }
    /// Every unlock is new and may be announced, as for a running game whose imported set it shows.
    fn update_achievements(
        &self,
        _: &str,
        key: &str,
        updates: Vec<AchievementUpdate>,
        may_announce: &mut dyn FnMut() -> bool,
    ) -> Result<UnlockCount, String> {
        if let Some(refusal) = self.import_refusal.lock().clone() {
            return Err(refusal);
        }
        self.updates.lock().push((key.to_owned(), updates.iter().map(|u| u.id.clone()).collect()));
        let unlocked = updates.iter().filter(|u| u.unlocked == Some(true)).count();
        let announced = (0..unlocked).filter(|_| may_announce()).count();
        Ok(UnlockCount { unlocked, announced })
    }
    fn set_achievements(&self, ext_id: &str, label: &str, games: Vec<AchievementImport>) -> Result<(UndoEntry, Vec<ImportCount>), String> {
        if let Some(refusal) = self.import_refusal.lock().clone() {
            return Err(refusal);
        }
        let counts = games
            .iter()
            .map(|g| ImportCount {
                key: g.key.clone(),
                total: g.achievements.len(),
                unlocked: g.achievements.iter().filter(|a| a.unlocked).count(),
            })
            .collect();
        let changes = games
            .iter()
            .map(|g| crate::FieldDelta {
                game_key: g.key.clone(),
                field: "achievements".into(),
                before: Value::Null,
                after: json!(g.achievements.len()),
            })
            .collect();
        self.imports.lock().extend(games);
        let undo = UndoEntry { id: "1".into(), ext_id: ext_id.into(), label: label.into(), created_at: 0, changes };
        Ok((undo, counts))
    }
    fn add_sessions(&self, ext_id: &str, label: &str, games: Vec<PlayHistory>) -> Result<(UndoEntry, Vec<HistoryCount>), String> {
        let counts = games
            .iter()
            .map(|g| HistoryCount {
                key: g.key.clone(),
                added: g.sessions.len(),
                skipped: 0,
                playtime_mins: g.playtime_mins.unwrap_or_default(),
            })
            .collect();
        let changes = games
            .iter()
            .map(|g| crate::FieldDelta {
                game_key: g.key.clone(),
                field: "playtime".into(),
                before: Value::Null,
                after: json!(g.sessions.len()),
            })
            .collect();
        self.histories.lock().extend(games);
        let undo = UndoEntry { id: "1".into(), ext_id: ext_id.into(), label: label.into(), created_at: 0, changes };
        Ok((undo, counts))
    }
    fn set_art(&self, ext_id: &str, label: &str, games: Vec<ArtGift>) -> Result<(UndoEntry, Vec<ArtOutcome>), String> {
        let mut outcomes = Vec::new();
        let mut changes = Vec::new();
        for g in &games {
            let mut out = ArtOutcome { key: g.key.clone(), ..Default::default() };
            for p in &g.pictures {
                let kind = p.kind.clone();
                match &p.source {
                    PictureSource::File(f) => match f.read() {
                        Ok(_) => out.set.push(kind.clone()),
                        Err(why) => out.skipped.push(crate::library_host::SkippedPicture { kind: kind.clone(), why }),
                    },
                    PictureSource::Unusable(why) => {
                        out.skipped.push(crate::library_host::SkippedPicture { kind: kind.clone(), why: why.clone() })
                    }
                    PictureSource::TakeBack => out.removed.push(kind.clone()),
                }
                changes.push(crate::FieldDelta {
                    game_key: g.key.clone(),
                    field: format!("art.{kind}"),
                    before: Value::Null,
                    after: Value::Null,
                });
            }
            outcomes.push(out);
        }
        self.art.lock().extend(games);
        let undo = UndoEntry { id: "1".into(), ext_id: ext_id.into(), label: label.into(), created_at: 0, changes };
        Ok((undo, outcomes))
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
    fn notify(&self, _: &str, req: NotificationRequest) -> Result<(), String> {
        self.notes.lock().push(req);
        self.notified.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn navigate(&self, route: &str) -> Result<(), String> {
        self.opened.lock().push(format!("navigate:{route}"));
        Ok(())
    }
    fn desktop_view(&self) -> Result<Option<crate::desktop::DesktopView>, String> {
        Ok(Some((&heronite_data::ui_state::UiState::default()).into()))
    }
    fn run_action(&self, id: &str, action: heronite_package::desktop_action::DesktopAction) -> Result<(), String> {
        self.opened.lock().push(format!("{id}:{action:?}"));
        Ok(())
    }
    fn set_view(&self, id: &str, patch: crate::desktop::ViewPatch) -> Result<(), String> {
        self.opened.lock().push(format!("{id}:{:?}", patch.mode));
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
    fn ask_user(&self, _: &str, question: Question) -> Result<QuestionAnswer, String> {
        self.questions.lock().push(question);
        let hold = self.hold.lock().take();
        if let Some(release) = hold {
            self.holding.store(true, Ordering::SeqCst);
            let _ = release.recv();
        }
        Ok(self.answer.lock().clone().unwrap_or(QuestionAnswer::Cancelled))
    }
    fn copy_text(&self, _: &str, req: CopyRequest) -> Result<(), String> {
        self.copies.lock().push(req);
        Ok(())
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
    broker: Arc<RuntimeBroker>,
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
    let broker = Arc::new(RuntimeBroker::new(Arc::new(ExtDataStore::new()), host.clone(), gestures.clone(), cookies, secrets));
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
    assert_eq!(r.call("files.pick", json!({ "pickId": "work" }), 1).unwrap(), Value::Null);
    let folder = r.dir.path().join("work");
    std::fs::create_dir_all(&folder).unwrap();
    *r.host.pick_answer.lock() = Some(folder.clone());
    let got = r.call("files.pick", json!({ "pickId": "work", "title": "Choose\nit", "filters": [".ZIP"] }), 1).unwrap();
    assert_eq!(got["kind"], "folder");
    let handle = got["handle"].as_str().unwrap().to_owned();
    let seen = r.host.picks.lock().last().cloned().unwrap();
    assert_eq!((seen.pick_id.as_str(), seen.kind, seen.filters.clone()), ("work", PickKind::Folder, vec!["zip".to_owned()]));
    assert!(seen.title.as_deref().is_some_and(|t| t.starts_with("Choose") && !t.contains('\n')), "{:?}", seen.title);
    std::fs::write(folder.join("a.txt"), "hello").unwrap();
    assert_eq!(r.call("files.readText", json!({ "handle": handle, "rel": "a.txt" }), 1).unwrap(), json!("hello"));
    let e = r.call("files.pick", json!({ "pickId": "archive" }), 1).unwrap_err();
    assert!(e.contains("is for a file"), "{e}");
    *r.host.pick_answer.lock() = Some(folder.join("a.txt"));
    assert!(r.call("files.pick", json!({ "pickId": "work" }), 1).unwrap_err().contains("is for a folder"));
    assert_eq!(r.call("files.pick", json!({ "pickId": "archive" }), 1).unwrap()["kind"], "file");
    assert!(r.call("files.pick", json!({ "pickId": "archive", "filters": ["a b"] }), 1).is_err());
}

#[test]
fn a_bad_method_on_a_module_is_refused_by_the_call_table() {
    let r = rig("");
    assert!(r.call("nope.nothing", Value::Null, 0).unwrap_err().contains("unknown host operation"));
    for op in crate::ops::OPS {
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

/// The keys `games.query` gives, in order.
fn queried(r: &Rig) -> Vec<String> {
    let got = r.call("games.query", Value::Null, 1).unwrap();
    got.as_array().unwrap().iter().map(|g| g["key"].as_str().unwrap().to_owned()).collect()
}

fn with_a_hidden_game(read: &str) -> Rig {
    let r = rig(&format!("[permissions.library]\nread = {read}\n[permissions.launch]\ncontrol = true\n"));
    r.host.games.lock().extend([
        GameRecord { key: "shown".into(), ..Default::default() },
        GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
    ]);
    r.with_gesture(1);
    r
}

#[test]
fn library_read_hidden_sees_the_hidden_games() {
    let r = with_a_hidden_game(r#"["games", "hidden"]"#);
    assert_eq!(queried(&r), ["shown", "secret"]);
    let got = r.call("games.get", json!({ "key": "secret" }), 1).unwrap();
    assert_eq!((got["key"].as_str(), got["hidden"].as_bool()), (Some("secret"), Some(true)));
    assert!(r.broker.game_for("gate-demo", "secret").is_some());
    r.call("launch.start", json!({ "key": "secret" }), 1).unwrap();
    assert_eq!(*r.host.started.lock(), ["secret"]);
}

#[test]
fn without_library_read_hidden_a_hidden_game_is_not_there() {
    let r = with_a_hidden_game(r#"["games"]"#);
    assert_eq!(queried(&r), ["shown"]);
    let asked_hidden = r.call("games.query", json!({ "filter": { "hidden": true } }), 1).unwrap();
    assert!(asked_hidden.as_array().unwrap().iter().all(|g| g["key"] != "secret"), "asking for hidden games gives none: {asked_hidden}");
    assert_eq!(r.call("games.get", json!({ "key": "secret" }), 1).unwrap(), Value::Null);
    assert!(r.broker.game_for("gate-demo", "secret").is_none());
    for (op, args) in [
        ("launch.start", json!({ "key": "secret" })),
        ("launch.stop", json!({ "key": "secret" })),
        ("games.applyBatch", json!({ "changes": [{ "gameKey": "secret", "favourite": true }] })),
    ] {
        let e = r.call(op, args, 1).unwrap_err();
        assert!(e.contains("no game secret"), "{op}: {e}");
    }
    r.with_gesture(2);
    let e = r.call("app.openMetadataEditor", json!({ "key": "secret" }), 2).unwrap_err();
    assert!(e.contains("no game secret"), "{e}");
    assert!(r.host.started.lock().is_empty() && r.host.opened.lock().is_empty());
    r.call("launch.start", json!({ "key": "shown" }), 1).unwrap();
    assert_eq!(*r.host.started.lock(), ["shown"]);
}

#[test]
fn hidden_games_behind_the_pin_stay_out_until_it_is_typed() {
    let r = with_a_hidden_game(r#"["games", "hidden"]"#);
    r.host.locked.store(true, Ordering::SeqCst);
    assert_eq!(queried(&r), ["shown"]);
    assert_eq!(r.call("games.get", json!({ "key": "secret" }), 1).unwrap(), Value::Null);
    assert!(r.call("launch.start", json!({ "key": "secret" }), 1).is_err());
    r.host.locked.store(false, Ordering::SeqCst);
    assert_eq!(queried(&r), ["shown", "secret"]);
}

#[test]
fn http_redirect_is_follow_or_manual() {
    let r = rig("\n[permissions.network]\nhosts = [\"api.example.org\"]\n");
    for bad in [json!("never"), json!(true)] {
        let e = r.call("http.request", json!({ "url": "https://api.example.org/x", "redirect": bad }), 1).unwrap_err();
        assert!(e.contains("\"follow\" or \"manual\""), "{e}");
    }
    let e = r.broker.effect_http("gate-demo", json!({ "url": "https://api.example.org/x", "redirect": "Manual" })).unwrap_err();
    assert!(e.contains("\"follow\" or \"manual\""), "{e}");
}

#[test]
fn resolver_call_failures_do_not_record_private_data() {
    let r = rig("[permissions.network]\nhosts = [\"store.test\"]");
    let noted = Arc::new(Mutex::new(Vec::new()));
    let sink = noted.clone();
    r.broker.set_activity_recorders(|_, _| {}, move |_, msg| sink.lock().push(msg.to_owned()));
    let args = json!({"url":"https://store.test/", "redirect":"secret"});
    let err = r.broker.handle_private_call_in("gate-demo", "http.request", args.clone(), 1).unwrap_err();
    assert!(!err.contains("secret"));
    assert!(noted.lock().is_empty());
    assert!(r.call("http.request", args, 2).unwrap_err().contains("secret"));
    assert_eq!(noted.lock().len(), 1, "ordinary calls still report errors");
}

#[test]
fn store_sync_ignores_a_last_played_that_is_not_a_date_and_syncs_the_rest() {
    let r = rig("\n[permissions.library]\nstore = true\n\n[library]\nstore = \"demo\"\nname = \"Demo\"\n");
    let noted = Arc::new(Mutex::new(Vec::new()));
    let sink = noted.clone();
    r.broker.set_activity_recorders(|_, _| {}, move |id: &str, msg: &str| sink.lock().push(format!("{id}: {msg}")));
    let games = json!([
        { "storeGameId": "1", "title": "A", "lastPlayed": "soon" },
        { "storeGameId": "2", "title": "B", "lastPlayed": "2026-11-07T12:00:00Z" },
        { "storeGameId": "3", "title": "C", "lastPlayed": "2999-01-01T00:00:00Z" },
    ]);
    r.call("store.sync", json!({ "games": games }), 1).unwrap();
    let synced = r.host.synced.lock().clone();
    let last: Vec<Option<&str>> = synced.iter().map(|g| g.last_played.as_deref()).collect();
    assert_eq!(last, [None, Some("2026-11-07T12:00:00.000Z"), None]);
    let noted = noted.lock().clone();
    assert_eq!(noted.len(), 1, "said once for the call: {noted:?}");
    assert!(noted[0].contains("lastPlayed of 2 game(s) was ignored") && noted[0].contains("\"soon\" is not a date and time"), "{noted:?}");
}

const ROMS: &str = r#"
[permissions.library]
store = true
read = ["emulators"]

[permissions.files]
pick = [{ id = "roms", kind = "folder", access = "read-write", purpose = "ROMs" }]

[library]
store = "demo"
name = "Demo"
"#;

/// A store extension with a granted ROM folder holding `Snes/Here.sfc`, its handle, and a folder beside it.
fn rig_with_roms() -> (Rig, PathBuf, String) {
    let r = rig(ROMS);
    let folder = r.dir.path().join("roms");
    std::fs::create_dir_all(folder.join("Snes")).unwrap();
    std::fs::write(folder.join("Snes/Here.sfc"), b"rom").unwrap();
    std::fs::create_dir_all(r.dir.path().join("outside")).unwrap();
    std::fs::write(r.dir.path().join("outside/Away.sfc"), b"rom").unwrap();
    *r.host.pick_answer.lock() = Some(folder.clone());
    r.with_gesture(1);
    let handle = r.call("files.pick", json!({ "pickId": "roms" }), 1).unwrap()["handle"].as_str().unwrap().to_owned();
    (r, std::fs::canonicalize(folder).unwrap(), handle)
}

fn emulator_game(id: &str, handle: &str, rom: &str, installed: bool) -> Value {
    json!({ "storeGameId": id, "title": id, "installed": installed,
        "launch": { "kind": "emulator", "emulator_id": "e1", "profile_id": "p1", "handle_id": handle, "rom_path": rom } })
}

#[test]
fn store_sync_finds_an_emulated_game_s_rom_inside_its_granted_folder() {
    let (r, folder, handle) = rig_with_roms();
    let games =
        json!([emulator_game("here", &handle, "Snes/Here.sfc", true), emulator_game("later", &handle, "Snes/New/Later.sfc", false)]);
    r.call("store.sync", json!({ "games": games }), 1).unwrap();
    let synced = r.host.synced.lock().clone();
    let file = |i: usize| match &synced[i].launch {
        StoreLaunchKind::Emulator { rom_file, profile_id, .. } => (rom_file.clone(), profile_id.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(file(0), (Some(folder.join("Snes/Here.sfc")), "p1".to_owned()));
    assert_eq!(file(1).0, Some(folder.join("Snes/New/Later.sfc")), "a ROM not downloaded yet is fine");
}

#[test]
fn store_sync_refuses_a_rom_outside_its_granted_folder() {
    // The folder is only linked into where links exist.
    #[cfg_attr(not(unix), allow(unused_variables))]
    let (r, folder, handle) = rig_with_roms();
    #[cfg(unix)]
    std::os::unix::fs::symlink(r.dir.path().join("outside"), folder.join("Link")).unwrap();
    let refused = |rom: &str, handle: &str| {
        let e = r.call("store.sync", json!({ "games": [emulator_game("x", handle, rom, false)] }), 1).unwrap_err();
        assert!(e.starts_with("game \"x\": rom_path"), "{rom}: {e}");
        e
    };
    assert!(refused("../outside/Away.sfc", &handle).contains("'..'"));
    assert!(refused("/etc/passwd", &handle).contains("absolute paths are not allowed"));
    assert!(refused("", &handle).contains("names no file"));
    assert!(refused("Snes/../../outside/Away.sfc", &handle).contains("'..'"));
    assert!(refused("Snes/Here.sfc", "h-nope").contains("unknown or revoked file handle"));
    #[cfg(unix)]
    assert!(refused("Link/Away.sfc", &handle).contains("symbolic links are refused"));
    assert!(r.host.synced.lock().is_empty(), "nothing is written when one entry is refused");
    // A ROM the extension could not name a folder for.
    let e = r
        .call(
            "store.sync",
            json!({ "games": [{ "storeGameId": "y", "title": "Y",
        "launch": { "kind": "emulator", "emulator_id": "e1", "rom_path": "a.sfc" } }] }),
            1,
        )
        .unwrap_err();
    assert!(e.contains("profile_id") || e.contains("handle_id"), "{e}");
}

#[test]
fn store_sync_refuses_a_download_plan_the_manifest_does_not_list_or_a_bad_one() {
    let (r, _folder, handle) = rig_with_roms();
    let mut game = emulator_game("x", &handle, "Snes/Later.sfc", false);
    game["installPlan"] = json!({ "kind": "download", "url": "http://192.168.1.10:8080/rom", "auth": { "secret": "token" } });
    let e = r.call("store.sync", json!({ "games": [game.clone()] }), 1).unwrap_err();
    assert_eq!(e, "game \"x\": installPlan: the manifest's [library] install does not list \"download\"");
    assert!(r.host.synced.lock().is_empty());

    let r = rig(&ROMS.replace("name = \"Demo\"", "name = \"Demo\"\ninstall = [\"download\"]"));
    *r.host.pick_answer.lock() = Some(r.dir.path().to_path_buf());
    r.with_gesture(1);
    let handle = r.call("files.pick", json!({ "pickId": "roms" }), 1).unwrap()["handle"].as_str().unwrap().to_owned();
    game["launch"]["handle_id"] = json!(handle);
    r.call("store.sync", json!({ "games": [game.clone()] }), 1).unwrap();
    assert_eq!(r.host.synced.lock().len(), 1);
    game["installPlan"]["sha256"] = json!("nope");
    let e = r.call("store.sync", json!({ "games": [game] }), 1).unwrap_err();
    assert_eq!(e, "game \"x\": installPlan: sha256 is not 64 hexadecimal digits");
}

#[test]
fn store_sync_refuses_handoffs_outside_the_declared_hosts() {
    let r = rig(r#"
[permissions.library]
store = true
[permissions.network]
hosts = ["store.test"]
[library]
store = "demo"
name = "Demo"
install = ["handoff"]
"#);
    let sync = |uri: &str| {
        r.call(
            "store.sync",
            json!({"games": [{
                "storeGameId":"one", "title":"One", "installPlan":{"kind":"handoff", "uri":uri}
            }]}),
            1,
        )
    };
    for bad in ["https://other.test/secret", "https://store.test.evil.test/", "https://store.test/keys?token=secret"] {
        assert!(!sync(bad).unwrap_err().contains("secret"));
        assert!(r.host.synced.lock().is_empty());
    }
    sync("https://store.test/keys").unwrap();
    assert_eq!(r.host.synced.lock().len(), 1);
}

#[test]
fn emulators_list_needs_its_read_scope_and_names_no_path() {
    let (r, ..) = rig_with_roms();
    let got = r.call("emulators.list", Value::Null, 1).unwrap();
    assert_eq!(got[0]["id"], "e1");
    assert_eq!(got[0]["profiles"][0]["platformId"], "nintendo_super_nes");
    let m = parse(&format!("{BASE}{ROMS}")).unwrap();
    assert!(crate::ops::allowed(&permissions::granted_modules(&m), "emulators.list"));
    let line = permissions::summary(&m).into_iter().find(|i| i.key == "library.read.emulators").unwrap();
    assert_eq!(line.level, RiskLevel::Low);

    let r = rig("\n[permissions.library]\nread = [\"games\"]\n");
    let e = r.call("emulators.list", Value::Null, 1).unwrap_err();
    assert!(e.contains("library.read.emulators"), "{e}");
    assert!(!crate::ops::allowed(
        &permissions::granted_modules(&parse(&format!("{BASE}\n[permissions.library]\nread = [\"games\"]\n")).unwrap()),
        "emulators.list"
    ));
}

#[test]
fn desktop_controls_require_a_new_grant_and_a_gesture_but_discovery_is_public() {
    let denied = rig("");
    let advertised = denied.call("app.capabilities", Value::Null, 0).unwrap();
    assert!(advertised["desktopActions"].as_array().unwrap().contains(&json!("view.grid")));
    assert!(denied.call("app.view", Value::Null, 0).is_err());
    denied.with_gesture(1);
    let grid_only = rig("[permissions.ui]\nlayout = true\n");
    assert!(grid_only.call("app.view", Value::Null, 0).is_err());
    grid_only.with_gesture(1);
    let r = rig("[permissions.ui]\ndesktop = true\n");
    assert!(r.call("app.view", Value::Null, 0).unwrap().get("list").is_some());
    for (op, args) in [("app.runAction", json!({"id":"view.grid"})), ("app.setView", json!({"mode":"grid","sort":"playtime"}))] {
        assert!(denied.call(op, args.clone(), 1).unwrap_err().contains("ui.desktop"));
        assert!(grid_only.call(op, args.clone(), 1).unwrap_err().contains("ui.desktop"));
        assert!(r.call(op, args.clone(), 0).unwrap_err().contains("user gesture"));
        r.with_gesture(3);
        assert_eq!(r.call(op, args, 3).unwrap(), json!(true));
    }
    assert!(r.call("app.runAction", json!({"id":"launch.start"}), 3).is_err());
    assert!(r.call("app.setView", json!({"mode":"grid","showHidden":true}), 3).is_err());
    assert_eq!(r.host.opened.lock().as_slice(), ["gate-demo:Grid", "gate-demo:Some(Grid)"]);
    assert!(denied.host.opened.lock().is_empty());
}

#[test]
fn app_info_needs_no_permission_nor_gesture_and_hides_other_extensions_pages() {
    let r = rig("");
    *r.host.route.lock() = Some("stats".into());
    let got = r.call("app.info", Value::Null, 0).unwrap();
    assert_eq!(
        got,
        json!({ "version": "2.3.0", "language": "pt-BR", "mode": "desktop", "scheme": "light", "os": "linux", "route": "stats" })
    );
    *r.host.route.lock() = Some("ext:gate-demo/board".into());
    assert_eq!(r.call("app.info", Value::Null, 0).unwrap()["route"], "ext:gate-demo/board", "its own page is named");
    *r.host.route.lock() = Some("ext:other-ext/board".into());
    assert_eq!(r.call("app.info", Value::Null, 0).unwrap()["route"], "extension", "another extension's page is not");
    *r.host.route.lock() = None;
    assert_eq!(r.call("app.info", Value::Null, 0).unwrap()["route"], Value::Null);
    let m = parse(BASE).unwrap();
    assert!(crate::ops::allowed(&permissions::granted_modules(&m), "app.info"));
}

#[test]
fn games_selected_needs_the_games_scope_and_leaves_hidden_games_out() {
    let r = rig("");
    assert!(r.call("games.selected", Value::Null, 0).unwrap_err().contains("library.read.games"));
    assert!(!crate::ops::allowed(&permissions::granted_modules(&parse(BASE).unwrap()), "games.selected"));

    let r = with_a_hidden_game(r#"["games"]"#);
    *r.host.selected.lock() = vec!["shown".into(), "secret".into()];
    assert_eq!(r.call("games.selected", Value::Null, 0).unwrap(), json!({ "keys": ["shown"] }), "no gesture needed");
    assert_eq!(r.call("library.selected", Value::Null, 0).unwrap(), json!({ "keys": ["shown"] }));
    *r.host.selected.lock() = vec!["secret".into()];
    assert_eq!(r.call("games.selected", Value::Null, 0).unwrap(), json!({ "keys": [] }));

    let r = with_a_hidden_game(r#"["games", "hidden"]"#);
    *r.host.selected.lock() = vec!["shown".into(), "secret".into()];
    assert_eq!(r.call("games.selected", Value::Null, 0).unwrap(), json!({ "keys": ["shown", "secret"] }));
    r.host.locked.store(true, Ordering::SeqCst);
    assert_eq!(r.call("games.selected", Value::Null, 0).unwrap(), json!({ "keys": ["shown"] }), "locked behind the PIN");
}

#[test]
fn navigating_to_a_game_needs_a_gesture_and_a_game_it_may_see() {
    let r = with_a_hidden_game(r#"["games"]"#);
    let e = r.call("app.navigate", json!({ "route": "game:shown" }), 2).unwrap_err();
    assert!(e.contains("requires an active user gesture"), "{e}");
    assert_eq!(r.call("app.navigate", json!({ "route": "game:shown" }), 1).unwrap(), json!(true));
    let e = r.call("app.navigate", json!({ "route": "game:secret" }), 1).unwrap_err();
    assert!(e.contains("no game secret"), "a hidden game acts as not there: {e}");
    assert_eq!(*r.host.opened.lock(), ["navigate:game:shown"]);
    assert!(r.broker.sees_game("gate-demo", "shown") && !r.broker.sees_game("gate-demo", "secret"));
    assert!(!r.broker.sees_game("not-registered", "shown"));

    let r = with_a_hidden_game(r#"["games", "hidden"]"#);
    r.call("app.navigate", json!({ "route": "game:secret" }), 1).unwrap();
    assert!(r.broker.sees_game("gate-demo", "secret"));
}

const COMMANDS: &str = r#"
[[contributes.commands]]
id = "app-info"
label = "App info"
"#;

#[test]
fn a_question_is_asked_only_while_answering_the_user() {
    let r = rig("");
    for (op, args) in [
        ("ui.confirm", json!({ "title": "Sure?" })),
        ("ui.prompt", json!({ "title": "Name" })),
        ("ui.choose", json!({ "title": "Pick", "items": [{ "id": "a", "label": "A" }] })),
    ] {
        let e = r.call(op, args.clone(), 1).unwrap_err();
        assert!(e.contains("requires an active user gesture"), "{op}: {e}");
        assert!(r.call(op, args, 0).is_err());
    }
    assert!(r.host.questions.lock().is_empty(), "nothing was shown");
}

#[test]
fn a_question_that_breaks_a_limit_is_refused() {
    let r = rig("");
    r.with_gesture(1);
    let refused = |op: &str, args: Value, why: &str| {
        let e = r.call(op, args.clone(), 1).unwrap_err();
        assert!(e.contains(why), "{op} {args}: {e}");
    };
    let item = |id: &str| json!({ "id": id, "label": "L" });
    refused("ui.confirm", json!({}), "\"title\"");
    refused("ui.confirm", json!({ "title": "t".repeat(121) }), "title is longer than 120");
    refused("ui.confirm", json!({ "title": "a\u{200b}b" }), "invisible");
    refused("ui.confirm", json!({ "title": "a\nb" }), "control characters");
    refused("ui.confirm", json!({ "title": "T", "message": "m".repeat(4_001) }), "message is longer than 4000");
    refused("ui.confirm", json!({ "title": "T", "message": "a\u{202e}b" }), "invisible");
    refused("ui.confirm", json!({ "title": "T", "confirm": "c".repeat(65) }), "confirm is longer than 64");
    refused("ui.confirm", json!({ "title": "T", "cancel": "c".repeat(65) }), "cancel is longer than 64");
    refused("ui.confirm", json!({ "title": "T", "danger": "yes" }), "danger");
    refused("ui.prompt", json!({ "title": "T", "label": "l".repeat(65) }), "label is longer than 64");
    refused("ui.prompt", json!({ "title": "T", "value": "v".repeat(4_001) }), "value is longer than 4000");
    refused("ui.prompt", json!({ "title": "T", "value": "two\nlines" }), "control characters");
    refused("ui.prompt", json!({ "title": "T", "placeholder": "p".repeat(121) }), "placeholder is longer than 120");
    refused("ui.choose", json!({ "title": "T", "items": [] }), "1 to 50");
    refused("ui.choose", json!({ "title": "T", "items": (0..51).map(|i| item(&i.to_string())).collect::<Vec<_>>() }), "1 to 50");
    refused("ui.choose", json!({ "title": "T", "items": [item("a"), item("a")] }), "two items have the id \"a\"");
    refused("ui.choose", json!({ "title": "T", "items": [item(&"i".repeat(65))] }), "id is longer than 64");
    refused("ui.choose", json!({ "title": "T", "items": [{ "id": "a", "label": "l".repeat(121) }] }), "label is longer than 120");
    refused(
        "ui.choose",
        json!({ "title": "T", "items": [{ "id": "a", "label": "L", "description": "d".repeat(241) }] }),
        "description is longer than 240",
    );
    refused("ui.choose", json!({ "title": "T", "items": [{ "id": "a" }] }), "\"label\"");
    assert!(r.host.questions.lock().is_empty(), "nothing was shown");
}

#[test]
fn the_answers_of_the_questions_have_their_shapes() {
    let r = rig("");
    r.with_gesture(1);
    let confirm = json!({ "title": "Remove 12 tags?", "message": "This cannot be undone.\nReally.", "confirm": "Remove", "danger": true });
    assert_eq!(r.call("ui.confirm", confirm.clone(), 1).unwrap(), json!(false), "closing it is a no");
    *r.host.answer.lock() = Some(QuestionAnswer::Confirmed);
    assert_eq!(r.call("ui.confirm", confirm, 1).unwrap(), json!(true));
    let shown = r.host.questions.lock().last().cloned().unwrap();
    assert_eq!(shown.message.as_deref(), Some("This cannot be undone.\nReally."));
    assert_eq!(shown.kind, QuestionKind::Confirm { confirm: Some("Remove".into()), cancel: None, danger: true });

    let prompt = json!({ "title": "New collection", "label": "Name", "value": "Backlog", "placeholder": "A name" });
    *r.host.answer.lock() = Some(QuestionAnswer::Text("Back\nlog\u{200b}".into()));
    assert_eq!(r.call("ui.prompt", prompt.clone(), 1).unwrap(), json!("Backlog"), "one line, cleaned");
    *r.host.answer.lock() = Some(QuestionAnswer::Text(String::new()));
    assert_eq!(r.call("ui.prompt", prompt.clone(), 1).unwrap(), json!(""));
    *r.host.answer.lock() = Some(QuestionAnswer::Text("x".repeat(5_000)));
    assert_eq!(r.call("ui.prompt", prompt.clone(), 1).unwrap().as_str().map(str::len), Some(4_000));
    *r.host.answer.lock() = Some(QuestionAnswer::Cancelled);
    assert_eq!(r.call("ui.prompt", prompt, 1).unwrap(), Value::Null);

    let choose = json!({ "title": "Move to", "items": [{ "id": "a", "label": "Arcade", "description": "12 games" }, { "id": "b", "label": "Backlog" }] });
    *r.host.answer.lock() = Some(QuestionAnswer::Chosen("b".into()));
    assert_eq!(r.call("ui.choose", choose.clone(), 1).unwrap(), json!("b"));
    *r.host.answer.lock() = Some(QuestionAnswer::Chosen("z".into()));
    assert_eq!(r.call("ui.choose", choose.clone(), 1).unwrap(), Value::Null, "only an id it offered");
    *r.host.answer.lock() = Some(QuestionAnswer::Cancelled);
    assert_eq!(r.call("ui.choose", choose, 1).unwrap(), Value::Null);
}

#[test]
fn a_second_question_while_one_is_open_is_refused() {
    let r = rig("");
    r.with_gesture(1);
    r.with_gesture(2);
    let (release, hold) = std::sync::mpsc::channel();
    *r.host.hold.lock() = Some(hold);
    *r.host.answer.lock() = Some(QuestionAnswer::Confirmed);
    std::thread::scope(|s| {
        let first = s.spawn(|| r.call("ui.confirm", json!({ "title": "First" }), 1));
        while !r.host.holding.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let e = r.call("ui.prompt", json!({ "title": "Second" }), 2).unwrap_err();
        assert!(e.contains("another question of this extension is open"), "{e}");
        release.send(()).unwrap();
        assert_eq!(first.join().unwrap().unwrap(), json!(true));
    });
    assert_eq!(r.call("ui.prompt", json!({ "title": "Third" }), 2).unwrap(), Value::Null, "once answered, another may be asked");
}

#[test]
fn a_notification_s_action_runs_one_of_the_extension_s_own_commands() {
    let r = rig(COMMANDS);
    let action = json!({ "label": "Open info", "command": "app-info", "args": { "from": "toast" } });
    assert_eq!(r.call("ui.notify", json!({ "message": "Done", "action": action }), 0).unwrap(), json!(true), "no gesture needed");
    let sent = r.host.notes.lock().last().cloned().unwrap().action.unwrap();
    assert_eq!((sent.label.as_str(), sent.command.as_str(), sent.args), ("Open info", "app-info", json!({ "from": "toast" })));
    r.call("ui.notify", json!({ "message": "Plain" }), 0).unwrap();
    assert_eq!(r.host.notes.lock().last().unwrap().action, None);

    let e = r.call("ui.notify", json!({ "message": "x", "action": { "label": "Go", "command": "nope" } }), 0).unwrap_err();
    assert!(e.contains("\"nope\" is not one of the extension's [[contributes.commands]]"), "{e}");
    let e = r.call("ui.notify", json!({ "message": "x", "action": { "label": "l".repeat(41), "command": "app-info" } }), 0).unwrap_err();
    assert!(e.contains("label is longer than 40"), "{e}");
    let e = r
        .call("ui.notify", json!({ "message": "x", "action": { "label": "Go", "command": "app-info", "args": "a".repeat(2_100) } }), 0)
        .unwrap_err();
    assert!(e.contains("larger than 2048 bytes"), "{e}");
    assert_eq!(r.host.notified.load(Ordering::SeqCst), 2, "a refused action shows nothing");
}

#[test]
fn copying_to_the_clipboard_is_only_while_answering_the_user() {
    let r = rig("");
    let copy = json!({ "text": "Heronite copy test 42", "label": "Test line" });
    let e = r.call("ui.copy", copy.clone(), 0).unwrap_err();
    assert!(e.contains("requires an active user gesture"), "{e}");
    let e = r.call("ui.copy", copy.clone(), 1).unwrap_err();
    assert!(e.contains("requires an active user gesture"), "{e}");
    assert!(r.host.copies.lock().is_empty(), "nothing was copied on its own");
    r.with_gesture(1);
    assert_eq!(r.call("ui.copy", copy, 1).unwrap(), json!(true));
    assert_eq!(*r.host.copies.lock(), [CopyRequest { text: "Heronite copy test 42".into(), label: Some("Test line".into()) }]);
}

#[test]
fn copied_text_may_hold_lines_and_tabs_but_no_other_control_character() {
    let r = rig("");
    r.with_gesture(1);
    let text = "one\ttwo\r\nthree \u{200b}é";
    assert_eq!(r.call("ui.copy", json!({ "text": text }), 1).unwrap(), json!(true));
    assert_eq!(r.host.copies.lock().last().cloned(), Some(CopyRequest { text: text.into(), label: None }));
    assert!(r.call("ui.copy", json!({ "text": "x".repeat(100_000) }), 1).is_ok(), "100,000 characters");

    let refused = |args: Value, why: &str| {
        let e = r.call("ui.copy", args.clone(), 1).unwrap_err();
        assert!(e.contains(why), "{args}: {e}");
    };
    refused(json!({ "text": "x".repeat(100_001) }), "text is longer than 100000 characters");
    refused(json!({ "text": "a\u{0}b" }), "control characters other than line breaks and tabs");
    refused(json!({ "text": "a\u{1b}[31mb" }), "control characters other than line breaks and tabs");
    refused(json!({ "text": "" }), "text is empty");
    refused(json!({}), "\"text\"");
    refused(json!({ "text": 42 }), "text is not a string");
    refused(json!("bare text"), "takes an object");
    refused(json!({ "text": "t", "label": "l".repeat(41) }), "label is longer than 40");
    refused(json!({ "text": "t", "label": "two\nlines" }), "control characters");
    refused(json!({ "text": "t", "label": "a\u{202e}b" }), "invisible");
    assert_eq!(r.host.copies.lock().len(), 2, "a refused text is not copied");
}

const SYSTEM_NOTIFICATIONS: &str = "[permissions.ui]\nnotifications = true\n";

#[test]
fn a_system_notification_needs_its_permission() {
    let r = rig("");
    let e = r.call("ui.notify", json!({ "title": "News", "message": "m", "system": true }), 0).unwrap_err();
    assert!(e.contains("system: true needs [permissions.ui] notifications = true in the manifest"), "{e}");
    assert_eq!(r.host.notified.load(Ordering::SeqCst), 0, "refused, not quietly shown as a toast");
    let e = r.call("ui.notify", json!({ "message": "m", "system": "yes" }), 0).unwrap_err();
    assert!(e.contains("system is true or false"), "{e}");
    r.call("ui.notify", json!({ "message": "m", "system": false }), 0).unwrap();
    assert!(!r.host.notes.lock().last().unwrap().system);

    let r = rig(SYSTEM_NOTIFICATIONS);
    let news = json!({ "title": "News", "message": "A system notification from an extension", "system": true });
    assert_eq!(r.call("ui.notify", news, 0).unwrap(), json!(true), "no gesture needed: a background check found news");
    let sent = r.host.notes.lock().last().cloned().unwrap();
    assert!(sent.system);
    assert_eq!((sent.title.as_deref(), sent.message.as_str()), (Some("News"), "A system notification from an extension"));
    r.call("ui.notify", json!({ "message": "Toast only" }), 0).unwrap();
    assert!(!r.host.notes.lock().last().unwrap().system, "only when asked");
}

#[test]
fn a_system_notification_shows_at_most_once_every_30_seconds() {
    let r = rig(SYSTEM_NOTIFICATIONS);
    let news = json!({ "message": "News", "system": true });
    let systems = || r.host.notes.lock().iter().map(|n| n.system).collect::<Vec<_>>();
    assert_eq!(r.call("ui.notify", news.clone(), 0).unwrap(), json!(true));
    assert_eq!(r.call("ui.notify", news.clone(), 0).unwrap(), json!(true), "the call still answers true");
    assert_eq!(systems(), [true, false], "the second within 30 seconds is a toast only");
    // As if the last one were 31 seconds ago (unless the clock cannot go back that far).
    let Some(earlier) = Instant::now().checked_sub(Duration::from_secs(31)) else { return };
    r.broker.buckets.lock().get_mut(&("gate-demo".to_owned(), "notify.system")).unwrap().last = earlier;
    r.call("ui.notify", news, 0).unwrap();
    assert_eq!(systems(), [true, false, true]);
}

#[test]
fn install_and_uninstall_need_launch_control_a_gesture_and_a_game_it_may_see() {
    let r = rig("[permissions.library]\nread = [\"games\"]\n[permissions.launch]\nobserve = true\n");
    r.host.games.lock().push(GameRecord { key: "shown".into(), title: "Shown".into(), ..Default::default() });
    r.with_gesture(1);
    for op in ["launch.install", "launch.uninstall"] {
        let e = r.call(op, json!({ "key": "shown" }), 1).unwrap_err();
        assert!(e.contains("launch.control permission is not granted"), "{op}: {e}");
    }

    let r = with_a_hidden_game(r#"["games"]"#);
    r.host.games.lock().push(GameRecord { key: "owned".into(), installed: true, ..Default::default() });
    for (op, key) in [("launch.install", "shown"), ("launch.uninstall", "owned")] {
        let e = r.call(op, json!({ "key": key }), 2).unwrap_err();
        assert!(e.contains("requires an active user gesture"), "{op}: {e}");
        let e = r.call(op, json!({ "key": "secret" }), 1).unwrap_err();
        assert!(e.contains("no game secret"), "{op}: a hidden game acts as not there: {e}");
        assert!(r.call(op, json!({ "key": "gone" }), 1).unwrap_err().contains("no game gone"), "{op}");
        assert!(r.call(op, Value::Null, 1).unwrap_err().contains("\"key\""), "{op}");
    }
    assert!(r.host.flows.lock().is_empty(), "nothing refused reaches the app");
    assert_eq!(r.call("launch.install", json!({ "key": "shown" }), 1).unwrap(), json!(true));
    assert_eq!(r.call("launch.uninstall", json!({ "key": "owned" }), 1).unwrap(), json!(true));
    assert_eq!(*r.host.flows.lock(), ["install:shown by gate-demo", "uninstall:owned by gate-demo"]);

    let r = with_a_hidden_game(r#"["games", "hidden"]"#);
    r.call("launch.install", json!({ "key": "secret" }), 1).unwrap();
    assert_eq!(*r.host.flows.lock(), ["install:secret by gate-demo"]);
}

#[test]
fn install_refuses_a_game_that_is_installed_and_uninstall_one_that_is_not() {
    let r = with_a_hidden_game(r#"["games"]"#);
    r.host.games.lock().extend([
        GameRecord { key: "hades".into(), title: "Hades".into(), installed: true, ..Default::default() },
        GameRecord { key: "celeste".into(), title: "Celeste".into(), ..Default::default() },
        GameRecord { key: "untitled".into(), installed: true, ..Default::default() },
    ]);
    let e = r.call("launch.install", json!({ "key": "hades" }), 1).unwrap_err();
    assert_eq!(e, "Hades is already installed");
    let e = r.call("launch.uninstall", json!({ "key": "celeste" }), 1).unwrap_err();
    assert_eq!(e, "Celeste is not installed");
    let e = r.call("launch.install", json!({ "key": "untitled" }), 1).unwrap_err();
    assert_eq!(e, "untitled is already installed", "a game with no title is named by its key");
    assert!(r.host.flows.lock().is_empty());
}

#[test]
fn running_needs_launch_observe_and_leaves_hidden_games_out() {
    let r = with_a_hidden_game(r#"["games"]"#);
    *r.host.running.lock() = vec!["shown".into()];
    let e = r.call("launch.running", Value::Null, 0).unwrap_err();
    assert!(e.contains("launch.observe permission is not granted"), "launch.control is not enough: {e}");

    let r = rig("[permissions.launch]\nobserve = true\n");
    r.host.games.lock().extend([
        GameRecord { key: "shown".into(), ..Default::default() },
        GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
    ]);
    *r.host.running.lock() = vec!["shown".into(), "secret".into()];
    assert_eq!(r.call("launch.running", Value::Null, 0).unwrap(), json!({ "keys": ["shown"] }), "no gesture needed");
    *r.host.running.lock() = Vec::new();
    assert_eq!(r.call("launch.running", Value::Null, 0).unwrap(), json!({ "keys": [] }));

    let r = rig("[permissions.library]\nread = [\"games\", \"hidden\"]\n[permissions.launch]\nobserve = true\n");
    r.host.games.lock().push(GameRecord { key: "secret".into(), hidden: true, ..Default::default() });
    *r.host.running.lock() = vec!["secret".into()];
    assert_eq!(r.call("launch.running", Value::Null, 0).unwrap(), json!({ "keys": ["secret"] }));
    r.host.locked.store(true, Ordering::SeqCst);
    assert_eq!(r.call("launch.running", Value::Null, 0).unwrap(), json!({ "keys": [] }), "locked behind the PIN");
}

fn a_download_queue() -> crate::downloads::DownloadQueue {
    use crate::downloads::*;
    let queued = |key: &str, title: &str| QueuedDownload {
        key: key.into(),
        kind: DownloadKind::Install,
        title: Some(title.into()),
        added_at: "2026-12-18T10:00:00Z".into(),
    };
    DownloadQueue {
        state: QueueState::Running,
        current: Some(DownloadCurrent {
            key: "secret".into(),
            kind: DownloadKind::Install,
            title: Some("Secret".into()),
            percent: 42.5,
            downloaded_bytes: 123,
            speed_bytes: 456,
            eta_secs: Some(78),
        }),
        queue: vec![queued("secret", "Secret"), queued("shown", "Shown")],
        finished: vec![FinishedDownload {
            key: "secret".into(),
            kind: DownloadKind::Update,
            title: Some("Secret".into()),
            status: DownloadOutcome::Error,
            ended_at: "2026-12-18T09:00:00Z".into(),
            error: Some("https://cdn.example.org/x?token=abc123456789 refused\nsecond line".into()),
        }],
        paused_by: None,
    }
}

fn downloads_rig(perms: &str) -> Rig {
    let r = rig(perms);
    r.host.games.lock().extend([
        GameRecord { key: "shown".into(), ..Default::default() },
        GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
    ]);
    *r.host.downloads.lock() = a_download_queue();
    r
}

#[test]
fn the_download_queue_needs_downloads_observe_and_leaves_hidden_games_out() {
    let r = downloads_rig("[permissions.launch]\nobserve = true\n");
    let e = r.call("downloads.list", Value::Null, 0).unwrap_err();
    assert!(e.contains("downloads.observe permission is not granted"), "{e}");

    let r = downloads_rig("[permissions.downloads]\nobserve = true\n");
    let list = r.call("downloads.list", Value::Null, 0).unwrap();
    assert_eq!(list["state"], "running", "no gesture needed; the state still says it runs");
    assert_eq!(list["current"], Value::Null, "the running game is hidden to it");
    assert_eq!(list["queue"], json!([{ "key": "shown", "kind": "install", "addedAt": "2026-12-18T10:00:00Z" }]), "no title without games");
    assert_eq!(list["finished"], json!([]));
    assert_eq!(list["ownPause"], false);
    {
        let mut queue = r.host.downloads.lock();
        (queue.state, queue.paused_by) = (crate::downloads::QueueState::Paused, Some("gate-demo".into()));
    }
    assert_eq!(r.call("downloads.list", Value::Null, 0).unwrap()["ownPause"], true, "its own pause holds the queue");
    r.host.downloads.lock().paused_by = Some("another".into());
    assert_eq!(r.call("downloads.list", Value::Null, 0).unwrap()["ownPause"], false);

    let r = downloads_rig("[permissions.library]\nread = [\"games\", \"hidden\"]\n[permissions.downloads]\nobserve = true\n");
    let list = r.call("downloads.list", Value::Null, 0).unwrap();
    assert_eq!(list["current"]["title"], "Secret");
    assert_eq!(list["current"]["percent"], 42.5);
    assert_eq!(list["current"]["etaSecs"], 78);
    assert_eq!(list["queue"][1]["title"], "Shown");
    let error = list["finished"][0]["error"].as_str().unwrap();
    assert!(!error.contains("abc123456789") && !error.contains("second line"), "{error}");
    r.host.locked.store(true, Ordering::SeqCst);
    let list = r.call("downloads.list", Value::Null, 0).unwrap();
    assert_eq!((list["current"].clone(), list["queue"].as_array().unwrap().len()), (Value::Null, 1), "locked behind the PIN");
}

#[test]
fn pausing_and_resuming_need_downloads_control_but_no_gesture_and_keep_to_a_budget() {
    let r = downloads_rig("[permissions.downloads]\nobserve = true\n");
    for op in ["downloads.pause", "downloads.resume"] {
        let e = r.call(op, Value::Null, 0).unwrap_err();
        assert!(e.contains("downloads.control permission is not granted"), "{op}: {e}");
    }
    assert!(r.host.download_calls.lock().is_empty());

    let r = downloads_rig("[permissions.downloads]\nobserve = true\ncontrol = true\n");
    assert_eq!(r.call("downloads.pause", Value::Null, 0).unwrap(), json!(true));
    assert_eq!(r.call("downloads.resume", Value::Null, 0).unwrap(), json!(false), "not paused: nothing to resume");
    r.host.downloads.lock().state = crate::downloads::QueueState::Paused;
    assert_eq!(r.call("downloads.resume", Value::Null, 0).unwrap(), json!(true));
    r.host.downloads.lock().queue.clear();
    assert_eq!(r.call("downloads.pause", Value::Null, 0).unwrap(), json!(false), "nothing to pause");
    for _ in 0..2 {
        r.call("downloads.pause", Value::Null, 0).unwrap();
    }
    let e = r.call("downloads.resume", Value::Null, 0).unwrap_err();
    assert!(e.contains("limited to 6 calls a minute"), "the seventh in a minute: {e}");
    assert_eq!(r.host.download_calls.lock().len(), 6, "a refused call does not reach the app");
    assert_eq!(r.host.download_calls.lock()[0], "pause:gate-demo");
}

#[test]
fn the_download_budget_is_a_window_of_a_minute() {
    let start = Instant::now();
    let mut times = VecDeque::new();
    for i in 0..6 {
        assert!(take_from_window(&mut times, start + Duration::from_secs(i), 6, Duration::from_secs(60)));
    }
    assert!(!take_from_window(&mut times, start + Duration::from_secs(59), 6, Duration::from_secs(60)));
    assert!(take_from_window(&mut times, start + Duration::from_secs(60), 6, Duration::from_secs(60)), "a minute after the first");
    assert!(!take_from_window(&mut times, start + Duration::from_secs(60), 6, Duration::from_secs(60)));
    assert_eq!(times.len(), 6);
}

const IMPORTER: &str = "[permissions.library]\nread = [\"games\"]\nwrite = [\"achievements\"]\n";

fn importer() -> Rig {
    let r = rig(IMPORTER);
    r.host.games.lock().extend([
        GameRecord { key: "alpha".into(), ..Default::default() },
        GameRecord { key: "bravo".into(), ..Default::default() },
        GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
    ]);
    r
}

fn achievements(n: usize) -> Value {
    json!((0..n).map(|i| json!({ "id": format!("a{i}"), "name": format!("A {i}"), "unlocked": i == 0 })).collect::<Vec<_>>())
}

#[test]
fn reading_an_achievement_list_keeps_the_games_and_hidden_permission_checks() {
    let args = json!({ "key": "alpha", "source": "local" });
    assert!(rig("").call("games.achievements", args.clone(), 0).unwrap_err().contains("library.read.games"));
    let r = importer();
    let got = r.call("games.achievements", args, 0).unwrap();
    assert_eq!(got[0]["source"], "local");
    assert_eq!(got[0]["progress"], json!([3, 4]));
    assert_eq!(r.call("library.achievements", json!({ "key": "alpha" }), 0).unwrap()[0]["source"], "primary");
    assert_eq!(r.call("games.achievements", json!({ "key": "secret", "source": "imported" }), 0).unwrap(), json!([]));
    assert!(r.call("games.achievements", json!({ "key": "alpha", "source": 42 }), 0).is_err());
}

#[test]
fn the_achievements_scope_is_read_from_the_manifest() {
    let m = parse(&format!("{BASE}{IMPORTER}")).unwrap();
    assert_eq!(m.permissions.library.write, [LibraryWriteScope::Achievements]);
    let item = permissions::summary(&m).into_iter().find(|i| i.key == "library.write.achievements").unwrap();
    assert_eq!((item.title.as_str(), item.level), ("Adds achievements to games that have none of their own", RiskLevel::Medium));
    assert!(parse(&format!("{BASE}[permissions.library]\nwrite = [\"trophies\"]\n")).is_err(), "an unknown scope is refused");
}

#[test]
fn set_achievements_needs_the_achievements_write_scope() {
    let r = rig("[permissions.library]\nread = [\"games\"]\nwrite = [\"status\"]\n");
    r.host.games.lock().push(GameRecord { key: "alpha".into(), ..Default::default() });
    let e = r.call("games.setAchievements", json!({ "key": "alpha", "achievements": achievements(1) }), 1).unwrap_err();
    assert_eq!(e, "library.write.achievements permission is not granted");
    assert!(r.host.imports.lock().is_empty());
}

#[test]
fn set_achievements_needs_no_gesture_and_answers_the_counts_with_one_undo_entry() {
    let r = importer();
    let got = r.call("games.setAchievements", json!({ "key": "alpha", "achievements": achievements(3) }), 0).unwrap();
    assert_eq!(got, json!({ "total": 3, "unlocked": 1 }));
    let got = r.call("library.setAchievements", json!({ "games": [{ "key": "alpha", "achievements": [] }, { "key": "bravo", "achievements": achievements(2) }], "label": "From the tracker" }), 0).unwrap();
    assert_eq!(got, json!({ "games": [{ "key": "alpha", "total": 0, "unlocked": 0 }, { "key": "bravo", "total": 2, "unlocked": 1 }] }));
    let undo = r.broker.context("gate-demo").unwrap().undo.list();
    assert_eq!(
        undo.iter().map(|u| (u.label.as_str(), u.changes.len())).collect::<Vec<_>>(),
        [("Imported achievements", 1), ("From the tracker", 2)]
    );
}

#[test]
fn set_achievements_refuses_a_game_the_extension_may_not_see() {
    let r = importer();
    let e = r
        .call(
            "games.setAchievements",
            json!({ "games": [{ "key": "alpha", "achievements": [] }, { "key": "secret", "achievements": [] }] }),
            0,
        )
        .unwrap_err();
    assert_eq!(e, "no game secret in the library");
    assert!(r.host.imports.lock().is_empty(), "nothing of the call is written");
}

#[test]
fn set_achievements_writes_nothing_of_a_malformed_call() {
    let r = importer();
    let bad = json!({ "games": [{ "key": "alpha", "achievements": achievements(2) }, { "key": "bravo", "achievements": [{ "id": "x", "name": "X", "rarity": -1 }] }] });
    let e = r.call("games.setAchievements", bad, 0).unwrap_err();
    assert!(e.starts_with("game \"bravo\": achievement \"x\": rarity"), "{e}");
    assert!(r.host.imports.lock().is_empty());
}

#[test]
fn set_achievements_passes_on_the_refusal_of_a_game_another_extension_imported() {
    let r = importer();
    *r.host.import_refusal.lock() = Some("Alpha already has achievements imported by Other Importer".into());
    let e = r.call("games.setAchievements", json!({ "key": "alpha", "achievements": achievements(1) }), 0).unwrap_err();
    assert_eq!(e, "Alpha already has achievements imported by Other Importer");
    assert!(r.broker.context("gate-demo").unwrap().undo.list().is_empty(), "no undo entry for a refused call");
}

fn unlocker() -> Rig {
    let r = rig("[permissions.library]\nread = [\"games\"]\nwrite = [\"achievements\", \"unlocks\"]\n");
    r.host.games.lock().extend([
        GameRecord { key: "alpha".into(), ..Default::default() },
        GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
    ]);
    r
}

fn unlocks(n: usize) -> Value {
    json!({ "key": "alpha", "achievements": (0..n).map(|i| json!({ "id": format!("a{i}"), "unlocked": true })).collect::<Vec<_>>() })
}

#[test]
fn update_achievements_needs_the_unlocks_scope_not_only_the_import() {
    let r = importer();
    let e = r.call("games.updateAchievements", unlocks(1), 1).unwrap_err();
    assert_eq!(e, "library.write.unlocks permission is not granted");
    assert!(r.host.updates.lock().is_empty());
}

#[test]
fn update_achievements_needs_no_gesture_and_answers_what_was_unlocked_and_announced() {
    let r = unlocker();
    let call =
        json!({ "key": "alpha", "achievements": [{ "id": "a", "unlocked": true }, { "id": "b", "progress": { "current": 1, "max": 2 } }] });
    assert_eq!(r.call("games.updateAchievements", call, 0).unwrap(), json!({ "unlocked": 1, "announced": 1 }));
    assert_eq!(r.call("library.updateAchievements", unlocks(2), 0).unwrap(), json!({ "unlocked": 2, "announced": 2 }));
    assert_eq!(
        *r.host.updates.lock(),
        [("alpha".to_owned(), vec!["a".to_owned(), "b".to_owned()]), ("alpha".to_owned(), vec!["a0".to_owned(), "a1".to_owned()])]
    );
    assert!(r.broker.context("gate-demo").unwrap().undo.list().is_empty(), "no entry of the undo history");
}

#[test]
fn update_achievements_announces_at_most_10_unlocks_a_minute_and_records_the_others() {
    let r = unlocker();
    assert_eq!(r.call("games.updateAchievements", unlocks(7), 0).unwrap(), json!({ "unlocked": 7, "announced": 7 }));
    assert_eq!(r.call("games.updateAchievements", unlocks(7), 0).unwrap(), json!({ "unlocked": 7, "announced": 3 }));
    assert_eq!(r.call("games.updateAchievements", unlocks(1), 0).unwrap(), json!({ "unlocked": 1, "announced": 0 }));
    assert_eq!(r.host.updates.lock().len(), 3, "each call is still written");
}

#[test]
fn update_achievements_refuses_a_hidden_game_and_a_malformed_call_and_passes_on_the_host_s_refusal() {
    let r = unlocker();
    let e =
        r.call("games.updateAchievements", json!({ "key": "secret", "achievements": [{ "id": "a", "unlocked": true }] }), 0).unwrap_err();
    assert_eq!(e, "no game secret in the library");
    let e =
        r.call("games.updateAchievements", json!({ "key": "alpha", "achievements": [{ "id": "a", "unlocked": "yes" }] }), 0).unwrap_err();
    assert_eq!(e, "achievement \"a\": unlocked is true or false");
    assert!(r.host.updates.lock().is_empty(), "nothing of a refused call is written");
    *r.host.import_refusal.lock() = Some("achievement \"zz\" is not one this extension imported for \"Alpha\"".into());
    let e = r.call("games.updateAchievements", unlocks(1), 0).unwrap_err();
    assert!(e.contains("is not one this extension imported"), "{e}");
}

const HISTORIAN: &str = "[permissions.library]\nread = [\"games\"]\nwrite = [\"playtime\"]\n";

fn historian() -> Rig {
    let r = rig(HISTORIAN);
    r.host.games.lock().extend([
        GameRecord { key: "alpha".into(), ..Default::default() },
        GameRecord { key: "bravo".into(), ..Default::default() },
        GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
    ]);
    r
}

fn sessions(n: usize) -> Value {
    json!((0..n).map(|i| json!({ "startedAt": format!("2024-01-{:02}T20:00:00Z", i + 1), "durationSecs": 3600 })).collect::<Vec<_>>())
}

#[test]
fn the_playtime_write_scope_is_read_from_the_manifest() {
    let m = parse(&format!("{BASE}{HISTORIAN}")).unwrap();
    assert_eq!(m.permissions.library.write, [LibraryWriteScope::Playtime]);
    let item = permissions::summary(&m).into_iter().find(|i| i.key == "library.write.playtime").unwrap();
    assert_eq!((item.title.as_str(), item.level), ("Adds past play sessions and time played to games", RiskLevel::Medium));
}

#[test]
fn add_sessions_needs_the_playtime_write_scope() {
    let r = rig("[permissions.library]\nread = [\"games\", \"playtime\"]\nwrite = [\"status\"]\n");
    r.host.games.lock().push(GameRecord { key: "alpha".into(), ..Default::default() });
    let e = r.call("games.addSessions", json!({ "games": [{ "key": "alpha", "sessions": sessions(1) }] }), 1).unwrap_err();
    assert_eq!(e, "library.write.playtime permission is not granted");
    assert!(r.host.histories.lock().is_empty());
}

#[test]
fn add_sessions_needs_no_gesture_and_answers_each_game_with_one_undo_entry() {
    let r = historian();
    let got = r
        .call(
            "games.addSessions",
            json!({ "games": [{ "key": "alpha", "sessions": sessions(3) }, { "key": "bravo", "playtimeMins": 7260 }], "label": "From my old library" }),
            0,
        )
        .unwrap();
    assert_eq!(
        got,
        json!({ "games": [{ "key": "alpha", "added": 3, "skipped": 0, "playtimeMins": 0 }, { "key": "bravo", "added": 0, "skipped": 0, "playtimeMins": 7260 }] })
    );
    r.call("library.addSessions", json!({ "games": [{ "key": "alpha", "lastPlayed": "2024-06-01T21:00:00Z" }] }), 0).unwrap();
    let undo = r.broker.context("gate-demo").unwrap().undo.list();
    assert_eq!(
        undo.iter().map(|u| (u.label.as_str(), u.changes.len())).collect::<Vec<_>>(),
        [("From my old library", 2), ("Imported play history", 1)]
    );
}

#[test]
fn add_sessions_refuses_a_game_the_extension_may_not_see() {
    let r = historian();
    let e = r
        .call("games.addSessions", json!({ "games": [{ "key": "alpha", "playtimeMins": 5 }, { "key": "secret", "playtimeMins": 5 }] }), 0)
        .unwrap_err();
    assert_eq!(e, "no game secret in the library");
    assert!(r.host.histories.lock().is_empty(), "nothing of the call is written");
}

#[test]
fn add_sessions_writes_nothing_of_a_malformed_call() {
    let r = historian();
    let bad = json!({ "games": [{ "key": "alpha", "sessions": sessions(2) }, { "key": "bravo", "sessions": [{ "startedAt": "2024-01-01T00:00:00Z", "durationSecs": 0 }] }] });
    let e = r.call("games.addSessions", bad, 0).unwrap_err();
    assert!(e.starts_with("game \"bravo\": session 1: durationSecs"), "{e}");
    assert!(r.host.histories.lock().is_empty());
    assert!(r.broker.context("gate-demo").unwrap().undo.list().is_empty());
}

const OLD_LIBRARY: &str = r#"
[permissions.library]
read = ["games"]
write = ["art"]

[permissions.files]
pick = [{ id = "work", kind = "folder", access = "read", purpose = "Test" }, { id = "one", kind = "file", access = "read", purpose = "Test" }]
"#;

/// An extension with `write = ["art"]`, the games `alpha`, `bravo` and the
/// hidden `secret`, and a granted folder with `covers/a.png` (a real
/// picture) and `notes.txt`: its handle.
fn art_rig() -> (Rig, String) {
    let r = rig(OLD_LIBRARY);
    r.host.games.lock().extend([
        GameRecord { key: "alpha".into(), ..Default::default() },
        GameRecord { key: "bravo".into(), ..Default::default() },
        GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
    ]);
    let folder = r.dir.path().join("old");
    std::fs::create_dir_all(folder.join("covers")).unwrap();
    std::fs::write(folder.join("covers/a.png"), crate::art_import::tests::png(6, 9)).unwrap();
    std::fs::write(folder.join("notes.txt"), "not a picture").unwrap();
    *r.host.pick_answer.lock() = Some(folder);
    r.with_gesture(1);
    let handle = r.call("files.pick", json!({ "pickId": "work" }), 1).unwrap()["handle"].as_str().unwrap().to_owned();
    (r, handle)
}

#[test]
fn read_bytes_answers_a_piece_of_a_granted_file_in_base64() {
    let (r, handle) = art_rig();
    let png = crate::art_import::tests::png(6, 9);
    let got = r.call("files.readBytes", json!({ "handle": handle, "rel": "covers/a.png", "length": 16 }), 0).unwrap();
    assert_eq!(
        got,
        json!({ "bytes": BASE64.encode(&png[..16]), "encoding": "base64", "size": png.len(), "offset": 0, "length": 16, "eof": false })
    );
    let rest = r.call("fs.readBytes", json!({ "handle": handle, "rel": "covers/a.png", "offset": 16 }), 0).unwrap();
    assert_eq!(
        (rest["length"].as_u64(), rest["eof"].as_bool()),
        (Some(png.len() as u64 - 16), Some(true)),
        "the default is the rest, up to 2 MiB"
    );
    assert_eq!(BASE64.decode(rest["bytes"].as_str().unwrap()).unwrap(), &png[16..]);
}

#[test]
fn read_bytes_needs_a_handle_and_keeps_to_its_folder() {
    let (r, handle) = art_rig();
    let e = r.call("files.readBytes", json!({ "handle": "hnope", "rel": "covers/a.png" }), 0).unwrap_err();
    assert_eq!(e, "permission: unknown or revoked file handle \"hnope\"");
    let e = r.call("files.readBytes", json!({ "handle": handle, "rel": "../data/grants.json" }), 0).unwrap_err();
    assert_eq!(e, "permission: parent traversal ('..') is not allowed");
    assert!(r.call("files.readBytes", json!({ "rel": "covers/a.png" }), 0).is_err());
}

#[test]
fn read_bytes_gives_at_most_2_mib_a_call() {
    let (r, handle) = art_rig();
    let e = r.call("files.readBytes", json!({ "handle": handle, "rel": "notes.txt", "length": 2 * 1024 * 1024 + 1 }), 0).unwrap_err();
    assert_eq!(e, "length is a number of bytes from 1 to 2097152 (2 MiB)");
    assert!(r.call("files.readBytes", json!({ "handle": handle, "rel": "notes.txt", "length": -1 }), 0).is_err());
    let e = r.call("files.readBytes", json!({ "handle": handle, "rel": "notes.txt", "offset": 100 }), 0).unwrap_err();
    assert_eq!(e, "offset 100 is past the end of the file (13 bytes)");
}

#[test]
fn the_art_write_scope_is_read_from_the_manifest_and_says_what_it_does() {
    let m = parse(&format!("{BASE}{OLD_LIBRARY}")).unwrap();
    assert_eq!(m.permissions.library.write, [LibraryWriteScope::Art]);
    let item = permissions::summary(&m).into_iter().find(|i| i.key == "library.write.art").unwrap();
    assert_eq!((item.title.as_str(), item.level), ("Gives games covers, backgrounds and logos", RiskLevel::Medium));
    let metadata = parse(&format!("{BASE}[permissions.library]\nwrite = [\"metadata\"]\n")).unwrap();
    let item = permissions::summary(&metadata).into_iter().find(|i| i.key == "library.write.metadata").unwrap();
    assert!(!item.title.contains("pictures"), "details do not change pictures: {}", item.title);
}

#[test]
fn set_art_needs_the_art_write_scope() {
    let r = rig("[permissions.library]\nread = [\"games\", \"art\"]\nwrite = [\"metadata\"]\n");
    r.host.games.lock().push(GameRecord { key: "alpha".into(), ..Default::default() });
    let e = r.call("games.setArt", json!({ "games": [{ "key": "alpha", "cover": null }] }), 1).unwrap_err();
    assert_eq!(e, "library.write.art permission is not granted");
    assert!(r.host.art.lock().is_empty());
}

#[test]
fn set_art_needs_no_gesture_and_answers_each_game_with_one_undo_entry() {
    let (r, handle) = art_rig();
    let got = r
        .call(
            "games.setArt",
            json!({
                "games": [
                    { "key": "alpha", "cover": { "handle": handle, "rel": "covers/a.png" }, "hero": { "handle": handle, "rel": "notes.txt" }, "logo": { "handle": handle, "rel": "logos/a.png" } },
                    { "key": "bravo", "cover": null },
                ],
                "label": "From my old library",
            }),
            0,
        )
        .unwrap();
    assert_eq!(
        got,
        json!({ "games": [
            { "key": "alpha", "set": ["cover"], "removed": [], "skipped": [
                { "kind": "hero", "why": "notes.txt is not a PNG, JPEG, WebP, GIF or JPEG XL picture" },
                { "kind": "logo", "why": "there is no file logos/a.png" },
            ] },
            { "key": "bravo", "set": [], "removed": ["cover"], "skipped": [] },
        ] })
    );
    r.call("library.setArt", json!({ "games": [{ "key": "alpha", "logo": null }] }), 0).unwrap();
    let undo = r.broker.context("gate-demo").unwrap().undo.list();
    assert_eq!(
        undo.iter().map(|u| (u.label.as_str(), u.changes.len())).collect::<Vec<_>>(),
        [("From my old library", 4), ("Imported pictures", 1)]
    );
}

#[test]
fn set_art_refuses_a_game_the_extension_may_not_see() {
    let (r, handle) = art_rig();
    let e = r
        .call("games.setArt", json!({ "games": [{ "key": "alpha", "cover": { "handle": handle, "rel": "covers/a.png" } }, { "key": "secret", "cover": null }] }), 0)
        .unwrap_err();
    assert_eq!(e, "no game secret in the library");
    assert!(r.host.art.lock().is_empty(), "nothing of the call is written");
}

#[test]
fn set_art_refuses_a_handle_the_extension_does_not_hold() {
    let (r, handle) = art_rig();
    let e = r
        .call("games.setArt", json!({ "games": [{ "key": "alpha", "cover": { "handle": handle, "rel": "covers/a.png" } }, { "key": "bravo", "hero": { "handle": "hnope", "rel": "a.png" } }] }), 0)
        .unwrap_err();
    assert_eq!(e, "game \"bravo\": hero: permission: unknown or revoked file handle \"hnope\"");
    assert!(r.host.art.lock().is_empty(), "nothing of the call is written");
}

#[test]
fn set_art_refuses_a_rel_outside_the_folder() {
    let (r, handle) = art_rig();
    let e =
        r.call("games.setArt", json!({ "games": [{ "key": "alpha", "cover": { "handle": handle, "rel": "../a.png" } }] }), 0).unwrap_err();
    assert_eq!(e, "game \"alpha\": cover: permission: parent traversal ('..') is not allowed");
    assert!(r.host.art.lock().is_empty());
}

#[test]
fn set_art_refuses_an_unknown_kind() {
    let (r, handle) = art_rig();
    let e = r
        .call("games.setArt", json!({ "games": [{ "key": "alpha", "banner": { "handle": handle, "rel": "covers/a.png" } }] }), 0)
        .unwrap_err();
    assert!(e.starts_with("game \"alpha\": \"banner\" is not a kind of picture"), "{e}");
    assert!(r.host.art.lock().is_empty());
}

#[cfg(unix)]
#[test]
fn set_art_leaves_out_a_link_without_following_it() {
    let (r, handle) = art_rig();
    let outside = r.dir.path().join("outside.png");
    std::fs::write(&outside, crate::art_import::tests::png(2, 2)).unwrap();
    std::os::unix::fs::symlink(&outside, r.dir.path().join("old/covers/link.png")).unwrap();
    let got = r
        .call("games.setArt", json!({ "games": [{ "key": "alpha", "cover": { "handle": handle, "rel": "covers/link.png" } }] }), 0)
        .unwrap();
    assert_eq!(got["games"][0]["skipped"][0]["why"], "covers/link.png is a symbolic link, which Heronite does not follow");
}

const PUBLISHES: &str = r#"
[[data]]
key = "tier"
scope = "game"
type = "string"

[[data]]
key = "rank"
scope = "game"
type = "string"
sync = true

[[data]]
key = "ready"
scope = "global"
type = "bool"
sync = true
"#;

#[test]
fn set_many_publishes_a_batch_and_keeps_its_synced_values_once() {
    let r = rig(PUBLISHES);
    let synced_file = r.dir.path().join("data").join(crate::synced::SYNCED_FILE);
    let out = r
        .call(
            "data.setMany",
            json!({
                "global": { "ready": true },
                "games": { "g1": { "tier": "gold", "rank": "S" }, "g2": { "rank": "A" } },
                "lists": { "plan": ["g2", "g1"] },
            }),
            1,
        )
        .unwrap();
    assert_eq!(out["changed"], json!(5));
    let snap = r.broker.data_store.snapshot();
    assert_eq!(out["epoch"], json!(snap.epoch));
    assert_eq!(snap.get_game("g1", "gate-demo", "tier"), Some(&json!("gold")));
    assert_eq!(snap.get_list("gate-demo", "plan"), Some(&["g2".to_owned(), "g1".to_owned()][..]));
    let kept = crate::synced::SyncedStore::open(&r.dir.path().join("data")).snapshot();
    assert_eq!(kept.global["ready"], json!(true));
    assert_eq!(kept.games["g2"]["rank"], json!("A"));
    assert!(!kept.games["g1"].contains_key("tier"), "a key without sync is not kept");

    // The same batch again changes nothing and writes no file.
    std::fs::remove_file(&synced_file).unwrap();
    let again = r.call("data.setMany", json!({ "global": { "ready": true }, "games": { "g2": { "rank": "A" } } }), 1).unwrap();
    assert_eq!(again, json!({ "epoch": snap.epoch, "changed": 0 }));
    assert!(!synced_file.exists(), "nothing changed: no save");

    // `replace` clears the synced key of the games not named, on disk too.
    let out = r.call("data.setMany", json!({ "games": { "g1": { "rank": "S" } }, "replace": ["rank"] }), 1).unwrap();
    assert_eq!(out["changed"], json!(1));
    assert!(r.broker.data_store.snapshot().get_game("g2", "gate-demo", "rank").is_none());
    let kept = crate::synced::SyncedStore::open(&r.dir.path().join("data")).snapshot();
    assert_eq!(kept.games["g1"]["rank"], json!("S"));
    assert!(!kept.games.contains_key("g2"));
}

#[test]
fn set_many_refuses_a_bad_batch_whole() {
    let r = rig(PUBLISHES);
    let before = r.broker.data_store.snapshot();
    for args in [
        json!({ "games": { "g1": { "tier": "gold" }, "g2": { "tier": 3 } } }),
        json!({ "games": { "g1": { "tier": "gold" } }, "replace": ["ready"] }),
        json!({ "games": { "g1": "gold" } }),
        json!({ "global": { "ready": true }, "lists": { "plan": [1] } }),
        json!({ "replace": "rank" }),
    ] {
        assert!(r.call("data.setMany", args.clone(), 1).is_err(), "{args}");
    }
    let err = r.call("data.setMany", json!({ "games": { "g1": { "tier": "gold" }, "g2": { "tier": 3 } } }), 1).unwrap_err();
    assert!(err.contains("games[\"g2\"].tier"), "{err}");
    assert!(Arc::ptr_eq(&before, &r.broker.data_store.snapshot()));
    assert!(!r.dir.path().join("data").join(crate::synced::SYNCED_FILE).exists());
}

const PROVIDER: &str = r#"
api = 1
id = "hltb-provider"
name = "HLTB"
version = "1.0.0"
author = "Tests"
main = "main.js"

[[data]]
key = "ready"
scope = "global"
type = "bool"
expose = true

[[data]]
key = "main_h"
scope = "game"
type = "number"
expose = true

[[data]]
key = "private"
scope = "global"
type = "string"

[[contributes.commands]]
id = "refresh"
label = "Refresh"
expose = true

[[contributes.commands]]
id = "own"
label = "Own"
"#;

/// Runs the other extension's command as the supervisor would, and notes
/// what it was given.
#[derive(Default)]
struct Runner {
    broker: Mutex<Option<Arc<RuntimeBroker>>>,
    stopped: Mutex<Vec<String>>,
    /// The extension, the payload, and whether the request had a gesture.
    ran: Mutex<Vec<(String, Value, bool)>>,
    answer: Mutex<Value>,
    fail: AtomicBool,
    /// What the command's own `ext.run` was answered.
    nested: Mutex<Option<Result<Value, String>>>,
}

impl ExtRunner for Runner {
    fn run_command(&self, ext_id: &str, payload: Value, invocation: u64) -> Result<Value, ExtError> {
        let broker = self.broker.lock().clone().unwrap();
        let gesture = broker.gestures.current_for(ext_id, invocation).is_some();
        self.ran.lock().push((ext_id.to_owned(), payload, gesture));
        // The command tries to run one of another extension in turn.
        let nested = broker.handle_call_in(ext_id, "ext.run", json!({ "extension": "gate-demo", "command": "x" }), invocation);
        *self.nested.lock() = Some(nested);
        if self.fail.load(Ordering::SeqCst) {
            return Err(ExtError::Runtime("it did not finish within 30 s".into()));
        }
        Ok(self.answer.lock().clone())
    }
    fn is_stopped(&self, ext_id: &str) -> bool {
        self.stopped.lock().iter().any(|id| id == ext_id)
    }
}

/// `gate-demo` with `extra`, beside `hltb-provider`, and the runner of `ext.run`.
fn with_provider(extra: &str) -> (Rig, Arc<Runner>) {
    let r = rig(extra);
    let provider = parse(&format!("{PROVIDER}\n[permissions.extensions]\nrun = [\"gate-demo\"]\n")).unwrap();
    r.broker.register_extension_in(provider, r.dir.path().join("provider"), &r.dir.path().join("undo"), None).unwrap();
    let runner = Arc::new(Runner::default());
    *runner.broker.lock() = Some(r.broker.clone());
    let as_runner: Arc<dyn ExtRunner> = runner.clone();
    r.broker.set_runner(Arc::downgrade(&as_runner));
    (r, runner)
}

const USES: &str = "[permissions.extensions]\nread = [\"hltb-provider\", \"absent\"]\nrun = [\"hltb-provider\", \"absent\"]\n";

fn publish(r: &Rig, op: &str, args: Value) {
    r.broker.handle_call_in("hltb-provider", op, args, 1).unwrap();
}

#[test]
fn data_read_reads_what_another_extension_exposes() {
    let (r, _) = with_provider(USES);
    let read = |args: Value| r.call("data.read", args, 1);
    assert_eq!(read(json!({ "extension": "hltb-provider", "key": "ready" })).unwrap(), Value::Null, "nothing published yet");
    publish(&r, "data.set", json!({ "key": "ready", "value": true }));
    publish(&r, "data.setMany", json!({ "games": { "g1": { "main_h": 12 }, "g2": { "main_h": 30.5 } } }));
    assert_eq!(read(json!({ "extension": "hltb-provider", "key": "ready" })).unwrap(), json!(true));
    assert_eq!(read(json!({ "extension": "hltb-provider", "key": "main_h", "gameKey": "g1" })).unwrap(), json!(12));
    assert_eq!(read(json!({ "extension": "hltb-provider", "key": "main_h", "gameKey": "g9" })).unwrap(), Value::Null);
    let many = read(json!({ "extension": "hltb-provider", "key": "main_h", "gameKeys": ["g1", "g2", "g9"] })).unwrap();
    assert_eq!(many, json!({ "g1": 12, "g2": 30.5 }), "a game without a value is left out");

    // The wrong scope says which scope the key has.
    let e = read(json!({ "extension": "hltb-provider", "key": "ready", "gameKey": "g1" })).unwrap_err();
    assert!(e.contains("\"ready\" of \"hltb-provider\" is a global key"), "{e}");
    let e = read(json!({ "extension": "hltb-provider", "key": "main_h" })).unwrap_err();
    assert!(e.contains("\"main_h\" of \"hltb-provider\" is a game key"), "{e}");
    let e = read(json!({ "extension": "hltb-provider", "key": "main_h", "gameKey": "g1", "gameKeys": ["g2"] })).unwrap_err();
    assert!(e.contains("not both"), "{e}");
    let too_many: Vec<String> = (0..501).map(|i| format!("g{i}")).collect();
    assert!(read(json!({ "extension": "hltb-provider", "key": "main_h", "gameKeys": too_many })).unwrap_err().contains("more than 500"));

    // Only what it marks `expose = true`, and only from the extensions named.
    for key in ["private", "nothing"] {
        let e = read(json!({ "extension": "hltb-provider", "key": key })).unwrap_err();
        assert_eq!(e, format!("\"hltb-provider\" does not expose \"{key}\" to other extensions"));
    }
    let e = r.broker.handle_call_in("hltb-provider", "data.read", json!({ "extension": "gate-demo", "key": "x" }), 1).unwrap_err();
    assert_eq!(e, "\"gate-demo\" is not in [permissions.extensions] read");
}

#[test]
fn data_read_of_an_extension_that_is_not_there_is_empty() {
    let (r, runner) = with_provider(USES);
    publish(&r, "data.set", json!({ "key": "ready", "value": true }));
    publish(&r, "data.setGame", json!({ "gameKey": "g1", "key": "main_h", "value": 2 }));
    let read = |key: &str, games: Option<Value>| {
        let mut args = json!({ "extension": "hltb-provider", "key": key });
        if let Some(g) = games {
            args["gameKeys"] = g;
        }
        r.call("data.read", args, 1).unwrap()
    };
    runner.stopped.lock().push("hltb-provider".into());
    assert_eq!(read("ready", None), Value::Null, "stopped after its failures");
    assert_eq!(read("main_h", Some(json!(["g1"]))), json!({}));
    runner.stopped.lock().clear();
    assert_eq!(read("ready", None), json!(true));
    // Turned off or removed: neither its values nor an error.
    r.broker.unregister_extension("hltb-provider");
    assert_eq!(read("ready", None), Value::Null);
    assert_eq!(read("private", Some(json!(["g1"]))), json!({}), "what it declares is not known either");
    assert_eq!(r.call("data.read", json!({ "extension": "absent", "key": "ready" }), 1).unwrap(), Value::Null);
}

#[test]
fn data_read_withholds_the_values_of_games_hidden_to_the_reader() {
    let games = |r: &Rig| {
        r.host.games.lock().extend([
            GameRecord { key: "shown".into(), ..Default::default() },
            GameRecord { key: "secret".into(), hidden: true, ..Default::default() },
        ]);
        publish(r, "data.setMany", json!({ "games": { "shown": { "main_h": 1 }, "secret": { "main_h": 2 } } }));
    };
    let one =
        |r: &Rig, game: &str| r.call("data.read", json!({ "extension": "hltb-provider", "key": "main_h", "gameKey": game }), 1).unwrap();
    let all = |r: &Rig| {
        r.call("data.read", json!({ "extension": "hltb-provider", "key": "main_h", "gameKeys": ["shown", "secret"] }), 1).unwrap()
    };
    let (r, _) = with_provider(USES);
    games(&r);
    assert_eq!((one(&r, "shown"), one(&r, "secret")), (json!(1), Value::Null), "no library permission needed for a game it sees");
    assert_eq!(all(&r), json!({ "shown": 1 }));

    let (r, _) = with_provider(&format!("{USES}[permissions.library]\nread = [\"games\", \"hidden\"]\n"));
    games(&r);
    assert_eq!(one(&r, "secret"), json!(2));
    assert_eq!(all(&r), json!({ "shown": 1, "secret": 2 }));
    r.host.locked.store(true, Ordering::SeqCst);
    assert_eq!((one(&r, "secret"), all(&r)), (Value::Null, json!({ "shown": 1 })), "locked behind the PIN");
}

#[test]
fn ext_run_runs_an_exposed_command_of_another_extension() {
    let (r, runner) = with_provider(USES);
    *runner.answer.lock() = json!({ "refreshed": 3 });
    let run = |command: &str, invocation: u64| {
        r.call("ext.run", json!({ "extension": "hltb-provider", "command": command, "args": { "gameKey": "g1" } }), invocation)
    };
    assert_eq!(run("refresh", 1).unwrap(), json!({ "refreshed": 3 }));
    let (ext, payload, gesture) = runner.ran.lock()[0].clone();
    assert_eq!(ext, "hltb-provider");
    assert_eq!(payload, json!({ "command": "refresh", "args": { "gameKey": "g1" }, "from": "gate-demo" }));
    assert!(!gesture, "the caller answered no user action: neither does the command");
    let nested = runner.nested.lock().clone().unwrap();
    assert_eq!(nested.unwrap_err(), "ext.run cannot be called from a command another extension ran");

    r.with_gesture(2);
    run("refresh", 2).unwrap();
    assert!(runner.ran.lock()[1].2, "a click on the caller is a click on the command");
    assert_eq!(runner.nested.lock().clone().unwrap().unwrap_err(), "ext.run cannot be called from a command another extension ran");
    assert!(r.broker.gestures.current_for("hltb-provider", 2).is_none() && r.broker.run_by_other.lock().is_empty(), "nothing is left");

    let e = run("own", 1).unwrap_err();
    assert_eq!(e, "\"hltb-provider\" does not expose the command \"own\" to other extensions");
    assert!(run("nothing", 1).unwrap_err().contains("does not expose the command \"nothing\""));
    let e = r.call("ext.run", json!({ "extension": "absent", "command": "refresh" }), 1).unwrap_err();
    assert!(e.contains("\"absent\" is not installed"), "{e}");
    runner.stopped.lock().push("hltb-provider".into());
    assert!(run("refresh", 1).unwrap_err().contains("was stopped after its failures"));
    runner.stopped.lock().clear();
    assert_eq!(runner.ran.lock().len(), 2, "none of those ran");

    // Its answer comes back as JSON, its failure as an error of the call.
    *runner.answer.lock() = Value::Null;
    assert_eq!(run("refresh", 1).unwrap(), Value::Null);
    *runner.answer.lock() = json!("x".repeat(70_000));
    assert!(run("refresh", 1).unwrap_err().contains("more than 64 KiB"));
    runner.fail.store(true, Ordering::SeqCst);
    let e = run("refresh", 1).unwrap_err();
    assert_eq!(e, "\"hltb-provider\" did not run \"refresh\": extension process: it did not finish within 30 s");
    let big = json!({ "extension": "hltb-provider", "command": "refresh", "args": { "text": "x".repeat(3000) } });
    assert!(r.call("ext.run", big, 1).unwrap_err().contains("more than 2048 bytes"));
}

#[test]
fn ext_run_needs_its_permission_a_running_request_and_a_budget() {
    let (r, runner) = with_provider("[permissions.extensions]\nread = [\"hltb-provider\"]\n");
    let args = json!({ "extension": "hltb-provider", "command": "refresh" });
    assert_eq!(r.call("ext.run", args.clone(), 1).unwrap_err(), "\"hltb-provider\" is not in [permissions.extensions] run");
    assert_eq!(
        r.call("ext.run", json!({ "extension": "gate-demo", "command": "x" }), 1).unwrap_err(),
        "ext.run runs another extension's command: call your own code directly"
    );

    let (r, runner2) = with_provider(USES);
    drop(runner);
    assert!(r.call("ext.run", args.clone(), 0).unwrap_err().contains("not from work left running"));
    for _ in 0..EXT_RUN_MAX {
        r.call("ext.run", args.clone(), 1).unwrap();
    }
    let e = r.call("ext.run", args.clone(), 1).unwrap_err();
    assert_eq!(e, "ext.run is limited to 30 calls a minute: try again later");
    assert_eq!(runner2.ran.lock().len(), EXT_RUN_MAX);
    // One at a time: a second while the first waits is refused.
    r.broker.ext_running.lock().insert("gate-demo".into());
    assert!(r.call("ext.run", args, 1).unwrap_err().contains("still running"));
}
