use super::*;
#[cfg(unix)]
use crate::plan::WineRuntime;
#[cfg(unix)]
use crate::plan::{build_plan_with_settings, LaunchOptions, LaunchPlan};
#[cfg(unix)]
use crate::probe::FakeProbe;
#[cfg(unix)]
use crate::wine_tools::{build_tool_command, kill_prefix_command, WineTool};
#[cfg(unix)]
use heronite_data::models::LocalGameMeta;
#[cfg(unix)]
use heronite_data::models::{GameInfo, InstallInfo};
#[cfg(unix)]
use serde_json::json;

#[cfg(unix)]
const UMU: &str = "/hr/tools/runtimes/umu/umu_run.py";
#[cfg(unix)]
const PRIVATE: &str = "/hr/sandbox/prefix-pfx-";

#[cfg(unix)]
fn ctx() -> PlanContext {
    PlanContext::load(&DataPaths::at("/hr"))
}

#[cfg(unix)]
fn settings(v: Value) -> GameSettings {
    GameSettings::from_map(v.as_object().unwrap(), "/home/u")
}

#[cfg(unix)]
fn windows_settings(sandbox: Value) -> GameSettings {
    settings(json!({
        "wineVersion": {"bin": "/p/GE/proton", "name": "GE-Proton9", "type": "proton"},
        "winePrefix": "/home/u/Games/pfx",
        "heroniteSharedFolders": ["/data"],
        KEY: sandbox,
    }))
}

#[cfg(unix)]
fn game(exe: &str, platform: &str) -> GameInfo {
    GameInfo {
        runner: "sideload".into(),
        app_name: "g1".into(),
        title: "Game One".into(),
        install: InstallInfo { executable: Some(exe.into()), platform: Some(platform.into()), ..Default::default() },
        ..Default::default()
    }
}

#[cfg(unix)]
fn meta() -> LocalGameMeta {
    LocalGameMeta {
        app_name: "g1".into(),
        runner: "sideload".into(),
        launch_kind: "executable".into(),
        title: "Game".into(),
        ..Default::default()
    }
}

#[cfg(unix)]
fn probe() -> FakeProbe {
    FakeProbe::new("/home/u")
        .with_path("/p/GE/proton")
        .with_path(UMU)
        .with_path("/hr/tools/winetricks")
        .with_path("/home/u/Games/win/game.exe")
        .with_path("/home/u/Games/pfx")
        .with_path("/home/u/.local/share/umu")
        .with_path("/home/u/.local/share/umu/steamrt3")
        .with_bwrap((0, 11, 0))
}

#[cfg(unix)]
fn plan(probe: &FakeProbe, s: &GameSettings, g: &GameInfo) -> LaunchPlan {
    build_plan_with_settings(&ctx(), probe, g, Some(&meta()), s, &LaunchOptions::default())
}

#[cfg(unix)]
fn program(c: &Command) -> &str {
    assert!(is_wrapped(c), "{c:?}");
    &c.args[1]
}

#[cfg(unix)]
#[test]
fn a_windows_game_runs_proton_directly_in_the_sandbox() {
    let s = windows_settings(json!({"enabled": true}));
    let p = plan(&probe(), &s, &game("/home/u/Games/win/game.exe", "Windows"));
    let LaunchPlan::Wine { runtime: WineRuntime::Proton, process, .. } = &p else { panic!("{p:?}") };
    let c = &process.command;
    assert_eq!(c.program, "/bin/sh");
    assert_eq!(c.args[2..], [NAME_FOR_TESTS, "/p/GE/proton", "waitforexitandrun", "/home/u/Games/win/game.exe"]);
    assert!(process.notes.contains(&without_umu()), "{:?}", process.notes);
    let script = program(c);
    assert!(script.contains("--bind /home/u/Games/pfx /home/u/Games/pfx"), "{script}");
    assert!(script.contains("--ro-bind-try /home/u/Games/win /home/u/Games/win"));
    assert!(script.contains(&format!("--bind {PRIVATE}")));
    assert!(!script.contains(".local/share/umu"), "umu's runtime stays out");
    assert!(script.contains("--unshare-user --unshare-pid"));
    assert!(script.contains("--unshare-net"));
    assert!(!script.contains("/data /data"), "shared folders stay out");
    assert!(process.sandboxed);
    assert!(process.stop.commands.is_empty());
    assert!(process.wait_after_exit.is_none());
    let fresh = probe().with_path("/home/u/Games/pfx");
    let mut empty = fresh.clone();
    empty.paths.remove("/home/u/Games/pfx");
    let LaunchPlan::Wine { process, .. } = plan(&empty, &s, &game("/home/u/Games/win/game.exe", "Windows")) else { panic!() };
    assert!(!process.pre_commands.is_empty() && process.pre_commands.iter().all(is_wrapped));
}

#[cfg(unix)]
#[test]
fn without_bubblewrap_nothing_runs() {
    let mut no_bwrap = probe();
    no_bwrap.bwrap = None;
    let s = windows_settings(json!({"enabled": true}));
    let p = plan(&no_bwrap, &s, &game("/home/u/Games/win/game.exe", "Windows"));
    assert!(p.unavailable_reason().is_some_and(|r| r.contains("bubblewrap")), "{p:?}");
    let broken = probe();
    let mut broken = broken;
    broken.bwrap.as_mut().unwrap().error = Some("setting up uid map: Permission denied".into());
    let p = plan(&broken, &s, &game("/home/u/Games/win/game.exe", "Windows"));
    assert!(p.unavailable_reason().is_some_and(|r| r.contains("uid map")));
    assert!(build_tool_command(&ctx(), &no_bwrap, &s, &WineTool::Winecfg).is_err());
    let off = windows_settings(json!({"enabled": false}));
    assert!(plan(&no_bwrap, &off, &game("/home/u/Games/win/game.exe", "Windows")).unavailable_reason().is_none());
}

#[cfg(unix)]
#[test]
fn umu_never_runs_in_the_sandbox() {
    let s = windows_settings(json!({"enabled": true}));
    let LaunchPlan::Wine { runtime, .. } = plan(&probe(), &s, &game("/home/u/Games/win/game.exe", "Windows")) else { panic!() };
    assert_eq!(runtime, WineRuntime::Proton);
    let off = windows_settings(json!({}));
    let LaunchPlan::Wine { runtime, .. } = plan(&probe(), &off, &game("/home/u/Games/win/game.exe", "Windows")) else { panic!() };
    assert_eq!(runtime, WineRuntime::Umu, "outside, as before");
    let s = settings(json!({KEY: {"enabled": true}, "steamRuntime": "steamrt3"}));
    let p = probe().with_file("/home/u/Games/lin/run.sh", b"#!/bin/sh\n");
    let LaunchPlan::Native(process) = plan(&p, &s, &game("/home/u/Games/lin/run.sh", "linux")) else { panic!() };
    assert_eq!(process.command.args[2..], [NAME_FOR_TESTS, "/home/u/Games/lin/run.sh"]);
    assert!(process.notes.iter().any(|n| n.contains("Steam runtime")), "{:?}", process.notes);
}

#[cfg(unix)]
fn all_inside(plan: &LaunchPlan) {
    let process = plan.process().unwrap_or_else(|| panic!("{plan:?}"));
    assert!(process.sandboxed, "{plan:?}");
    let c = &process.command;
    let words: Vec<&str> = std::iter::once(c.program.as_str()).chain(c.args.iter().map(String::as_str)).collect();
    let wrapper = c.args.iter().position(|a| a == "--wrapper").map(|i| shlex::split(&c.args[i + 1]).unwrap());
    let words: Vec<String> = match wrapper {
        Some(w) => w,
        None => words.iter().map(|w| w.to_string()).collect(),
    };
    assert!(words.windows(4).any(|w| w[0] == "/bin/sh" && w[1] == "-c" && w[3] == NAME_FOR_TESTS), "{words:?}");
    assert!(process.pre_commands.iter().all(is_wrapped), "{:?}", process.pre_commands);
    assert!(process.stop.commands.is_empty() && process.wait_after_exit.is_none());
}

#[cfg(unix)]
#[test]
fn every_way_to_start_a_game_or_a_tool_runs_inside() {
    let s = windows_settings(json!({"enabled": true}));
    let mut fresh = probe().with_path("/home/u/Downloads/setup.exe");
    fresh.paths.remove("/home/u/Games/pfx");
    let win = game("/home/u/Games/win/game.exe", "Windows");
    all_inside(&plan(&probe(), &s, &win));
    all_inside(&plan(&fresh, &s, &win));
    let linux = settings(json!({KEY: {"enabled": true}}));
    let p = probe().with_file("/home/u/Games/lin/run.sh", b"#!/bin/sh\n");
    all_inside(&plan(&p, &linux, &game("/home/u/Games/lin/run.sh", "linux")));
    for tool in [WineTool::Winecfg, WineTool::Winetricks, WineTool::RunExe("/home/u/Downloads/setup.exe".into())] {
        assert!(is_wrapped(&build_tool_command(&ctx(), &fresh, &s, &tool).unwrap().command), "{tool:?}");
    }
    assert!(crate::wine_tools::create_prefix_commands(&ctx(), &fresh, &s).unwrap().iter().all(is_wrapped));
    assert!(is_wrapped(&kill_prefix_command(&ctx(), &fresh, &s).unwrap()));
    assert!(is_wrapped(&crate::wine_tools::winetricks_verbs_command(&ctx(), &fresh, &s, &["corefonts".into()]).unwrap().command));
    let parts = vec!["msiexec".to_string(), "/i".into(), "/home/u/Downloads/setup.exe".into()];
    assert!(is_wrapped(&crate::wine_tools::wine_command_for(&ctx(), &fresh, &s, parts, None).unwrap()));
}

#[cfg(unix)]
#[test]
fn a_game_that_cannot_be_put_in_the_sandbox_does_not_start() {
    let linux = settings(json!({KEY: {"enabled": true}}));
    let m = LocalGameMeta { launch_kind: "steam-uri".into(), steam_app_id: Some("70".into()), ..meta() };
    let p = probe().with_bin("steam", "/usr/bin/steam");
    let plan = build_plan_with_settings(&ctx(), &p, &game("/x", "linux"), Some(&m), &linux, &LaunchOptions::default());
    assert!(plan.unavailable_reason().is_some_and(|r| r.contains("cannot run in the sandbox")), "{plan:?}");
    let off = settings(json!({}));
    let plan = build_plan_with_settings(&ctx(), &p, &game("/x", "linux"), Some(&m), &off, &LaunchOptions::default());
    assert!(matches!(plan, LaunchPlan::SteamUri { .. }), "{plan:?}");
}

#[test]
fn confine_wraps_prefix_creation_and_drops_host_commands() {
    let c = |p: &str| Command { program: p.into(), ..Default::default() };
    let stop = StopSpec { kill_patterns: vec!["game.exe".into()], commands: vec![c("wineserver")] };
    let (pre, wait, stop2) = confine(None, vec![c("wineboot")], Some(c("wineserver")), stop.clone());
    assert_eq!((pre.len(), wait.is_some(), stop2.clone()), (1, true, stop.clone()));
    let prelude = vec!["/bin/sh".to_string(), "-c".into(), "x".into(), NAME_FOR_TESTS.into()];
    let (pre, wait, stop2) = confine(Some(&prelude), vec![c("wineboot")], Some(c("wineserver")), stop);
    assert!(is_wrapped(&pre[0]) && pre[0].args[3] == "wineboot");
    assert!(wait.is_none() && stop2.commands.is_empty());
    assert_eq!(stop2.kill_patterns, ["game.exe"]);
}

const NAME_FOR_TESTS: &str = "heronite-sandbox";
