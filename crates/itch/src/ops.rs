//! Game operations through butler: install and update as download queue jobs, the update check and uninstall.

use std::path::Path;

use anyhow::{bail, Context, Result};
use heronite_data::proc::Cancel;
use heronite_data::{json_store, DataPaths};
use heronite_epic::manager::{Job, JobResult};
use heronite_epic::progress::Progress;
use heronite_epic::queue::{DmElement, ElementKind};
use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::archive::{self, LocalZip};
use crate::butler::{self, Butler, Daemon, OnCancel};
use crate::db::{self, Cave};
use crate::files::{self, GameFile, Picks, System, Update};
use crate::{library, user};

/// Install and update jobs of the download queue.
pub struct ItchJob {
    pub paths: DataPaths,
}

impl Job for ItchJob {
    fn run(&self, el: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult {
        let result = self.perform(el, cancel, on_progress);
        if let Err(err) = library::write_library(&self.paths) {
            log::warn!("itch: rebuilding the library: {err:#}");
        }
        match result {
            Ok(()) => {
                forget_update(&self.paths, &el.params.app_name);
                JobResult::done()
            }
            Err(err) if butler::is_cancelled(&err) || cancel.is_requested() => JobResult::abort(),
            Err(err) => JobResult::error(format!("{err:#}")),
        }
    }
}

impl ItchJob {
    fn perform(&self, el: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<()> {
        let game_id: i64 = el.params.app_name.parse().context("not an itch.io game")?;
        let butler = Butler::locate_or_install(&self.paths)?;
        let (mut daemon, account) = library::signed_in(&self.paths, &butler)?;
        match el.kind {
            ElementKind::Install => {
                let folder = Path::new(&el.params.path);
                if let Some(local) = el.params.extra.get("itchLocalZip") {
                    let local: LocalZip = serde_json::from_value(local.clone())?;
                    anyhow::ensure!(local.profile_id == account.profile_id, tr!("The itch.io sign-in changed. Choose the file again."));
                    let upload = el.params.upload.context("missing itch.io upload")?;
                    let windows = el.params.platform_to_install.eq_ignore_ascii_case("windows");
                    return install_zip(&self.paths, &mut daemon, game_id, upload, &local, folder, windows, cancel, on_progress);
                }
                let profile = user::profile_lock(&self.paths)?;
                let (queued, kept) = queue_install(&self.paths, &mut daemon, game_id, account.profile_id, folder, el.params.upload)?;
                drop(profile);
                if let Err(err) = download(&mut daemon, &queued, cancel, on_progress) {
                    remove_unfinished(&self.paths, game_id, &queued, folder);
                    return Err(err);
                }
                let cave = queued.get("caveId").and_then(Value::as_str).unwrap_or_default();
                if let Err(err) = files::pick(&self.paths, game_id, cave, kept) {
                    log::warn!("itch: saving the installed file as the main one: {err:#}");
                }
                Ok(())
            }
            ElementKind::Update => {
                let caves = files::caves_of(&self.paths, game_id)?;
                anyhow::ensure!(!caves.is_empty(), tr!("The game is not installed"));
                let updates = find_updates(&self.paths, &mut daemon, &caves)?;
                let count = updates.len() as f64;
                for (i, update) in updates.into_iter().enumerate() {
                    let queued = queue_update(&mut daemon, update, account.profile_id)?;
                    let mut report = |p: Progress| on_progress(Progress { percent: (i as f64 * 100. + p.percent) / count, ..p });
                    download(&mut daemon, &queued, cancel, &mut report)?;
                }
                Ok(())
            }
        }
    }
}

/// Register the new folder using the same game and upload IDs as a downloaded install.
#[allow(clippy::too_many_arguments)]
fn install_zip(
    paths: &DataPaths,
    daemon: &mut Daemon,
    game_id: i64,
    upload: i64,
    local: &LocalZip,
    base: &Path,
    windows: bool,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    let selected = local.program.as_deref().map(archive::safe_relative).transpose()?;
    anyhow::ensure!(local.path.is_absolute(), "the archive path must be absolute");
    anyhow::ensure!(!files::caves_of(paths, game_id)?.iter().any(|c| c.upload_id == upload), tr!("This file is already installed"));
    std::fs::create_dir_all(base)?;
    let base = base.canonicalize()?;
    let location = install_location(daemon, &base)?;
    let folder = tempfile::Builder::new().prefix(&format!("itch-{game_id}-")).tempdir_in(&base)?;
    archive::extract(&local.path, folder.path(), cancel, |written, total| {
        progress(Progress {
            percent: if total == 0 { 0. } else { (written as f64 * 100. / total as f64).min(100.) },
            ..Default::default()
        });
    })?;
    anyhow::ensure!(
        selected.as_ref().is_none_or(|path| folder.path().join(path).is_file()),
        tr!("The selected program is missing from the ZIP")
    );
    #[cfg(unix)]
    if !windows {
        if let Some(relative) = &selected {
            use std::os::unix::fs::PermissionsExt as _;
            let program = folder.path().join(relative);
            let permissions = std::fs::metadata(&program)?.permissions();
            std::fs::set_permissions(program, std::fs::Permissions::from_mode(permissions.mode() | 0o100))?;
        }
    }
    let _profile = user::profile_lock(paths)?;
    anyhow::ensure!(!cancel.is_requested(), "archive extraction was canceled");
    anyhow::ensure!(
        db::account(paths).is_some_and(|account| account.profile_id == local.profile_id) && user::profiles(daemon)? == [local.profile_id],
        tr!("The itch.io sign-in changed. Choose the file again.")
    );
    let name = folder.path().file_name().context("missing install folder name")?.to_string_lossy();
    files::save_local(paths, folder.path(), selected, windows)?;
    let result = daemon.call(
        "Install.Adopt",
        json!({
            "gameId": game_id,
            "uploadId": upload,
            "installLocationId": location,
            "installFolderName": name,
            "profileId": local.profile_id
        }),
    );
    let adopted = match result {
        Ok(adopted) => {
            let _ = folder.keep();
            adopted
        }
        Err(err) => {
            // A transport failure or an unreadable database leaves adoption ambiguous.
            // Butler may also report an error after committing the cave.
            let registered = files::caves_of(paths, game_id).map_or(true, |caves| caves.iter().any(|cave| cave.folder == folder.path()));
            if registered || err.downcast_ref::<butler::RpcError>().is_none() {
                let folder = folder.keep();
                return Err(err).with_context(|| tr!("The extracted files are at {path}", path = folder.display()));
            }
            if let Err(cleanup) = files::forget_local(paths, folder.path()) {
                log::warn!("itch: forgetting the failed ZIP install: {cleanup:#}");
            }
            return Err(err);
        }
    };
    let cave = adopted.pointer("/cave/id").and_then(Value::as_str).context("missing adopted itch.io installation ID")?;
    if let Err(err) = files::pick(paths, game_id, cave, true) {
        log::warn!("itch: setting the adopted ZIP as the main install: {err:#}");
    }
    Ok(())
}

/// Downloads and installs what `Install.Queue` answered.
fn download(daemon: &mut Daemon, queued: &Value, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Result<()> {
    let id = queued.get("id").cloned().unwrap_or(Value::Null);
    let staging = queued.get("stagingFolder").and_then(Value::as_str).unwrap_or_default().to_string();
    let mut listener = OnCancel {
        cancel,
        on_note: |method: &str, params: &Value| {
            if method == "Progress" {
                on_progress(progress(params));
            }
        },
    };
    let done = daemon.call_with(
        "Install.Perform",
        json!({ "id": id, "stagingFolder": staging }),
        &mut listener,
        Some(("Install.Cancel", json!({ "id": id }))),
    );
    if done.is_err() && !staging.is_empty() {
        // A new attempt downloads into a folder of its own; butler's
        // `downloads` folder goes too once empty.
        let _ = std::fs::remove_dir_all(&staging);
        if let Some(parent) = Path::new(&staging).parent().filter(|p| p.ends_with("downloads")) {
            let _ = std::fs::remove_dir(parent);
        }
    }
    done.map(|_| ())
}

/// Deletes the folder of a new install that did not finish. butler names it after no folder there was (`game`, then `game 2`), so it
/// is this attempt's own, and a next one makes another. The queue does not know that name: only this deletes it.
fn remove_unfinished(paths: &DataPaths, game_id: i64, queued: &Value, location: &Path) {
    let Some(folder) = queued.get("installFolder").and_then(Value::as_str).map(Path::new) else { return };
    // Cancelled just as it finished: installed.
    let installed = files::caves_of(paths, game_id).map_or(true, |caves| caves.iter().any(|c| c.folder == folder));
    if installed || folder.parent() != Some(location) || !folder.is_dir() {
        return;
    }
    if let Err(err) = std::fs::remove_dir_all(folder) {
        log::warn!("itch: deleting the unfinished install in {}: {err}", folder.display());
    }
}

/// Queues the download of a file of `game_id` (`upload`, else the suggested one) into `folder`. Also whether it stays that file:
/// one chosen over the suggested one, or next to another install.
fn queue_install(
    paths: &DataPaths,
    daemon: &mut Daemon,
    game_id: i64,
    profile_id: i64,
    folder: &Path,
    upload: Option<i64>,
) -> Result<(Value, bool)> {
    let caves = files::caves_of(paths, game_id)?;
    if upload.is_some_and(|id| caves.iter().any(|c| c.upload_id == id)) {
        bail!(tr!("This file is already installed"));
    }
    std::fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
    let location = install_location(daemon, folder)?;
    let found = files::fetch_locked(paths, daemon, game_id, profile_id)?;
    let game = found.get("game").filter(|g| !g.is_null()).cloned().context("itch.io has no such game")?;
    let uploads = files::candidates(&found, cfg!(windows));
    let picked = find_file(&uploads, upload)?;
    let kept = !caves.is_empty() || files::id_of(picked) != uploads.first().and_then(files::id_of);
    // Without a build, butler takes the file's latest one.
    let queued = daemon.call(
        "Install.Queue",
        json!({ "game": game, "upload": picked, "installLocationId": location, "reason": "install", "profileId": profile_id }),
    )?;
    Ok((queued, kept))
}

/// The file `id` of `uploads`, else the suggested one.
fn find_file(uploads: &[Value], id: Option<i64>) -> Result<&Value> {
    match id {
        Some(id) => {
            uploads.iter().find(|u| files::id_of(u) == Some(id)).context(tr!("itch.io no longer has this file: choose another one"))
        }
        None => uploads.first().context(tr!("This game has no download for this system")),
    }
}

/// What installing a game takes, for the install dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallInfo {
    /// The files to choose from, the suggested one first.
    pub files: Vec<GameFile>,
    /// The file (its id) the rest is about.
    pub file: i64,
    /// Bytes.
    pub download_size: u64,
    pub disk_size: u64,
    /// The file is a Windows one (on Linux it runs under Wine).
    pub windows: bool,
    /// Why this file cannot be installed; another one may.
    pub problem: Option<String>,
    /// The account whose upload list this install was planned against.
    pub profile_id: i64,
    pub external: bool,
}

/// An upload listing, optionally with the estimated download and install size.
pub fn install_info(paths: &DataPaths, app_name: &str, file: Option<i64>, estimate_download: bool) -> Result<InstallInfo> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let butler = Butler::locate_or_install(paths)?;
    let _profile = user::profile_lock(paths)?;
    let (mut daemon, account) = library::signed_in_locked(paths, &butler)?;
    let uploads = files::candidates(&files::fetch_locked(paths, &mut daemon, game_id, account.profile_id)?, cfg!(windows));
    let upload = find_file(&uploads, file)?;
    let id = files::id_of(upload).context("itch.io gave a file without an id")?;
    let external = cfg!(target_os = "linux")
        && upload.get("storage").and_then(Value::as_str).is_some_and(|storage| storage.eq_ignore_ascii_case("external"));
    let plan = if external || !estimate_download { Ok(Value::Null) } else { daemon.call("Install.PlanUpload", json!({ "uploadId": id })) };
    let mut info = plan_info(files::game_files(&uploads), id, plan);
    info.profile_id = account.profile_id;
    info.external = external;
    Ok(info)
}

fn plan_info(files: Vec<GameFile>, file: i64, plan: Result<Value>) -> InstallInfo {
    let (info, problem) = match plan {
        Ok(mut plan) => {
            let info = plan["info"].take();
            let why = info.get("errorMessage").and_then(Value::as_str).filter(|m| !m.is_empty()).map(str::to_string);
            (info, why)
        }
        Err(err) => (Value::Null, Some(format!("{err:#}"))),
    };
    let picked = files.iter().find(|f| f.id == file);
    let download_size = picked.map_or(0, |f| f.size);
    let on_disk = info.pointer("/diskUsage/finalDiskUsage").and_then(Value::as_f64).filter(|s| *s > 0.).map(|s| s as u64);
    InstallInfo {
        file,
        download_size,
        disk_size: on_disk.unwrap_or(download_size),
        windows: cfg!(windows) || picked.is_some_and(|f| f.system == Some(System::Windows)),
        problem,
        files,
        profile_id: 0,
        external: false,
    }
}

/// The id of butler's install location at `folder`, added when it has none.
fn install_location(daemon: &mut Daemon, folder: &Path) -> Result<String> {
    let path = folder.to_string_lossy();
    let list = daemon.call("Install.Locations.List", json!({}))?;
    let same = |l: &&Value| l.get("path").and_then(Value::as_str).is_some_and(|p| Path::new(p) == folder);
    if let Some(id) = list.get("installLocations").and_then(Value::as_array).into_iter().flatten().find(same).and_then(|l| l.get("id")) {
        return Ok(id.as_str().unwrap_or_default().to_string());
    }
    let id = format!("heronite-{}", chrono::Utc::now().timestamp_millis());
    daemon.call("Install.Locations.Add", json!({ "id": id, "path": path }))?;
    Ok(id)
}

/// The updates itch.io has for `caves` (none: up to date).
fn find_updates(paths: &DataPaths, daemon: &mut Daemon, caves: &[Cave]) -> Result<Vec<Update>> {
    let picks = Picks::read(paths);
    let ids: Vec<&str> = caves.iter().filter(|c| !picks.is_local(c)).map(|c| c.id.as_str()).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let found = daemon.call("CheckUpdate", json!({ "caveIds": ids }))?;
    Ok(files::updates(&found, caves, &picks))
}

fn queue_update(daemon: &mut Daemon, update: Update, profile_id: i64) -> Result<Value> {
    daemon.call(
        "Install.Queue",
        json!({ "caveId": update.cave, "reason": "update", "upload": update.upload, "build": update.build, "profileId": profile_id }),
    )
}

/// butler's `Progress` (`progress` 0..1, `eta` seconds, `bps` bytes/s) as the queue shows it.
fn progress(params: &Value) -> Progress {
    let num = |k: &str| params.get(k).and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.).unwrap_or(0.);
    let eta = num("eta") as u64;
    Progress {
        percent: (num("progress") * 100.).min(100.),
        eta: format!("{:02}:{:02}:{:02}", eta / 3600, eta % 3600 / 60, eta % 60),
        down_speed: num("bps") / (1024. * 1024.),
        ..Default::default()
    }
}

/// butler deletes an installed file of the game (running its uninstaller when it has one) and forgets it: the install `cave`,
/// else all of them.
pub fn uninstall(paths: &DataPaths, app_name: &str, cave: Option<&str>) -> Result<()> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let caves = files::caves_of(paths, game_id)?;
    let (gone, left): (Vec<_>, Vec<_>) = caves.into_iter().partition(|c| cave.is_none_or(|id| c.id == id));
    anyhow::ensure!(!gone.is_empty(), tr!("The game is not installed"));
    let done = forget_caves(paths, &gone);
    // The next check tells which of the installs left has an update.
    if left.is_empty() {
        forget_update(paths, app_name);
    }
    library::write_library(paths)?;
    done
}

/// `Uninstall.Perform` for each of `caves`; one whose folder is gone is only forgotten.
fn forget_caves(paths: &DataPaths, caves: &[Cave]) -> Result<()> {
    let butler = Butler::locate_or_install(paths)?;
    let mut daemon = butler.start(paths)?;
    for cave in caves {
        daemon.call("Uninstall.Perform", json!({ "caveId": cave.id, "hard": !cave.folder.exists() }))?;
        files::unpick(paths, std::slice::from_ref(cave));
    }
    Ok(())
}

/// Takes a game whose folder is gone off the installed games (butler forgets it; with its folder still there, that would delete
/// its files). Its other installs stay: one may be on a drive that is not connected now.
pub fn forget(paths: &DataPaths, app_name: &str) -> Result<()> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let caves = files::caves_of(paths, game_id)?;
    let (main, others) = caves.split_first().context(tr!("The game is not installed"))?;
    if main.folder.exists() {
        bail!(tr!("The game's folder is still there: uninstall the game instead"));
    }
    let done = forget_caves(paths, std::slice::from_ref(main));
    if others.is_empty() {
        forget_update(paths, app_name);
    }
    library::write_library(paths)?;
    done
}

fn updates_file(paths: &DataPaths) -> std::path::PathBuf {
    paths.itch_db().with_file_name("updates.json")
}

/// The games with an update found by the last [`check_updates`].
pub fn cached_updates(paths: &DataPaths) -> Vec<String> {
    json_store::read_value(&updates_file(paths))
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Asks itch.io which installed games have a newer download, and keeps the answer for [`cached_updates`].
pub fn check_updates(paths: &DataPaths, butler: &Butler) -> Result<Vec<String>> {
    let caves = match db::open(paths)? {
        Some(conn) => db::caves(&conn)?,
        None => Vec::new(),
    };
    if caves.is_empty() {
        json_store::write(&updates_file(paths), &json!([]))?;
        return Ok(Vec::new());
    }
    let (mut daemon, account) = library::signed_in(paths, butler)?;
    let mut games: Vec<String> = find_updates(paths, &mut daemon, &caves)?.iter().map(|u| u.game_id.to_string()).collect();
    games.sort();
    games.dedup();
    let _profile = user::profile_lock(paths)?;
    // Signed out while itch.io was asked: no update is known then.
    if db::account(paths).is_none_or(|a| a.profile_id != account.profile_id) {
        return Ok(Vec::new());
    }
    json_store::write(&updates_file(paths), &json!(games))?;
    Ok(games)
}

/// No update is known any more (signed out).
pub(crate) fn forget_updates(paths: &DataPaths) {
    if updates_file(paths).exists() {
        if let Err(err) = json_store::write(&updates_file(paths), &json!([])) {
            log::warn!("itch: clearing the updates: {err:#}");
        }
    }
}

fn forget_update(paths: &DataPaths, app_name: &str) {
    let mut games = cached_updates(paths);
    if games.iter().any(|g| g == app_name) {
        games.retain(|g| g != app_name);
        if let Err(err) = json_store::write(&updates_file(paths), &json!(games)) {
            log::warn!("itch: saving the updates: {err:#}");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn write_updates(paths: &DataPaths, games: &[&str]) {
        json_store::write(&updates_file(paths), &json!(games)).unwrap();
    }

    #[test]
    fn updates_are_kept_until_installed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert!(cached_updates(&paths).is_empty());
        json_store::write(&updates_file(&paths), &json!(["10", "20"])).unwrap();
        forget_update(&paths, "10");
        assert_eq!(cached_updates(&paths), ["20"]);
    }
}
