use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::game_config;
use crate::install_origins::canonicalize_prefix;
use crate::json_store;
use crate::library::CollectionGame;
use crate::paths::DataPaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingReason {
    FolderGone,
    Incomplete,
    /// Sideload executable or command target is gone (or broken symlink).
    ExecutableGone,
    /// All configured ROM files for an emulated game are gone.
    RomGone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallPresence {
    Present,
    /// Storage volume is not mounted or returned an I/O error.
    StorageUnavailable {
        mount_hint: Option<PathBuf>,
    },
    Missing(MissingReason),
}

impl InstallPresence {
    pub fn is_present(&self) -> bool {
        matches!(self, InstallPresence::Present)
    }

    pub fn is_storage_unavailable(&self) -> bool {
        matches!(self, InstallPresence::StorageUnavailable { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountPoint {
    pub point: PathBuf,
    pub fs: String,
    pub source: String,
}

#[derive(Debug, Clone, Default)]
pub struct Mounts {
    entries: Vec<MountPoint>,
}

#[cfg_attr(windows, allow(dead_code))]
const PSEUDO_FS: &[&str] = &[
    "proc",
    "sysfs",
    "tmpfs",
    "devtmpfs",
    "devpts",
    "cgroup",
    "cgroup2",
    "mqueue",
    "debugfs",
    "tracefs",
    "securityfs",
    "pstore",
    "efivarfs",
    "bpf",
    "configfs",
    "fusectl",
    "autofs",
    "binfmt_misc",
    "ramfs",
    "nsfs",
    "squashfs",
];

impl Mounts {
    pub fn current() -> Self {
        #[cfg(windows)]
        {
            let entries = heronite_platform::disks::volumes()
                .into_iter()
                .flat_map(|v| {
                    let fs = v.fs;
                    let source = v.id;
                    v.mount_points.into_iter().map(move |point| MountPoint { point, fs: fs.clone(), source: source.clone() })
                })
                .collect();
            Self { entries }
        }
        #[cfg(not(windows))]
        {
            let entries = std::fs::read_to_string("/proc/self/mountinfo").map(|t| parse_mountinfo(&t)).unwrap_or_default();
            Self { entries }
        }
    }

    pub fn from_entries(entries: Vec<MountPoint>) -> Self {
        Self { entries }
    }

    pub fn mount_of(&self, path: &Path) -> Option<&MountPoint> {
        let norm = canonicalize_prefix(path);
        self.entries.iter().filter(|m| path_starts_with(&norm, &m.point)).max_by_key(|m| m.point.as_os_str().len())
    }

    pub fn is_mounted(&self, point: &Path) -> bool {
        let norm = canonicalize_prefix(point);
        self.entries.iter().any(|m| same_mount_path(&m.point, &norm))
    }

    /// Whether `path` looks like it belongs to an unmounted volume (by drive
    /// letter / UNC on Windows, or known external mount prefixes on Linux, or
    /// a previously remembered non-root mount point).
    pub fn unmounted_hint(&self, path: &Path, remembered: Option<&RememberedMount>) -> Option<PathBuf> {
        if let Some(rem) = remembered {
            let rem_point = PathBuf::from(&rem.mount_point);
            if !is_root_mount(&rem_point) {
                if !self.is_mounted(&rem_point) {
                    return Some(rem_point);
                }
                // Still mounted at the same path, check if it now resolves to a
                // different mount (e.g., empty stub dir on `/`).
                if let Some(cur) = self.mount_of(path) {
                    if !same_mount_path(&cur.point, &rem_point) {
                        return Some(rem_point);
                    }
                }
            }
        }
        if cfg!(windows) {
            return windows_unmounted_hint(path, self);
        }
        linux_unmounted_hint(path, self)
    }
}

/// Last known mount point of a game's install path, cached locally in
/// `local_library/install-mounts.json` so even custom mount paths (like
/// `/home/user/GamesHDD`) are recognized as unmounted when disconnected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberedMount {
    pub mount_point: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MountCacheFile {
    #[serde(default)]
    mounts: BTreeMap<String, RememberedMount>,
}

#[derive(Debug, Clone, Default)]
pub struct MountCache {
    mounts: BTreeMap<String, RememberedMount>,
    dirty: bool,
}

impl MountCache {
    pub fn load(paths: &DataPaths) -> Self {
        let mounts = json_store::read::<MountCacheFile>(&paths.install_mounts()).map(|f| f.mounts).unwrap_or_default();
        Self { mounts, dirty: false }
    }

    pub fn get(&self, key: &str) -> Option<&RememberedMount> {
        self.mounts.get(key)
    }

    pub fn observe(&mut self, key: &str, path: &Path, mounts: &Mounts) {
        let Some(m) = mounts.mount_of(path) else { return };
        let next = RememberedMount { mount_point: m.point.to_string_lossy().into_owned(), source: m.source.clone() };
        if self.mounts.get(key) != Some(&next) {
            self.mounts.insert(key.to_string(), next);
            self.dirty = true;
        }
    }

    pub fn save(&mut self, paths: &DataPaths) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let data = self.mounts.clone();
        if let Err(err) = json_store::update_if_changed::<MountCacheFile, _>(&paths.install_mounts(), |file| {
            file.mounts = data;
            Ok(())
        }) {
            log::warn!("saving install mount cache: {err:#}");
        }
    }
}

pub fn check_path(path: &Path, remembered: Option<&RememberedMount>, mounts: &Mounts, not_found_reason: MissingReason) -> InstallPresence {
    match std::fs::metadata(path) {
        Ok(_) => InstallPresence::Present,
        Err(err) if err.kind() != ErrorKind::NotFound => {
            if let Some(hint) = mounts.unmounted_hint(path, remembered) {
                InstallPresence::StorageUnavailable { mount_hint: Some(hint) }
            } else {
                // Permission denied (e.g. protected WindowsApps or restricted parent)
                // or similar non-NotFound errors must not falsely block Play.
                InstallPresence::Present
            }
        }
        Err(_) => {
            if let Some(hint) = mounts.unmounted_hint(path, remembered) {
                InstallPresence::StorageUnavailable { mount_hint: Some(hint) }
            } else {
                InstallPresence::Missing(not_found_reason)
            }
        }
    }
}

pub fn is_path_storage_unavailable(path: &Path, remembered: Option<&RememberedMount>, mounts: &Mounts) -> bool {
    check_path(path, remembered, mounts, MissingReason::FolderGone).is_storage_unavailable()
}

pub fn check_game_presence(
    paths: &DataPaths,
    game: &CollectionGame,
    home: &str,
    mounts: &Mounts,
    cache: &mut MountCache,
) -> InstallPresence {
    if !game.installed {
        return InstallPresence::Present;
    }
    // Steam copy of a non-Steam entry is managed by Steam, not this store's folder.
    if game.via_steam {
        return InstallPresence::Present;
    }
    match game.runner.as_str() {
        "gog" => check_store(paths, game, home, mounts, cache, gog_complete),
        "legendary" => check_store(paths, game, home, mounts, cache, epic_complete),
        "nile" => check_store(paths, game, home, mounts, cache, |_, dir| dir.join("fuel.json").is_file()),
        // butler cannot verify the files, so an itch.io game is never `Incomplete`.
        "itch" => store_folder(game, mounts, cache).err().unwrap_or(InstallPresence::Present),
        "sideload" => check_sideload(paths, game, home, mounts, cache),
        _ => InstallPresence::Present,
    }
}

/// The game's `targetExe`, set by the user, overrides the store's launch markers.
fn target_exe_exists(paths: &DataPaths, app_name: &str, home: &str) -> bool {
    let settings = game_config::load_game(paths, app_name, home);
    settings.get("targetExe").and_then(Value::as_str).map(str::trim).is_some_and(|exe| !exe.is_empty() && Path::new(exe).exists())
}

fn install_path(game: &CollectionGame) -> Option<&Path> {
    game.game.install.install_path.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(Path::new)
}

/// [`check_path`] for `game`, remembering the path's mount while it is there.
fn check_observed(game: &CollectionGame, path: &Path, mounts: &Mounts, cache: &mut MountCache, gone: MissingReason) -> InstallPresence {
    let presence = check_path(path, cache.get(&game.key), mounts, gone);
    if presence.is_present() {
        cache.observe(&game.key, path, mounts);
    }
    presence
}

/// The game's install folder when it is there; `Err` with the answer when it
/// is not (or the store recorded none).
fn store_folder<'a>(game: &'a CollectionGame, mounts: &Mounts, cache: &mut MountCache) -> Result<&'a Path, InstallPresence> {
    let dir = install_path(game).ok_or(InstallPresence::Present)?;
    let presence = check_path(dir, cache.get(&game.key), mounts, MissingReason::FolderGone);
    if !presence.is_present() {
        return Err(presence);
    }
    if !dir.is_dir() {
        return Err(InstallPresence::Missing(MissingReason::FolderGone));
    }
    cache.observe(&game.key, dir, mounts);
    Ok(dir)
}

/// `complete` says whether the store's launch markers are in the folder.
fn check_store(
    paths: &DataPaths,
    game: &CollectionGame,
    home: &str,
    mounts: &Mounts,
    cache: &mut MountCache,
    complete: fn(&CollectionGame, &Path) -> bool,
) -> InstallPresence {
    match store_folder(game, mounts, cache) {
        Err(presence) => presence,
        Ok(dir) if target_exe_exists(paths, &game.app_name, home) || complete(game, dir) => InstallPresence::Present,
        Ok(_) => InstallPresence::Missing(MissingReason::Incomplete),
    }
}

fn gog_complete(game: &CollectionGame, dir: &Path) -> bool {
    let info = dir.join(format!("goggame-{}.info", game.app_name));
    let is_linux = game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("linux"));
    info.is_file() || (is_linux && (dir.join("start.sh").is_file() || dir.join("gameinfo").is_file()))
}

/// Third-party managed Epic games (EA app / Ubisoft Connect) live inside
/// their own client prefix and have no legendary `install_path`: they do not
/// get here.
fn epic_complete(game: &CollectionGame, dir: &Path) -> bool {
    match game.game.install.executable.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(exe) => exists_relative_ci(dir, exe),
        // No executable recorded: at least require the folder not to be empty.
        None => dir_has_entries(dir),
    }
}

fn check_sideload(_paths: &DataPaths, game: &CollectionGame, _home: &str, mounts: &Mounts, cache: &mut MountCache) -> InstallPresence {
    if game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser")) {
        return InstallPresence::Present;
    }
    let kind = game.launch_kind.as_deref().unwrap_or("");
    match kind {
        "steam-uri" => {
            // Steam presence is refreshed via manifests; if the game has a
            // cached folder we only surface `StorageUnavailable` when offline.
            install_path(game)
                .map(|p| check_observed(game, p, mounts, cache, MissingReason::FolderGone))
                .filter(InstallPresence::is_storage_unavailable)
                .unwrap_or(InstallPresence::Present)
        }
        crate::launchers::LAUNCH_KIND | crate::clients::LAUNCH_KIND | crate::xbox::LAUNCH_KIND => {
            install_path(game).map_or(InstallPresence::Present, |p| check_observed(game, p, mounts, cache, MissingReason::FolderGone))
        }
        "emulator" => check_emulator(game, mounts, cache),
        crate::software::LAUNCH_KIND => InstallPresence::Present,
        _ => {
            if let Some((_, folder)) = crate::sideload::command_of(&game.game) {
                return check_observed(game, Path::new(folder), mounts, cache, MissingReason::FolderGone);
            }
            let exe = game
                .meta
                .as_deref()
                .and_then(|m| m.remapped_executable.as_deref())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| game.game.install.executable.as_deref().filter(|s| !s.trim().is_empty()));
            let Some(exe) = exe else {
                return InstallPresence::Present;
            };
            let p = Path::new(exe);
            // Ignore cross-platform Windows paths on Unix (e.g. Playnite import).
            if !p.is_absolute() {
                return InstallPresence::Present;
            }
            check_observed(game, p, mounts, cache, MissingReason::ExecutableGone)
        }
    }
}

fn check_emulator(game: &CollectionGame, mounts: &Mounts, cache: &mut MountCache) -> InstallPresence {
    let Some(meta) = game.meta.as_deref() else {
        return InstallPresence::Present;
    };
    if let Some(roms) = meta.roms.as_ref().filter(|r| !r.is_empty()) {
        let mut saw_offline = None;
        for rom in roms {
            let p = Path::new(&rom.path);
            if !p.is_absolute() {
                continue;
            }
            match check_path(p, cache.get(&game.key), mounts, MissingReason::RomGone) {
                InstallPresence::Present => {
                    cache.observe(&game.key, p, mounts);
                    return InstallPresence::Present;
                }
                InstallPresence::StorageUnavailable { mount_hint } => {
                    saw_offline.get_or_insert(mount_hint);
                }
                InstallPresence::Missing(_) => {}
            }
        }
        if let Some(hint) = saw_offline {
            return InstallPresence::StorageUnavailable { mount_hint: hint };
        }
        return InstallPresence::Missing(MissingReason::RomGone);
    }
    InstallPresence::Present
}

pub fn exists_relative_ci(base: &Path, rel: &str) -> bool {
    let cleaned = rel.replace('\\', "/");
    let direct = base.join(&cleaned);
    if direct.exists() {
        return true;
    }
    let mut dir = base.to_path_buf();
    for part in cleaned.split('/').filter(|p| !p.is_empty() && *p != ".") {
        let exact = dir.join(part);
        if exact.exists() {
            dir = exact;
            continue;
        }
        let found = std::fs::read_dir(&dir)
            .ok()
            .and_then(|rd| rd.flatten().map(|e| e.file_name()).find(|n| n.to_string_lossy().eq_ignore_ascii_case(part)));
        match found {
            Some(name) => dir.push(name),
            None => return false,
        }
    }
    dir.exists()
}

fn dir_has_entries(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut rd| rd.next().is_some())
}

fn is_root_mount(p: &Path) -> bool {
    p == Path::new("/")
}

fn path_starts_with(path: &Path, prefix: &Path) -> bool {
    if cfg!(windows) {
        let a = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let b = prefix.to_string_lossy().replace('/', "\\").to_lowercase();
        let b_trim = b.trim_end_matches('\\');
        if b_trim.is_empty() {
            return false;
        }
        a == b_trim || a.starts_with(&format!("{b_trim}\\"))
    } else {
        path.starts_with(prefix)
    }
}

fn same_mount_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
        norm(a) == norm(b)
    } else {
        canonicalize_prefix(a) == canonicalize_prefix(b)
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn linux_unmounted_hint(path: &Path, mounts: &Mounts) -> Option<PathBuf> {
    let norm = canonicalize_prefix(path);
    let candidate = linux_external_mount_candidate(&norm)?;
    if mounts.is_mounted(&candidate) {
        return None;
    }
    // If the candidate directory does not exist, or exists only as an empty stub
    // directory on another filesystem, the external drive is unmounted.
    if !candidate.exists() || !dir_has_entries(&candidate) {
        return Some(candidate);
    }
    None
}

fn linux_external_mount_candidate(path: &Path) -> Option<PathBuf> {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    match parts.as_slice() {
        ["run", "media", user, vol, ..] => Some(PathBuf::from(format!("/run/media/{user}/{vol}"))),
        ["var", "mnt", vol, ..] => Some(PathBuf::from(format!("/var/mnt/{vol}"))),
        ["mnt", vol, ..] => Some(PathBuf::from(format!("/mnt/{vol}"))),
        ["media", a, b, ..] => {
            // `/media/<user>/<vol>` (udisks2) vs `/media/<vol>` (fstab).
            let two = PathBuf::from(format!("/media/{a}/{b}"));
            let one = PathBuf::from(format!("/media/{a}"));
            if one.is_dir() && !two.exists() {
                Some(two)
            } else {
                Some(one)
            }
        }
        _ => None,
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn windows_unmounted_hint(path: &Path, mounts: &Mounts) -> Option<PathBuf> {
    let s = path.to_string_lossy();
    // UNC network share (`\\server\share\...`): if the share root doesn't exist, offline.
    if let Some(rest) = s.strip_prefix(r"\\") {
        let mut parts = rest.split('\\').filter(|p| !p.is_empty());
        if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
            let root = PathBuf::from(format!(r"\\{server}\{share}"));
            if !root.exists() {
                return Some(root);
            }
        }
        return None;
    }
    // Drive letter (`D:\...`): if the drive root is absent, the drive is disconnected.
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let root = PathBuf::from(format!("{}:\\", bytes[0] as char));
        if !mounts.is_mounted(&root) && !root.exists() {
            return Some(root);
        }
    }
    None
}

#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn parse_mountinfo(text: &str) -> Vec<MountPoint> {
    text.lines()
        .filter_map(|line| {
            let (left, right) = line.split_once(" - ")?;
            let point = left.split(' ').nth(4)?;
            let mut right = right.split(' ');
            let fs = right.next()?;
            let source = right.next()?;
            if PSEUDO_FS.contains(&fs) {
                return None;
            }
            Some(MountPoint { point: unescape_mountinfo(point), fs: fs.to_string(), source: source.to_string() })
        })
        .collect()
}

/// Unescapes mountinfo's octal escapes, keeping raw bytes so non-ASCII volume labels match.
#[cfg_attr(windows, allow(dead_code))]
fn unescape_mountinfo(s: &str) -> PathBuf {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() {
            if let Some(oct) = std::str::from_utf8(&b[i + 1..i + 4]).ok().and_then(|o| u8::from_str_radix(o, 8).ok()) {
                out.push(oct);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(out))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&out).into_owned())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn parses_mountinfo_and_unescapes_spaces_and_utf8() {
        let sample = "\
36 1 259:2 / / rw,noatime - ext4 /dev/nvme0n1p2 rw\n\
55 36 0:20 / /proc rw - proc proc rw\n\
77 36 8:17 / /run/media/rafa/My\\040SSD rw - btrfs /dev/sdb1 rw\n\
78 36 8:33 / /run/media/rafa/Jogos\\040Ação rw - ext4 /dev/sdc1 rw\n";
        let mounts = Mounts::from_entries(parse_mountinfo(sample));
        assert!(mounts.is_mounted(Path::new("/")));
        assert!(mounts.is_mounted(Path::new("/run/media/rafa/My SSD")));
        assert!(mounts.is_mounted(Path::new("/run/media/rafa/Jogos Ação")));
        assert!(!mounts.is_mounted(Path::new("/proc")));
        assert_eq!(
            mounts.mount_of(Path::new("/run/media/rafa/My SSD/Games/Witcher")).map(|m| m.point.as_path()),
            Some(Path::new("/run/media/rafa/My SSD"))
        );
        assert_eq!(
            mounts.mount_of(Path::new("/run/media/rafa/Jogos Ação/Control")).map(|m| m.point.as_path()),
            Some(Path::new("/run/media/rafa/Jogos Ação"))
        );
    }

    #[test]
    fn non_not_found_error_on_mounted_volume_is_not_storage_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("regular-file");
        std::fs::write(&file, "x").unwrap();
        let bogus_child = file.join("child");
        let mounts = Mounts::from_entries(vec![MountPoint { point: PathBuf::from("/"), fs: "ext4".into(), source: "/dev/root".into() }]);
        assert_eq!(check_path(&bogus_child, None, &mounts, MissingReason::FolderGone), InstallPresence::Present);
    }

    #[test]
    fn distinguishes_unmounted_external_drive_from_deleted_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mounts =
            Mounts::from_entries(vec![MountPoint { point: PathBuf::from("/"), fs: "ext4".into(), source: "/dev/nvme0n1p2".into() }]);

        let on_sd = Path::new("/run/media/rafa/SDCard/Games/Witcher 3");
        assert_eq!(
            check_path(on_sd, None, &mounts, MissingReason::FolderGone),
            InstallPresence::StorageUnavailable { mount_hint: Some(PathBuf::from("/run/media/rafa/SDCard")) }
        );

        let custom = dir.path().join("GamesHDD/Control");
        let remembered =
            RememberedMount { mount_point: dir.path().join("GamesHDD").to_string_lossy().into_owned(), source: "/dev/sdb1".into() };
        assert_eq!(
            check_path(&custom, Some(&remembered), &mounts, MissingReason::FolderGone),
            InstallPresence::StorageUnavailable { mount_hint: Some(dir.path().join("GamesHDD")) }
        );

        let local_gone = dir.path().join("Games/Deleted");
        assert_eq!(check_path(&local_gone, None, &mounts, MissingReason::FolderGone), InstallPresence::Missing(MissingReason::FolderGone));
    }
}
