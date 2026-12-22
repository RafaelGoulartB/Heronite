//! Running the user's hooks (`heronite_data::hooks`): each is started and left
//! alone, so none holds up Heronite or a game, and it outlives Heronite.

use std::io::{self, Write};
use std::path::Path;
use std::process::Stdio;

use heronite_data::hooks::Hook;
use heronite_platform::process as os;

use crate::plan::Command;
use crate::probe::{Probe, SystemProbe};
use crate::runtime::{is_batch, script_host};

/// The game a [`Hook::GameStart`] or [`Hook::GameStop`] is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookGame {
    pub app_name: String,
    pub runner: String,
    pub title: String,
}

/// Past this size the log starts over.
const LOG_LIMIT: u64 = 1024 * 1024;

/// Starts the program or script `path` of `hook`, what it prints added to
/// `log`, and returns as soon as it started. Blocking for a moment: off the UI
/// thread.
pub fn run(hook: Hook, path: &str, game: Option<&HookGame>, log: &Path) -> io::Result<()> {
    if !Path::new(path).is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "the file does not exist"));
    }
    if !SystemProbe.is_executable(path) {
        if let Err(e) = heronite_platform::fs::add_mode(Path::new(path), 0o755) {
            log::warn!("chmod {path}: {e}");
        }
    }
    let cmd = crate::nixos::wrap(&SystemProbe, None, command(hook, path, game));
    let mut c = std::process::Command::new(&cmd.program);
    crate::wine::drop_host_certs(&cmd, &mut c);
    c.args(&cmd.args).envs(&cmd.env);
    if let Some(dir) = &cmd.cwd {
        c.current_dir(dir);
    }
    // Inside the Flatpak the user's programs are the host's, and what runs in
    // the sandbox ends with Heronite.
    let mut c = heronite_platform::flatpak::host_detached(c);
    let (out, err) = output(log, hook, path, game);
    c.stdin(Stdio::null()).stdout(out).stderr(err);
    // Windows would open an empty console for a script.
    if cfg!(windows) && (cmd.program != path || is_batch(path)) {
        os::new_helper_group(&mut c);
    } else {
        os::new_group(&mut c);
    }
    let mut child = match c.spawn() {
        Ok(child) => child,
        #[cfg(windows)]
        Err(e) if needs_the_shell(&e) => {
            return heronite_platform::shell::open_program(Path::new(path), "", cmd.cwd.as_deref().map(Path::new))
        }
        Err(e) => return Err(e),
    };
    std::thread::Builder::new().name("hook".into()).spawn(move || match child.wait() {
        Ok(status) if !status.success() => log::warn!("hook {}: {status}", hook.name()),
        _ => {}
    })?;
    Ok(())
}

/// A program that asks for administrator rights (740), or a file only the
/// shell can open, like a shortcut (193).
#[cfg(windows)]
fn needs_the_shell(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(740 | 193))
}

fn command(hook: Hook, path: &str, game: Option<&HookGame>) -> Command {
    let (program, args) = match script_host(path).filter(|_| cfg!(windows)) {
        Some((host, args)) => (host.to_string(), args.iter().map(|a| a.to_string()).chain([path.to_string()]).collect()),
        None => (path.to_string(), Vec::new()),
    };
    let mut env = crate::env::Env::from([("HERONITE_HOOK".to_string(), hook.name().to_string())]);
    if let Some(game) = game {
        env.insert("HERONITE_GAME_APP_NAME".into(), game.app_name.clone());
        env.insert("HERONITE_GAME_RUNNER".into(), game.runner.clone());
        env.insert("HERONITE_GAME_TITLE".into(), game.title.clone());
    }
    let cwd = Path::new(path).parent().filter(|d| d.is_dir()).map(|d| d.to_string_lossy().into_owned());
    Command { program, args, env, cwd }
}

/// Where its stdout and stderr go: the end of `log`, after a line that says what ran.
fn output(log: &Path, hook: Hook, path: &str, game: Option<&HookGame>) -> (Stdio, Stdio) {
    let open = || {
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if log.metadata().is_ok_and(|m| m.len() > LOG_LIMIT) {
            std::fs::remove_file(log)?;
        }
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        let game = game.map(|g| format!(" ({})", g.title)).unwrap_or_default();
        writeln!(file, "[{}] {}{game}: {path}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), hook.name())?;
        Ok::<_, io::Error>((file.try_clone()?, file))
    };
    match open() {
        Ok((out, err)) => (out.into(), err.into()),
        Err(e) => {
            log::warn!("{}: {e}", log.display());
            (Stdio::null(), Stdio::null())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn game() -> HookGame {
        HookGame { app_name: "g1".into(), runner: "gog".into(), title: "Game \"One\"".into() }
    }

    fn wait_for(log: &Path, text: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let read = std::fs::read_to_string(log).unwrap_or_default();
            if read.contains(text) {
                return read;
            }
            assert!(Instant::now() < deadline, "{text:?} never came: {read:?}");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[test]
    fn a_script_runs_in_its_folder_and_reads_the_hook_and_the_game() {
        let dir = tempfile::tempdir().unwrap();
        let (name, body) = match cfg!(windows) {
            true => (
                "my hook.ps1",
                "Write-Output \"$env:HERONITE_HOOK|$env:HERONITE_GAME_TITLE|$env:HERONITE_GAME_RUNNER|$(Split-Path -Leaf (Get-Location))\"",
            ),
            false => ("my hook.sh", "#!/bin/sh\necho \"$HERONITE_HOOK|$HERONITE_GAME_TITLE|$HERONITE_GAME_RUNNER|$(basename \"$PWD\")\"\n"),
        };
        let folder = dir.path().join("scripts");
        std::fs::create_dir_all(&folder).unwrap();
        let script = folder.join(name);
        std::fs::write(&script, body).unwrap();
        let log = dir.path().join("logs").join("hooks.log");
        run(Hook::GameStart, &script.to_string_lossy(), Some(&game()), &log).unwrap();
        let read = wait_for(&log, "game-start|Game \"One\"|gog|scripts");
        assert!(read.lines().next().unwrap().ends_with(&format!("game-start (Game \"One\"): {}", script.display())), "{read}");
    }

    #[test]
    fn no_game_is_told_to_the_other_hooks_and_a_missing_file_is_an_error() {
        let cmd = command(Hook::Background, "/s/hook.sh", None);
        assert_eq!(cmd.env.keys().collect::<Vec<_>>(), ["HERONITE_HOOK"]);
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("hooks.log");
        let missing = run(Hook::Background, &dir.path().join("gone.sh").to_string_lossy(), None, &log).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(!log.exists());
    }

    #[test]
    fn a_log_past_its_limit_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("hooks.log");
        std::fs::write(&log, "x".repeat(LOG_LIMIT as usize + 1)).unwrap();
        drop(output(&log, Hook::HeroniteStop, "/s/stop.sh", None));
        let read = std::fs::read_to_string(&log).unwrap();
        assert!(read.starts_with('[') && read.trim_end().ends_with("heronite-stop: /s/stop.sh"), "{read:?}");
    }
}
