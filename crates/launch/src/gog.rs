//! GOG games.

use std::path::{Path, PathBuf};

use heronite_data::install_origins::{self, Origin};
use heronite_data::models::GameInfo;
use heronite_i18n::tr;
use serde_json::Value;

use crate::args::{split_args, split_args_for, split_windows_args};
use crate::env::join;
use crate::host::{run_mode, unavailable_reason, Os, RunMode};
use crate::legendary::{cached_umu_id, known_fixes_env, known_fixes_steps};
use crate::plan::{
    native_plan, windows_plan, ClientHandoff, CloudSaves, Command, FirstLaunch, Handoff, LaunchOptions, LaunchPlan, PlanContext,
    ProcessPlan, WineRuntime,
};
use crate::probe::Probe;
use crate::settings::GameSettings;
use crate::store_launcher::StoreLauncher;
use crate::wine;

/// `defaultSettings` switch: GOG Galaxy starts the games it installed. On by default.
pub const KEY_LAUNCH_WITH_GALAXY: &str = "heroniteLaunchWithGalaxy";

/// `defaultSettings` switch: GOG Galaxy installs, updates and starts GOG's games in place of gogdl.
/// Off by default.
pub const KEY_USE_GALAXY: &str = "heroniteUseGogGalaxy";

pub const GALAXY_NAME: &str = "GOG Galaxy";
/// GOG Galaxy's own programs (lowercase): never the game. Not its services, which outlive the
/// client: a Galaxy closed before it started the game would look open.
const GALAXY_PROGRAMS: [&str; 3] = ["galaxyclient.exe", "galaxyclient helper.exe", "gog galaxy notifications renderer.exe"];

/// The task a GOG game starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayTask {
    /// Relative to the install folder, `/`-separated.
    pub path: String,
    pub arguments: String,
    /// Relative to the install folder; `None` = the install folder.
    pub working_dir: Option<String>,
}

/// `<install>/goggame-<id>.info`.
pub fn info_file(install_path: &str, app_name: &str) -> String {
    under(install_path, &format!("goggame-{app_name}.info"))
}

fn under(base: &str, rel: &str) -> String {
    if cfg!(windows) {
        let mut path = std::path::PathBuf::from(base);
        path.extend(rel.split(['/', '\\']).filter(|p| !p.is_empty() && *p != "."));
        path.to_string_lossy().into_owned()
    } else {
        join(base, rel)
    }
}

/// The primary file task of a `goggame-<id>.info` (else the first file task of the `game`
/// category).
pub fn primary_task(info_text: &str) -> Option<PlayTask> {
    let doc: Value = serde_json::from_str(info_text).ok()?;
    let tasks = doc.get("playTasks")?.as_array()?;
    let is_file = |t: &&Value| t.get("type").and_then(Value::as_str).is_none_or(|k| k == "FileTask") && t.get("path").is_some();
    let task = tasks
        .iter()
        .filter(is_file)
        .find(|t| t.get("isPrimary").and_then(Value::as_bool) == Some(true))
        .or_else(|| tasks.iter().filter(is_file).find(|t| t.get("category").and_then(Value::as_str) == Some("game")))?;
    let text = |k: &str| task.get(k).and_then(Value::as_str).map(|s| s.replace('\\', "/"));
    // Windows reads the arguments as they are written (backslashes in paths);
    // Wine gets them with `/`.
    let arguments = if cfg!(windows) { task.get("arguments").and_then(Value::as_str).map(str::to_string) } else { text("arguments") };
    Some(PlayTask {
        path: text("path").filter(|p| !p.is_empty())?,
        arguments: arguments.unwrap_or_default(),
        working_dir: text("workingDir").filter(|d| !d.is_empty()),
    })
}

fn resolve(probe: &dyn Probe, base: &str, rel: &str) -> String {
    let exact = under(base, rel);
    if probe.exists(&exact) {
        return exact;
    }
    let mut dir = std::path::PathBuf::from(base);
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let found = std::fs::read_dir(&dir)
            .ok()
            .and_then(|entries| entries.flatten().map(|e| e.file_name()).find(|n| n.to_string_lossy().eq_ignore_ascii_case(part)));
        match found {
            Some(name) => dir.push(name),
            None => return exact,
        }
    }
    dir.to_string_lossy().into_owned()
}

fn is_linux(game: &GameInfo) -> bool {
    game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("linux"))
}

fn play_task(probe: &dyn Probe, install_path: &str, app: &str, windows: bool) -> Result<(String, Vec<String>, String), String> {
    let info = info_file(install_path, app);
    let Some(task) = probe.read_head(&info, 4 << 20).and_then(|b| primary_task(&String::from_utf8_lossy(&b))) else {
        return Err(tr!("The game's launch information was not found: {path}", path = info));
    };
    let exe = resolve(probe, install_path, &task.path);
    let cwd = task.working_dir.as_deref().map(|d| resolve(probe, install_path, d)).unwrap_or_else(|| install_path.to_string());
    let args = if windows { split_windows_args(&task.arguments) } else { split_args(&task.arguments) };
    Ok((exe, args, cwd))
}

fn native_windows(
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    install_path: &str,
    override_exe: Option<String>,
    extra: Vec<String>,
) -> LaunchPlan {
    let app = game.app_name.as_str();
    let (exe, mut args, cwd) = match override_exe {
        Some(exe) => (exe, Vec::new(), None),
        None => match play_task(probe, install_path, app, true) {
            Ok((exe, args, cwd)) => (exe, args, Some(cwd)),
            Err(why) => return LaunchPlan::Unavailable(why),
        },
    };
    args.extend(extra);
    let mut plan = windows_plan(probe, game, settings, &exe, args, "gog");
    if let LaunchPlan::Native(process) = &mut plan {
        if let Some(cwd) = cwd.filter(|c| probe.exists(c)) {
            process.command.cwd = Some(cwd);
        }
        if settings.auto_sync_saves {
            process.prep.cloud_saves = Some(CloudSaves::new("gog", ""));
        }
        process.prep.first_launch = Some(FirstLaunch {
            runner: "gog".into(),
            app_name: app.to_string(),
            install_path: install_path.to_string(),
            platform: game.install.platform.clone().unwrap_or_default(),
            ..Default::default()
        });
        process.prep.galaxy = true;
    }
    plan
}

/// A game GOG Galaxy installed, started by GOG Galaxy as its own Play button does: some games
/// start only that way. Galaxy then runs its own service, cloud saves and playtime, so Heronite
/// adds none of them. `Err`: Heronite starts the game itself, with a note for the log.
fn through_galaxy(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    install_path: &str,
    own_start: bool,
) -> Result<LaunchPlan, Option<String>> {
    let app = game.app_name.as_str();
    let from_galaxy = install_origins::get(&ctx.paths, "gog", app)
        .is_some_and(|o| o.origin == Origin::GogGalaxy && install_origins::same_install_path(&o.install_path, install_path));
    // Chosen for the whole store: Heronite never starts its games by itself.
    let chosen = StoreLauncher::Galaxy.selected(&ctx.global);
    // Imports older than the origins only have the mark of the installed list.
    let marked = || game.install.rest.get("galaxy").and_then(Value::as_bool) == Some(true);
    let from_galaxy = from_galaxy || (chosen && marked());
    if !from_galaxy || !(chosen || ctx.global.flag_or(KEY_LAUNCH_WITH_GALAXY, true)) {
        return Err(None);
    }
    if chosen {
        let Some(exe) = galaxy_client(probe) else { return Ok(LaunchPlan::Unavailable(StoreLauncher::Galaxy.missing_or_choose())) };
        let mut plan = galaxy_plan(exe, app, install_path);
        if let (true, Some(process)) = (own_start, plan.process_mut()) {
            process.notes.push("GOG Galaxy does not take the program or the arguments set for the game".into());
        }
        return Ok(plan);
    }
    if own_start {
        return Err(Some("GOG Galaxy installed the game, but it cannot start it with another program or arguments".into()));
    }
    let Some(exe) = galaxy_client(probe) else {
        return Err(Some("GOG Galaxy installed the game, but GalaxyClient.exe was not found".into()));
    };
    Ok(galaxy_plan(exe, app, install_path))
}

/// A Galaxy library import can also be a game added by hand or supplied
/// by an integration. Only GOG's own releases drop the platform prefix.
pub(crate) fn imported(probe: &dyn Probe, game: &GameInfo, release: Option<&str>) -> LaunchPlan {
    let key = release.unwrap_or_default();
    let Some((platform, id)) = heronite_data::launchers::galaxy_release(key) else {
        return LaunchPlan::Unavailable(tr!("This game has no launch method").into());
    };
    if !game.is_installed {
        return LaunchPlan::Unavailable(tr!("Not installed").into());
    }
    let Some(exe) = galaxy_client(probe) else {
        return LaunchPlan::Unavailable(tr!("{launcher} was not found on this PC", launcher = GALAXY_NAME));
    };
    let app = if platform == "gog" { id } else { key };
    if let Some(install_path) = game.install.install_path.as_deref().filter(|p| !p.is_empty()) {
        if !probe.exists(install_path) {
            return LaunchPlan::Unavailable(tr!("Install folder not found: {install_path}", install_path));
        }
        return galaxy_plan(exe, app, install_path);
    }
    // Linked platforms often expose no local path. Without a game process
    // to follow, let Galaxy supply play time on the next library sync.
    LaunchPlan::Software(heronite_data::software::Launch {
        target: exe,
        arguments: format!("/command=runGame /gameId={app}"),
        ..Default::default()
    })
}

fn galaxy_plan(exe: String, app: &str, install_path: &str) -> LaunchPlan {
    let args = vec!["/command=runGame".to_string(), format!("/gameId={app}"), format!("/path={install_path}")];
    let cwd = Path::new(&exe).parent().map(|d| d.to_string_lossy().into_owned());
    let command = Command { program: exe, args, env: Default::default(), cwd };
    // Galaxy hands the request to its running instance, or starts with it.
    let client = ClientHandoff {
        name: GALAXY_NAME.into(),
        programs: GALAXY_PROGRAMS.map(String::from).to_vec(),
        main: GALAXY_PROGRAMS[0].into(),
        join: command.clone(),
        quiet: true,
        ..Default::default()
    };
    LaunchPlan::Native(ProcessPlan {
        command,
        notes: vec![format!("{GALAXY_NAME} installed the game and starts it")],
        handoff: Some(Handoff { folder: Some(install_path.to_string()), client: Some(client), ..Default::default() }),
        ..Default::default()
    })
}

pub(crate) fn galaxy_installed() -> bool {
    galaxy_client(&crate::probe::SystemProbe).is_some()
}

/// Galaxy's own link to a page about the game `id`.
pub(crate) fn galaxy_uri(page: &str, id: &str) -> String {
    format!("goggalaxy://{page}/{}", crate::epic_launcher::encode(id))
}

/// `GalaxyClient.exe`: where Galaxy's registry key says, else its usual folders.
fn galaxy_client(probe: &dyn Probe) -> Option<String> {
    let usual = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(|var| probe.env_var(var))
        .map(|dir| Path::new(&dir).join("GOG Galaxy").join("GalaxyClient.exe"));
    registered_galaxy_client().into_iter().chain(usual).map(|p| p.to_string_lossy().into_owned()).find(|p| probe.exists(p))
}

#[cfg(windows)]
fn registered_galaxy_client() -> Option<PathBuf> {
    use heronite_platform::registry::{string, Hive};
    const KEY: &str = r"SOFTWARE\WOW6432Node\GOG.com\GalaxyClient";
    let dir = string(Hive::LocalMachine, &format!(r"{KEY}\paths"), "client")?;
    let exe = string(Hive::LocalMachine, KEY, "clientExecutable").filter(|e| !e.trim().is_empty());
    Some(Path::new(dir.trim().trim_matches('"')).join(exe.as_deref().map_or("GalaxyClient.exe", str::trim)))
}

#[cfg(not(windows))]
fn registered_galaxy_client() -> Option<PathBuf> {
    None
}

pub fn build(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, settings: &GameSettings, opts: &LaunchOptions) -> LaunchPlan {
    let app = game.app_name.as_str();
    if !game.is_installed {
        return LaunchPlan::Unavailable(tr!("This GOG game is not installed").into());
    }
    let install_path = game.install.install_path.as_deref().unwrap_or("");
    if install_path.is_empty() || !probe.exists(install_path) {
        return LaunchPlan::Unavailable(tr!("Install folder not found: {install_path}", install_path));
    }
    let override_exe =
        opts.alt_exe.clone().filter(|e| !e.is_empty()).or_else(|| Some(settings.target_exe.clone()).filter(|e| !e.is_empty()));

    let os = if is_linux(game) { Os::Linux } else { Os::from_name(game.install.platform.as_deref().unwrap_or("")).unwrap_or(Os::Windows) };
    let mut extra = split_args_for(os != Os::Linux, &settings.launcher_args);
    extra.extend(opts.extra_args.iter().cloned());
    match (run_mode(os), os) {
        (RunMode::Unavailable, _) => return LaunchPlan::Unavailable(unavailable_reason(os)),
        (RunMode::Native, Os::Linux) => {
            let exe = override_exe.unwrap_or_else(|| join(install_path, "start.sh"));
            return native_plan(ctx, probe, game, settings, &exe, extra, "gog");
        }
        (RunMode::Native, _) => {
            let note = match through_galaxy(ctx, probe, game, install_path, override_exe.is_some() || !extra.is_empty()) {
                Ok(plan) => return plan,
                Err(note) => note,
            };
            let mut plan = native_windows(probe, game, settings, install_path, override_exe, extra);
            if let (Some(note), Some(process)) = (note, plan.process_mut()) {
                process.notes.push(note);
            }
            return plan;
        }
        (RunMode::Wine, _) => {}
    }

    let (exe, mut args, cwd) = match override_exe {
        Some(exe) => {
            let cwd = crate::emulators::node_dirname(&exe);
            (exe, Vec::new(), cwd)
        }
        None => match play_task(probe, install_path, app, false) {
            Ok(task) => task,
            Err(why) => return LaunchPlan::Unavailable(why),
        },
    };
    args.extend(extra);

    let mut plan = wine::build_wine_plan(ctx, probe, game, settings, &exe, &args);
    if let LaunchPlan::Wine { process, runtime, .. } = &mut plan {
        process.command.cwd = Some(cwd);
        process.command.env.extend(known_fixes_env(ctx, "gog", app));
        if *runtime == WineRuntime::Umu {
            if let Some(id) = cached_umu_id(ctx, "gog", app) {
                process.command.env.insert("GAMEID".into(), id);
            }
        }
        // GOG keeps the saves itself (its own locations): synced around the
        // launch when `autoSyncSaves` is on.
        if settings.auto_sync_saves {
            process.prep.cloud_saves = Some(CloudSaves::new("gog", ""));
        }
        // A game in a sandbox without the network cannot reach Comet.
        process.prep.galaxy = !settings.sandbox.enabled || settings.sandbox.network;
        // Redistributables, the game's install scripts and known fixes: once per game and prefix.
        let (winetricks, run_in_prefix) = known_fixes_steps(ctx, "gog", app);
        process.prep.first_launch = Some(FirstLaunch {
            runner: "gog".into(),
            app_name: app.to_string(),
            install_path: install_path.to_string(),
            platform: game.install.platform.clone().unwrap_or_default(),
            winetricks,
            run_in_prefix,
            ..Default::default()
        });
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn galaxy_imports_use_the_client_and_only_the_validated_release_id() {
        use crate::plan::build_plan_with_settings;
        use crate::probe::FakeProbe;
        use heronite_data::models::{InstallInfo, LocalGameMeta};

        let dir = tempfile::tempdir().unwrap();
        let ctx = PlanContext::load(&heronite_data::DataPaths::at(dir.path()));
        let programs = dir.path().join("Program Files");
        let exe = programs.join("GOG Galaxy").join("GalaxyClient.exe");
        let probe = FakeProbe::new("home")
            .with_env("ProgramFiles", programs.to_str().unwrap())
            .with_path(exe.to_str().unwrap())
            .with_path("Games/Amber Horizon");
        let game = GameInfo {
            runner: "sideload".into(),
            app_name: "galaxy_1_gog_42".into(),
            is_installed: true,
            install: InstallInfo { install_path: Some("Games/Amber Horizon".into()), ..Default::default() },
            ..Default::default()
        };
        let plan = |probe: &FakeProbe, game: &GameInfo, release: &str| {
            let m = LocalGameMeta {
                source: "galaxy".into(),
                launch_kind: heronite_data::launchers::LAUNCH_KIND.into(),
                store_game_id: Some(release.into()),
                launcher_args: Some("unexpected.exe --bad".into()),
                ..Default::default()
            };
            build_plan_with_settings(&ctx, probe, game, Some(&m), &GameSettings::default(), &LaunchOptions::default())
        };
        for (key, expected) in [("gog_42", "42"), ("generic_43", "generic_43")] {
            let LaunchPlan::Native(process) = plan(&probe, &game, key) else { panic!() };
            assert_eq!(Path::new(&process.command.program), exe);
            assert_eq!(process.command.args, ["/command=runGame", &format!("/gameId={expected}"), "/path=Games/Amber Horizon"]);
            let handoff = process.handoff.unwrap();
            assert_eq!(handoff.folder, game.install.install_path);
            assert!(handoff.client.unwrap().quiet);
        }
        for key in ["gog_1 /command=bad", "steam_foo", "epic_../file", "generic_", "gog_-1"] {
            assert!(matches!(plan(&probe, &game, key), LaunchPlan::Unavailable(_)));
        }
        assert!(matches!(plan(&FakeProbe::default(), &game, "gog_42"), LaunchPlan::Unavailable(_)));
        let linked = GameInfo { install: InstallInfo::default(), ..game };
        let LaunchPlan::Software(request) = plan(&probe, &linked, "steam_42") else { panic!() };
        assert_eq!(Path::new(&request.target), exe);
        assert_eq!(request.arguments, "/command=runGame /gameId=steam_42");
        let absent = GameInfo { is_installed: false, ..linked };
        assert!(matches!(plan(&probe, &absent, "gog_42"), LaunchPlan::Unavailable(_)));
    }

    const INFO: &str = r#"{
        "gameId": "1207658924", "name": "Game",
        "playTasks": [
            {"category": "document", "type": "FileTask", "path": "manual.pdf", "name": "Manual"},
            {"category": "game", "isPrimary": true, "type": "FileTask", "path": "Bin\\Game.exe",
             "arguments": "-nolauncher -data \"C:\\x\"", "workingDir": "Bin", "name": "Game"},
            {"category": "launcher", "type": "URLTask", "link": "https://gog.com"}
        ]}"#;

    #[test]
    fn the_primary_task_is_picked() {
        let t = primary_task(INFO).unwrap();
        assert_eq!(t.path, "Bin/Game.exe");
        assert_eq!(t.working_dir.as_deref(), Some("Bin"));
        if cfg!(windows) {
            assert_eq!(split_windows_args(&t.arguments), ["-nolauncher", "-data", r"C:\x"]);
        } else {
            assert_eq!(split_args(&t.arguments), ["-nolauncher", "-data", "C:/x"]);
        }
    }

    #[test]
    fn paths_resolve_case_insensitively_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("BIN")).unwrap();
        std::fs::write(dir.path().join("BIN/game.EXE"), "").unwrap();
        let base = dir.path().to_str().unwrap();
        let probe = crate::probe::SystemProbe;
        let found = if cfg!(windows) { "Bin/Game.exe" } else { "BIN/game.EXE" };
        assert_eq!(resolve(&probe, base, "Bin/Game.exe"), under(base, found));
        assert_eq!(resolve(&probe, base, "Other/Game.exe"), under(base, "Other/Game.exe"));
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use crate::plan::build_plan_with_settings;
        use crate::probe::FakeProbe;
        use heronite_data::models::InstallInfo;

        fn game(platform: &str) -> GameInfo {
            GameInfo {
                runner: "gog".into(),
                app_name: "42".into(),
                title: "The Game".into(),
                is_installed: true,
                install: InstallInfo {
                    install_path: Some(r"C:\Games\The Game".into()),
                    platform: Some(platform.into()),
                    ..Default::default()
                },
                ..Default::default()
            }
        }

        fn ctx() -> PlanContext {
            PlanContext::load(&heronite_data::DataPaths::at(r"C:\hr"))
        }

        const TASK: &[u8] = br#"{"playTasks": [{"category": "game", "isPrimary": true, "type": "FileTask", "path": "bin\\game.exe",
            "arguments": "-data \"C:\\Games\\The Game\\data\" -x", "workingDir": "bin"}]}"#;

        fn probe() -> FakeProbe {
            FakeProbe::new(r"C:\Users\u")
                .with_path(r"C:\Games\The Game")
                .with_path(r"C:\Games\The Game\bin")
                .with_path(r"C:\Games\The Game\bin\game.exe")
                .with_file(r"C:\Games\The Game\goggame-42.info", TASK)
        }

        #[test]
        fn windows_builds_run_their_play_task_natively() {
            let settings = GameSettings { launcher_args: "-windowed".into(), ..Default::default() };
            let plan = build_plan_with_settings(&ctx(), &probe(), &game("windows"), None, &settings, &Default::default());
            let LaunchPlan::Native(p) = plan else { panic!("{plan:?}") };
            assert_eq!(p.command.program, r"C:\Games\The Game\bin\game.exe");
            assert_eq!(p.command.args, ["-data", r"C:\Games\The Game\data", "-x", "-windowed"]);
            assert_eq!(p.command.cwd.as_deref(), Some(r"C:\Games\The Game\bin"));
            assert_eq!(p.command.env.get("HEROIC_APP_SOURCE").map(String::as_str), Some("gog"), "{:?}", p.command.env);
            assert_eq!(p.stop.kill_patterns, ["game.exe"]);
            assert_eq!(p.prep.cloud_saves, None);
            assert!(p.prep.wine.is_none());
            let first = p.prep.first_launch.expect("the store setup");
            assert_eq!((first.runner.as_str(), first.app_name.as_str(), first.install_path.as_str()), ("gog", "42", r"C:\Games\The Game"));
            assert!(first.winetricks.is_empty() && first.run_in_prefix.is_empty());
            assert!(p.prep.galaxy, "Comet runs beside it");

            let sync = GameSettings { auto_sync_saves: true, ..Default::default() };
            let plan = build_plan_with_settings(&ctx(), &probe(), &game("windows"), None, &sync, &Default::default());
            assert_eq!(plan.process().unwrap().prep.cloud_saves, Some(CloudSaves::new("gog", "")));
        }

        #[test]
        fn gog_galaxy_starts_the_games_it_installed() {
            let dir = tempfile::tempdir().unwrap();
            let paths = heronite_data::DataPaths::at(dir.path());
            let ctx = PlanContext::load(&paths);
            let galaxy = r"C:\Program Files (x86)\GOG Galaxy\GalaxyClient.exe";
            let with_galaxy = || probe().with_env("ProgramFiles(x86)", r"C:\Program Files (x86)").with_path(galaxy);
            let sync = GameSettings { auto_sync_saves: true, ..Default::default() };
            let plan = |ctx: &PlanContext, probe: &FakeProbe, settings: &GameSettings| {
                build_plan_with_settings(ctx, probe, &game("windows"), None, settings, &Default::default())
            };
            let direct = |plan: &LaunchPlan| plan.process().is_some_and(|p| p.command.program == r"C:\Games\The Game\bin\game.exe");

            assert!(direct(&plan(&ctx, &with_galaxy(), &sync)), "Heronite installed it");
            install_origins::record(&paths, "gog", "42", Origin::GogGalaxy, r"C:\Games\The Game\").unwrap();
            let LaunchPlan::Native(p) = plan(&ctx, &with_galaxy(), &sync) else { panic!() };
            assert_eq!(p.command.program, galaxy);
            assert_eq!(p.command.args, ["/command=runGame", "/gameId=42", r"/path=C:\Games\The Game"]);
            let handoff = p.handoff.expect("Galaxy starts the game");
            assert_eq!(handoff.folder.as_deref(), Some(r"C:\Games\The Game"));
            let client = handoff.client.expect("a client");
            assert_eq!(client.main, "galaxyclient.exe");
            assert!(client.quiet, "Galaxy's own log stays out of the game's");
            assert!(p.prep.is_empty(), "no Comet, cloud saves or setup of Heronite's: {:?}", p.prep);

            let note = |plan: LaunchPlan| plan.process().filter(|_| direct(&plan)).map(|p| p.notes.join("\n"));
            assert!(note(plan(&ctx, &probe(), &sync)).is_some_and(|n| n.contains("GalaxyClient.exe was not found")));
            let args = GameSettings { launcher_args: "-windowed".into(), ..Default::default() };
            assert!(note(plan(&ctx, &with_galaxy(), &args)).is_some_and(|n| n.contains("another program or arguments")));
            let mut off = ctx.clone();
            off.global.defaults.insert(KEY_LAUNCH_WITH_GALAXY.into(), false.into());
            assert!(direct(&plan(&off, &with_galaxy(), &sync)), "turned off");

            // Chosen for the store, it starts its games whatever else is set.
            off.global.defaults.insert(KEY_USE_GALAXY.into(), true.into());
            for settings in [&sync, &args] {
                assert_eq!(plan(&off, &with_galaxy(), settings).process().unwrap().command.program, galaxy);
            }
            assert!(matches!(plan(&off, &probe(), &sync), LaunchPlan::Unavailable(_)));
            install_origins::forget(&paths, "gog", "42");
            assert!(direct(&plan(&off, &with_galaxy(), &sync)), "Heronite's own copy stays with it");
            let mut older = game("windows");
            older.install.rest.insert("galaxy".into(), true.into());
            let started = build_plan_with_settings(&off, &with_galaxy(), &older, None, &sync, &Default::default());
            assert_eq!(started.process().unwrap().command.program, galaxy);
        }
    }
}
