//! Play time counted only while the game's window has the focus: a fake
//! desktop says which window has it, a fake spawner stands for the game.

use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use heronite_data::models::SessionsFile;
use heronite_data::{json_store, DataPaths};
use heronite_launch::procs::FakeProcs;
use heronite_launch::runtime::FakeSpawner;
use heronite_launch::steam::SteamLocator;
use heronite_launch::{
    Active, Command, FocusConfig, FocusProbe, LaunchEvent, LaunchPlan, LaunchRequest, Launcher, LauncherConfig, ProcessPlan, KEY_FOCUS_ONLY,
};

/// The fake spawner's first pid: the game.
const GAME: u32 = 40_001;
/// Another program with a window.
const BROWSER: u32 = 500;
const GRACE: Duration = Duration::from_millis(150);

/// A desktop whose focused window a test moves.
#[derive(Default)]
struct Desktop {
    /// `None`: the desktop cannot say.
    active: Mutex<Option<Active>>,
}

impl Desktop {
    fn focus(&self, pid: u32) {
        *self.active.lock().unwrap() = Some(Active::Pids(vec![pid]));
    }
}

impl FocusProbe for Desktop {
    fn active(&self) -> Option<Active> {
        self.active.lock().unwrap().clone()
    }
    fn windowed(&self) -> Option<Vec<u32>> {
        Some(vec![BROWSER, GAME])
    }
}

struct Rig {
    dir: tempfile::TempDir,
    paths: DataPaths,
    launcher: Launcher,
    rx: Receiver<LaunchEvent>,
    spawner: Arc<FakeSpawner>,
    procs: Arc<FakeProcs>,
    desktop: Arc<Desktop>,
}

fn launcher(dir: &std::path::Path, procs: Arc<FakeProcs>, desktop: Arc<Desktop>) -> (Launcher, Receiver<LaunchEvent>, Arc<FakeSpawner>) {
    let home = dir.join("home");
    let steam = SteamLocator {
        home: home.clone(),
        steam_path: home.join(".steam/steam"),
        system_roots: vec![],
        platform_roots: vec![home.join(".steam/steam")],
    };
    let cfg = LauncherConfig {
        poll_interval: Duration::from_millis(10),
        min_session_seconds: 0,
        focus: FocusConfig { poll: Duration::from_millis(10), grace: GRACE },
        ..Default::default()
    };
    let (tx, rx) = channel();
    let spawner = Arc::new(FakeSpawner::new());
    let launcher = Launcher::new(DataPaths::at(dir.join("heroic")), steam, spawner.clone(), procs, cfg, tx);
    launcher.set_focus_probe(desktop);
    (launcher, rx, spawner)
}

/// A launcher with the game running and focused. `focus_only`: the setting.
fn playing(focus_only: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("heroic"));
    if focus_only {
        json_store::update_value(&paths.global_config(), |doc| {
            *doc = serde_json::json!({ "defaultSettings": { KEY_FOCUS_ONLY: true } });
            Ok(())
        })
        .unwrap();
    }
    let procs = Arc::new(FakeProcs::new());
    procs.start(GAME, "game", None);
    procs.set_start_ticks(GAME, 777);
    procs.start(BROWSER, "browser", None);
    let desktop = Arc::new(Desktop::default());
    desktop.focus(GAME);
    let (launcher, rx, spawner) = launcher(dir.path(), procs.clone(), desktop.clone());
    let plan = ProcessPlan {
        command: Command { program: "/games/game".into(), args: Vec::new(), env: BTreeMap::new(), cwd: None },
        ..Default::default()
    };
    let req = LaunchRequest { app_name: "g".into(), runner: "sideload".into(), title: "G".into(), plan: LaunchPlan::Native(plan) };
    launcher.launch(req).unwrap();
    loop {
        if let LaunchEvent::Running { pid, .. } = next(&rx) {
            assert_eq!(pid, GAME);
            break;
        }
    }
    Rig { dir, paths, launcher, rx, spawner, procs, desktop }
}

fn next(rx: &Receiver<LaunchEvent>) -> LaunchEvent {
    rx.recv_timeout(Duration::from_secs(5)).expect("event")
}

fn exited(rx: &Receiver<LaunchEvent>) -> (Duration, Duration) {
    loop {
        if let LaunchEvent::Exited { elapsed, away, record, .. } = next(rx) {
            assert!(record.is_some());
            return (elapsed, away);
        }
    }
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[test]
fn time_in_the_background_is_not_play_time() {
    let r = playing(true);
    let started = Instant::now();
    sleep(200);
    // Another window takes the focus for well over a second.
    r.desktop.focus(BROWSER);
    sleep(1300);
    let (frozen, _) = r.launcher.played("g").unwrap();
    assert!(frozen < Duration::from_millis(800), "the clock stopped when the focus left: {frozen:?}");
    // Back in the game.
    r.desktop.focus(GAME);
    sleep(300);
    r.spawner.finish(0, 0);
    let (elapsed, away) = exited(&r.rx);
    let ran = started.elapsed();

    // Loose bounds: the looks at the focus come when the machine lets them.
    assert!(away >= Duration::from_millis(1000) && away < Duration::from_millis(1300 + 2000), "{away:?}");
    assert!(elapsed >= Duration::from_millis(300) && elapsed + away <= ran + Duration::from_secs(1), "{elapsed:?} + {away:?} of {ran:?}");
    let ts = json_store::read_value(&r.paths.timestamps()).unwrap();
    assert_eq!(ts["g"]["awaySeconds"], away.as_secs());
    assert_eq!(ts["g"]["totalPlayed"], 0);
    // The session's row holds the time played, between its real start and end.
    let doc: SessionsFile = json_store::read(&r.paths.sessions()).unwrap();
    let row = &doc.sessions["g"][0];
    assert!((row.elapsed_seconds.get() - elapsed.as_secs_f64()).abs() <= 1.0, "{} for {elapsed:?}", row.elapsed_seconds.get());
    let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap();
    assert!((at(&row.ended_at) - at(&row.started_at)).num_milliseconds() >= 1700, "{} to {}", row.started_at, row.ended_at);
}

#[test]
fn a_glance_at_another_window_and_a_desktop_that_cannot_say_count_as_play() {
    let r = playing(true);
    sleep(100);
    // Shorter than the grace period.
    r.desktop.focus(BROWSER);
    sleep(60);
    r.desktop.focus(GAME);
    sleep(60);
    // The desktop stops answering.
    *r.desktop.active.lock().unwrap() = None;
    sleep(300);
    // A window whose process is not the game's, while the game has none: unknown too.
    r.procs.exit(GAME);
    r.spawner.finish(0, 0);
    let (elapsed, away) = exited(&r.rx);
    assert_eq!(away, Duration::ZERO);
    assert!(elapsed >= Duration::from_millis(500), "{elapsed:?}");
    assert!(json_store::read_value(&r.paths.timestamps()).unwrap()["g"].get("awaySeconds").is_none());
}

#[test]
fn with_the_setting_off_the_whole_session_is_play_time() {
    let r = playing(false);
    r.desktop.focus(BROWSER);
    sleep(500);
    r.spawner.finish(0, 0);
    let (elapsed, away) = exited(&r.rx);
    assert_eq!(away, Duration::ZERO);
    assert!(elapsed >= Duration::from_millis(500), "{elapsed:?}");
    assert!(json_store::read_value(&r.paths.timestamps()).unwrap()["g"].get("awaySeconds").is_none());
}

#[test]
fn a_session_picked_up_by_the_next_run_keeps_its_time_in_the_background() {
    let r = playing(true);
    r.desktop.focus(BROWSER);
    sleep(1400);
    // The app quits with the game in the background, and starts again.
    r.launcher.checkpoint_all();
    let running = json_store::read_value(&r.paths.local_library().join("running.json")).unwrap();
    let saved = running["sessions"]["g"]["awayMs"].as_u64().unwrap();
    assert!(saved >= 1000, "{saved}");
    assert!(json_store::read_value(&r.paths.timestamps()).unwrap()["g"]["awaySeconds"].as_u64().unwrap() >= 1);

    r.desktop.focus(GAME);
    let (again, rx, _) = launcher(r.dir.path(), r.procs.clone(), r.desktop.clone());
    assert_eq!(again.adopt(&mut |_| {}), 1);
    sleep(200);
    r.procs.exit(GAME);
    let (elapsed, away) = exited(&rx);
    // What was left out before is left out still, once.
    assert!(away >= Duration::from_millis(saved) && away < Duration::from_millis(saved + 400), "{away:?} after {saved} ms");
    assert!(elapsed >= Duration::from_millis(150), "{elapsed:?}");
    assert_eq!(json_store::read_value(&r.paths.timestamps()).unwrap()["g"]["awaySeconds"], away.as_secs());
}
