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
use heronite_ext::net_broker::{CallBudget, MemorySecretBackend, UreqListFetcher};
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
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent().and_then(|p| p.parent()) {
                let candidate = dir.join(&name);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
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

    fn game_achievements(&self, key: &str, source: Option<&str>) -> Result<Vec<AchievementRecord>, String> {
        if key != "steam:1145360" || source != Some("imported") {
            return Ok(Vec::new());
        }
        Ok(vec![AchievementRecord {
            source: "imported".into(),
            progress: Some((2, 5)),
            id: "collector".into(),
            name: "Collector".into(),
            unlocked: false,
            unlocked_at: None,
        }])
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
  const imported = await ctx.call('games.achievements', { key: games[0].key, source: 'imported' });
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
    imported,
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

    let res = manager.invoke("e2e-demo", "runFlow", json!({}), InvokeOptions::command()).unwrap();
    assert_eq!(res["cursor"], json!({ "page": 3 }));
    assert_eq!(res["rank"], json!(1));
    assert_eq!(res["foundKey"], json!("steam:1145360"));
    assert_eq!(res["gamesCount"], json!(1), "hidden game must be filtered out without library.read.hidden");
    assert_eq!(res["firstGame"]["title"], json!("Hades"));
    assert_eq!(res["imported"][0]["source"], "imported");
    assert_eq!(res["imported"][0]["progress"], json!([2, 5]));
    assert_eq!(res["firstGame"]["playtimeMins"], json!(420), "playtime scope granted");
    assert!(res["firstGame"].get("notes").is_none(), "notes redacted without library.read.notes");
    assert!(res["firstGame"].get("installPath").is_none(), "paths redacted without library.read.paths");
    assert_eq!(res["totalMinutes"], json!(420));
    assert_eq!(res["cleaned"], json!("pokemon hades"));

    let snap = manager.snapshot();
    assert!(snap.epoch >= 4);
    assert_eq!(snap.get_global("e2e-demo", "count"), Some(&json!(1)));
    assert_eq!(snap.get_list("e2e-demo", "picks"), Some(&["steam:1145360".to_owned()][..]));
    let badges = snap.card_badges("steam:1145360");
    assert_eq!(badges.len(), 1);
    assert_eq!(badges[0].text, "Featured");
    assert_eq!(badges[0].tone, BadgeTone::Accent);

    let notifs = library.notifications.lock();
    assert_eq!(notifs.len(), 1);
    assert_eq!(notifs[0].0, "e2e-demo");
    assert_eq!(notifs[0].1.message, "Synced Hades");
    assert_eq!(notifs[0].1.tone, Tone::Success);
    drop(notifs);

    assert_eq!(library.games.lock().get("steam:1145360").unwrap().status.as_deref(), Some("playing"));
    let undone = manager.undo_last_batch("e2e-demo").unwrap().unwrap();
    assert_eq!(undone.label, "Mark Playing");
    assert_eq!(library.games.lock().get("steam:1145360").unwrap().status.as_deref(), Some("backlog"));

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
fn replacement_panel_returns_real_hui_and_yields_to_the_native_overview() {
    use heronite_ext::hui::{parse_hui_update, HuiSurface};

    let dir = tempfile::tempdir().unwrap();
    let mut cfg = SupervisorConfig::new(host_binary());
    cfg.sandboxed = false;
    let library = Arc::new(MockLibraryHost::new());
    let manager = ExtManager::with_secrets(dir.path().join("root"), cfg, library, Arc::new(MemorySecretBackend::new()));
    manager.register_dev(std::path::Path::new("tests/addons/playtime-panel")).unwrap();
    let render = |request| {
        let answer = manager.invoke("playtime-panel", "onSurface", request, InvokeOptions::command()).unwrap();
        let update = parse_hui_update("playtime-panel", "milestone", answer.clone()).unwrap();
        let Some(HuiSurface::Widget { body, .. }) = update.surface else { panic!("expected a live widget") };
        (body.len(), answer)
    };
    for target in ["focus", "drawer"] {
        let open = |key| json!({"surface":"milestone","phase":"open","props":{"target":target,"gameKey":key}});
        let (count, frame) = render(open("steam:1145360"));
        assert_eq!(count, 3);
        assert_eq!(frame["surface"]["body"][0]["children"][0]["value"], "7 h");
        let click = |action| json!({"surface":"milestone","phase":"update","state":frame["state"],"msg":{"action":action}});
        let (_, changed) = render(click("step"));
        assert_eq!(changed["surface"]["body"][0]["children"][1]["value"], "25 h");
        assert_eq!(render(click("overview")).0, 0);
        assert_eq!(render(open("steam:hidden")).0, 0);
    }
    manager.supervisor().shutdown_all();
}

#[test]
fn game_fields_with_matching_local_ids_run_in_their_own_host() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = SupervisorConfig::new(host_binary());
    cfg.sandboxed = false;
    let library = Arc::new(MockLibraryHost::new());
    let key = "local:game";
    library
        .games
        .lock()
        .insert(key.into(), GameRecord { key: key.into(), title: "Local game".into(), playtime_mins: Some(0), ..Default::default() });
    let manager = ExtManager::with_secrets(dir.path().join("root"), cfg, library.clone(), Arc::new(MemorySecretBackend::new()));
    let first = manager.register_dev(std::path::Path::new("tests/addons/playtime-goal")).unwrap();
    let other = dir.path().join("second");
    std::fs::create_dir(&other).unwrap();
    let manifest = include_str!("addons/playtime-goal/extension.toml").replace("playtime-goal", "second-goal");
    std::fs::write(other.join("extension.toml"), manifest).unwrap();
    std::fs::write(other.join("main.js"), include_str!("addons/playtime-goal/main.js")).unwrap();
    let second = manager.register_dev(&other).unwrap();

    manager.emit_event(ExtEvent::SelectionChanged { keys: vec![key.into()] });
    let delivered = manager.flush_events();
    assert_eq!(delivered.len(), 2);
    assert!(delivered.iter().all(|(_, result)| result.is_ok()), "{delivered:?}");
    let remaining = |id| manager.snapshot().get_game(key, id, "remaining").cloned();
    assert_eq!(remaining(&first.id), Some(json!(6000)));
    assert_eq!(remaining(&second.id), Some(json!(6000)));

    library.games.lock().get_mut(key).unwrap().playtime_mins = Some(6000);
    let field = &second.contributes.game_fields[1];
    let payload = json!({ "command": field.command, "args": { "gameKey": key } });
    manager.invoke_with_gesture(&second.id, "onCommand", payload, InvokeOptions::command()).unwrap();
    assert_eq!(remaining(&first.id), Some(json!(6000)));
    assert_eq!(remaining(&second.id), Some(json!(0)));
    let notifications = library.notifications.lock();
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0].0, second.id);
    assert!(notifications[0].1.message.contains("100 h 0 min"));
    drop(notifications);
    manager.supervisor().shutdown_all();
}

/// Registers, as a folder in development, an extension with `hook` and
/// `veto`, `optional` of them listed as optional, whose `onBeforeLaunch`
/// answers `answer`.
fn launch_hook(manager: &ExtManager, root: &std::path::Path, id: &str, optional: &str, answer: &str) {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = format!(
        "api = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n\
         [permissions.launch]\nhook = true\nveto = true\n[permissions.optional]\nlist = [\"{optional}\"]\n"
    );
    std::fs::write(dir.join("extension.toml"), manifest).unwrap();
    std::fs::write(dir.join("main.js"), format!("export function onBeforeLaunch() {{ return {answer}; }}\n")).unwrap();
    manager.register_dev(&dir).unwrap();
}

#[test]
fn an_optional_launch_permission_not_approved_does_not_act() {
    let dir = tempfile::tempdir().unwrap();
    let manager_in = |name: &str| {
        let mut cfg = SupervisorConfig::new(host_binary());
        cfg.sandboxed = false;
        cfg.tick = Duration::from_millis(20);
        ExtManager::with_secrets(dir.path().join(name), cfg, Arc::new(MockLibraryHost::new()), Arc::new(MemorySecretBackend::new()))
    };
    let manager = manager_in("root");
    let answer = r#"{ env: { MY_FLAG: "1" }, cancel: true, reason: "no" }"#;
    launch_hook(&manager, dir.path(), "a-veto-only", "launch.hook", answer);

    let out = manager.before_launch("steam:1145360");
    assert_eq!(out.ran.len(), 1, "{:?}", out.ran);
    assert!(out.env.is_empty(), "env without an approved hook: {:?}", out.env);
    assert_eq!(out.cancelled, Some(("a-veto-only".to_owned(), "no".to_owned())));

    manager.approve_optional("a-veto-only", "launch.hook").unwrap();
    let out = manager.before_launch("steam:1145360");
    assert_eq!(out.env.get("MY_FLAG").map(String::as_str), Some("1"));
    manager.supervisor().shutdown_all();

    let manager = manager_in("root2");
    launch_hook(&manager, dir.path(), "a-hook-only", "launch.veto", answer);
    let out = manager.before_launch("steam:1145360");
    assert_eq!(out.cancelled, None, "cancel without an approved veto");
    assert_eq!(out.env.get("MY_FLAG").map(String::as_str), Some("1"));

    manager.approve_optional("a-hook-only", "launch.veto").unwrap();
    assert!(manager.before_launch("steam:1145360").cancelled.is_some());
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
