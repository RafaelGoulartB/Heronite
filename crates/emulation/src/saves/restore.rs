//! Restoring a backup into the game's folders as they are now: the current
//! prefix / install folder / Steam userdata replace the roots recorded in
//! the manifest (cross-prefix redirect), with an undo copy of what the
//! restore overwrites.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use heronite_i18n::tr;

use super::backup::{InFlight, SavesGame};
use super::legacy;
use super::list::{BackupEntry, BackupFormat};
use super::manifest::{self, Manifest};
use super::roots::{self, GameRoots};
use super::SavesEnv;

pub use super::roots::wine_user;

/// The places a backup is put back into.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreTarget {
    /// The active prefix (the folder holding `drive_c`): Steam's
    /// `compatdata/<id>/pfx` or the game's Wine prefix.
    pub prefix: Option<PathBuf>,
    /// The Wine user inside it (`steamuser` in Proton prefixes).
    pub user: Option<String>,
    /// The game's install folder (saves kept next to the game).
    pub install_dir: Option<PathBuf>,
    /// Steam's `userdata` folder, for Steam games.
    pub steam_userdata: Option<PathBuf>,
    /// The user's home folder.
    pub home: Option<PathBuf>,
    /// The game runs through Wine / Proton.
    pub needs_prefix: bool,
}

impl RestoreTarget {
    /// A Wine / Proton game whose prefix does not exist yet.
    pub fn missing_prefix(&self) -> bool {
        self.needs_prefix && self.prefix.is_none()
    }
}

/// Whether Steam is running the game: on Linux its launch command carries
/// `AppId=<id>` (`reaper SteamLaunch AppId=<id> -- ...`); on Windows Steam
/// keeps it in `HKCU\Software\Valve\Steam\RunningAppID` while it runs.
pub fn steam_game_running(app_id: &str) -> bool {
    #[cfg(windows)]
    {
        use heronite_platform::registry::{dword, Hive};
        let running = dword(Hive::CurrentUser, r"Software\Valve\Steam", "RunningAppID");
        running.is_some_and(|id| id != 0 && app_id.parse::<u32>() == Ok(id))
    }
    #[cfg(not(windows))]
    {
        steam_game_running_in(Path::new("/proc"), app_id)
    }
}

#[cfg(not(windows))]
fn steam_game_running_in(proc_dir: &Path, app_id: &str) -> bool {
    if app_id.is_empty() {
        return false;
    }
    let needle = format!("AppId={app_id}");
    let Ok(entries) = fs::read_dir(proc_dir) else { return false };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .any(|e| fs::read(e.path().join("cmdline")).is_ok_and(|raw| raw.split(|b| *b == 0).any(|arg| arg == needle.as_bytes())))
}

/// The target folders of `game` as they are now.
pub fn target_for_game(env: &SavesEnv, game: &SavesGame) -> RestoreTarget {
    target_from_roots(&roots::game_roots(env, game))
}

fn target_from_roots(roots: &GameRoots) -> RestoreTarget {
    RestoreTarget {
        prefix: roots.prefix.as_ref().map(PathBuf::from),
        user: roots.prefix.as_deref().and_then(|p| roots::wine_user(Path::new(p), None)),
        install_dir: roots.install.as_ref().map(PathBuf::from),
        steam_userdata: roots.userdata.as_ref().map(PathBuf::from),
        home: (!roots.home.is_empty()).then(|| PathBuf::from(&roots.home)),
        needs_prefix: roots.windows_game,
    }
}

/// How one file of the backup relates to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreStatus {
    /// The target does not exist yet.
    New,
    /// The target exists with different contents and would be replaced.
    Replaced,
    /// The target already holds this exact file.
    Unchanged,
}

/// Where one file's bytes come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SourceRef {
    /// A file inside the backup folder (`manifest` / old script layout).
    Stored(PathBuf),
    /// A file of an old Ludusavi backup (zip entry or unpacked folder).
    Legacy { backup: legacy::LegacyBackup, file: legacy::LegacyFile },
}

/// One file of the previewed restore.
#[derive(Debug, Clone)]
pub struct PlannedFile {
    /// Display path: the original absolute path, or `root:rel` for new backups.
    pub original: String,
    pub target: PathBuf,
    pub size: u64,
    pub sha256: String,
    pub status: RestoreStatus,
    pub selected: bool,
    pub(crate) source: SourceRef,
}

/// A previewed restore.
#[derive(Debug, Clone)]
pub struct RestorePlan {
    pub backup: BackupEntry,
    pub target: RestoreTarget,
    pub files: Vec<PlannedFile>,
    /// Files whose location could not be mapped to the current setup.
    pub unresolved: Vec<(String, String)>,
}

impl RestorePlan {
    pub fn selected(&self) -> impl Iterator<Item = &PlannedFile> {
        self.files.iter().filter(|f| f.selected)
    }

    /// Files that would replace different ones on disk.
    pub fn overwrites(&self) -> usize {
        self.selected().filter(|f| f.status == RestoreStatus::Replaced).count()
    }
}

/// How a restore went.
#[derive(Debug, Clone)]
pub struct RestoreOutcome {
    /// Files written (new or replaced).
    pub written: usize,
    /// Already identical, left alone.
    pub unchanged: usize,
    /// `(path, error)` of files that could not be written.
    pub failed: Vec<(String, String)>,
    /// The copy to undo it with (`None` when nothing was written).
    pub undo: Option<undo::UndoRecord>,
}

/// Rewrites the Wine user folder in a stored prefix-relative path to the
/// current prefix's user, so saves land in the right profile.
fn rewrite_user(rel: &str, new_user: Option<&str>) -> String {
    let normalized = rel.replace('\\', "/");
    let marker = "drive_c/users/";
    if let Some(rest) = normalized.strip_prefix(marker) {
        if let Some((old_user, tail)) = rest.split_once('/') {
            if old_user != "Public" && old_user != "Default" && !tail.is_empty() {
                if let Some(u) = new_user.filter(|u| !u.is_empty()) {
                    if old_user != u {
                        return format!("{marker}{u}/{tail}");
                    }
                }
            }
        }
    }
    normalized
}

fn resolve_target(root: &str, rel: &str, target: &RestoreTarget) -> Result<PathBuf, String> {
    match root.trim().to_ascii_lowercase().as_str() {
        "absolute" => {
            let p = PathBuf::from(rel);
            if p.is_absolute() {
                Ok(p)
            } else {
                Err("not an absolute path".into())
            }
        }
        "prefix" => {
            let base = target.prefix.as_ref().ok_or_else(|| "the game's prefix does not exist yet".to_string())?;
            Ok(base.join(rewrite_user(rel, target.user.as_deref())))
        }
        "install" => {
            let base = target.install_dir.as_ref().ok_or_else(|| "the game's install folder is unknown".to_string())?;
            Ok(base.join(rel))
        }
        "userdata" => {
            let base = target.steam_userdata.as_ref().ok_or_else(|| "Steam's userdata folder is unknown".to_string())?;
            Ok(base.join(rel))
        }
        "home" => {
            let base = target.home.as_ref().ok_or_else(|| "the home folder is unknown".to_string())?;
            Ok(base.join(rel))
        }
        other => Err(format!("unknown save root '{other}'")),
    }
}

fn legacy_target(original: &str, target: &RestoreTarget) -> Result<PathBuf, String> {
    let norm = original.replace('\\', "/");
    let rel = if let Some(idx) = norm.find("/drive_c/") { Some(&norm[idx + 1..]) } else { norm.strip_prefix("drive_c/") };
    if let Some(rel) = rel {
        let base = target.prefix.as_ref().ok_or_else(|| "the game's prefix does not exist yet".to_string())?;
        let rewritten = rewrite_user(rel, target.user.as_deref());
        return Ok(base.join(rewritten));
    }
    Err("cannot map the old save path to the current setup".into())
}

fn target_status(target: &Path, sha256: &str) -> RestoreStatus {
    if !target.exists() {
        RestoreStatus::New
    } else if !sha256.is_empty() && manifest::sha256_file(target).ok().as_deref() == Some(sha256) {
        RestoreStatus::Unchanged
    } else {
        RestoreStatus::Replaced
    }
}

fn plan_from_manifest(mf: &Manifest, dir: &Path, entry: &BackupEntry, target: &RestoreTarget) -> RestorePlan {
    let mut files = Vec::new();
    let mut unresolved = Vec::new();
    for f in &mf.files {
        let display = if f.root.eq_ignore_ascii_case("absolute") {
            f.rel.clone()
        } else {
            match mf.roots.get(&f.root) {
                Some(base) => format!("{}/{}", base.trim_end_matches(['/', '\\']), f.rel),
                None => format!("{}:{}", f.root, f.rel),
            }
        };
        let Some(stored) = manifest::stored_rel(&f.root, &f.rel) else {
            unresolved.push((display, "unsafe path in the backup".into()));
            continue;
        };
        let target_path = match resolve_target(&f.root, &f.rel, target) {
            Ok(p) => p,
            Err(e) => {
                unresolved.push((display, e));
                continue;
            }
        };
        let status = target_status(&target_path, &f.sha256);
        files.push(PlannedFile {
            original: display,
            target: target_path,
            size: f.size,
            sha256: f.sha256.clone(),
            status,
            selected: true,
            source: SourceRef::Stored(dir.join(stored)),
        });
    }
    RestorePlan { backup: entry.clone(), target: target.clone(), files, unresolved }
}

fn plan_from_legacy(backup: &legacy::LegacyBackup, entry: &BackupEntry, target: &RestoreTarget) -> RestorePlan {
    let mut files = Vec::new();
    let mut unresolved = Vec::new();
    for lf in &backup.files {
        match legacy_target(&lf.original, target) {
            Ok(target_path) => {
                let status = if target_path.exists() { RestoreStatus::Replaced } else { RestoreStatus::New };
                files.push(PlannedFile {
                    original: lf.original.clone(),
                    target: target_path,
                    size: lf.size,
                    sha256: String::new(),
                    status,
                    selected: true,
                    source: SourceRef::Legacy { backup: backup.clone(), file: lf.clone() },
                });
            }
            Err(e) => unresolved.push((lf.original.clone(), e)),
        }
    }
    RestorePlan { backup: entry.clone(), target: target.clone(), files, unresolved }
}

/// Previews the restore: where each file of the backup lands in the game's
/// current folders.
pub fn plan_restore(env: &SavesEnv, game: &SavesGame, entry: &BackupEntry) -> Result<RestorePlan, String> {
    let roots = roots::game_roots(env, game);
    let target = target_from_roots(&roots);
    match entry.format {
        BackupFormat::Own | BackupFormat::LegacyScript => {
            let dir = entry.path.clone();
            let manifest = manifest::read_manifest(&dir).ok_or_else(|| "the backup's manifest is missing or unreadable".to_string())?;
            if !manifest.is_valid() {
                return Err("the backup's manifest has an unsupported version".into());
            }
            Ok(plan_from_manifest(&manifest, &dir, entry, &target))
        }
        BackupFormat::LegacyLudusavi => {
            let game_dir =
                if entry.path.is_dir() { entry.path.clone() } else { entry.path.parent().map(Path::to_path_buf).unwrap_or_default() };
            let list = legacy::read_mapping(&game_dir)?;
            let backup =
                list.into_iter().find(|b| b.name == entry.id).ok_or_else(|| "the old backup is no longer in mapping.yaml".to_string())?;
            Ok(plan_from_legacy(&backup, entry, &target))
        }
    }
}

fn temp_target(dst: &Path) -> PathBuf {
    let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    dst.with_file_name(format!(".{name}.heronite-saves-tmp-{}", uuid::Uuid::new_v4().simple()))
}

fn write_planned(f: &PlannedFile) -> io::Result<()> {
    let dst = &f.target;
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    match &f.source {
        SourceRef::Stored(src) => manifest::copy_file_atomic(src, dst),
        SourceRef::Legacy { backup, file } => {
            let tmp = temp_target(dst);
            let res = (|| {
                legacy::extract_to(backup, file, &tmp)?;
                heronite_platform::fs::rename_replacing(&tmp, dst)
            })();
            if res.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            res
        }
    }
}

/// Restores the selected files of `plan`, after copying what they replace
/// to the undo folder (`undo_root`, under `app_name`).
pub fn apply_restore(plan: &RestorePlan, undo_root: &Path, app_name: &str) -> Result<RestoreOutcome, String> {
    let Some(_guard) = InFlight::acquire() else {
        return Err(tr!("A backup is already being made.").into());
    };
    let selected: Vec<&PlannedFile> = plan.selected().collect();
    if selected.is_empty() {
        return Err(tr!("Choose at least one file to restore.").into());
    }
    let to_write: Vec<&PlannedFile> = selected.iter().copied().filter(|f| f.status != RestoreStatus::Unchanged).collect();
    let unchanged = selected.len() - to_write.len();
    if to_write.is_empty() {
        return Ok(RestoreOutcome { written: 0, unchanged, failed: Vec::new(), undo: None });
    }
    let targets: Vec<String> = to_write.iter().map(|f| f.target.to_string_lossy().into_owned()).collect();
    let record = undo::snapshot(undo_root, app_name, &plan.backup.title, &plan.backup.id, &targets).map_err(|e| format!("{e:#}"))?;
    let mut written = 0;
    let mut failed = Vec::new();
    for f in to_write {
        match write_planned(f) {
            Ok(()) => written += 1,
            Err(e) => failed.push((f.target.to_string_lossy().into_owned(), e.to_string())),
        }
    }
    Ok(RestoreOutcome { written, unchanged, failed, undo: Some(record) })
}

/// A copy of what a restore overwrites, to put it back.
pub mod undo {
    use std::fs;
    use std::path::{Path, PathBuf};

    use anyhow::{Context, Result};
    use serde::{Deserialize, Serialize};

    use crate::iso::iso_now;

    /// Undo copies kept per game.
    pub const KEEP: usize = 3;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct UndoEntry {
        pub target: String,
        /// File name of the copy in `files/`; `None`: the restore created it.
        pub stored: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct UndoRecord {
        /// The folder of this copy.
        #[serde(skip)]
        pub dir: PathBuf,
        pub created_at: String,
        /// Display title of the game and the backup restored.
        pub game_name: String,
        pub backup_id: String,
        pub entries: Vec<UndoEntry>,
    }

    fn game_key(app_name: &str) -> String {
        let key: String = app_name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        if key.is_empty() {
            "_".into()
        } else {
            key
        }
    }

    /// Copies the files at `targets` that exist and records the others.
    pub fn snapshot(root: &Path, app_name: &str, game_name: &str, backup_id: &str, targets: &[String]) -> Result<UndoRecord> {
        let game_dir = root.join(game_key(app_name));
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%3fZ").to_string();
        let dir = game_dir.join(&stamp);
        let written = write_snapshot(&dir, targets).and_then(|entries| {
            let record =
                UndoRecord { dir: dir.clone(), created_at: iso_now(), game_name: game_name.into(), backup_id: backup_id.into(), entries };
            fs::write(dir.join("undo.json"), serde_json::to_string_pretty(&record)?)?;
            Ok(record)
        });
        match written {
            Ok(record) => {
                prune(&game_dir);
                Ok(record)
            }
            // Without `undo.json` a partial copy is never listed nor pruned.
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    fn write_snapshot(dir: &Path, targets: &[String]) -> Result<Vec<UndoEntry>> {
        let files = dir.join("files");
        fs::create_dir_all(&files).with_context(|| format!("creating {}", files.display()))?;
        let mut entries = Vec::new();
        for (i, target) in targets.iter().enumerate() {
            let src = Path::new(target);
            let stored = if src.is_file() {
                let name = i.to_string();
                fs::copy(src, files.join(&name)).with_context(|| format!("copying {target}"))?;
                Some(name)
            } else {
                None
            };
            entries.push(UndoEntry { target: target.clone(), stored });
        }
        Ok(entries)
    }

    fn copies(game_dir: &Path) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = fs::read_dir(game_dir)
            .map(|it| it.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.join("undo.json").is_file()).collect())
            .unwrap_or_default();
        dirs.sort();
        dirs
    }

    fn prune(game_dir: &Path) {
        let dirs = copies(game_dir);
        for old in dirs.iter().take(dirs.len().saturating_sub(KEEP)) {
            if let Err(e) = fs::remove_dir_all(old) {
                log::warn!("could not remove the undo copy {}: {e}", old.display());
            }
        }
    }

    /// The newest undo copy of a game.
    pub fn latest(root: &Path, app_name: &str) -> Option<UndoRecord> {
        let dir = copies(&root.join(game_key(app_name))).pop()?;
        let mut record: UndoRecord = serde_json::from_str(&fs::read_to_string(dir.join("undo.json")).ok()?).ok()?;
        record.dir = dir;
        Some(record)
    }

    /// Puts the copied files back, deletes the ones the restore created, then
    /// drops the copy.
    pub fn undo(record: &UndoRecord) -> Result<usize> {
        let mut done = 0;
        for e in &record.entries {
            let target = Path::new(&e.target);
            match &e.stored {
                Some(name) => {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(record.dir.join("files").join(name), target).with_context(|| format!("restoring {}", e.target))?;
                    done += 1;
                }
                None if target.is_file() => {
                    fs::remove_file(target).with_context(|| format!("removing {}", e.target))?;
                    done += 1;
                }
                None => {}
            }
        }
        discard(record);
        Ok(done)
    }

    /// Deletes an undo copy.
    pub fn discard(record: &UndoRecord) {
        if let Err(e) = fs::remove_dir_all(&record.dir) {
            log::warn!("could not remove the undo copy {}: {e}", record.dir.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::DataPaths;

    fn entry(format: BackupFormat, id: &str, path: &Path) -> BackupEntry {
        BackupEntry {
            format,
            id: id.into(),
            path: path.to_path_buf(),
            when: "2026-01-01T00:00:00Z".into(),
            mode: "manual".into(),
            files: 0,
            bytes: 0,
            comment: String::new(),
            locked: false,
            app: "g".into(),
            title: "Game".into(),
        }
    }

    fn mfile(root: &str, rel: &str, bytes: &[u8]) -> manifest::ManifestFile {
        manifest::ManifestFile {
            root: root.into(),
            rel: rel.into(),
            size: bytes.len() as u64,
            mtime_ns: 0,
            sha256: manifest::sha256_bytes(bytes),
        }
    }

    /// `apply_restore` and the backup functions share one process-wide
    /// in-flight flag, so tests that take it run one at a time.
    fn in_flight_guard() -> std::sync::MutexGuard<'static, ()> {
        crate::saves::BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn plan_from_manifest_marks_new_replaced_unchanged_and_unresolved_files() {
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join("backup");
        let home = dir.path().join("home");
        fs::create_dir_all(&backup).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("same.sav"), b"same").unwrap();
        fs::write(home.join("diff.sav"), b"old").unwrap();

        let mf = Manifest {
            format: manifest::FORMAT,
            files: vec![
                mfile("home", "same.sav", b"same"),
                mfile("home", "diff.sav", b"new!"),
                mfile("home", "new.sav", b"created"),
                mfile("home", "../escape.sav", b"bad"),
                mfile("bogus", "x.sav", b"bad"),
            ],
            ..Default::default()
        };
        let target = RestoreTarget { home: Some(home.clone()), ..Default::default() };
        let plan = plan_from_manifest(&mf, &backup, &entry(BackupFormat::Own, "b1", &backup), &target);
        let status = |rel: &str| plan.files.iter().find(|f| f.target == home.join(rel)).map(|f| f.status);
        assert_eq!(status("same.sav"), Some(RestoreStatus::Unchanged));
        assert_eq!(status("diff.sav"), Some(RestoreStatus::Replaced));
        assert_eq!(status("new.sav"), Some(RestoreStatus::New));
        assert_eq!(plan.files.len(), 3);
        assert_eq!(plan.overwrites(), 1);
        assert_eq!(plan.unresolved.len(), 2, "{:?}", plan.unresolved);
        assert!(
            plan.unresolved.iter().any(|(display, why)| display == "home:../escape.sav" && why.contains("unsafe")),
            "{:?}",
            plan.unresolved
        );
        assert!(
            plan.unresolved.iter().any(|(display, why)| display == "bogus:x.sav" && why.contains("unsafe path")),
            "{:?}",
            plan.unresolved
        );

        let mut plan = plan;
        for f in &mut plan.files {
            if f.target == home.join("diff.sav") {
                f.selected = false;
            }
        }
        assert_eq!(plan.selected().count(), 2);
        assert_eq!(plan.overwrites(), 0);
    }

    #[test]
    fn plan_from_manifest_maps_each_root_and_rewrites_the_wine_user() {
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join("backup");
        fs::create_dir_all(&backup).unwrap();
        let prefix = dir.path().join("prefix");
        let install = dir.path().join("install");
        let userdata = dir.path().join("userdata");
        let home = dir.path().join("home");
        let absolute = dir.path().join("elsewhere/slot.sav");
        let absolute_str = absolute.to_string_lossy().into_owned();
        let mf = Manifest {
            format: manifest::FORMAT,
            files: vec![
                mfile("prefix", "drive_c/users/olduser/Documents/Game/slot.sav", b"a"),
                mfile("prefix", "drive_c/users/Public/shared.sav", b"b"),
                mfile("prefix", "drive_c/Game/config.sav", b"c"),
                mfile("install", "Saves/slot.sav", b"d"),
                mfile("userdata", "123/456/remote/s.sav", b"e"),
                mfile("home", ".local/share/Game/s.sav", b"f"),
                mfile("absolute", &absolute_str, b"g"),
            ],
            ..Default::default()
        };
        let target = RestoreTarget {
            prefix: Some(prefix.clone()),
            user: Some("steamuser".into()),
            install_dir: Some(install.clone()),
            steam_userdata: Some(userdata.clone()),
            home: Some(home.clone()),
            needs_prefix: true,
        };
        assert!(!target.missing_prefix());
        let plan = plan_from_manifest(&mf, &backup, &entry(BackupFormat::Own, "b1", &backup), &target);
        assert!(plan.unresolved.is_empty(), "{:?}", plan.unresolved);
        let targets: Vec<PathBuf> = plan.files.iter().map(|f| f.target.clone()).collect();
        assert_eq!(
            targets,
            vec![
                prefix.join("drive_c/users/steamuser/Documents/Game/slot.sav"),
                prefix.join("drive_c/users/Public/shared.sav"),
                prefix.join("drive_c/Game/config.sav"),
                install.join("Saves/slot.sav"),
                userdata.join("123/456/remote/s.sav"),
                home.join(".local/share/Game/s.sav"),
                absolute,
            ]
        );
        assert!(RestoreTarget { needs_prefix: true, ..Default::default() }.missing_prefix());
        assert!(!RestoreTarget { prefix: Some(prefix), needs_prefix: true, ..Default::default() }.missing_prefix());
    }

    #[test]
    fn plan_from_manifest_reports_missing_target_roots_as_unresolved() {
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join("backup");
        fs::create_dir_all(&backup).unwrap();
        let mf = Manifest {
            format: manifest::FORMAT,
            files: vec![mfile("prefix", "drive_c/a.sav", b"a"), mfile("absolute", "relative.sav", b"b")],
            ..Default::default()
        };
        let plan = plan_from_manifest(&mf, &backup, &entry(BackupFormat::Own, "b1", &backup), &RestoreTarget::default());
        assert!(plan.files.is_empty());
        assert_eq!(plan.unresolved.len(), 2, "{:?}", plan.unresolved);
        assert!(plan.unresolved.iter().any(|(display, why)| display == "prefix:drive_c/a.sav" && why.contains("prefix")));
        assert!(plan.unresolved.iter().any(|(display, why)| display == "relative.sav" && why.contains("absolute")));
    }

    #[test]
    fn plan_restore_reports_a_missing_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None };
        let backup = dir.path().join("empty backup");
        fs::create_dir_all(&backup).unwrap();
        let err = plan_restore(&env, &game, &entry(BackupFormat::Own, "b1", &backup)).unwrap_err();
        assert!(err.contains("manifest"), "{err}");
    }

    #[test]
    fn apply_restore_replaces_files_and_undo_puts_them_back() {
        let _serial = in_flight_guard();
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join("backup");
        let home = dir.path().join("home");
        let undo_root = dir.path().join("undo");
        fs::create_dir_all(backup.join("home")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("existing.sav"), b"old-bytes").unwrap();
        fs::write(backup.join("home/existing.sav"), b"new-bytes").unwrap();
        fs::write(backup.join("home/new.sav"), b"created").unwrap();

        let mf = Manifest {
            format: manifest::FORMAT,
            files: vec![mfile("home", "existing.sav", b"new-bytes"), mfile("home", "new.sav", b"created")],
            ..Default::default()
        };
        let target = RestoreTarget { home: Some(home.clone()), ..Default::default() };
        let plan = plan_from_manifest(&mf, &backup, &entry(BackupFormat::Own, "b1", &backup), &target);
        let outcome = apply_restore(&plan, &undo_root, "deadcell").unwrap();
        assert_eq!(outcome.written, 2);
        assert_eq!(outcome.unchanged, 0);
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        assert_eq!(fs::read(home.join("existing.sav")).unwrap(), b"new-bytes");
        assert_eq!(fs::read(home.join("new.sav")).unwrap(), b"created");

        let record = outcome.undo.expect("undo record");
        let stored: Vec<bool> = record.entries.iter().map(|e| e.stored.is_some()).collect();
        assert_eq!(stored, vec![true, false]);
        assert_eq!(undo::latest(&undo_root, "deadcell").as_ref(), Some(&record));

        let restored = undo::undo(&record).unwrap();
        assert_eq!(restored, 2);
        assert_eq!(fs::read(home.join("existing.sav")).unwrap(), b"old-bytes");
        assert!(!home.join("new.sav").exists());
        assert!(undo::latest(&undo_root, "deadcell").is_none());
    }

    #[test]
    fn apply_restore_skips_identical_files_and_requires_a_selection() {
        let _serial = in_flight_guard();
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join("backup");
        let home = dir.path().join("home");
        let undo_root = dir.path().join("undo");
        fs::create_dir_all(backup.join("home")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("same.sav"), b"same").unwrap();
        fs::write(backup.join("home/same.sav"), b"same").unwrap();
        let mf = Manifest { format: manifest::FORMAT, files: vec![mfile("home", "same.sav", b"same")], ..Default::default() };
        let target = RestoreTarget { home: Some(home.clone()), ..Default::default() };
        let plan = plan_from_manifest(&mf, &backup, &entry(BackupFormat::Own, "b1", &backup), &target);
        assert_eq!(plan.files[0].status, RestoreStatus::Unchanged);
        let outcome = apply_restore(&plan, &undo_root, "deadcell").unwrap();
        assert_eq!(outcome.written, 0);
        assert_eq!(outcome.unchanged, 1);
        assert!(outcome.undo.is_none());
        assert!(!undo_root.exists(), "no undo copy when nothing is written");

        let mut plan = plan;
        plan.files[0].selected = false;
        let err = apply_restore(&plan, &undo_root, "deadcell").unwrap_err();
        assert_eq!(err, heronite_i18n::tr!("Choose at least one file to restore."));
    }

    #[test]
    fn apply_restore_is_refused_while_another_backup_is_in_flight() {
        let _serial = in_flight_guard();
        let dir = tempfile::tempdir().unwrap();
        let _in_flight = InFlight::acquire().expect("in-flight flag should be free");
        let plan = RestorePlan {
            backup: entry(BackupFormat::Own, "b1", dir.path()),
            target: RestoreTarget::default(),
            files: Vec::new(),
            unresolved: Vec::new(),
        };
        let err = apply_restore(&plan, &dir.path().join("undo"), "deadcell").unwrap_err();
        assert_eq!(err, heronite_i18n::tr!("A backup is already being made."));
    }

    #[test]
    fn apply_restore_reports_missing_backup_files_without_touching_other_targets() {
        let _serial = in_flight_guard();
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join("backup");
        let home = dir.path().join("home");
        let undo_root = dir.path().join("undo");
        fs::create_dir_all(backup.join("home")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("good.sav"), b"old-good").unwrap();
        fs::write(backup.join("home/good.sav"), b"new-good").unwrap();
        fs::write(home.join("broken.sav"), b"keep-me").unwrap();
        // `broken.sav` is not stored in the backup folder, so writing it fails.

        let mf = Manifest {
            format: manifest::FORMAT,
            files: vec![mfile("home", "good.sav", b"new-good"), mfile("home", "broken.sav", b"new-broken")],
            ..Default::default()
        };
        let target = RestoreTarget { home: Some(home.clone()), ..Default::default() };
        let plan = plan_from_manifest(&mf, &backup, &entry(BackupFormat::Own, "b1", &backup), &target);
        let outcome = apply_restore(&plan, &undo_root, "deadcell").unwrap();
        assert_eq!(outcome.written, 1);
        assert_eq!(outcome.failed.len(), 1, "{:?}", outcome.failed);
        assert!(outcome.failed[0].0.ends_with("broken.sav"), "{:?}", outcome.failed);
        assert_eq!(fs::read(home.join("good.sav")).unwrap(), b"new-good");
        assert_eq!(fs::read(home.join("broken.sav")).unwrap(), b"keep-me");
        let leftovers: Vec<String> = fs::read_dir(&home)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains("heronite-saves-tmp") || n.contains("heronite-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "failed write left temp files: {leftovers:?}");

        let record = outcome.undo.expect("undo record");
        let undone = undo::undo(&record).unwrap();
        assert_eq!(undone, 2);
        assert_eq!(fs::read(home.join("good.sav")).unwrap(), b"old-good");
        assert_eq!(fs::read(home.join("broken.sav")).unwrap(), b"keep-me");
    }

    #[test]
    fn undo_keeps_only_the_three_newest_copies() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("undo");
        let mut dirs = Vec::new();
        for i in 0..4 {
            let record = undo::snapshot(&root, "game/one", "Game", &format!("b{i}"), &[]).unwrap();
            dirs.push(record.dir.clone());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!dirs[0].exists(), "oldest undo copy should be pruned");
        assert!(dirs[1].exists() && dirs[2].exists() && dirs[3].exists());
        let latest = undo::latest(&root, "game/one").unwrap();
        assert_eq!(latest.backup_id, "b3");
        assert!(undo::latest(&root, "other").is_none());
    }

    #[cfg(not(windows))]
    #[test]
    fn steam_running_detection_checks_app_id_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let proc_dir = dir.path().join("proc");
        fs::create_dir_all(proc_dir.join("1234")).unwrap();
        fs::write(proc_dir.join("1234/cmdline"), b"reaper\0SteamLaunch\0AppId=42\0--\0").unwrap();
        fs::create_dir_all(proc_dir.join("self")).unwrap();
        assert!(steam_game_running_in(&proc_dir, "42"));
        assert!(!steam_game_running_in(&proc_dir, "4"));
        assert!(!steam_game_running_in(&proc_dir, "420"));
        assert!(!steam_game_running_in(&proc_dir, ""));
        assert!(!steam_game_running_in(&dir.path().join("missing"), "42"));
    }

    #[test]
    fn legacy_restore_paths_map_drive_c_and_rewrite_the_wine_user() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let game_dir = dir.path().join("legacy game");
        let target = RestoreTarget { prefix: Some(prefix.clone()), user: Some("steamuser".into()), ..Default::default() };
        let backup = legacy::LegacyBackup {
            game_dir: game_dir.clone(),
            game_name: "Game".into(),
            name: "backup-1.zip".into(),
            when: "2026-01-01T00:00:00Z".into(),
            os: None,
            drives: vec![],
            files: vec![
                legacy::LegacyFile {
                    original: "/home/old/.wine/drive_c/users/olduser/Documents/Game/slot.sav".into(),
                    size: 4,
                    hash: "h".into(),
                },
                legacy::LegacyFile { original: "/opt/not-a-prefix/slot.sav".into(), size: 1, hash: String::new() },
            ],
        };
        let plan = plan_from_legacy(&backup, &entry(BackupFormat::LegacyLudusavi, "backup-1.zip", &game_dir), &target);
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].target, prefix.join("drive_c/users/steamuser/Documents/Game/slot.sav"));
        assert_eq!(plan.files[0].status, RestoreStatus::New);
        assert_eq!(plan.unresolved.len(), 1);
        assert!(plan.unresolved[0].1.contains("cannot map"), "{:?}", plan.unresolved);

        let no_prefix =
            plan_from_legacy(&backup, &entry(BackupFormat::LegacyLudusavi, "backup-1.zip", &game_dir), &RestoreTarget::default());
        assert!(no_prefix.files.is_empty());
        assert_eq!(no_prefix.unresolved.len(), 2);
    }
}
