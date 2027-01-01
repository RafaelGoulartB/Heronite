use super::*;
use crate::emulators::{UserEmulator, UserEmulatorProfile};
use crate::probe::FakeProbe;
use crate::settings::{GameSettings, GlobalSettings};
use heronite_data::models::{GameInfo, InstallInfo, LocalGameMeta, LocalGameRom};
use heronite_data::DataPaths;
use serde_json::{json, Value};

#[cfg(unix)]
const UMU: &str = "/hr/tools/runtimes/umu/umu_run.py";

fn ctx(global: Value) -> PlanContext {
    let mut c = PlanContext::load(&DataPaths::at("/hr"));
    c.global = GlobalSettings::from_defaults(global.as_object().cloned().unwrap_or_default());
    c
}

fn settings(v: Value) -> GameSettings {
    GameSettings::from_map(v.as_object().unwrap(), "/home/u")
}

fn sideload(name: &str, exe: &str, platform: &str) -> GameInfo {
    GameInfo {
        runner: "sideload".into(),
        app_name: name.into(),
        title: format!("Title of {name}"),
        install: InstallInfo { executable: Some(exe.into()), platform: Some(platform.into()), ..Default::default() },
        ..Default::default()
    }
}

fn meta(kind: &str) -> LocalGameMeta {
    LocalGameMeta { app_name: "g".into(), runner: "sideload".into(), launch_kind: kind.into(), title: "Game".into(), ..Default::default() }
}

#[cfg(unix)]
fn proton_probe() -> FakeProbe {
    FakeProbe::new("/home/u").with_path("/p/GE/proton").with_path(UMU).with_path("/games/win/game.exe").with_path("/pfx")
}

#[cfg(unix)]
fn proton_settings() -> GameSettings {
    settings(json!({
        "wineVersion": {"bin": "/p/GE/proton", "name": "GE-Proton9", "type": "proton"},
        "winePrefix": "/pfx",
        "enviromentOptions": [{"key": "PROTON_PREFER_SDL", "value": "1"}],
        "launcherArgs": "-windowed -w 1920"
    }))
}

#[cfg(target_os = "linux")]
#[test]
fn edited_games_follow_wrapper_defaults_unless_opted_out() {
    use heronite_data::game_config::{set_game_setting, set_global_setting};
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let home = "/home/u";
    let game = sideload("g", "/g/run.sh", "linux");
    let probe = FakeProbe::new(home).with_file("/g/run.sh", b"#!/bin/sh\n");
    let command = || {
        let plan = build_plan(&PlanContext::load(&paths), &probe, &game, Some(&meta("executable")), &Default::default());
        let LaunchPlan::Native(p) = plan else { panic!("{plan:?}") };
        p.command
    };
    set_game_setting(&paths, "g", home, "launcherArgs", json!("--fast")).unwrap();
    set_global_setting(&paths, home, "wrapperOptions", json!([{"exe":"game-performance"}])).unwrap();
    let wrapped = command();
    assert_eq!(wrapped.program, "game-performance");
    assert_eq!(wrapped.args, ["/g/run.sh", "--fast"]);
    set_game_setting(&paths, "g", home, "wrapperOptions", json!([])).unwrap();
    set_global_setting(&paths, home, "wrapperOptions", json!([{"exe":"other"}])).unwrap();
    assert_eq!(command().program, "/g/run.sh");
    set_game_setting(&paths, "g", home, "wrapperOptions", Value::Null).unwrap();
    set_global_setting(&paths, home, "wrapperOptions", json!([{"exe":"next"}])).unwrap();
    assert_eq!(command().program, "next");
}

#[cfg(unix)]
#[test]
fn linux_script_runs_native_with_wrappers_and_env() {
    let probe = FakeProbe::new("/home/u").with_file("/g/run.sh", b"#!/bin/sh\n").with_bin("gamemoderun", "/usr/bin/gamemoderun");
    let s = settings(json!({"useGameMode": true, "launcherArgs": "--fast \"a b\"", "nvidiaPrime": true}));
    let game = sideload("g", "/g/run.sh", "linux");
    let plan = build_plan_with_settings(
        &ctx(json!({})),
        &probe,
        &game,
        Some(&meta("executable")),
        &s,
        &LaunchOptions { extra_args: vec!["--extra".into()], ..Default::default() },
    );
    let LaunchPlan::Native(p) = plan else { panic!("{plan:?}") };
    assert_eq!(p.command.program, "/usr/bin/gamemoderun");
    assert_eq!(p.command.args, ["/g/run.sh", "--fast", "a b", "--extra"]);
    assert_eq!(p.command.cwd.as_deref(), Some("/g"));
    assert_eq!(p.command.env["HEROIC_APP_NAME"], "g");
    assert_eq!(p.command.env["DRI_PRIME"], "1");
    assert_eq!(p.stop.kill_patterns, ["run.sh"]);
    assert_eq!(p.make_executable, None);
    let locked = FakeProbe::new("/home/u").with_non_executable("/g/run.sh").with_file("/g/run.sh", b"#!/bin/sh\n");
    let m = LocalGameMeta { run_as: Some("linux".into()), ..meta("executable") };
    let LaunchPlan::Native(p) =
        build_plan_with_settings(&ctx(json!({})), &locked, &game, Some(&m), &settings(json!({})), &Default::default())
    else {
        panic!()
    };
    assert_eq!(p.make_executable.as_deref(), Some("/g/run.sh"));
}

#[cfg(target_os = "linux")]
#[test]
fn sandboxed_type2_appimages_default_to_extract_and_run() {
    if !crate::sandbox::supported() {
        return;
    }
    const ENV: &str = "APPIMAGE_EXTRACT_AND_RUN";
    const IMAGE: &str = "/g/Paper Cut";
    const HEADER: &[u8] = b"\x7fELF\x02\x01\x01\x00AI\x02";
    let probe = FakeProbe::new("/home/u").with_path("/g").with_file(IMAGE, HEADER).with_bwrap((0, 11, 0));
    let game = sideload("g", IMAGE, "linux");
    let sandboxed = settings(json!({"heroniteSandbox": {"enabled": true}}));
    let unsandboxed = settings(json!({"heroniteSandbox": {"enabled": false}}));
    let plan = |probe: &FakeProbe, game: &GameInfo, settings: &GameSettings| {
        let plan = build_plan_with_settings(&ctx(json!({})), probe, game, Some(&meta("executable")), settings, &Default::default());
        let LaunchPlan::Native(p) = plan else { panic!("{plan:?}") };
        p
    };

    let p = plan(&probe, &game, &sandboxed);
    assert!(p.sandboxed);
    assert_eq!(p.command.env[ENV], "1");
    assert!(p.command.args.iter().any(|arg| arg == IMAGE));

    let p = plan(&probe, &game, &unsandboxed);
    assert!(!p.sandboxed);
    assert!(!p.command.env.contains_key(ENV));

    let override_env = settings(json!({
        "heroniteSandbox": {"enabled": true},
        "enviromentOptions": [{"key": ENV, "value": "0"}]
    }));
    assert_eq!(plan(&probe, &game, &override_env).command.env[ENV], "0");
    assert!(!plan(&probe.clone().with_env(ENV, "0"), &game, &sandboxed).command.env.contains_key(ENV));

    let other = sideload("g", "/g/run.AppImage", "linux");
    for header in [b"\x7fELF".as_slice(), b"\x7fELF\x02\x01\x01\x00AI\x01"] {
        let probe = probe.clone().with_file("/g/run.AppImage", header);
        assert!(!plan(&probe, &other, &sandboxed).command.env.contains_key(ENV));
    }

    let mut command_game = sideload("g", "", "linux");
    command_game.install.install_path = Some("/g".into());
    command_game.rest.insert(heronite_data::sideload::COMMAND_KEY.into(), json!("'./Paper Cut' --fast"));
    assert_eq!(plan(&probe, &command_game, &sandboxed).command.env[ENV], "1");

    command_game.rest.insert(heronite_data::sideload::COMMAND_KEY.into(), json!("papercut --fast"));
    let probe = probe.with_bin("papercut", IMAGE);
    assert_eq!(plan(&probe, &command_game, &sandboxed).command.env[ENV], "1");
}

#[cfg(unix)]
#[test]
fn on_nixos_prebuilt_programs_start_through_the_packages_runner() {
    const RUN: &str = "/nix/store/x-heronite-native-run/bin/heronite-native-run";
    let words = |c: &Command| std::iter::once(&c.program).chain(&c.args).cloned().collect::<Vec<_>>();
    let plan = |probe: &FakeProbe, game: &GameInfo, s: serde_json::Value| {
        build_plan_with_settings(&ctx(json!({})), probe, game, Some(&meta("executable")), &settings(s), &Default::default())
    };
    let elsewhere = FakeProbe::new("/home/u")
        .with_file("/g/run.sh", b"#!/bin/bash\n")
        .with_file("/g/game.exe", b"MZ")
        .with_file("/w/wine", b"\x7fELF\x02\x01\0/lib64/ld-linux-x86-64.so.2\0")
        .with_path("/w/wineserver")
        .with_file("/p/GE/proton", b"#!/usr/bin/env python3\n")
        .with_path(UMU)
        .with_bin("gamemoderun", "/bin/gamemoderun")
        .with_env("HERONITE_NATIVE_RUN", RUN)
        .with_path(RUN);
    let nixos = elsewhere.clone().with_path("/etc/NIXOS");

    let native = sideload("g", "/g/run.sh", "linux");
    for (probe, run) in [(&nixos, vec![RUN]), (&elsewhere, vec![])] {
        let p = plan(probe, &native, json!({"useGameMode": true}));
        assert_eq!(words(&p.process().unwrap().command), [vec!["/bin/gamemoderun"], run, vec!["/g/run.sh"]].concat());
    }

    let windows = sideload("g", "/g/game.exe", "Windows");
    let wine = json!({"wineVersion": {"bin": "/w/wine", "name": "W", "type": "wine"}, "winePrefix": "/pfx"});
    for (probe, run) in [(&nixos, vec![RUN]), (&elsewhere, vec![])] {
        let p = plan(probe, &windows, wine.clone());
        let p = p.process().unwrap();
        let with = |rest: &[&'static str]| [run.clone(), rest.to_vec()].concat();
        assert_eq!(words(&p.command), with(&["/w/wine", "/g/game.exe"]));
        assert_eq!(
            p.pre_commands.iter().map(words).collect::<Vec<_>>(),
            [with(&["/w/wine", "wineboot", "--init"]), with(&["/w/wineserver", "--wait"])]
        );
        assert_eq!(words(p.wait_after_exit.as_ref().unwrap()), with(&["/w/wineserver", "--wait"]));
        assert_eq!(words(&p.stop.commands[0]), with(&["/w/wineserver", "-k"]));
    }

    // umu brings an environment of its own; Proton without it does not.
    let proton = json!({"wineVersion": {"bin": "/p/GE/proton", "name": "P", "type": "proton"}, "winePrefix": "/pfx"});
    let p = plan(&nixos, &windows, proton.clone());
    assert_eq!(words(&p.process().unwrap().command), [UMU, "/g/game.exe"]);
    let mut direct = proton;
    direct["disableUMU"] = json!(true);
    let p = plan(&nixos, &windows, direct);
    assert_eq!(words(&p.process().unwrap().command), [RUN, "/p/GE/proton", "waitforexitandrun", "/g/game.exe"]);
}

#[cfg(unix)]
#[test]
fn native_missing_executable_and_missing_tool_are_unavailable() {
    let game = sideload("g", "/g/run.sh", "linux");
    let m = LocalGameMeta { run_as: Some("linux".into()), ..meta("executable") };
    let plan = build_plan_with_settings(&ctx(json!({})), &FakeProbe::new("/h"), &game, Some(&m), &settings(json!({})), &Default::default());
    assert_eq!(plan, LaunchPlan::Unavailable("Executable not found: /g/run.sh".into()));

    let probe = FakeProbe::new("/h").with_file("/g/run.sh", b"#!/bin/sh");
    let plan =
        build_plan_with_settings(&ctx(json!({})), &probe, &game, Some(&m), &settings(json!({"useGameMode": true})), &Default::default());
    assert!(plan.unavailable_reason().unwrap().contains("gamemoderun"));

    let none = sideload("g", "", "Windows");
    let plan = build_plan_with_settings(
        &ctx(json!({})),
        &FakeProbe::new("/h"),
        &none,
        Some(&meta("unavailable")),
        &settings(json!({})),
        &Default::default(),
    );
    assert_eq!(plan, LaunchPlan::Unavailable("No executable is configured for this game".into()));
}

#[cfg(unix)]
#[test]
fn windows_exe_uses_umu_with_proton_path() {
    let game = sideload("g", "/games/win/game.exe", "Windows");
    let plan = build_plan_with_settings(
        &ctx(json!({})),
        &proton_probe(),
        &game,
        Some(&meta("executable")),
        &proton_settings(),
        &Default::default(),
    );
    let LaunchPlan::Wine { process, runtime, prefix } = plan else { panic!("{plan:?}") };
    assert_eq!(runtime, WineRuntime::Umu);
    assert_eq!(prefix, "/pfx");
    let c = &process.command;
    assert_eq!(c.program, UMU);
    assert_eq!(c.args, ["/games/win/game.exe", "-windowed", "-w", "1920"]);
    assert_eq!(c.cwd.as_deref(), Some("/games/win"));
    assert_eq!(c.env["PROTONPATH"], "/p/GE");
    assert_eq!(c.env["WINEPREFIX"], "/pfx");
    assert_eq!(c.env["GAMEID"], "umu-0");
    assert_eq!(c.env["PROTON_VERB"], "waitforexitandrun");
    assert_eq!(c.env["PROTON_PREFER_SDL"], "1");
}

#[cfg(unix)]
#[test]
fn missing_prefix_files_trigger_prefix_creation() {
    let game = sideload("g", "/games/win/game.exe", "Windows");
    let probe = proton_probe();
    let plan = build_plan_with_settings(&ctx(json!({})), &probe, &game, Some(&meta("executable")), &proton_settings(), &Default::default());
    let LaunchPlan::Wine { process, .. } = plan else { panic!() };
    assert_eq!(process.create_dirs, ["/pfx"]);
    assert_eq!(process.pre_commands.len(), 1);
    assert_eq!(process.pre_commands[0].args, ["createprefix"]);
    assert_eq!(process.pre_commands[0].env["PROTON_VERB"], "run");
}

#[cfg(unix)]
#[test]
fn disabled_umu_runs_proton_directly() {
    let probe = FakeProbe::new("/home/u").with_path("/p/GE/proton").with_path("/games/win/game.exe");
    let game = sideload("g", "/games/win/game.exe", "Windows");
    let LaunchPlan::Wine { process, runtime, .. } =
        build_plan_with_settings(&ctx(json!({})), &probe, &game, Some(&meta("executable")), &proton_settings(), &Default::default())
    else {
        panic!()
    };
    assert_eq!(runtime, WineRuntime::Umu);
    assert_eq!(process.command.program, UMU);
    assert!(process.prep.umu);
    assert!(process.notes.iter().any(|n| n.contains("umu-run")));
    assert_eq!(process.prep.wine.as_ref().unwrap().wine_prefix, "/pfx");
    let LaunchPlan::Wine { process, .. } = build_plan_with_settings(
        &ctx(json!({})),
        &proton_probe(),
        &game,
        Some(&meta("executable")),
        &proton_settings(),
        &Default::default(),
    ) else {
        panic!()
    };
    assert!(!process.prep.umu);
    let probe2 = proton_probe();
    let mut s = proton_settings();
    s.disable_umu = Some(true);
    let LaunchPlan::Wine { runtime, .. } =
        build_plan_with_settings(&ctx(json!({})), &probe2, &game, Some(&meta("executable")), &s, &Default::default())
    else {
        panic!()
    };
    assert_eq!(runtime, WineRuntime::Proton);
    let LaunchPlan::Wine { process, .. } =
        build_plan_with_settings(&ctx(json!({})), &probe2, &game, Some(&meta("executable")), &s, &Default::default())
    else {
        panic!()
    };
    assert_eq!(process.command.program, "/p/GE/proton");
    assert_eq!(process.command.args[..2], ["waitforexitandrun", "/games/win/game.exe"]);
    assert!(!process.prep.umu);
}

#[cfg(unix)]
#[test]
fn plain_wine_waits_for_wineserver() {
    let probe = FakeProbe::new("/home/u").with_path("/w/bin/wine").with_path("/w/bin/wineserver").with_path("/games/win/game.exe");
    let s = settings(json!({"wineVersion": {"bin": "/w/bin/wine", "name": "Wine", "type": "wine"}, "winePrefix": "/pfx"}));
    let game = sideload("g", "/games/win/game.exe", "Windows");
    let LaunchPlan::Wine { process, runtime, .. } = build_plan_with_settings(&ctx(json!({})), &probe, &game, None, &s, &Default::default())
    else {
        panic!()
    };
    assert_eq!(runtime, WineRuntime::Wine);
    assert_eq!(process.command.program, "/w/bin/wine");
    assert_eq!(process.command.args, ["/games/win/game.exe"]);
    assert_eq!(process.wait_after_exit.as_ref().unwrap().program, "/w/bin/wineserver");
    assert_eq!(process.wait_after_exit.as_ref().unwrap().args, ["--wait"]);
    assert_eq!(process.stop.commands[0].program, "/w/bin/wineserver");
    assert_eq!(process.stop.commands[0].args, ["-k"]);
    assert_eq!(process.pre_commands[0].args, ["wineboot", "--init"]);
}

#[test]
fn steam_games_become_uris_when_steam_exists() {
    let m = LocalGameMeta { steam_app_id: Some("400".into()), ..meta("steam-uri") };
    let game = sideload("steam_400", "/usr/bin/steam", "linux");
    let with_steam = if cfg!(windows) {
        let root = std::path::PathBuf::from(r"C:\fixture\Steam");
        FakeProbe::new("/h").with_path(&root.join("steam.exe").to_string_lossy()).with_steam_roots(vec![root])
    } else {
        FakeProbe::new("/h").with_bin("steam", "/usr/bin/steam")
    };
    assert_eq!(
        build_plan_with_settings(&ctx(json!({})), &with_steam, &game, Some(&m), &settings(json!({})), &Default::default()),
        LaunchPlan::SteamUri { app_id: "400".into(), uri: "steam://rungameid/400".into(), extras: Default::default() }
    );
    let plan = build_plan_with_settings(&ctx(json!({})), &FakeProbe::new("/h"), &game, Some(&m), &settings(json!({})), &Default::default());
    assert_eq!(plan, LaunchPlan::Unavailable(crate::steam::not_found_message()));
    assert_eq!(crate::steam::not_found_message().ends_with("on PATH"), !cfg!(windows));
}

#[test]
fn steam_games_start_with_the_users_command_even_without_steam() {
    let m = LocalGameMeta { steam_app_id: Some("400".into()), ..meta("steam-uri") };
    let mut game = sideload("steam_400", "/usr/bin/steam", "linux");
    game.install.install_path = Some("/lib/common/Portal".into());
    let probe = FakeProbe::new("/h").with_bin("aurora", "/usr/bin/aurora").with_path("/lib/common/Portal");
    let c = ctx(json!({ crate::steam_command::KEY: "aurora launch {id}" }));
    let LaunchPlan::Native(p) = build_plan_with_settings(&c, &probe, &game, Some(&m), &settings(json!({})), &Default::default()) else {
        panic!("not the user's command")
    };
    assert_eq!((p.command.program.as_str(), p.command.args.as_slice()), ("aurora", &["launch".to_string(), "400".to_string()][..]));
    assert_eq!(p.handoff.and_then(|h| h.folder).as_deref(), Some("/lib/common/Portal"));
}

#[test]
fn another_launcher_starts_its_games_and_the_session_can_follow_them() {
    let mut m = LocalGameMeta {
        source: "lutris".into(),
        launcher_args: Some("lutris lutris:rungameid/12".into()),
        ..meta(heronite_data::launchers::LAUNCH_KIND)
    };
    m.extra.insert(heronite_data::launchers::PREFIX_KEY.into(), json!("/pfx/celeste"));
    let mut game = sideload("lutris_12", "", "windows");
    game.install.install_path = Some("/games/celeste".into());
    let probe = FakeProbe::new("/h").with_bin("lutris", "/usr/bin/lutris").with_path("/games/celeste");
    let s = GameSettings::default();
    let plan = build_plan_with_settings(&ctx(json!({})), &probe, &game, Some(&m), &s, &Default::default());
    let LaunchPlan::Native(p) = plan else { panic!("{plan:?}") };
    assert_eq!((p.command.program.as_str(), p.command.args.as_slice()), ("lutris", &["lutris:rungameid/12".to_string()][..]));
    assert_eq!(p.command.cwd.as_deref(), Some("/games/celeste"));
    let handoff = p.handoff.unwrap();
    assert_eq!((handoff.prefix.as_deref(), handoff.folder.as_deref()), (Some("/pfx/celeste"), Some("/games/celeste")));
    assert!(handoff.client.is_none(), "a launcher's game is followed by its processes, not by a client's");
    let plan = build_plan_with_settings(&ctx(json!({})), &FakeProbe::new("/h"), &game, Some(&m), &settings(json!({})), &Default::default());
    assert_eq!(plan, LaunchPlan::Unavailable("Lutris was not found on this PC".into()));
    if heronite_platform::supported(heronite_platform::Feature::Sandbox) {
        let explicit = settings(json!({"heroniteSandbox": {"enabled": true}}));
        let denied = build_plan_with_settings(&ctx(json!({})), &probe, &game, Some(&m), &explicit, &Default::default());
        assert!(matches!(denied, LaunchPlan::Unavailable(ref why) if why.contains("cannot run in the sandbox")), "{denied:?}");
    }
}

fn emu_ctx(emu: UserEmulator) -> PlanContext {
    let mut c = ctx(json!({}));
    c.emulators.emulators.push(emu);
    c
}

fn profile(id: &str, args: &str) -> UserEmulatorProfile {
    UserEmulatorProfile { id: id.into(), definition_profile_id: Some(id.into()), arguments: args.into(), ..Default::default() }
}

fn emu_meta(roms: &[&str]) -> LocalGameMeta {
    LocalGameMeta {
        emulator_id: Some("e1".into()),
        emulator_profile_id: Some("custom".into()),
        roms: Some(roms.iter().map(|r| LocalGameRom { name: None, path: r.to_string(), extra: Default::default() }).collect()),
        ..meta("emulator")
    }
}

#[test]
fn native_emulator_gets_its_rom_and_stop_pattern() {
    let emu = UserEmulator {
        id: "e1".into(),
        definition_id: "custom".into(),
        name: "PCSX2".into(),
        executable: "/emu/pcsx2.AppImage".into(),
        launch_kind: "native".into(),
        profiles: vec![profile("custom", "{ImagePath}")],
        ..Default::default()
    };
    let probe = FakeProbe::new("/h").with_path("/emu/pcsx2.AppImage").with_path("/roms/a.iso").with_path("/roms/b.iso");
    let m = LocalGameMeta { selected_rom_path: Some("/roms/b.iso".into()), ..emu_meta(&["/roms/a.iso", "/roms/b.iso"]) };
    let game = sideload("g", "/emu/pcsx2.AppImage", "linux");
    let plan = build_plan_with_settings(&emu_ctx(emu), &probe, &game, Some(&m), &settings(json!({})), &Default::default());
    let LaunchPlan::Emulator { process, emulator, rom } = plan else { panic!("{plan:?}") };
    assert_eq!(emulator, "PCSX2");
    assert_eq!(rom.as_deref(), Some("/roms/b.iso"));
    assert_eq!(process.command.program, "/emu/pcsx2.AppImage");
    assert_eq!(process.command.args, ["/roms/b.iso"]);
    assert_eq!(process.command.cwd.as_deref(), Some("/emu"));
    assert!(process.command.env.is_empty());
    assert!(!process.sandboxed, "emulator processes remain outside the sandbox by default");
    assert_eq!(process.stop.kill_patterns, ["pcsx2.AppImage"]);
}

// Issue #667: a RetroArch profile without its core started `retroarch -L {CorePath}`.
#[test]
fn a_retroarch_profile_needs_its_core_to_launch() {
    let retroarch = |core: Option<&str>| UserEmulator {
        id: "e1".into(),
        definition_id: "retroarch".into(),
        name: "RetroArch".into(),
        executable: "/emu/retroarch".into(),
        launch_kind: "native".into(),
        profiles: vec![UserEmulatorProfile {
            name: "PlayStation".into(),
            core_path: core.map(Into::into),
            ..profile("ps1", "-L {CorePath} {ImagePath}")
        }],
        ..Default::default()
    };
    let probe = FakeProbe::new("/h").with_path("/emu/retroarch").with_path("/roms/x5.bin").with_path("/emu/cores/swanstation_libretro.so");
    let m = LocalGameMeta { emulator_profile_id: Some("ps1".into()), ..emu_meta(&["/roms/x5.bin"]) };
    let game = sideload("g", "/emu/retroarch", "linux");
    let plan_with = |core: Option<&str>| {
        build_plan_with_settings(&emu_ctx(retroarch(core)), &probe, &game, Some(&m), &settings(json!({})), &Default::default())
    };
    let no_core =
        LaunchPlan::Unavailable("No RetroArch core is set for the PlayStation profile. Choose its core on the Emulators page.".into());
    assert_eq!(plan_with(None), no_core);
    assert_eq!(plan_with(Some(" ")), no_core);
    assert_eq!(
        plan_with(Some("/emu/cores/gone_libretro.so")),
        LaunchPlan::Unavailable("The RetroArch core of the PlayStation profile was not found: /emu/cores/gone_libretro.so".into())
    );
    let plan = plan_with(Some("/emu/cores/swanstation_libretro.so"));
    let LaunchPlan::Emulator { process, .. } = plan else { panic!("{plan:?}") };
    assert_eq!(process.command.args, ["-L", "/emu/cores/swanstation_libretro.so", "/roms/x5.bin"]);
    // A profile without `{CorePath}` (a core-less custom command) still starts.
    let custom = UserEmulator { profiles: vec![profile("ps1", "{ImagePath}")], ..retroarch(None) };
    let plan = build_plan_with_settings(&emu_ctx(custom), &probe, &game, Some(&m), &settings(json!({})), &Default::default());
    let LaunchPlan::Emulator { process, .. } = plan else { panic!("{plan:?}") };
    assert_eq!(process.command.args, ["/roms/x5.bin"]);
}

// RetroArch gets the core as it is written: only a file that is certainly not there stops the launch.
#[test]
fn a_retroarch_core_is_looked_for_where_retroarch_would() {
    let in_folder = std::path::Path::new("/emu").join("cores/snes9x.so").to_string_lossy().into_owned();
    let probe = FakeProbe::new("/h")
        .with_path("/emu/retroarch")
        .with_path("/roms/x5.bin")
        .with_path(&in_folder)
        .with_path("/emu/cores/snes9x.so")
        .with_path("/h/cores/snes9x.so");
    let m = LocalGameMeta { emulator_profile_id: Some("ps1".into()), ..emu_meta(&["/roms/x5.bin"]) };
    let game = sideload("g", "/emu/retroarch", "linux");
    let plan_with = |core: &str| {
        let emu = UserEmulator {
            id: "e1".into(),
            definition_id: "retroarch".into(),
            executable: "/emu/retroarch".into(),
            launch_kind: "native".into(),
            profiles: vec![UserEmulatorProfile { core_path: Some(core.into()), ..profile("ps1", "-L {CorePath} {ImagePath}") }],
            ..Default::default()
        };
        build_plan_with_settings(&emu_ctx(emu), &probe, &game, Some(&m), &settings(json!({})), &Default::default())
    };
    for (core, passed) in [
        ("cores/snes9x.so", "cores/snes9x.so"),
        ("{InstallDir}/cores/snes9x.so", "/emu/cores/snes9x.so"),
        ("~/cores/snes9x.so", "~/cores/snes9x.so"),
        ("snes9x_libretro", "snes9x_libretro"),
        (":/cores/snes9x.so", ":/cores/snes9x.so"),
    ] {
        let plan = plan_with(core);
        let LaunchPlan::Emulator { process, .. } = plan else { panic!("{core}: {plan:?}") };
        assert_eq!(process.command.args, ["-L", passed, "/roms/x5.bin"]);
    }
    for gone in ["cores/gone.so", "{InstallDir}/cores/gone.so", "~/cores/gone.so", "/emu/cores/gone.so"] {
        let plan = plan_with(gone);
        assert!(matches!(&plan, LaunchPlan::Unavailable(why) if why.contains(gone)), "{gone}: {plan:?}");
    }
}

// A Flatpak RetroArch's core path may be one only its sandbox sees.
#[cfg(unix)]
#[test]
fn a_flatpak_retroarch_core_is_not_looked_for_on_the_host() {
    let emu = UserEmulator {
        id: "e1".into(),
        definition_id: "retroarch".into(),
        executable: "flatpak".into(),
        launch_kind: "flatpak".into(),
        flatpak_id: Some("org.libretro.RetroArch".into()),
        profiles: vec![UserEmulatorProfile {
            core_path: Some("/app/lib/libretro/swanstation_libretro.so".into()),
            ..profile("ps1", "-L {CorePath} {ImagePath}")
        }],
        ..Default::default()
    };
    let probe = FakeProbe::new("/h").with_path("/roms/x5.bin");
    let m = LocalGameMeta { emulator_profile_id: Some("ps1".into()), ..emu_meta(&["/roms/x5.bin"]) };
    let game = sideload("g", "flatpak", "linux");
    let plan = build_plan_with_settings(&emu_ctx(emu), &probe, &game, Some(&m), &settings(json!({})), &Default::default());
    let LaunchPlan::Emulator { process, .. } = plan else { panic!("{plan:?}") };
    assert_eq!(process.command.args, ["run", "org.libretro.RetroArch", "-L", "/app/lib/libretro/swanstation_libretro.so", "/roms/x5.bin"]);
}

#[cfg(target_os = "linux")]
#[test]
fn an_emulator_with_an_explicit_sandbox_request_fails_closed() {
    let emu = UserEmulator {
        id: "e1".into(),
        definition_id: "custom".into(),
        name: "PCSX2".into(),
        executable: "/emu/pcsx2.AppImage".into(),
        launch_kind: "native".into(),
        profiles: vec![profile("custom", "{ImagePath}")],
        ..Default::default()
    };
    let probe = FakeProbe::new("/h").with_path("/emu/pcsx2.AppImage").with_path("/roms/a.iso");
    let game = sideload("g", "/emu/pcsx2.AppImage", "linux");
    let dir = tempfile::tempdir().unwrap();
    let mut context = emu_ctx(emu);
    context.paths = DataPaths::at(dir.path());
    context.global =
        GlobalSettings::from_defaults(json!({"heroniteSandbox": {"enabled": true, "network": true}}).as_object().unwrap().clone());
    let meta = emu_meta(&["/roms/a.iso"]);
    let path = context.paths.game_config(&game.app_name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for local in [json!({}), json!({"network": true}), json!({"enabled": false})] {
        std::fs::write(&path, json!({ (game.app_name.clone()): { "heroniteSandbox": local } }).to_string()).unwrap();
        let plan = build_plan(&context, &probe, &game, Some(&meta), &Default::default());
        assert!(matches!(plan, LaunchPlan::Emulator { ref process, .. } if !process.sandboxed), "{plan:?}");
    }
    std::fs::write(path, json!({ (game.app_name.clone()): { "heroniteSandbox": { "enabled": true } } }).to_string()).unwrap();
    let plan = build_plan(&context, &probe, &game, Some(&meta), &Default::default());
    assert!(matches!(plan, LaunchPlan::Unavailable(ref reason) if reason.contains("sandbox does not run emulators")), "{plan:?}");
}

#[cfg(unix)]
#[test]
fn exe_emulators_run_through_wine() {
    let emu = UserEmulator {
        id: "e1".into(),
        definition_id: "custom".into(),
        executable: "/games/win/game.exe".into(),
        launch_kind: "wine".into(),
        profiles: vec![profile("custom", "-fullscreen {ImagePath}")],
        ..Default::default()
    };
    let probe = proton_probe().with_path("/roms/a.iso");
    let m = emu_meta(&["/roms/a.iso"]);
    let game = sideload("g", "/games/win/game.exe", "Windows");
    let mut s = settings(json!({
        "wineVersion": {"bin": "/p/GE/proton", "name": "GE-Proton9", "type": "proton"},
        "winePrefix": "/pfx", "heroniteSandbox": {"enabled": true}, "heroniteSharedFolders": ["/roms"]
    }));
    s.sandbox_override = None;
    let LaunchPlan::Wine { process, .. } = build_plan_with_settings(&emu_ctx(emu), &probe, &game, Some(&m), &s, &Default::default()) else {
        panic!()
    };
    assert_eq!(process.command.env[crate::shared_folders::ENV_KEY], "/roms");
    assert_eq!(process.command.args, ["/games/win/game.exe", "-fullscreen", "/roms/a.iso"]);
}

#[test]
fn a_steam_address_opens_through_steam() {
    // A store extension's `steam` game: no Steam id in its overlay, the address in its entry.
    let m = LocalGameMeta { source: "ext:psn".into(), ..Default::default() };
    let mut game = sideload("ext-psn-1", "", "Browser");
    game.rest.insert("browserUrl".into(), json!("steam://rungameid/620"));
    let with_steam = if cfg!(windows) {
        let root = std::path::PathBuf::from(r"C:\fixture\Steam");
        FakeProbe::new("/h").with_path(&root.join("steam.exe").to_string_lossy()).with_steam_roots(vec![root])
    } else {
        FakeProbe::new("/h").with_bin("steam", "/usr/bin/steam")
    };
    let plan = |probe: &FakeProbe, game: &GameInfo| {
        build_plan_with_settings(&ctx(json!({})), probe, game, Some(&m), &GameSettings::default(), &Default::default())
    };
    let opened = LaunchPlan::SteamUri { app_id: "620".into(), uri: "steam://rungameid/620".into(), extras: Default::default() };
    assert_eq!(plan(&with_steam, &game), opened);
    assert_eq!(plan(&FakeProbe::new("/h"), &game), LaunchPlan::Unavailable(crate::steam::not_found_message()));
    for other in ["steam://rungameid/", "steam://rungameid/6x", "steam://install/620"] {
        game.rest.insert("browserUrl".into(), json!(other));
        assert!(plan(&with_steam, &game).unavailable_reason().is_some(), "{other}");
    }
}

#[test]
fn browser_games_build_a_browser_plan_and_validate_url() {
    let probe = FakeProbe::new("/h");
    let c = ctx(json!({}));
    let s = settings(json!({}));

    let mut game = sideload("b", "", "Browser");
    game.rest.insert("browserUrl".into(), json!("https://example.com/play"));
    assert_eq!(
        build_plan_with_settings(&c, &probe, &game, None, &s, &Default::default()),
        LaunchPlan::Browser { url: "https://example.com/play".into() }
    );

    let sandboxed = settings(json!({ "heroniteSandbox": { "enabled": true } }));
    assert_eq!(
        build_plan_with_settings(&c, &probe, &game, None, &sandboxed, &Default::default()),
        LaunchPlan::Browser { url: "https://example.com/play".into() }
    );

    let mut http = sideload("b2", "", "browser");
    http.rest.insert("browserUrl".into(), json!("http://localhost:8080/game"));
    assert_eq!(
        build_plan_with_settings(&c, &probe, &http, None, &s, &Default::default()),
        LaunchPlan::Browser { url: "http://localhost:8080/game".into() }
    );

    let mut bare = sideload("b3", "", "Browser");
    bare.rest.insert("browserUrl".into(), json!("example.com/play"));
    assert_eq!(
        build_plan_with_settings(&c, &probe, &bare, None, &s, &Default::default()),
        LaunchPlan::Browser { url: "https://example.com/play".into() }
    );

    let missing = sideload("b4", "", "Browser");
    let plan = build_plan_with_settings(&c, &probe, &missing, None, &s, &Default::default());
    assert!(plan.unavailable_reason().unwrap().contains("URL"), "{plan:?}");

    for bad in ["file:///etc/passwd", "javascript:alert(1)", "https://", "-flag"] {
        let mut g = sideload("b5", "", "Browser");
        g.rest.insert("browserUrl".into(), json!(bad));
        let plan = build_plan_with_settings(&c, &probe, &g, None, &s, &Default::default());
        assert!(plan.unavailable_reason().is_some(), "expected {bad} to be rejected, got {plan:?}");
    }
}

#[test]
fn unknown_runners_and_uninstalled_store_games_are_unavailable() {
    let zoom = GameInfo { runner: "zoom".into(), app_name: "x".into(), ..Default::default() };
    let plan = build_plan_with_settings(&ctx(json!({})), &FakeProbe::new("/h"), &zoom, None, &settings(json!({})), &Default::default());
    assert!(plan.unavailable_reason().unwrap().contains("zoom"));
    for runner in ["gog", "nile", "itch"] {
        let game = GameInfo { runner: runner.into(), app_name: "x".into(), ..Default::default() };
        let plan = build_plan_with_settings(&ctx(json!({})), &FakeProbe::new("/h"), &game, None, &settings(json!({})), &Default::default());
        assert!(plan.unavailable_reason().unwrap().contains("not installed"), "{runner}");
    }
}

#[cfg(unix)]
fn store_game(runner: &str, app: &str, path: &str, platform: &str) -> GameInfo {
    GameInfo {
        runner: runner.into(),
        app_name: app.into(),
        title: "Store Game".into(),
        is_installed: true,
        install: InstallInfo { install_path: Some(path.into()), platform: Some(platform.into()), ..Default::default() },
        ..Default::default()
    }
}

#[cfg(unix)]
#[test]
fn a_program_picked_for_an_itch_file_does_not_start_in_place_of_another_one() {
    let probe = FakeProbe::new("/h").with_path("/games/tic80/tic80").with_path("/games/tic80 2/tic80").with_path("/games/tic80 2/other");
    let mut game = store_game("itch", "10", "/games/tic80", "linux");
    game.install.executable = Some("/games/tic80/tic80".into());
    let started = |game: &GameInfo, target: &str| {
        let plan =
            build_plan_with_settings(&ctx(json!({})), &probe, game, None, &settings(json!({ "targetExe": target })), &Default::default());
        let process = plan.process().unwrap_or_else(|| panic!("{plan:?}")).command.clone();
        std::iter::once(process.program).chain(process.args).find(|a| a.starts_with("/games")).unwrap()
    };
    assert_eq!(started(&game, "/games/tic80 2/other"), "/games/tic80 2/other");
    game.rest.insert(heronite_data::models::OTHER_INSTALLS.into(), json!(["/games/tic80 2"]));
    assert_eq!(started(&game, "/games/tic80 2/other"), "/games/tic80/tic80", "that one is of the game's other file");
    assert_eq!(started(&game, "/games/tic80/tic80"), "/games/tic80/tic80");
}

#[cfg(unix)]
#[test]
fn the_itch_app_starts_only_the_copies_it_lists_and_only_when_chosen() {
    let probe = FakeProbe::new("/h").with_path("/games/g").with_path("/games/g/game");
    let mut game = store_game("itch", "10", "/games/g", "linux");
    game.install.executable = Some("/games/g/game".into());
    let chosen = json!({ crate::itch_launcher::KEY: true });
    let plan = |global: &serde_json::Value, game: &GameInfo| {
        build_plan_with_settings(&ctx(global.clone()), &probe, game, None, &settings(json!({})), &Default::default())
    };
    let program = |global: &serde_json::Value, game: &GameInfo| plan(global, game).process().unwrap().command.program.clone();
    crate::itch_launcher::pretend(Some("/h/.itch/itch-setup"));
    assert_eq!(program(&chosen, &game), "/games/g/game", "butler installed it");
    game.install.rest.insert(heronite_data::models::ITCH_APP.into(), json!({"alone": true}));
    assert_eq!(program(&json!({}), &game), "/games/g/game", "butler is the default");
    assert_eq!(program(&chosen, &game), "/h/.itch/itch-setup");
    crate::itch_launcher::pretend(None);
    assert!(plan(&chosen, &game).unavailable_reason().unwrap().contains("butler"), "the app was removed");
}

#[cfg(unix)]
#[test]
fn gog_windows_games_run_their_primary_task_in_wine() {
    let info = br#"{"playTasks": [{"category": "game", "isPrimary": true, "type": "FileTask", "path": "bin\\game.exe", "arguments": "-x", "workingDir": "bin"}]}"#;
    let probe = proton_probe().with_path("/games/gog").with_path("/games/gog/bin/game.exe").with_file("/games/gog/goggame-42.info", info);
    let game = store_game("gog", "42", "/games/gog", "windows");
    let plan = build_plan_with_settings(&ctx(json!({})), &probe, &game, None, &proton_settings(), &Default::default());
    let LaunchPlan::Wine { process, .. } = plan else { panic!("{plan:?}") };
    let args = &process.command.args;
    assert!(args.iter().any(|a| a == "/games/gog/bin/game.exe"), "{args:?}");
    assert!(args.ends_with(&["-x".to_string(), "-windowed".into(), "-w".into(), "1920".into()]), "{args:?}");
    assert_eq!(process.command.cwd.as_deref(), Some("/games/gog/bin"));
    assert_eq!(process.command.env["HEROIC_APP_SOURCE"], "gog");
    assert_eq!(process.prep.cloud_saves, None);
    let first = process.prep.first_launch.expect("first launch setup");
    assert_eq!((first.runner.as_str(), first.app_name.as_str()), ("gog", "42"));
    let mut sync = proton_settings();
    sync.auto_sync_saves = true;
    let LaunchPlan::Wine { process, .. } = build_plan_with_settings(&ctx(json!({})), &probe, &game, None, &sync, &Default::default())
    else {
        panic!()
    };
    assert_eq!(process.prep.cloud_saves, Some(CloudSaves::new("gog", "")));

    let bare = proton_probe().with_path("/games/gog");
    let plan = build_plan_with_settings(&ctx(json!({})), &bare, &game, None, &proton_settings(), &Default::default());
    assert!(plan.unavailable_reason().unwrap().contains("goggame-42.info"), "{plan:?}");
}

#[cfg(unix)]
const MAKO_LAUNCH: &str = "/hr/tools/mako/current/bin/mako-launch";
#[cfg(unix)]
const MAKO_CONF: &str = "/hr/tools/mako/launcher.conf";
#[cfg(unix)]
const MAKO_LIVE: &str = "/hr/tools/mako/bin/mako-launch";

#[cfg(unix)]
fn proton_with(extra: Value) -> GameSettings {
    let mut v = json!({
        "wineVersion": {"bin": "/p/GE/proton", "name": "GE-Proton9", "type": "proton"},
        "winePrefix": "/pfx", "launcherArgs": "-windowed"
    });
    v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    settings(v)
}

#[cfg(unix)]
fn mako_ctx() -> PlanContext {
    let mut c = ctx(json!({}));
    c.mako_support = Ok(());
    c
}

#[cfg(unix)]
#[test]
fn mako_launch_starts_umu_with_the_frame_generation_variables() {
    let game = sideload("g", "/games/win/game.exe", "Windows");
    let probe = proton_probe().with_path(MAKO_LAUNCH).with_path(MAKO_CONF).with_path(MAKO_LIVE);
    let s = proton_with(json!({"heroniteMako": true, "heroniteMakoMultiplier": 3}));
    let plan = build_plan_with_settings(&mako_ctx(), &probe, &game, Some(&meta("executable")), &s, &Default::default());
    let LaunchPlan::Wine { process, runtime: WineRuntime::Umu, .. } = plan else { panic!("{plan:?}") };
    let c = &process.command;
    assert_eq!(c.program, MAKO_LAUNCH);
    assert_eq!(c.args, [UMU, "/games/win/game.exe", "-windowed"]);
    assert_eq!((c.env["MAKO_ENV"].as_str(), c.env["MAKO_MULTIPLIER"].as_str()), ("1", "3"));
    assert_eq!(c.env["MAKO_LAUNCH_CONFIG"], MAKO_CONF);
    assert!(!process.prep.mako && !process.notes.iter().any(|n| n.contains("MAKO")), "{:?}", process.notes);
    assert_eq!(c.env["PRESSURE_VESSEL_FILESYSTEMS_RW"], "/hr/tools/mako");
}
