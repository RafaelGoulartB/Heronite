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

/// The library of the portable copy in the folder `root`.
pub fn library(root: &Path) -> Option<PathBuf> {
    Some(root.join("data")).filter(|data| self::root(data).is_some() && data.join("installs.json").is_file())
}

/// The library of the portable copy that opens links, going by `link` ([`link_command`]).
pub fn registered(link: &str) -> Option<PathBuf> {
    let link = link.trim();
    let program = match link.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => link.split(' ').next()?,
    };
    // Windows keeps the command of a copy that is gone.
    library(folder_of(program).filter(|_| Path::new(program).is_file())?)
}

/// The folders Quiver 3 ran from, latest first, by the log of Velopack, its updater. At each start
/// it writes `... Located valid manifest file at: E:\QuiverLauncher\current\sq.version`.
pub fn ran_from(log: &str) -> Vec<PathBuf> {
    let manifests = log.lines().rev().filter_map(|line| line.split_once("Located valid manifest file at: "));
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in manifests.filter_map(|(_, manifest)| folder_of(folder_of(manifest.trim())?.to_str()?)) {
        if !folders.iter().any(|f| f == folder) {
            folders.push(folder.into());
        }
    }
    folders
}

/// The folder `path` is in, with the separator at its end: that of `E:\x` is `E:\`.
fn folder_of(path: &str) -> Option<&Path> {
    let path = path.trim_end_matches(['\\', '/']);
    Some(Path::new(&path[..=path.rfind(['\\', '/'])?]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_read_from_the_log() {
        let log = "[lib-csharp:1] [00:10:00] [Information] WindowsVelopackLocator: Update.exe in parent dir, Located valid manifest file at: C:\\current\\sq.version\r\n\
            [lib-csharp:2] [00:55:01] [Information] WindowsVelopackLocator: Update.exe in parent dir, Located valid manifest file at: E:\\Program Files\\QuiverLauncher\\current\\sq.version\r\n\
            [lib-csharp:2] [00:55:01] [Information] Root directory is not writable, using fallback directory: C:\\Local\\QuiverLauncher\r\n\
            [lib-csharp:3] [00:56:00] [Error] Update.exe in parent dir, but unable to locate a valid manifest file at: D:\\Other\\current\\sq.version\r\n\
            [lib-csharp:4] [01:10:00] [Information] WindowsVelopackLocator: Update.exe in parent dir, Located valid manifest file at: E:\\Program Files\\QuiverLauncher\\current\\sq.version\r\n";
        let from: Vec<_> = ran_from(log).iter().map(|f| f.to_string_lossy().into_owned()).collect();
        assert_eq!(from, [r"E:\Program Files\QuiverLauncher\", r"C:\"]);
    }
}
