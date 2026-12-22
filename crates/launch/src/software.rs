//! Opening the software tools of `heronite_data::software`: started and left alone, like the
//! desktop's own menu does. No session, play time, Wine or launch settings.

use std::io;
use std::path::Path;

use heronite_data::models::LocalGameMeta;
use heronite_data::software::Launch;
use heronite_i18n::tr;

use crate::plan::LaunchPlan;

/// The plan of a tool listed in the Collection.
pub(crate) fn plan(meta: &LocalGameMeta) -> LaunchPlan {
    match Launch::of(meta).filter(|l| !l.is_empty()) {
        Some(launch) => LaunchPlan::Software(launch),
        None => LaunchPlan::Unavailable(tr!("This software has no program to open").into()),
    }
}

/// What opens, for the log and the preview: the command line, or what the system resolves.
pub fn describe(launch: &Launch) -> String {
    if let Some(what) = launch.app_id.as_ref().or(launch.entry.as_ref()) {
        return what.clone();
    }
    format!("{} {}", launch.target, launch.arguments).trim().to_string()
}

/// Opens the tool and returns as soon as it started. Blocking for a moment: off the UI thread.
pub fn open(launch: &Launch) -> io::Result<()> {
    if launch.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, tr!("This software has no program to open")));
    }
    imp::open(launch)
}

/// The folder a program starts in: the user's, else the program's own.
fn folder(launch: &Launch) -> Option<&Path> {
    let set = launch.working_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(Path::new);
    set.or_else(|| Path::new(launch.target.trim()).parent()).filter(|d| d.is_absolute() && d.is_dir())
}

#[cfg(windows)]
mod imp {
    use super::*;
    use heronite_platform::{apps_folder, shell};

    /// The user said no to the administrator prompt: nothing went wrong.
    const CANCELLED: i32 = 1223;

    pub(super) fn open(launch: &Launch) -> io::Result<()> {
        match start(launch) {
            Err(e) if e.raw_os_error() == Some(CANCELLED) => Ok(()),
            other => other,
        }
    }

    fn start(launch: &Launch) -> io::Result<()> {
        if let Some(id) = &launch.app_id {
            return shell::open(format!("{}\\{id}", apps_folder::FOLDER));
        }
        if let Some(shortcut) = launch.entry.as_deref().filter(|e| Path::new(e).is_file()) {
            return shell::open(shortcut);
        }
        let target = Path::new(launch.target.trim());
        if target.is_absolute() && !target.exists() {
            return Err(io::Error::new(io::ErrorKind::NotFound, tr!("{path} was not found", path = target.display())));
        }
        // The shell, not a process of ours: programs that ask for administrator rights (mod
        // managers, overclocking tools) start only through it.
        shell::open_program(target, &launch.arguments, folder(launch))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use std::process::{Command, Stdio};

    use heronite_platform::{desktop_entry, flatpak};

    pub(super) fn open(launch: &Launch) -> io::Result<()> {
        let target = launch.target.trim();
        // A `.desktop` file, of the menu or picked by hand.
        let entry = launch.entry.as_deref().or_else(|| target.ends_with(".desktop").then_some(target));
        if let Some(found) = entry.and_then(|e| desktop_entry::read(Path::new(e))) {
            if let Some(argv) = found.argv() {
                return spawn(&argv, found.working_dir.as_deref().map(Path::new).filter(|d| d.is_dir()));
            }
        }
        if target.is_empty() || target.ends_with(".desktop") {
            let path = entry.unwrap_or(target);
            return Err(io::Error::new(io::ErrorKind::NotFound, tr!("{path} was not found", path)));
        }
        let program = match target.strip_prefix("~/").zip(std::env::var("HOME").ok()) {
            Some((rest, home)) => format!("{home}/{rest}"),
            None => target.to_string(),
        };
        // A downloaded AppImage or script is not marked as a program yet.
        if Path::new(&program).is_file() {
            if let Err(e) = heronite_platform::fs::add_mode(Path::new(&program), 0o111) {
                log::debug!("marking {program} as a program: {e}");
            }
        }
        let mut argv = vec![program];
        argv.extend(crate::args::split_args(&launch.arguments));
        spawn(&argv, folder(launch))
    }

    fn spawn(argv: &[String], dir: Option<&Path>) -> io::Result<()> {
        let (program, args) = argv.split_first().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let runner = crate::nixos::runner(&crate::probe::SystemProbe, None, program);
        let mut cmd = Command::new(runner.as_ref().unwrap_or(program));
        cmd.args(runner.as_ref().map(|_| program)).args(args);
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        if flatpak::active() {
            // The host starts it, with its session's own environment, and it outlives Heronite.
            cmd = flatpak::host_detached(cmd);
        } else {
            // Without what an AppImage or a Steam runtime set for Heronite itself.
            cmd.env_clear().envs(crate::steam::desktop_protocol_env(std::env::vars()));
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = heronite_platform::process::detach(&mut cmd).spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_program_is_an_error_and_nothing_to_open_is_too() {
        let missing = if cfg!(windows) { r"C:\no\such\tool.exe" } else { "/no/such/tool" };
        assert!(open(&Launch { target: missing.into(), ..Default::default() }).is_err());
        assert!(open(&Launch::default()).is_err());
    }

    #[test]
    fn a_tool_starts_in_the_users_folder_else_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("own");
        std::fs::create_dir(&own).unwrap();
        let target = own.join("tool.exe").to_string_lossy().into_owned();
        let mut launch = Launch { target, ..Default::default() };
        assert_eq!(folder(&launch), Some(own.as_path()));
        launch.working_dir = Some(dir.path().to_string_lossy().into_owned());
        assert_eq!(folder(&launch), Some(dir.path()));
        assert_eq!(folder(&Launch { target: "obs".into(), ..Default::default() }), None, "a command on PATH");
    }

    #[cfg(unix)]
    #[test]
    fn a_picked_script_runs_with_its_arguments_even_when_not_marked_as_a_program() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("tool.sh");
        std::fs::write(&script, "#!/bin/sh\necho \"$1|$PWD\" > \"$2.tmp\" && mv \"$2.tmp\" \"$2\"\n").unwrap();
        let out = dir.path().join("out");
        let launch = Launch {
            target: script.to_string_lossy().into_owned(),
            arguments: format!("'two words' {}", out.display()),
            ..Default::default()
        };
        open(&launch).unwrap();
        for _ in 0..200 {
            if out.is_file() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.starts_with("two words|"), "{text}");
        assert!(text.trim().ends_with(dir.path().file_name().unwrap().to_str().unwrap()), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_menu_entry_runs_the_command_it_has_now() {
        let dir = tempfile::tempdir().unwrap();
        let (entry, out) = (dir.path().join("tool.desktop"), dir.path().join("out"));
        let text = format!("[Desktop Entry]\nType=Application\nName=Tool\nExec=touch {} %U\n", out.display());
        std::fs::write(&entry, text).unwrap();
        let launch = Launch { target: "/old/path".into(), entry: Some(entry.to_string_lossy().into_owned()), ..Default::default() };
        open(&launch).unwrap();
        for _ in 0..200 {
            if out.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("the entry's command did not run");
    }
}
