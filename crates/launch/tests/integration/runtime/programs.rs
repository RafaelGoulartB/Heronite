//! External process discovery and its interaction with running sessions.

use super::*;
use heronite_data::game_actions;
use heronite_data::testing::{FakeTool, Reply};
use heronite_launch::outside::{ProgramWatch, KEY_OUTSIDE_PROGRAMS};
use heronite_launch::KEY_OUTSIDE_GAMES;
use serde_json::json;

struct Game(std::process::Child);

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(command: &mut std::process::Command) -> Game {
    // The newly copied executable can still be busy while other tests fork.
    #[cfg(target_os = "linux")]
    let child = heronite_data::proc::spawn(command);
    // On Windows these are external launches, outside Heronite's own jobs.
    #[cfg(windows)]
    let child = command.spawn();
    Game(child.unwrap())
}

fn start(tool: &FakeTool) -> Game {
    spawn(std::process::Command::new(tool.bin()).arg("play"))
}

fn installed() -> (tempfile::TempDir, DataPaths, FakeTool) {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let tool = install(&paths);
    (dir, paths, tool)
}

fn install(paths: &DataPaths) -> FakeTool {
    let folder = paths.local_library().join("Games/External");
    let tool = FakeTool::new(&folder, "MyGame").otherwise(Reply::new().sleep(Duration::from_secs(60)));
    let game = json!({"runner":"sideload","title":"External","app_name":"game","is_installed":true,
        "install":{"executable":tool.bin(),"install_path":folder}});
    json_store::write(&paths.sideload_library(), &json!({"games":[game]})).unwrap();
    tool
}

fn watch(paths: &DataPaths, steam: bool, programs: bool) {
    let config = json!({"defaultSettings":{KEY_OUTSIDE_GAMES:steam, KEY_OUTSIDE_PROGRAMS:programs}});
    json_store::write(&paths.global_config(), &config).unwrap();
}

fn runtime(paths: &DataPaths) -> (Launcher, Receiver<LaunchEvent>) {
    let (tx, rx) = channel();
    let steam = SteamLocator {
        home: paths.local_library(),
        steam_path: paths.local_library().join("steam"),
        system_roots: vec![],
        platform_roots: vec![],
    };
    let mut cfg = fast_cfg();
    cfg.handoff.client_gone = Duration::from_millis(300);
    (Launcher::new(paths.clone(), steam, Arc::new(SystemSpawner::default()), Arc::new(SystemProcs), cfg, tx), rx)
}

#[test]
fn a_real_external_process_needs_both_switches_and_turning_off_never_kills_it() {
    let (_dir, paths, tool) = installed();
    let mut child = start(&tool);
    let (launcher, rx) = runtime(&paths);
    let mut scan = ProgramWatch::default();
    let mut look = || launcher.look_for_programs(&mut scan, &mut |g| assert!(g.outside));
    look();
    for (steam, programs) in [(true, false), (false, true)] {
        watch(&paths, steam, programs);
        look();
        assert!(!launcher.is_running("game"));
    }
    watch(&paths, true, true);
    game_actions::set_tracking(&paths, "sideload_game", &Tracking { ignore_outside: true, ..Default::default() }).unwrap();
    look();
    assert!(!launcher.is_running("game"));
    game_actions::set_tracking(&paths, "sideload_game", &Tracking::default()).unwrap();
    look();
    assert_eq!(next(&rx), LaunchEvent::Running { app_name: "game".into(), pid: child.0.id() });
    look();
    assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
    let plan = LaunchPlan::Native(process_plan(&tool.bin().to_string_lossy(), &[]));
    assert_eq!(launcher.launch(request("game", plan)), Err(LaunchError::AlreadyRunning));
    watch(&paths, true, false);
    launcher.end_outside(None, true);
    assert!(matches!(next(&rx), LaunchEvent::Exited { stopped: true, .. }));
    assert!(child.0.try_wait().unwrap().is_none());
    let file: SessionsFile = json_store::read(&paths.sessions()).unwrap();
    assert_eq!(file.sessions["game"].len(), 1);
    assert_eq!(file.sessions["game"][0].source, "outside");
}

#[test]
fn detected_processes_handoff_and_resume_one_session_until_the_last_exits() {
    let (_dir, paths, tool) = installed();
    watch(&paths, true, true);
    let first = start(&tool);
    let (launcher, rx) = runtime(&paths);
    let mut scan = ProgramWatch::default();
    launcher.look_for_programs(&mut scan, &mut |_| {});
    assert_eq!(next(&rx), LaunchEvent::Running { app_name: "game".into(), pid: first.0.id() });
    let second = start(&tool);
    launcher.look_for_programs(&mut scan, &mut |_| panic!("second session"));
    drop(first);
    wait_until("second process", || launcher.pid_of("game") == Some(second.0.id()));
    assert_eq!(launcher.checkpoint_all(), 1);
    let running = paths.local_library().join("running.json");
    let saved = fs::read(&running).unwrap();
    launcher.force_clear_with("game", false);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    launcher.look_for_programs(&mut scan, &mut |_| panic!("force-cleared"));
    watch(&paths, true, false);
    fs::write(&running, &saved).unwrap();
    assert_eq!(runtime(&paths).0.adopt(&mut |_| {}), 0);
    watch(&paths, true, true);
    let mut reused: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    reused["sessions"]["game"]["tracked"]["pids"] = json!([[second.0.id(), 0]]);
    json_store::write(&running, &reused).unwrap();
    assert_eq!(runtime(&paths).0.adopt(&mut |_| {}), 0, "a live PID with a different start time");
    fs::write(&running, &saved).unwrap();
    let (again, rx) = runtime(&paths);
    assert_eq!(again.adopt(&mut |game| assert!(game.outside)), 1);
    assert_eq!(next(&rx), LaunchEvent::Running { app_name: "game".into(), pid: second.0.id() });
    drop(second);
    assert!(matches!(next(&rx), LaunchEvent::Exited { stopped: false, .. }));
    let file: SessionsFile = json_store::read(&paths.sessions()).unwrap();
    assert_eq!(file.sessions["game"].len(), 1);
    assert_eq!(file.sessions["game"][0].source, "outside");
}

#[test]
fn a_game_started_by_heronite_is_not_also_counted_from_its_process() {
    let (_dir, paths, tool) = installed();
    watch(&paths, true, true);
    let (launcher, rx) = runtime(&paths);
    let plan = LaunchPlan::Native(process_plan(&tool.bin().to_string_lossy(), &["play"]));
    launcher.launch(request("game", plan)).unwrap();
    assert!(matches!(next(&rx), LaunchEvent::Launching { .. }));
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    launcher.look_for_programs(&mut ProgramWatch::default(), &mut |_| panic!("already playing"));
    launcher.end_outside(None, false);
    assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
    assert!(launcher.stop("game"));
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    let file: SessionsFile = json_store::read(&paths.sessions()).unwrap();
    assert_eq!(file.sessions["game"].len(), 1);
    assert_ne!(file.sessions["game"][0].source, "outside");
}

#[test]
fn the_steam_log_and_program_scan_share_one_session_in_either_order() {
    for log_first in [false, true] {
        let (_dir, paths, tool) = installed();
        watch(&paths, true, true);
        let child = start(&tool);
        let (launcher, rx) = runtime(&paths);
        let game = AdoptedGame { app_name: "game".into(), runner: "sideload".into(), ..outside("game") };
        let app = RunningApp { app_id: "400".into(), pids: [child.0.id()].into(), ..Default::default() };
        let mut scan = ProgramWatch::default();
        let mut count = 0;
        let mut register = |_: &AdoptedGame| count += 1;
        for log in [log_first, !log_first] {
            if log {
                assert!(launcher.follow_outside(&game, &app, &Tracking::default(), &mut register));
            } else {
                launcher.look_for_programs(&mut scan, &mut register);
            }
        }
        assert_eq!(count, 1);
        assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
        launcher.end_outside(None, false);
        assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
        let file: SessionsFile = json_store::read(&paths.sessions()).unwrap();
        assert_eq!(file.sessions["game"].len(), 1);
    }
}

#[test]
fn only_the_first_program_ends_with_it_even_if_a_second_copy_stays_open() {
    let (_dir, paths, tool) = installed();
    watch(&paths, true, true);
    game_actions::set_tracking(&paths, "sideload_game", &Tracking { by: TrackBy::Started, ..Default::default() }).unwrap();
    let first = start(&tool);
    let (launcher, rx) = runtime(&paths);
    let mut scan = ProgramWatch::default();
    launcher.look_for_programs(&mut scan, &mut |_| {});
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    let mut second = start(&tool);
    launcher.look_for_programs(&mut scan, &mut |_| panic!("already counted"));
    drop(first);
    assert!(matches!(next(&rx), LaunchEvent::Exited { stopped: false, .. }));
    launcher.look_for_programs(&mut scan, &mut |_| panic!("the second copy is still the same launch"));
    assert!(second.0.try_wait().unwrap().is_none());
}

// Keep the real paths for discovery but control identity changes, parentage and signals.
fn detected(r: &Rig, tool: &FakeTool, parent: Option<u32>) -> Game {
    let child = start(tool);
    let pid = child.0.id();
    r.procs.start(pid, "MyGame", parent);
    r.procs.set_start_ticks(pid, SystemProcs.start_ticks(pid).unwrap());
    child
}

#[test]
fn stop_only_signals_confirmed_instances_and_never_the_launcher_or_a_reused_pid() {
    use heronite_launch::procs::Sig;
    let r = rig();
    watch(&r.paths, true, true);
    let tool = install(&r.paths);
    r.procs.start(500, "Store", None);
    let first = detected(&r, &tool, Some(500));
    let other = detected(&r, &tool, Some(500));
    let (pid, reused) = (first.0.id(), other.0.id());
    r.procs.set_group(pid, 500);
    r.launcher.look_for_programs(&mut ProgramWatch::default(), &mut |_| {});
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    r.procs.set_start_ticks(reused, u64::MAX);
    assert!(r.launcher.stop("game"));
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { stopped: true, .. }));
    assert_eq!(r.procs.signals(), [(pid, Sig::Term), (pid, Sig::Kill)]);
    assert!(r.procs.group_signals().is_empty());
}

#[test]
fn a_renderer_of_a_force_cleared_game_does_not_restart_its_session() {
    let r = rig();
    watch(&r.paths, true, true);
    let tool = install(&r.paths);
    let first = detected(&r, &tool, None);
    let mut scan = ProgramWatch::default();
    r.launcher.look_for_programs(&mut scan, &mut |_| {});
    assert!(matches!(next(&r.rx), LaunchEvent::Running { .. }));
    assert!(r.launcher.force_clear("game"));
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    // A failed library read and the subsequent retry must not forget a force clear.
    let metadata = r.paths.metadata();
    json_store::write(&metadata, &json!("unreadable metadata")).unwrap();
    for _ in 0..2 {
        r.launcher.look_for_programs(&mut scan, &mut |_| panic!("restarted during backoff"));
    }
    json_store::write(&metadata, &json!({})).unwrap();
    r.launcher.look_for_programs(&mut scan, &mut |_| panic!("restarted after a reload"));
    fs::write(r.paths.global_config(), b"{").unwrap();
    r.launcher.look_for_programs(&mut scan, &mut |_| panic!("unreadable settings"));
    watch(&r.paths, true, true);
    r.launcher.look_for_programs(&mut scan, &mut |_| panic!("restarted after settings recovered"));
    let _renderer = detected(&r, &tool, Some(first.0.id()));
    r.launcher.look_for_programs(&mut scan, &mut |_| panic!("this process belongs to the cleared game"));
    let another = detected(&r, &tool, None);
    r.launcher.look_for_programs(&mut scan, &mut |_| {});
    assert_eq!(next(&r.rx), LaunchEvent::Running { app_name: "game".into(), pid: another.0.id() });
    r.launcher.end_outside(None, true);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[cfg(windows)]
#[test]
fn a_batch_game_started_the_way_explorer_does_is_identified_by_its_script() {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    watch(&paths, true, true);
    let script = dir.path().join("My Game.cmd");
    std::fs::write(&script, "@echo off\r\nset /p done=Waiting\r\n").unwrap();
    let entry = json!({"runner":"sideload","title":"Game","app_name":"game","is_installed":true,
        "install":{"executable":script,"install_path":dir.path()}});
    json_store::write(&paths.sideload_library(), &json!({"games":[entry]})).unwrap();
    let child = spawn(
        std::process::Command::new("cmd.exe")
            .raw_arg(format!(r#"/D /S /C ""{}" ""#, script.display()))
            .stdin(Stdio::piped())
            .stdout(Stdio::null()),
    );
    let (launcher, rx) = runtime(&paths);
    launcher.look_for_programs(&mut ProgramWatch::default(), &mut |_| {});
    assert_eq!(next(&rx), LaunchEvent::Running { app_name: "game".into(), pid: child.0.id() });
    launcher.end_outside(None, true);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
}

#[cfg(windows)]
#[test]
fn an_old_windows_job_does_not_make_a_new_game_an_internal_launch() {
    let (_dir, paths, tool) = installed();
    watch(&paths, true, true);
    let child = start(&tool);
    heronite_platform::process::track_group(&child.0);
    assert!(SystemProcs.started_here(child.0.id()));
    let (launcher, rx) = runtime(&paths);
    launcher.look_for_programs(&mut ProgramWatch::default(), &mut |_| {});
    assert!(matches!(next(&rx), LaunchEvent::Running { .. }));
    launcher.end_outside(None, true);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
}

#[cfg(target_os = "linux")]
#[test]
fn wine_only_resolves_a_bare_name_in_the_game_folder_if_the_program_is_there() {
    use std::os::unix::process::CommandExt;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    watch(&paths, true, true);
    let folder = dir.path().join("prefix/drive_c/Games/Quest");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("Game.exe"), "").unwrap();
    // A Lutris import can identify the game by its directory alone.
    let game = json!({"runner":"sideload","title":"Quest","app_name":"quest","is_installed":true,
        "install":{"executable":"","install_path":folder}});
    json_store::write(&paths.sideload_library(), &json!({"games":[game]})).unwrap();
    let meta = json!({"appName":"quest","runner":"sideload","source":"lutris","launchKind":"launcher"});
    json_store::write(&paths.local_meta(), &json!({"games":{"quest":meta}})).unwrap();
    let wine = FakeTool::new(&dir.path().join("tools"), "wine64-preloader").otherwise(Reply::new().sleep(Duration::from_secs(60)));
    let run = |name: &str| {
        spawn(std::process::Command::new(wine.bin()).arg0(name).current_dir(&folder).env("WINEPREFIX", dir.path().join("prefix")))
    };
    let (launcher, rx) = runtime(&paths);
    let mut scan = ProgramWatch::default();
    let _config = run("winecfg.exe");
    launcher.look_for_programs(&mut scan, &mut |_| panic!("Wine configuration is not the game"));
    let game = run("game.exe");
    launcher.look_for_programs(&mut scan, &mut |_| {});
    assert_eq!(next(&rx), LaunchEvent::Running { app_name: "quest".into(), pid: game.0.id() });
    launcher.end_outside(None, true);
    assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
}

#[cfg(target_os = "linux")]
#[test]
fn wine_scripts_appimages_and_flatpaks_are_identified_from_their_processes() {
    use std::os::unix::process::CommandExt;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let paths = DataPaths::at(home.join("data"));
    watch(&paths, true, true);
    let prefix = home.join("prefix");
    let games = home.join("Games");
    let win = prefix.join("drive_c/Games/Win/Game.exe");
    let script = games.join("Script/Game.sh");
    let image = games.join("Portable.AppImage");
    let scripted = games.join("Puzzle.AppImage");
    let game = |app: &str, exe: &std::path::Path| {
        json!({"runner":"sideload","title":app,"app_name":app,"is_installed":true,
        "install":{"executable":exe,"install_path":exe.parent()}})
    };
    let mut flatpak = game("flatpak", &games.join("Game"));
    flatpak["heroniteCommand"] = json!("flatpak run org.example.Puzzle");
    let file = json!({"games":[game("win", &win), game("script", &script), game("image", &image), game("puzzle", &scripted), flatpak]});
    json_store::write(&paths.sideload_library(), &file).unwrap();
    let tool = |dir: &str, name: &str| FakeTool::new(&home.join(dir), name).otherwise(Reply::new().sleep(Duration::from_secs(60)));
    let wine = tool("tools", "wine64-preloader");
    let wine_game =
        |prefix: &std::path::Path| spawn(std::process::Command::new(wine.bin()).arg0(r"C:\Games\Win\Game.exe").env("WINEPREFIX", prefix));
    let _other = wine_game(&home.join("unrelated"));
    let win = wine_game(&prefix);
    let shell = tool("bin", "bash");
    let script = spawn(std::process::Command::new(shell.bin()).arg(script));
    let puzzle = spawn(std::process::Command::new(shell.bin()).arg(home.join(".mount_Test/AppRun")).env("APPIMAGE", scripted));
    let app = tool(".mount_Puzzle", "Game");
    let mounted = spawn(std::process::Command::new(app.bin()).env("APPIMAGE", image));
    let sandbox = tool("flatpak/app/Puzzle/bin", "Game");
    let flatpak = spawn(std::process::Command::new(sandbox.bin()).env("FLATPAK_ID", "org.example.Puzzle"));

    let (launcher, rx) = runtime(&paths);
    launcher.look_for_programs(&mut ProgramWatch::default(), &mut |_| {});
    assert_eq!(launcher.running_apps(), ["flatpak", "image", "puzzle", "script", "win"]);
    let mut actual = BTreeMap::new();
    for _ in 0..5 {
        let LaunchEvent::Running { app_name, pid } = next(&rx) else { panic!() };
        actual.insert(app_name, pid);
    }
    for (app, game) in [("image", mounted), ("script", script), ("win", win), ("flatpak", flatpak), ("puzzle", puzzle)] {
        assert_eq!(actual[app], game.0.id(), "{app}");
    }
    launcher.end_outside(None, true);
    for _ in 0..5 {
        assert!(matches!(next(&rx), LaunchEvent::Exited { .. }));
    }
}

#[test]
fn a_steam_game_in_another_games_group_is_retried_even_with_the_program_scan_off() {
    let r = rig();
    watch(&r.paths, true, false);
    let follow = |id: &str, pid| {
        let app = RunningApp { app_id: id.into(), pids: [pid].into(), ..Default::default() };
        r.launcher.follow_outside(&outside(&format!("steam_{id}")), &app, &Tracking::default(), &mut |_| {})
    };
    r.procs.start(500, "game-a", None);
    assert!(follow("400", 500));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 500, .. }));
    r.procs.start(501, "game-b", Some(500));
    r.procs.set_group(501, 500);
    assert!(!follow("401", 501));
    r.launcher.end_outside(Some("steam_400"), false);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    assert!(follow("401", 501));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 501, .. }));
    r.launcher.end_outside(None, false);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}

#[test]
fn a_live_sessions_group_only_hides_another_game_until_that_session_ends() {
    let r = rig();
    watch(&r.paths, true, true);
    let tool = install(&r.paths);
    r.procs.start(500, "game-a", None);
    let app = RunningApp { app_id: "400".into(), pids: [500].into(), ..Default::default() };
    assert!(r.launcher.follow_outside(&outside("steam_400"), &app, &Tracking::default(), &mut |_| {}));
    assert!(matches!(next(&r.rx), LaunchEvent::Running { pid: 500, .. }));
    let child = detected(&r, &tool, Some(500));
    r.procs.set_group(child.0.id(), 500);
    let mut scan = ProgramWatch::default();
    r.launcher.look_for_programs(&mut scan, &mut |_| panic!("belongs to an active session"));
    r.launcher.end_outside(Some("steam_400"), false);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
    r.launcher.look_for_programs(&mut scan, &mut |_| {});
    assert_eq!(next(&r.rx), LaunchEvent::Running { app_name: "game".into(), pid: child.0.id() });
    r.launcher.end_outside(None, true);
    assert!(matches!(next(&r.rx), LaunchEvent::Exited { .. }));
}
