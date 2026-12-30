use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_data::game_actions::{TrackBy, Tracking};
use heronite_data::models::SessionsFile;
use heronite_data::{json_store, DataPaths};
use heronite_launch::cloud::{Mode, Outcome};
use heronite_launch::gpu::preference::{FakeRegistry, Preference};
use heronite_launch::net::FakeNet;
use heronite_launch::plan::SteamExtras;
use heronite_launch::plan::{CloudSaves, CompanionPlan, Handoff, PrepSpec};
use heronite_launch::playtime_watch::{RunningApp, SteamWaitConfig};
use heronite_launch::prepare::CloudSync;
use heronite_launch::probe::SystemProbe;
use heronite_launch::procs::{FakeProcs, Procs, SystemProcs};
use heronite_launch::runtime::{FakeSpawner, PrepServices};
use heronite_launch::steam::SteamLocator;
use heronite_launch::{
    AdoptedGame, Command, HandoffConfig, LaunchError, LaunchEvent, LaunchPlan, LaunchRequest, Launcher, LauncherConfig, ProcessPlan,
    StopSpec, SystemSpawner,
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
            handed_on: true,
            gone: Duration::from_millis(60),
            pre_launcher: Duration::from_secs(10),
            helper: Duration::from_millis(200),
            launcher_wait: Duration::from_secs(10),
            chosen: Duration::from_secs(2),
        },
        record: true,
        handoff: HandoffConfig {
            soon: Duration::from_secs(10),
            wait: Duration::from_millis(400),
            package_wait: Duration::from_secs(2),
            gone: Duration::from_millis(60),
            reopened: Duration::from_millis(100),
            store_wait: Duration::from_secs(4),
            left_look: Duration::from_millis(20),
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
    rig_with(fast_cfg())
}

/// A rig where what ran for longer than 200 ms was the game, not a launcher.
fn rig_soon_played() -> Rig {
    let mut cfg = fast_cfg();
    cfg.steam.pre_launcher = Duration::from_millis(200);
    rig_with(cfg)
}

fn rig_with(cfg: LauncherConfig) -> Rig {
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
    let launcher = Launcher::new(paths.clone(), steam, spawner.clone(), procs.clone(), cfg, tx);
    Rig { _dir: dir, paths, launcher, rx, spawner, procs }
}

fn process_plan(program: &str, args: &[&str]) -> ProcessPlan {
    ProcessPlan {
        command: Command { program: program.into(), args: args.iter().map(|s| s.to_string()).collect(), env: BTreeMap::new(), cwd: None },
        ..Default::default()
    }
}

fn shell_plan(unix: &str, windows: &str) -> ProcessPlan {
    if cfg!(windows) {
        process_plan("cmd", &["/C", windows])
    } else {
        process_plan("sh", &["-c", unix])
    }
}

fn request(app: &str, plan: LaunchPlan) -> LaunchRequest {
    LaunchRequest { app_name: app.into(), runner: "sideload".into(), title: format!("{app} title"), plan }
}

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

    assert_eq!(r.launcher.launch(request("g1", plan)).unwrap_err(), LaunchError::AlreadyRunning);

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
    r.spawner.finish(0, 0);
    std::thread::sleep(Duration::from_millis(100));
    assert!(r.launcher.is_running("lutris_12"));
    assert!(!r.launcher.game_is_playing("lutris_12"));
    r.procs.start(900, "Celeste.exe", None);
    r.procs.set_game_pids(&[900]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(r.launcher.game_is_playing("lutris_12"), "the game is followed past the wait for it");
    r.procs.exit(900);
    let LaunchEvent::Exited { elapsed, .. } = next(&r.rx) else { panic!() };
    assert!(elapsed >= Duration::from_millis(450), "without the wait for it: {elapsed:?}");

    r.launcher.launch(request("lutris_12", LaunchPlan::Native(plan.clone()))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "lutris_12".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    let asked = Instant::now();
    r.spawner.finish(1, 0);
    let ev = next(&r.rx);
    let LaunchEvent::Exited { elapsed, .. } = ev else { panic!("{ev:?}") };
    assert!(asked.elapsed() >= Duration::from_millis(400), "waited for the game");
    assert!(elapsed < Duration::from_millis(400), "{elapsed:?}");

    r.launcher.launch(request("lutris_12", LaunchPlan::Native(plan))).unwrap();
    assert_eq!(next(&r.rx), LaunchEvent::Launching { app_name: "lutris_12".into() });
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.procs.start(902, "Celeste.exe", None);
    r.procs.set_game_pids(&[902]);
    r.spawner.finish(2, 1);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(!r.launcher.is_running("lutris_12"));
    assert!(!r.launcher.game_is_playing("lutris_12"));
}

/// A program of `folder` that started after the launch.
fn start_in(r: &Rig, folder: &str, pid: u32, name: &str) {
    r.procs.start(pid, name, None);
    r.procs.set_start_ticks(pid, u64::MAX / 2);
    r.procs.add_game_pid_in(folder, pid);
}

/// Assassin's Creed Syndicate: its program closes, whatever its exit code, and Ubisoft Connect starts
/// it again from the same folder some time later.
#[test]
fn a_game_its_store_starts_again_is_followed_and_the_wait_is_not_play_time() {
    let r = rig();
    let mut plan = process_plan("ACS.exe", &[]);
    plan.game_folder = Some("/games/AC".into());
    plan.reopened_by_store = true;
    r.launcher.launch(request("ac", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    // A mod tool open since before, and another game's program.
    r.procs.start(800, "ModTool.exe", None);
    r.procs.add_game_pid_in("/games/AC", 800);
    start_in(&r, "/games/AC2", 801, "AC2.exe");
    r.spawner.finish(0, 7);
    std::thread::sleep(Duration::from_millis(700));
    assert!(r.launcher.is_running("ac"));
    let (played, _) = r.launcher.played("ac").unwrap();
    assert!(played < Duration::from_millis(400), "{played:?}");
    start_in(&r, "/games/AC/bin", 900, "ACS.exe");
    wait_until("the game", || r.launcher.pid_of("ac") == Some(900));
    std::thread::sleep(Duration::from_millis(300));
    r.procs.exit(900);
    let LaunchEvent::Exited { elapsed, exit, .. } = next(&r.rx) else { panic!() };
    assert_eq!(exit, None, "the first program's exit code is not the game's");
    assert!(elapsed >= Duration::from_millis(300) && elapsed < Duration::from_millis(900), "{elapsed:?}");
}

#[test]
fn waiting_for_wineserver_only_counts_as_playing_with_a_game_in_the_prefix() {
    for game_running in [false, true] {
        let r = rig();
        let mut plan = process_plan("wine", &["launcher.exe"]);
        let mut wait = process_plan("wineserver", &["--wait"]).command;
        wait.env.insert("WINEPREFIX".into(), "/pfx".into());
        plan.wait_after_exit = Some(wait);
        r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
        assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
        if game_running {
            r.procs.start(900, "game.exe", None);
            r.procs.set_prefix_programs(&[(900, "game.exe")]);
        }
        r.spawner.finish(0, 1);
        wait_until("wineserver", || r.spawner.spawned().len() == 2);
        assert_eq!(r.launcher.game_is_playing("g"), game_running);
        r.spawner.finish(1, 0);
        assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    }
}

/// Whoever starts the game: what it leaves open beside it does not keep the session, nor makes the
/// next run of the app follow it.
#[test]
fn what_a_game_leaves_open_does_not_keep_the_session() {
    // Another launcher (Lutris) asked for the game leaves its crash reporter in the folder, and a
    // browser in the prefix.
    let r = rig();
    let mut plan = process_plan("lutris", &[]);
    plan.handoff = Some(Handoff { folder: Some("/games/G".into()), ..Default::default() });
    let mut wait = process_plan("wineserver", &["--wait"]).command;
    wait.env.insert("WINEPREFIX".into(), "/pfx".into());
    plan.wait_after_exit = Some(wait);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    start_in(&r, "/games/G", 900, "game.exe");
    start_in(&r, "/games/G", 901, "UnityCrashHandler64.exe");
    start_in(&r, "/games/G", 903, "GameUpdater.exe");
    r.procs.start(902, "chrome.exe", None);
    r.procs.set_prefix_programs(&[(902, "chrome.exe")]);
    r.spawner.finish(0, 0);
    wait_until("the game", || r.launcher.pid_of("g") == Some(900));
    r.procs.exit(900);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert_eq!(r.spawner.spawned().len(), 1, "the prefix is not waited for");

    // Heronite starts the game, which leaves a browser in its group.
    let r = rig();
    r.procs.start(40_001, "game.exe", None);
    r.launcher.launch(request("g", LaunchPlan::Native(process_plan("game.exe", &[])))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 40_001, .. }));
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    r.procs.start(902, "chrome.exe", None);
    r.procs.set_group(902, 40_001);
    let saved = fs::read(r.paths.local_library().join("running.json")).unwrap();
    r.procs.exit(40_001);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    // The game ended while the app was closed: the hours since are not play time.
    fs::write(r.paths.local_library().join("running.json"), saved).unwrap();
    assert_eq!(restarted(&r).0.adopt(&mut |_| {}), 0);
}

/// After the game, only what it started goes on: not the mod editor the user opened from its folder.
#[test]
fn a_mod_editor_opened_beside_a_game_does_not_go_on_after_it() {
    let r = rig_soon_played();
    let mut plan = process_plan("game.exe", &[]);
    plan.game_folder = Some("/games/G".into());
    r.procs.start(40_001, "game.exe", None);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    for (pid, name, parent) in [(900, "editor.exe", None), (901, "game-dx12.exe", Some(40_001))] {
        r.procs.start(pid, name, parent);
        r.procs.add_game_pid_in("/games/G", pid);
    }
    std::thread::sleep(Duration::from_millis(400));
    r.procs.exit(40_001);
    r.spawner.finish(0, 0);
    wait_until("the game's own process", || r.launcher.pid_of("g") == Some(901));
    r.procs.exit(901);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(r.procs.is_alive(900) && r.procs.signals().is_empty());
}

/// The same for a game its store started again, which is followed from its folder.
#[test]
fn a_mod_editor_opened_beside_a_reopened_game_does_not_go_on_after_it() {
    let r = rig_soon_played();
    let mut plan = process_plan("ACS.exe", &[]);
    plan.game_folder = Some("/games/AC".into());
    plan.reopened_by_store = true;
    // Ticks before now, for programs that started a while ago.
    let ago = |ticks: u64| heronite_launch::procs::boot_ticks_now().saturating_sub(ticks);
    r.procs.start(40_001, "ACS.exe", None);
    r.procs.set_start_ticks(40_001, ago(200_000));
    r.launcher.launch(request("ac", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.procs.exit(40_001);
    r.spawner.finish(0, 7);
    start_in(&r, "/games/AC", 900, "ACS.exe");
    wait_until("the game", || r.launcher.pid_of("ac") == Some(900));
    std::thread::sleep(Duration::from_millis(400));
    // Open for long when the game ends.
    r.procs.start(901, "editor.exe", None);
    r.procs.set_start_ticks(901, ago(100_000));
    r.procs.add_game_pid_in("/games/AC", 901);
    r.procs.exit(900);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(r.procs.is_alive(901) && r.procs.signals().is_empty());
}

/// Ubisoft Connect left open in the prefix does not keep a game that a trainer runs with.
#[test]
fn a_store_client_left_open_does_not_keep_a_game_with_companions() {
    let r = rig();
    let trainer = r._dir.path().join("trainer.exe");
    fs::write(&trainer, "").unwrap();
    let trainer = trainer.to_string_lossy().into_owned();
    let mut plan = process_plan("umu-run", &["game.exe"]);
    plan.prep.wine = Some(heronite_launch::settings::GameSettings { wine_prefix: "/pfx".into(), ..Default::default() });
    plan.companions = vec![CompanionPlan {
        path: trainer.clone(),
        command: Command { program: trainer, ..Default::default() },
        delay: Duration::ZERO,
        ..Default::default()
    }];
    r.procs.start(900, "game.exe", None);
    r.procs.start(901, "upc.exe", None);
    r.procs.set_program_path(901, r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\upc.exe");
    r.procs.set_prefix_programs(&[(900, "game.exe"), (901, "upc.exe")]);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("the trainer", || r.spawner.spawned().len() == 2);
    r.procs.exit(900);
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn a_game_that_just_ends_is_not_waited_for() {
    // Closed well: a moment for a launcher that asked something else to start the game. Failed: none.
    for code in [0, 1] {
        let mut cfg = fast_cfg();
        if code != 0 {
            // A failed launch must skip this wait entirely.
            cfg.handoff.reopened = Duration::from_secs(10);
        }
        let wait = if code == 0 { cfg.handoff.reopened } else { Duration::ZERO };
        let r = rig_with(cfg);
        let mut plan = process_plan("game.exe", &[]);
        plan.game_folder = Some("/games/Game".into());
        r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
        assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
        start_in(&r, "/games/Game", 900, "UnityCrashHandler64.exe");
        let ended = Instant::now();
        let (played, _) = r.launcher.played("g").unwrap();
        r.spawner.finish(0, code);
        let LaunchEvent::Exited { exit, elapsed, .. } = next(&r.rx) else { panic!() };
        assert_eq!(exit.unwrap().code, Some(code));
        let after = ended.elapsed();
        assert!(after >= wait && after < Duration::from_secs(2), "{after:?}");
        // Time already played before finish includes writing the launch to disk.
        assert!(elapsed <= played + (after - wait), "{elapsed:?} with {played:?} before exit and {after:?} after");
    }
}

#[test]
fn a_reopened_game_is_followed_after_a_restart_and_stopped_alone() {
    let r = rig();
    let mut plan = process_plan("launcher.exe", &[]);
    plan.game_folder = Some("/games/Game".into());
    // The fake spawner's first process.
    r.procs.start(40_001, "launcher.exe", None);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let LaunchEvent::Running { pid, .. } = next(&r.rx) else { panic!() };
    assert_eq!(pid, 40_001);
    r.spawner.finish(0, 0);
    start_in(&r, "/games/Game", 900, "game.exe");
    wait_until("the game", || r.launcher.pid_of("g") == Some(900));
    let (again, rx) = restarted(&r);
    if again.adopt(&mut |_| {}) == 0 {
        panic!("not picked up: {}", running_file(&r.paths));
    }
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    r.procs.exit(pid);
    wait_until("the game again", || again.pid_of("g") == Some(900));
    r.procs.start(950, "other.exe", None);
    assert!(again.stop("g"));
    wait_until("the game asked to close", || r.procs.signals().iter().any(|(pid, _)| *pid == 900));
    assert!(r.procs.signals().iter().all(|(pid, _)| *pid != 950));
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

const WITCHER_FOLDER: &str = "home/.steam/steam/steamapps/common/The Witcher 3";

/// Asks for The Witcher 3 on Steam; its log says nothing yet.
fn install_witcher(r: &Rig) {
    fs::create_dir_all(r._dir.path().join(WITCHER_FOLDER)).unwrap();
    let manifest = r._dir.path().join("home/.steam/steam/steamapps/appmanifest_292030.acf");
    fs::write(manifest, "\"AppState\" { \"installdir\" \"The Witcher 3\" }").unwrap();
}

fn launch_witcher(r: &Rig) -> std::path::PathBuf {
    launch_witcher_after(r, "")
}

/// The same with a log that already says `before`.
fn launch_witcher_after(r: &Rig, before: &str) -> std::path::PathBuf {
    let log = write_steam_log(r, before);
    install_witcher(r);
    let plan = LaunchPlan::SteamUri { app_id: "292030".into(), uri: "steam://rungameid/292030".into(), extras: Default::default() };
    r.launcher.launch(request("steam_292030", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    // Steam writes to its log once it is asked.
    wait_until("Steam asked", || !r.spawner.uris().is_empty());
    log
}

fn steam_names(log: &std::path::Path, pid: u32) {
    let line = format!("Game process added : AppID 292030 \"x\" ProcID {pid}\n");
    fs::OpenOptions::new().append(true).open(log).unwrap().write_all(line.as_bytes()).unwrap();
}

/// witcher3.exe (4400), run by `parent` from the game's folder.
fn start_witcher(r: &Rig, parent: u32) {
    r.procs.add_game_pid_in(&r._dir.path().join(WITCHER_FOLDER).join("bin").to_string_lossy(), 4400);
    r.procs.start(4400, "witcher3.exe", Some(parent));
}

/// The Witcher 3 on Windows: the program Steam starts (4242) opened a launcher outside the game's
/// folder (4300) and ended, and the user has been there for a while. Returns when it all started.
fn in_a_steam_games_own_launcher(r: &Rig) -> Instant {
    let log = launch_witcher(r);
    r.procs.start(4242, "REDprelauncher.exe", None);
    r.procs.start(4300, "REDlauncher.exe", Some(4242));
    let started = Instant::now();
    steam_names(&log, 4242);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
    std::thread::sleep(Duration::from_millis(50));
    r.procs.exit(4242);
    std::thread::sleep(Duration::from_millis(500));
    assert!(r.launcher.is_running("steam_292030"));
    started
}

#[test]
fn stop_closes_the_launcher_a_steam_game_opened_and_its_time_is_not_play_time() {
    use heronite_launch::runtime::StopOptions;
    let r = rig();
    let started = in_a_steam_games_own_launcher(&r);
    let (played, _) = r.launcher.played("steam_292030").unwrap();
    assert!(played + Duration::from_millis(300) < started.elapsed(), "{played:?} so far");
    // A page the user opened from the launcher stays open.
    r.procs.start(4310, "chrome.exe", Some(4300));
    r.procs.start(4311, "chrome.exe", Some(4310));
    r.launcher.stop_with("steam_292030", StopOptions { kill_steam_processes: true });
    let LaunchEvent::Exited { elapsed, stopped, .. } = next(&r.rx) else { panic!() };
    assert!(stopped);
    assert!(elapsed + Duration::from_millis(300) < started.elapsed(), "{elapsed:?}");
    assert_eq!(r.procs.signals().into_iter().map(|(pid, _)| pid).collect::<Vec<_>>(), [4300]);
}

#[test]
fn a_steam_game_started_from_its_own_launcher_is_found_after_a_restart_too() {
    let r = rig();
    let started = in_a_steam_games_own_launcher(&r);
    // Known without a checkpoint: this run of the app may crash.
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { pid: 4300, .. }));
    std::thread::sleep(Duration::from_millis(300));
    let (played, _) = again.played("steam_292030").unwrap();
    assert!(played + Duration::from_millis(700) < started.elapsed(), "still in the launcher: {played:?}");
    start_witcher(&r, 4300);
    wait_until("the game", || again.pid_of("steam_292030") == Some(4400));
    r.procs.exit(4300);
    std::thread::sleep(Duration::from_millis(400));
    assert!(again.is_running("steam_292030"));
    r.procs.exit(4400);
    let LaunchEvent::Exited { elapsed, .. } = next(&rx) else { panic!() };
    assert!(elapsed >= Duration::from_millis(400), "the game: {elapsed:?}");
    assert!(elapsed + Duration::from_millis(700) < started.elapsed(), "without the launcher: {elapsed:?}");
}

#[test]
fn a_program_of_steams_that_ended_before_it_was_seen_still_leads_to_the_game() {
    // It left the launcher open; or that was open before, and only Steam says there is a game to wait for.
    for launcher_parent in [Some(4242), None] {
        let r = rig();
        let log = launch_witcher(&r);
        r.procs.start(4300, "REDlauncher.exe", launcher_parent);
        if launcher_parent.is_some() {
            r.procs.set_start_ticks(4300, u64::MAX / 4);
        }
        r.procs.set_steam_running_app(Some(292030));
        steam_names(&log, 4242);
        // Longer than a game Steam does not start gets.
        std::thread::sleep(Duration::from_millis(900));
        r.procs.set_start_ticks(4400, u64::MAX / 2);
        start_witcher(&r, 4300);
        assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
        wait_until("the game", || r.launcher.pid_of("steam_292030") == Some(4400));
        r.procs.exit(4400);
        r.procs.set_steam_running_app(None);
        r.procs.exit(4300);
        let LaunchEvent::Exited { elapsed, .. } = next(&r.rx) else { panic!() };
        assert!(elapsed < Duration::from_millis(700), "without the wait: {elapsed:?}");
    }
}

#[test]
fn a_game_already_running_when_its_first_program_ends_is_what_a_restart_follows() {
    let r = rig();
    let log = launch_witcher(&r);
    r.procs.start(4242, "REDprelauncher.exe", None);
    steam_names(&log, 4242);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
    start_witcher(&r, 4242);
    r.procs.exit(4242);
    wait_until("the game", || r.launcher.pid_of("steam_292030") == Some(4400));
    wait_until("the game written down", || running_file(&r.paths)["sessions"]["steam_292030"]["tracked"]["pids"][0][0] == 4400);
}

#[test]
fn a_game_started_from_its_launcher_while_the_app_was_closed_is_followed() {
    let r = rig();
    in_a_steam_games_own_launcher(&r);
    let saved = fs::read(r.paths.local_library().join("running.json")).unwrap();
    closed(&r, &r.launcher);
    let waiting = |r: &Rig| {
        fs::write(r.paths.local_library().join("running.json"), &saved).unwrap();
        restarted(r)
    };
    // It started the game, and closed or stays open.
    start_witcher(&r, 4300);
    for launcher_closes in [false, true] {
        if launcher_closes {
            r.procs.exit(4300);
        }
        let (again, rx) = waiting(&r);
        assert_eq!(again.adopt(&mut |_| {}), 1);
        assert!(matches!(next(&rx), LaunchEvent::Running { pid: 4400, .. }));
        closed(&r, &again);
    }
    // The app closed while the first program ran: it did not see the launcher.
    let mut first: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    let tracked = &mut first["sessions"]["steam_292030"]["tracked"];
    tracked["pids"] = serde_json::json!([[4242, 0]]);
    tracked["handOn"].as_object_mut().unwrap().retain(|key, _| key != "launcher" && key != "goneMs");
    fs::write(r.paths.local_library().join("running.json"), first.to_string()).unwrap();
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { pid: 4400, .. }));
    closed(&r, &again);
    // Or it saw the launcher, and the game started long after it stopped waiting for it.
    let long_ago = |ms: u64| {
        let mut entry = serde_json::from_slice::<serde_json::Value>(&saved).unwrap();
        let session = &mut entry["sessions"]["steam_292030"];
        for at in ["/tracked/handOn/goneMs", "/monoStartMs"] {
            let value = session.pointer_mut(at).unwrap();
            *value = (value.as_u64().unwrap() - ms).into();
        }
        fs::write(r.paths.local_library().join("running.json"), entry.to_string()).unwrap();
        restarted(&r)
    };
    r.procs.set_start_ticks(4300, 0);
    r.procs.start(4300, "REDlauncher.exe", None);
    r.procs.set_start_ticks(4400, heronite_launch::procs::boot_ticks_now());
    assert_eq!(long_ago(60_000).0.adopt(&mut |_| {}), 0, "the open launcher alone says nothing by now");
    r.procs.set_start_ticks(4400, 0);
    r.procs.exit(4300);
    // After the computer started again nothing of it is left, whatever runs.
    let mut before = serde_json::from_slice::<serde_json::Value>(&saved).unwrap();
    before["sessions"]["steam_292030"]["startedAt"] = "2026-10-07T12:00:00.000Z".into();
    fs::write(r.paths.local_library().join("running.json"), before.to_string()).unwrap();
    assert_eq!(restarted(&r).0.adopt(&mut |_| {}), 0);
    // Neither runs: only what Steam says keeps it.
    r.procs.exit(4400);
    for (says, adopted) in [(None, 0), (Some(292030), 1)] {
        r.procs.set_steam_running_app(says);
        let (again, _rx) = waiting(&r);
        assert_eq!(again.adopt(&mut |_| {}), adopted, "{says:?}");
        closed(&r, &again);
    }
}

/// The app closed before the first program opened the launcher, and Steam no longer names the game.
#[test]
fn a_launcher_opened_while_the_app_was_closed_is_found() {
    let r = rig();
    let log = launch_witcher(&r);
    r.procs.start(4242, "REDprelauncher.exe", None);
    steam_names(&log, 4242);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
    wait_until("the game written down", || running_file(&r.paths)["sessions"].get("steam_292030").is_some());
    let saved = fs::read(r.paths.local_library().join("running.json")).unwrap();
    closed(&r, &r.launcher);
    r.procs.start(4300, "REDlauncher.exe", Some(4242));
    r.procs.start(4301, "chrome.exe", Some(4242));
    r.procs.exit(4242);
    fs::write(r.paths.local_library().join("running.json"), &saved).unwrap();
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { pid: 4300, .. }));
    start_witcher(&r, 4300);
    wait_until("the game", || again.pid_of("steam_292030") == Some(4400));
    std::thread::sleep(Duration::from_millis(300));
    // It crashes, and leaves its crash reporter open in its folder.
    r.procs.start(4500, "CrashReportClient.exe", Some(4400));
    r.procs.add_game_pid_in(&r._dir.path().join(WITCHER_FOLDER).to_string_lossy(), 4500);
    r.procs.exit(4400);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
}

/// The app closed right after the game did, while a mod editor of its folder stays open.
#[test]
fn a_mod_editor_left_open_after_the_game_is_not_followed_after_a_restart() {
    let r = rig();
    in_a_steam_games_own_launcher(&r);
    start_witcher(&r, 4300);
    wait_until("the game written down", || running_file(&r.paths)["sessions"]["steam_292030"]["tracked"]["pids"][0][0] == 4400);
    r.procs.start(4500, "editor.exe", None);
    r.procs.add_game_pid_in(&r._dir.path().join(WITCHER_FOLDER).to_string_lossy(), 4500);
    let mut saved = running_file(&r.paths);
    closed(&r, &r.launcher);
    r.procs.exit(4400);
    r.procs.exit(4300);
    // Played for a minute, and gone for a second.
    let session = &mut saved["sessions"]["steam_292030"];
    let now = heronite_launch::procs::monotonic_ms();
    session["monoStartMs"] = (now - 61_000).into();
    session["tracked"]["handOn"]["goneMs"] = (now - 1_000).into();
    fs::write(r.paths.local_library().join("running.json"), saved.to_string()).unwrap();
    assert_eq!(restarted(&r).0.adopt(&mut |_| {}), 0);
}

/// An old line of Steam's log names a process that ended; its id is another program's now.
#[test]
fn a_process_steam_said_ended_is_not_the_game_whatever_has_its_id() {
    let r = rig();
    r.procs.start(4242, "backup.exe", None);
    r.procs.start(4243, "backup-worker.exe", Some(4242));
    let before = "Game process added : AppID 292030 \"x\" ProcID 4242\nGame process removed: AppID 292030 \"x\" ProcID 4242\n";
    let log = launch_witcher_after(&r, before);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(r.launcher.pid_of("steam_292030"), None);
    r.procs.start(4300, "witcher3.exe", None);
    steam_names(&log, 4300);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4300, .. }));
    r.procs.exit(4300);
    std::thread::sleep(Duration::from_millis(100));
    assert_ne!(r.launcher.pid_of("steam_292030"), Some(4243));
}

#[test]
fn another_program_with_the_id_of_a_games_process_is_never_followed_nor_stopped() {
    use heronite_launch::runtime::StopOptions;
    let r = rig();
    let log = launch_witcher(&r);
    for pid in [4242, 4243] {
        r.procs.start(pid, "witcher3.exe", None);
        r.procs.set_start_ticks(pid, 100);
        steam_names(&log, pid);
    }
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("both", || running_file(&r.paths)["sessions"]["steam_292030"]["tracked"]["pids"].as_array().is_some_and(|p| p.len() == 2));
    r.procs.set_start_ticks(4242, 500);
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { pid: 4243, .. }));
    std::thread::sleep(Duration::from_millis(100));
    for launcher in [&r.launcher, &again] {
        launcher.stop_with("steam_292030", StopOptions { kill_steam_processes: true });
    }
    assert!(r.procs.signals().iter().all(|(pid, _)| *pid == 4243), "{:?}", r.procs.signals());
}

/// The same three steps with real programs (copies of Windows' own): the one Steam names is gone at
/// once, the launcher it leaves open runs from another folder, and the game from its own. Each goes
/// on when the test says so.
#[cfg(windows)]
#[test]
fn real_programs_of_a_steam_games_own_launcher_are_followed_to_the_game() {
    let dir = tempfile::tempdir().unwrap();
    let steam_path = dir.path().join("Steam");
    // `cmd` reads a `/` in a path as an option.
    let (game, elsewhere) = (steam_path.join(r"steamapps\common\The Witcher 3"), dir.path().join(r"Local\REDlauncher"));
    for folder in [game.join("bin"), elsewhere.clone(), steam_path.join("logs")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(steam_path.join("steamapps/appmanifest_292030.acf"), "\"AppState\" { \"installdir\" \"The Witcher 3\" }").unwrap();
    let log = steam_path.join("logs/console_log.txt");
    fs::write(&log, "").unwrap();
    let cmd = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/cmd.exe");
    let (prelauncher, launcher_exe, game_exe) =
        (game.join("REDprelauncher.exe"), elsewhere.join("REDlauncher.exe"), game.join(r"bin\witcher3.exe"));
    for exe in [&prelauncher, &launcher_exe, &game_exe] {
        fs::copy(&cmd, exe).unwrap();
    }
    // Each waits for a file of its own, for a minute at most.
    let go = |name: &str| dir.path().join(name);
    let wait =
        |file: &std::path::Path| format!("@for /L %%i in (1,1,60) do @if not exist \"{}\" ping -n 2 127.0.0.1 >nul\r\n", file.display());
    let script = |path: std::path::PathBuf, text: String| {
        fs::write(&path, text).unwrap();
        path
    };
    let play = script(game.join(r"bin\play.bat"), wait(&go("quit")));
    let run_game = format!("@\"{}\" /C \"{}\"\r\n", game_exe.display(), play.display());
    let launcher_bat = script(elsewhere.join("launcher.bat"), wait(&go("play")) + &run_game + &wait(&go("close")));
    let open = format!("@start \"\" /B \"{}\" /C \"{}\"\r\n", launcher_exe.display(), launcher_bat.display());
    let open = script(game.join("open.bat"), open + &wait(&go("opened")));

    let locator =
        SteamLocator { home: dir.path().into(), steam_path: steam_path.clone(), system_roots: vec![], platform_roots: vec![steam_path] };
    let (tx, rx) = channel();
    let cfg = SteamWaitConfig { gone: Duration::from_secs(2), helper: Duration::from_secs(1), ..Default::default() };
    let cfg = LauncherConfig { steam: cfg, min_session_seconds: 0, ..Default::default() };
    let paths = DataPaths::at(dir.path().join("data"));
    let launcher = Launcher::new(paths, locator, Arc::new(FakeSpawner::new()), Arc::new(SystemProcs), cfg, tx);
    let plan = LaunchPlan::SteamUri { app_id: "292030".into(), uri: "steam://rungameid/292030".into(), extras: Default::default() };
    launcher.launch(request("steam_292030", plan)).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));

    let comm = |pid: u32| SystemProcs.comm(pid).unwrap_or_default().to_lowercase();
    let runs = |name: &str| SystemProcs.prefix_programs("", None).iter().any(|p| p.name == name);
    let long = |what: &str, cond: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !cond() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let mut first = std::process::Command::new(&prelauncher).arg("/C").arg(&open).stdin(std::process::Stdio::null()).spawn().unwrap();
    steam_names(&log, first.id());
    let LaunchEvent::Running { pid, .. } = next_within(&rx, Duration::from_secs(30)) else { panic!() };
    assert_eq!(pid, first.id());
    long("the launcher", &|| runs("redlauncher.exe"));
    fs::write(go("opened"), "").unwrap();
    first.wait().unwrap();
    std::thread::sleep(Duration::from_secs(4));
    assert!(launcher.is_running("steam_292030"), "the user is in the launcher");
    let (before, _) = launcher.played("steam_292030").unwrap();

    fs::write(go("play"), "").unwrap();
    long("the game", &|| launcher.pid_of("steam_292030").is_some_and(|pid| comm(pid) == "witcher3.exe"));
    let (at_game, _) = launcher.played("steam_292030").unwrap();
    assert!(at_game < before + Duration::from_secs(3), "the launcher's time is not play time: {before:?}, {at_game:?}");
    let playing = Instant::now();
    std::thread::sleep(Duration::from_secs(4));
    fs::write(go("quit"), "").unwrap();
    // The launcher is still open.
    let LaunchEvent::Exited { elapsed, .. } = next_within(&rx, Duration::from_secs(30)) else { panic!() };
    assert!(runs("redlauncher.exe") && !runs("witcher3.exe"));
    assert!(elapsed >= Duration::from_secs(4), "{elapsed:?}");
    assert!(elapsed <= at_game + playing.elapsed(), "{elapsed:?} of {at_game:?} and {:?}", playing.elapsed());
    fs::write(go("close"), "").unwrap();
}

/// Asked to close Steam after the game, Heronite does not while Steam says a game runs (Windows,
/// where no `reaper` shows it).
#[test]
fn steam_stays_open_after_the_game_while_it_says_another_one_runs() {
    for (running, closed) in [(None, true), (Some(620), false)] {
        let r = rig();
        let log = write_steam_log(&r, "");
        let closes = serde_json::json!({ "defaultSettings": { heronite_launch::steam::KEY_CLOSE_AFTER_GAME: true } });
        fs::create_dir_all(r.paths.global_config().parent().unwrap()).unwrap();
        fs::write(r.paths.global_config(), closes.to_string()).unwrap();
        let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
        r.launcher.launch(request("steam_400", plan)).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
        r.procs.start(4242, "game.exe", None);
        fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 \"x\" ProcID 4242\n").unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
        // Steam opened with the launch: it runs from here.
        r.procs.start(77, if cfg!(windows) { "steam.exe" } else { "steam" }, None);
        fs::write(r._dir.path().join("home/.steam/steam.pid"), "77").unwrap();
        r.procs.set_steam_running_app(running);
        r.procs.exit(4242);
        assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
        let asked = || r.spawner.uris().iter().any(|u| u == "steam://exit");
        if closed {
            wait_until("Steam asked to close", asked);
        } else {
            std::thread::sleep(Duration::from_millis(400));
            assert!(!asked(), "Steam runs {running:?}");
        }
    }
}

/// A Flatpak Steam's log names the game by its pid in the sandbox, and Flatpak's portal starts the
/// game, in a sandbox beside Steam's: Stop closes it though it is no child of the process named.
#[cfg(target_os = "linux")]
#[test]
fn stop_closes_a_game_a_flatpak_steam_runs_in_a_sandbox_beside_its_own() {
    use heronite_launch::runtime::StopOptions;
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("heroic"));
    let home = dir.path().join("home");
    let root = heronite_data::steam_roots::flatpak_steam_root(&home);
    let log = root.join("logs/console_log.txt");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "").unwrap();
    let steam = SteamLocator { home, steam_path: root.clone(), system_roots: vec![], platform_roots: vec![root] };
    let (tx, rx) = channel();
    let procs = Arc::new(FakeProcs::new());
    let launcher = Launcher::new(paths, steam, Arc::new(FakeSpawner::new()), procs.clone(), fast_cfg(), tx);
    // (pid here, pid in the sandbox, name, parent, the app in its environment)
    for (pid, inside, comm, parent, app) in [
        (81000, 12, "steam", None, None),
        (81234, 57, "reaper", Some(81000), None),
        (82000, 60, "pv-adverb", None, Some("400")),
        (82001, 61, "game", Some(82000), Some("400")),
        (83000, 70, "other-game", None, Some("4000")),
    ] {
        procs.start(pid, comm, parent);
        procs.set_sandboxed_steam_pid(inside, pid);
        if let Some(app) = app {
            procs.set_env_var(pid, "SteamAppId", app);
        }
    }
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
    launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 \"x\" ProcID 57\n").unwrap();
    let LaunchEvent::Running { pid, .. } = next(&rx) else { panic!() };
    assert_eq!(pid, 81234);

    launcher.stop_with("steam_400", StopOptions { kill_steam_processes: true });
    let told: std::collections::BTreeSet<u32> = procs.signals().into_iter().map(|(pid, _)| pid).collect();
    assert_eq!(told, [81234, 82000, 82001].into(), "the game, not Steam nor another game");
}

/// A game of the Flatpak Steam, with a native Steam installed too and running: the Flatpak gets the
/// link, and is the one closed after the game.
#[cfg(target_os = "linux")]
#[test]
fn with_two_steams_the_one_with_the_game_is_asked_and_closed() {
    use heronite_data::steam_roots::{flatpak_steam_root, SteamKind};
    use heronite_launch::probe::FakeProbe;
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("heroic"));
    fs::create_dir_all(dir.path().join("heroic")).unwrap();
    let config = r#"{"defaultSettings":{"heroniteCloseSteamAfterGame":true,"heroniteStartSteamSilent":false}}"#;
    fs::write(paths.global_config(), config).unwrap();
    let home = dir.path().join("home");
    let (native, flatpak) = (home.join(".local/share/Steam"), flatpak_steam_root(&home));
    for folder in [native.join("config"), flatpak.join("config"), flatpak.join("steamapps"), flatpak.join("logs")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(flatpak.join("steamapps/appmanifest_400.acf"), r#""AppState" { "appid" "400" "StateFlags" "4" }"#).unwrap();
    let log = flatpak.join("logs/console_log.txt");
    fs::write(&log, "").unwrap();
    let steam = SteamLocator {
        home: home.clone(),
        steam_path: native.clone(),
        system_roots: vec![],
        platform_roots: vec![native, flatpak.clone()],
    };
    let (tx, rx) = channel();
    let (spawner, procs) = (Arc::new(FakeSpawner::new()), Arc::new(FakeProcs::new()));
    let launcher = Launcher::new(paths, steam, spawner.clone(), procs.clone(), fast_cfg(), tx);
    let probe =
        FakeProbe::new(home.to_str().unwrap()).with_bin("steam", "/usr/bin/steam").with_bin("com.valvesoftware.Steam", "/exports/steam");
    launcher.set_prep_services(PrepServices { probe: Arc::new(probe), ..Default::default() });
    procs.set_running_steams(&[SteamKind::Native]);

    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() };
    launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    wait_until("uri opened", || spawner.uris() == ["steam://rungameid/400"]);
    procs.set_running_steams(&[SteamKind::Native, SteamKind::Flatpak]);
    procs.start(7777, "game", None);
    procs.set_sandboxed_steam_pid(57, 7777);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 57\n").unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    procs.exit(7777);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    wait_until("Steam closed", || spawner.uris().last().is_some_and(|u| u == "steam://exit"));
    assert_eq!(spawner.steam_installs(), [Some(flatpak.clone()), Some(flatpak)]);
}

/// A software tool listed with the games opens and is over at once: nothing is tracked, played or
/// written down.
#[test]
fn software_opens_and_leaves_no_history() {
    use heronite_data::models::LocalGameMeta;
    use heronite_data::software::{Launch, LAUNCH_KEY, LAUNCH_KIND, SOURCE};
    let r = rig();
    let launch = Launch { target: "obs".into(), ..Default::default() };
    let game = heronite_data::models::GameInfo { runner: "sideload".into(), app_name: "software_1".into(), ..Default::default() };
    let mut meta = LocalGameMeta { source: SOURCE.into(), launch_kind: LAUNCH_KIND.into(), ..Default::default() };
    let ctx = heronite_launch::plan::PlanContext::load(&r.paths);
    let probe = heronite_launch::probe::FakeProbe::new("/h");
    let plan = |meta: &LocalGameMeta| heronite_launch::plan::build_plan(&ctx, &probe, &game, Some(meta), &Default::default());
    assert!(matches!(plan(&meta), LaunchPlan::Unavailable(_)));
    meta.extra.insert(LAUNCH_KEY.into(), serde_json::to_value(&launch).unwrap());

    r.launcher.launch(request("software_1", plan(&meta))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    let LaunchEvent::Exited { record, elapsed, .. } = next(&r.rx) else { panic!() };
    assert!(record.is_none() && elapsed.is_zero());
    assert_eq!(r.spawner.software(), [launch]);
    assert!(!r.launcher.is_running("software_1"));
    assert!(!r.paths.timestamps().exists() && !r.paths.sessions().exists());
}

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
    // As on Linux, where nothing is waited for once the game is gone.
    let mut cfg = fast_cfg();
    cfg.steam.handed_on = false;
    let launcher = Launcher::new(paths.clone(), steam, spawner.clone(), procs.clone(), cfg, tx);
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
        ..Default::default()
    };
    let plan = LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras };
    r.launcher.launch(request("steam_400", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    wait_until("script before", || r.spawner.spawned().len() == 1);
    assert_eq!(r.spawner.spawned()[0].program, before);
    std::thread::sleep(Duration::from_millis(50));
    assert!(r.spawner.uris().is_empty());
    r.spawner.finish(0, 0);
    wait_until("uri opened", || r.spawner.uris() == ["steam://rungameid/400"]);

    r.procs.start(7777, "reaper", None);
    fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"Game process added : AppID 400 x ProcID 7777\n").unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    wait_until("trainer", || r.spawner.spawned().len() == 2);
    assert_eq!(r.spawner.spawned()[1].program, trainer);
    r.procs.exit(7777);
    wait_until("script after", || r.spawner.spawned().len() == 3);
    assert!(r.spawner.handle(1).unwrap().lock().unwrap().terminated, "the trainer closed with the game");
    assert_eq!(r.spawner.spawned()[2].program, after);
    // Played again from Steam meanwhile: this session does not take it in, the next one can.
    count_outside(&r, true);
    r.procs.start(7778, "reaper", None);
    let app = RunningApp { app_id: "400".into(), pids: [7778].into(), ..Default::default() };
    let follow = || r.launcher.follow_outside(&outside("steam_400"), &app, &Tracking::default(), &mut |_| {});
    assert!(!follow());
    r.spawner.finish(2, 0);
    let LaunchEvent::Exited { record, .. } = next(&r.rx) else { panic!() };
    assert!(record.unwrap().session_recorded);
    wait_until("the session over", || !r.launcher.is_running("steam_400"));
    assert!(follow());
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 7778, .. }));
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
    let log = fs::read_to_string(paths.root.join("logs/games/g_sideload/launch.log")).unwrap();
    assert!(log.contains("hello from the game") && log.contains("oops"), "{log}");
    assert!(log.contains("Launching \"g title\" (sideload)"), "{log}");
    assert!(log.contains("Game Output:") && log.contains("exited with code 3"), "{log}");
}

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

#[cfg(unix)]
#[test]
fn real_stop_kills_the_whole_tree() {
    let (_d, _paths, launcher, rx) = real_rig();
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

fn outside(app_name: &str) -> AdoptedGame {
    AdoptedGame { app_name: app_name.into(), runner: "steam".into(), title: "Portal".into(), outside: true }
}

/// A game the user started from Steam: its session is one like the others, with where it came from, and
/// goes on after the app starts again.
#[test]
fn a_steam_game_started_outside_has_a_session_from_when_it_was_seen() {
    let r = rig();
    count_outside(&r, true);
    fs::create_dir_all(r.paths.timestamps().parent().unwrap()).unwrap();
    fs::write(r.paths.timestamps(), r#"{"steam_400": {"firstPlayed": "", "lastPlayed": "", "totalPlayed": 90}}"#).unwrap();
    r.procs.start(500, "hl2.exe", None);
    let mut told = Vec::new();
    let app = RunningApp { app_id: "400".into(), pids: [500].into(), ..Default::default() };
    let mut follow =
        |launcher: &Launcher| launcher.follow_outside(&outside("steam_400"), &app, &Tracking::default(), &mut |g| told.push(g.clone()));
    assert!(follow(&r.launcher));
    assert_eq!(next(&r.rx), LaunchEvent::Running { app_name: "steam_400".into(), pid: 500 });
    assert!(follow(&r.launcher));
    assert!(r.rx.recv_timeout(Duration::from_millis(100)).is_err(), "followed already");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.launcher.checkpoint_all(), 1);

    let saved = fs::read(r.paths.local_library().join("running.json")).unwrap();
    count_outside(&r, true);
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |g| assert!(g.outside)), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { pid: 500, .. }));
    r.procs.exit(500);
    let LaunchEvent::Exited { elapsed, stopped, .. } = next(&rx) else { panic!() };
    assert!(!stopped && elapsed >= Duration::from_millis(300) && elapsed < Duration::from_secs(3), "{elapsed:?}");
    let file: SessionsFile = json_store::read(&r.paths.sessions()).unwrap();
    let sessions = &file.sessions["steam_400"];
    assert_eq!(sessions.iter().map(|s| s.source.as_str()).collect::<Vec<_>>(), ["outside"], "one session, not two");
    let total = json_store::read_value(&r.paths.timestamps()).unwrap();
    assert_eq!(total["steam_400"]["totalPlayed"], 90, "less than a minute more");
    assert_eq!(told, [outside("steam_400")]);

    // Turned off while the app was closed: it is not followed again.
    r.procs.start(500, "hl2.exe", None);
    fs::write(r.paths.local_library().join("running.json"), saved).unwrap();
    count_outside(&r, false);
    assert_eq!(restarted(&r).0.adopt(&mut |_| {}), 0);
}

fn count_outside(r: &Rig, on: bool) {
    let settings = serde_json::json!({ "defaultSettings": { heronite_launch::KEY_OUTSIDE_GAMES: on } });
    json_store::write(&r.paths.global_config(), &settings).unwrap();
}

#[test]
fn steam_only_and_per_game_exclusions_are_respected_even_if_a_scan_was_in_progress() {
    let r = rig();
    r.procs.start(500, "hl2.exe", None);
    let app = RunningApp { app_id: "400".into(), pids: [500].into(), ..Default::default() };
    let follow = || r.launcher.follow_outside(&outside("steam_400"), &app, &Tracking::default(), &mut |_| {});
    assert!(follow());
    assert!(!r.launcher.is_running("steam_400"), "off by default");
    count_outside(&r, true);
    let exclude = |ignore_outside| {
        heronite_data::game_actions::set_tracking(&r.paths, "steam_steam_400", &Tracking { ignore_outside, ..Default::default() }).unwrap()
    };
    exclude(true);
    assert!(follow());
    assert!(!r.launcher.is_running("steam_400"), "opted out since the scan");
    exclude(false);
    assert!(follow());
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 500, .. }));
    r.launcher.end_outside(None, true);
    assert!(r.rx.recv_timeout(Duration::from_millis(80)).is_err());
    r.launcher.end_outside(Some("steam_400"), false);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { stopped: true, .. }));
    assert!(r.procs.is_alive(500));
    assert!(r.procs.signals().is_empty());
}

/// The Witcher 3 started from Steam on Windows: what Steam started opened the launcher and ended before
/// it was looked at.
#[test]
fn a_game_started_outside_is_followed_from_its_own_launcher() {
    let r = rig();
    count_outside(&r, true);
    install_witcher(&r);
    let app = RunningApp { app_id: "292030".into(), ended: [4242].into(), since: 100, ..Default::default() };
    let follow = || r.launcher.follow_outside(&outside("steam_292030"), &app, &Tracking::default(), &mut |_| {});
    // Of the game's folder and open since before it: 4242 was running when it was seen, and is not now.
    open_mod_tool(&r, 50);
    let seen = RunningApp { app_id: "292030".into(), pids: [4242].into(), since: 100, named: 100, ..Default::default() };
    let follow_seen = || r.launcher.follow_outside(&outside("steam_292030"), &seen, &Tracking::default(), &mut |_| {});
    assert!(!follow() && !follow_seen(), "nothing of it runs yet");
    assert!(!r.launcher.is_running("steam_292030"));
    r.procs.start(4300, "REDlauncher.exe", Some(4242));
    r.procs.set_start_ticks(4300, 200);
    assert!(follow_seen());
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4300, .. }));
    std::thread::sleep(Duration::from_millis(400));
    assert!(r.launcher.played("steam_292030").unwrap().0 < Duration::from_millis(200), "the launcher is not play time");
    assert!(!follow() && !follow_seen(), "the session may end before another launch of the game shows up");
    r.procs.set_start_ticks(4400, 300);
    start_witcher(&r, 4300);
    wait_until("the game", || r.launcher.pid_of("steam_292030") == Some(4400));
    wait_until("the launch taken in", follow);
    r.procs.exit(4400);
    r.procs.exit(4300);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

/// Windows would close it at once, with what the user has open. On Linux all that Steam's own process
/// holds has to close, or the game goes on for Steam.
#[test]
fn stop_leaves_a_browser_the_game_opened_alone_where_steam_does_not_wait_for_it() {
    use heronite_launch::runtime::StopOptions;
    for (handed_on, closed) in [(true, vec![4242]), (false, vec![4242, 4300, 4301])] {
        let mut cfg = fast_cfg();
        cfg.steam.handed_on = handed_on;
        let r = rig_with(cfg);
        let log = launch_witcher(&r);
        r.procs.start(4242, "witcher3.exe", None);
        steam_names(&log, 4242);
        assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
        // One that Steam names, and one that it does not.
        r.procs.start(4300, "chrome.exe", None);
        r.procs.start(4301, "msedge.exe", Some(4242));
        steam_names(&log, 4300);
        wait_until("the session to include the browser Steam named", || {
            r.launcher.checkpoint_all();
            running_file(&r.paths)["sessions"]["steam_292030"]["tracked"]["pids"][1][0] == 4300
        });
        r.launcher.stop_with("steam_292030", StopOptions { kill_steam_processes: true });
        assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
        let signals: std::collections::BTreeSet<u32> = r.procs.signals().into_iter().map(|(pid, _)| pid).collect();
        assert_eq!(signals.into_iter().collect::<Vec<_>>(), closed);
    }
}

/// "Back to game" looks for its window from the session's process.
#[test]
fn a_browser_the_launcher_left_beside_the_game_is_not_the_process_of_the_session() {
    let r = rig();
    let log = launch_witcher(&r);
    r.procs.start(4242, "launcher.exe", None);
    steam_names(&log, 4242);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
    r.procs.start(5200, "chrome.exe", Some(4242));
    r.procs.start(7200, "witcher3.exe", Some(4242));
    steam_names(&log, 5200);
    steam_names(&log, 7200);
    std::thread::sleep(Duration::from_millis(100));
    r.procs.exit(4242);
    wait_until("the game", || r.launcher.pid_of("steam_292030") == Some(7200));
}

/// Its id is the lowest: the app follows the game again, or saw both of them at once.
#[test]
fn stop_leaves_a_browser_or_store_client_open_that_was_there_from_the_first_look() {
    use heronite_launch::runtime::StopOptions;
    for restarts in [false, true] {
        let r = rig();
        let log = launch_witcher(&r);
        r.procs.start(3100, if restarts { "chrome.exe" } else { "upc.exe" }, None);
        if !restarts {
            r.procs.set_program_path(3100, r"C:\Program Files (x86)\Ubisoft\Ubisoft Game Launcher\upc.exe");
        }
        r.procs.start(6000, "witcher3.exe", None);
        let line = |pid: u32| format!("Game process added : AppID 292030 \"x\" ProcID {pid}\n");
        fs::OpenOptions::new().append(true).open(&log).unwrap().write_all((line(3100) + &line(6000)).as_bytes()).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
        std::thread::sleep(Duration::from_millis(100));
        let stop = |app: &Launcher, rx: &Receiver<LaunchEvent>| {
            app.stop_with("steam_292030", StopOptions { kill_steam_processes: true });
            assert!(matches!(next(rx), LaunchEvent::Exited { .. }));
        };
        if restarts {
            r.launcher.checkpoint_all();
            let file = r.paths.local_library().join("running.json");
            let left = fs::read(&file).unwrap();
            closed(&r, &r.launcher);
            fs::write(&file, left).unwrap();
            let (again, rx) = restarted(&r);
            assert_eq!(again.adopt(&mut |_| {}), 1);
            assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
            std::thread::sleep(Duration::from_millis(100));
            stop(&again, &rx);
        } else {
            stop(&r.launcher, &r.rx);
        }
        assert_eq!(r.procs.signals().into_iter().map(|(pid, _)| pid).collect::<Vec<_>>(), [6000]);
    }
}

/// The launcher closed, and only a browser it opened is left of what Steam named.
#[test]
fn stop_leaves_a_browser_open_while_the_chosen_program_is_waited_for_and_closes_that_one_whatever_its_name() {
    use heronite_launch::runtime::StopOptions;
    for chosen_runs in [false, true] {
        let mut cfg = fast_cfg();
        cfg.steam.chosen = Duration::from_secs(30);
        let r = rig_with(cfg);
        let log = write_steam_log(&r, "");
        let extras = SteamExtras { tracking: chosen("/games/zen/zen.exe"), ..Default::default() };
        let plan = LaunchPlan::SteamUri { app_id: "292030".into(), uri: "steam://rungameid/292030".into(), extras };
        r.launcher.launch(request("steam_292030", plan)).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
        wait_until("Steam asked", || !r.spawner.uris().is_empty());
        r.procs.start(4242, "launcher.exe", None);
        steam_names(&log, 4242);
        assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
        r.procs.start(4300, "chrome.exe", None);
        steam_names(&log, 4300);
        std::thread::sleep(Duration::from_millis(100));
        r.procs.exit(4242);
        if chosen_runs {
            start_at(&r, 4400, "/games/zen/zen.exe");
            wait_until("the chosen program", || r.launcher.pid_of("steam_292030") == Some(4400));
        }
        std::thread::sleep(Duration::from_millis(100));
        r.launcher.stop_with("steam_292030", StopOptions { kill_steam_processes: true });
        assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
        let signals: Vec<u32> = r.procs.signals().into_iter().map(|(pid, _)| pid).collect();
        assert_eq!(signals, if chosen_runs { vec![4400] } else { Vec::new() });
    }
}

/// ScriptMerger.exe (3000), run from the game's folder by the user.
fn open_mod_tool(r: &Rig, ticks: u64) {
    r.procs.add_game_pid_in(&r._dir.path().join(WITCHER_FOLDER).to_string_lossy(), 3000);
    r.procs.start(3000, "ScriptMerger.exe", None);
    r.procs.set_start_ticks(3000, ticks);
}

/// All of what Steam named ended before it was looked at, so when it started is only roughly known.
#[test]
fn a_program_opened_about_when_a_missed_launch_began_is_only_the_game_when_that_started_it() {
    use heronite_launch::runtime::StopOptions;
    for (pid, name) in [(4300, "REDlauncher.exe"), (4400, "witcher3.exe")] {
        let r = rig();
        count_outside(&r, true);
        install_witcher(&r);
        open_mod_tool(&r, 145);
        let app = RunningApp { app_id: "292030".into(), ended: [4242].into(), since: 100, named: 150, ..Default::default() };
        let follow = |tracking: &Tracking| r.launcher.follow_outside(&outside("steam_292030"), &app, tracking, &mut |_| {});
        assert!(!follow(&Tracking::default()));
        let only_started = Tracking { by: TrackBy::Started, ..Default::default() };
        assert!(follow(&only_started) && !r.launcher.is_running("steam_292030"), "the program that is the game is over");
        r.procs.start(pid, name, Some(4242));
        r.procs.set_start_ticks(pid, 140);
        if name == "witcher3.exe" {
            r.procs.add_game_pid_in(&r._dir.path().join(WITCHER_FOLDER).to_string_lossy(), pid);
        }
        assert!(follow(&Tracking::default()));
        assert_eq!(next(&r.rx), LaunchEvent::Running { app_name: "steam_292030".into(), pid });
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(r.launcher.pid_of("steam_292030"), Some(pid));
        // Closed by the user, or soon by itself: the mod tool is not what it became.
        let stopped = name == "REDlauncher.exe";
        if stopped {
            r.launcher.stop_with("steam_292030", StopOptions { kill_steam_processes: true });
        } else {
            r.procs.exit(pid);
        }
        assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
        let signals: Vec<u32> = r.procs.signals().into_iter().map(|(pid, _)| pid).collect();
        assert_eq!(signals, if stopped { vec![pid] } else { Vec::new() });
    }
}

/// Played, closed and started again from Steam at once: its launcher is open when the app closes.
#[test]
fn a_second_launch_in_a_session_goes_on_after_a_restart_without_what_was_opened_before_it() {
    let mut cfg = fast_cfg();
    cfg.steam.pre_launcher = Duration::from_millis(100);
    cfg.steam.gone = Duration::from_secs(2);
    let r = rig_with(cfg);
    let log = launch_witcher(&r);
    let start = |pid: u32, name: &str, parent: Option<u32>, ticks: u64| {
        r.procs.start(pid, name, parent);
        r.procs.set_start_ticks(pid, ticks);
    };
    start(4242, "witcher3.exe", None, 100);
    steam_names(&log, 4242);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
    open_mod_tool(&r, 150);
    std::thread::sleep(Duration::from_millis(300));
    r.procs.exit(4242);
    start(4500, "REDprelauncher.exe", None, 200);
    start(4501, "REDlauncher.exe", Some(4500), 210);
    steam_names(&log, 4500);
    let saved = |what: &str| running_file(&r.paths)["sessions"]["steam_292030"]["tracked"]["handOn"][what].clone();
    wait_until("the second launch", || saved("since") == 200);
    r.procs.exit(4500);
    wait_until("its launcher", || saved("launcher") == serde_json::json!([[4501, 210]]));
    let file = r.paths.local_library().join("running.json");
    let left = fs::read(&file).unwrap();
    closed(&r, &r.launcher);
    fs::write(&file, left).unwrap();
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { pid: 4501, .. }));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(again.pid_of("steam_292030"), Some(4501));
    start(4400, "witcher3.exe", Some(4501), 220);
    r.procs.add_game_pid_in(&r._dir.path().join(WITCHER_FOLDER).to_string_lossy(), 4400);
    wait_until("the game", || again.pid_of("steam_292030") == Some(4400));
}

/// On Linux too: Steam's process lasts until the launcher closes, long after the program that is the game.
#[test]
fn a_session_that_waits_for_the_chosen_program_takes_in_the_launch_it_waits_in() {
    let mut cfg = fast_cfg();
    cfg.steam.handed_on = false;
    let r = rig_with(cfg);
    let log = write_steam_log(&r, "");
    let extras = SteamExtras { tracking: chosen("/games/w3/witcher3.exe"), ..Default::default() };
    let plan = LaunchPlan::SteamUri { app_id: "292030".into(), uri: "steam://rungameid/292030".into(), extras };
    r.launcher.launch(request("steam_292030", plan)).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    wait_until("Steam asked", || !r.spawner.uris().is_empty());
    r.procs.start(4242, "reaper", None);
    steam_names(&log, 4242);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
    std::thread::sleep(Duration::from_millis(100));
    let takes_in = |pid: u32| r.launcher.takes_in(&RunningApp { app_id: "292030".into(), pids: [pid].into(), ..Default::default() });
    assert_eq!((takes_in(4242), takes_in(4243)), (Some(true), Some(false)));
    start_at(&r, 4400, "/games/w3/witcher3.exe");
    wait_until("the game", || r.launcher.pid_of("steam_292030") == Some(4400));
    r.procs.exit(4400);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn a_steam_game_heronite_started_is_not_followed_a_second_time() {
    let r = rig();
    let log = launch_witcher(&r);
    r.procs.start(4242, "witcher3.exe", None);
    let app = RunningApp { app_id: "292030".into(), pids: [4242].into(), ..Default::default() };
    // Before Heronite itself saw it run, and under another entry of the same Steam copy.
    for app_name in ["steam_292030", "gog_1207664663"] {
        assert!(r.launcher.follow_outside(&outside(app_name), &app, &Tracking::default(), &mut |_| panic!()));
    }
    steam_names(&log, 4242);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 4242, .. }));
    assert_eq!(r.launcher.running_apps(), ["steam_292030"]);
}

fn chosen(target: &str) -> Tracking {
    Tracking { by: TrackBy::Chosen, target: target.into(), ..Default::default() }
}

/// A process running from `path`, wherever it came from.
fn start_at(r: &Rig, pid: u32, path: &str) {
    r.procs.start(pid, path.rsplit('/').next().unwrap(), None);
    r.procs.set_program_path(pid, path);
}

#[test]
fn the_program_the_user_chose_is_the_session_whatever_the_launcher_does() {
    for launcher_closes in [false, true] {
        let r = rig();
        let mut plan = process_plan("launcher.exe", &[]);
        plan.game_folder = Some("/games/G".into());
        plan.tracking = chosen("/elsewhere/game.exe");
        plan.wait_after_exit = Some(process_plan("wineserver", &["--wait"]).command);
        r.procs.start(40_001, "launcher.exe", None);
        r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
        assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
        // Of the game's folder, but not the program chosen.
        start_in(&r, "/games/G", 890, "tool.exe");
        if launcher_closes {
            r.procs.exit(40_001);
            r.spawner.finish(0, 0);
        }
        std::thread::sleep(Duration::from_millis(300));
        let (played, _) = r.launcher.played("g").unwrap();
        assert_eq!(played, Duration::ZERO, "waiting is not play time");
        start_at(&r, 900, "/elsewhere/game.exe");
        wait_until("the game", || r.launcher.pid_of("g") == Some(900));
        std::thread::sleep(Duration::from_millis(300));
        r.procs.exit(900);
        let LaunchEvent::Exited { elapsed, stopped, .. } = next(&r.rx) else { panic!() };
        assert!(!stopped && elapsed >= Duration::from_millis(300) && elapsed < Duration::from_millis(700), "{elapsed:?}");
        let launcher = r.spawner.handle(0).unwrap();
        assert!(!launcher.lock().unwrap().terminated, "the launcher is left alone");
        assert!(r.procs.signals().is_empty());
    }
}

#[test]
fn a_chosen_program_that_never_runs_ends_the_session_and_says_so() {
    let r = rig();
    let mut plan = process_plan("launcher.exe", &[]);
    plan.tracking = chosen("/games/G/gone.exe");
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Status { warning: true, .. }));
    let LaunchEvent::Exited { elapsed, .. } = next(&r.rx) else { panic!() };
    assert_eq!(elapsed, Duration::ZERO);
}

#[test]
fn a_chosen_program_is_followed_after_a_restart_and_stopped_wherever_it_runs() {
    let r = rig();
    r.procs.start(40_001, "launcher.exe", None);
    let mut plan = process_plan("launcher.exe", &[]);
    plan.tracking = chosen("/elsewhere");
    let trainer = "/elsewhere/Trainer.exe".to_string();
    // Not due before the test ends.
    plan.companions = vec![CompanionPlan { path: trainer, delay: Duration::from_secs(60), ..Default::default() }];
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    // The launcher is open for a while: the next run of the app does not count it either.
    let session = &running_file(&r.paths)["sessions"]["g"];
    assert_eq!(session["tracked"]["goneMs"], session["monoStartMs"]);
    std::thread::sleep(Duration::from_millis(400));
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    std::thread::sleep(Duration::from_millis(200));
    let (played, _) = again.played("g").unwrap();
    assert!(played < Duration::from_millis(300), "{played:?}");
    start_at(&r, 900, "/elsewhere/bin/game.exe");
    start_at(&r, 901, "/elsewhere/bin/UnityCrashHandler64.exe");
    start_at(&r, 902, "/elsewhere/Trainer.exe");
    wait_until("the game", || r.launcher.pid_of("g") == Some(900));
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    // The launcher closing says nothing: the game goes on.
    r.procs.exit(40_001);
    wait_until("the game again", || again.pid_of("g") == Some(900));
    assert!(again.stop("g"));
    wait_until("the game asked to close", || r.procs.signals().iter().any(|(pid, _)| *pid == 900));
    assert!(r.procs.signals().iter().all(|(pid, _)| *pid != 901 && *pid != 902));
    r.procs.exit(900);
    assert!(matches!(next(&rx), LaunchEvent::Exited { stopped: true, .. }));
}

/// The game was played and closed while the app was closed; its launcher, still open hours later, does
/// not bring the session back.
#[test]
fn a_launcher_left_open_does_not_bring_back_the_program_the_user_chose() {
    let r = rig();
    r.procs.start(40_001, "launcher.exe", None);
    let mut plan = process_plan("launcher.exe", &[]);
    plan.tracking = chosen("/elsewhere/game.exe");
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    start_at(&r, 900, "/elsewhere/game.exe");
    wait_until("the game written down", || running_file(&r.paths)["sessions"]["g"]["tracked"]["found"][0][0] == 900);
    r.procs.exit(900);
    assert_eq!(restarted(&r).0.adopt(&mut |_| {}), 0);
}

/// Lutris hands the game to its open window and ends: that was the program Heronite started.
#[test]
fn only_the_program_started_is_not_what_it_hands_the_game_to() {
    let r = rig();
    let mut plan = process_plan("lutris", &[]);
    plan.handoff = Some(Handoff { folder: Some("/games/G".into()), exit_ignored: true, ..Default::default() });
    plan.tracking = Tracking { by: TrackBy::Started, ..Default::default() };
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    start_in(&r, "/games/G", 900, "game.exe");
    r.spawner.finish(0, 0);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }), "nothing is waited for, nor missed");
}

#[test]
fn only_the_program_started_is_followed_after_a_restart_too() {
    let r = rig();
    r.procs.start(40_001, "game.exe", None);
    let mut plan = process_plan("game.exe", &[]);
    plan.tracking = Tracking { by: TrackBy::Started, ..Default::default() };
    plan.wait_after_exit = Some(process_plan("wineserver", &["--wait"]).command);
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.procs.start(900, "launcher.exe", None);
    r.procs.set_group(900, 40_001);
    let (again, rx) = restarted(&r);
    assert_eq!(again.adopt(&mut |_| {}), 1);
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    r.procs.exit(40_001);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    assert_eq!(restarted(&r).0.adopt(&mut |_| {}), 0, "what it left open is not the game");
}

/// "Only the program Heronite starts": what it leaves running, of its own folder or not, is not waited
/// for.
#[cfg(target_os = "linux")]
#[test]
fn real_program_alone_is_the_session_when_the_user_says_so() {
    let (dir, _paths, launcher, rx) = real_rig();
    let (left, pipe) = waiting_program(dir.path(), "left-open");
    let start = format!("'{}' -c 'read x < {}' & sleep 0.3", left.display(), pipe.display());
    let mut plan = process_plan("sh", &["-c", &start]);
    plan.game_folder = Some(dir.path().display().to_string());
    plan.tracking = Tracking { by: TrackBy::Started, ..Default::default() };
    launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    let LaunchEvent::Exited { elapsed, exit, .. } = next(&rx) else { panic!() };
    assert!(elapsed >= Duration::from_millis(300) && exit.unwrap().code == Some(0), "{elapsed:?}");
    fs::write(&pipe, "\n").unwrap();
}

/// A program and a script chosen by their paths are found among the real processes; a folder too.
#[cfg(target_os = "linux")]
#[test]
fn real_chosen_programs_are_found_by_their_path() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    let (program, pipe) = waiting_program(dir.path(), "game");
    let read = format!("read x < '{}'", pipe.display());
    let script = dir.path().join("start.sh");
    fs::write(&script, format!("#!/bin/sh\n{read}\n")).unwrap();
    // As Wine names a Windows program: drive Z is the root.
    let windows = dir.path().join("Game.exe");
    let as_wine = format!("Z:{}", windows.display().to_string().replace('/', "\\"));
    let mut commands = [std::process::Command::new(&program), std::process::Command::new("/bin/sh"), std::process::Command::new("/bin/sh")];
    commands[0].args(["-c", &read]);
    commands[1].arg(&script);
    commands[2].arg0(&as_wine).args(["-c", &read]);
    let mut children: Vec<_> = commands.iter_mut().map(|c| c.spawn().unwrap()).collect();
    for (child, target) in children.iter().zip([&program, &script, &windows]) {
        wait_until(&target.display().to_string(), || SystemProcs.chosen_pids(target) == [child.id()]);
    }
    assert!(SystemProcs.chosen_pids(&dir.path().join("other/Game.exe")).is_empty(), "another game's program of the same name");
    // An editor with the script open.
    let mut editor = std::process::Command::new("/bin/sh").arg0("vim").arg(&script).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(SystemProcs.chosen_pids(&script), [children[1].id()]);
    editor.kill().unwrap();
    editor.wait().unwrap();
    for child in &mut children {
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// A copy of the shell called `name`, which waits until the test writes to a pipe.
#[cfg(target_os = "linux")]
fn waiting_program(dir: &std::path::Path, name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let (program, pipe) = (dir.join(name), dir.join(format!("{name}.pipe")));
    fs::copy("/bin/sh", &program).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    (program, pipe)
}

/// Hookshot: its launcher starts the game from another folder, in a session of its own, and closes.
#[cfg(target_os = "linux")]
#[test]
fn real_game_a_launcher_starts_apart_and_leaves_is_followed() {
    let (dir, _paths, launcher, rx) = real_rig();
    let (game, pipe) = waiting_program(dir.path(), "hookshot");
    let start = format!("setsid '{}' -c 'read x < {}' & exit 3", game.display(), pipe.display());
    launcher.launch(request("zelda", LaunchPlan::Native(process_plan("sh", &["-c", &start])))).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    let LaunchEvent::Running { pid: first, .. } = next(&rx) else { panic!() };
    wait_until("the game", || {
        launcher.pid_of("zelda").is_some_and(|pid| pid != first && SystemProcs.program_path(pid) == Some(game.display().to_string()))
    });
    std::thread::sleep(Duration::from_millis(500));
    assert!(launcher.is_running("zelda"));
    fs::write(&pipe, "\n").unwrap();
    let LaunchEvent::Exited { elapsed, exit, .. } = next(&rx) else { panic!() };
    assert!(elapsed >= Duration::from_millis(500), "{elapsed:?}");
    assert_eq!(exit, None);
}

/// A browser the game opened, in its own process group, does not keep the session.
#[cfg(target_os = "linux")]
#[test]
fn real_browser_a_game_leaves_open_does_not_keep_the_session() {
    let (dir, _paths, launcher, rx) = real_rig();
    let (browser, pipe) = waiting_program(dir.path(), "firefox");
    let start = format!("'{}' -c 'read x < {}' & sleep 0.3", browser.display(), pipe.display());
    launcher.launch(request("g", LaunchPlan::Native(process_plan("sh", &["-c", &start])))).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    let LaunchEvent::Exited { exit, .. } = next(&rx) else { panic!() };
    assert_eq!(exit.unwrap().code, Some(0));
    // It is left alone: it still reads the pipe.
    fs::write(&pipe, "\n").unwrap();
}

/// A copy of `cmd` in `dir` called `name`, and a script with which it waits until `release` exists.
#[cfg(windows)]
fn waiting_program(dir: &std::path::Path, name: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    fs::create_dir_all(dir).unwrap();
    let cmd = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("cmd.exe");
    let (program, script, release) = (dir.join(name), dir.join(format!("{name}.bat")), dir.join(format!("{name}.release")));
    fs::copy(cmd, &program).unwrap();
    let wait = format!("@for /L %%i in (1,1,60) do @if not exist \"{}\" ping -n 2 127.0.0.1 >nul\r\n", release.display());
    fs::write(&script, wait).unwrap();
    (program, script, release)
}

/// Ubisoft Connect, a program of its own, starts the game again after the one Heronite started closed.
#[cfg(windows)]
#[test]
fn real_game_its_store_starts_again_is_followed() {
    let (dir, _paths, launcher, rx) = real_rig();
    let folder = dir.path().join("Assassin's Creed Syndicate");
    let (game, script, release) = waiting_program(&folder, "ACS.exe");
    let mut plan = process_plan(&game.to_string_lossy(), &["/C", "exit", "5"]);
    plan.game_folder = Some(folder.to_string_lossy().into_owned());
    plan.reopened_by_store = true;
    launcher.launch(request("ac", LaunchPlan::Native(plan))).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    let LaunchEvent::Running { pid: first, .. } = next(&rx) else { panic!() };
    wait_until("the first one gone", || !SystemProcs.is_alive(first));
    let mut again = std::process::Command::new(&game).arg("/C").arg(&script).stdin(std::process::Stdio::null()).spawn().unwrap();
    wait_until("the game", || launcher.pid_of("ac") == Some(again.id()));
    std::thread::sleep(Duration::from_secs(1));
    assert!(launcher.is_running("ac"));
    fs::write(release, "").unwrap();
    again.wait().unwrap();
    let LaunchEvent::Exited { elapsed, exit, .. } = next_within(&rx, Duration::from_secs(20)) else { panic!() };
    assert!(elapsed >= Duration::from_secs(1), "{elapsed:?}");
    assert_eq!(exit, None);
}

/// What a game leaves open in its job (a browser, Ubisoft Connect in the tray) does not keep the
/// session.
#[cfg(windows)]
#[test]
fn real_client_a_game_leaves_open_does_not_keep_the_session() {
    let (dir, _paths, launcher, rx) = real_rig();
    let folder = dir.path().join("Ubisoft Game Launcher");
    fs::create_dir_all(&folder).unwrap();
    // Runs for some 14 s alone.
    let client = folder.join("upc.exe");
    fs::copy(std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("ping.exe"), &client).unwrap();
    let start = dir.path().join("game.bat");
    fs::write(&start, format!("@start \"\" /B \"{}\" -n 15 127.0.0.1\r\n@ping -n 2 127.0.0.1 >nul\r\n", client.display())).unwrap();
    launcher.launch(request("g", LaunchPlan::Native(process_plan(&start.to_string_lossy(), &[])))).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    let LaunchEvent::Exited { .. } = next_within(&rx, Duration::from_secs(20)) else { panic!() };
    assert!(SystemProcs.prefix_programs("", None).iter().any(|p| p.name == "upc.exe"), "it is left alone, and was not waited for");
}

#[test]
fn real_spawn_failure_is_reported() {
    let (_d, _paths, launcher, rx) = real_rig();
    launcher.launch(request("g", LaunchPlan::Native(process_plan("/definitely/not/here", &[])))).unwrap();
    next(&rx);
    let LaunchEvent::Error { message, .. } = next(&rx) else { panic!() };
    assert!(message.contains("could not start"), "{message}");
}

#[derive(Default)]
struct RecordingCloud {
    calls: std::sync::Mutex<Vec<(String, String)>>,
    upload_delay: Duration,
    deferred: bool,
}

impl CloudSync for RecordingCloud {
    fn sync(&self, app: &str, saves: &heronite_launch::plan::CloudSaves, mode: Mode, _: &dyn Fn() -> bool) -> anyhow::Result<Outcome> {
        let path = &saves.path;
        self.calls.lock().unwrap().push((format!("{mode:?}"), format!("{app}:{path}")));
        if mode == Mode::AfterPlay {
            std::thread::sleep(self.upload_delay);
        }
        Ok(if self.deferred { Outcome::Deferred } else { Outcome::Verified })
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
fn deferring_a_conflict_never_spawns_the_game_or_attempts_a_post_game_upload() {
    for runner in ["gog", "legendary"] {
        let r = rig();
        let cloud = Arc::new(RecordingCloud { deferred: true, ..Default::default() });
        r.launcher.set_prep_services(services(true, Some(cloud.clone())));
        let mut process = process_plan("/games/run.sh", &[]);
        process.prep.cloud_saves = Some(CloudSaves::new(runner, "/saves"));
        let mut req = request("game", LaunchPlan::Native(process));
        req.runner = runner.into();
        r.launcher.launch(req).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
        assert!(matches!(next(&r.rx), LaunchEvent::Status { warning: true, .. }));
        assert!(matches!(next(&r.rx), LaunchEvent::Exited { stopped: true, record: None, .. }));
        assert!(r.spawner.spawned().is_empty());
        assert!(heronite_launch::cloud::game_lock(&r.paths, runner, "game").is_ok());
        assert_eq!(*cloud.calls.lock().unwrap(), [("BeforePlay".to_string(), "game:/saves".to_string())]);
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
    let mut req = request("Calluna", LaunchPlan::Native(process));
    req.runner = "legendary".into();
    r.launcher.launch(req).unwrap();

    assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
    assert_eq!(status_of(next_any(&r.rx)), ("Checking cloud saves...".to_string(), false));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert_eq!(*cloud.calls.lock().unwrap(), [("BeforePlay".to_string(), "Calluna:/saves".to_string())]);
    assert!(heronite_launch::cloud::game_lock(&r.paths, "legendary", "Calluna").is_err());

    std::thread::sleep(Duration::from_millis(60));
    r.spawner.finish(0, 0);
    assert_eq!(status_of(next_any(&r.rx)), ("Checking cloud saves...".to_string(), false));
    let LaunchEvent::Exited { elapsed, .. } = next(&r.rx) else { panic!() };
    let longest = launched.elapsed().saturating_sub(upload);
    assert!(elapsed <= longest, "{elapsed:?} > {longest:?}");
    assert_eq!(cloud.calls.lock().unwrap()[1], ("AfterPlay".to_string(), "Calluna:/saves".to_string()));
    assert!(!r.launcher.is_running("Calluna"));
    assert!(heronite_launch::cloud::game_lock(&r.paths, "legendary", "Calluna").is_ok());
}

#[test]
fn a_save_operation_can_start_as_soon_as_exit_or_launch_failure_is_announced() {
    use std::sync::mpsc::Sender;

    // A mod mount can still be restoring files while the session is winding down.
    struct Mods(Sender<Sender<()>>);
    struct Unmount(Sender<Sender<()>>);
    impl Drop for Unmount {
        fn drop(&mut self) {
            let (release, wait) = channel();
            if self.0.send(release).is_ok() {
                let _ = wait.recv_timeout(Duration::from_secs(5));
            }
        }
    }
    impl heronite_launch::GameMods for Mods {
        fn apply(&self, _: &str, _: &str, _: &mut dyn FnMut(&str)) -> Result<Option<heronite_launch::AppliedMods>, String> {
            Ok(Some(heronite_launch::AppliedMods { env: vec![], summary: "Mounted".into(), guard: Box::new(Unmount(self.0.clone())) }))
        }
    }

    for (runner, failed) in [("gog", false), ("legendary", true)] {
        let r = rig();
        let (notify, unmounting) = channel();
        r.launcher.set_game_mods(Arc::new(Mods(notify)));
        if failed {
            r.spawner.fail_next_spawn("failed to start");
        }
        let mut req = request("game", LaunchPlan::Native(process_plan("/games/run.sh", &[])));
        req.runner = runner.into();
        r.launcher.launch(req).unwrap();
        assert!(matches!(next(&r.rx), LaunchEvent::Launching { .. }));
        if !failed {
            assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
            r.spawner.finish(0, 0);
        }
        let release = unmounting.recv_timeout(Duration::from_secs(5)).unwrap();
        let lock = || heronite_launch::cloud::game_lock(&r.paths, runner, "game");
        assert!(lock().is_err(), "cleanup still owns the save folder");
        assert!(r.launcher.is_running("game"), "relaunch advertised before cleanup completed");
        release.send(()).unwrap();
        let event = next(&r.rx);
        assert!(matches!((failed, event), (true, LaunchEvent::Error { .. }) | (false, LaunchEvent::Exited { .. })));
        assert!(lock().is_ok(), "the event must release the game for a new operation");
    }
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

/// The app is gone, also from the file the next one reads.
fn closed(r: &Rig, app: &Launcher) {
    app.force_clear("steam_292030");
    wait_until("the app to let go", || running_file(&r.paths)["sessions"].get("steam_292030").is_none());
}

fn running_file(paths: &DataPaths) -> serde_json::Value {
    json_store::read_value(&paths.local_library().join("running.json")).unwrap()
}

#[test]
fn a_game_left_running_is_picked_up_by_the_next_run() {
    let r = rig();
    r.procs.start(40_001, "game", None);
    r.procs.set_start_ticks(40_001, 777);
    let mut plan = process_plan("/games/game", &[]);
    plan.stop.kill_patterns = vec!["game".into()];
    r.launcher.launch(request("g", LaunchPlan::Native(plan))).unwrap();
    next(&r.rx);
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 40_001, .. }));
    assert_eq!(running_file(&r.paths)["sessions"]["g"]["tracked"]["startTicks"], 777);
    r.launcher.checkpoint_all();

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

    r.procs.exit(40_001);
    let LaunchEvent::Exited { stopped, record, elapsed, .. } = next(&rx) else { panic!() };
    assert!(!stopped);
    assert!(elapsed >= Duration::from_millis(back_ms));
    assert_eq!(record.unwrap().total_played_minutes as u64, back_ms / 60_000);
    let doc: SessionsFile = json_store::read(&r.paths.sessions()).unwrap();
    assert_eq!(doc.sessions["g"].len(), 1, "the checkpointed row is updated in place");
    assert!(running_file(&r.paths)["sessions"].get("g").is_none());
}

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

const GPU_GAME: &str = r"C:\Games\Hades\Hades.exe";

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

mod programs;
