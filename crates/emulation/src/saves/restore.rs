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

#[cfg(any(not(windows), test))]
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
