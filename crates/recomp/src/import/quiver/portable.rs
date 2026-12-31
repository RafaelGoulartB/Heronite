//! Copies of Quiver that keep their library beside the program, wherever the player put them: the
//! Windows zip of Quiver 4 (`portable.txt` and `data`) and every Quiver 3 of Windows. No setting says
//! where that is, but both leave their folder's path elsewhere when they run.

use std::path::{Path, PathBuf};

/// What Windows runs for a `quiverlauncher://` link. A portable Quiver 4 registers itself for them
/// when no other copy has.
pub fn link_command() -> Option<String> {
    #[cfg(windows)]
    {
        use heronite_platform::registry::{string, Hive};
        string(Hive::CurrentUser, r"Software\Classes\quiverlauncher\shell\open\command", "")
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The folder of the portable copy whose library is `data`.
pub fn root(data: &Path) -> Option<&Path> {
    data.parent().filter(|root| data.ends_with("data") && root.join("portable.txt").exists())
}

/// The library folders of the copies that `link` ([`link_command`]) and `log`, what Quiver 3's
/// updater wrote, tell of. Those of Quiver 4 come first.
pub fn libraries(link: Option<&str>, log: &str) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for folder in link.and_then(program_folder).into_iter().chain(ran_from(log)) {
        if !roots.contains(&folder) {
            roots.push(folder);
        }
    }
    let new = roots.iter().map(|r| r.join("data")).filter(|data| root(data).is_some());
    new.chain(roots.iter().cloned()).collect()
}

/// The folder of the program a registered command starts.
fn program_folder(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => command.split(' ').next()?,
    };
    Some(program[..=program.rfind(['\\', '/'])?].into())
}

/// The folders in the log of Velopack, Quiver 3's updater, latest first. At each start it writes
/// `... using packages directory: E:\QuiverLauncher\packages`.
fn ran_from(log: &str) -> impl Iterator<Item = PathBuf> + '_ {
    let packages = log.lines().rev().filter_map(|line| line.split_once("packages directory: "));
    let folders = packages.filter_map(|(_, path)| path.trim().strip_suffix("packages"));
    folders.filter(|folder| folder.ends_with(['\\', '/'])).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_read_from_the_link_and_the_log() {
        let folder = |command| program_folder(command).map(|f| f.to_string_lossy().into_owned());
        let custom = r"E:\Program Files\QuiverLauncher\";
        assert_eq!(folder(r#""E:\Program Files\QuiverLauncher\QuiverLauncher.exe" "%1""#).as_deref(), Some(custom));
        assert_eq!(folder(r#"D:\Quiver\QuiverLauncher.exe "%1""#).as_deref(), Some(r"D:\Quiver\"));
        assert_eq!((folder(""), folder("QuiverLauncher.exe")), (None, None));

        let log = "[lib-csharp:1] [00:10:00] [Information] Root directory is writable, using packages directory: C:\\Old\\packages\r\n\
            [lib-csharp:2] [00:55:01] [Information] Root directory is writable, using packages directory: E:\\Program Files\\QuiverLauncher\\packages\r\n\
            [lib-csharp:2] [00:55:01] [Information] Initialized WindowsVelopackLocator for QuiverLauncher v3.5.1\r\n";
        let from: Vec<_> = ran_from(log).map(|f| f.to_string_lossy().into_owned()).collect();
        assert_eq!(from, [custom, r"C:\Old\"]);
    }
}
