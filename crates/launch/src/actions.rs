//! A game's own actions (`heronite_data::game_actions`) as something to
//! start. Builds only; the app opens, spawns or launches the result.
//!
//! An action that counts as playing is launched like a local game that
//! starts this program or command instead of the game's: the plan gets the
//! game's settings (Wine and prefix, environment, wrappers, MangoHud, the FPS
//! limit, gamescope, scripts and programs alongside) and the runtime tracks it
//! as the game's session. Other actions are plain processes: a Linux program
//! or a command with the game's `HEROIC_GAME_*` variables, a Windows program
//! in the game's prefix with its Wine. On Windows a Windows program runs as
//! it is (a shortcut or an installer through the shell, as a double click
//! does), and Linux programs and commands do not run.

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

/// The system actions start on, and how it runs a program made for each
/// system ([`run_mode`]); tests pretend to be another.
#[derive(Clone, Copy)]
struct Host {
    os: Os,
    mode: fn(Os) -> RunMode,
}

const THIS: Host = Host { os: Os::HOST, mode: run_mode };

/// `settings`: the game's effective settings; a Steam game's Windows programs
/// need Steam's prefix and Proton in them (see the app's runtime).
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

/// A program that does not count as playing, started the way the system it
/// is made for runs here ([`crate::host`]): Linux runs a Windows program in
/// the game's prefix with its Wine, Windows runs it as it is. A file that
/// does not say its system is taken for this one's, as before.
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
        // Windows cannot start these as programs. A shortcut starts what it
        // names; the shell opens one that names no program, as a double
        // click does (without the action's arguments). A script or a
        // package goes to its host, as the game's own scripts do.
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
        RunMode::Native => confined(ctx, probe, game, settings, direct(target, args, node_dirname(target))),
        RunMode::Unavailable => Err(unavailable_reason(os)),
    }
}

/// A Linux program or command of a game in the sandbox runs in a sandbox of
/// the game's own (see [`crate::sandbox`]).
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

/// The plan of a local game that starts the action: its program (Linux or
/// Windows, from the file) or its command in the game's folder.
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
        let s = GameSettings::default();
        let open = build(&ctx, &probe, &game(), &s, &action(ActionKind::Open, " https://wiki.example "));
        assert_eq!(open, Ok(ActionRun::Open("https://wiki.example".into())));
        // A command is a line for Linux's shell: Windows has none, playing or not.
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
        // Without the game's folder, the home folder.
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
            let err = build(&ctx, &probe, &game(), &GameSettings::default(), &a).unwrap_err();
            assert_eq!(err, unavailable_reason(Os::Linux));
            return;
        }
        let Ok(ActionRun::Spawn(c)) = build(&ctx, &probe, &game(), &GameSettings::default(), &a) else { panic!() };
        assert_eq!(
            (c.program.as_str(), c.args.clone(), c.cwd.as_deref()),
            ("/tools/mods.sh", vec!["--profile".to_string(), "My mods".into()], Some("/tools"))
        );
        let missing = build(&ctx, &FakeProbe::new("/h"), &game(), &GameSettings::default(), &a);
        assert!(missing.unwrap_err().contains("/tools/mods.sh"));
    }

    /// Windows, as actions see it (any build).
    const WINDOWS: Host = Host { os: Os::Windows, mode: |build| crate::host::run_mode_on(Os::Windows, false, build) };

    // Issue #494: on Windows a Windows program runs as it is, never through
    // Wine (there is none to ask for), with its arguments read the Windows way.
    #[test]
    fn on_windows_a_windows_program_runs_as_it_is() {
        let (_d, ctx) = ctx();
        let exe = r"C:\Games\Control\Tools\settings.exe";
        let probe = FakeProbe::new(r"C:\Users\u").with_path(exe).with_path(r"C:\Games\Control\Tools\noext");
        // Settings brought from Linux (Proton, a prefix) are left aside.
        let linux = json!({"wineVersion": {"bin": "/p/GE/proton", "type": "proton"}, "winePrefix": "/pfx"});
        for s in [GameSettings::default(), GameSettings::from_map(linux.as_object().unwrap(), "/h")] {
            let a = Action { args: r#"-config C:\Users\u\cfg.ini -x "a b""#.into(), ..action(ActionKind::Program, exe) };
            let Ok(ActionRun::Spawn(c)) = build_on(WINDOWS, &ctx, &probe, &game(), &s, &a) else { panic!("{s:?}") };
            assert_eq!(c.program, exe);
            assert_eq!(c.args, [r"-config", r"C:\Users\u\cfg.ini", "-x", "a b"]);
            assert_eq!(c.env["HERONITE_GAME_APP_NAME"], "Calluna");
            assert!(!c.env.contains_key("WINEPREFIX") && !c.env.contains_key("PROTON_VERB"), "{:?}", c.env);
        }
        // A file that does not say its system is taken for Windows' there.
        let a = Action { args: r"C:\a\b".into(), ..action(ActionKind::Program, r"C:\Games\Control\Tools\noext") };
        let Ok(ActionRun::Spawn(c)) = build_on(WINDOWS, &ctx, &probe, &game(), &GameSettings::default(), &a) else { panic!() };
        assert_eq!(c.args, [r"C:\a\b"]);
    }

    // The real Windows: no sandbox there, whatever the settings brought from Linux say.
    #[cfg(windows)]
    #[test]
    fn on_windows_the_sandbox_setting_of_linux_is_ignored() {
        let (_d, ctx) = ctx();
        let exe = r"C:\Games\Control\Tools\settings.exe";
        let probe = FakeProbe::new(r"C:\Users\u").with_path(exe);
        let s = GameSettings::from_map(json!({"heroniteSandbox": {"enabled": true}}).as_object().unwrap(), r"C:\Users\u");
        let Ok(ActionRun::Spawn(c)) = build(&ctx, &probe, &game(), &s, &action(ActionKind::Program, exe)) else { panic!() };
        assert_eq!(c.program, exe);
        // Playing, it starts from its own folder, not the game's (Playnite's games have one).
        let mut game = game();
        game.rest.insert(heronite_data::sideload::WORKING_DIR_KEY.into(), json!(r"C:\Games\Control"));
        let probe = probe.with_path(r"C:\Games\Control");
        let plays = Action { counts_as_playing: true, ..action(ActionKind::Program, exe) };
        let Ok(ActionRun::Play(plan)) = build(&ctx, &probe, &game, &s, &plays) else { panic!() };
        let LaunchPlan::Native(p) = *plan else { panic!() };
        assert_eq!((p.command.program.as_str(), p.command.cwd.as_deref()), (exe, Some(r"C:\Games\Control\Tools")));
    }

    #[test]
    fn on_windows_shortcuts_and_installers_go_through_the_shell_and_linux_programs_do_not_run() {
        let (_d, ctx) = ctx();
        let (lnk, msi, sh, ps1) = (r"C:\Users\u\Desktop\Mods.lnk", r"C:\Setup\Patch.MSI", r"C:\Tools\patch.sh", r"C:\Tools\fix.ps1");
        let probe = FakeProbe::new(r"C:\Users\u").with_path(lnk).with_path(msi).with_path(sh).with_path(ps1);
        let s = GameSettings::default();
        let run = |target: &str, args: &str| {
            build_on(WINDOWS, &ctx, &probe, &game(), &s, &Action { args: args.into(), ..action(ActionKind::Program, target) })
        };
        assert_eq!(run(lnk, ""), Ok(ActionRun::Open(lnk.into())));
        let Ok(ActionRun::Spawn(c)) = run(msi, "/quiet") else { panic!() };
        assert_eq!((c.program.as_str(), c.args.as_slice()), ("msiexec.exe", &["/i".to_string(), msi.into(), "/quiet".into()][..]));
        // A script goes to its host, as the game's own scripts do.
        let Ok(ActionRun::Spawn(c)) = run(ps1, "-x") else { panic!() };
        assert_eq!(c.program, "powershell.exe");
        assert!(c.args.ends_with(&["-File".to_string(), ps1.into(), "-x".into()]), "{:?}", c.args);
        assert!(run(sh, "").is_err(), "a Linux program does not run on Windows");
        let command = build_on(WINDOWS, &ctx, &probe, &game(), &s, &action(ActionKind::Command, "patch.bat --all"));
        assert!(command.unwrap_err().contains("Windows does not have"));
    }

    // A Windows program runs under the game's Wine: Linux only.
    #[cfg(unix)]
    #[test]
    fn a_windows_program_gets_its_arguments_the_windows_way() {
        let (dir, ctx) = ctx();
        let probe = FakeProbe::new("/h")
            .with_path("/tools/editor.exe")
            .with_path("/p/GE/proton")
            .with_path(&format!("{}/tools/runtimes/umu/umu_run.py", dir.path().display()))
            .with_path("/pfx");
        let wine = json!({"wineVersion": {"bin": "/p/GE/proton", "name": "GE-Proton9", "type": "proton"}, "winePrefix": "/pfx"});
        let s = GameSettings::from_map(wine.as_object().unwrap(), "/h");
        let args = r"-userdir C:\Users\me\saves -x 'a b' --path /home/u/My\ Games";
        let a = Action { args: args.into(), ..action(ActionKind::Program, "/tools/editor.exe") };
        let Ok(ActionRun::Spawn(c)) = build(&ctx, &probe, &game(), &s, &a) else { panic!() };
        let expected = ["-userdir", r"C:\Users\me\saves", "-x", "a b", "--path", r"/home/u/My\", "Games"];
        assert!(c.args.ends_with(&expected.map(String::from)), "{:?}", c.args);
    }

    // A `.sh` program under MangoHud: Linux only.
    #[cfg(unix)]
    #[test]
    fn playing_starts_the_program_like_the_game() {
        let (_d, ctx) = ctx();
        let probe = FakeProbe::new("/h").with_path("/tools/mods.sh").with_bin("mangohud", "/usr/bin/mangohud");
        let s = GameSettings { show_mangohud: true, launcher_args: "-game-args".into(), ..Default::default() };
        let a = Action { counts_as_playing: true, args: "--go".into(), ..action(ActionKind::Program, "/tools/mods.sh") };
        let Ok(ActionRun::Play(plan)) = build(&ctx, &probe, &game(), &s, &a) else { panic!() };
        let LaunchPlan::Native(p) = *plan else { panic!() };
        // The game's wrappers, the action's arguments (not the game's).
        assert_eq!(p.command.program, "/usr/bin/mangohud");
        assert!(p.command.args.ends_with(&["/tools/mods.sh".to_string(), "--go".into()]), "{:?}", p.command.args);
    }
}
