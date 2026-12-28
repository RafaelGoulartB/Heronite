//! Entry points of plan building: sideload games (executables, Steam URIs) and runner dispatch.

use heronite_data::models::{GameInfo, LocalGameMeta};
use heronite_i18n::tr;

use super::emulator::{emulator_plan, EmulatorOutcome};
use super::{Command, LaunchOptions, LaunchPlan, PlanContext, PrepSpec, ProcessPlan, StopSpec};
use crate::args::{split_args, split_args_for};
use crate::emulators::{node_basename, node_dirname};
use crate::env::{build_wrappers_in, setup_env_vars, setup_wrapper_env_vars, Env};
use crate::host::{run_mode, unavailable_reason, Os, RunMode};
use crate::native::{effective_platform, is_executable_game, Platform};
use crate::probe::Probe;
use crate::settings::{load_game_settings, GameSettings};
use crate::steam;
use heronite_platform::Feature;

/// Builds the plan for a game, reading its `GamesConfig` from disk.
pub fn build_plan(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, meta: Option<&LocalGameMeta>, opts: &LaunchOptions) -> LaunchPlan {
    let settings = load_game_settings(&ctx.paths, &game.app_name, &ctx.global, probe);
    build_plan_with_settings(ctx, probe, game, meta, &settings, opts)
}

pub fn build_plan_with_settings(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    meta: Option<&LocalGameMeta>,
    settings: &GameSettings,
    opts: &LaunchOptions,
) -> LaunchPlan {
    // A software tool listed with the games: nothing of a game's launch is for it.
    if let Some(m) = meta.filter(|m| game.runner == "sideload" && m.launch_kind == heronite_data::software::LAUNCH_KIND) {
        return crate::software::plan(m);
    }
    // A store client starts these games, with the client's settings (its
    // sandbox and Wine) under what the game sets of the client's start
    // (`client_game`). Their umu id stays `umu-0`.
    if let Some(m) = meta.filter(|m| game.runner == "sideload" && m.launch_kind == heronite_data::clients::LAUNCH_KIND) {
        let mut plan = crate::clients::build(ctx, probe, game, m, opts.client_own.as_ref());
        crate::keep_awake::attach(&mut plan, probe, &game.title, settings);
        crate::scripts::attach(&mut plan, probe, game, settings);
        crate::clients::attach_companions(&mut plan, ctx, probe, game, settings);
        return plan;
    }
    let mut effective_settings = settings.clone();
    let steam_app = if game.runner == "sideload" { sideload_steam_app(game, meta) } else { None };
    if steam_app.is_some() {
        // Steam starts these games outside Heronite's process tree.
        effective_settings.sandbox.enabled = false;
    } else if game.runner == "sideload"
        && meta.is_some_and(|m| {
            matches!(m.launch_kind.as_str(), "emulator" | heronite_data::launchers::LAUNCH_KIND | heronite_data::xbox::LAUNCH_KIND)
        })
    {
        // A game default cannot confine an emulator or an external launcher. Explicit requests still fail closed.
        effective_settings.sandbox.enabled = settings.sandbox_override.unwrap_or(false);
    }
    let settings = &effective_settings;
    let mut plan = match game.runner.as_str() {
        "sideload" => match steam_app {
            Some(app_id) => steam_game_plan(ctx, probe, game, app_id),
            None => build_sideload(ctx, probe, game, meta, settings, opts),
        },
        "legendary" => crate::legendary::build(ctx, probe, game, settings, opts),
        "gog" => crate::gog::build(ctx, probe, game, settings, opts),
        "nile" => crate::nile::build(ctx, probe, game, settings, opts),
        "itch" => build_itch(ctx, probe, game, settings, opts),
        other => LaunchPlan::Unavailable(tr!("Launching {other} games is not supported yet", other)),
    };
    // When the selected launch method requires a sandbox, refuse any plan that would run outside it.
    let outside = match &plan {
        LaunchPlan::SteamUri { .. } => true,
        p => p.process().is_some_and(|p| !p.sandboxed),
    };
    if settings.sandbox.enabled && heronite_platform::supported(Feature::Sandbox) && outside {
        return LaunchPlan::Unavailable(tr!("This game cannot run in the sandbox. Turn it off for this game.").into());
    }
    // The game and Windows actions must reach the same host wineserver.
    if let Some(p) = plan.process_mut().filter(|p| p.prep.xodus() && heronite_platform::flatpak::active()) {
        for cmd in p.pre_commands.iter_mut().chain(&mut p.stop.commands).chain(&mut p.wait_after_exit) {
            *cmd = std::mem::take(cmd).on_host();
        }
    }
    // A launcher that is asked for a game keeps to what it is asked for.
    // An emulator's folder is shared by its games (one for Windows runs through Wine).
    if !meta.is_some_and(|m| m.launch_kind == heronite_data::launchers::LAUNCH_KIND || m.launch_kind == "emulator") {
        crate::game_folder::attach(&mut plan, probe, game);
    }
    // Before the companions: they join the game's container with its GAMEID.
    let keys = crate::umu_ids::GameKeys {
        runner: &game.runner,
        app_name: &game.app_name,
        title: &game.title,
        steam_app_id: meta.and_then(|m| m.steam_app_id.as_deref()),
        user_id: &settings.umu_id,
    };
    crate::umu_ids::attach(&mut plan, ctx, keys);
    // On Windows keeping the computer awake is its own call, no tool needed.
    crate::keep_awake::attach(&mut plan, probe, &game.title, settings);
    // Windows' per-program GPU preference (Linux picks the card through the
    // variables of `setup_env_vars`).
    crate::gpu::preference::attach(&mut plan, &settings.gpu);
    if heronite_platform::supported(Feature::LaunchExtras) {
        crate::scripts::attach(&mut plan, probe, game, settings);
        crate::companions::attach(&mut plan, ctx, probe, game, settings);
        crate::steam_extras::attach(&mut plan, probe, game, settings);
    }
    plan
}

fn browser_url(game: &GameInfo) -> Option<&str> {
    game.rest.get("browserUrl").and_then(serde_json::Value::as_str).map(str::trim).filter(|u| !u.is_empty())
}

fn is_browser_game(game: &GameInfo) -> bool {
    browser_url(game).is_some() || game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser"))
}

fn build_browser(game: &GameInfo) -> LaunchPlan {
    let Some(raw) = browser_url(game) else {
        return LaunchPlan::Unavailable(tr!("No URL is configured for this browser game").into());
    };
    let lower = raw.to_ascii_lowercase();
    let url = if let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) {
        if rest.is_empty() {
            return LaunchPlan::Unavailable(tr!("Unsupported browser game URL: {url}", url = raw));
        }
        raw.to_string()
    } else if !raw.contains("://") && !raw.contains(':') && !raw.starts_with('/') && !raw.starts_with('-') {
        format!("https://{raw}")
    } else {
        return LaunchPlan::Unavailable(tr!("Unsupported browser game URL: {url}", url = raw));
    };
    LaunchPlan::Browser { url }
}

fn build_itch(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, settings: &GameSettings, opts: &LaunchOptions) -> LaunchPlan {
    if !game.is_installed {
        return LaunchPlan::Unavailable(tr!("This itch.io game is not installed").into());
    }
    // A program picked in the game settings is of one of the game's installed files: another one starts its own.
    let picked = std::path::Path::new(&settings.target_exe);
    if game.other_installs().iter().any(|folder| picked.starts_with(folder)) {
        let own = GameSettings { target_exe: String::new(), ..settings.clone() };
        return executable_plan(ctx, probe, game, None, &own, opts);
    }
    executable_plan(ctx, probe, game, None, settings, opts)
}

fn build_sideload(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    meta: Option<&LocalGameMeta>,
    settings: &GameSettings,
    opts: &LaunchOptions,
) -> LaunchPlan {
    // 1. Emulators (tryLaunchEmulatedGame).
    if let Some(m) = meta.filter(|m| m.launch_kind == "emulator") {
        if settings.sandbox.enabled && heronite_platform::supported(Feature::Sandbox) {
            return LaunchPlan::Unavailable(tr!("The sandbox does not run emulators. Turn it off for this game.").into());
        }
        return match emulator_plan(ctx, probe, game, m, settings, opts) {
            EmulatorOutcome::Plan(p) => p,
            // On Linux, `.exe` emulators run through Wine like any Windows
            // program; Windows runs them as they are (a plan of their own).
            EmulatorOutcome::Wine { executable, args } => crate::wine::build_wine_plan(ctx, probe, game, settings, &executable, &args),
        };
    }

    // Games another launcher (Lutris, Bottles, Faugus, Playnite) starts.
    if let Some(m) = meta.filter(|m| m.launch_kind == heronite_data::launchers::LAUNCH_KIND) {
        return launcher_plan(probe, game, m);
    }

    // A packaged game needs its store's launcher, even on Linux.
    if let Some(m) = meta.filter(|m| m.launch_kind == heronite_data::xbox::LAUNCH_KIND) {
        #[cfg(target_os = "linux")]
        return crate::xbox::pc::build(ctx, probe, game, m, settings, &opts.xbox_wine);
        #[cfg(windows)]
        return crate::xbox::build(probe, game, m);
    }

    // 2. Local executables and browser games.
    if is_executable_game(game, meta) {
        if is_browser_game(game) {
            return build_browser(game);
        }
        return executable_plan(ctx, probe, game, meta, settings, opts);
    }
    LaunchPlan::Unavailable(tr!("This game has no launch method").into())
}

/// Steam-owned launch methods, including the address a store extension supplies for a Steam game.
fn sideload_steam_app<'a>(game: &'a GameInfo, meta: Option<&'a LocalGameMeta>) -> Option<&'a str> {
    if let Some(m) = meta.filter(|m| m.launch_kind == "steam-uri") {
        return m.steam_app_id.as_deref().filter(|id| !id.is_empty());
    }
    if is_executable_game(game, meta) {
        return browser_url(game).and_then(steam_run_id);
    }
    None
}

/// The Steam app id of a `steam://rungameid/<id>` address.
fn steam_run_id(url: &str) -> Option<&str> {
    let id = url.strip_prefix("steam://rungameid/")?.trim_end_matches('/');
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

/// Starts the Steam game `app_id` through the user's Steam command, else the Steam client.
fn steam_game_plan(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, app_id: &str) -> LaunchPlan {
    if let Some(command) = crate::steam_command::of(&ctx.global) {
        let folder = crate::steam_command::folder(&ctx.global, probe, game, app_id);
        return crate::steam_command::plan(probe, &command, app_id, folder);
    }
    if steam::find_steam_binary(probe).is_none() {
        return LaunchPlan::Unavailable(steam::not_found_message());
    }
    let uri = steam::steam_uri("rungameid", app_id);
    LaunchPlan::SteamUri { app_id: app_id.to_string(), uri, extras: Default::default() }
}

fn launcher_plan(probe: &dyn Probe, game: &GameInfo, meta: &LocalGameMeta) -> LaunchPlan {
    use heronite_data::launchers::{Launcher, PREFIX_KEY, RUNS_FROM_KEY};
    let mut args = split_args(meta.launcher_args.as_deref().unwrap_or_default());
    if args.is_empty() {
        return LaunchPlan::Unavailable(tr!("This game has no launch method").into());
    }
    let program = args.remove(0);
    if probe.which(&program).is_none() && !probe.exists(&program) {
        let launcher = Launcher::from_source(&meta.source).map_or(program.as_str(), |l| l.name());
        return LaunchPlan::Unavailable(tr!("{launcher} was not found on this PC", launcher));
    }
    let folder = game.install.install_path.clone().filter(|f| !f.is_empty() && probe.exists(f));
    let path = |key: &str| meta.extra.get(key).and_then(serde_json::Value::as_str).filter(|p| !p.is_empty()).map(str::to_owned);
    let prefix = path(PREFIX_KEY);
    let runs_from = path(RUNS_FROM_KEY).filter(|f| probe.exists(f));
    let exit_ignored = Launcher::from_source(&meta.source) == Some(Launcher::Playnite);
    LaunchPlan::Native(ProcessPlan {
        command: Command { program, args, env: Default::default(), cwd: folder.clone() },
        // Nothing to find the game by: the session ends with the command.
        handoff: (prefix.is_some() || folder.is_some() || runs_from.is_some()).then(|| crate::plan::Handoff {
            prefix,
            folder: runs_from.or(folder),
            exit_ignored,
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn first_existing<'a>(probe: &dyn Probe, paths: &[Option<&'a str>]) -> Option<&'a str> {
    paths.iter().flatten().copied().find(|p| !p.is_empty() && probe.exists(p))
}

fn executable_plan(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    meta: Option<&LocalGameMeta>,
    settings: &GameSettings,
    opts: &LaunchOptions,
) -> LaunchPlan {
    // A Linux game started by a command in its folder (targetExe still wins).
    if settings.target_exe.is_empty() {
        if let Some((command, folder)) = heronite_data::sideload::command_of(game) {
            // The command is a line for a Linux shell (`sh -c`): not on Windows.
            if run_mode(Os::Linux) != RunMode::Native {
                return LaunchPlan::Unavailable(unavailable_reason(Os::Linux));
            }
            let mut extra = split_args(&settings.launcher_args);
            extra.extend(opts.extra_args.iter().cloned());
            return command_plan(ctx, probe, game, settings, command, folder, extra);
        }
    }
    // targetExe wins; otherwise what install-state would have stored:
    // the first existing of (remapped executable, install.executable).
    let install_exe = game.install.executable.as_deref();
    let executable = if !settings.target_exe.is_empty() {
        settings.target_exe.clone()
    } else {
        first_existing(probe, &[meta.and_then(|m| m.remapped_executable.as_deref()), install_exe]).or(install_exe).unwrap_or("").to_string()
    };
    if executable.is_empty() {
        return LaunchPlan::Unavailable(tr!("No executable is configured for this game").into());
    }
    let platform = effective_platform(game, meta, &executable, probe);
    // A Windows program (under Wine, or on Windows) reads its arguments the Windows way.
    let mut extra = split_args_for(platform == Platform::Windows, &settings.launcher_args);
    extra.extend(opts.extra_args.iter().cloned());

    match (run_mode(platform.into()), platform) {
        // An itch.io game's own runner (`build_itch`).
        (RunMode::Native, Platform::Windows) => windows_plan(probe, game, settings, &executable, extra, &game.runner),
        (RunMode::Native, Platform::Linux) => native_plan(ctx, probe, game, settings, &executable, extra, &game.runner),
        (RunMode::Wine, _) => crate::wine::build_wine_plan(ctx, probe, game, settings, &executable, &extra),
        (RunMode::Unavailable, _) => LaunchPlan::Unavailable(unavailable_reason(platform.into())),
    }
}

/// A Windows program on Windows: started as it is, from its folder (or the one the game names,
/// [`heronite_data::sideload::WORKING_DIR_KEY`]).
pub(crate) fn windows_plan(
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    executable: &str,
    extra: Vec<String>,
    runner: &str,
) -> LaunchPlan {
    if !probe.exists(executable) {
        return LaunchPlan::Unavailable(tr!("Executable not found: {executable}", executable));
    }
    // Windows does not start a shortcut as a program: what it names, with
    // its arguments, in its folder.
    let (program, extra, link_folder) = if crate::native::is_shortcut(executable) {
        match crate::native::read_shortcut(executable, probe) {
            Some(s) => (s.program, s.args.into_iter().chain(extra).collect(), s.folder),
            None => {
                return LaunchPlan::Unavailable(tr!("This shortcut does not start a program. Choose the program it opens instead.").into())
            }
        }
    } else {
        (executable.to_string(), extra, None)
    };
    let path = std::path::Path::new(&program);
    let own = heronite_data::sideload::working_dir_of(game).filter(|d| probe.exists(d)).map(str::to_owned);
    let folder = own.or(link_folder).or_else(|| path.parent().map(|d| d.to_string_lossy().into_owned()).filter(|d| !d.is_empty()));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut env = setup_wrapper_env_vars(&game.app_name, runner);
    env.extend(settings.env_options.iter().cloned());
    LaunchPlan::Native(ProcessPlan {
        command: Command { program, args: extra, env, cwd: folder },
        stop: StopSpec { kill_patterns: vec![name].into_iter().filter(|n| !n.is_empty()).collect(), commands: vec![] },
        ..Default::default()
    })
}

fn command_plan(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    command: &str,
    folder: &str,
    extra: Vec<String>,
) -> LaunchPlan {
    let program_file = match crate::native::check_command(command, folder, probe) {
        Ok(file) => file,
        Err(why) => return LaunchPlan::Unavailable(why),
    };
    let mut notes = Vec::new();
    let umu = native_runtime(ctx, probe, settings, &mut notes);
    let umu_missing = umu.as_deref().is_some_and(|u| !probe.exists(u));
    let mut env = setup_wrapper_env_vars(&game.app_name, "sideload");
    env.extend(setup_env_vars(settings, Some(folder), probe));
    let fg = match crate::frame_gen::apply(&mut env, settings, ctx, probe) {
        Ok(fg) => fg,
        Err(err) => return LaunchPlan::Unavailable(tr!("Launch aborted: {error}", error = err)),
    };
    let path_program = if program_file.is_none() && settings.sandbox.enabled {
        crate::native::command_program(command).and_then(|name| probe.which(&name))
    } else {
        None
    };
    let executable = program_file.as_deref().or(path_program.as_deref());
    let sandbox = match native_sandbox(ctx, probe, game, settings, folder, executable, &mut env) {
        Ok(p) => p,
        Err(e) => return LaunchPlan::Unavailable(e),
    };
    let wp = build_wrappers_in(settings, probe, umu.as_deref(), sandbox.as_deref(), fg.wrapper.as_deref());
    if let Some(err) = wp.error {
        return LaunchPlan::Unavailable(tr!("Launch aborted: {error}", error = err));
    }
    notes.extend(fg.notes.into_iter().chain(wp.notes));
    let mut parts = wp.wrappers;
    if umu.is_none() {
        parts.extend(program_file.as_deref().and_then(|p| crate::nixos::game_runner(probe, settings, p)));
    }
    parts.extend(["/bin/sh".to_string(), "-c".to_string(), format!("{command} \"$@\""), "sh".to_string()]);
    parts.extend(extra);
    let program = parts.remove(0);
    LaunchPlan::Native(ProcessPlan {
        command: Command { program, args: parts, env, cwd: Some(folder.to_string()) },
        stop: StopSpec { kill_patterns: command_program(command).into_iter().collect(), commands: vec![] },
        // An AppImage or script copied without the executable bit gets it, as executables do.
        make_executable: program_file.filter(|p| !probe.is_executable(p)),
        prep: PrepSpec { umu: umu_missing, mako: fg.prepare, ..Default::default() },
        notes,
        sandboxed: sandbox.is_some(),
        ..Default::default()
    })
}

fn native_runtime(ctx: &PlanContext, probe: &dyn Probe, settings: &GameSettings, notes: &mut Vec<String>) -> Option<String> {
    settings.steam_runtime.as_ref()?;
    if settings.sandbox.enabled {
        notes.push(tr!("In the sandbox, the game runs without the Steam runtime").into());
        return None;
    }
    Some(crate::wine::umu_path(ctx, probe))
}

fn native_sandbox(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    folder: &str,
    executable: Option<&str>,
    env: &mut Env,
) -> Result<Option<Vec<String>>, String> {
    let req = crate::sandbox::Request { folder: Some(folder), read: Vec::new(), env: Some(env) };
    let sandbox = crate::sandbox::prelude(ctx, probe, settings, crate::sandbox::Owner::Game(&game.app_name), &req)?;
    // Type 2 AppImages can unpack in the sandbox without mounting through FUSE.
    const EXTRACT_AND_RUN: &str = "APPIMAGE_EXTRACT_AND_RUN";
    if sandbox.is_some()
        && !env.contains_key(EXTRACT_AND_RUN)
        && probe.env_var(EXTRACT_AND_RUN).is_none()
        && executable
            .and_then(|path| probe.read_head(path, 11))
            .is_some_and(|head| head.starts_with(b"\x7fELF") && head.get(8..11) == Some(b"AI\x02"))
    {
        env.insert(EXTRACT_AND_RUN.into(), "1".into());
    }
    Ok(sandbox)
}

fn command_program(command: &str) -> Option<String> {
    crate::native::command_program(command).map(|w| node_basename(&w)).filter(|w| !w.is_empty())
}

/// A Linux program started directly: Heroic's wrappers and environment, no Wine.
pub(crate) fn native_plan(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    executable: &str,
    extra: Vec<String>,
    runner: &str,
) -> LaunchPlan {
    if !probe.exists(executable) {
        return LaunchPlan::Unavailable(tr!("Executable not found: {executable}", executable));
    }
    let mut notes = Vec::new();
    let umu = native_runtime(ctx, probe, settings, &mut notes);
    let umu_missing = umu.as_deref().is_some_and(|u| !probe.exists(u));
    let mut env = setup_wrapper_env_vars(&game.app_name, runner);
    env.extend(setup_env_vars(settings, game.install.install_path.as_deref(), probe));
    let fg = match crate::frame_gen::apply(&mut env, settings, ctx, probe) {
        Ok(fg) => fg,
        Err(err) => return LaunchPlan::Unavailable(tr!("Launch aborted: {error}", error = err)),
    };
    // Windows runs Windows games directly: the DLLs alone load the mods.
    notes.extend(crate::gfxmods::apply(&mut env, &ctx.paths, &game.app_name, settings, false));
    let folder = crate::wine::game_folder(game, executable);
    let sandbox = match native_sandbox(ctx, probe, game, settings, &folder, Some(executable), &mut env) {
        Ok(p) => p,
        Err(e) => return LaunchPlan::Unavailable(e),
    };
    let wp = build_wrappers_in(settings, probe, umu.as_deref(), sandbox.as_deref(), fg.wrapper.as_deref());
    if let Some(err) = wp.error {
        return LaunchPlan::Unavailable(tr!("Launch aborted: {error}", error = err));
    }
    notes.extend(fg.notes.into_iter().chain(wp.notes));

    let mut parts = wp.wrappers;
    if umu.is_none() {
        parts.extend(crate::nixos::game_runner(probe, settings, executable));
    }
    parts.push(executable.to_string());
    parts.extend(extra);
    let program = parts.remove(0);
    LaunchPlan::Native(ProcessPlan {
        command: Command { program, args: parts, env, cwd: Some(node_dirname(executable)) },
        stop: StopSpec { kill_patterns: vec![node_basename(executable)], commands: vec![] },
        make_executable: (!probe.is_executable(executable)).then(|| executable.to_string()),
        prep: PrepSpec { umu: umu_missing, mako: fg.prepare, ..Default::default() },
        notes,
        sandboxed: sandbox.is_some(),
        game_program: Some(executable.to_string()),
        ..Default::default()
    })
}
