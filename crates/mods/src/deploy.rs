//! Linux overlay deployment and lifetime management (see `docs/MODS.md`).

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use heronite_data::temps::write_atomic;
use heronite_i18n::tr;

#[cfg(target_os = "linux")]
pub mod kernel;
mod projection;

use crate::deployment::Planner;
use crate::fsutil::remove_any;
use crate::paths::{GameDirs, ModsRoot};
use crate::tool;
use crate::DeploymentBackend;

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
    lifetime: Lifetime,
    done: bool,
}

#[derive(Debug)]
enum Lifetime {
    Fuse(PathBuf),
    #[cfg(target_os = "linux")]
    Kernel {
        _lease: fs::File,
    },
}

impl Mount {
    /// Private mounts must be entered by the actual game process.
    pub fn launch_layers(&self) -> Option<&Path> {
        match self.lifetime {
            Lifetime::Fuse(_) => None,
            #[cfg(target_os = "linux")]
            Lifetime::Kernel { .. } => Some(&self.layer_dir),
        }
    }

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
        let gone = match &self.lifetime {
            Lifetime::Fuse(bin) => unmount_dir(bin, &self.game_dir),
            #[cfg(target_os = "linux")]
            Lifetime::Kernel { .. } => true, // The kernel drops the namespace with the last process.
        };
        if gone {
            record_remove(&self.mods_root, &self.game_dir);
            if let Err(e) = remove_layers(&self.layer_dir) {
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
    mount_with_backend(overlay_bin, dirs, game_dir, layers, DeploymentBackend::default())
}

/// Mount an already resolved layer list with the selected Linux backend.
pub fn mount_with_backend(
    overlay_bin: &Path,
    dirs: &GameDirs,
    game_dir: &Path,
    layers: &[PathBuf],
    backend: DeploymentBackend,
) -> Result<Mount, String> {
    mount_planned(overlay_bin, dirs, game_dir, layers, &(), backend)
}

pub(crate) fn mount_planned(
    overlay_bin: &Path,
    dirs: &GameDirs,
    game_dir: &Path,
    layers: &[PathBuf],
    planner: &dyn Planner,
    backend: DeploymentBackend,
) -> Result<Mount, String> {
    let fusermount =
        || tool::fusermount().ok_or_else(|| tr!("Heronite needs FUSE (fusermount3) to apply mods. Install the fuse3 package.").to_string());
    let mods_root = dirs.root().parent().map(Path::to_path_buf).unwrap_or_else(|| dirs.root().to_path_buf());

    // A mount left by a crash makes the folder unreadable until it is removed.
    #[cfg(target_os = "linux")]
    if kernel::active(&dirs.layers()).map_err(|e| e.to_string())? {
        return Err(tr!("Mods are already in use for this game.").to_string());
    }
    if is_overlay_at(game_dir) {
        log::warn!("mods: {} is still mounted from before; unmounting it", game_dir.display());
        if !unmount_dir(&fusermount()?, game_dir) {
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

    let result: Result<_, String> = (|| {
        let (layer_dir, count) = prepare_layers(dirs, &game, layers, planner, backend)?;
        log::info!("mods: mounting {} layers as {} over {} with {}", layers.len(), count, game.display(), backend.label());
        let lifetime = match backend {
            #[cfg(target_os = "linux")]
            DeploymentBackend::KernelOverlayfs => Lifetime::Kernel { _lease: kernel::prepare(&layer_dir)? },
            #[cfg(not(target_os = "linux"))]
            DeploymentBackend::KernelOverlayfs => return Err("Kernel OverlayFS requires Linux".into()),
            _ => {
                let bin = fusermount()?;
                start_overlay(overlay_bin, &bin, dirs, &layer_dir, &game, &options(count, backend))?;
                Lifetime::Fuse(bin)
            }
        };
        Ok((layer_dir, lifetime))
    })();
    if result.is_err() && !is_overlay_at(&game) {
        // A failed projection or launch may have left large fallback copies.
        let _ = remove_layers(&dirs.layers());
    }
    let (layer_dir, lifetime) = result?;
    record_add(&mods_root, &game);
    Ok(Mount { game_dir: game, mods_root, layer_dir, lifetime, done: false })
}

fn start_overlay(
    overlay_bin: &Path,
    fusermount: &Path,
    dirs: &GameDirs,
    layer_dir: &Path,
    game: &Path,
    options: &str,
) -> Result<(), String> {
    let log_file = dirs.root().join(".mount.log");
    let stderr = fs::File::create(&log_file).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
    let status = Command::new(overlay_bin)
        .current_dir(layer_dir)
        .arg("-o")
        .arg(options)
        .arg(game)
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
    if !wait_until(|| is_overlay_at(game)) {
        let _ = unmount_dir(fusermount, game);
        return Err(tr!("fuse-overlayfs did not mount {path}: {error}", path = game.display(), error = first_lines(&said, None)));
    }
    Ok(())
}

fn options(count: usize, backend: DeploymentBackend) -> String {
    let lower: Vec<String> = (0..count).rev().map(|i| format!("{i:03}")).chain(std::iter::once("game".to_string())).collect();
    // SAFETY: getuid and getgid cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let extra = if backend == DeploymentBackend::ConsolidatedStaticNlink { ",static_nlink" } else { "" };
    format!("lowerdir={},upperdir=upper,workdir=work,squash_to_uid={uid},squash_to_gid={gid}{extra}", lower.join(":"))
}

fn remove_layers(dir: &Path) -> std::io::Result<()> {
    // The kernel's private mode-000 work directory can retain a spare
    // whiteout after a deletion. Give only its owner access for removal.
    use std::os::unix::fs::PermissionsExt;
    let work = dir.join("kernel-work");
    let inner = work.join("work");
    if !dir.is_symlink() && !work.is_symlink() && inner.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        fs::set_permissions(inner, fs::Permissions::from_mode(0o700))?;
    }
    remove_any(dir)
}

fn prepare_layers(
    dirs: &GameDirs,
    game: &Path,
    layers: &[PathBuf],
    planner: &dyn Planner,
    backend: DeploymentBackend,
) -> Result<(PathBuf, usize), String> {
    let renames = planner.resolve(game, layers, &dirs.overwrite())?;
    let dir = dirs.layers();
    let err = |e: std::io::Error| format!("{}: {e}", dir.display());
    remove_layers(&dir).map_err(err)?;
    fs::create_dir_all(&dir).map_err(err)?;
    for p in [dirs.overwrite(), dirs.work()] {
        fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let link = |target: &Path, name: &str| std::os::unix::fs::symlink(target, dir.join(name)).map_err(err);
    let count = match backend {
        DeploymentBackend::ConsolidatedFuseOverlayfs | DeploymentBackend::ConsolidatedStaticNlink | DeploymentBackend::KernelOverlayfs => {
            let mut tree = projection::Tree::default();
            for (i, layer) in layers.iter().enumerate() {
                tree.add_layer(i, layer, renames.get(&i)).map_err(err)?;
            }
            tree.write(&dir.join("000")).map_err(err)?;
            1
        }
        DeploymentBackend::FuseOverlayfs => {
            for (i, layer) in layers.iter().enumerate() {
                let name = format!("{i:03}");
                if let Some(names) = renames.get(&i) {
                    let mut tree = projection::Tree::default();
                    tree.add_layer(i, layer, Some(names)).map_err(err)?;
                    tree.write(&dir.join(name)).map_err(err)?;
                } else {
                    link(layer, &name)?;
                }
            }
            layers.len()
        }
    };
    link(game, "game")?;
    link(&dirs.overwrite(), "upper")?;
    link(&dirs.work(), "work")?;
    Ok((dir, count))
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
        let project = |list: &crate::ModList, backend| {
            let enabled = crate::layers::enabled_layers(list);
            let roots: Vec<_> = enabled.iter().map(|l| l.path(&dirs)).collect();
            let planner = crate::providers::planner(crate::games::find(Some("2246340"), ""), Default::default(), &enabled, false);
            prepare_layers(&dirs, &game, &roots, &planner, backend).unwrap()
        };
        let (tree, count) = project(&list, DeploymentBackend::FuseOverlayfs);
        assert_eq!(count, 2);
        assert!(options(2, DeploymentBackend::FuseOverlayfs).starts_with("lowerdir=001:000:game,upperdir=upper,workdir=work,"));
        assert_eq!(fs::read_to_string(tree.join("000/pak_mods/x0003-Armor.pak")).unwrap(), "first");
        assert_eq!(fs::read_to_string(tree.join("001/pak_mods/x0004-Armor.pak")).unwrap(), "last");
        assert!(!tree.join("002").exists());
        assert_eq!(fs::read_to_string(tree.join("001/nested/common.bin")).unwrap(), "last");
        put(tree.join("upper/nested/cache.bin"), "cache");
        list.layer_order.reverse();
        let (tree, count) = project(&list, DeploymentBackend::FuseOverlayfs);
        assert_eq!(count, 2);
        assert_eq!(fs::read_to_string(tree.join("000/pak_mods/x0003-Armor.pak")).unwrap(), "last");
        assert_eq!(fs::read_to_string(tree.join("upper/nested/cache.bin")).unwrap(), "cache");
        assert_eq!(fs::read_to_string(dirs.mod_dir("last").join("Armor.pak")).unwrap(), "last");
        assert!(!game.join("pak_mods").exists());

        for (first, last) in [("last", "first"), ("first", "last")] {
            let (tree, count) = project(&list, DeploymentBackend::ConsolidatedFuseOverlayfs);
            assert_eq!(count, 1);
            assert!(options(count, DeploymentBackend::ConsolidatedFuseOverlayfs).starts_with("lowerdir=000:game,"));
            assert!(!tree.join("001").exists());
            assert_eq!(fs::read_to_string(tree.join("000/pak_mods/x0003-Armor.pak")).unwrap(), first);
            assert_eq!(fs::read_to_string(tree.join("000/pak_mods/x0004-Armor.pak")).unwrap(), last);
            assert_eq!(fs::read_to_string(tree.join("000/nested/common.bin")).unwrap(), last);
            assert!(!tree.join("000/Armor.pak").exists());
            assert_eq!(fs::read_to_string(tree.join("upper/nested/cache.bin")).unwrap(), "cache");
            list.layer_order.reverse();
        }
    }

    #[test]
    fn consolidation_merges_directories_and_replaces_files_without_following_links() {
        use std::os::unix::fs::{symlink, MetadataExt};
        let t = tempfile::tempdir().unwrap();
        let dirs = ModsRoot::at(t.path().join("mods")).game("g");
        let game = t.path().join("game");
        let a = dirs.mod_dir("a");
        let b = dirs.mod_dir("b");
        put(a.join("folder/a"), "a");
        put(a.join("folder/duplicate"), "old");
        put(a.join("a-dir/child"), "hidden");
        put(a.join("a-file"), "old");
        symlink(&game, a.join("link")).unwrap();
        put(b.join("link/new"), "local");
        put(b.join("folder/duplicate"), "new");
        put(b.join("a-dir"), "file");
        put(b.join("a-file/child"), "child");
        fs::create_dir(b.join("empty")).unwrap();
        let prepare = |layers: &[PathBuf]| {
            prepare_layers(&dirs, &game, layers, &(), DeploymentBackend::ConsolidatedFuseOverlayfs).unwrap().0.join("000")
        };
        let out = prepare(&[a.clone(), b.clone()]);
        assert!(out.join("empty").is_dir());
        assert!(out.join("folder/a").is_file());
        assert_eq!(fs::read_to_string(out.join("folder/duplicate")).unwrap(), "new");
        assert_eq!(fs::metadata(out.join("folder/duplicate")).unwrap().ino(), fs::metadata(b.join("folder/duplicate")).unwrap().ino());
        assert_eq!(fs::read_to_string(out.join("a-dir")).unwrap(), "file");
        assert!(out.join("a-file/child").is_file());
        assert!(out.join("link/new").is_file());
        assert!(!game.exists());
        let out = prepare(std::slice::from_ref(&a));
        assert!(!out.join("empty").exists());
        assert_eq!(fs::read_to_string(out.join("folder/duplicate")).unwrap(), "old");
        assert_eq!(fs::read_link(out.join("link")).unwrap(), game);
    }

    #[test]
    fn consolidation_rejects_colliding_or_escaping_mappings() {
        let t = tempfile::tempdir().unwrap();
        put(t.path().join("a"), "a");
        put(t.path().join("b"), "b");
        for target in ["b", "../outside", "/absolute", "inside/../outside"] {
            let mut tree = projection::Tree::default();
            let names = [("a".into(), target.into())].into();
            assert!(tree.add_layer(0, t.path(), Some(&names)).is_err());
        }
    }

    #[test]
    fn static_link_counts_are_opt_in_per_mount() {
        let opts = options(1, DeploymentBackend::ConsolidatedStaticNlink);
        assert!(opts.starts_with("lowerdir=000:game,"));
        assert!(opts.ends_with(",static_nlink"));
        assert!(!options(1, DeploymentBackend::ConsolidatedFuseOverlayfs).contains("static_nlink"));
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

        let layers = [dirs.mod_dir("a"), dirs.mod_dir("b")];
        let m = mount_with_backend(&bin, &dirs, &game, &layers, DeploymentBackend::FuseOverlayfs).unwrap();
        assert_eq!(fs::read_to_string(game.join("a.txt")).unwrap(), "B");
        put(game.join("persistent.txt"), "survives");
        assert!(m.unmount());
        let m = mount_with_backend(&bin, &dirs, &game, &layers, DeploymentBackend::ConsolidatedStaticNlink).unwrap();
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(game.join("Data")).unwrap().nlink(), 1);
        assert_eq!(fs::read_to_string(game.join("persistent.txt")).unwrap(), "survives");
        assert!(is_mounted(&game));
        assert_eq!(overlay_mounts().iter().filter(|p| p.as_path() == m.game_dir()).count(), 1);
        let read = |n: &str| fs::read_to_string(game.join(n)).unwrap();
        assert_eq!((read("a.txt").as_str(), read("b.txt").as_str(), read("c.txt").as_str()), ("B", "game", "A"));
        assert_eq!(read("Data/old.txt"), "game");

        put(game.join("new.txt"), "written");
        fs::write(game.join("a.txt"), "changed mod").unwrap();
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
        assert_eq!(fs::read_to_string(dirs.mod_dir("b").join("a.txt")).unwrap(), "B");
        assert!(!dirs.layers().exists());
        let m = mount_with_backend(&bin, &dirs, &game, &layers, DeploymentBackend::FuseOverlayfs).unwrap();
        assert_eq!(read("a.txt"), "changed mod");
        assert!(!game.join("Data/old.txt").exists());
        assert!(m.unmount());
        assert!(read_records(root.path()).is_empty());
    }
}
