//! Epic games through the `legendary` CLI (port of Heroic's `LegendaryGame.launch` and
//! `getWineFlags`).

use heronite_data::models::GameInfo;
use heronite_i18n::tr;
use serde_json::Value;

use crate::env::{build_wrappers_in, setup_env_vars, setup_wine_env_vars, setup_wrapper_env_vars, Env};
use crate::host::{run_mode, unavailable_reason, Os, RunMode};
use crate::plan::{CloudSaves, Command, FirstLaunch, Handoff, LaunchOptions, LaunchPlan, PlanContext, PrepSpec, ProcessPlan, StopSpec};
use crate::probe::Probe;
use crate::sandbox;
use crate::settings::GameSettings;
use crate::wine;

/// First existing candidate, else `legendary` on `PATH`.
pub fn find_legendary(ctx: &PlanContext, probe: &dyn Probe) -> Option<String> {
    crate::store_tools::LEGENDARY.find(ctx, probe)
}

/// Heroic's `known_fixes.json` env variables for a game of `store` (`epic`, `gog`, `amazon`).
pub(crate) fn known_fixes_env(ctx: &PlanContext, store: &str, app_name: &str) -> Env {
    let mut env = Env::new();
    let fixes = ctx
        .known_fixes
        .as_ref()
        .and_then(|k| k.get(store))
        .and_then(|e| e.get(app_name))
        .and_then(|f| f.get("envVariables"))
        .and_then(Value::as_object);
    for (k, v) in fixes.into_iter().flatten() {
        let value = match v {
            Value::String(s) => s.clone(),
            Value::Null => continue,
            other => other.to_string(),
        };
        env.insert(k.clone(), value);
    }
    env
}

/// `known_fixes.json` entries that change the prefix: the winetricks verbs and the programs to run
/// in it (`installFixes`), for a game of `store`.
pub fn known_fixes_steps(ctx: &PlanContext, store: &str, app_name: &str) -> (Vec<String>, Vec<String>) {
    let entry = ctx.known_fixes.as_ref().and_then(|k| k.get(store)).and_then(|e| e.get(app_name));
    let list = |key: &str| -> Vec<String> {
        entry
            .and_then(|f| f.get(key))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string)).collect())
            .unwrap_or_default()
    };
    (list("winetricks"), list("runInPrefix"))
}

/// The umu id cached for `<runner>_<appName>`.
pub(crate) fn cached_umu_id(ctx: &PlanContext, runner: &str, app_name: &str) -> Option<String> {
    ctx.umu_ids.as_ref()?.get(format!("{runner}_{app_name}"))?.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

fn flag(rest: &heronite_data::models::Extra, key: &str) -> bool {
    rest.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn game_args(app: &str, s: &GameSettings, opts: &LaunchOptions) -> (String, Vec<String>) {
    use crate::launch_option::LaunchOption;
    let (launched, option_args) = match &s.launch_option {
        Some(LaunchOption::Dlc { app_name, .. }) => (app_name.as_str(), String::new()),
        Some(LaunchOption::Basic { parameters, .. }) => (app, parameters.clone()),
        None => (app, String::new()),
    };
    let extra = Some(option_args)
        .into_iter()
        .chain(opts.extra_args.iter().cloned())
        .chain(Some(s.launcher_args.clone()))
        .filter(|a| !a.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (launched.to_string(), crate::args::split_windows_args(&extra))
}

fn launch_args(app: &str, s: &GameSettings, opts: &LaunchOptions) -> (String, Vec<String>) {
    let (launched, extra) = game_args(app, s, opts);
    let mut args = vec!["launch".into(), launched.clone()];
    args.extend(extra);
    (launched, args)
}

fn option_flags(ctx: &PlanContext, game: &GameInfo, s: &GameSettings, opts: &LaunchOptions) -> Vec<String> {
    let mut args = Vec::new();
    if opts.skip_version_check {
        args.push("--skip-version-check".into());
    }
    let language = if !s.language.is_empty() { Some(s.language.clone()) } else { ctx.ui_language.clone() };
    if let Some(l) = language {
        args.extend(["--language".into(), l]);
    }
    if let Some(exe) = opts.alt_exe.clone().filter(|e| !e.is_empty()) {
        args.extend(["--override-exe".into(), exe]);
    } else if !s.target_exe.is_empty() {
        args.extend(["--override-exe".into(), s.target_exe.clone()]);
    }
    if s.offline_mode || opts.offline {
        args.push("--offline".into());
    }
    if flag(&game.rest, "isEAManaged") {
        args.push("--origin".into());
    }
    if flag(&game.rest, "isUbisoftManaged") {
        args.push("--ubisoft".into());
    }
    args
}

fn build_native(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    s: &GameSettings,
    opts: &LaunchOptions,
    legendary: String,
    install_path: &str,
    third_party: bool,
) -> LaunchPlan {
    let app = game.app_name.as_str();
    let mut env = setup_wrapper_env_vars(app, "legendary");
    env.extend(s.env_options.iter().cloned());
    // Forward an inherited host LEGENDARY_WRAPPER_EXE into the plan env so
    // `legendary_windows::parse` honors it the same way legendary does on Linux.
    if !env.contains_key(crate::fake_epic::WRAPPER_ENV_KEY) {
        if let Some(wrapper) = probe.env_var(crate::fake_epic::WRAPPER_ENV_KEY).filter(|v| !v.trim().is_empty()) {
            env.insert(crate::fake_epic::WRAPPER_ENV_KEY.into(), wrapper);
        }
    }
    env.insert("LEGENDARY_CONFIG_PATH".into(), ctx.paths.legendary_config_dir().to_string_lossy().into_owned());
    let (_, mut args) = launch_args(app, s, opts);
    args.extend(option_flags(ctx, game, s, opts));
    args.push(crate::legendary_windows::JSON.into());
    let mut prep = PrepSpec::default();
    if s.auto_sync_saves && !s.offline_mode && !opts.offline && !s.saves_path.trim().is_empty() {
        prep.cloud_saves = Some(CloudSaves::new("legendary", &s.saves_path));
    }
    let store_managed = third_party || flag(&game.rest, "isEAManaged") || flag(&game.rest, "isUbisoftManaged");
    prep.fake_epic_exe = crate::fake_epic::is_requested(ctx, probe, app, s, &env, store_managed);
    prep.first_launch = Some(FirstLaunch {
        runner: "legendary".into(),
        app_name: app.to_string(),
        install_path: install_path.to_string(),
        platform: game.install.platform.clone().unwrap_or_default(),
        ea_managed: flag(&game.rest, "isEAManaged"),
        ubisoft_managed: flag(&game.rest, "isUbisoftManaged"),
        ..Default::default()
    });
    // A stop ends the game's job; a game that left it (started again through
    // another program) is found by its program's name.
    let exe = game.install.executable.as_deref().map(crate::emulators::node_basename).filter(|n| !n.is_empty());
    let stop = StopSpec { kill_patterns: exe.into_iter().collect(), commands: Vec::new() };
    // A game that hands itself to another process at once is followed by the
    // programs running from its folder.
    let handoff =
        (!third_party && !install_path.is_empty()).then(|| Handoff { folder: Some(install_path.to_string()), ..Default::default() });
    LaunchPlan::Legendary {
        app_name: app.to_string(),
        process: ProcessPlan {
            command: Command { program: legendary.clone(), args, env, cwd: Some(crate::emulators::node_dirname(&legendary)) },
            stop,
            prep,
            handoff,
            ask_legendary: true,
            ..Default::default()
        },
    }
}

pub fn build(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, settings: &GameSettings, opts: &LaunchOptions) -> LaunchPlan {
    let app = game.app_name.as_str();
    if !game.is_installed {
        return LaunchPlan::Unavailable(tr!("This Epic game is not installed").into());
    }
    let install_path = game.install.install_path.as_deref().unwrap_or("");
    // EA app / Ubisoft Connect games live inside the prefix, with their store
    // app; legendary only opens them through it (`--origin` / `--ubisoft`).
    let third_party = game.rest.get("thirdPartyManagedApp").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    if !third_party && (install_path.is_empty() || !probe.exists(install_path)) {
        return LaunchPlan::Unavailable(tr!("Install folder not found: {install_path}", install_path));
    }
    if crate::epic_launcher::manages(&ctx.global, game) {
        let (launched, args) = game_args(app, settings, opts);
        return crate::epic_launcher::build(game, &launched, &args, crate::epic_launcher::available());
    }
    let Some(legendary) = find_legendary(ctx, probe) else {
        return LaunchPlan::Unavailable(tr!("The legendary binary was not found").into());
    };

    // A Windows build on Windows runs as it is; on Linux every Epic game runs
    // through Wine/Proton.
    let os = Os::from_name(game.install.platform.as_deref().unwrap_or("")).unwrap_or(Os::Windows);
    match run_mode(os) {
        RunMode::Native => return build_native(ctx, probe, game, settings, opts, legendary, install_path, third_party),
        RunMode::Unavailable if Os::HOST == Os::Windows => return LaunchPlan::Unavailable(unavailable_reason(os)),
        _ => {}
    }

    let wine = match wine::prepare_for_launch(ctx, probe, settings) {
        Ok(w) => w,
        Err(e) => return LaunchPlan::Unavailable(e),
    };
    let s = &wine.settings;

    // umu goes into the wrapper list so legendary starts the game through it.
    let through_umu = wine.umu.is_some();

    // Environment, later entries win (same order as Heroic).
    let mut env = setup_wrapper_env_vars(app, "legendary");
    env.extend(setup_env_vars(s, Some(install_path), probe));
    env.extend(known_fixes_env(ctx, "epic", app));
    // Keep the user's explicit USE_FAKE_EPIC_EXE in the env so the logged env
    // agrees with `fake_epic::is_requested` when turning a known fix off.
    if let Some((_, v)) = s.env_options.iter().rev().find(|(k, _)| k == crate::fake_epic::ENV_KEY) {
        env.insert(crate::fake_epic::ENV_KEY.into(), v.clone());
    }
    env.extend(setup_wine_env_vars(s, game.folder_name.as_deref().unwrap_or("0"), &ctx.runtime_dir(), probe));
    if wine.umu.is_some() {
        if let Some(id) = cached_umu_id(ctx, "legendary", app) {
            env.insert("GAMEID".into(), id);
        }
    }
    let fg = match crate::frame_gen::apply(&mut env, s, ctx, probe) {
        Ok(fg) => fg,
        Err(err) => return LaunchPlan::Unavailable(tr!("Launch aborted: {error}", error = err)),
    };
    let reshade = crate::gfxmods::apply(&mut env, &ctx.paths, app, s, true);
    env.insert("LEGENDARY_CONFIG_PATH".into(), ctx.paths.legendary_config_dir().to_string_lossy().into_owned());

    // legendary stays outside the sandbox (it signs in to Epic); the game
    // it starts through the wrappers runs inside.
    let req = sandbox::Request { folder: Some(install_path).filter(|p| !p.is_empty()), read: Vec::new(), env: Some(&env) };
    let prelude = match sandbox::prelude(ctx, probe, s, sandbox::Owner::Prefix(&s.wine_prefix), &req) {
        Ok(p) => p,
        Err(e) => return LaunchPlan::Unavailable(e),
    };
    let wp = build_wrappers_in(s, probe, wine.umu.as_deref(), prelude.as_deref(), fg.wrapper.as_deref());
    if let Some(err) = wp.error {
        return LaunchPlan::Unavailable(tr!("Launch aborted: {error}", error = err));
    }
    let mut wrappers = wp.wrappers;
    wrappers.extend(wine.run.clone());
    let wrapper_joined = shlex::try_join(wrappers.iter().map(String::as_str)).unwrap_or_else(|_| wrappers.join(" "));

    let (launched, mut args) = launch_args(app, s, opts);
    match s.wine_version.kind.as_str() {
        "proton" => {
            args.push("--no-wine".into());
            let wrapper = if wine.umu.is_some() {
                wrapper_joined.clone()
            } else {
                format!("{wrapper_joined} \"{}\" waitforexitandrun", s.wine_version.bin)
            };
            args.extend(["--wrapper".into(), wrapper.trim().to_string()]);
        }
        _ => {
            args.extend(["--wine".into(), s.wine_version.bin.clone()]);
            if !wrapper_joined.is_empty() {
                args.extend(["--wrapper".into(), wrapper_joined.clone()]);
            }
        }
    }
    args.extend(option_flags(ctx, game, s, opts));

    let stop = StopSpec { kill_patterns: vec![launched], commands: vec![wine.shutdown_command(&env)] };
    // Heroic creates a missing prefix (`verifyWinePrefix`) before anything
    // else touches it, so DXVK can be installed into it.
    let (create_dirs, pre_commands) =
        if wine.prefix_missing(probe) { (vec![s.wine_prefix.clone()], wine.prefix_creation(&env)) } else { (vec![], vec![]) };
    let (pre_commands, _, stop) = sandbox::confine(prelude.as_deref(), pre_commands, None, stop);
    // Cloud saves are synced around the launch when `autoSyncSaves` is on
    // and there is a folder to sync.
    let mut prep = wine.prep_spec();
    prep.mako = fg.prepare;
    if s.auto_sync_saves && !s.offline_mode && !opts.offline && !s.saves_path.trim().is_empty() {
        prep.cloud_saves = Some(CloudSaves::new("legendary", &s.saves_path));
    }
    let store_managed = third_party || flag(&game.rest, "isEAManaged") || flag(&game.rest, "isUbisoftManaged");
    prep.fake_epic_exe = crate::fake_epic::is_requested(ctx, probe, app, s, &env, store_managed);
    // Redistributables, EOS overlay and known fixes: once per game and prefix.
    let (winetricks, run_in_prefix) = known_fixes_steps(ctx, "epic", app);
    prep.first_launch = Some(FirstLaunch {
        runner: "legendary".into(),
        app_name: app.to_string(),
        install_path: install_path.to_string(),
        platform: game.install.platform.clone().unwrap_or_default(),
        ea_managed: flag(&game.rest, "isEAManaged"),
        ubisoft_managed: flag(&game.rest, "isUbisoftManaged"),
        winetricks,
        run_in_prefix,
        stale_files: Vec::new(),
        post_install: Vec::new(),
    });
    // What legendary starts (`--override-exe` first): MangoHud's config may be its own.
    let game_program = [opts.alt_exe.as_deref(), Some(s.target_exe.as_str()), game.install.executable.as_deref()]
        .into_iter()
        .flatten()
        .find(|e| !e.is_empty())
        .map(str::to_string);
    LaunchPlan::Legendary {
        app_name: app.to_string(),
        process: ProcessPlan {
            command: Command { program: legendary.clone(), args, env, cwd: Some(crate::emulators::node_dirname(&legendary)) },
            stop,
            create_dirs,
            pre_commands,
            prep,
            notes: wine.notes.into_iter().chain(reshade).chain(fg.notes).chain(wp.notes).collect(),
            through_umu,
            sandboxed: prelude.is_some(),
            game_program,
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{build_plan_with_settings, LaunchPlan};
    use crate::probe::FakeProbe;
    use heronite_data::models::InstallInfo;
    use heronite_data::DataPaths;
    use serde_json::json;

    const UMU: &str = "/hr/tools/runtimes/umu/umu_run.py";

    fn ctx() -> PlanContext {
        let mut c = PlanContext::load(&DataPaths::at("/hr"));
        c.ui_language = Some("en".into());
        c.known_fixes = Some(json!({"epic": {"Calluna": {"envVariables": {"FOO": "bar", "FLAG": true}}}}));
        c.umu_ids = Some(json!({"legendary_Calluna": "umu-870780", "legendary_Other": null}));
        c
    }

    fn game() -> GameInfo {
        let mut g = GameInfo {
            runner: "legendary".into(),
            app_name: "Calluna".into(),
            title: "Control".into(),
            is_installed: true,
            folder_name: Some("Control".into()),
            install: InstallInfo { install_path: Some("/games/Control".into()), platform: Some("Windows".into()), ..Default::default() },
            ..Default::default()
        };
        g.rest.insert("isEAManaged".into(), json!(false));
        g
    }

    fn probe() -> FakeProbe {
        FakeProbe::new("/home/u")
            .with_env("HERONITE_LEGENDARY_BIN", "/lg/legendary")
            .with_path("/lg/legendary")
            .with_path("/games/Control")
            .with_path("/p/GE/proton")
            .with_path(UMU)
            .with_bin("gamemoderun", "/usr/bin/gamemoderun")
    }

    fn settings(extra: serde_json::Value) -> GameSettings {
        let mut base = json!({
            "wineVersion": {"bin": "/p/GE/proton", "name": "GE-Proton9", "type": "proton"},
            "winePrefix": "/pfx", "launcherArgs": "-nolauncher",
            "enviromentOptions": [{"key": "PROTON_PREFER_SDL", "value": "1"}]
        });
        for (k, v) in extra.as_object().unwrap() {
            base[k] = v.clone();
        }
        GameSettings::from_map(base.as_object().unwrap(), "/home/u")
    }

    #[test]
    fn the_games_arguments_reach_legendary_the_windows_way() {
        let s = settings(json!({"launcherArgs": r"-userdir C:\Users\me\saves -x 'a b' -name Rafa's"}));
        let (launched, args) = launch_args("Calluna", &s, &LaunchOptions { extra_args: vec!["--go".into()], ..Default::default() });
        assert_eq!(launched, "Calluna");
        assert_eq!(args, ["launch", "Calluna", "--go", "-userdir", r"C:\Users\me\saves", "-x", "a b", "-name", "Rafa's"]);
    }

    #[cfg(unix)]
    #[test]
    fn proton_through_umu_goes_in_the_wrapper() {
        let s = settings(json!({"useGameMode": true, "targetExe": "Binaries/Alt.exe"}));
        let plan = build_plan_with_settings(
            &ctx(),
            &probe(),
            &game(),
            None,
            &s,
            &LaunchOptions { skip_version_check: true, ..Default::default() },
        );
        let LaunchPlan::Legendary { process, app_name } = plan else { panic!("{plan:?}") };
        assert_eq!(app_name, "Calluna");
        let c = &process.command;
        assert_eq!(c.program, "/lg/legendary");
        assert_eq!(
            c.args,
            [
                "launch",
                "Calluna",
                "-nolauncher",
                "--no-wine",
                "--wrapper",
                &format!("/usr/bin/gamemoderun {UMU}"),
                "--skip-version-check",
                "--language",
                "en",
                "--override-exe",
                "Binaries/Alt.exe"
            ]
        );
        assert_eq!(c.env["LEGENDARY_CONFIG_PATH"], "/hr/legendaryConfig/legendary");
        assert_eq!(c.env["GAMEID"], "umu-870780");
        assert_eq!(c.env["PROTONPATH"], "/p/GE");
        assert_eq!(c.env["WINEPREFIX"], "/pfx");
        assert_eq!(c.env["STEAM_COMPAT_INSTALL_PATH"], "/games/Control");
        assert_eq!(c.env["SteamGameId"], "heroic-Control");
        assert_eq!(c.env["FOO"], "bar");
        assert_eq!(c.env["FLAG"], "true");
        assert_eq!(c.env["HEROIC_APP_RUNNER"], "legendary");
        assert_eq!(process.stop.kill_patterns, ["Calluna"]);
    }

    fn legendary_process(probe: &FakeProbe, s: &GameSettings, opts: &LaunchOptions) -> ProcessPlan {
        match build_plan_with_settings(&ctx(), probe, &game(), None, s, opts) {
            LaunchPlan::Legendary { process, .. } => process,
            other => panic!("{other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn on_nixos_wine_and_proton_without_umu_start_through_the_packages_runner() {
        const RUN: &str = "/nix/store/x-heronite-native-run/bin/heronite-native-run";
        let probe = FakeProbe { heads: Default::default(), ..probe() }
            .with_path("/etc/NIXOS")
            .with_path(RUN)
            .with_env("HERONITE_NATIVE_RUN", RUN)
            .with_file("/p/GE/proton", b"#!/usr/bin/env python3\n")
            .with_file("/w/bin/wine", b"\x7fELF\x02\x01\0/lib64/ld-linux-x86-64.so.2\0")
            .with_path("/w/bin/wineserver");
        let args = |s: serde_json::Value| {
            let c = legendary_process(&probe, &settings(s), &LaunchOptions::default()).command;
            assert_eq!(c.program, "/lg/legendary");
            c.args.join(" ")
        };
        let proton = args(json!({"disableUMU": true}));
        assert!(proton.contains(&format!("--no-wine --wrapper {RUN} \"/p/GE/proton\" waitforexitandrun")), "{proton}");
        let wine = args(json!({"wineVersion": {"bin": "/w/bin/wine", "name": "W", "type": "wine"}}));
        assert!(wine.contains(&format!("--wine /w/bin/wine --wrapper {RUN}")), "{wine}");
        assert!(!args(json!({})).contains(RUN), "umu brings its own environment");
    }

    #[test]
    fn play_anyway_passes_skip_version_check() {
        let p = probe();
        let s = settings(json!({}));
        let normal = legendary_process(&p, &s, &Default::default());
        assert!(!normal.command.args.contains(&"--skip-version-check".to_string()));
        let anyway = LaunchOptions { skip_version_check: true, ..Default::default() };
        let process = legendary_process(&p, &s, &anyway);
        assert!(process.command.args.contains(&"--skip-version-check".to_string()));
    }

    #[test]
    fn play_offline_passes_offline_once() {
        let p = probe();
        let s = settings(json!({}));
        let offline = "--offline".to_string();
        assert!(!legendary_process(&p, &s, &Default::default()).command.args.contains(&offline));
        let once = LaunchOptions { offline: true, ..Default::default() };
        assert_eq!(legendary_process(&p, &s, &once).command.args.iter().filter(|a| **a == offline).count(), 1);
        let both = settings(json!({"offlineMode": true}));
        assert_eq!(legendary_process(&p, &both, &once).command.args.iter().filter(|a| **a == offline).count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_prefix_is_created_before_the_game_starts() {
        let p = probe();
        let process = legendary_process(&p, &settings(json!({})), &Default::default());
        assert_eq!(process.create_dirs, ["/pfx"]);
        assert_eq!(process.pre_commands[0].program, UMU);
        assert_eq!(process.pre_commands[0].args, ["createprefix"]);
        assert_eq!(process.pre_commands[0].env["PROTON_VERB"], "run");
        assert_eq!(process.pre_commands[0].env["WINEPREFIX"], "/pfx");
        let mut ready = probe().with_path("/pfx");
        for f in ["dosdevices", "drive_c", "system.reg", "user.reg", "userdef.reg"] {
            ready = ready.with_path(&format!("/pfx/pfx/{f}"));
        }
        for f in ["pfx.lock", "tracked_files", "version", "config_info"] {
            ready = ready.with_path(&format!("/pfx/{f}"));
        }
        let process = legendary_process(&ready, &settings(json!({})), &Default::default());
        assert!(process.create_dirs.is_empty() && process.pre_commands.is_empty());
        let cut_short = ready.with_path(&format!("/pfx/{}", crate::wine::CREATING_MARKER));
        let process = legendary_process(&cut_short, &settings(json!({})), &Default::default());
        assert_eq!(process.pre_commands[0].args, ["createprefix"]);
    }

    #[cfg(unix)]
    #[test]
    fn plain_wine_uses_wine_flag() {
        let p = FakeProbe::new("/home/u")
            .with_env("HERONITE_LEGENDARY_BIN", "/lg/legendary")
            .with_path("/lg/legendary")
            .with_path("/games/Control")
            .with_path("/w/bin/wine")
            .with_path("/w/bin/wineserver")
            .with_bin("mangohud", "/usr/bin/mangohud");
        let s = settings(json!({
            "wineVersion": {"bin": "/w/bin/wine", "name": "Wine", "type": "wine"},
            "showMangohud": true, "offlineMode": true
        }));
        let LaunchPlan::Legendary { process, .. } = build_plan_with_settings(&ctx(), &p, &game(), None, &s, &Default::default()) else {
            panic!()
        };
        let a = &process.command.args;
        assert_eq!(a[3..7], ["--wine", "/w/bin/wine", "--wrapper", "/usr/bin/mangohud --dlsym"]);
        assert!(a.contains(&"--offline".to_string()));
        assert_eq!(process.stop.commands[0].program, "/w/bin/wineserver");
    }

    #[test]
    fn unavailable_cases() {
        let c = ctx();
        let mut not_installed = game();
        not_installed.is_installed = false;
        assert!(build_plan_with_settings(&c, &probe(), &not_installed, None, &settings(json!({})), &Default::default())
            .unavailable_reason()
            .unwrap()
            .contains("not installed"));
        let no_dir = FakeProbe::new("/h").with_env("HERONITE_LEGENDARY_BIN", "/lg/legendary").with_path("/lg/legendary");
        assert!(build_plan_with_settings(&c, &no_dir, &game(), None, &settings(json!({})), &Default::default())
            .unavailable_reason()
            .unwrap()
            .contains("Install folder"));
        let no_bin = FakeProbe::new("/h").with_path("/games/Control").with_path("/p/GE/proton");
        assert!(build_plan_with_settings(&c, &no_bin, &game(), None, &settings(json!({})), &Default::default())
            .unavailable_reason()
            .unwrap()
            .contains("legendary binary"));
    }
}
