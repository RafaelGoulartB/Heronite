use std::path::PathBuf;

use heronite_platform::process as os;

use super::command::Arguments;
use super::index::{Hit, Index};
use crate::procs::{Procs, SystemProcs};

pub(super) fn scan(index: &Index, mut found: impl FnMut((u32, u64), Hit)) {
    let me = std::process::id();
    let Some(session) = os::session_id(me) else { return };
    let packages = index.has_packages();
    for entry in os::snapshot() {
        let pid = entry.pid;
        if pid <= 4 || pid == me || os::session_id(pid) != Some(session) {
            continue;
        }
        let Some(ticks) = SystemProcs.start_ticks(pid) else { continue };
        let package = packages.then(|| os::package_application(pid)).flatten();
        let program = os::exe_path(pid).unwrap_or_default();
        if program.as_os_str().is_empty() && package.is_none() {
            continue;
        }
        let name = entry.name.to_ascii_lowercase();
        let line = std::cell::OnceCell::new();
        let command = || line.get_or_init(|| os::command_line(pid).unwrap_or_default());
        let script = if index.scripts
            && matches!(
                name.as_str(),
                "cmd.exe"
                    | "powershell.exe"
                    | "pwsh.exe"
                    | "wscript.exe"
                    | "cscript.exe"
                    | "java.exe"
                    | "javaw.exe"
                    | "python.exe"
                    | "pythonw.exe"
                    | "node.exe"
            ) {
            script(command())
        } else {
            None
        };
        let identify = |path: &std::path::Path| {
            index.identify(path, package.as_deref(), || {
                Arguments::new(command().get(1..).unwrap_or_default(), |arg| Some(PathBuf::from(arg)))
            })
        };
        if let Some(hit) = script.as_deref().and_then(identify).or_else(|| identify(&program)) {
            if SystemProcs.start_ticks(pid) == Some(ticks) {
                found((pid, ticks), hit);
            }
        }
    }
}

// Only the script the interpreter runs. A directory, an inline command and a path that merely
// occurs in another script's arguments are insufficient.
fn script(args: &[String]) -> Option<PathBuf> {
    for arg in args.iter().skip(1) {
        if matches!(
            arg.to_ascii_lowercase().as_str(),
            "-c" | "-command" | "-encodedcommand" | "-e" | "-m" | "/k" | "-cp" | "-classpath" | "--class-path"
        ) {
            return None;
        }
        if arg.starts_with(['/', '-']) {
            continue;
        }
        let path = PathBuf::from(arg.trim_matches('"'));
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        return (path.is_absolute() && matches!(ext.as_str(), "cmd" | "bat" | "ps1" | "js" | "vbs" | "py" | "pyw" | "jar")).then_some(path);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_identified_by_the_absolute_path_the_interpreter_runs() {
        let run = |args: &[&str]| script(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        let file = r"C:\Games\My Game\play.bat";
        assert_eq!(run(&["cmd.exe", "/D", "/C", file]), Some(file.into()));
        assert_eq!(run(&["python.exe", "-c", file]), None);
        assert_eq!(run(&["javaw.exe", "-jar", "game.jar", file]), None);
        assert_eq!(run(&["pwsh.exe", "-Command", file]), None);
        assert_eq!(run(&["cmd.exe", "/c", "echo", file]), None);
    }
}
