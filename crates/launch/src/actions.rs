//! A game's own actions (`heronite_data::game_actions`) as something to start.

use heronite_data::game_actions::{Action, ActionKind};
use heronite_data::models::{GameInfo, LocalGameMeta};
use heronite_i18n::tr;
use serde_json::Value;

use crate::emulators::node_dirname;
use crate::host::{run_mode, unavailable_reason, Os, RunMode};
use crate::native::{detect_executable_kind, ExecutableKind};
use crate::plan::{build_plan_with_settings, Command, LaunchOptions, LaunchPlan, PlanContext};
use crate::probe::Probe;
use crate::scripts::game_env;
use crate::settings::GameSettings;

/// What starting an action means.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionRun {
    /// Open with the desktop's default app (`xdg-open`).
    Open(String),
    /// A process nobody waits for.
    Spawn(Command),
    /// Launched as the game's session.
    Play(Box<LaunchPlan>),
}

/// The folder a command runs in: the game's, else the home folder.
pub fn game_folder(game: &GameInfo, probe: &dyn Probe) -> String {
    [game.install.install_path.as_deref(), game.folder_name.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|f| !f.is_empty() && probe.exists(f))
        .map(str::to_string)
        .unwrap_or_else(|| probe.home())
}

#[derive(Clone, Copy)]
struct Host {
    os: Os,
    mode: fn(Os) -> RunMode,
}

const THIS: Host = Host { os: Os::HOST, mode: run_mode };

/// `settings`: the game's effective settings; a Steam game's Windows programs need Steam's prefix
/// and Proton in them (see the app's runtime).
pub fn build(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, settings: &GameSettings, action: &Action) -> Result<ActionRun, String> {
    build_on(THIS, ctx, probe, game, settings, action)
}

fn build_on(
    host: Host,
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    action: &Action,
) -> Result<ActionRun, String> {
    let target = action.target.trim();
    if target.is_empty() {
        return Err(tr!("This action has nothing to start.").into());
    }
    if action.kind == ActionKind::Open {
        return Ok(ActionRun::Open(target.to_string()));
    }
    if action.kind == ActionKind::Program && !probe.exists(target) {
        return Err(tr!("File not found: {exe}", exe = target));
    }
    // A command is a line for a Linux shell (`sh -c`), which Windows does not have.
    if action.kind == ActionKind::Command && (host.mode)(Os::Linux) != RunMode::Native {
        return Err(tr!("Commands run in a Linux terminal, which Windows does not have: make this action a program instead.").into());
    }
    if action.plays() {
        return play_plan(ctx, probe, game, settings, action).map(|p| ActionRun::Play(Box::new(p)));
    }
    if action.kind == ActionKind::Program {
        return program(host, ctx, probe, game, settings, target, &action.args);
    }
    confined(
        ctx,
        probe,
        game,
        settings,
        Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), target.to_string()],
            env: game_env(game, settings, &[]),
            cwd: Some(game_folder(game, probe)),
        },
    )
}

fn program(
    host: Host,
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    target: &str,
    args: &str,
) -> Result<ActionRun, String> {
    let os = match detect_executable_kind(target, probe) {
        ExecutableKind::Windows => Os::Windows,
        ExecutableKind::Linux => Os::Linux,
        ExecutableKind::Unknown => host.os,
    };
    // A Windows program (under Wine, or on Windows) reads its arguments the Windows way.
    let args = crate::args::split_args_for(os == Os::Windows, args);
    let direct = |program: &str, args: Vec<String>, cwd: String| Command {
        program: program.to_string(),
        args,
        env: game_env(game, settings, &[]),
        cwd: Some(cwd),
    };
    match (host.mode)(os) {
        RunMode::Wine => crate::wine_tools::run_exe_command(ctx, probe, settings, target, &args).map(|c| ActionRun::Spawn(c.command)),
        // Windows cannot start these as programs.
        RunMode::Native if os == Os::Windows && crate::native::is_shortcut(target) => match crate::native::read_shortcut(target, probe) {
            Some(s) => {
                let cwd = s.folder.unwrap_or_else(|| node_dirname(&s.program));
                Ok(ActionRun::Spawn(direct(&s.program, s.args.into_iter().chain(args).collect(), cwd)))
            }
            None => Ok(ActionRun::Open(target.to_string())),
        },
        RunMode::Native if os == Os::Windows => match crate::runtime::script_host(target) {
            Some((host_program, before)) => {
                let parts = before.iter().map(|a| a.to_string()).chain([target.to_string()]).chain(args).collect();
                Ok(ActionRun::Spawn(direct(host_program, parts, node_dirname(target))))
            }
            None => confined(ctx, probe, game, settings, direct(target, args, node_dirname(target))),
        },
        RunMode::Native => {
            let cmd = direct(target, args, node_dirname(target)).through(crate::nixos::game_runner(probe, settings, target));
            confined(ctx, probe, game, settings, cmd)
        }
        RunMode::Unavailable => Err(unavailable_reason(os)),
    }
}

fn confined(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, settings: &GameSettings, cmd: Command) -> Result<ActionRun, String> {
    // Without a folder of its own the game gets none (not the home folder).
    let folder = Some(game_folder(game, probe)).filter(|f| *f != probe.home());
    let read = cmd.cwd.iter().filter(|d| **d != probe.home()).cloned().collect();
    let req = crate::sandbox::Request { folder: folder.as_deref(), read, env: Some(&cmd.env) };
    Ok(ActionRun::Spawn(match crate::sandbox::prelude(ctx, probe, settings, crate::sandbox::Owner::Game(&game.app_name), &req)? {
        Some(p) => crate::sandbox::wrap(cmd, &p),
        None => cmd,
    }))
}

fn play_plan(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    action: &Action,
) -> Result<LaunchPlan, String> {
    let mut info = game.clone();
    info.runner = "sideload".into();
    info.is_installed = true;
    info.rest.shift_remove(heronite_data::sideload::COMMAND_KEY);
    // The game's own working folder is not the action's (Windows starts a
    // program there, `heronite_data::sideload::WORKING_DIR_KEY`).
    info.rest.shift_remove(heronite_data::sideload::WORKING_DIR_KEY);
    let target = action.target.trim().to_string();
    match action.kind {
        ActionKind::Command => {
            info.install.install_path = Some(game_folder(game, probe));
            info.rest.insert(heronite_data::sideload::COMMAND_KEY.into(), Value::String(target));
        }
        _ => {
            info.install.install_path = Some(node_dirname(&target));
            info.install.executable = Some(target);
            info.install.platform = None;
            info.is_linux_native = None;
        }
    }
    let meta = LocalGameMeta { launch_kind: "executable".into(), run_as: Some("auto".into()), ..Default::default() };
    let mut s = settings.clone();
    s.target_exe.clear();
    s.launcher_args = action.args.clone();
    match build_plan_with_settings(ctx, probe, &info, Some(&meta), &s, &LaunchOptions::default()) {
        LaunchPlan::Unavailable(why) => Err(why),
        plan => Ok(plan),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;
    use heronite_data::DataPaths;
    use serde_json::json;

    fn game() -> GameInfo {
        serde_json::from_value(json!({
            "runner": "legendary", "app_name": "Calluna", "title": "Control", "is_installed": true,
            "install": {"executable": "Control.exe", "platform": "Windows", "install_path": "/games/control"}
        }))
        .unwrap()
    }

    fn ctx() -> (tempfile::TempDir, PlanContext) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = PlanContext::load(&DataPaths::at(dir.path()));
        (dir, ctx)
    }

    fn action(kind: ActionKind, target: &str) -> Action {
        Action { id: "1".into(), name: "A".into(), kind, target: target.into(), ..Default::default() }
    }

    #[test]
    fn links_open_and_commands_run_in_the_game_folder() {
        let (_d, ctx) = ctx();
        let probe = FakeProbe::new("/home/u").with_path("/games/control");
        let s = crate::settings::legacy_test_settings(Default::default(), "/home/u");
        let open = build(&ctx, &probe, &game(), &s, &action(ActionKind::Open, " https://wiki.example "));
        assert_eq!(open, Ok(ActionRun::Open("https://wiki.example".into())));
        if cfg!(windows) {
            for plays in [false, true] {
                let a = Action { counts_as_playing: plays, ..action(ActionKind::Command, "./tool.sh --x") };
                let err = build(&ctx, &probe, &game(), &s, &a).unwrap_err();
                assert!(err.contains("Windows does not have"), "{err}");
            }
            return;
        }
        let Ok(ActionRun::Spawn(c)) = build(&ctx, &probe, &game(), &s, &action(ActionKind::Command, "./tool.sh --x")) else { panic!() };
        assert_eq!(
            (c.program.as_str(), c.args.clone(), c.cwd.as_deref()),
            ("/bin/sh", vec!["-c".to_string(), "./tool.sh --x".into()], Some("/games/control"))
        );
        assert_eq!(c.env["HERONITE_GAME_APP_NAME"], "Calluna");
        let Ok(ActionRun::Spawn(c)) = build(&ctx, &FakeProbe::new("/home/u"), &game(), &s, &action(ActionKind::Command, "ls")) else {
            panic!()
        };
        assert_eq!(c.cwd.as_deref(), Some("/home/u"));
    }

    #[test]
    fn a_linux_program_runs_from_its_folder_with_its_arguments() {
        let (_d, ctx) = ctx();
        let probe = FakeProbe::new("/h").with_path("/tools/mods.sh");
        let a = Action { args: "--profile 'My mods'".into(), ..action(ActionKind::Program, "/tools/mods.sh") };
        if cfg!(windows) {
            let err = build(&ctx, &probe, &game(), &crate::settings::legacy_test_settings(Default::default(), "/home/u"), &a).unwrap_err();
            assert_eq!(err, unavailable_reason(Os::Linux));
            return;
        }
        let Ok(ActionRun::Spawn(c)) =
            build(&ctx, &probe, &game(), &crate::settings::legacy_test_settings(Default::default(), "/home/u"), &a)
        else {
            panic!()
        };
        assert_eq!(
            (c.program.as_str(), c.args.clone(), c.cwd.as_deref()),
            ("/tools/mods.sh", vec!["--profile".to_string(), "My mods".into()], Some("/tools"))
        );
        let missing =
            build(&ctx, &FakeProbe::new("/h"), &game(), &crate::settings::legacy_test_settings(Default::default(), "/home/u"), &a);
        assert!(missing.unwrap_err().contains("/tools/mods.sh"));
    }

    const WINDOWS: Host = Host { os: Os::Windows, mode: |build| crate::host::run_mode_on(Os::Windows, false, build) };

    #[test]
    fn on_windows_shortcuts_and_installers_go_through_the_shell_and_linux_programs_do_not_run() {
        let (_d, ctx) = ctx();
        let (lnk, msi, sh, ps1) = (r"C:\Users\u\Desktop\Mods.lnk", r"C:\Setup\Patch.MSI", r"C:\Tools\patch.sh", r"C:\Tools\fix.ps1");
        let probe = FakeProbe::new(r"C:\Users\u").with_path(lnk).with_path(msi).with_path(sh).with_path(ps1);
        let s = crate::settings::legacy_test_settings(Default::default(), "/home/u");
        let run = |target: &str, args: &str| {
            build_on(WINDOWS, &ctx, &probe, &game(), &s, &Action { args: args.into(), ..action(ActionKind::Program, target) })
        };
        assert_eq!(run(lnk, ""), Ok(ActionRun::Open(lnk.into())));
        let Ok(ActionRun::Spawn(c)) = run(msi, "/quiet") else { panic!() };
        assert_eq!((c.program.as_str(), c.args.as_slice()), ("msiexec.exe", &["/i".to_string(), msi.into(), "/quiet".into()][..]));
        let Ok(ActionRun::Spawn(c)) = run(ps1, "-x") else { panic!() };
        assert_eq!(c.program, "powershell.exe");
        assert!(c.args.ends_with(&["-File".to_string(), ps1.into(), "-x".into()]), "{:?}", c.args);
        assert!(run(sh, "").is_err(), "a Linux program does not run on Windows");
        let command = build_on(WINDOWS, &ctx, &probe, &game(), &s, &action(ActionKind::Command, "patch.bat --all"));
        assert!(command.unwrap_err().contains("Windows does not have"));
    }
}
