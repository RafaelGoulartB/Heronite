//! Launcher runtime tests. Nothing here starts a game: plans point at a fake
//! spawner, or at harmless shell commands (`sh` on Unix, `cmd` on Windows).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_data::models::SessionsFile;
use heronite_data::{json_store, DataPaths};
use heronite_launch::gpu::preference::{FakeRegistry, Preference};
use heronite_launch::net::FakeNet;
use heronite_launch::plan::SteamExtras;
use heronite_launch::plan::{CloudSaves, CompanionPlan, Handoff, PrepSpec};
use heronite_launch::playtime_watch::SteamWaitConfig;
use heronite_launch::prepare::CloudSync;
use heronite_launch::probe::{FakeProbe, SystemProbe};
use heronite_launch::procs::{FakeProcs, Procs, SystemProcs};
use heronite_launch::runtime::{FakeSpawner, PrepServices, ProcessHandle, Spawner};
use heronite_launch::steam::SteamLocator;
use heronite_launch::StopOptions;
use heronite_launch::{
    Command, HandoffConfig, LaunchError, LaunchEvent, LaunchPlan, LaunchRequest, Launcher, LauncherConfig, ProcessPlan, StopSpec,
    SystemSpawner,
};

fn fast_cfg() -> LauncherConfig {
    LauncherConfig {
        poll_interval: Duration::from_millis(10),
        kill_grace: Duration::from_millis(400),
        min_session_seconds: 0,
        steam: SteamWaitConfig {
            start_timeout: Duration::from_millis(600),
            poll_interval: Duration::from_millis(10),
            resolve_interval: Duration::from_millis(20),
            delivery_check: Duration::from_millis(50),
            cold_start_grace: Duration::ZERO,
        },
        record: true,
        handoff: HandoffConfig {
            // From the spawn, through the preparation steps, to the fake
            // launcher's exit: a busy runner can take more than half a second,
            // and then the game it handed on is not followed at all.
            soon: Duration::from_secs(10),
            wait: Duration::from_millis(400),
            package_wait: Duration::from_secs(2),
            gone: Duration::from_millis(60),
            ..Default::default()
        },
        focus: Default::default(),
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    launcher: Launcher,
    rx: Receiver<LaunchEvent>,
    spawner: Arc<FakeSpawner>,
    procs: Arc<FakeProcs>,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("heroic"));
    let home = dir.path().join("home");
    let steam = SteamLocator {
        home: home.clone(),
        steam_path: home.join(".steam/steam"),
        system_roots: vec![],
        platform_roots: vec![home.join(".steam/steam")],
    };
    let (tx, rx) = channel();
    let spawner = Arc::new(FakeSpawner::new());
    let procs = Arc::new(FakeProcs::new());
    let launcher = Launcher::new(paths.clone(), steam, spawner.clone(), procs.clone(), fast_cfg(), tx);
    Rig { _dir: dir, paths, launcher, rx, spawner, procs }
}

fn process_plan(program: &str, args: &[&str]) -> ProcessPlan {
    ProcessPlan {
        command: Command { program: program.into(), args: args.iter().map(|s| s.to_string()).collect(), env: BTreeMap::new(), cwd: None },
        ..Default::default()
    }
}

/// A plan running `unix` through `sh -c` on Unix, `windows` through
/// `cmd /C` on Windows: the same program on both, with tools each has.
fn shell_plan(unix: &str, windows: &str) -> ProcessPlan {
    if cfg!(windows) {
        process_plan("cmd", &["/C", windows])
    } else {
        process_plan("sh", &["-c", unix])
    }
}

/// A plan that waits about `secs` seconds (`ping` waits a second per echo).
fn sleep_plan(secs: u32) -> ProcessPlan {
    if cfg!(windows) {
        process_plan("ping", &["-n", &(secs + 1).to_string(), "127.0.0.1"])
    } else {
        process_plan("sleep", &[&secs.to_string()])
    }
}

fn request(app: &str, plan: LaunchPlan) -> LaunchRequest {
    LaunchRequest { app_name: app.into(), runner: "sideload".into(), title: format!("{app} title"), plan }
}

/// The next event, past the preparation steps (tested on their own).
fn next(rx: &Receiver<LaunchEvent>) -> LaunchEvent {
    next_within(rx, Duration::from_secs(5))
}

fn next_within(rx: &Receiver<LaunchEvent>, wait: Duration) -> LaunchEvent {
    loop {
        match rx.recv_timeout(wait).expect("event") {
            LaunchEvent::Preparing { .. } => continue,
            ev => return ev,
        }
    }
}

/// The end of a game whose programs may be handing their work over: its
/// end waits up to 5 s for them first (see the runtime's `HANDOVER_TAKES`).
fn next_after_handovers(rx: &Receiver<LaunchEvent>) -> LaunchEvent {
    next_within(rx, Duration::from_secs(20))
}

/// The next event, whatever it is.
fn next_any(rx: &Receiver<LaunchEvent>) -> LaunchEvent {
    rx.recv_timeout(Duration::from_secs(5)).expect("event")
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn full_lifecycle_records_everything_like_heronite() {
    let r = rig();
    let plan = LaunchPlan::Native(process_plan("/games/run.sh", &["--fast"]));
    r.launcher.launch(request("g1", plan.clone())).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "g1".into() });
    let LaunchEvent::Running { pid, .. } = next(&r.rx) else { panic!() };
    assert_eq!(r.launcher.pid_of("g1"), Some(pid));
    assert!(r.launcher.is_running("g1"));
    assert_eq!(r.spawner.spawned()[0].program, "/games/run.sh");

    // One game per app name.
    assert_eq!(r.launcher.launch(request("g1", plan)).unwrap_err(), LaunchError::AlreadyRunning);

    // firstPlayed is written as soon as the process exists.
    let ts: serde_json::Value = json_store::read_value(&r.paths.timestamps()).unwrap();
    assert!(ts["g1"]["firstPlayed"].as_str().unwrap().ends_with('Z'));

    std::thread::sleep(Duration::from_millis(120));
    r.spawner.finish(0, 0);
    let LaunchEvent::Exited { app_name, elapsed, exit, stopped, record, .. } = next(&r.rx) else { panic!() };
    assert_eq!(app_name, "g1");
    assert!(elapsed >= Duration::from_millis(100));
    assert_eq!(exit.unwrap().code, Some(0));
    assert!(!stopped);
    let record = record.unwrap();
    assert!(record.session_recorded);
    assert!(!r.launcher.is_running("g1"));

    let sessions: SessionsFile = json_store::read(&r.paths.sessions()).unwrap();
    let s = &sessions.sessions["g1"][0];
    assert_eq!(s.source, "heroic");
    assert!(s.started_at.ends_with('Z') && s.started_at.len() == 24, "{}", s.started_at);
    let ts: serde_json::Value = json_store::read_value(&r.paths.timestamps()).unwrap();
    assert_eq!(ts["g1"]["totalPlayed"], 0);
    assert!(ts["g1"]["lastPlayed"].is_string());
    let cfg: serde_json::Value = json_store::read_value(&r.paths.store_config()).unwrap();
    assert_eq!(cfg["games"]["recent"][0], serde_json::json!({"appName": "g1", "title": "g1 title"}));

    // The slot is free again.
    r.launcher.launch(request("g1", LaunchPlan::Native(process_plan("/games/run.sh", &[])))).unwrap();
}

#[test]
fn a_game_another_launcher_hands_to_its_open_window_is_followed() {
    let r = rig();
    let mut plan = process_plan("lutris", &["lutris:rungameid/12"]);
    plan.handoff = Some(Handoff { prefix: Some("/pfx".into()), folder: Some("/games/celeste".into()), ..Default::default() });
    r.launcher.launch(request("lutris_12", LaunchPlan::Native(plan.clone()))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "lutris_12".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    // Lutris passes the request on and exits; the game shows up a bit later.
    r.spawner.finish(0, 0);
    std::thread::sleep(Duration::from_millis(100));
    assert!(r.launcher.is_running("lutris_12"));
    r.procs.start(900, "Celeste.exe", None);
    r.procs.set_game_pids(&[900]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(r.launcher.is_running("lutris_12"), "the game is followed past the wait for it");
    r.procs.exit(900);
    let LaunchEvent::Exited { elapsed, .. } = next(&r.rx) else { panic!() };
    assert!(elapsed >= Duration::from_millis(600));

    // A game that never shows up: the session ends after the wait, which is
    // not play time. Lutris may have run the game itself, briefly: no warning.
    r.launcher.launch(request("lutris_12", LaunchPlan::Native(plan.clone()))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "lutris_12".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    let asked = Instant::now();
    r.spawner.finish(1, 0);
    let ev = next(&r.rx);
    let LaunchEvent::Exited { elapsed, .. } = ev else { panic!("{ev:?}") };
    assert!(asked.elapsed() >= Duration::from_millis(400), "waited for the game");
    assert!(elapsed < Duration::from_millis(400), "{elapsed:?}");

    // The launcher failed: nothing is waited for (no made-up play time), not
    // even a game that is there. A game following a failed launcher would keep
    // the session going, which a time limit would only guess at.
    r.launcher.launch(request("lutris_12", LaunchPlan::Native(plan))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "lutris_12".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.procs.start(902, "Celeste.exe", None);
    r.procs.set_game_pids(&[902]);
    r.spawner.finish(2, 1);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(!r.launcher.is_running("lutris_12"));
}

/// `explorer.exe` starting a Store game exits with 1 whatever happened.
#[test]
fn a_hand_off_whose_exit_code_says_nothing_is_followed() {
    let r = rig();
    let mut plan = process_plan("explorer.exe", &[r"shell:AppsFolder\Studio.Game_abc!Game"]);
    plan.handoff = Some(Handoff { folder: Some("/games/xbox".into()), exit_ignored: true, ..Default::default() });
    r.launcher.launch(request("xbox_game", LaunchPlan::Native(plan))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "xbox_game".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.spawner.finish(0, 1);
    r.procs.start(901, "Game.exe", None);
    r.procs.set_game_pids(&[901]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(r.launcher.is_running("xbox_game"), "followed past the wait for it");
    r.procs.exit(901);
    let LaunchEvent::Exited { elapsed, exit, .. } = next(&r.rx) else { panic!() };
    assert!(elapsed >= Duration::from_millis(500));
    assert_eq!(exit.unwrap().code, Some(0), "not a failed launch");
}

/// A Store game is found by the package its programs run from, wherever
/// they are (a GDK game's folder is a link to another one), and has longer
/// to show up than other games handed on.
#[test]
fn a_store_game_is_followed_by_its_package() {
    let r = rig();
    let mut plan = process_plan("explorer.exe", &[r"shell:AppsFolder\Studio.Game_abc!Game"]);
    plan.handoff = Some(Handoff {
        folder: Some("/games/xbox".into()),
        package: Some("Studio.Game_abc".into()),
        exit_ignored: true,
        ..Default::default()
    });
    r.launcher.launch(request("xbox_game", LaunchPlan::Native(plan.clone()))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "xbox_game".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.spawner.finish(0, 1);
    std::thread::sleep(Duration::from_millis(600));
    assert!(r.launcher.is_running("xbox_game"), "still waiting past the wait for other games");
    r.procs.start(903, "Game-Win64-Shipping.exe", None);
    r.procs.set_package_pids("Studio.Game_abc", &[903]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(r.launcher.is_running("xbox_game"));
    r.procs.exit(903);
    let LaunchEvent::Exited { elapsed, exit, .. } = next(&r.rx) else { panic!("no warning expected") };
    assert!(elapsed >= Duration::from_millis(900), "{elapsed:?}");
    assert_eq!(exit.unwrap().code, Some(0));

    // Another package's programs are not the game's.
    r.launcher.launch(request("xbox_game", LaunchPlan::Native(plan))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "xbox_game".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.procs.start(904, "Other.exe", None);
    r.procs.set_package_pids("Studio.Other_abc", &[904]);
    r.spawner.finish(1, 1);
    // The command only asked Windows: the game was lost, and the user is told.
    let LaunchEvent::Status { message, warning: true, .. } = next(&r.rx) else { panic!("no warning") };
    assert!(message.contains("xbox_game title"), "{message}");
    let LaunchEvent::Exited { elapsed, .. } = next(&r.rx) else { panic!() };
    assert!(elapsed < Duration::from_secs(2), "the wait is not play time: {elapsed:?}");
}

/// Stopped before the game showed up: nothing was lost, no warning, and the
/// wait is not play time.
#[test]
fn a_stop_while_waiting_for_a_handed_on_game_is_not_a_lost_game() {
    let r = rig();
    let mut plan = process_plan("explorer.exe", &[r"shell:AppsFolder\Studio.Game_abc!Game"]);
    plan.handoff = Some(Handoff { package: Some("Studio.Game_abc".into()), exit_ignored: true, ..Default::default() });
    r.launcher.launch(request("xbox_game", LaunchPlan::Native(plan))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "xbox_game".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.spawner.finish(0, 1);
    std::thread::sleep(Duration::from_millis(500));
    r.launcher.stop("xbox_game");
    let ev = next(&r.rx);
    let LaunchEvent::Exited { elapsed, stopped, .. } = ev else { panic!("{ev:?}") };
    assert!(stopped);
    assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
}

#[test]
fn refuses_unavailable_plans_and_reports_spawn_errors() {
    let r = rig();
    let err = r.launcher.launch(request("g", LaunchPlan::Unavailable("nope".into()))).unwrap_err();
    assert_eq!(err, LaunchError::Unavailable("nope".into()));
    assert!(!r.launcher.is_running("g"));

    r.spawner.fail_next_spawn("boom");
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/x", &[])))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let LaunchEvent::Error { message, .. } = next(&r.rx) else { panic!() };
    assert!(message.contains("boom"));
    assert!(!r.launcher.is_running("g"));
    assert!(!r.paths.timestamps().exists(), "a game that never started leaves no trace");
}

#[test]
fn stop_terminates_the_tree_and_runs_stop_commands() {
    let r = rig();
    let mut p = process_plan("/emu/pcsx2", &[]);
    p.stop = StopSpec {
        kill_patterns: vec!["pcsx2".into(), "ab".into()],
        commands: vec![Command { program: "/w/wineserver".into(), args: vec!["-k".into()], ..Default::default() }],
    };
    r.launcher.launch(request("g", LaunchPlan::Native(p))).unwrap();
    next(&r.rx);
    next(&r.rx);
    assert!(r.launcher.stop("g"));
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(r.spawner.handle(0).unwrap().lock().unwrap().terminated);
    wait_until("stop commands", || r.spawner.spawned().len() == 2);
    assert_eq!(r.spawner.spawned()[1].program, "/w/wineserver");
    assert_eq!(r.spawner.patterns(), ["pcsx2"], "patterns shorter than 3 chars are never used");
    assert!(!r.launcher.stop("g"), "nothing left to stop");
}

#[test]
fn force_clear_forgets_the_game_without_killing_it() {
    let r = rig();
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/x", &[])))).unwrap();
    next(&r.rx);
    next(&r.rx);
    assert!(r.launcher.force_clear("g"));
    let LaunchEvent::Exited { exit, record, .. } = next(&r.rx) else { panic!() };
    assert_eq!(exit, None);
    assert!(record.is_some(), "Heroic still records the time played so far");
    let h = r.spawner.handle(0).unwrap();
    let h = h.lock().unwrap();
    assert!(!h.terminated && !h.killed);
    assert!(!r.launcher.is_running("g"));

    // And without recording.
    drop(h);
    let r2 = rig();
    r2.launcher.launch(request("g", LaunchPlan::Native(process_plan("/x", &[])))).unwrap();
    next(&r2.rx);
    next(&r2.rx);
    r2.launcher.force_clear_with("g", false);
    let LaunchEvent::Exited { record, .. } = next(&r2.rx) else { panic!() };
    assert!(record.is_none());
    assert!(!r2.paths.sessions().exists());
}

fn write_steam_log(r: &Rig, text: &str) -> std::path::PathBuf {
    let log = r._dir.path().join("home/.steam/steam/logs/console_log.txt");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, text).unwrap();
    log
}

#[test]
fn steam_games_are_found_through_the_log_and_followed_until_exit() {
    let r = rig();
    let log = write_steam_log(&r, "");
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    wait_until("uri opened", || r.spawner.uris() == ["steam://rungameid/400"]);
    assert!(r.spawner.spawned().is_empty(), "Steam games are not child processes");

    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 \"x\" ProcID 7777\n").unwrap();
    let LaunchEvent::Running { pid, .. } = next(&r.rx) else { panic!() };
    assert_eq!(pid, 7777);
    assert!(r.launcher.is_running("steam_400"));
    std::thread::sleep(Duration::from_millis(100));
    r.procs.exit(7777);
    let LaunchEvent::Exited { record, .. } = next(&r.rx) else { panic!() };
    assert!(record.unwrap().session_recorded);
    let ts: serde_json::Value = json_store::read_value(&r.paths.timestamps()).unwrap();
    assert!(ts["steam_400"]["firstPlayed"].is_string());
}

/// Scripts and programs alongside a Steam game (Windows'
/// `heronite_launch::steam_extras`), using only fixture Steam roots.
#[test]
fn steam_extras_run_around_the_game_steam_starts() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("heroic"));
    let home = dir.path().join("home");
    let steam_path = home.join(".steam/steam");
    let steam =
        SteamLocator { home: home.clone(), steam_path: steam_path.clone(), system_roots: vec![], platform_roots: vec![steam_path.clone()] };
    let (tx, rx) = channel();
    let (spawner, procs) = (Arc::new(FakeSpawner::new()), Arc::new(FakeProcs::new()));
    let launcher = Launcher::new(paths.clone(), steam, spawner.clone(), procs.clone(), fast_cfg(), tx);
    let r = Rig { _dir: dir, paths, launcher, rx, spawner, procs };
    let log = write_steam_log(&r, "");
    let file = |name: &str| {
        let path = r._dir.path().join(name);
        fs::write(&path, "").unwrap();
        path.to_string_lossy().into_owned()
    };
    let (before, after, trainer) = (file("before.bat"), file("after.bat"), file("trainer.exe"));
    let extras = SteamExtras {
        before_script: Some(script(&before, "before")),
        after_script: Some(script(&after, "after")),
        companions: vec![CompanionPlan {
            path: trainer.clone(),
            command: Command { program: trainer.clone(), ..Default::default() },
            delay: Duration::ZERO,
            ..Default::default()
        }],
    };
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    // The script runs first; Steam is asked only once it is done.
    wait_until("script before", || r.spawner.spawned().len() == 1);
    assert_eq!(r.spawner.spawned()[0].program, before);
    std::thread::sleep(Duration::from_millis(50));
    assert!(r.spawner.uris().is_empty());
    r.spawner.finish(0, 0);
    wait_until("uri opened", || r.spawner.uris() == ["steam://rungameid/400"]);

    // The trainer starts once Steam's log shows the game, and closes with it.
    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("trainer", || r.spawner.spawned().len() == 2);
    assert_eq!(r.spawner.spawned()[1].program, trainer);
    r.procs.exit(7777);
    wait_until("script after", || r.spawner.spawned().len() == 3);
    assert!(r.spawner.handle(1).unwrap().lock().unwrap().terminated, "the trainer closed with the game");
    assert_eq!(r.spawner.spawned()[2].program, after);
    r.spawner.finish(2, 0);
    let LaunchEvent::Exited { record, .. } = next(&r.rx) else { panic!() };
    assert!(record.unwrap().session_recorded);
}

#[test]
fn steam_stop_only_ends_tracking_unless_asked_to_kill() {
    let r = rig();
    let log = write_steam_log(&r, "");
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    next(&r.rx);
    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
    next(&r.rx);
    assert!(r.launcher.stop("steam_400"));
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(r.procs.signals().is_empty(), "the game keeps running");

    let r = rig();
    let log = write_steam_log(&r, "");
    r.launcher
        .launch(request("steam_400", LaunchPlan::SteamUri { app_id: "400".into(), uri: "u".into(), extras: Default::default() }))
        .unwrap();
    next(&r.rx);
    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
    next(&r.rx);
    r.launcher.stop_with("steam_400", StopOptions { kill_steam_processes: true });
    next(&r.rx);
    assert!(r.procs.signals().iter().any(|(pid, _)| *pid == 7777));
}

/// Plays `steam_400` to its end. `steam_open_before`: Steam's pid file names
/// a live process before the launch (else Steam "starts" with the game).
/// Returns the URIs opened.
fn play_steam_game(close_after: bool, steam_open_before: bool) -> Vec<String> {
    let r = rig();
    let log = write_steam_log(&r, "");
    json_store::write(&r.paths.global_config(), &serde_json::json!({"defaultSettings": {"heroniteCloseSteamAfterGame": close_after}}))
        .unwrap();
    let steam_running = || {
        fs::write(r._dir.path().join("home/.steam/steam.pid"), "5000\n").unwrap();
        r.procs.start(5000, if cfg!(windows) { "steam.exe" } else { "steam" }, None);
    };
    if steam_open_before {
        steam_running();
    }
    r.launcher
        .launch(request("steam_400", LaunchPlan::SteamUri { app_id: "400".into(), uri: "u".into(), extras: Default::default() }))
        .unwrap();
    next(&r.rx);
    wait_until("uri opened", || r.spawner.uris() == ["u"]);
    steam_running();
    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.procs.exit(7777);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    // Steam is closed right after the session ends, on the same thread, once
    // a look at the computer's processes finds no game it still runs: on a
    // busy computer that look can take longer than a fixed wait. Whether it
    // stays open can only be waited for.
    if close_after && !steam_open_before {
        wait_until("Steam asked to exit", || r.spawner.uris().len() > 1);
    } else {
        std::thread::sleep(Duration::from_millis(100));
    }
    r.spawner.uris()
}

/// The desktop can fail to hand `steam://` to Steam (a broken handler) while
/// xdg-open looks fine: a running Steam that logged nothing of the URI gets
/// it again, straight from its client.
// Windows has no other way to ask Steam, so it does not ask again.
#[cfg(unix)]
#[test]
fn steam_that_did_not_get_the_uri_is_asked_directly() {
    let r = rig();
    let log = write_steam_log(&r, "");
    fs::write(r._dir.path().join("home/.steam/steam.pid"), "5000\n").unwrap();
    r.procs.start(5000, if cfg!(windows) { "steam.exe" } else { "steam" }, None);
    let uri = "steam://rungameid/400";
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: uri.into(), extras: Default::default() };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    next(&r.rx);
    wait_until("asked through the desktop", || r.spawner.uris() == [uri]);
    wait_until("asked through the Steam client", || r.spawner.steam_uris() == [uri]);
    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(r.spawner.steam_uris(), [uri], "asked again once");
    r.procs.exit(7777);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn steam_opened_for_a_game_is_closed_after_it_only_when_asked() {
    assert_eq!(play_steam_game(true, false), ["u", "steam://exit"]);
    assert_eq!(play_steam_game(false, false), ["u"], "the setting is off");
    assert_eq!(play_steam_game(true, true), ["u"], "Steam was already open");
}

#[test]
fn steam_starts_silently_by_default_only_when_heronite_opens_it() {
    let run = |setting: Option<bool>,
               steam_open_before: bool|
     -> (Vec<String>, Vec<String>, Vec<Option<std::path::PathBuf>>, Vec<String>, std::path::PathBuf) {
        let r = rig();
        let log = write_steam_log(&r, "");
        let expected_root = r._dir.path().join("home/.steam/steam");
        if let Some(on) = setting {
            json_store::write(&r.paths.global_config(), &serde_json::json!({"defaultSettings": {"heroniteStartSteamSilent": on}})).unwrap();
        }
        if steam_open_before {
            fs::write(r._dir.path().join("home/.steam/steam.pid"), "5000\n").unwrap();
            r.procs.start(5000, if cfg!(windows) { "steam.exe" } else { "steam" }, None);
        }
        let uri = "steam://rungameid/400";
        let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: uri.into(), extras: Default::default() };
        r.launcher.launch(request("steam_400", plan)).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
        wait_until("uri opened", || r.spawner.uris() == [uri]);
        // Wait past `delivery_check` (150ms in `fast_cfg`) before the game
        // appears to confirm a silent launch does not re-invoke non-silent `open_with_steam`.
        std::thread::sleep(Duration::from_millis(200));
        r.procs.start(7777, "reaper", None);
        fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
        r.procs.exit(7777);
        assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
        (r.spawner.uris(), r.spawner.silent_steam_uris(), r.spawner.silent_steam_roots(), r.spawner.steam_uris(), expected_root)
    };

    // Default (missing setting) and Steam closed -> silent, with Steam root, no non-silent retry.
    let (uris, silent, roots, steam_uris, expected_root) = run(None, false);
    assert_eq!(uris, ["steam://rungameid/400"]);
    assert_eq!(silent, ["steam://rungameid/400"]);
    assert_eq!(roots, [Some(expected_root)]);
    assert!(steam_uris.is_empty(), "silent launch must not trigger non-silent delivery retry");

    // Explicitly disabled and Steam closed -> regular open_uri.
    let (uris, silent, roots, _, _) = run(Some(false), false);
    assert_eq!(uris, ["steam://rungameid/400"]);
    assert!(silent.is_empty());
    assert!(roots.is_empty());

    // Default (on) but Steam already running -> regular open_uri.
    let (uris, silent, roots, _, _) = run(None, true);
    assert_eq!(uris, ["steam://rungameid/400"]);
    assert!(silent.is_empty());
    assert!(roots.is_empty());
}

#[test]
fn steam_that_never_starts_the_game_is_an_error_without_recording() {
    let r = rig();
    write_steam_log(&r, "");
    r.launcher
        .launch(request("steam_400", LaunchPlan::SteamUri { app_id: "400".into(), uri: "u".into(), extras: Default::default() }))
        .unwrap();
    next(&r.rx);
    let LaunchEvent::Error { message, .. } = next(&r.rx) else { panic!() };
    assert!(message.contains("did not start"));
    assert!(!r.paths.sessions().exists());
    assert!(!r.launcher.is_running("steam_400"));

    r.spawner.fail_next_uri("xdg-open missing");
    r.launcher
        .launch(request("steam_400", LaunchPlan::SteamUri { app_id: "400".into(), uri: "u".into(), extras: Default::default() }))
        .unwrap();
    next(&r.rx);
    let LaunchEvent::Error { message, .. } = next(&r.rx) else { panic!() };
    assert!(message.contains("xdg-open missing"));
}

#[test]
fn steam_waits_past_start_timeout_while_preparing_or_updating() {
    let r = rig();
    let console = write_steam_log(&r, "");
    let content = r._dir.path().join("home/.steam/steam/logs/content_log.txt");
    fs::write(&content, "").unwrap();
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    wait_until("uri opened", || r.spawner.uris() == ["steam://rungameid/400"]);

    // Steam starts a shader/runtime depot update that takes longer than `start_timeout` (600ms).
    fs::OpenOptions::new()
        .append(true)
        .open(&console)
        .unwrap()
        .write_all(b"[t] GameAction [AppID 400, ActionID 1] : LaunchApp changed task to DownloadingDepots with \"\"\n")
        .unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&content)
        .unwrap()
        .write_all(b"[t] AppID 400 state changed : Update Required,Fully Installed,Update Queued,Update Running,\n")
        .unwrap();
    std::thread::sleep(Duration::from_millis(850));

    // Update finishes and Steam launches the game.
    fs::OpenOptions::new()
        .append(true)
        .open(&content)
        .unwrap()
        .write_all(
            b"[t] AppID 400 state changed : Fully Installed,\n\
              [t] AppID 400 scheduler finished : removed from schedule (result No Error, state 0xc)\n",
        )
        .unwrap();
    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&console).unwrap().write_all(b"Game process added : AppID 400 \"x\" ProcID 7777\n").unwrap();
    let LaunchEvent::Running { pid, .. } = next(&r.rx) else { panic!("expected Running after update finished") };
    assert_eq!(pid, 7777);
    r.procs.exit(7777);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn steam_times_out_if_launch_stalls_after_update_finishes() {
    let r = rig();
    let console = write_steam_log(&r, "");
    let content = r._dir.path().join("home/.steam/steam/logs/content_log.txt");
    fs::write(&content, "").unwrap();
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    wait_until("uri opened", || r.spawner.uris() == ["steam://rungameid/400"]);

    fs::OpenOptions::new()
        .append(true)
        .open(&console)
        .unwrap()
        .write_all(b"[t] GameAction [AppID 400, ActionID 1] : LaunchApp changed task to DownloadingDepots with \"\"\n")
        .unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&content)
        .unwrap()
        .write_all(b"[t] AppID 400 state changed : Update Required,Fully Installed,Update Queued,Update Running,\n")
        .unwrap();
    std::thread::sleep(Duration::from_millis(200));

    // Update finishes, but Steam drops the launch and never starts the game.
    fs::OpenOptions::new()
        .append(true)
        .open(&content)
        .unwrap()
        .write_all(
            b"[t] AppID 400 state changed : Fully Installed,\n\
              [t] AppID 400 scheduler finished : removed from schedule (result No Error, state 0xc)\n",
        )
        .unwrap();
    let LaunchEvent::Error { message, .. } = next(&r.rx) else { panic!("expected timeout Error after stalled update") };
    assert!(message.contains("did not start"), "{message}");
    assert!(!r.launcher.is_running("steam_400"));
}

#[test]
fn steam_waits_while_appmanifest_reports_active_update() {
    let r = rig();
    let console = write_steam_log(&r, "");
    fs::write(r._dir.path().join("home/.steam/steam.pid"), "5000\n").unwrap();
    r.procs.start(5000, if cfg!(windows) { "steam.exe" } else { "steam" }, None);
    let manifest = r._dir.path().join("home/.steam/steam/steamapps/appmanifest_400.acf");
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(&manifest, "\"AppState\" { \"appid\" \"400\" \"name\" \"Portal\" \"StateFlags\" \"1048836\" }\n").unwrap();
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    wait_until("uri opened", || r.spawner.uris() == ["steam://rungameid/400"]);

    std::thread::sleep(Duration::from_millis(850));
    fs::write(&manifest, "\"AppState\" { \"appid\" \"400\" \"name\" \"Portal\" \"StateFlags\" \"4\" }\n").unwrap();
    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&console).unwrap().write_all(b"Game process added : AppID 400 \"x\" ProcID 7777\n").unwrap();
    let LaunchEvent::Running { pid, .. } = next(&r.rx) else { panic!("expected Running after manifest update finished") };
    assert_eq!(pid, 7777);
    r.procs.exit(7777);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn stale_updating_appmanifest_still_times_out_when_steam_never_starts() {
    let r = rig();
    write_steam_log(&r, "");
    let manifest = r._dir.path().join("home/.steam/steam/steamapps/appmanifest_400.acf");
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(&manifest, "\"AppState\" { \"appid\" \"400\" \"name\" \"Portal\" \"StateFlags\" \"1048836\" }\n").unwrap();
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let LaunchEvent::Error { message, .. } = next(&r.rx) else { panic!("expected timeout Error on stale manifest without Steam") };
    assert!(message.contains("did not start"), "{message}");
}

// ---------------------------------------------------------------------------
// Real (harmless) processes
// ---------------------------------------------------------------------------

fn real_rig() -> (tempfile::TempDir, DataPaths, Launcher, Receiver<LaunchEvent>) {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("heroic"));
    let steam = SteamLocator {
        home: dir.path().join("home"),
        steam_path: dir.path().join("home/.steam/steam"),
        system_roots: vec![],
        platform_roots: vec![dir.path().join("home/.steam/steam")],
    };
    let (tx, rx) = channel();
    let procs: Arc<dyn Procs> = Arc::new(SystemProcs);
    let launcher = Launcher::new(paths.clone(), steam, Arc::new(SystemSpawner::new(procs.clone())), procs, fast_cfg(), tx);
    (dir, paths, launcher, rx)
}

#[test]
fn real_process_exit_code_log_and_playtime() {
    let (_d, paths, launcher, rx) = real_rig();
    let plan = LaunchPlan::Native(shell_plan(
        "echo hello from the game; echo oops >&2; exit 3",
        "echo hello from the game& echo oops 1>&2& exit 3",
    ));
    launcher.launch(request("g", plan)).unwrap();
    next(&rx);
    next(&rx);
    let LaunchEvent::Exited { exit, record, .. } = next(&rx) else { panic!() };
    assert_eq!(exit.unwrap().code, Some(3));
    assert!(record.is_none(), "dying at once with an error is a failed launch, not playtime");
    // Heroic's layout: <logs>/games/<app>_<runner>/launch.log.
    let log = fs::read_to_string(paths.root.join("logs/games/g_sideload/launch.log")).unwrap();
    assert!(log.contains("hello from the game") && log.contains("oops"), "{log}");
    assert!(log.contains("Launching \"g title\" (sideload)"), "{log}");
    assert!(log.contains("Game Output:") && log.contains("exited with code 3"), "{log}");
}

#[test]
fn real_process_is_not_done_while_a_child_holds_its_output() {
    // Heroic waits for the output pipe to close, so a launcher script that
    // backgrounds the real game keeps the session open (on Windows the job
    // object holds it open while the child lives).
    let (_d, _paths, launcher, rx) = real_rig();
    let plan = LaunchPlan::Native(shell_plan("sleep 1 & echo started", "start /B ping -n 2 127.0.0.1 >nul& echo started"));
    let t = Instant::now();
    launcher.launch(request("g", plan)).unwrap();
    next(&rx);
    next(&rx);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    assert!(t.elapsed() >= Duration::from_millis(900), "{:?}", t.elapsed());
}

/// A script (not executable yet, as a picked file often is) that appends its
/// name and `HEROIC_GAME_SCRIPT_TYPE` to `out`.
#[cfg(unix)]
fn write_script(dir: &std::path::Path, name: &str, out: &std::path::Path) -> String {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\necho \"{name} $HEROIC_GAME_SCRIPT_TYPE\" >> '{}'\n", out.display())).unwrap();
    path.to_string_lossy().into_owned()
}

fn script(program: &str, kind: &str) -> Command {
    let env = BTreeMap::from([("HEROIC_GAME_SCRIPT_TYPE".to_string(), kind.to_string())]);
    Command { program: program.into(), env, ..Default::default() }
}

// Real `sh` processes: Linux only.
#[cfg(unix)]
#[test]
fn real_scripts_run_before_and_after_the_game() {
    let (d, paths, launcher, rx) = real_rig();
    let out = d.path().join("order.txt");
    let mut plan = process_plan("sh", &["-c", &format!("echo game >> '{}'", out.display())]);
    plan.before_script = Some(script(&write_script(d.path(), "before.sh", &out), "before"));
    plan.after_script = Some(script(&write_script(d.path(), "after.sh", &out), "after"));
    launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    assert_eq!(status_of(next_any(&rx)), ("Running the script before launch...".to_string(), false));
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    let LaunchEvent::Exited { record, .. } = next(&rx) else { panic!() };
    assert!(record.is_some());
    assert_eq!(fs::read_to_string(&out).unwrap(), "before.sh before\ngame\nafter.sh after\n");
    let log = fs::read_to_string(paths.root.join("logs/games/g_sideload/launch.log")).unwrap();
    assert!(log.contains("before.sh"), "{log}");
}

#[test]
fn real_a_missing_script_is_reported_and_the_game_still_runs() {
    let (d, _paths, launcher, rx) = real_rig();
    let mut plan = shell_plan("true", "exit 0");
    plan.before_script = Some(script(&d.path().join("nope.sh").to_string_lossy(), "before"));
    launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&rx);
    let _ = next_any(&rx);
    let (message, warning) = status_of(next_any(&rx));
    assert!(warning && message.contains("nope.sh"), "{message}");
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
}

// Real `sh` processes: Linux only.
#[cfg(unix)]
#[test]
fn real_the_after_script_runs_for_a_stopped_game() {
    let (d, _paths, launcher, rx) = real_rig();
    let out = d.path().join("order.txt");
    let mut plan = process_plan("sleep", &["60"]);
    plan.after_script = Some(script(&write_script(d.path(), "after.sh", &out), "after"));
    launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&rx);
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    assert!(launcher.stop("g"));
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    assert_eq!(fs::read_to_string(&out).unwrap(), "after.sh after\n");
}

// Real `sh` processes: Linux only.
#[cfg(unix)]
#[test]
fn real_stop_kills_the_whole_tree() {
    let (_d, _paths, launcher, rx) = real_rig();
    // sh -> sleep (grandchild) in the same group; `wait` keeps sh alive.
    let plan = LaunchPlan::Native(process_plan("sh", &["-c", "sleep 60 & wait"]));
    launcher.launch(request("g", plan)).unwrap();
    next(&rx);
    let LaunchEvent::Running { pid, .. } = next(&rx) else { panic!() };
    let procs = SystemProcs;
    wait_until("grandchild", || !procs.children(pid).is_empty());
    let grandchild = procs.children(pid)[0];
    assert!(procs.is_alive(pid) && procs.is_alive(grandchild));

    let t = Instant::now();
    assert!(launcher.stop("g"));
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    wait_until("both dead", || !procs.is_alive(pid) && !procs.is_alive(grandchild));
}

// SIGTERM: a Windows process is ended at once.
#[cfg(unix)]
#[test]
fn real_sigterm_ignoring_process_gets_sigkill_after_the_grace_period() {
    let (_d, _paths, launcher, rx) = real_rig();
    let plan = LaunchPlan::Native(process_plan("sh", &["-c", "trap '' TERM; while true; do sleep 0.05; done"]));
    launcher.launch(request("g", plan)).unwrap();
    next(&rx);
    let LaunchEvent::Running { pid, .. } = next(&rx) else { panic!() };
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    launcher.stop("g");
    let LaunchEvent::Exited { exit, .. } = next(&rx) else { panic!() };
    assert!(t.elapsed() >= Duration::from_millis(350), "grace period respected: {:?}", t.elapsed());
    assert_eq!(exit.map(|e| e.signal), Some(Some(9)));
    wait_until("dead", || !SystemProcs.is_alive(pid));
}

#[test]
fn real_force_clear_leaves_the_process_running() {
    let (_d, _paths, launcher, rx) = real_rig();
    launcher.launch(request("g", LaunchPlan::Native(sleep_plan(30)))).unwrap();
    next(&rx);
    let LaunchEvent::Running { pid, .. } = next(&rx) else { panic!() };
    launcher.force_clear("g");
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    assert!(SystemProcs.is_alive(pid), "force clear must not kill");
    // Clean up our own test process.
    SystemProcs.signal(pid, heronite_launch::procs::Sig::Kill);
    wait_until("cleanup", || !SystemProcs.is_alive(pid));
}

#[test]
fn real_spawn_failure_is_reported() {
    let (_d, _paths, launcher, rx) = real_rig();
    launcher.launch(request("g", LaunchPlan::Native(process_plan("/definitely/not/here", &[])))).unwrap();
    next(&rx);
    let LaunchEvent::Error { message, .. } = next(&rx) else { panic!() };
    assert!(message.contains("could not start"), "{message}");
}

// ---------------------------------------------------------------------------
// Launch preparation: cloud saves, umu, prefix creation
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RecordingCloud {
    calls: std::sync::Mutex<Vec<(String, String)>>,
    upload_delay: Duration,
}

impl CloudSync for RecordingCloud {
    fn sync(&self, _runner: &str, app: &str, path: &str, flag: &str) -> Result<String, String> {
        self.calls.lock().unwrap().push((flag.to_string(), format!("{app}:{path}")));
        if flag == "--skip-download" {
            std::thread::sleep(self.upload_delay);
        }
        Ok(String::new())
    }
}

fn services(online: bool, cloud: Option<Arc<RecordingCloud>>) -> PrepServices {
    PrepServices {
        probe: Arc::new(SystemProbe),
        net: Arc::new(if online { FakeNet::online() } else { FakeNet::offline() }),
        cloud: cloud.map(|c| c as Arc<dyn CloudSync>),
        gpu_registry: Arc::new(FakeRegistry::default()),
    }
}

fn status_of(ev: LaunchEvent) -> (String, bool) {
    match ev {
        LaunchEvent::Status { message, warning, .. } => (message, warning),
        LaunchEvent::Preparing { message, .. } => (message, false),
        other => panic!("expected a status, got {other:?}"),
    }
}

#[test]
fn cloud_saves_are_downloaded_before_and_uploaded_after_the_game() {
    let r = rig();
    let upload = Duration::from_millis(500);
    let cloud = Arc::new(RecordingCloud { upload_delay: upload, ..Default::default() });
    r.launcher.set_prep_services(services(true, Some(cloud.clone())));
    let mut process = process_plan("/games/run.sh", &[]);
    process.prep = PrepSpec { cloud_saves: Some(CloudSaves::new("legendary", "/saves")), ..Default::default() };
    let launched = Instant::now();
    r.launcher.launch(request("Calluna", LaunchPlan::Native(process))).unwrap();

    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert_eq!(status_of(next_any(&r.rx)), ("Downloading cloud saves...".to_string(), false));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    // The download ran before the game was spawned.
    assert_eq!(*cloud.calls.lock().unwrap(), [("--skip-upload".to_string(), "Calluna:/saves".to_string())]);

    std::thread::sleep(Duration::from_millis(60));
    r.spawner.finish(0, 0);
    assert_eq!(status_of(next_any(&r.rx)), ("Uploading cloud saves...".to_string(), false));
    let LaunchEvent::Exited { elapsed, .. } = next(&r.rx) else { panic!() };
    // The upload is not playtime: the clock starts after `launched` and the
    // upload ends before `Exited`, so this holds however long anything took.
    let longest = launched.elapsed().saturating_sub(upload);
    assert!(elapsed <= longest, "{elapsed:?} > {longest:?}");
    assert_eq!(cloud.calls.lock().unwrap()[1], ("--skip-download".to_string(), "Calluna:/saves".to_string()));
    assert!(!r.launcher.is_running("Calluna"));
}

#[test]
fn a_forced_clear_does_not_upload_saves() {
    let r = rig();
    let cloud = Arc::new(RecordingCloud::default());
    r.launcher.set_prep_services(services(true, Some(cloud.clone())));
    let mut process = process_plan("/games/run.sh", &[]);
    process.prep = PrepSpec { cloud_saves: Some(CloudSaves::new("legendary", "/s")), ..Default::default() };
    r.launcher.launch(request("g", LaunchPlan::Native(process))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let _download = next_any(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert!(r.launcher.force_clear("g"));
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert_eq!(cloud.calls.lock().unwrap().len(), 1);
}

#[test]
fn offline_launches_skip_cloud_saves_silently() {
    let r = rig();
    let cloud = Arc::new(RecordingCloud::default());
    r.launcher.set_prep_services(services(false, Some(cloud.clone())));
    let mut process = process_plan("/games/run.sh", &[]);
    process.prep = PrepSpec { cloud_saves: Some(CloudSaves::new("legendary", "/s")), ..Default::default() };
    r.launcher.launch(request("g", LaunchPlan::Native(process))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(cloud.calls.lock().unwrap().is_empty());
}

#[test]
fn a_missing_umu_runtime_that_cannot_be_downloaded_fails_the_launch() {
    let r = rig();
    r.launcher.set_prep_services(services(false, None));
    let mut process = process_plan("/games/run.sh", &[]);
    process.prep = PrepSpec { umu: true, ..Default::default() };
    r.launcher.launch(request("g", LaunchPlan::Native(process))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let LaunchEvent::Error { message, .. } = next(&r.rx) else { panic!() };
    assert!(message.contains("umu"), "{message}");
    assert!(r.spawner.spawned().is_empty());
    assert!(!r.launcher.is_running("g"));
}

#[test]
fn fake_epic_exe_warns_offline_and_launches_without_wrapper_env() {
    let r = rig();
    r.launcher.set_prep_services(services(false, None));
    let mut process = process_plan("/games/legendary", &["launch", "GTAV"]);
    process.prep = PrepSpec { fake_epic_exe: true, ..Default::default() };
    r.launcher.launch(request("GTAV", LaunchPlan::Legendary { process, app_name: "GTAV".into() })).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let (msg, warn) = status_of(next_any(&r.rx));
    assert!(warn && msg.contains("Epic launcher wrapper"), "{msg}");
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert!(!r.spawner.spawned()[0].env.contains_key(heronite_launch::fake_epic::WRAPPER_ENV_KEY));
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn prefix_creation_is_announced_and_runs_before_the_game() {
    let r = rig();
    let mut process = process_plan("/games/run.sh", &[]);
    process.pre_commands = vec![Command { program: "/w/wine".into(), args: vec!["wineboot".into()], ..Default::default() }];
    r.launcher.launch(request("g", LaunchPlan::Native(process))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert_eq!(status_of(next_any(&r.rx)), ("Preparing prefix...".to_string(), false));
    wait_until("the prefix command", || !r.spawner.spawned().is_empty());
    assert_eq!(r.spawner.spawned()[0].program, "/w/wine");
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(r.spawner.spawned()[1].program, "/games/run.sh");
    r.spawner.finish(1, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn stopping_while_preparing_ends_the_launch_without_a_session() {
    let r = rig();
    let mut process = process_plan("/games/run.sh", &[]);
    process.pre_commands = vec![Command { program: "/w/wine".into(), ..Default::default() }];
    r.launcher.launch(request("g", LaunchPlan::Native(process))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let _ = next_any(&r.rx);
    wait_until("the prefix command", || !r.spawner.spawned().is_empty());
    assert!(r.launcher.stop("g"));
    let LaunchEvent::Exited { record, .. } = next(&r.rx) else { panic!() };
    assert!(record.is_none());
    assert_eq!(r.spawner.spawned().len(), 1, "the game never started");
}

#[test]
fn a_game_that_dies_right_after_starting_is_not_recorded() {
    let r = rig();
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/run.sh", &[])))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    std::thread::sleep(Duration::from_millis(30));
    r.spawner.finish(0, 3);
    let LaunchEvent::Exited { exit, stopped, record, .. } = next(&r.rx) else { panic!() };
    assert_eq!(exit.unwrap().code, Some(3));
    assert!(!stopped);
    assert!(record.is_none());
    assert!(!r.paths.sessions().exists());
    assert!(!r.paths.store_config().exists(), "not moved up in recent");
    let ts: serde_json::Value = json_store::read_value(&r.paths.timestamps()).unwrap();
    assert!(ts["g"]["lastPlayed"].is_null());
}

#[test]
fn a_stopped_game_is_recorded_and_says_it_was_stopped() {
    let r = rig();
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/run.sh", &[])))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert!(r.launcher.stop("g"));
    // The fake dies of SIGTERM, which would be a failed launch had the user not asked.
    let LaunchEvent::Exited { exit, stopped, record, .. } = next(&r.rx) else { panic!() };
    assert_eq!(exit.unwrap().signal, Some(15));
    assert!(stopped);
    assert!(record.is_some());
}

#[test]
fn preparing_the_launch_is_not_playtime() {
    let r = rig();
    let mut process = process_plan("/games/run.sh", &[]);
    process.pre_commands = vec![Command { program: "/w/wine".into(), ..Default::default() }];
    r.launcher.launch(request("g", LaunchPlan::Native(process))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let _ = next_any(&r.rx);
    wait_until("the prefix command", || !r.spawner.spawned().is_empty());
    std::thread::sleep(Duration::from_millis(500));
    // The session's clock starts after this, so however long the machine
    // stalls it cannot read more than the time since. One that counted the
    // 500 ms above would.
    let prepared = Instant::now();
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    std::thread::sleep(Duration::from_millis(100));
    r.spawner.finish(1, 0);
    let LaunchEvent::Exited { elapsed, record, .. } = next(&r.rx) else { panic!() };
    let ran = prepared.elapsed();
    assert!(elapsed >= Duration::from_millis(100) && elapsed <= ran, "{elapsed:?} of {ran:?}");
    assert!(record.unwrap().elapsed_seconds <= ran.as_secs() as i64);
    let s = &sessions_of(&r.paths, "g")[0];
    let (start, end) =
        (s.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap(), s.ended_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap());
    assert!(end - start <= chrono::Duration::from_std(ran).unwrap(), "{} -> {}", s.started_at, s.ended_at);
}

#[test]
fn stopping_a_steam_game_before_it_starts_records_nothing() {
    let r = rig();
    write_steam_log(&r, "");
    r.launcher
        .launch(request("steam_400", LaunchPlan::SteamUri { app_id: "400".into(), uri: "u".into(), extras: Default::default() }))
        .unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    wait_until("uri opened", || !r.spawner.uris().is_empty());
    assert!(r.launcher.stop("steam_400"));
    let LaunchEvent::Exited { stopped, record, .. } = next(&r.rx) else { panic!() };
    assert!(stopped);
    assert!(record.is_none());
    assert!(!r.paths.sessions().exists());
    assert!(!r.paths.store_config().exists());
}

/// A spawner whose game start panics, to see what the launcher does about it.
struct PanickingSpawner(FakeSpawner);

impl Spawner for PanickingSpawner {
    fn spawn(&self, _cmd: &Command, _log: Option<&std::path::Path>) -> std::io::Result<Box<dyn ProcessHandle>> {
        panic!("spawner bug");
    }
    fn open_uri(&self, uri: &str) -> std::io::Result<()> {
        self.0.open_uri(uri)
    }
    fn kill_pattern(&self, pattern: &str, since: u64) {
        self.0.kill_pattern(pattern, since)
    }
}

#[test]
fn a_panicking_session_frees_the_game_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("heroic"));
    let home = dir.path().join("home");
    let steam = SteamLocator {
        home: home.clone(),
        steam_path: home.join(".steam/steam"),
        system_roots: vec![],
        platform_roots: vec![home.join(".steam/steam")],
    };
    let (tx, rx) = channel();
    let launcher = Launcher::new(paths, steam, Arc::new(PanickingSpawner(FakeSpawner::new())), Arc::new(FakeProcs::new()), fast_cfg(), tx);
    launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/run.sh", &[])))).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    let LaunchEvent::Error { app_name, message } = next(&rx) else { panic!() };
    assert_eq!(app_name, "g");
    assert!(message.contains("g title"), "{message}");
    assert!(!launcher.is_running("g"));
    // Not stuck on "already running" any more.
    launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/run.sh", &[])))).unwrap();
}

// ---------------------------------------------------------------------------
// Playtime checkpoints
// ---------------------------------------------------------------------------

fn sessions_of(paths: &DataPaths, app: &str) -> Vec<heronite_data::models::LocalGameSession> {
    let doc: SessionsFile = json_store::read(&paths.sessions()).unwrap();
    doc.sessions.get(app).cloned().unwrap_or_default()
}

#[test]
fn a_running_game_is_checkpointed_and_the_end_replaces_the_checkpoints() {
    let r = rig();
    r.launcher.set_checkpoint_interval(Duration::from_millis(300));
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/run.sh", &[])))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    // The crash case: the game "runs"; its progress is on disk already.
    wait_until("a checkpoint", || !sessions_of(&r.paths, "g").is_empty());
    let first = sessions_of(&r.paths, "g");
    assert_eq!(first.len(), 1);
    wait_until("a later checkpoint", || sessions_of(&r.paths, "g")[0].ended_at != first[0].ended_at);
    let ts: serde_json::Value = serde_json::from_str(&fs::read_to_string(r.paths.timestamps()).unwrap()).unwrap();
    assert!(ts["g"]["lastPlayed"].is_string() && ts["g"]["firstPlayed"].is_string());

    r.spawner.finish(0, 0);
    let LaunchEvent::Exited { record, .. } = next(&r.rx) else { panic!() };
    assert!(record.is_some());
    let after = sessions_of(&r.paths, "g");
    assert_eq!(after.len(), 1, "one row, updated in place: {after:?}");
    assert_eq!(after[0].started_at, first[0].started_at);
    // No checkpoint lands after the end.
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(sessions_of(&r.paths, "g")[0].ended_at, after[0].ended_at);
}

#[test]
fn checkpoint_all_saves_every_running_game_now() {
    let r = rig();
    // Default interval: only the explicit call can have written anything.
    assert_eq!(r.launcher.checkpoint_all(), 0);
    r.launcher.launch(request("a", LaunchPlan::Native(process_plan("/games/a.sh", &[])))).unwrap();
    r.launcher.launch(request("b", LaunchPlan::Native(process_plan("/games/b.sh", &[])))).unwrap();
    let mut running = 0;
    while running < 2 {
        if matches!(next(&r.rx), LaunchEvent::Running { .. }) {
            running += 1;
        }
    }
    std::thread::sleep(Duration::from_millis(50));
    assert!(!r.paths.sessions().exists());
    assert_eq!(r.launcher.checkpoint_all(), 2);
    assert_eq!(sessions_of(&r.paths, "a").len(), 1);
    assert_eq!(sessions_of(&r.paths, "b").len(), 1);
    // Calling it again moves the same rows.
    assert_eq!(r.launcher.checkpoint_all(), 2);
    assert_eq!(sessions_of(&r.paths, "a").len(), 1);
    r.spawner.finish(0, 0);
    r.spawner.finish(1, 0);
    let mut exited = 0;
    while exited < 2 {
        if matches!(next(&r.rx), LaunchEvent::Exited { .. }) {
            exited += 1;
        }
    }
    assert_eq!(sessions_of(&r.paths, "a").len(), 1);
}

#[test]
fn a_game_that_is_still_preparing_has_nothing_to_checkpoint() {
    let r = rig();
    let mut process = process_plan("/games/run.sh", &[]);
    process.pre_commands = vec![Command { program: "/w/wine".into(), ..Default::default() }];
    r.launcher.launch(request("g", LaunchPlan::Native(process))).unwrap();
    wait_until("the prefix command", || !r.spawner.spawned().is_empty());
    assert_eq!(r.launcher.checkpoint_all(), 0);
    assert!(!r.paths.timestamps().exists());
    r.launcher.stop("g");
}

#[test]
fn the_keep_awake_lock_lives_as_long_as_the_game() {
    let r = rig();
    let mut plan = process_plan("/games/run.sh", &[]);
    plan.keep_awake = Some(Command { program: "/usr/bin/systemd-inhibit".into(), ..Default::default() });
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("the lock", || r.spawner.spawned().len() == 2);
    assert_eq!(r.spawner.spawned()[1].program, "/usr/bin/systemd-inhibit");
    assert!(!r.spawner.handle(1).unwrap().lock().unwrap().terminated);
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(r.spawner.handle(1).unwrap().lock().unwrap().terminated, "released with the game");
}

#[cfg(windows)]
#[test]
fn the_computer_is_held_awake_as_long_as_the_game_runs() {
    let held = || heronite_platform::power::requested().is_some_and(|r| r.system && r.display);
    // Another program may hold it too: then the end of the hold cannot be seen.
    let others = held();
    let r = rig();
    let mut plan = process_plan("/games/run.sh", &[]);
    plan.hold_awake = true;
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("the hold", held);
    assert_eq!(r.spawner.spawned().len(), 1, "no lock command: the app holds it itself");
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    if !others {
        wait_until("the hold to end", || !held());
    }
}

// ---------------------------------------------------------------------------
// Programs alongside the game
// ---------------------------------------------------------------------------

/// A program alongside the game, run as `program` (Wine for an `.exe`).
fn companion(path: &std::path::Path, program: &str, delay_ms: u64) -> CompanionPlan {
    CompanionPlan {
        path: path.to_string_lossy().into_owned(),
        command: Command { program: program.into(), ..Default::default() },
        delay: Duration::from_millis(delay_ms),
        ..Default::default()
    }
}

fn trainer_file(r: &Rig) -> std::path::PathBuf {
    let path = r._dir.path().join("Trainer.exe");
    fs::write(&path, "MZ").unwrap();
    path
}

#[test]
fn a_program_alongside_starts_after_its_delay_and_closes_with_the_game() {
    let r = rig();
    let mut plan = process_plan("/games/run.sh", &[]);
    plan.companions = vec![companion(&trainer_file(&r), "/umu", 300)];
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.spawner.spawned().len(), 1, "not before its delay");
    wait_until("the program", || r.spawner.spawned().len() == 2);
    assert_eq!(r.spawner.spawned()[1].program, "/umu");
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(r.spawner.handle(1).unwrap().lock().unwrap().terminated, "closed with the game");
}

#[test]
fn a_program_that_handed_its_work_over_gets_it_taken_back_when_the_game_ends() {
    let r = rig();
    let mut plan = process_plan("/games/run.sh", &[]);
    let undo = |program: &str| Some(Command { program: program.into(), args: vec!["--unload".into()], ..Default::default() });
    // One hands its work to an instance already running and exits; one is
    // that instance itself and stays until the game ends; one fails, so it
    // handed nothing over.
    let handed_over = CompanionPlan { undo: undo("/bin/handed-over"), ..companion(&trainer_file(&r), "/bin/handed-over", 0) };
    let stays = CompanionPlan { undo: undo("/bin/stays"), ..companion(&trainer_file(&r), "/bin/stays", 0) };
    let failed = CompanionPlan { undo: undo("/bin/failed"), ..companion(&trainer_file(&r), "/bin/failed", 0) };
    plan.companions = vec![handed_over, stays, failed];
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("the programs", || r.spawner.spawned().len() == 4);
    let at = |program: &str| r.spawner.spawned().iter().position(|c| c.program == program).unwrap();
    let second = at("/bin/stays");
    r.spawner.finish(at("/bin/handed-over"), 0);
    r.spawner.finish(at("/bin/failed"), 1);
    // The session sees them exit before the game does.
    std::thread::sleep(Duration::from_millis(200));
    r.spawner.finish(0, 0);
    assert!(matches!(next_after_handovers(&r.rx), LaunchEvent::Exited { .. }));
    let spawned = r.spawner.spawned();
    let undone: Vec<_> = spawned.iter().filter(|c| c.args == ["--unload"]).map(|c| c.program.as_str()).collect();
    assert_eq!(undone, ["/bin/handed-over"], "only what was handed over is taken back");
    assert!(r.spawner.handle(second).unwrap().lock().unwrap().terminated, "the instance it started closes with the game");
}

/// What a program with the shared undo does in [`shared_undo_runs`].
#[derive(Clone, Copy)]
enum Amx {
    /// Hands its work over and exits 0 before the game ends.
    HandsOver,
    /// Hands it over but is still at it when the game ends: exits 0 that
    /// long after.
    HandsOverLate(Duration),
    /// Fails right away with an error code: held nothing.
    FailsAtOnce,
    /// Was the instance and crashed (killed by a signal) during the game.
    Crashes,
    /// Is the instance, still running when the game ends.
    Runs,
}

/// Runs a game with one program per entry of `exits`, all with the same
/// undo (like AntiMicroX's players), and returns how many times it ran.
fn shared_undo_runs(exits: &[Amx]) -> usize {
    let r = rig();
    let mut plan = process_plan("/games/run.sh", &[]);
    let undo = Command { program: "/bin/amx".into(), args: vec!["--unload".into()], ..Default::default() };
    plan.companions = (0..exits.len())
        .map(|i| CompanionPlan { undo: Some(undo.clone()), ..companion(&trainer_file(&r), &format!("/bin/amx{i}"), 0) })
        .collect();
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("the programs", || r.spawner.spawned().len() == exits.len() + 1);
    let at = |program: &str| r.spawner.spawned().iter().position(|c| c.program == program).unwrap();
    for (i, exit) in exits.iter().enumerate() {
        let index = at(&format!("/bin/amx{i}"));
        match *exit {
            Amx::HandsOver => r.spawner.finish(index, 0),
            Amx::FailsAtOnce => r.spawner.finish(index, 1),
            Amx::Crashes => r.spawner.crash(index, 11),
            Amx::HandsOverLate(late) => {
                let spawner = r.spawner.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(late);
                    spawner.finish(index, 0);
                });
            }
            Amx::Runs => {}
        }
    }
    std::thread::sleep(Duration::from_millis(200));
    r.spawner.finish(0, 0);
    assert!(matches!(next_after_handovers(&r.rx), LaunchEvent::Exited { .. }));
    r.spawner.spawned().iter().filter(|c| c.program == "/bin/amx").count()
}

#[test]
fn a_shared_undo_runs_once_when_every_program_handed_over() {
    assert_eq!(shared_undo_runs(&[Amx::HandsOver, Amx::HandsOver, Amx::HandsOver]), 1);
}

#[test]
fn a_shared_undo_is_skipped_while_one_of_them_is_the_running_instance() {
    assert_eq!(shared_undo_runs(&[Amx::Runs, Amx::HandsOver]), 0, "closing the instance takes the work with it");
}

#[test]
fn a_shared_undo_is_skipped_after_the_instance_crashed() {
    assert_eq!(shared_undo_runs(&[Amx::Crashes, Amx::HandsOver]), 0, "the work went with the crash");
}

#[test]
fn one_that_fails_at_once_does_not_keep_the_others_work_loaded() {
    assert_eq!(shared_undo_runs(&[Amx::HandsOver, Amx::FailsAtOnce]), 1);
}

#[test]
fn a_handover_under_way_when_the_game_ends_is_waited_for() {
    assert_eq!(shared_undo_runs(&[Amx::HandsOverLate(Duration::from_millis(800))]), 1);
}

// Wine and Proton: Linux only.
#[cfg(unix)]
#[test]
fn with_plain_proton_the_session_follows_the_game_in_its_prefix() {
    let r = rig();
    let mut plan = process_plan("/proton", &["waitforexitandrun", "game.exe"]);
    plan.prep.wine = Some(heronite_launch::settings::GameSettings { wine_prefix: "/pfx".into(), ..Default::default() });
    plan.companions = vec![companion(&trainer_file(&r), "/proton", 150)];
    // Proton returns right away; the game goes on in the prefix.
    r.procs.set_windows_programs("/pfx", &["services.exe", "game.exe"]);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.spawner.finish(0, 0);
    // Started although the first process is gone.
    wait_until("the program", || r.spawner.spawned().len() == 2);
    r.procs.set_windows_programs("/pfx", &["services.exe", "game.exe", "trainer.exe"]);
    std::thread::sleep(Duration::from_millis(100));
    assert!(r.launcher.is_running("g"), "the game still runs in the prefix");
    assert!(!r.spawner.handle(1).unwrap().lock().unwrap().terminated);
    // Only Wine's services and the trainer are left: the game is over.
    r.procs.set_windows_programs("/pfx", &["services.exe", "explorer.exe", "trainer.exe"]);
    let LaunchEvent::Exited { record, .. } = next(&r.rx) else { panic!() };
    assert!(record.is_some());
    assert!(r.spawner.handle(1).unwrap().lock().unwrap().terminated);
}

#[test]
fn clearing_a_game_leaves_its_programs_running_and_missing_ones_are_reported() {
    let r = rig();
    let mut plan = process_plan("/games/run.sh", &[]);
    plan.companions = vec![companion(&r._dir.path().join("nope.exe"), "/umu", 0), companion(&trainer_file(&r), "/umu", 0)];
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    let (message, warning) = status_of(next_any(&r.rx));
    assert!(warning && message.contains("nope.exe"), "{message}");
    wait_until("the program", || r.spawner.spawned().len() == 2);
    assert!(r.launcher.force_clear("g"));
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(!r.spawner.handle(1).unwrap().lock().unwrap().terminated);
}

// Wine and Proton: Linux only.
#[cfg(unix)]
#[test]
fn programs_close_when_the_game_leaves_its_prefix_even_if_its_launcher_waits_for_them() {
    let r = rig();
    let mut plan = process_plan("/proton", &["waitforexitandrun", "game.exe"]);
    plan.prep.wine = Some(heronite_launch::settings::GameSettings { wine_prefix: "/pfx".into(), ..Default::default() });
    plan.companions = vec![companion(&trainer_file(&r), "/proton", 0)];
    r.procs.set_windows_programs("/pfx", &["steam.exe", "game.exe"]);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("the program", || r.spawner.spawned().len() == 2);
    // The game counts as gone only once it was seen: let the session look at
    // the prefix before the game leaves it.
    wait_until("a look at the prefix", || r.procs.windows_asked() > 0);
    // The game exits; Proton's process stays, waiting for the trainer.
    let t = Instant::now();
    r.procs.set_windows_programs("/pfx", &["steam.exe", "services.exe", "trainer.exe"]);
    wait_until("the trainer to be closed", || r.spawner.handle(1).unwrap().lock().unwrap().terminated);
    assert!(t.elapsed() >= Duration::from_secs(2), "a launcher may hand over to the game first: {:?}", t.elapsed());
    assert!(r.launcher.is_running("g"));
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

/// Another launcher on the same data and processes: the app started again
/// while the first one's games still run.
fn restarted(r: &Rig) -> (Launcher, Receiver<LaunchEvent>) {
    let home = r._dir.path().join("home");
    let steam = SteamLocator {
        home: home.clone(),
        steam_path: home.join(".steam/steam"),
        system_roots: vec![],
        platform_roots: vec![home.join(".steam/steam")],
    };
    let (tx, rx) = channel();
    (Launcher::new(r.paths.clone(), steam, Arc::new(FakeSpawner::new()), r.procs.clone(), fast_cfg(), tx), rx)
}

fn running_file(paths: &DataPaths) -> serde_json::Value {
    json_store::read_value(&paths.local_library().join("running.json")).unwrap()
}

#[test]
fn a_game_left_running_is_picked_up_by_the_next_run() {
    let r = rig();
    // The fake spawner's first pid.
    r.procs.start(40_001, "game", None);
    r.procs.set_start_ticks(40_001, 777);
    let mut plan = process_plan("/games/game", &[]);
    plan.stop.kill_patterns = vec!["game".into()];
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 40_001, .. }));
    assert_eq!(running_file(&r.paths)["sessions"]["g"]["tracked"]["startTicks"], 777);
    // Quitting saves the playtime; the game keeps running.
    r.launcher.checkpoint_all();

    // Up to 30 minutes into the session, the app starts again. The clock
    // counts from boot, so a machine up for less than that (a fresh CI
    // runner) gets a shorter session: whole minutes while it can, else half
    // of its uptime.
    let mut back_ms = 0;
    json_store::update_value(&r.paths.local_library().join("running.json"), |doc| {
        let mono = doc["sessions"]["g"]["monoStartMs"].as_u64().unwrap();
        back_ms = if mono >= 60_000 { (mono / 60_000).min(30) * 60_000 } else { mono / 2 };
        doc["sessions"]["g"]["monoStartMs"] = serde_json::json!(mono - back_ms);
        Ok(())
    })
    .unwrap();
    assert!(back_ms > 0);
    let (again, rx) = restarted(&r);
    let mut adopted = Vec::new();
    assert_eq!(again.adopt(&mut |g| adopted.push(g.title.clone())), 1);
    assert_eq!(adopted, ["g title"]);
    assert_eq!(next(&rx), LaunchEvent::Running { app_name: "g".into(), pid: 40_001 });
    assert!(again.is_running("g"));

    // The game ends: recorded once, from the session's real start.
    r.procs.exit(40_001);
    let LaunchEvent::Exited { stopped, record, elapsed, .. } = next(&rx) else { panic!() };
    assert!(!stopped);
    assert!(elapsed >= Duration::from_millis(back_ms));
    assert_eq!(record.unwrap().total_played_minutes as u64, back_ms / 60_000);
    let doc: SessionsFile = json_store::read(&r.paths.sessions()).unwrap();
    assert_eq!(doc.sessions["g"].len(), 1, "the checkpointed row is updated in place");
    assert!(running_file(&r.paths)["sessions"].get("g").is_none());
}

#[test]
fn games_that_ended_meanwhile_or_before_a_reboot_are_dropped() {
    let r = rig();
    r.procs.start(40_001, "game", None);
    r.procs.set_start_ticks(40_001, 5);
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/game", &[])))).unwrap();
    next(&r.rx);
    next(&r.rx);
    // Its pid now belongs to another program that started later.
    r.procs.set_start_ticks(40_001, 6);
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 0);
    assert!(rx.try_recv().is_err());
    assert!(running_file(&r.paths)["sessions"].get("g").is_none());

    // Another boot: the same pid and start ticks mean nothing.
    let r = rig();
    r.procs.start(40_001, "game", None);
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/game", &[])))).unwrap();
    next(&r.rx);
    next(&r.rx);
    r.procs.set_boot_id("another-boot");
    assert_eq!(restarted(&r).0.adopt(&mut |_| {}), 0);
}

#[test]
fn an_adopted_game_whose_leader_left_is_followed_through_its_group() {
    let r = rig();
    r.procs.start(40_001, "launcher", None);
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/launcher", &[])))).unwrap();
    next(&r.rx);
    next(&r.rx);
    // The launcher script exited; the game it started stays in its group.
    r.procs.exit(40_001);
    r.procs.start(40_050, "game", Some(1));
    r.procs.set_group(40_050, 40_001);
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    next(&rx);
    // Stop reaches the whole group.
    assert!(again.stop("g"));
    wait_until("the group is signalled", || r.procs.group_signals().contains(&(40_001, heronite_launch::procs::Sig::Term)));
    r.procs.exit(40_050);
    let LaunchEvent::Exited { stopped, .. } = next(&rx) else { panic!() };
    assert!(stopped);
}

#[test]
fn a_steam_game_left_running_is_picked_up_by_its_pids() {
    let r = rig();
    let log = write_steam_log(&r, "");
    r.launcher
        .launch(request("steam_400", LaunchPlan::SteamUri { app_id: "400".into(), uri: "u".into(), extras: Default::default() }))
        .unwrap();
    next(&r.rx);
    r.procs.start(7777, "reaper", None);
    r.procs.set_start_ticks(7777, 42);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
    next(&r.rx);
    assert_eq!(running_file(&r.paths)["sessions"]["steam_400"]["tracked"]["pids"], serde_json::json!([[7777, 42]]));

    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert_eq!(next(&rx), LaunchEvent::Running { app_name: "steam_400".into(), pid: 7777 });
    // Stop closes the game's processes, never Steam.
    again.stop_with("steam_400", StopOptions { kill_steam_processes: true });
    let LaunchEvent::Exited { stopped, .. } = next(&rx) else { panic!() };
    assert!(stopped);
    assert!(r.procs.signals().iter().any(|(pid, _)| *pid == 7777));
}

#[test]
fn steam_opened_for_a_game_followed_again_is_closed_after_it() {
    let r = rig();
    let log = write_steam_log(&r, "");
    json_store::write(&r.paths.global_config(), &serde_json::json!({"defaultSettings": {"heroniteCloseSteamAfterGame": true}})).unwrap();
    r.launcher
        .launch(request("steam_400", LaunchPlan::SteamUri { app_id: "400".into(), uri: "u".into(), extras: Default::default() }))
        .unwrap();
    next(&r.rx);
    wait_until("uri opened", || r.spawner.uris() == ["u"]);
    fs::write(r._dir.path().join("home/.steam/steam.pid"), "5000").unwrap();
    r.procs.start(5000, if cfg!(windows) { "steam.exe" } else { "steam" }, None);
    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
    next(&r.rx);
    assert_eq!(running_file(&r.paths)["sessions"]["steam_400"]["tracked"]["openedSteam"], true);

    let home = r._dir.path().join("home");
    let steam = SteamLocator {
        home: home.clone(),
        steam_path: home.join(".steam/steam"),
        system_roots: vec![],
        platform_roots: vec![home.join(".steam/steam")],
    };
    let (tx, rx) = channel();
    let spawner = Arc::new(FakeSpawner::new());
    let again = Launcher::new(r.paths.clone(), steam, spawner.clone(), r.procs.clone(), fast_cfg(), tx);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    next(&rx);
    r.procs.exit(7777);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    wait_until("Steam closed", || spawner.uris() == ["steam://exit"]);
}

#[test]
fn a_prefix_whose_creation_was_stopped_is_created_again() {
    let r = rig();
    let prefix = r._dir.path().join("prefix");
    fs::create_dir_all(&prefix).unwrap();
    let marker = prefix.join(heronite_launch::wine::CREATING_MARKER);
    let plan = |prefix: &std::path::Path| {
        let mut process = process_plan("/games/run.sh", &[]);
        process.pre_commands = vec![Command { program: "/w/wineboot".into(), ..Default::default() }];
        let settings = heronite_launch::settings::GameSettings { wine_prefix: prefix.to_string_lossy().into(), ..Default::default() };
        process.prep = PrepSpec { wine: Some(settings), ..Default::default() };
        LaunchPlan::Native(process)
    };
    r.launcher.launch(request("g", plan(&prefix))).unwrap();
    wait_until("wineboot", || !r.spawner.spawned().is_empty());
    assert!(marker.exists(), "set while the prefix is being created");
    assert!(r.launcher.stop("g"));
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(marker.exists(), "kept: the creation was cut short");

    r.launcher.launch(request("g", plan(&prefix))).unwrap();
    wait_until("wineboot again", || r.spawner.spawned().len() == 2);
    r.spawner.finish(1, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert!(!marker.exists(), "removed once the prefix was created");
}

/// Mods for the tests: records when the guard is dropped.
struct FakeMods {
    fail: bool,
    dropped: Arc<std::sync::atomic::AtomicBool>,
}

struct DropFlag(Arc<std::sync::atomic::AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl heronite_launch::GameMods for FakeMods {
    fn apply(&self, app_name: &str, _runner: &str, status: &mut dyn FnMut(&str)) -> Result<Option<heronite_launch::AppliedMods>, String> {
        status("Applying mods...");
        if self.fail {
            return Err("no FUSE".into());
        }
        if app_name != "modded" {
            return Ok(None);
        }
        Ok(Some(heronite_launch::AppliedMods {
            env: vec![("WINEDLLOVERRIDES".into(), "winhttp=n,b".into())],
            summary: "Mods: 1 of 1 enabled".into(),
            guard: Box::new(DropFlag(self.dropped.clone())),
        }))
    }
}

#[test]
fn mods_are_applied_for_the_session_and_taken_away_after() {
    let r = rig();
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.launcher.set_game_mods(Arc::new(FakeMods { fail: false, dropped: dropped.clone() }));
    let mut plan = process_plan("/games/run.sh", &[]);
    plan.command.env.insert("WINEDLLOVERRIDES".into(), "dxgi=n".into());
    r.launcher.launch(request("modded", LaunchPlan::Native(plan))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "modded".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(r.spawner.spawned()[0].env["WINEDLLOVERRIDES"], "dxgi=n;winhttp=n,b");
    assert!(!dropped.load(std::sync::atomic::Ordering::SeqCst), "mods stay while the game runs");
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    wait_until("mods taken away", || dropped.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn mods_that_cannot_be_applied_stop_the_launch() {
    let r = rig();
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.launcher.set_game_mods(Arc::new(FakeMods { fail: true, dropped }));
    r.launcher.launch(request("modded", LaunchPlan::Native(process_plan("/games/run.sh", &[])))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "modded".into() });
    let LaunchEvent::Error { message, .. } = next(&r.rx) else { panic!() };
    assert_eq!(message, "no FUSE");
    assert!(r.spawner.spawned().is_empty());
    assert!(!r.launcher.is_running("modded"));
}

/// Mods that note how many commands had run when they were applied.
struct OrderedMods {
    spawner: Arc<FakeSpawner>,
    spawned_when_applied: Arc<std::sync::Mutex<Option<usize>>>,
}

impl heronite_launch::GameMods for OrderedMods {
    fn apply(&self, _app: &str, _runner: &str, _status: &mut dyn FnMut(&str)) -> Result<Option<heronite_launch::AppliedMods>, String> {
        *self.spawned_when_applied.lock().unwrap() = Some(self.spawner.spawned().len());
        Ok(None)
    }
}

#[test]
fn mods_are_applied_after_the_launch_preparation() {
    let r = rig();
    let seen = Arc::new(std::sync::Mutex::new(None));
    r.launcher.set_game_mods(Arc::new(OrderedMods { spawner: r.spawner.clone(), spawned_when_applied: seen.clone() }));
    let mut plan = process_plan("/games/run.sh", &[]);
    plan.pre_commands = vec![Command { program: "/w/wineboot".into(), ..Default::default() }];
    r.launcher.launch(request("modded", LaunchPlan::Native(plan))).unwrap();
    wait_until("the prefix command", || !r.spawner.spawned().is_empty());
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(*seen.lock().unwrap(), None, "not applied while the prefix is being made");
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(*seen.lock().unwrap(), Some(1), "applied once the prefix command ran, before the game spawned");
    assert_eq!(r.spawner.spawned()[1].program, "/games/run.sh");
}

/// Mods that note which games were released.
struct ReleaseMods(Arc<std::sync::Mutex<Vec<(String, String)>>>);

impl heronite_launch::GameMods for ReleaseMods {
    fn apply(&self, _app: &str, _runner: &str, _status: &mut dyn FnMut(&str)) -> Result<Option<heronite_launch::AppliedMods>, String> {
        Ok(None)
    }

    fn release(&self, app_name: &str, runner: &str) {
        self.0.lock().unwrap().push((app_name.into(), runner.into()));
    }
}

#[test]
fn the_mods_of_an_adopted_game_are_taken_away_when_it_ends() {
    let r = rig();
    r.procs.start(40_001, "game", None);
    r.procs.set_start_ticks(40_001, 777);
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/game", &[])))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 40_001, .. }));
    // The app quits (the guard of the mount is gone with it) and starts again.
    let (again, rx) = restarted(&r);
    let released = Arc::new(std::sync::Mutex::new(Vec::new()));
    again.set_game_mods(Arc::new(ReleaseMods(released.clone())));
    assert_eq!(again.adopt(&mut |_| {}), 1);
    next(&rx);
    assert!(released.lock().unwrap().is_empty(), "the game still runs");
    r.procs.exit(40_001);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    assert_eq!(*released.lock().unwrap(), [("g".to_string(), "sideload".to_string())]);
}

// ---------------------------------------------------------------------------
// Comet beside GOG games
// ---------------------------------------------------------------------------

struct Account(Option<heronite_launch::galaxy::GalaxyLogin>);

impl heronite_launch::galaxy::GalaxyAccount for Account {
    fn login(&self) -> Result<Option<heronite_launch::galaxy::GalaxyLogin>, String> {
        Ok(self.0.clone())
    }
}

/// Held by every test that may look at GOG Galaxy's port. [`port_taken`]
/// binds the port for a moment, so a test checking it while another test's
/// launch does would see it taken, and its Comet would not start.
///
/// [`port_taken`]: heronite_launch::galaxy::port_taken
fn gog_port() -> std::sync::MutexGuard<'static, ()> {
    static PORT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    PORT.lock().unwrap_or_else(|e| e.into_inner())
}

fn galaxy_rig(signed_in: bool) -> (Rig, String) {
    let r = rig();
    // A user-supplied override is not subject to the managed release checksum.
    let bin = r._dir.path().join(format!("comet-fixture{}", std::env::consts::EXE_SUFFIX));
    fs::write(&bin, "comet").unwrap();
    let bin = bin.to_string_lossy().into_owned();
    let probe = FakeProbe::default().with_file(&bin, b"comet").with_env("HERONITE_COMET_BIN", &bin);
    r.launcher.set_prep_services(PrepServices {
        probe: Arc::new(probe),
        net: Arc::new(FakeNet::offline()),
        cloud: None,
        gpu_registry: Arc::new(FakeRegistry::default()),
    });
    let login = heronite_launch::galaxy::GalaxyLogin {
        access_token: "SECRET-ACCESS".into(),
        refresh_token: "SECRET-REFRESH".into(),
        user_id: "4242".into(),
        username: "player".into(),
    };
    r.launcher.set_galaxy_account(Arc::new(Account(signed_in.then_some(login))));
    (r, bin)
}

fn gog_plan() -> ProcessPlan {
    let mut plan = process_plan("/games/game", &[]);
    plan.prep.galaxy = true;
    plan
}

#[test]
fn comet_runs_before_a_gog_game_and_gets_ctrl_c_after_it() {
    let _port = gog_port();
    // A Comet or GOG Galaxy of this computer holds the port: Comet would not start.
    if heronite_launch::galaxy::port_taken() {
        return;
    }
    let (r, bin) = galaxy_rig(true);
    r.launcher.launch(request("g", LaunchPlan::Native(gog_plan()))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    let spawned = r.spawner.spawned();
    assert_eq!(spawned.len(), 2, "{spawned:?}");
    assert_eq!(spawned[0].program, bin);
    assert!(spawned[0].args.windows(2).any(|w| w == ["--username", "player"]), "{:?}", spawned[0].args);
    assert_eq!(spawned[1].program, "/games/game");
    assert!(!r.spawner.handle(0).unwrap().lock().unwrap().interrupted);
    r.spawner.finish(1, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    let comet = r.spawner.handle(0).unwrap();
    wait_until("Ctrl+C to Comet", || comet.lock().unwrap().interrupted);
    let comet = comet.lock().unwrap();
    assert!(!comet.killed && !comet.terminated, "it stopped by itself");
    // Its log hides the tokens.
    let log = fs::read_to_string(r.paths.logs_dir().join("runners/comet.log")).unwrap();
    assert!(log.contains("--username player") && !log.contains("SECRET"), "{log}");
}

#[test]
fn gog_games_running_together_share_one_comet() {
    let _port = gog_port();
    if heronite_launch::galaxy::port_taken() {
        return;
    }
    let (r, bin) = galaxy_rig(true);
    r.launcher.launch(request("a", LaunchPlan::Native(gog_plan()))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.launcher.launch(request("b", LaunchPlan::Native(gog_plan()))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    let spawned = r.spawner.spawned();
    assert_eq!(spawned.iter().filter(|c| c.program == bin).count(), 1, "{spawned:?}");
    assert_eq!(spawned.len(), 3);
    let comet = r.spawner.handle(0).unwrap();
    // The first game ends: the second still needs Comet.
    r.spawner.finish(1, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    std::thread::sleep(Duration::from_millis(200));
    assert!(!comet.lock().unwrap().interrupted);
    r.spawner.finish(2, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    wait_until("Ctrl+C to Comet", || comet.lock().unwrap().interrupted);
}

struct FailingAccount;

impl heronite_launch::galaxy::GalaxyAccount for FailingAccount {
    fn login(&self) -> Result<Option<heronite_launch::galaxy::GalaxyLogin>, String> {
        Err("gogdl: no network".into())
    }
}

#[test]
fn a_failing_gog_account_does_not_stop_the_game() {
    let _port = gog_port();
    let (r, _) = galaxy_rig(true);
    r.launcher.set_galaxy_account(Arc::new(FailingAccount));
    r.launcher.launch(request("g", LaunchPlan::Native(gog_plan()))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(r.spawner.spawned().len(), 1, "only the game");
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn without_a_gog_account_or_a_gog_plan_comet_does_not_start() {
    let _port = gog_port();
    let (r, _) = galaxy_rig(false);
    r.launcher.launch(request("g", LaunchPlan::Native(gog_plan()))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(r.spawner.spawned().len(), 1);
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));

    let (r, _) = galaxy_rig(true);
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("/games/game", &[])))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(r.spawner.spawned().len(), 1);
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

const GPU_GAME: &str = r"C:\Games\Hades\Hades.exe";

/// A plan asking Windows for the dedicated card, and the launcher's registry
/// a fake one: the real registry is never touched.
fn gpu_rig(reg: &Arc<FakeRegistry>) -> (Rig, ProcessPlan) {
    let r = rig();
    r.launcher.set_prep_services(PrepServices { gpu_registry: reg.clone(), ..services(true, None) });
    let plan = ProcessPlan { gpu_preference: Some(Preference::HighPerformance), ..process_plan(GPU_GAME, &[]) };
    (r, plan)
}

#[test]
fn the_gpu_preference_is_set_for_the_game_and_put_back_after_it() {
    let reg = Arc::new(FakeRegistry::default().with(GPU_GAME, "AutoHDREnable=1;"));
    let (r, plan) = gpu_rig(&reg);
    r.procs.start(40_001, "Hades.exe", None);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(reg.get(GPU_GAME).as_deref(), Some("AutoHDREnable=1;GpuPreference=2;"));
    assert_eq!(running_file(&r.paths)["sessions"]["g"]["tracked"]["gpuExe"], GPU_GAME);
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert_eq!(reg.get(GPU_GAME).as_deref(), Some("AutoHDREnable=1;"));
}

#[test]
fn a_gpu_preference_changed_in_windows_during_the_game_is_kept() {
    let reg = Arc::new(FakeRegistry::default());
    let (r, plan) = gpu_rig(&reg);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    next(&r.rx);
    reg.set(GPU_GAME, "GpuPreference=1;");
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert_eq!(reg.get(GPU_GAME).as_deref(), Some("GpuPreference=1;"));
}

#[test]
fn a_game_that_cannot_start_puts_the_gpu_preference_back_at_once() {
    let reg = Arc::new(FakeRegistry::default());
    let (r, plan) = gpu_rig(&reg);
    r.spawner.fail_next_spawn("no such file");
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    wait_until("the launch to fail", || !r.launcher.is_running("g"));
    assert!(reg.is_empty(), "nothing is left in the registry");
}

#[test]
fn a_program_without_a_full_path_gets_no_gpu_preference() {
    let reg = Arc::new(FakeRegistry::default());
    let (r, mut plan) = gpu_rig(&reg);
    plan.command.program = "game.exe".into();
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert!(reg.is_empty());
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn an_adopted_game_puts_its_gpu_preference_back_when_it_ends() {
    let reg = Arc::new(FakeRegistry::default());
    let (r, plan) = gpu_rig(&reg);
    r.procs.start(40_001, "Hades.exe", None);
    r.procs.set_start_ticks(40_001, 777);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 40_001, .. }));
    r.launcher.checkpoint_all();
    // The app starts again while the game runs: the value stays.
    let (again, rx) = restarted(&r);
    again.set_prep_services(PrepServices { gpu_registry: reg.clone(), ..services(true, None) });
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert_eq!(next(&rx), LaunchEvent::Running { app_name: "g".into(), pid: 40_001 });
    assert_eq!(reg.get(GPU_GAME).as_deref(), Some("GpuPreference=2;"));
    r.procs.exit(40_001);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    assert!(reg.is_empty());
}

#[test]
fn a_gpu_preference_of_a_game_that_ended_while_the_app_was_closed_goes_back_at_start() {
    let reg = Arc::new(FakeRegistry::default().with(GPU_GAME, "GpuPreference=1;"));
    let (r, plan) = gpu_rig(&reg);
    r.procs.start(40_001, "Hades.exe", None);
    r.procs.set_start_ticks(40_001, 5);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    next(&r.rx);
    assert_eq!(reg.get(GPU_GAME).as_deref(), Some("GpuPreference=2;"));
    // The app died; the game ended meanwhile (its pid is another program's now).
    r.procs.set_start_ticks(40_001, 6);
    let (again, _rx) = restarted(&r);
    again.set_prep_services(PrepServices { gpu_registry: reg.clone(), ..services(true, None) });
    assert_eq!(again.adopt(&mut |_| {}), 0);
    assert_eq!(reg.get(GPU_GAME).as_deref(), Some("GpuPreference=1;"));
}

#[test]
fn browser_games_open_in_the_default_browser_without_recording_playtime() {
    let r = rig();
    let plan = LaunchPlan::Browser { url: "https://example.com/play".into() };
    r.launcher.launch(request("web_game", plan)).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "web_game".into() });
    let LaunchEvent::Exited { app_name, elapsed, exit, stopped, record, .. } = next(&r.rx) else {
        panic!("expected Exited");
    };
    assert_eq!(app_name, "web_game");
    assert_eq!(elapsed, Duration::ZERO);
    assert_eq!(exit, None);
    assert!(!stopped);
    assert!(record.is_none());
    assert_eq!(r.spawner.uris(), ["https://example.com/play"]);
    assert!(r.spawner.spawned().is_empty());
    assert!(!r.launcher.is_running("web_game"));
    assert!(!r.paths.timestamps().exists());
}

#[test]
fn browser_game_launch_reports_an_error_when_the_browser_cannot_open() {
    let r = rig();
    r.spawner.fail_next_uri("xdg-open: not found");
    let plan = LaunchPlan::Browser { url: "https://example.com/play".into() };
    r.launcher.launch(request("web_game", plan)).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "web_game".into() });
    let LaunchEvent::Error { app_name, message } = next(&r.rx) else {
        panic!("expected Error");
    };
    assert_eq!(app_name, "web_game");
    assert!(message.contains("xdg-open: not found"), "{message}");
    assert!(!r.launcher.is_running("web_game"));
}
