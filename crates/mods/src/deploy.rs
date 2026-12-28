//! Mounting the enabled mods over the game's folder with `fuse-overlayfs`,
//! and taking the mount away again (`docs/MODS.md`, "Mounting").

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use heronite_data::temps::write_atomic;
use heronite_i18n::tr;

use crate::deployment::{Planner, Renames};
use crate::fsutil::remove_any;
use crate::paths::{GameDirs, ModsRoot};
use crate::tool;

const MOUNT_WAIT: Duration = Duration::from_secs(5);
const BUSY_RETRY: Duration = Duration::from_millis(250);
const BUSY_FOR: Duration = Duration::from_secs(5);
const FSTYPE_PREFIX: &str = "fuse.fuse-overlayfs";

/// A live overlay over a game folder.
#[derive(Debug)]
pub struct Mount {
    game_dir: PathBuf,
    mods_root: PathBuf,
    layer_dir: PathBuf,
    fusermount: PathBuf,
    done: bool,
}

impl Mount {
    pub fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    /// Unmounts now; whether the folder is free of our mount afterwards.
    pub fn unmount(mut self) -> bool {
        self.release()
    }

    fn release(&mut self) -> bool {
        if self.done {
            return true;
        }
        self.done = true;
        let gone = unmount_dir(&self.fusermount, &self.game_dir);
        if gone {
            record_remove(&self.mods_root, &self.game_dir);
            if let Err(e) = remove_any(&self.layer_dir) {
                log::warn!("mods: could not release {}: {e}", self.layer_dir.display());
            }
        }
        gone
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        self.release();
    }
}

/// Mounts `layers` (mod folders, lowest priority first) over `game_dir`; what
/// the game writes lands in `dirs.overwrite()`.
pub fn mount(overlay_bin: &Path, dirs: &GameDirs, game_dir: &Path, layers: &[PathBuf]) -> Result<Mount, String> {
    mount_planned(overlay_bin, dirs, game_dir, layers, &())
}

pub(crate) fn mount_planned(
    overlay_bin: &Path,
    dirs: &GameDirs,
    game_dir: &Path,
    layers: &[PathBuf],
    planner: &dyn Planner,
) -> Result<Mount, String> {
    let fusermount =
        tool::fusermount().ok_or_else(|| tr!("Heronite needs FUSE (fusermount3) to apply mods. Install the fuse3 package.").to_string())?;
    let mods_root = dirs.root().parent().map(Path::to_path_buf).unwrap_or_else(|| dirs.root().to_path_buf());

    // A mount left by a crash makes the folder unreadable until it is removed.
    if is_overlay_at(game_dir) {
        log::warn!("mods: {} is still mounted from before; unmounting it", game_dir.display());
        if !unmount_dir(&fusermount, game_dir) {
            return Err(tr!("{path} is still mounted from an earlier run and could not be unmounted", path = game_dir.display()));
        }
        record_remove(&mods_root, game_dir);
    }
    let game = game_dir.canonicalize().map_err(|_| tr!("Cannot use {path}: it is not a folder", path = game_dir.display()))?;
    if !game.is_dir() {
        return Err(tr!("Cannot use {path}: it is not a folder", path = game_dir.display()));
    }
    fs::create_dir_all(dirs.root()).map_err(|e| format!("{}: {e}", dirs.root().display()))?;
    check_places(&game, &dirs.root().canonicalize().map_err(|e| e.to_string())?)?;

    let layer_dir = prepare_layers(dirs, &game, layers, planner)?;
    let log_file = dirs.root().join(".mount.log");
    let stderr = fs::File::create(&log_file).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
    let options = options(layers.len());
    log::info!("mods: mounting {} layers over {}", layers.len(), game.display());
    let status = Command::new(overlay_bin)
        .current_dir(&layer_dir)
        .arg("-o")
        .arg(&options)
        .arg(&game)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .status()
        .map_err(|e| tr!("Could not start {program}: {error}", program = overlay_bin.display(), error = e))?;
    let said = fs::read_to_string(&log_file).unwrap_or_default();
    let _ = fs::remove_file(&log_file);
    if !status.success() {
        return Err(tr!("fuse-overlayfs failed: {error}", error = first_lines(&said, status.code())));
    }
    if !wait_until(|| is_overlay_at(&game)) {
        let _ = unmount_dir(&fusermount, &game);
        return Err(tr!("fuse-overlayfs did not mount {path}: {error}", path = game.display(), error = first_lines(&said, None)));
    }
    record_add(&mods_root, &game);
    Ok(Mount { game_dir: game, mods_root, layer_dir, fusermount, done: false })
}

fn options(count: usize) -> String {
    let lower: Vec<String> = (0..count).rev().map(|i| format!("{i:03}")).chain(std::iter::once("game".to_string())).collect();
    // SAFETY: getuid and getgid cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    format!("lowerdir={},upperdir=upper,workdir=work,squash_to_uid={uid},squash_to_gid={gid}", lower.join(":"))
}

fn prepare_layers(dirs: &GameDirs, game: &Path, layers: &[PathBuf], planner: &dyn Planner) -> Result<PathBuf, String> {
    let renames = planner.resolve(game, layers, &dirs.overwrite())?;
    let dir = dirs.layers();
    let err = |e: std::io::Error| format!("{}: {e}", dir.display());
    remove_any(&dir).map_err(err)?;
    fs::create_dir_all(&dir).map_err(err)?;
    for p in [dirs.overwrite(), dirs.work()] {
        fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let link = |target: &Path, name: &str| std::os::unix::fs::symlink(target, dir.join(name)).map_err(err);
    for (i, layer) in layers.iter().enumerate() {
        let name = format!("{i:03}");
        if let Some(names) = renames.get(&i) {
            project_layer(layer, &dir.join(name), Path::new(""), names).map_err(err)?;
        } else {
            link(layer, &name)?;
        }
    }
    link(game, "game")?;
    link(&dirs.overwrite(), "upper")?;
    link(&dirs.work(), "work")?;
    Ok(dir)
}

// A lowerdir cannot rename individual files. Give just the affected layers
// their own tree of hard links under their game-relative names.
fn project_layer(root: &Path, into: &Path, rel: &Path, names: &Renames) -> std::io::Result<()> {
    fs::create_dir_all(into.join(rel))?;
    for item in fs::read_dir(root.join(rel))? {
        let item = item?;
        let kind = item.file_type()?;
        let path = rel.join(item.file_name());
        if kind.is_dir() {
            project_layer(root, into, &path, names)?;
        } else if kind.is_file() {
            let target = into.join(path.to_str().and_then(|s| names.get(s)).map_or(path.as_path(), Path::new));
            fs::create_dir_all(target.parent().unwrap())?;
            if let Err(err) = fs::hard_link(item.path(), &target) {
                // Copying over an existing hard link would modify the stored mod.
                if err.kind() == std::io::ErrorKind::AlreadyExists {
                    return Err(err);
                }
                fs::copy(item.path(), target)?;
            }
        }
    }
    Ok(())
}

/// Refuses folders the overlay must never cover.
fn check_places(game: &Path, mods_dir: &Path) -> Result<(), String> {
    let home = std::env::var_os("HOME").and_then(|h| PathBuf::from(h).canonicalize().ok());
    if game == Path::new("/") || home.as_deref() == Some(game) {
        return Err(tr!("Mods cannot be applied over {path}", path = game.display()));
    }
    if mods_dir.starts_with(game) || game.starts_with(mods_dir) {
        return Err(tr!("The mods folder and the game folder cannot be inside each other").to_string());
    }
    Ok(())
}

fn first_lines(text: &str, code: Option<i32>) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
    match (lines.is_empty(), code) {
        (false, _) => lines.join(" "),
        (true, Some(c)) => format!("exit code {c}"),
        (true, None) => "no answer".to_string(),
    }
}

fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() > MOUNT_WAIT {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn unmount_dir(fusermount: &Path, dir: &Path) -> bool {
    let run = |flag: &str| {
        Command::new(fusermount)
            .arg(flag)
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map(|o| (o.status.success(), String::from_utf8_lossy(&o.stderr).trim().to_string()))
            .unwrap_or((false, "could not run fusermount".into()))
    };
    let start = Instant::now();
    loop {
        let (ok, said) = run("-u");
        if ok || !is_overlay_at(dir) {
            log::info!("mods: unmounted {}", dir.display());
            return true;
        }
        if start.elapsed() >= BUSY_FOR {
            log::warn!("mods: {} is busy ({said}); unmounting lazily", dir.display());
            break;
        }
        std::thread::sleep(BUSY_RETRY);
    }
    let (ok, said) = run("-uz");
    if !ok {
        log::warn!("mods: could not unmount {}: {said}", dir.display());
    }
    !is_overlay_at(dir)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MountInfo {
    point: PathBuf,
    fstype: String,
}

fn parse_mountinfo(text: &str) -> Vec<MountInfo> {
    text.lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let point = before.split(' ').nth(4)?;
            let fstype = after.split(' ').next()?;
            Some(MountInfo { point: PathBuf::from(unescape(point)), fstype: fstype.to_string() })
        })
        .collect()
}

fn unescape(s: &str) -> OsString {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let octal = (b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)))
            .then(|| u32::from(b[i + 1] - b'0') * 64 + u32::from(b[i + 2] - b'0') * 8 + u32::from(b[i + 3] - b'0'))
            .and_then(|v| u8::try_from(v).ok());
        match octal {
            Some(v) => {
                out.push(v);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    OsString::from_vec(out)
}

fn mounts() -> Vec<MountInfo> {
    fs::read_to_string("/proc/self/mountinfo").map(|t| parse_mountinfo(&t)).unwrap_or_default()
}

/// Whether something is mounted at `dir` (any file system).
pub fn is_mounted(dir: &Path) -> bool {
    let canonical = dir.canonicalize().ok();
    mounts().iter().any(|m| m.point == dir || canonical.as_deref() == Some(m.point.as_path()))
}

fn is_overlay_at(dir: &Path) -> bool {
    // A dead mount makes `canonicalize` fail; the plain path still matches.
    let canonical = dir.canonicalize().ok();
    mounts().iter().any(|m| m.fstype.starts_with(FSTYPE_PREFIX) && (m.point == dir || canonical.as_deref() == Some(m.point.as_path())))
}

/// Whether a `fuse-overlayfs` of ours is mounted at `dir` (the game is
/// running with its mods): the folder is not to be changed meanwhile.
pub fn is_ours_mounted(root: &ModsRoot, dir: &Path) -> bool {
    let canonical = dir.canonicalize().ok();
    let recorded = read_records(root.path()).iter().any(|r| r == dir || canonical.as_deref() == Some(r.as_path()));
    recorded && is_overlay_at(dir)
}

/// Unmounts the overlay of ours at `dir`, if there is one (a game picked up
/// again after the app restarted ended: the guard that would unmount died
/// with the earlier run).
pub fn unmount_ours(root: &ModsRoot, dir: &Path) -> bool {
    if !is_ours_mounted(root, dir) {
        return true;
    }
    let Some(fusermount) = tool::fusermount() else { return false };
    let gone = unmount_dir(&fusermount, dir);
    if gone {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        record_remove(root.path(), &canonical);
        record_remove(root.path(), dir);
    }
    gone
}

/// Every `fuse-overlayfs` mount point of the session.
pub fn overlay_mounts() -> Vec<PathBuf> {
    mounts().into_iter().filter(|m| m.fstype.starts_with(FSTYPE_PREFIX)).map(|m| m.point).collect()
}

static RECORDS: Mutex<()> = Mutex::new(());

fn records_file(mods_root: &Path) -> PathBuf {
    mods_root.join(".mounted.json")
}

fn read_records(mods_root: &Path) -> Vec<PathBuf> {
    fs::read(records_file(mods_root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_records(mods_root: &Path, records: &[PathBuf]) {
    let file = records_file(mods_root);
    let result = if records.is_empty() {
        remove_any(&file)
    } else {
        write_atomic(&file, &serde_json::to_vec_pretty(records).unwrap_or_default(), Some(0o644))
    };
    if let Err(e) = result {
        log::warn!("mods: could not update {}: {e}", file.display());
    }
}

fn record_add(mods_root: &Path, dir: &Path) {
    let _lock = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
    let mut records = read_records(mods_root);
    if !records.iter().any(|r| r == dir) {
        records.push(dir.to_path_buf());
        write_records(mods_root, &records);
    }
}

fn record_remove(mods_root: &Path, dir: &Path) {
    let _lock = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
    let mut records = read_records(mods_root);
    let before = records.len();
    records.retain(|r| r != dir);
    if records.len() != before {
        write_records(mods_root, &records);
    }
}

/// Unmounts the overlays we left mounted (a crash, a kill) except the game
/// folders in `keep` (games that are running now).
pub fn cleanup_stale(root: &ModsRoot, keep: &[PathBuf]) {
    let Some(fusermount) = tool::fusermount() else { return };
    let records = {
        let _lock = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
        read_records(root.path())
    };
    for dir in records.iter().filter(|d| !keep.contains(d)) {
        if !is_overlay_at(dir) || unmount_dir(&fusermount, dir) {
            record_remove(root.path(), dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::ModsRoot;

    #[test]
    fn mountinfo_is_parsed_with_escapes() {
        let text = "\
41 27 0:38 / /sys/fs/fuse/connections rw,nosuid - fusectl fusectl rw
2159 59 0:209 / /tmp/My\\040Games/a\\134b rw,nosuid,nodev,noatime shared:751 - fuse.fuse-overlayfs-x86_64 fuse-overlayfs-x86_64 rw,user_id=1000
2160 59 0:210 / /mnt rw - ext4 /dev/sda1 rw
garbage";
        let m = parse_mountinfo(text);
        assert_eq!(m.len(), 3);
        assert_eq!(m[1], MountInfo { point: PathBuf::from("/tmp/My Games/a\\b"), fstype: "fuse.fuse-overlayfs-x86_64".into() });
        assert!(m[1].fstype.starts_with(FSTYPE_PREFIX) && !m[2].fstype.starts_with(FSTYPE_PREFIX));
    }

    #[test]
    fn dangerous_places_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let mods = t.path().join("mods").join("g");
        fs::create_dir_all(&mods).unwrap();
        assert!(check_places(Path::new("/"), &mods).is_err());
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/nonexistent-home".into()));
        if let Ok(h) = home.canonicalize() {
            assert!(check_places(&h, &mods).is_err());
        }
        assert!(check_places(t.path(), &mods).is_err(), "the mods are inside the game folder");
        assert!(check_places(&mods.join("mods").join("x"), &mods).is_err(), "the game folder is inside the mods");
        let game = tempfile::tempdir().unwrap();
        assert!(check_places(game.path(), &mods).is_ok());
    }

    fn overlay() -> Option<PathBuf> {
        if !Path::new("/dev/fuse").exists() || tool::fusermount().is_none() {
            return None;
        }
        let bin = tool::find(Path::new("/nonexistent"))?;
        println!("using {}", bin.display());
        Some(bin)
    }

    fn put(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn projected_lowerdirs_follow_active_order_without_rewriting_packages() {
        let t = tempfile::tempdir().unwrap();
        let dirs = ModsRoot::at(t.path().join("mods")).game("g");
        let game = t.path().join("game");
        put(game.join("dinput8.dll"), "loader");
        put(dirs.overwrite().join("pak_mods/x0002-reserved.pak"), "reserved");
        let mut list = crate::ModList::new("g", "Monster Hunter Wilds");
        for id in ["first", "disabled", "last"] {
            put(dirs.mod_dir(id).join("Armor.pak"), id);
            put(dirs.mod_dir(id).join("nested/common.bin"), id);
            list.put_installed(crate::Package { id: id.into(), enabled: id != "disabled", ..Default::default() }, None);
        }
        let project = |list: &crate::ModList| {
            let enabled = crate::layers::enabled_layers(list);
            let roots: Vec<_> = enabled.iter().map(|l| l.path(&dirs)).collect();
            let planner = crate::providers::planner(crate::games::find(Some("2246340"), ""), Default::default(), &enabled, false);
            prepare_layers(&dirs, &game, &roots, &planner).unwrap()
        };
        let tree = project(&list);
        assert!(options(2).starts_with("lowerdir=001:000:game,upperdir=upper,workdir=work,"));
        assert_eq!(fs::read_to_string(tree.join("000/pak_mods/x0003-Armor.pak")).unwrap(), "first");
        assert_eq!(fs::read_to_string(tree.join("001/pak_mods/x0004-Armor.pak")).unwrap(), "last");
        assert!(!tree.join("002").exists());
        assert_eq!(fs::read_to_string(tree.join("001/nested/common.bin")).unwrap(), "last");
        put(tree.join("upper/nested/cache.bin"), "cache");
        list.layer_order.reverse();
        let tree = project(&list);
        assert_eq!(fs::read_to_string(tree.join("000/pak_mods/x0003-Armor.pak")).unwrap(), "last");
        assert_eq!(fs::read_to_string(tree.join("upper/nested/cache.bin")).unwrap(), "cache");
        assert_eq!(fs::read_to_string(dirs.mod_dir("last").join("Armor.pak")).unwrap(), "last");
        assert!(!game.join("pak_mods").exists());
    }

    #[test]
    fn mounts_layers_over_the_game_and_leaves_it_alone() {
        let Some(bin) = overlay() else { return };
        let t = tempfile::tempdir().unwrap();
        let root = ModsRoot::at(t.path().join("mods"));
        let dirs = root.game("g");
        let game = t.path().join("game");
        put(game.join("a.txt"), "game");
        put(game.join("b.txt"), "game");
        put(game.join("Data/old.txt"), "game");
        put(dirs.mod_dir("a").join("a.txt"), "A");
        put(dirs.mod_dir("a").join("c.txt"), "A");
        put(dirs.mod_dir("b").join("a.txt"), "B");

        let m = mount(&bin, &dirs, &game, &[dirs.mod_dir("a"), dirs.mod_dir("b")]).unwrap();
        assert!(is_mounted(&game));
        assert_eq!(overlay_mounts().iter().filter(|p| p.as_path() == m.game_dir()).count(), 1);
        let read = |n: &str| fs::read_to_string(game.join(n)).unwrap();
        assert_eq!((read("a.txt").as_str(), read("b.txt").as_str(), read("c.txt").as_str()), ("B", "game", "A"));
        assert_eq!(read("Data/old.txt"), "game");

        put(game.join("new.txt"), "written");
        fs::write(game.join("b.txt"), "changed").unwrap();
        fs::remove_file(game.join("Data/old.txt")).unwrap();
        assert!(m.unmount());
        assert!(!is_mounted(&game));
        assert_eq!(read("a.txt"), "game");
        assert_eq!(read("b.txt"), "game");
        assert_eq!(read("Data/old.txt"), "game");
        assert!(!game.join("new.txt").exists());
        assert_eq!(fs::read_to_string(dirs.overwrite().join("new.txt")).unwrap(), "written");
        assert_eq!(fs::read_to_string(dirs.overwrite().join("b.txt")).unwrap(), "changed");
        assert!(read_records(root.path()).is_empty());
    }
}
