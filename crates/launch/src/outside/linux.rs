use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::command::Arguments;
use super::index::{Hit, Index};
use crate::procs::{is_interpreter, Procs, SystemProcs, WINE_SERVICES};

pub(super) fn scan(index: &Index, mut found: impl FnMut((u32, u64), Hit)) {
    let Ok(dir) = fs::read_dir("/proc") else { return };
    let me = std::process::id();
    // SAFETY: geteuid has no preconditions and cannot fail.
    let user = unsafe { libc::geteuid() };
    for entry in dir.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if pid <= 1 || pid == me || !entry.metadata().is_ok_and(|m| m.uid() == user) {
            continue;
        }
        let Some(ticks) = SystemProcs.start_ticks(pid) else { continue };
        let Ok(exe) = fs::read_link(entry.path().join("exe")) else { continue };
        if let Some(hit) = identify(index, pid, &exe) {
            if SystemProcs.start_ticks(pid) == Some(ticks) {
                found((pid, ticks), hit);
            }
        }
    }
}

// Snap exports a symlink to the shared snap command. The process itself runs in
// /snap/<instance>/<revision>, so an update doesn't invalidate the entry.
fn snap_package(exe: &Path) -> Option<String> {
    let root = exe.strip_prefix("/snap").or_else(|_| exe.strip_prefix("/var/lib/snapd/snap")).ok()?;
    let mut dirs = root.iter();
    let name = dirs.next()?.to_str()?;
    let revision = dirs.next()?.to_str()?;
    revision.strip_prefix('x').unwrap_or(revision).parse::<u64>().ok()?;
    super::command::snap_id(name)
}

fn identify(index: &Index, pid: u32, exe: &Path) -> Option<Hit> {
    let name = exe.file_name()?.to_str()?;
    let cwd = || fs::read_link(format!("/proc/{pid}/cwd")).ok();
    let mut prefix = None;
    let mut package = None;
    let args = std::cell::OnceCell::new();
    let wine = |name: &str| matches!(name, "wine" | "wine64" | "wine-preloader" | "wine64-preloader");
    if index.has_packages() {
        package = if exe.starts_with("/app") || exe.to_string_lossy().contains("/flatpak/") {
            SystemProcs.env_var(pid, "FLATPAK_ID")
        } else {
            snap_package(exe)
        };
    }
    let program = if wine(name) {
        let words = args.get_or_init(|| arguments(pid));
        let first = words.first()?;
        let win = if wine(first.rsplit('/').next()?) { words.get(1)? } else { first }.trim_matches('"');
        let file = win.rsplit(['/', '\\']).next()?.to_lowercase();
        if WINE_SERVICES.contains(&file.as_str()) {
            return None;
        }
        prefix = SystemProcs
            .env_var(pid, "WINEPREFIX")
            .map(PathBuf::from)
            .or_else(|| SystemProcs.env_var(pid, "HOME").map(|home| PathBuf::from(home).join(".wine")))
            .filter(|path| path.is_absolute())
            .map(|path| heronite_data::clients::wine_prefix(&path));
        let file = if win.contains(['/', '\\']) { local(win, prefix.as_deref(), cwd().as_deref())? } else { wine_in_dir(&cwd()?, win)? };
        // An imported game's install path may be the whole prefix. Its Windows
        // utilities (winecfg, regedit, .NET maintenance, etc.) can run on their own.
        if prefix.as_deref().is_some_and(|dir| in_windows(&file, dir)) {
            return None;
        }
        file
    } else if index.scripts && is_interpreter(name) {
        let words = args.get_or_init(|| arguments(pid));
        script(words).and_then(|s| local(s, None, cwd().as_deref())).unwrap_or_else(|| exe.to_path_buf())
    } else {
        exe.to_path_buf()
    };
    // AppRun can start a bundled interpreter, or pass a script to the system's interpreter.
    let program = if exe.to_string_lossy().contains("/.mount_") || program.to_string_lossy().contains("/.mount_") {
        SystemProcs.env_var(pid, "APPIMAGE").map(PathBuf::from).unwrap_or(program)
    } else {
        program
    };
    let command = || {
        let cwd = cwd();
        let words = args.get_or_init(|| arguments(pid));
        Arguments::new(words.get(1..).unwrap_or_default(), |a| local(a, prefix.as_deref(), cwd.as_deref()))
    };
    let hit = index.identify(&program, package.as_deref(), command);
    if hit.is_none() && program != exe && is_interpreter(name) {
        // The game's bundled runtime can itself be the only visible program.
        index.identify(exe, package.as_deref(), command)
    } else {
        hit
    }
}

// Proton can start a system tool (e.g. winecfg.exe) by name with the game's
// working directory. Only trust a file actually there. Wine's cmd /c can leave
// the .exe extension off argv[0] even when it ran Game.exe.
fn wine_in_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.starts_with('-') {
        return None;
    }
    let mut path = heronite_platform::winpath::join_ci(dir, name);
    if !name.contains('.') && !path.is_file() {
        path = heronite_platform::winpath::join_ci(dir, &format!("{name}.exe"));
    }
    path.is_file().then(|| fs::canonicalize(&path).unwrap_or(path))
}

fn in_windows(path: &Path, prefix: &Path) -> bool {
    path.strip_prefix(prefix.join("drive_c")).ok().and_then(|p| p.iter().next()).is_some_and(|dir| dir.eq_ignore_ascii_case("windows"))
}

fn arguments(pid: u32) -> Vec<String> {
    // Only for Wine, scripts or games identified by arguments. Never log or save command lines.
    let mut buf = Vec::new();
    let Ok(file) = fs::File::open(format!("/proc/{pid}/cmdline")) else { return Vec::new() };
    let _ = file.take(128 * 1024).read_to_end(&mut buf);
    buf.split(|b| *b == 0).map(|s| String::from_utf8_lossy(s).into_owned()).collect()
}

fn script(words: &[String]) -> Option<&str> {
    for word in words.iter().skip(1) {
        if matches!(word.as_str(), "-c" | "-m" | "-e" | "-" | "-cp" | "-classpath" | "--class-path") {
            return None;
        }
        if !word.starts_with('-') {
            return Some(word);
        }
    }
    None
}

/// Wine reports a DOS path. Map it in this process's prefix, including custom drive links,
/// without ever matching a filename alone across prefixes.
fn local(word: &str, prefix: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    let word = word.trim_matches('"');
    let word = word.strip_prefix(r"\\?\").or_else(|| word.strip_prefix(r"\??\")).unwrap_or(word);
    if word.is_empty() || word.starts_with('-') {
        return None;
    }
    if word.starts_with('/') {
        return Some(PathBuf::from(word));
    }
    if let [drive, b':', b'\\' | b'/', ..] = word.as_bytes() {
        if let Some(prefix) = prefix {
            return heronite_platform::winpath::to_unix(prefix, word);
        }
        return drive.eq_ignore_ascii_case(&b'z').then(|| PathBuf::from(word[2..].replace('\\', "/")));
    }
    let path = cwd?.join(word.replace('\\', "/"));
    Some(fs::canonicalize(&path).unwrap_or(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_identity_follows_updates_but_skips_launchers() {
        for path in ["/snap/puzzle/42/bin/run", "/var/lib/snapd/snap/puzzle/x123/game"] {
            assert_eq!(snap_package(Path::new(path)).as_deref(), Some("snap:puzzle"));
        }
        for path in ["/snap/bin/puzzle", "/snap/steam/23/bin/game", "/opt/puzzle/42/bin/run"] {
            assert!(snap_package(Path::new(path)).is_none());
        }
    }

    #[test]
    fn wine_cmd_can_omit_the_extension_of_a_local_program() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game.exe");
        fs::write(&game, "").unwrap();
        assert_eq!(wine_in_dir(dir.path(), "game"), Some(game));
        assert!(wine_in_dir(dir.path(), "winecfg").is_none());
        assert!(wine_in_dir(dir.path(), "game.bat").is_none());
    }

    #[test]
    fn wine_uses_the_process_drive_links_and_the_case_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let game = dir.path().join("Games/Two Words/Game.exe");
        fs::create_dir_all(game.parent().unwrap()).unwrap();
        fs::write(&game, "").unwrap();
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("Games"), prefix.join("dosdevices/d:")).unwrap();
        assert_eq!(local(r"D:\two words\GAME.EXE", Some(&prefix), None), Some(game.clone()));
        assert_eq!(local(r"\\?\D:\Two Words\Game.exe", Some(&prefix), None), Some(game));
        assert_eq!(local(r"C:\MyGame\game.exe", Some(&prefix), None), Some(prefix.join("drive_c/MyGame/game.exe")));
        assert_eq!(local(r"Z:\home\user\game.exe", None, None), Some(PathBuf::from("/home/user/game.exe")));
        assert_eq!(local(r"D:\two words\Game.exe", None, None), None);
        assert_eq!(local("Game.exe", None, None), None);
        let system = |win| in_windows(&local(win, Some(&prefix), None).unwrap(), &prefix);
        assert!(system(r"C:\Windows\system32\winecfg.exe"));
        assert!(system(r"C:\windows\Microsoft.NET\Framework\mscorsvw.exe"));
        assert!(!system(r"C:\Games\Windows\Game.exe"));
        assert!(!system(r"C:\Windows Games\Game.exe"));
    }

    #[test]
    fn a_file_is_a_script_only_when_passed_to_the_interpreter_as_one() {
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(script(&args("bash -- game.sh")), Some("game.sh"));
        assert_eq!(script(&args("java -jar game.jar")), Some("game.jar"));
        for line in ["bash -c game.sh", "python3 -m game", "node -e game.js"] {
            assert!(script(&args(line)).is_none());
        }
    }
}
