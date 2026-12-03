//! End-to-end integration tests running [`ExtManager`] + [`RuntimeBroker`]
//! against the real `heronite-ext-host` binary with a mock [`LibraryHost`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use heronite_ext::events::{EventCause, ExtEvent};
use heronite_ext::hui::Tone;
use heronite_ext::library_host::{
    AchievementRecord, GameQuery, GameRecord, GridPolicyPatch, LibraryChange, LibraryHost, NamedItem, NotificationRequest, PeriodStats,
    SessionRecord, SideloadSpec, WebLoginRequest,
};
use heronite_ext::manifest::Tone as BadgeTone;
use heronite_ext::net_broker::{CallBudget, MemorySecretBackend, SecretBackend, UreqListFetcher};
use heronite_ext::package;
use heronite_ext::storage::{FieldDelta, UndoEntry};
use heronite_ext::store::InstallOrigin;
use heronite_ext::store_sync::{StoreGameEntry, StoreSyncReport};
use heronite_ext::supervisor::{InvokeOptions, SupervisorConfig};
use heronite_ext::ExtManager;
use parking_lot::Mutex;
use serde_json::{json, Value};

fn host_binary() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let name = format!("heronite-ext-host{}", std::env::consts::EXE_SUFFIX);
        // When running `cargo test -p heronite-ext -p heronite-ext-host`, the binary is in target/<profile>/.
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent().and_then(|p| p.parent()) {
                let candidate = dir.join(&name);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        // Fallback: build `heronite-ext-host` via cargo if `cargo test -p heronite-ext` was invoked alone.
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let workspace_root = manifest_dir.parent().and_then(|p| p.parent()).unwrap_or(&manifest_dir);
        let status = std::process::Command::new(cargo)
            .args(["build", "--bin", "heronite-ext-host"])
            .current_dir(workspace_root)
            .status()
            .expect("failed to invoke cargo build --bin heronite-ext-host");
        assert!(status.success(), "cargo build --bin heronite-ext-host failed");
        workspace_root.join("target/debug").join(&name)
    })
    .clone()
}

struct MockLibraryHost {
    games: Mutex<BTreeMap<String, GameRecord>>,
    notifications: Mutex<Vec<(String, NotificationRequest)>>,
    undo_calls: Mutex<Vec<String>>,
}

impl MockLibraryHost {
    fn new() -> Self {
        let mut games = BTreeMap::new();
        games.insert(
            "steam:1145360".into(),
            GameRecord {
                key: "steam:1145360".into(),
                app_name: "1145360".into(),
                store: "steam".into(),
                title: "Hades".into(),
                steam_app_id: Some("1145360".into()),
                status: Some("backlog".into()),
                categories: vec!["Roguelike".into()],
                platforms: vec!["Linux".into()],
                favourite: false,
                rating: Some(9.5),
                hidden: false,
                installed: true,
                playtime_mins: Some(420),
                last_played: Some("2026-10-01T12:00:00Z".into()),
                notes: Some("Private personal note".into()),
                install_path: Some("/secret/path/Hades".into()),
                cover_path: None,
                metadata: BTreeMap::new(),
            },
        );
        games.insert(
            "steam:hidden".into(),
            GameRecord {
                key: "steam:hidden".into(),
                app_name: "hidden".into(),
                store: "steam".into(),
                title: "Hidden Game".into(),
                hidden: true,
                ..Default::default()
            },
        );
        Self { games: Mutex::new(games), notifications: Mutex::new(Vec::new()), undo_calls: Mutex::new(Vec::new()) }
    }
}

/// Where the mock's `save_as` "saves" (the user's choice in the dialog).
static SAVE_TO: Mutex<Option<PathBuf>> = parking_lot::const_mutex(None);

impl LibraryHost for MockLibraryHost {
    fn save_as(&self, _: &str, _: heronite_ext::SaveAsRequest) -> Result<Option<PathBuf>, String> {
        Ok(SAVE_TO.lock().clone())
    }

    fn get_game(&self, key: &str) -> Result<Option<GameRecord>, String> {
        Ok(self.games.lock().get(key).cloned())
    }

    fn query_games(&self, query: &GameQuery) -> Result<Vec<GameRecord>, String> {
        Ok(self.games.lock().values().skip(query.offset).take(query.limit).cloned().collect())
    }

    fn list_statuses(&self) -> Result<Vec<NamedItem>, String> {
        Ok(vec![NamedItem { id: "backlog".into(), name: "Backlog".into() }, NamedItem { id: "playing".into(), name: "Playing".into() }])
    }

    fn list_categories(&self) -> Result<Vec<NamedItem>, String> {
        Ok(vec![NamedItem { id: "roguelike".into(), name: "Roguelike".into() }])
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
        Ok(PeriodStats { days, total_minutes: 420, sessions: 5, games_played: 1, top_games: vec![("steam:1145360".into(), 420)] })
    }

    fn cover_path(&self, _: &str) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }

    fn launch_command(&self, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn stop_command(&self, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn apply_batch(&self, ext_id: &str, label: &str, changes: Vec<LibraryChange>) -> Result<UndoEntry, String> {
        let mut games = self.games.lock();
        let mut deltas = Vec::new();
        for ch in changes {
            let game = games.get_mut(&ch.game_key).ok_or_else(|| format!("unknown game {}", ch.game_key))?;
            if let Some(next_status) = ch.status {
                let before = game.status.clone().map(Value::String).unwrap_or(Value::Null);
                let after = next_status.clone().map(Value::String).unwrap_or(Value::Null);
                game.status = next_status;
                deltas.push(FieldDelta { game_key: ch.game_key.clone(), field: "status".into(), before, after });
            }
        }
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Ok(UndoEntry { id: format!("undo-{ts}"), ext_id: ext_id.to_owned(), label: label.to_owned(), created_at: ts, changes: deltas })
    }

    fn undo_batch(&self, _ext_id: &str, entry: &UndoEntry) -> Result<(), String> {
        let mut games = self.games.lock();
        for d in &entry.changes {
            if d.field == "status" {
                if let Some(game) = games.get_mut(&d.game_key) {
                    game.status = d.before.as_str().map(str::to_owned);
                }
            }
        }
        self.undo_calls.lock().push(entry.id.clone());
        Ok(())
    }

    fn add_local_game(&self, _ext_id: &str, spec: SideloadSpec) -> Result<String, String> {
        Ok(format!("sideload:{}", spec.title))
    }

    fn sync_store_games(&self, _: &str, _: &str, games: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
        Ok(StoreSyncReport { added: games.len(), ..Default::default() })
    }

    fn remove_owned_games(&self, _: &str, keys: Vec<String>) -> Result<usize, String> {
        Ok(keys.len())
    }

    fn open_metadata_editor(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn open_covers(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn open_game_settings(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn fetch_metadata(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn notify(&self, ext_id: &str, req: NotificationRequest) -> Result<(), String> {
        self.notifications.lock().push((ext_id.to_owned(), req));
        Ok(())
    }
    fn navigate(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_grid_policy(&self, _: &str, _: GridPolicyPatch) -> Result<(), String> {
        Ok(())
    }
    fn start_web_login(&self, _: &str, _: WebLoginRequest) -> Result<(), String> {
        Ok(())
    }
}

const E2E_MANIFEST: &str = r#"
api = 1
id = "e2e-demo"
name = "E2E Demo"
version = "1.0.0"
author = "Tests"
main = "main.js"

[activation]
on = ["startup", "event:game.status_changed"]

[permissions.library]
read = ["games", "playtime"]
write = ["status"]

[permissions.files]
pick = [{ id = "work", kind = "folder", access = "read-write", purpose = "Test workspace" }]

[[data]]
key = "count"
scope = "global"
type = "number"

[[data]]
key = "featured"
scope = "game"
type = "bool"
expose = true

[contributes]
card_badges = [{ from = "featured", when = "true", icon = "star", tone = "accent", text = "Featured" }]
"#;

const E2E_SCRIPT: &str = r#"
export async function runFlow(args, ctx) {
  // 1. storage.set / storage.get + per-game KV + external IDs
  await ctx.call('storage.set', { key: 'cursor', value: { page: 3 } });
  const cursor = await ctx.call('storage.get', { key: 'cursor' });
  await ctx.call('store.game.set', { gameKey: 'steam:1145360', key: 'rank', value: 1 });
  const rank = await ctx.call('store.game.get', { gameKey: 'steam:1145360', key: 'rank' });
  await ctx.call('ids.set', { gameKey: 'steam:1145360', provider: 'demo', id: 'hades-1' });
  const foundKey = await ctx.call('ids.find', { provider: 'demo', id: 'hades-1' });

  // 2. games.query through RuntimeBroker with scope redaction
  const games = await ctx.call('games.query', { limit: 10 });
  const stats = await ctx.call('stats.period', { days: 30 });

  // 3. Publish data & list into ExtDataStore
  await ctx.call('data.set', { key: 'count', value: games.length });
  await ctx.call('data.setGame', { gameKey: games[0].key, key: 'featured', value: true });
  await ctx.call('data.publishList', { list: 'picks', gameKeys: [games[0].key] });

  // 4. Staged batch update (persists undo entry) + cleanTitle + notify
  await ctx.call('games.applyBatch', {
    label: 'Mark Playing',
    changes: [{ gameKey: games[0].key, status: 'playing' }],
  });
  const cleaned = await ctx.call('text.cleanTitle', { title: 'Pokémon: Hades™' });
  await ctx.call('notify', { title: 'Done', message: 'Synced ' + games[0].title, tone: 'success' });

  return {
    cursor,
    rank,
    foundKey,
    gamesCount: games.length,
    firstGame: games[0],
    totalMinutes: stats.totalMinutes,
    cleaned,
  };
}

export async function tryOverwrite(args, ctx) {
  await ctx.call('fs.writeText', {
    handle: args.handle,
    rel: 'note.txt',
    content: args.content,
    overwrite: true,
  });
  return await ctx.call('fs.readText', { handle: args.handle, rel: 'note.txt' });
}

export function initListener(_, ctx) {
  ctx.on('game.status_changed', async (payload, c) => {
    await c.call('storage.set', { key: 'lastEvent', value: payload });
  });
  return true;
}
"#;

#[test]
fn end_to_end_ext_manager_with_real_host_process() {
    let dir = tempfile::tempdir().unwrap();
    let pkg_dir = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(pkg_dir.join("extension.toml"), E2E_MANIFEST).unwrap();
    std::fs::write(pkg_dir.join("main.js"), E2E_SCRIPT).unwrap();

    let mut cfg = SupervisorConfig::new(host_binary());
    cfg.sandboxed = false;
    cfg.tick = Duration::from_millis(20);

    let library = Arc::new(MockLibraryHost::new());
    let secrets = Arc::new(MemorySecretBackend::new());
    let manager = ExtManager::with_secrets(dir.path().join("root"), cfg, library.clone(), secrets);

    let pkg = package::read(&pkg_dir).unwrap();
    let installed = manager.store().install(&pkg, "test", InstallOrigin::File, &[]).unwrap().installed;
    manager.register_installed(&installed).unwrap();

    // Run full flow across real heronite-ext-host <-> RuntimeBroker <-> MockLibraryHost.
    let res = manager.invoke("e2e-demo", "runFlow", json!({}), InvokeOptions::command()).unwrap();
    assert_eq!(res["cursor"], json!({ "page": 3 }));
    assert_eq!(res["rank"], json!(1));
    assert_eq!(res["foundKey"], json!("steam:1145360"));
    assert_eq!(res["gamesCount"], json!(1), "hidden game must be filtered out without library.read.hidden");
    assert_eq!(res["firstGame"]["title"], json!("Hades"));
    assert_eq!(res["firstGame"]["playtimeMins"], json!(420), "playtime scope granted");
    assert!(res["firstGame"].get("notes").is_none(), "notes redacted without library.read.notes");
    assert!(res["firstGame"].get("installPath").is_none(), "paths redacted without library.read.paths");
    assert_eq!(res["totalMinutes"], json!(420));
    assert_eq!(res["cleaned"], json!("pokemon hades"));

    // Verify published snapshot updated epoch, values, game_lists, and card_badges.
    let snap = manager.snapshot();
    assert!(snap.epoch >= 4);
    assert_eq!(snap.get_global("e2e-demo", "count"), Some(&json!(1)));
    assert_eq!(snap.get_list("e2e-demo", "picks"), Some(&["steam:1145360".to_owned()][..]));
    let badges = snap.card_badges("steam:1145360");
    assert_eq!(badges.len(), 1);
    assert_eq!(badges[0].text, "Featured");
    assert_eq!(badges[0].tone, BadgeTone::Accent);

    // Verify notification arrived.
    let notifs = library.notifications.lock();
    assert_eq!(notifs.len(), 1);
    assert_eq!(notifs[0].0, "e2e-demo");
    assert_eq!(notifs[0].1.message, "Synced Hades");
    assert_eq!(notifs[0].1.tone, Tone::Success);
    drop(notifs);

    // Verify batch write changed status and undo_last_batch restores it cleanly!
    assert_eq!(library.games.lock().get("steam:1145360").unwrap().status.as_deref(), Some("playing"));
    let undone = manager.undo_last_batch("e2e-demo").unwrap().unwrap();
    assert_eq!(undone.label, "Mark Playing");
    assert_eq!(library.games.lock().get("steam:1145360").unwrap().status.as_deref(), Some("backlog"));

    // Verify gesture enforcement across real host process: overwrite fails via `invoke`, succeeds via `invoke_with_gesture`.
    let work_dir = dir.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    std::fs::write(work_dir.join("note.txt"), "old").unwrap();
    let handle = manager.grants("e2e-demo").unwrap().grant_handle(&installed.package.manifest, "work", &work_dir, None, None).unwrap();

    let no_gesture = manager.invoke("e2e-demo", "tryOverwrite", json!({ "handle": handle.0, "content": "new" }), InvokeOptions::command());
    assert!(no_gesture.is_err(), "overwrite without gesture must fail");
    assert_eq!(std::fs::read_to_string(work_dir.join("note.txt")).unwrap(), "old");

    let with_gesture = manager
        .invoke_with_gesture("e2e-demo", "tryOverwrite", json!({ "handle": handle.0, "content": "updated" }), InvokeOptions::command())
        .unwrap();
    assert_eq!(with_gesture, json!("updated"));

    // Verify EventBus delivery + echo-loop suppression across real host process.
    manager.invoke("e2e-demo", "initListener", json!(null), InvokeOptions::command()).unwrap();
    manager.emit_event(ExtEvent::GameStatusChanged {
        key: "steam:1145360".into(),
        from: Some("backlog".into()),
        to: Some("completed".into()),
        cause: EventCause::Ext("e2e-demo".into()),
    });
    assert!(manager.flush_events().is_empty(), "self-caused event must be suppressed");

    manager.emit_event(ExtEvent::GameStatusChanged {
        key: "steam:1145360".into(),
        from: Some("backlog".into()),
        to: Some("completed".into()),
        cause: EventCause::User,
    });
    let delivered = manager.flush_events();
    assert_eq!(delivered.len(), 1);
    assert!(delivered[0].1.is_ok());
    let stored_event = manager.broker().context("e2e-demo").unwrap().kv.get("lastEvent").unwrap().unwrap();
    assert_eq!(stored_event["to"], json!("completed"));
    assert_eq!(stored_event["cause"], json!("user"));

    manager.supervisor().shutdown_all();
}

#[test]
fn ureq_list_fetcher_refuses_non_https_and_credentials_and_budget_caps() {
    use heronite_ext::lists::ListFetcher;
    let fetcher = UreqListFetcher::default();
    assert!(fetcher.fetch("http://example.org/index.json", 1024).is_err());
    assert!(fetcher.fetch("https://user:pass@example.org/index.json", 1024).is_err());
    assert!(fetcher.fetch("file:///etc/passwd", 1024).is_err());

    let budget = CallBudget::new(2, 100, 150);
    assert!(budget.take_request().is_ok());
    assert!(budget.record_bytes(100).is_ok());
    assert_eq!(budget.remaining_bytes_for_response().unwrap(), 50);
    assert!(budget.take_request().is_ok());
    assert!(budget.take_request().is_err(), "request cap enforced");
    assert!(budget.record_bytes(51).is_err(), "total byte cap enforced");
}

// ---------------------------------------------------------------------------
// Hardening: gestures per invocation, the circuit breaker, launch hooks, events,
// clean removal, development folders and sync.

struct Rig {
    dir: tempfile::TempDir,
    manager: ExtManager,
    secrets: Arc<MemorySecretBackend>,
}

fn config() -> SupervisorConfig {
    let mut cfg = SupervisorConfig::new(host_binary());
    cfg.sandboxed = false;
    cfg.tick = Duration::from_millis(20);
    cfg.backoff_base = Duration::from_millis(20);
    cfg
}

fn manifest_of(id: &str, extra: &str) -> String {
    format!("api = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n{extra}")
}

fn rig_at(dir: tempfile::TempDir, cfg: SupervisorConfig, secrets: Arc<MemorySecretBackend>) -> Rig {
    let library = Arc::new(MockLibraryHost::new());
    let manager = ExtManager::with_secrets(dir.path().join("root"), cfg, library, secrets.clone());
    Rig { dir, manager, secrets }
}

fn rig() -> Rig {
    rig_at(tempfile::tempdir().unwrap(), config(), Arc::new(MemorySecretBackend::new()))
}

impl Rig {
    /// Installs and registers extension `id` with `manifest` (its text after the header) and `script`.
    fn install(&self, id: &str, extra: &str, script: &str) -> heronite_ext::Manifest {
        let folder = self.dir.path().join(format!("src-{id}"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("extension.toml"), manifest_of(id, extra)).unwrap();
        std::fs::write(folder.join("main.js"), script).unwrap();
        let pkg = package::read(&folder).unwrap();
        let installed = self.manager.store().install(&pkg, "test", InstallOrigin::File, &[]).unwrap().installed;
        self.manager.register_installed(&installed).unwrap();
        pkg.manifest
    }
}

#[test]
fn a_gesture_is_one_invocations_even_across_awaits() {
    let r = rig();
    r.install(
        "gesture-demo",
        "",
        r#"
export async function nav(args, ctx) {
  try { await ctx.call('app.navigate', { route: '/x' }); return 'ok'; } catch (e) { return 'refused'; }
}
export async function slowNav(args, ctx) {
  await ctx.call('storage.get', { key: 'k' });
  await new Promise((resolve) => setTimeout(resolve, 400));
  return await nav(args, ctx);
}
"#,
    );
    let m = &r.manager;
    let call = |gesture: bool, handler: &str| {
        let opts = InvokeOptions::command();
        if gesture {
            m.invoke_with_gesture("gesture-demo", handler, json!({}), opts)
        } else {
            m.invoke("gesture-demo", handler, json!({}), opts)
        }
        .unwrap()
    };
    assert_eq!(call(false, "nav"), json!("refused"));
    assert_eq!(call(true, "nav"), json!("ok"));
    // One request has the gesture and waits; another one runs meanwhile: it does not share it,
    // and the first keeps it through its awaits and its timer.
    let (with, without) = std::thread::scope(|s| {
        let slow = s.spawn(|| call(true, "slowNav"));
        std::thread::sleep(Duration::from_millis(150));
        let other = call(false, "nav");
        (slow.join().unwrap(), other)
    });
    assert_eq!((with, without), (json!("ok"), json!("refused")));
    // And it ended with its request.
    assert_eq!(call(false, "nav"), json!("refused"));
    m.supervisor().shutdown_all();
}

#[test]
fn a_turn_over_budget_is_counted_by_what_the_engine_said_not_by_its_text() {
    let r = rig();
    r.install(
        "budget-demo",
        "",
        "export function spin() { while (true) {} }\nexport function words() { throw new Error('the turn budget of my diary'); }\nexport function ok() { return 1; }",
    );
    let sup = r.manager.supervisor();
    let opts = InvokeOptions::new(Duration::from_millis(60), Duration::from_secs(10));
    let err = r.manager.invoke("budget-demo", "words", json!({}), opts).unwrap_err();
    assert!(err.to_string().contains("my diary"));
    assert_eq!(sup.stats("budget-demo").unwrap().failures_in_a_row, 0, "a thrown error that says 'turn budget' is not a failure");
    assert!(r.manager.invoke("budget-demo", "spin", json!({}), opts).is_err());
    let stats = sup.stats("budget-demo").unwrap();
    assert_eq!(stats.failures_in_a_row, 1);
    assert_eq!(stats.last_limit, Some(heronite_ext_runtime::Limit::Time));
    sup.shutdown_all();
}

#[test]
fn a_stopped_extension_stays_stopped_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config();
    cfg.max_failures = 2;
    let secrets = Arc::new(MemorySecretBackend::new());
    let r = rig_at(dir, cfg.clone(), secrets.clone());
    r.install("breaker-demo", "", "export function spin() { while (true) {} }\nexport function ok() { return 1; }");
    let opts = InvokeOptions::new(Duration::from_millis(60), Duration::from_secs(10));
    assert!(r.manager.invoke("breaker-demo", "spin", json!({}), opts).is_err());
    let record = r.manager.store().read_record("breaker-demo").unwrap();
    assert_eq!((record.failures_in_a_row, record.stopped_reason.is_some()), (1, false));
    std::thread::sleep(Duration::from_millis(60));
    assert!(r.manager.invoke("breaker-demo", "spin", json!({}), opts).is_err());
    let record = r.manager.store().read_record("breaker-demo").unwrap();
    assert_eq!(record.failures_in_a_row, 2);
    assert!(record.stopped_reason.is_some(), "the stop is written");
    assert!(matches!(r.manager.invoke("breaker-demo", "ok", json!({}), opts), Err(heronite_ext::ExtError::Stopped(_))));
    r.manager.supervisor().shutdown_all();

    // A new run (the next start of the app) does not load it.
    let Rig { dir, .. } = r;
    let again = rig_at(dir, cfg, secrets);
    let loaded = again.manager.load_installed(&[]);
    assert!(loaded.iter().all(|(_, res)| res.is_ok()));
    assert!(!again.manager.supervisor().is_registered("breaker-demo"), "stopped stays stopped");
    // Enabled again by the user: it loads, with a clean count.
    again.manager.store().set_enabled("breaker-demo", true).unwrap();
    again.manager.load_installed(&[]);
    assert!(again.manager.supervisor().is_registered("breaker-demo"));
    assert_eq!(again.manager.invoke("breaker-demo", "ok", json!({}), opts).unwrap(), json!(1));
    // A success after failures clears the count on disk.
    again.manager.supervisor().shutdown_all();
}

#[test]
fn launch_hooks_add_environment_and_only_vetoes_cancel() {
    let r = rig();
    let hook_script = r#"
export function onBeforeLaunch({ game, key }) {
  return { cancel: true, reason: 'hook cannot cancel', env: { MY_FLAG: key, PATH: '/evil', WINE_X: '1', BAD: 'a\nb' }, seen: game && game.title };
}"#;
    r.install("hook-only", "[permissions.launch]\nhook = true\n[permissions.library]\nread = [\"games\"]\n", hook_script);
    r.install(
        "vetoer",
        "[permissions.launch]\nhook = true\nveto = true\n",
        r#"export function onBeforeLaunch({ game, key }) { return { cancel: key === 'steam:bad', reason: 'not ' + key + (game ? ' (saw a game)' : ''), env: { VETO_ENV: '1' } }; }"#,
    );
    r.install(
        "silent",
        "[permissions.launch]\nobserve = true\n",
        "export function onBeforeLaunch() { return { cancel: true, env: { SNEAKY: '1' } }; }",
    );
    r.install("throws", "[permissions.launch]\nhook = true\n", "export function onBeforeLaunch() { throw new Error('boom'); }");

    let ok = r.manager.before_launch("steam:1145360");
    assert_eq!(ok.cancelled, None, "an extension with only hook cannot cancel");
    assert_eq!(ok.env.get("MY_FLAG").map(String::as_str), Some("steam:1145360"));
    assert_eq!(ok.env.get("VETO_ENV").map(String::as_str), Some("1"));
    for refused in ["PATH", "WINE_X", "BAD", "SNEAKY"] {
        assert!(!ok.env.contains_key(refused), "{refused}");
    }
    let by_id: BTreeMap<&str, &Result<(), String>> = ok.ran.iter().map(|(id, res)| (id.as_str(), res)).collect();
    assert!(by_id["hook-only"].is_ok() && by_id["vetoer"].is_ok());
    assert!(by_id["throws"].as_ref().unwrap_err().contains("boom"), "a failure is noted, and does not block");
    assert!(!by_id.contains_key("silent"), "an observer is not asked");

    let vetoed = r.manager.before_launch("steam:bad");
    assert_eq!(vetoed.cancelled, Some(("vetoer".to_owned(), "not steam:bad".to_owned())));
    r.manager.supervisor().shutdown_all();
}

#[test]
fn a_slow_launch_hook_never_holds_the_launch_for_long() {
    let r = rig();
    r.install(
        "slowpoke",
        "[permissions.launch]\nhook = true\nveto = true\n",
        "export async function onBeforeLaunch() { await new Promise((r) => setTimeout(r, 20000)); return { cancel: true }; }",
    );
    let started = std::time::Instant::now();
    let out = r.manager.before_launch("steam:1145360");
    assert!(started.elapsed() < Duration::from_secs(7), "{:?}", started.elapsed());
    assert_eq!(out.cancelled, None);
    assert!(out.ran.iter().any(|(id, res)| id == "slowpoke" && res.is_err()));
    r.manager.supervisor().shutdown_all();
}

const LISTENER: &str = r#"
export function init(_, ctx) {
  for (const name of ['games.changed', 'startup', 'library.loaded', 'selection.changed']) {
    ctx.on(name, async (payload, c) => { await c.call('storage.set', { key: 'got:' + name, value: payload }); });
  }
}
export async function got(name, ctx) { return await ctx.call('storage.get', { key: 'got:' + name.name }); }
"#;

#[test]
fn events_about_games_respect_the_games_scope_and_hidden_games() {
    let r = rig();
    let on = "[activation]\non = [\"event:games.changed\", \"event:selection.changed\", \"startup\", \"event:library.loaded\"]\n";
    r.install("reader", &format!("{on}[permissions.library]\nread = [\"games\"]\n"), LISTENER);
    r.install("hidden-reader", &format!("{on}[permissions.library]\nread = [\"games\", \"hidden\"]\n"), LISTENER);
    r.install("blind", on, LISTENER);
    for id in ["reader", "hidden-reader", "blind"] {
        r.manager.invoke(id, "init", json!(null), InvokeOptions::command()).unwrap();
    }
    r.manager.emit_event(ExtEvent::GamesChanged {
        keys: vec!["steam:hidden".into(), "steam:1145360".into()],
        changed: vec!["status".into()],
        cause: EventCause::User,
    });
    let delivered: Vec<String> = r
        .manager
        .flush_events()
        .into_iter()
        .map(|(id, res)| {
            assert!(res.is_ok());
            id
        })
        .collect();
    assert_eq!(delivered, ["hidden-reader", "reader"], "an extension that may not read games hears nothing");
    let keys =
        |id: &str| r.manager.invoke(id, "got", json!({ "name": "games.changed" }), InvokeOptions::command()).unwrap()["keys"].clone();
    assert_eq!(keys("reader"), json!(["steam:1145360"]), "no hidden game without library.read.hidden");
    assert_eq!(keys("hidden-reader"), json!(["steam:hidden", "steam:1145360"]));
    // Only a hidden game: the reader hears nothing.
    r.manager.emit_event(ExtEvent::SelectionChanged { keys: vec!["steam:hidden".into()] });
    let ids: Vec<String> = r.manager.flush_events().into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, ["hidden-reader"]);

    // An extension enabled later is told what the others were told at the start.
    let told = r.manager.deliver_startup("reader", true);
    assert_eq!(told.iter().map(|(n, res)| (*n, res.is_ok())).collect::<Vec<_>>(), [("startup", true), ("library.loaded", true)]);
    assert!(r.manager.invoke("reader", "got", json!({ "name": "library.loaded" }), InvokeOptions::command()).unwrap().is_object());
    let blind = r.manager.deliver_startup("blind", true);
    assert_eq!(blind.iter().map(|(n, _)| *n).collect::<Vec<_>>(), ["startup"], "library.loaded is about games");
    assert!(r.manager.deliver_startup("nobody", false)[0].1.is_err());
    r.manager.supervisor().shutdown_all();
}

#[test]
fn removing_an_extension_leaves_nothing_private() {
    let r = rig();
    let m = r.install(
        "forget-demo",
        "[permissions.auth]\nsecrets = true\n[[settings]]\nkey = \"token\"\nlabel = \"Token\"\ntype = \"secret\"\n",
        "export async function run(_, ctx) { await ctx.call('secrets.set', { key: 'adhoc', value: 'a' }); await ctx.call('storage.set', { key: 'k', value: 1 }); return true; }",
    );
    let settings = r.manager.settings("forget-demo").unwrap();
    settings.set(&m.settings, "token", json!("t0ken")).unwrap();
    assert!(r.manager.invoke("forget-demo", "run", json!({}), InvokeOptions::command()).unwrap().as_bool().unwrap());
    let backend = &r.secrets;
    assert!(
        backend.load("heronite-ext", "forget-demo:adhoc").unwrap().is_some()
            && backend.load("heronite-ext", "forget-demo:token").unwrap().is_some()
    );
    let data_dir = r.manager.store().data_dir("forget-demo").unwrap();
    assert!(data_dir.join("kv.sqlite").exists() && data_dir.join("secrets.json").exists());
    r.manager.store().remove("forget-demo", true).unwrap();
    // Gone from disk: the package cannot be read any more, only the registry knows the names.
    r.manager.forget_private("forget-demo").unwrap();
    assert!(backend.load("heronite-ext", "forget-demo:adhoc").unwrap().is_none(), "a secret only the script knew");
    assert!(backend.load("heronite-ext", "forget-demo:token").unwrap().is_none());
    assert!(!data_dir.exists());
    assert!(!r.manager.supervisor().is_registered("forget-demo"));
    assert!(r.manager.forget_private("../x").is_err());
}

#[test]
fn a_folder_runs_for_development_and_reloads() {
    let r = rig();
    let folder = r.dir.path().join("dev-ext");
    std::fs::create_dir_all(folder.join("assets")).unwrap();
    std::fs::write(folder.join("extension.toml"), manifest_of("dev-demo", "")).unwrap();
    std::fs::write(folder.join("main.js"), "export function v() { return 1; }").unwrap();
    std::fs::write(folder.join("assets/a.txt"), "asset").unwrap();
    let m = r.manager.register_dev(&folder).unwrap();
    assert_eq!(m.id, "dev-demo");
    assert!(r.manager.is_dev("dev-demo") && !r.manager.is_dev("other"));
    assert_eq!(r.manager.invoke("dev-demo", "v", json!({}), InvokeOptions::command()).unwrap(), json!(1));
    assert_eq!(r.manager.dev_extensions().len(), 1);
    assert!(!r.manager.store().packages_dir().join("dev-demo").exists(), "never written to the installed ones");
    assert!(r.manager.store().read_record("dev-demo").is_none());
    // Its assets are read from the folder.
    std::fs::write(
        folder.join("main.js"),
        "export async function v(_, ctx) { return [2, await ctx.call('assets.readText', { name: 'a.txt' })]; }",
    )
    .unwrap();
    r.manager.reload_dev("dev-demo").unwrap();
    assert_eq!(r.manager.invoke("dev-demo", "v", json!({}), InvokeOptions::command()).unwrap(), json!([2, "asset"]));
    // A folder that does not read keeps the running one.
    std::fs::write(folder.join("extension.toml"), "api = 1").unwrap();
    assert!(r.manager.reload_dev("dev-demo").is_err());
    assert_eq!(r.manager.invoke("dev-demo", "v", json!({}), InvokeOptions::command()).unwrap(), json!([2, "asset"]));
    assert!(r.manager.reload_dev("nobody").is_err());
    assert!(r.manager.register_dev(&r.dir.path().join("missing")).is_err());
    r.manager.supervisor().shutdown_all();
}

#[test]
fn what_syncs_is_given_to_sync_and_taken_back() {
    let r = rig();
    r.install(
        "sync-demo",
        "[[data]]\nkey = \"theme\"\nscope = \"global\"\ntype = \"string\"\nsync = true\n[[data]]\nkey = \"rank\"\nscope = \"game\"\ntype = \"string\"\nsync = true\n[[data]]\nkey = \"mine\"\nscope = \"global\"\ntype = \"string\"\n",
        "export async function put(_, ctx) { await ctx.call('data.set', { key: 'theme', value: 'neon' }); await ctx.call('data.set', { key: 'mine', value: 'x' }); await ctx.call('data.setGame', { gameKey: 'g1', key: 'rank', value: 'S' }); }",
    );
    r.manager.invoke("sync-demo", "put", json!({}), InvokeOptions::command()).unwrap();
    let values = r.manager.synced_values();
    assert_eq!(values.global.keys().collect::<Vec<_>>(), ["ext:sync-demo/theme"]);
    assert_eq!(values.global["ext:sync-demo/theme"], json!("neon"));
    assert_eq!(values.per_game["g1"]["ext:sync-demo/rank"], json!("S"));
    let taken = r.manager.apply_synced(
        &[
            ("ext:sync-demo/theme".into(), json!("calm")),
            ("ext:sync-demo/mine".into(), json!("no")),
            ("ext:other/x".into(), json!(1)),
            ("junk".into(), json!(1)),
        ],
        &[("g2".into(), "ext:sync-demo/rank".into(), json!("A")), ("g1".into(), "ext:sync-demo/rank".into(), Value::Null)],
    );
    assert_eq!(taken, 3);
    let values = r.manager.synced_values();
    assert_eq!(values.global["ext:sync-demo/theme"], json!("calm"));
    assert_eq!(values.per_game.keys().collect::<Vec<_>>(), ["g2"]);
    r.manager.supervisor().shutdown_all();
}

#[test]
fn an_optional_background_waits_for_the_users_approval() {
    let r = rig();
    r.install(
        "bg-demo",
        "[permissions.background]\nevery = \"1h\"\n[permissions.optional]\nlist = [\"background\"]\n",
        "export function backgroundTick() { return true; }",
    );
    let later = std::time::Instant::now() + Duration::from_secs(7200);
    assert!(r.manager.scheduler().due_at(later).is_empty(), "not scheduled before it is approved");
    r.manager.approve_optional("bg-demo", "background").unwrap();
    assert_eq!(r.manager.scheduler().due_at(later + Duration::from_secs(7200)), ["bg-demo"]);
    assert!(r.manager.revoke_grant("bg-demo", "optional:background").unwrap());
    assert!(r.manager.scheduler().due_at(later + Duration::from_secs(20_000)).is_empty());
    assert!(r.manager.approve_optional("bg-demo", "launch.control").is_err(), "not a permission of the manifest");
    r.manager.supervisor().shutdown_all();
}

/// The boot-video example: a boot moment answered with an overlay playing
/// the built-in intro (console) or the chosen file (desktop), closed when
/// the video ends. Its manifest and script are the add-on's own.
#[test]
fn a_boot_moment_answers_an_overlay_with_its_video() {
    use heronite_ext::hui::{parse_hui_frame, HuiEffect, HuiNode, HuiSurface};
    use heronite_ext::manifest::MomentMode;
    let r = rig();
    let folder = r.dir.path().join("boot-video");
    std::fs::create_dir_all(folder.join("assets")).unwrap();
    std::fs::write(folder.join("extension.toml"), manifest_of("boot-video", BOOT_VIDEO_MANIFEST)).unwrap();
    std::fs::write(folder.join("main.js"), BOOT_VIDEO_SCRIPT).unwrap();
    std::fs::write(folder.join("assets/boot-console.mp4"), b"\x00\x00\x00\x18ftypmp42").unwrap();
    r.manager.register_dev(&folder).unwrap();

    // Due in console mode (on by default), not on the desktop (no file chosen).
    let root = r.dir.path().join("root");
    let dev = [folder.clone()];
    assert_eq!(heronite_ext::moments::boot_moments(&root, &dev, MomentMode::Console).len(), 1);
    assert!(heronite_ext::moments::boot_moments(&root, &dev, MomentMode::Desktop).is_empty());

    let open = |mode: &str| {
        let payload = json!({ "surface": "intro", "phase": "open", "props": { "moment": "boot", "mode": mode } });
        let value = r.manager.invoke("boot-video", "onSurface", payload, InvokeOptions::interactive()).unwrap();
        parse_hui_frame("boot-video", "intro", value).unwrap()
    };
    let frame = open("console");
    let HuiSurface::Overlay { body, dismissible: true, .. } = &frame.surface else { panic!("{:?}", frame.surface) };
    let [HuiNode::Video { src, on_end, muted: false, .. }] = &body[..] else { panic!("{body:?}") };
    assert_eq!(src, "ext-asset:boot-console.mp4");
    assert_eq!(on_end.as_deref(), Some("ended"));
    assert_eq!(r.manager.media_path("boot-video", src), Some(std::fs::canonicalize(&folder).unwrap().join("assets/boot-console.mp4")));
    assert_eq!(r.manager.media_path("boot-video", "ext-asset:missing.mp4"), None);
    assert_eq!(r.manager.media_path("boot-video", "handle:nope"), None);

    // The desktop has no video chosen: it closes at once (nothing shows).
    let value = r
        .manager
        .invoke(
            "boot-video",
            "onSurface",
            json!({ "surface": "intro", "phase": "open", "props": { "mode": "desktop" } }),
            InvokeOptions::interactive(),
        )
        .unwrap();
    assert_eq!(value["effects"], json!([{ "effect": "close" }]));

    // The video ended: closed.
    let ended = json!({ "surface": "intro", "phase": "update", "msg": { "action": "ended" } });
    let value = r.manager.invoke("boot-video", "onSurface", ended, InvokeOptions::interactive()).unwrap();
    assert_eq!(value["effects"], json!([{ "effect": "close" }]));
    let _ = HuiEffect::Close;
    r.manager.supervisor().shutdown_all();
}

const BOOT_VIDEO_MANIFEST: &str = r##"

# The videos you choose: read only, and only the file you pick.
[permissions.files]
pick = [
  { id = "console-video", kind = "file", access = "read", purpose = "The video played when Heronite starts in console mode" },
  { id = "desktop-video", kind = "file", access = "read", purpose = "The video played when Heronite starts on the desktop" },
]

# When Heronite starts, its window stays black until this extension's
# "intro" surface shows; then the app appears when the video ends.
[[contributes.moments]]
on = "boot"
surface = "intro"
modes = ["console"]
when_setting = "playInConsole"

[[contributes.moments]]
on = "boot"
surface = "intro"
modes = ["desktop"]
when_setting = "desktopVideo"

[[settings]]
key = "playInConsole"
type = "switch"
label = "Play when Heronite starts in console mode"
default = true

[[settings]]
key = "consoleVideo"
type = "file"
label = "Console mode video"
help = "Leave it empty for the built-in intro."
pick = "console-video"
filters = ["mp4", "webm", "mkv"]

[[settings]]
key = "desktopVideo"
type = "file"
label = "Desktop video"
help = "Plays only when you choose one."
pick = "desktop-video"
filters = ["mp4", "webm", "mkv"]

[[settings]]
key = "sound"
type = "switch"
label = "Play its sound"
default = true

[[settings]]
key = "skippable"
type = "switch"
label = "Skip with any key, click or controller button"
default = true
"##;

const BOOT_VIDEO_SCRIPT: &str = r##"// Boot Video: answers Heronite's boot moment with a full-window overlay
// that plays the chosen video (or the built-in intro in console mode),
// and closes it when the video ends, cannot play, or is skipped.

const BUILT_IN = "ext-asset:boot-console.mp4";

async function setting(ctx, key) {
  return await ctx.call("settings.get", { key });
}

// The video for `mode` ("console" or "desktop"): the file chosen in the
// settings (a handle Heronite granted), else the built-in intro in console
// mode; null when there is nothing to play.
async function videoFor(ctx, mode) {
  if (mode === "console") {
    if ((await setting(ctx, "playInConsole")) === false) return null;
    const chosen = await setting(ctx, "consoleVideo");
    return chosen ? `handle:${chosen}` : BUILT_IN;
  }
  const chosen = await setting(ctx, "desktopVideo");
  return chosen ? `handle:${chosen}` : null;
}

export async function onSurface({ surface, phase, props, msg }, ctx) {
  if (surface !== "intro") return { effects: [{ effect: "close" }] };

  if (phase === "open") {
    const src = await videoFor(ctx, props?.mode === "console" ? "console" : "desktop");
    if (!src) return { effects: [{ effect: "close" }] };
    const sound = (await setting(ctx, "sound")) !== false;
    const skippable = (await setting(ctx, "skippable")) !== false;
    return {
      surface: {
        kind: "overlay",
        dismissible: skippable,
        body: [{ type: "video", id: "intro", src, fit: "cover", muted: !sound, onEnd: "ended" }],
      },
    };
  }

  // The video ended or could not play: the app shows.
  if (msg?.action === "ended") {
    if (msg.error) await ctx.call("log.info", { message: `intro video: ${msg.error}` });
    return { effects: [{ effect: "close" }] };
  }
  return {};
}
"##;

/// The library-exporter example: its dialog reads, and Export writes the
/// whole library as CSV where the user chose. Its manifest and script are
/// the add-on's own.
#[test]
fn the_library_exporter_writes_the_library() {
    use heronite_ext::hui::{parse_hui_update, HuiSurface};
    let r = rig();
    let folder = r.dir.path().join("library-exporter");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("extension.toml"), manifest_of("library-exporter", EXPORTER_MANIFEST)).unwrap();
    std::fs::write(folder.join("main.js"), EXPORTER_SCRIPT).unwrap();
    r.manager.register_dev(&folder).unwrap();

    let opts = InvokeOptions::interactive();
    let open = json!({ "surface": "export", "phase": "open", "props": null });
    let value = r.manager.invoke("library-exporter", "onSurface", open, opts).unwrap();
    let state = value["state"].clone();
    assert_eq!(state["format"], "csv");
    let frame = parse_hui_update("library-exporter", "export", value).unwrap();
    assert!(matches!(frame.surface, Some(HuiSurface::Dialog { .. })));

    // Switch to JSON, then back to CSV, then export (a click: a gesture).
    let msg = |state: &Value, msg: Value| json!({ "surface": "export", "phase": "update", "state": state, "msg": msg });
    let v = r
        .manager
        .invoke("library-exporter", "onSurface", msg(&state, json!({ "action": "format", "name": "format", "value": "json" })), opts)
        .unwrap();
    assert_eq!(v["state"]["format"], "json");
    let out = r.dir.path().join("library.csv");
    *SAVE_TO.lock() = Some(out.clone());
    let v = r.manager.invoke_with_gesture("library-exporter", "onSurface", msg(&state, json!({ "action": "export" })), opts).unwrap();
    assert_eq!(v["effects"], json!([{ "effect": "close" }]), "{v}");
    let csv = std::fs::read_to_string(&out).unwrap();
    assert!(csv.starts_with("\u{feff}Title,Store,Platforms,Status"), "{csv}");
    assert!(csv.contains("Hades,steam,Linux,Backlog,Roguelike"), "{csv}");
    r.manager.supervisor().shutdown_all();
}

/// The steam-news example: a game's widget asks Steam for its news (an
/// `http` effect), shows the answer, and publishes the game's "Updated"
/// badge, which a start publishes again from what was checked. A game with
/// no Steam id takes no room. Its manifest and script are the add-on's own
/// (`tests/addons/steam-news`).
#[test]
fn steam_news_shows_a_games_news_and_marks_it_updated() {
    use heronite_ext::hui::{parse_hui_update, HuiEffect, HuiNode, HuiSurface};
    let r = rig();
    let folder = r.dir.path().join("steam-news");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("extension.toml"), include_str!("addons/steam-news/extension.toml")).unwrap();
    std::fs::write(folder.join("main.js"), include_str!("addons/steam-news/main.js")).unwrap();
    r.manager.register_dev(&folder).unwrap();
    let opts = InvokeOptions::interactive();
    let id = "steam-news";

    // A Steam game: what is known (nothing yet) while Steam is asked.
    let open = json!({ "surface": "news", "phase": "open", "props": { "target": "focus", "gameKey": "steam:1145360" } });
    let v = r.manager.invoke(id, "onSurface", open, opts).unwrap();
    let state = v["state"].clone();
    let frame = parse_hui_update(id, "news", v).unwrap();
    let asked = frame.effects.iter().find_map(|e| match e {
        HuiEffect::Http { request_id, url, .. } => Some((request_id.clone(), url.clone())),
        _ => None,
    });
    let (request_id, url) = asked.expect("an http effect");
    assert!(url.starts_with("https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid=1145360&"), "{url}");
    assert!(matches!(frame.surface, Some(HuiSurface::Widget { ref body, .. }) if !body.is_empty()));

    // Steam's answer: a patch two days ago and an older post.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let steam = json!({ "appnews": { "appid": 1145360, "newsitems": [
        { "gid": "11", "title": "Patch 1.2 [b]is out[/b]", "contents": "[img src=\"{STEAM_CLAN_IMAGE}/1/a.png\"][/img][p]Fixes <i>crashes</i>[/p][list][*]and more[/*][/list]", "date": now - 2 * 86400, "appid": 1145360, "tags": ["patchnotes"] },
        { "gid": "10", "title": "A year of Hades", "contents": "Thank you!", "date": now - 40 * 86400, "appid": 1145360 }
    ] } });
    let answer =
        json!({ "action": format!("http:{request_id}"), "requestId": request_id, "ok": true, "status": 200, "body": steam.to_string() });
    let msg = json!({ "surface": "news", "phase": "update", "state": state, "msg": answer });
    let v = r.manager.invoke(id, "onSurface", msg, opts).unwrap();
    let frame = parse_hui_update(id, "news", v.clone()).unwrap();
    let Some(HuiSurface::Widget { body, actions }) = frame.surface else { panic!("a widget: {v}") };
    let text = serde_json::to_string(&body).unwrap();
    assert!(text.contains("Patch 1.2 is out") && text.contains("\"Fixes crashes · and more\""), "{text}");
    assert!(text.contains("https://store.steampowered.com/news/app/1145360/view/11"), "{text}");
    // Its title's refresh asks Steam again.
    assert!(matches!(actions.as_slice(), [HuiNode::Button { action, icon: Some(_), .. }] if action == "refresh"), "{actions:?}");
    let state_now = v["state"].clone();
    let again = json!({ "surface": "news", "phase": "update", "state": state_now, "msg": { "action": "refresh" } });
    let refreshed = parse_hui_update(id, "news", r.manager.invoke(id, "onSurface", again, opts).unwrap()).unwrap();
    assert!(refreshed.effects.iter().any(|e| matches!(e, HuiEffect::Http { .. })));
    let badge = || r.manager.snapshot().get_game("steam:1145360", id, "updated").cloned();
    assert_eq!(badge(), Some(json!(true)));

    // A start publishes it again from what was checked.
    r.manager.data_store().set_game(id, "steam:1145360", "updated", Value::Null).unwrap();
    assert_eq!(badge(), None);
    for (event, res) in r.manager.deliver_startup(id, false) {
        res.unwrap_or_else(|e| panic!("{event}: {e}"));
    }
    assert_eq!(badge(), Some(json!(true)));

    // Steam unreachable later: what was shown stays, with a note.
    let failed = json!({ "action": format!("http:{request_id}"), "requestId": request_id, "ok": false, "error": "offline" });
    let state =
        r.manager.invoke(id, "onSurface", json!({ "surface": "news", "phase": "update", "state": state, "msg": answer }), opts).unwrap()
            ["state"]
            .clone();
    let v =
        r.manager.invoke(id, "onSurface", json!({ "surface": "news", "phase": "update", "state": state, "msg": failed }), opts).unwrap();
    let text = v["surface"].to_string();
    assert!(text.contains("Patch 1.2 is out") && text.contains("Could not refresh"), "{text}");
    // Something it does not know keeps the frame as it is.
    let v = r
        .manager
        .invoke(id, "onSurface", json!({ "surface": "news", "phase": "update", "state": state, "msg": { "action": "other" } }), opts)
        .unwrap();
    let kept = parse_hui_update(id, "news", v).unwrap();
    assert!(kept.surface.is_none() && kept.effects.is_empty());

    // A game it cannot see (or with no Steam id): an empty widget, no room.
    let open = json!({ "surface": "news", "phase": "open", "props": { "target": "focus", "gameKey": "steam:hidden" } });
    let frame = parse_hui_update(id, "news", r.manager.invoke(id, "onSurface", open, opts).unwrap()).unwrap();
    assert!(matches!(frame.surface, Some(HuiSurface::Widget { ref body, .. }) if body.is_empty()));
    // In console mode, opened from a row, it says why.
    let open = json!({ "surface": "news", "phase": "open", "props": { "target": "console", "gameKey": "steam:hidden" } });
    let frame = parse_hui_update(id, "news", r.manager.invoke(id, "onSurface", open, opts).unwrap()).unwrap();
    assert!(matches!(frame.surface, Some(HuiSurface::Widget { ref body, .. }) if body.len() == 1));
    r.manager.supervisor().shutdown_all();
}

const EXPORTER_MANIFEST: &str = r##"

[permissions.library]
read = ["games", "playtime"]

[permissions.files]
export = true

[[contributes.commands]]
id = "export"
label = "Export library…"
icon = "download"

[[contributes.sidebar]]
id = "export"
label = "Export library"
icon = "download"
command = "export"

[[settings]]
key = "format"
type = "select"
label = "Format"
default = "csv"
options = [
  { value = "csv", label = "CSV (spreadsheets)" },
  { value = "json", label = "JSON (other programs)" },
  { value = "html", label = "HTML (a page to read or print)" },
]

[[settings]]
key = "onlyInstalled"
type = "switch"
label = "Only installed games"
default = false
"##;

const EXPORTER_SCRIPT: &str = r##"// Library Exporter: a dialog to pick the format, then the whole library
// (read in pages) written as CSV, JSON or HTML and saved where the user
// chooses. Nothing is sent anywhere.

const PAGE = 500;
const FORMATS = {
  csv: { label: "CSV (spreadsheets)", ext: "csv" },
  json: { label: "JSON (other programs)", ext: "json" },
  html: { label: "HTML (a page to read or print)", ext: "html" },
};
const PROJECTION = ["status", "categories", "platforms", "rating", "playtimeMins"];

// The palette's "Export library…" and the menu entry open the dialog.
export async function onCommand({ command }, ctx) {
  if (command === "export") await ctx.call("ui.openSurface", { surface: "export" });
  return { ok: true };
}

export async function onSurface({ surface, phase, state, msg }, ctx) {
  if (surface !== "export") return { effects: [{ effect: "close" }] };

  if (phase === "open") {
    const format = (await ctx.call("settings.get", { key: "format" })) ?? "csv";
    const onlyInstalled = (await ctx.call("settings.get", { key: "onlyInstalled" })) === true;
    const next = { format: FORMATS[format] ? format : "csv", onlyInstalled, note: null };
    return frame(next);
  }

  const s = { ...state };
  switch (msg?.action) {
    case "format":
      if (FORMATS[msg.value]) s.format = msg.value;
      return frame(s);
    case "installed":
      s.onlyInstalled = msg.value === true;
      return frame(s);
    case "cancel":
      return { effects: [{ effect: "close" }] };
    case "export":
      return await exportNow(s, ctx);
    default:
      return frame(s);
  }
}

function frame(s) {
  return {
    surface: {
      kind: "dialog",
      title: "Export library",
      width: "narrow",
      body: [
        { type: "text", text: "Your games' titles, stores, platforms, statuses, categories, ratings and play time, in one file saved where you choose." },
        {
          type: "select",
          name: "format",
          label: "Format",
          value: s.format,
          options: Object.entries(FORMATS).map(([value, f]) => ({ value, label: f.label })),
          onChange: "format",
        },
        { type: "checkbox", name: "installed", label: "Only installed games", checked: s.onlyInstalled, onChange: "installed" },
        ...(s.note ? [{ type: "banner", tone: s.note.tone, text: s.note.text }] : []),
      ],
      footer: [
        { type: "button", label: "Cancel", action: "cancel", variant: "ghost" },
        { type: "button", label: "Export", action: "export", variant: "primary", icon: "download" },
      ],
    },
    state: s,
  };
}

// Reads every game (in pages), writes the file and asks where to save it.
async function exportNow(s, ctx) {
  const filter = s.onlyInstalled ? { installed: true } : {};
  const games = [];
  for (let offset = 0; ; offset += PAGE) {
    const page = await ctx.call("games.query", { filter, projection: PROJECTION, limit: PAGE, offset });
    games.push(...page);
    if (page.length < PAGE) break;
  }
  const statuses = Object.fromEntries((await ctx.call("games.statuses", {})).map((st) => [st.id, st.name]));
  const rows = games
    .map((g) => ({
      title: g.title,
      store: g.store,
      platforms: g.platforms ?? [],
      status: g.status ? statuses[g.status] ?? g.status : "",
      categories: g.categories ?? [],
      favourite: !!g.favourite,
      installed: !!g.installed,
      rating: g.rating ?? null,
      hoursPlayed: g.playtimeMins != null ? Math.round((g.playtimeMins / 60) * 10) / 10 : null,
    }))
    .sort((a, b) => a.title.localeCompare(b.title));

  const day = new Date().toISOString().slice(0, 10);
  const text = s.format === "json" ? toJson(rows) : s.format === "html" ? toHtml(rows, day) : toCsv(rows);
  const saved = await ctx.call("files.saveAs", {
    suggestedName: `heronite-library-${day}.${FORMATS[s.format].ext}`,
    text,
    filters: [FORMATS[s.format].ext],
    title: "Save the library",
  });
  if (!saved) return frame({ ...s, note: null }); // The user cancelled the dialog.
  await ctx.call("ui.notify", { title: "Library exported", message: `${rows.length} games saved to ${saved.name}` });
  return { effects: [{ effect: "close" }] };
}

const COLUMNS = [
  ["Title", (r) => r.title],
  ["Store", (r) => r.store],
  ["Platforms", (r) => r.platforms.join("; ")],
  ["Status", (r) => r.status],
  ["Categories", (r) => r.categories.join("; ")],
  ["Favourite", (r) => (r.favourite ? "yes" : "")],
  ["Installed", (r) => (r.installed ? "yes" : "")],
  ["Rating", (r) => (r.rating ?? "")],
  ["Hours played", (r) => (r.hoursPlayed ?? "")],
];

function csvCell(v) {
  const s = String(v);
  return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

// With a byte-order mark, so spreadsheet programs read accents right.
function toCsv(rows) {
  const lines = [COLUMNS.map(([h]) => h).join(",")];
  for (const r of rows) lines.push(COLUMNS.map(([, f]) => csvCell(f(r))).join(","));
  return "﻿" + lines.join("\r\n") + "\r\n";
}

function toJson(rows) {
  return JSON.stringify({ exportedAt: new Date().toISOString(), games: rows }, null, 2) + "\n";
}

function esc(s) {
  return String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
}

function toHtml(rows, day) {
  const head = COLUMNS.map(([h]) => `<th>${esc(h)}</th>`).join("");
  const body = rows.map((r) => `<tr>${COLUMNS.map(([, f]) => `<td>${esc(f(r))}</td>`).join("")}</tr>`).join("\n");
  const hours = Math.round(rows.reduce((t, r) => t + (r.hoursPlayed ?? 0), 0));
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>My game library</title>
<style>
  body { font: 14px/1.45 system-ui, sans-serif; margin: 32px; color: #1d2230; }
  h1 { font-size: 22px; margin: 0 0 4px; } p { color: #5b6275; margin: 0 0 20px; }
  table { border-collapse: collapse; width: 100%; }
  th, td { text-align: left; padding: 7px 10px; border-bottom: 1px solid #e3e6ee; vertical-align: top; }
  th { font-size: 12px; text-transform: uppercase; letter-spacing: .04em; color: #5b6275; }
  tr:nth-child(even) td { background: #f7f8fb; }
  @media (prefers-color-scheme: dark) {
    body { background: #12151d; color: #e6e8ef; } p, th { color: #9aa1b4; }
    th, td { border-color: #262b38; } tr:nth-child(even) td { background: #171b25; }
  }
</style></head><body>
<h1>My game library</h1>
<p>${rows.length} games · ${hours} hours played · exported ${esc(day)} from Heronite</p>
<table><thead><tr>${head}</tr></thead><tbody>
${body}
</tbody></table>
</body></html>
`;
}
"##;
