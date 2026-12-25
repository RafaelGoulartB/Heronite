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
use serde_json::json;

#[test]
fn adding_a_game_keeps_inheritance_unless_the_switch_changed() {
    let defaults = json!({ KEY: { "enabled": true, "network": true } });
    let global = defaults.as_object().unwrap();
    let local = Map::new();
    assert_eq!(enabled_override(global, &local, true), None);
    assert_eq!(enabled_override(global, &local, false), Some(json!({"enabled": false})));
    let saved = json!({KEY: {"enabled": false, "devices": true}});
    assert_eq!(enabled_override(global, saved.as_object().unwrap(), true), Some(json!({"enabled": true, "devices": true})));
}

#[test]
fn disabling_the_sandbox_keeps_its_configured_policy() {
    assert!(!Sandbox::from_value(None).enabled);
    assert!(!Sandbox::from_value(Some(&json!({}))).enabled);
    assert!(!Sandbox::from_value(Some(&json!({ "enabled": false }))).enabled);

    let configured =
        Sandbox { enabled: true, network: true, game_folder: false, shared_folders: true, devices: false, ..Default::default() };
    let disabled = Sandbox { enabled: false, ..configured };
    let persisted = disabled.to_value();
    assert_eq!(Sandbox::from_value(Some(&persisted)), disabled);

    let reenabled = Sandbox { enabled: true, ..Sandbox::from_value(Some(&persisted)) };
    assert_eq!(reenabled, configured);
}

#[cfg(unix)]
#[test]
fn system_home_is_opt_in_and_private_home_is_the_default() {
    let p = probe();
    let context = ctx();
    let bwrap = p.bwrap().unwrap();
    for system_home in [false, true] {
        let s = settings(json!({ KEY: { "enabled": true, "systemHome": system_home } }));
        let m = Mounts::build(&context, &p, &s, Owner::Game("g1"), &Request::default(), &bwrap).unwrap();
        let script = &script::prelude(&p, &bwrap, &s.sandbox, &m).unwrap()[2];
        if system_home {
            assert!(script.contains("--bind /home/u /home/u"));
            assert_eq!(m.private_home, "/home/u");
        } else {
            assert!(!script.contains("--bind /home/u /home/u"));
            assert!(m.private_home.starts_with("/hr/sandbox/game-g1-"));
        }
        assert!(script.contains("--setenv HOME /home/u"));
        assert!(script.contains("--unshare-net"));
    }
}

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
        .with_bin("bash", "/usr/bin/bash")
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
fn games_without_sandbox_settings_keep_their_runtime_and_shared_folders() {
    let mut p = probe();
    p.bwrap = None;
    let windows = if supported() { windows_settings(json!({})) } else { windows_settings(json!({"enabled": true})) };
    assert_eq!(windows.shared_folders, ["/data"]);
    let win = plan(&p, &windows, &game("/home/u/Games/win/game.exe", "Windows"));
    assert!(matches!(win, LaunchPlan::Wine { runtime: WineRuntime::Umu, .. }), "{win:?}");
    let p = p.with_file("/games/game/run.sh", b"#!/bin/sh\n");
    let linux = plan(&p, &settings(json!({})), &game("/games/game/run.sh", "linux"));
    assert!(linux.process().is_some_and(|p| !p.sandboxed), "{linux:?}");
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
    let off = windows_settings(json!({ "enabled": false }));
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
fn a_linux_gog_game_can_opt_into_isolation_without_proton_paths() {
    let mut gog = game("/home/u/Games/lin/start.sh", "linux");
    gog.runner = "gog".into();
    gog.is_installed = true;
    gog.install.install_path = Some("/home/u/Games/lin".into());
    let s = settings(json!({ "heroniteSharedFolders": ["/data"], KEY: { "enabled": true, "sharedFolders": true } }));
    let p = probe().with_path("/home/u/Games/lin").with_file("/home/u/Games/lin/start.sh", b"#!/bin/sh\n");
    let mut local_meta = meta();
    local_meta.runner = "gog".into();
    let plan = build_plan_with_settings(&ctx(), &p, &gog, Some(&local_meta), &s, &LaunchOptions::default());
    let process = plan.process().unwrap_or_else(|| panic!("{plan:?}"));
    assert!(process.sandboxed, "{plan:?}");
    let script = program(&process.command);
    assert!(script.contains("/hr/sandbox/game-g1-"), "{script}");
    assert!(!script.contains("/home/u/.local/share/heronite/prefixes/default"), "{script}");
    assert!(!script.contains("/data /data"), "native games do not use Proton shared folders: {script}");
}

#[cfg(unix)]
#[test]
fn filesystem_access_modes_reach_the_native_bubblewrap_plan() {
    let s = settings(json!({
        KEY: { "enabled": true },
        "heroniteSandboxFilesystem": {
            "defaults": {
                "gameInstallation": "readWrite",
                "gameHome": "readOnly",
                "gameConfig": "denied",
                "temporary": "readOnly"
            }
        }
    }));
    let p = probe().with_file("/home/u/Games/lin/run.sh", b"#!/bin/sh\n");
    let plan = plan(&p, &s, &game("/home/u/Games/lin/run.sh", "linux"));
    let process = plan.process().unwrap_or_else(|| panic!("{plan:?}"));
    assert!(process.sandboxed, "{plan:?}");
    let script = program(&process.command);
    assert!(script.contains("--bind-try /home/u/Games/lin /home/u/Games/lin"), "{script}");
    assert!(script.contains("--ro-bind /hr/sandbox/game-g1-"), "{script}");
    assert!(script.contains("--tmpfs /home/u/.config"), "{script}");
    assert!(script.contains("--remount-ro /tmp"), "{script}");
}

#[cfg(unix)]
#[test]
fn a_companion_beside_the_game_preserves_write_access() {
    let s = settings(json!({
        KEY: { "enabled": true, "gameFolder": true },
        "heroniteCompanions": [{ "path": "/games/example/helper.sh" }]
    }));
    let p = probe().with_file("/games/example/run.sh", b"#!/bin/sh\n");
    let plan = plan(&p, &s, &game("/games/example/run.sh", "linux"));
    let script = program(&plan.process().unwrap().command);
    assert!(script.contains("--bind-try /games/example /games/example"), "{script}");
}

#[cfg(unix)]
#[test]
fn a_shared_library_can_contain_a_writable_game_and_its_helpers() {
    let s = settings(json!({
        KEY: {"enabled": true, "gameFolder": true, "sharedFolders": true},
        "heroniteSharedFolders": ["/games"],
        "heroniteCompanions": [{"path": "/games/example/tools/helper.exe"}]
    }));
    let p = probe();
    let req = Request { folder: Some("/games/example"), ..Default::default() };
    let m = Mounts::build(&ctx(), &p, &s, Owner::Prefix("/pfx"), &req, &p.bwrap().unwrap()).unwrap();
    assert!(m.binds.iter().any(|b| b.path == "/games" && b.access == mounts::Access::ReadWrite));
    assert!(!m.binds.iter().any(|b| b.path == "/games/example/tools"));
}

#[cfg(unix)]
#[test]
fn custom_path_is_pinned_and_permission_is_applied_in_the_game_plan() {
    let dir = tempfile::tempdir().unwrap();
    let grant = dir.path().join("mods folder");
    std::fs::create_dir(&grant).unwrap();
    let custom = grant.to_string_lossy().into_owned();
    let s = settings(json!({
        KEY: { "enabled": true },
        "heroniteSandboxFilesystem": {
            "additionalPaths": [{ "path": custom, "access": "readOnly" }]
        }
    }));
    let p = probe().with_file("/home/u/Games/lin/run.sh", b"#!/bin/sh\\n");
    let plan = plan(&p, &s, &game("/home/u/Games/lin/run.sh", "linux"));
    let process = plan.process().unwrap_or_else(|| panic!("{plan:?}"));
    assert_eq!(process.command.program, "/usr/bin/bash");
    assert!(inner(&process.command).is_some());
    let script = program(&process.command);
    assert!(script.contains(&format!("--ro-bind-fd 100 '{custom}'")), "{script}");
    assert!(script.contains(&format!("exec 100<'{custom}' || exit 126")), "{script}");
}

#[cfg(unix)]
#[test]
fn custom_grants_that_include_heronite_data_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let protected = dir.path().join("launcher data");
    std::fs::create_dir(&protected).unwrap();
    let s = settings(json!({
        KEY: { "enabled": true },
        "heroniteSandboxFilesystem": {
            "additionalPaths": [{ "path": protected, "access": "readWrite" }]
        }
    }));
    let p = probe();
    let mut context = PlanContext::load(&DataPaths::at(dir.path()));
    context.paths = DataPaths::at(dir.path());
    let bwrap = p.bwrap().unwrap();
    let result = Mounts::build(&context, &p, &s, Owner::Game("g1"), &Request::default(), &bwrap);
    assert!(result.unwrap_err().contains("launcher data"));
}

#[cfg(unix)]
#[test]
fn protected_directories_and_their_aliases_remain_protected() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("launcher-data");
    let home = dir.path().join("home");
    let runtime = dir.path().join("runtimes/proton");
    let library = runtime.join("lib");
    let private = dir.path().join("private");
    for path in [&data, &home, &library, &private] {
        std::fs::create_dir_all(path).unwrap();
    }
    symlink(&private, home.join(".ssh")).unwrap();
    let runtime_link = dir.path().join("runtime-link");
    symlink(&runtime, &runtime_link).unwrap();

    let context = PlanContext::load(&DataPaths::at(&data));
    let probe = FakeProbe::new(&home.to_string_lossy());
    let bwrap = self::probe().bwrap().unwrap();
    for (path, access, expected) in [
        (library.as_path(), "readWrite", "read-only"),
        (runtime.parent().unwrap(), "readWrite", "read-only"),
        (private.as_path(), "readOnly", "credentials"),
    ] {
        let s = settings(json!({
            KEY: { "enabled": true },
            "wineVersion": { "bin": runtime_link.join("proton"), "name": "Proton", "type": "proton" },
            "heroniteSandboxFilesystem": { "additionalPaths": [{ "path": path, "access": access }] }
        }));
        let message = Mounts::build(&context, &probe, &s, Owner::Game("g1"), &Request::default(), &bwrap).unwrap_err();
        assert!(message.contains(expected), "{message}");
    }
}

#[cfg(unix)]
#[test]
fn malformed_child_rule_stops_launch_instead_of_dropping_the_denial() {
    let dir = tempfile::tempdir().unwrap();
    let s = settings(json!({
        KEY: { "enabled": true },
        "heroniteSandboxFilesystem": { "additionalPaths": [
            { "path": dir.path(), "access": "readOnly" },
            { "path": dir.path().join("child"), "access": "unrecognized" }
        ] }
    }));
    let p = probe().with_file("/home/u/Games/lin/run.sh", b"#!/bin/sh\n");
    let plan = plan(&p, &s, &game("/home/u/Games/lin/run.sh", "linux"));
    assert!(matches!(plan, LaunchPlan::Unavailable(ref why) if why.contains("filesystem permissions are invalid")), "{plan:?}");
}

#[cfg(unix)]
#[test]
fn read_only_custom_parent_may_contain_the_game_but_writable_parent_may_not() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("library");
    let game_dir = parent.join("current game");
    std::fs::create_dir_all(&game_dir).unwrap();
    let game_path = game_dir.join("run.sh");
    std::fs::write(&game_path, "#!/bin/sh\\nexit 0\\n").unwrap();
    let path = parent.to_string_lossy().into_owned();
    let game = game(&game_path.to_string_lossy(), "linux");
    let probe = probe().with_file(&game_path.to_string_lossy(), b"#!/bin/sh\\n");

    let readonly = settings(json!({
        KEY: { "enabled": true },
        "heroniteSandboxFilesystem": {
            "additionalPaths": [{ "path": path, "access": "readOnly" }]
        }
    }));
    let allowed = plan(&probe, &readonly, &game);
    assert!(allowed.process().is_some_and(|process| process.sandboxed), "{allowed:?}");

    let writable = settings(json!({
        KEY: { "enabled": true },
        "heroniteSandboxFilesystem": {
            "additionalPaths": [{ "path": path, "access": "readWrite" }]
        }
    }));
    let rejected = plan(&probe, &writable, &game);
    assert!(rejected.unavailable_reason().is_some_and(|reason| reason.contains("contains the game installation")), "{rejected:?}");
}

#[cfg(unix)]
#[test]
fn steam_launch_is_explicitly_outside_the_sandbox() {
    let linux = settings(json!({KEY: {"enabled": true}}));
    let m = LocalGameMeta { launch_kind: "steam-uri".into(), steam_app_id: Some("70".into()), ..meta() };
    let p = probe().with_bin("steam", "/usr/bin/steam");
    let plan = build_plan_with_settings(&ctx(), &p, &game("/x", "linux"), Some(&m), &linux, &LaunchOptions::default());
    assert!(matches!(plan, LaunchPlan::SteamUri { .. }), "{plan:?}");
    let off = settings(json!({KEY: {"enabled": false}}));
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

#[cfg(unix)]
#[test]
fn relative_game_paths_never_share_the_launchers_working_directory() {
    let p = probe();
    let s = settings(json!({ KEY: { "enabled": true } }));
    let context = ctx();
    let bwrap = p.bwrap().unwrap();
    let build = |folder| {
        let req = Request { folder, ..Default::default() };
        Mounts::build(&context, &p, &s, Owner::Game("g1"), &req, &bwrap).unwrap().binds
    };
    for folder in [".", "..", "games/relative", "/tmp/../etc"] {
        assert_eq!(build(Some(folder)), build(None));
    }
}
