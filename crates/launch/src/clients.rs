//! Games a Windows store client starts (`heronite_data::clients`: Battle.net, the EA app, Ubisoft
//! Connect, the Rockstar Games Launcher).

use std::path::{Path, PathBuf};

use heronite_data::clients::{ea_version_key, machine_drive, prefix_of, Client, EA_DESKTOP, EA_PROGRAMS};
use heronite_data::game_config::{has_saved_ntsync, ntsync_by_variable};
use heronite_data::models::{GameInfo, LocalGameMeta};
use heronite_i18n::tr;

use crate::args::split_windows_args;
use crate::env::join;
use crate::host::{run_mode, Os, RunMode};
use crate::plan::{ClientHandoff, Command, Handoff, LaunchPlan, PlanContext, ProcessPlan, StopSpec, WineRuntime};
use crate::probe::Probe;
use crate::settings::{client_settings_map, GameSettings, JsonMap};
use crate::wine_tools::{alongside_command, kill_prefix_command, UMU_NSENTER};

/// The plan of a game the client named in `meta.source` starts. `own`: what the game sets of how
/// its client starts, when not what its file says.
pub(crate) fn build(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, meta: &LocalGameMeta, own: Option<&JsonMap>) -> LaunchPlan {
    build_as(ctx, probe, game, meta, own, run_mode(Os::Windows))
}

fn build_as(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    meta: &LocalGameMeta,
    own: Option<&JsonMap>,
    mode: RunMode,
) -> LaunchPlan {
    let no_method = || LaunchPlan::Unavailable(tr!("This game has no launch method").into());
    let Some(client) = Client::from_id(&meta.source) else { return no_method() };
    let args = split_windows_args(meta.launcher_args.as_deref().unwrap_or_default());
    if args.is_empty() {
        return no_method();
    }
    match mode {
        RunMode::Native => native_plan(probe, game, client, args),
        RunMode::Wine | RunMode::Unavailable => wine_plan(ctx, probe, game, client, args, own),
    }
}

fn not_set_up(client: Client) -> LaunchPlan {
    LaunchPlan::Unavailable(tr!("{client} is not set up. Set it up in Stores and apps → {client}.", client = client.name()))
}

fn game_folder(probe: &dyn Probe, game: &GameInfo) -> Option<String> {
    game.install.install_path.clone().filter(|f| !f.is_empty() && probe.exists(f))
}

fn handoff(client: Client, folder: Option<String>, join: Command) -> Handoff {
    let client = ClientHandoff {
        name: client.name().to_string(),
        programs: client.programs().iter().map(|p| p.to_string()).collect(),
        main: client.main_program().to_string(),
        join,
        ..Default::default()
    };
    Handoff { folder, client: Some(client), ..Default::default() }
}

pub(crate) fn link_command(uri: &str) -> Command {
    if !cfg!(windows) {
        return Command { program: "xdg-open".into(), args: vec![uri.to_string()], ..Default::default() };
    }
    let args = vec!["url.dll,FileProtocolHandler".to_string(), uri.to_string()];
    Command { program: "rundll32.exe".into(), args, ..Default::default() }
}

/// How Windows opens the link `uri`, with which `client` starts a game of `folder` (an Epic game that
/// the store manages), and how the game is followed.
pub(crate) fn linked(client: Client, uri: &str, folder: String) -> (Command, Handoff) {
    let command = link_command(uri);
    (command.clone(), handoff(client, Some(folder), command))
}

fn native_plan(probe: &dyn Probe, game: &GameInfo, client: Client, args: Vec<String>) -> LaunchPlan {
    let Some(exe) = native_exe(probe, client) else { return not_set_up(client) };
    let Some(folder) = game_folder(probe, game) else {
        return LaunchPlan::Unavailable(tr!(
            "The folder of this game was not found. Refresh the games of {client} in Stores and apps → {client}.",
            client = client.name()
        ));
    };
    let cwd = Path::new(&exe).parent().map(|d| d.to_string_lossy().into_owned()).filter(|d| !d.is_empty());
    let command = Command { program: exe, args, env: Default::default(), cwd };
    LaunchPlan::Native(ProcessPlan {
        command: command.clone(),
        notes: vec![format!("{} starts the game", client.name())],
        handoff: Some(handoff(client, Some(folder), command)),
        ..Default::default()
    })
}

fn native_exe(probe: &dyn Probe, client: Client) -> Option<String> {
    let drive = machine_drive(|k| probe.env_var(k));
    let exists = |p: &Path| probe.exists(&p.to_string_lossy());
    let usual = client.exe_candidates().iter().map(|rel| drive.path(rel)).find(|p| exists(p));
    let versioned = || (client == Client::Ea).then(|| ea_versioned_native(probe, &drive.path(EA_DESKTOP))).flatten();
    let registered = || registered_folders(client).into_iter().find_map(|named| client.exe_in_folder(&named, exists));
    usual.or_else(versioned).or_else(registered).map(|p| p.to_string_lossy().into_owned())
}

fn ea_versioned_native(probe: &dyn Probe, ea_root: &Path) -> Option<PathBuf> {
    probe
        .list_dir(&ea_root.to_string_lossy())
        .into_iter()
        .filter_map(|sub| {
            let inner = ea_root.join(&sub).join("EA Desktop");
            let exe = EA_PROGRAMS.iter().map(|p| inner.join(p)).find(|p| probe.exists(&p.to_string_lossy()))?;
            Some((ea_version_key(&sub), exe))
        })
        .max()
        .map(|(_, exe)| exe)
}

#[cfg(windows)]
fn registered_folders(client: Client) -> Vec<PathBuf> {
    use heronite_platform::registry::{string, Hive};
    client
        .install_keys()
        .iter()
        .filter_map(|(key, value)| string(Hive::LocalMachine, key, value))
        .map(|v| v.trim().trim_matches('"').replace('/', "\\"))
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v.trim_end_matches('\\')))
        .collect()
}

#[cfg(not(windows))]
fn registered_folders(_client: Client) -> Vec<PathBuf> {
    Vec::new()
}

fn wine_plan(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    client: Client,
    args: Vec<String>,
    own: Option<&JsonMap>,
) -> LaunchPlan {
    let Some(prefix) = prefix_of(&ctx.paths, client, &probe.home()) else { return not_set_up(client) };
    let Some(exe) = client_exe(probe, client, &prefix.to_string_lossy()) else { return not_set_up(client) };

    // The game gets the environment its client was started with.
    let mut map = client_settings_map(&ctx.paths, client.config_app(), &ctx.global, &probe.home());
    let own = match own {
        Some(own) => own.clone(),
        None => crate::client_game::own(&heronite_data::game_config::game_overrides(&ctx.paths, &game.app_name), &map),
    };
    let mark = crate::client_game::mark(&own);
    // The Sync the client's older settings imply gives way to a variable of the game.
    if ntsync_by_variable(&own) && !has_saved_ntsync(&ctx.paths, client.config_app()) {
        map.insert("enableNtsync".into(), true.into());
    }
    map.extend(own);
    let mut settings = GameSettings::from_map(&map, &probe.home());
    crate::shared_folders::add_store_folder(&mut settings, &ctx.global.defaults, client.id(), &probe.home(), &|f| probe.exists(f));
    if settings.sandbox.enabled {
        return LaunchPlan::Unavailable(tr!(
            "The sandbox does not run {client}. Turn it off in Stores and apps → {client}.",
            client = client.name()
        ));
    }
    let cold_args: Vec<String> = client.wine_open_args().iter().map(|a| (*a).to_string()).chain(args.iter().cloned()).collect();
    let (mut process, runtime, prefix) = match crate::wine::build_wine_plan(ctx, probe, game, &settings, &exe, &cold_args) {
        LaunchPlan::Wine { process, runtime, prefix } => (process, runtime, prefix),
        other => return other,
    };
    let mut join = match alongside_command(ctx, probe, &game.app_name, &game.runner, &settings, &exe, true) {
        Ok(cmd) => cmd,
        Err(e) => return LaunchPlan::Unavailable(e),
    };
    join.args.extend(args);

    // `waitforexitandrun` first waits for the prefix's wineserver to exit,
    // that is for the client to close.
    process.command.env.insert("PROTON_VERB".into(), "run".into());
    match runtime {
        WineRuntime::Proton => {
            if let Some(verb) = process.command.args.iter_mut().find(|a| *a == "waitforexitandrun") {
                *verb = "run".into();
            }
        }
        // A later game request joins this container (see `join`).
        WineRuntime::Umu => {
            process.command.env.insert(UMU_NSENTER.into(), "1".into());
        }
        WineRuntime::Wine => {}
    }
    // The client keeps the wineserver alive, and stopping the game must not
    // take the client down with it.
    process.wait_after_exit = None;
    process.stop = StopSpec::default();
    let name = client.name();
    process.notes.push(match &mark {
        Some(_) => format!("{name} starts the game: its prefix and settings are used, with the game's own over them"),
        None => format!("{name} starts the game: its prefix and settings are used"),
    });
    let mut handoff = handoff(client, game_folder(probe, game), join);
    handoff.prefix = Some(prefix.clone());
    if let Some(started) = handoff.client.as_mut() {
        // A client running with other settings than the game's is started again.
        started.close = kill_prefix_command(ctx, probe, &settings).ok();
        started.mark = mark.clone();
    }
    if let Some(mark) = mark {
        process.command.env.insert(crate::client_game::MARK_VAR.into(), mark);
    }
    process.handoff = Some(handoff);
    process.prep.first_launch = crate::client_fixes::first_launch(&game.app_name, game.install.install_path.as_deref().unwrap_or_default());
    LaunchPlan::Wine { process, runtime, prefix }
}

/// Adds the game's programs to the plan.
pub(crate) fn attach_companions(plan: &mut LaunchPlan, ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, settings: &GameSettings) {
    match plan.process().map(|p| p.prep.wine.clone()) {
        Some(Some(wine)) => {
            let settings = GameSettings { companions: settings.companions.clone(), antimicrox: settings.antimicrox.clone(), ..wine };
            crate::companions::attach(plan, ctx, probe, game, &settings);
        }
        Some(None) if matches!(plan, LaunchPlan::Native(_)) => crate::companions::attach(plan, ctx, probe, game, settings),
        _ => {}
    }
}

fn client_exe(probe: &dyn Probe, client: Client, prefix: &str) -> Option<String> {
    for drive in ["pfx/drive_c", "drive_c"] {
        let root = join(prefix, drive);
        if let Some(exe) = client.exe_candidates().iter().find_map(|rel| find_in_drive(probe, &root, rel)) {
            return Some(exe);
        }
        if client == Client::Ea {
            if let Some(exe) = ea_versioned_in_prefix(probe, &root) {
                return Some(exe);
            }
        }
    }
    None
}

fn find_in_drive(probe: &dyn Probe, root: &str, rel: &str) -> Option<String> {
    let exact = join(root, rel);
    if probe.exists(&exact) {
        return Some(exact);
    }
    resolve_ci(probe, root, rel).filter(|p| probe.exists(p))
}

fn resolve_ci(probe: &dyn Probe, root: &str, rel: &str) -> Option<String> {
    let mut cur = root.to_string();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let entries = probe.list_dir(&cur);
        let matched = entries.iter().find(|e| e.as_str() == part).or_else(|| entries.iter().find(|e| e.eq_ignore_ascii_case(part)))?;
        cur = join(&cur, matched);
    }
    Some(cur)
}

fn ea_versioned_in_prefix(probe: &dyn Probe, drive_root: &str) -> Option<String> {
    let ea_root = resolve_ci(probe, drive_root, EA_DESKTOP)?;
    probe
        .list_dir(&ea_root)
        .into_iter()
        .filter_map(|sub| {
            let inner = resolve_ci(probe, &join(&ea_root, &sub), "EA Desktop")?;
            let exe = EA_PROGRAMS.iter().find_map(|p| find_in_drive(probe, &inner, p))?;
            Some((ea_version_key(&sub), exe))
        })
        .max()
        .map(|(_, exe)| exe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{build_plan_with_settings, LaunchOptions};
    use crate::probe::FakeProbe;
    use crate::settings::GameSettings;
    use heronite_data::DataPaths;
    use serde_json::{json, Value};

    const PROTON: &str = "/p/GE/proton";
    const BNET_EXE: &str = "/pfx/bnet/pfx/drive_c/Program Files (x86)/Battle.net/Battle.net.exe";

    struct Rig {
        _dir: tempfile::TempDir,
        ctx: PlanContext,
    }

    fn rig(client_settings: Value) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.games_config_dir()).unwrap();
        let app = Client::BattleNet.config_app();
        std::fs::write(paths.game_config(app), json!({ app: client_settings, "version": "v0" }).to_string()).unwrap();
        let ctx = PlanContext::load(&paths);
        Rig { _dir: dir, ctx }
    }

    impl Rig {
        fn umu(&self) -> String {
            self.ctx.runtime_dir() + "/umu/umu_run.py"
        }

        fn probe(&self) -> FakeProbe {
            FakeProbe::new("/home/u")
                .with_path(PROTON)
                .with_path(&self.umu())
                .with_path(BNET_EXE)
                .with_path("/pfx/bnet")
                .with_path("/games/wow")
        }
    }

    fn set_up() -> Value {
        json!({"winePrefix": "/pfx/bnet", "wineVersion": {"bin": PROTON, "name": "GE-Proton9", "type": "proton"}})
    }

    fn wow() -> (GameInfo, LocalGameMeta) {
        let mut game = GameInfo {
            runner: "sideload".into(),
            app_name: "battlenet_wow".into(),
            title: "World of Warcraft".into(),
            ..Default::default()
        };
        game.install.install_path = Some("/games/wow".into());
        let meta = LocalGameMeta {
            app_name: "battlenet_wow".into(),
            runner: "sideload".into(),
            launch_kind: heronite_data::clients::LAUNCH_KIND.into(),
            source: "battlenet".into(),
            launcher_args: Some(r#"--exec="launch WoW""#.into()),
            ..Default::default()
        };
        (game, meta)
    }

    fn plan_as(
        mode: RunMode,
        ctx: &PlanContext,
        probe: &dyn Probe,
        game: &GameInfo,
        meta: &LocalGameMeta,
        settings: &GameSettings,
    ) -> LaunchPlan {
        let mut plan = build_as(ctx, probe, game, meta, None, mode);
        crate::keep_awake::attach(&mut plan, probe, &game.title, settings);
        crate::scripts::attach(&mut plan, probe, game, settings);
        attach_companions(&mut plan, ctx, probe, game, settings);
        plan
    }

    fn plan_of(r: &Rig, probe: &FakeProbe, game_settings: &GameSettings) -> LaunchPlan {
        let (game, meta) = wow();
        plan_as(RunMode::Wine, &r.ctx, probe, &game, &meta, game_settings)
    }

    #[test]
    fn the_client_runs_under_wine_on_linux_and_as_it_is_on_windows() {
        let mut r = rig(set_up());
        std::fs::write(r.ctx.paths.global_config(), r#"{"defaultSettings":{"heroniteSandbox":{"enabled":true,"network":true}}}"#).unwrap();
        r.ctx.global = crate::settings::GlobalSettings::load(&r.ctx.paths);
        let (game, meta) = wow();
        let probe = on_this_pc(r.probe());
        let plan = build_plan_with_settings(&r.ctx, &probe, &game, Some(&meta), &game_settings(json!({})), &LaunchOptions::default());
        assert_eq!(plan.kind(), if cfg!(windows) { "native" } else { "wine" }, "{plan:?}");
    }

    fn bnet_pc() -> String {
        Path::new(r"D:\Apps (x86)").join("Battle.net").join("Battle.net.exe").to_string_lossy().into_owned()
    }

    fn on_this_pc(probe: FakeProbe) -> FakeProbe {
        probe.with_env("ProgramFiles(x86)", r"D:\Apps (x86)").with_path(&bnet_pc())
    }

    fn native_plan_of(probe: &FakeProbe, game: &GameInfo, meta: &LocalGameMeta, settings: &GameSettings) -> LaunchPlan {
        let r = rig(json!({}));
        plan_as(RunMode::Native, &r.ctx, probe, game, meta, settings)
    }

    #[test]
    fn on_windows_the_clients_program_runs_as_it_is_and_the_game_is_followed_by_its_folder() {
        let (game, meta) = wow();
        let probe = on_this_pc(FakeProbe::new("/home/u")).with_path("/games/wow");
        let LaunchPlan::Native(process) = native_plan_of(&probe, &game, &meta, &game_settings(json!({}))) else { panic!() };
        let c = &process.command;
        assert_eq!((c.program.as_str(), c.args.as_slice()), (bnet_pc().as_str(), &["--exec=launch WoW".to_string()][..]));
        assert_eq!(c.cwd.as_deref(), Path::new(&bnet_pc()).parent().and_then(Path::to_str));
        assert!(c.env.is_empty(), "the client may outlive the game: nothing of the game's in its environment");
        assert_eq!(process.stop, StopSpec::default(), "stopping the game never touches the client");
        assert!(process.prep.wine.is_none() && !process.sandboxed);
        let h = process.handoff.unwrap();
        assert_eq!((h.prefix.as_deref(), h.folder.as_deref()), (None, Some("/games/wow")));
        let client = h.client.unwrap();
        assert_eq!((client.name.as_str(), client.main.as_str()), ("Battle.net", "battle.net.exe"));
        assert_eq!(client.join, process.command);
    }

    fn game_settings(v: Value) -> GameSettings {
        GameSettings::from_map(v.as_object().unwrap(), "/home/u")
    }

    #[test]
    fn the_client_runs_in_its_prefix_with_its_args_and_leaves_the_prefix_alone() {
        let r = rig(set_up());
        let own = game_settings(json!({"heroniteSandbox": {"enabled": false}, "heroniteKeepAwake": false}));
        let LaunchPlan::Wine { process, runtime, prefix } = plan_of(&r, &r.probe(), &own) else { panic!() };
        assert_eq!((runtime, prefix.as_str()), (WineRuntime::Umu, "/pfx/bnet"));
        let c = &process.command;
        assert_eq!(c.program, r.umu());
        assert_eq!(c.args, [BNET_EXE, "--in-process-gpu", "--exec=launch WoW"]);
        assert_eq!(c.env["PROTON_VERB"], "run");
        assert_eq!(c.env[UMU_NSENTER], "1");
        assert_eq!(c.env["WINEPREFIX"], "/pfx/bnet");
        assert_eq!(c.env.get("GAMEID").map(String::as_str), (!cfg!(windows)).then_some("umu-0"));
        assert!(process.wait_after_exit.is_none());
        assert_eq!(process.stop, StopSpec::default(), "stopping the game never touches the client or its prefix");
        assert!(!process.sandboxed);
        assert_eq!(process.prep.wine.as_ref().unwrap().wine_prefix, "/pfx/bnet");
        assert_eq!(process.prep.first_launch, None, "World of Warcraft needs no fix");

        let h = process.handoff.unwrap();
        assert_eq!((h.prefix.as_deref(), h.folder.as_deref()), (Some("/pfx/bnet"), Some("/games/wow")));
        let client = h.client.unwrap();
        assert_eq!((client.name.as_str(), client.main.as_str()), ("Battle.net", "battle.net.exe"));
        assert!(client.programs.iter().any(|p| p == "battle.net.exe" || p == "agent.exe"));
        assert_eq!(client.join.program, r.umu());
        assert_eq!(client.join.args, [BNET_EXE, "--exec=launch WoW"]);
        assert_eq!(client.join.env["PROTON_VERB"], "runinprefix");
        assert_eq!(client.join.env[UMU_NSENTER], "1");
    }

    #[test]
    fn a_games_own_settings_change_how_its_client_starts_and_nothing_of_its_prefix() {
        use crate::client_game::{KEY, MARK_VAR};
        let mut client = set_up();
        client["enviromentOptions"] = json!([{"key": "FROM", "value": "client"}]);
        let r = rig(client);
        let plain = plan_of(&r, &r.probe(), &game_settings(json!({})));
        let LaunchPlan::Wine { process, .. } = &plain else { panic!() };
        assert_eq!(process.command.env["FROM"], "client");
        assert!(!process.command.env.contains_key(MARK_VAR));
        let started = process.handoff.as_ref().unwrap().client.as_ref().unwrap();
        assert_eq!(started.mark, None);
        let close = started.close.as_ref().unwrap();
        assert!(close.args.contains(&"-k".to_string()) && close.env["WINEPREFIX"].starts_with("/pfx/bnet"), "{close:?}");

        // The game's file: a copy of the defaults, and the keys it sets itself.
        let own = json!({
            "enviromentOptions": [{"key": "FROM", "value": "game"}], "showFps": true, "winePrefix": "/other", "useGameMode": true,
            KEY: ["enviromentOptions", "showFps", "winePrefix"],
        });
        std::fs::write(r.ctx.paths.game_config("battlenet_wow"), json!({ "battlenet_wow": own, "version": "v0" }).to_string()).unwrap();
        let LaunchPlan::Wine { process, prefix, .. } = plan_of(&r, &r.probe(), &game_settings(json!({}))) else { panic!() };
        let env = &process.command.env;
        assert_eq!((env["FROM"].as_str(), env["WINEPREFIX"].as_str(), prefix.as_str()), ("game", "/pfx/bnet", "/pfx/bnet"));
        assert!(env.contains_key("DXVK_HUD"), "the game's FPS counter: {env:?}");
        assert!(!process.command.program.contains("gamemoderun") && !process.command.args.iter().any(|a| a.contains("gamemoderun")));
        let started = process.handoff.unwrap().client.unwrap();
        assert_eq!(started.mark.as_deref(), Some(env[MARK_VAR].as_str()));
        assert!(!started.join.env.contains_key(MARK_VAR), "a request to the open client says nothing of how it started");

        // A settings panel's values, not saved yet, instead of the file's.
        let (game, meta) = wow();
        let shown = json!({"showFps": true}).as_object().unwrap().clone();
        let LaunchPlan::Wine { process, .. } = build_as(&r.ctx, &r.probe(), &game, &meta, Some(&shown), RunMode::Wine) else { panic!() };
        assert_eq!(process.command.env["FROM"], "client");
        assert_ne!(process.command.env[MARK_VAR], env[MARK_VAR]);
    }

    #[test]
    fn a_games_ntsync_variable_wins_over_the_sync_its_clients_older_settings_imply() {
        for (saved, disabled) in [(None, false), (Some(false), true)] {
            let mut client = set_up();
            client["enableFsync"] = json!(false);
            if let Some(on) = saved {
                client["enableNtsync"] = json!(on);
            }
            let r = rig(client);
            let own = json!({
                "enviromentOptions": [{"key": "PROTON_USE_NTSYNC", "value": "1"}],
                crate::client_game::KEY: ["enviromentOptions"],
            });
            std::fs::write(r.ctx.paths.game_config("battlenet_wow"), json!({ "battlenet_wow": own }).to_string()).unwrap();
            let LaunchPlan::Wine { process, .. } = plan_of(&r, &r.probe(), &game_settings(json!({}))) else { panic!() };
            assert_eq!(process.command.env.contains_key("PROTON_NO_NTSYNC"), disabled, "saved: {saved:?}");
        }
    }

    #[test]
    fn starcraft_ii_gets_its_fixes_in_the_clients_prefix_the_first_time_it_starts() {
        let r = rig(set_up());
        let (mut game, mut meta) = wow();
        game.app_name = "battlenet_s2".into();
        meta.app_name = "battlenet_s2".into();
        meta.launcher_args = Some(r#"--exec="launch S2""#.into());
        let plan = plan_as(RunMode::Wine, &r.ctx, &r.probe(), &game, &meta, &game_settings(json!({})));
        let LaunchPlan::Wine { process, .. } = plan else { panic!("{plan:?}") };
        let fl = process.prep.first_launch.unwrap();
        assert_eq!((fl.runner.as_str(), fl.app_name.as_str()), ("client", "battlenet_s2"));
        assert!(fl.winetricks.contains(&"d3dcompiler_47".to_string()) && !fl.stale_files.is_empty());
        assert_eq!(process.prep.wine.unwrap().wine_prefix, "/pfx/bnet", "the fixes go into the client's prefix");
    }

    #[test]
    fn a_client_that_is_not_set_up_cannot_start_games() {
        let (game, meta) = wow();
        let own = game_settings(json!({}));
        let msg = "Battle.net is not set up. Set it up in Stores and apps → Battle.net.";
        let none = rig(json!({}));
        let plan = plan_as(RunMode::Wine, &none.ctx, &none.probe(), &game, &meta, &own);
        assert_eq!(plan, LaunchPlan::Unavailable(msg.into()));
        let r = rig(set_up());
        let empty = FakeProbe::new("/home/u").with_path(PROTON).with_path(&r.umu());
        assert_eq!(plan_of(&r, &empty, &own), LaunchPlan::Unavailable(msg.into()));
        let bare = LocalGameMeta { launcher_args: None, ..meta.clone() };
        let plan = build_plan_with_settings(&r.ctx, &r.probe(), &game, Some(&bare), &own, &LaunchOptions::default());
        assert_eq!(plan, LaunchPlan::Unavailable("This game has no launch method".into()));
        let other = LocalGameMeta { source: "gog".into(), ..meta };
        let plan = build_plan_with_settings(&r.ctx, &r.probe(), &game, Some(&other), &own, &LaunchOptions::default());
        assert_eq!(plan, LaunchPlan::Unavailable("This game has no launch method".into()));
    }

    #[test]
    fn the_client_in_the_sandbox_is_refused_whatever_the_game_says() {
        let r = rig(json!({"winePrefix": "/pfx/bnet", "wineVersion": {"bin": PROTON, "name": "GE", "type": "proton"},
            "heroniteSandbox": {"enabled": true}}));
        let plan = plan_of(&r, &r.probe(), &game_settings(json!({"heroniteSandbox": {"enabled": false}})));
        if !crate::sandbox::supported() {
            assert!(matches!(plan, LaunchPlan::Wine { runtime: WineRuntime::Umu, .. }), "{plan:?}");
            return;
        }
        assert_eq!(
            plan,
            LaunchPlan::Unavailable("The sandbox does not run Battle.net. Turn it off in Stores and apps → Battle.net.".into())
        );
    }

    #[test]
    fn windows_launcher_args_keep_backslashes_verbatim() {
        let (mut game, meta) = wow();
        game.app_name = "rockstar_gta5".into();
        let meta = LocalGameMeta {
            source: "rockstar".into(),
            launcher_args: Some(r#"-launchTitleInFolder "\\server\$Games\Grand Theft Auto V""#.into()),
            ..meta
        };
        let exe = PathBuf::from(r"C:\Program Files").join("Rockstar Games").join("Launcher").join("Launcher.exe");
        let probe = FakeProbe::new("/home/u")
            .with_env("ProgramW6432", r"C:\Program Files")
            .with_path(&exe.to_string_lossy())
            .with_path("/games/wow");
        let LaunchPlan::Native(process) = native_plan_of(&probe, &game, &meta, &game_settings(json!({}))) else {
            panic!();
        };
        assert_eq!(process.command.args, ["-launchTitleInFolder", r"\\server\$Games\Grand Theft Auto V"]);
    }
}
