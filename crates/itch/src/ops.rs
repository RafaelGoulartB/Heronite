//! Game operations through butler: install and update as download queue
//! jobs, the update check and uninstall.
//!
//! An install picks the folder as an install location of butler's (added
//! once per folder), asks for the game's downloads for this system and
//! queues the best one (`Install.Queue`); `Install.Perform` then downloads
//! and extracts it into `<folder>/<the game's slug>`, sending `Progress`.
//! A cancelled one is told to stop (`Install.Cancel`); its partial download
//! (`<folder>/downloads/<id>`) is deleted, and the queue's "Stop, delete
//! files" deletes the game's folder.

use std::path::Path;

use anyhow::{bail, Context, Result};
use heronite_data::proc::Cancel;
use heronite_data::{json_store, DataPaths};
use heronite_epic::manager::{Job, JobResult};
use heronite_epic::progress::Progress;
use heronite_epic::queue::{DmElement, ElementKind};
use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::butler::{self, Butler, Daemon, OnCancel};
use crate::{db, library};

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
        let queued = match el.kind {
            ElementKind::Install => queue_install(&mut daemon, game_id, account.profile_id, Path::new(&el.params.path))?,
            ElementKind::Update => match queue_update(&self.paths, &mut daemon, game_id, account.profile_id)? {
                Some(queued) => queued,
                // Already up to date.
                None => return Ok(()),
            },
        };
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
}

/// Queues the download of `game_id` butler plans for this system (the one
/// the install dialog showed, [`install_info`]) into `folder`.
fn queue_install(daemon: &mut Daemon, game_id: i64, profile_id: i64, folder: &Path) -> Result<Value> {
    std::fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
    let location = install_location(daemon, folder)?;
    let plan = daemon.call("Install.Plan", json!({ "gameId": game_id, "profileId": profile_id }))?;
    plan_info(&plan)?;
    let game = plan.get("game").filter(|g| !g.is_null()).cloned().context("itch.io has no such game")?;
    let build = plan.pointer("/info/build").cloned().unwrap_or(Value::Null);
    daemon.call(
        "Install.Queue",
        json!({ "game": game, "upload": plan["info"]["upload"], "build": build, "installLocationId": location, "reason": "install", "profileId": profile_id }),
    )
}

/// What installing a game takes, for the install dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallInfo {
    /// Bytes.
    pub download_size: u64,
    pub disk_size: u64,
    /// The download butler picks is a Windows one (on Linux it runs under Wine).
    pub windows: bool,
}

/// The download butler would install for this system (`Install.Plan`).
pub fn install_info(paths: &DataPaths, app_name: &str) -> Result<InstallInfo> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let butler = Butler::locate_or_install(paths)?;
    let (mut daemon, account) = library::signed_in(paths, &butler)?;
    let plan = daemon.call("Install.Plan", json!({ "gameId": game_id, "profileId": account.profile_id }))?;
    plan_info(&plan)
}

fn plan_info(plan: &Value) -> Result<InstallInfo> {
    let Some(info) = plan.get("info").filter(|i| !i.is_null()) else {
        bail!(tr!("This game has no download for this system"));
    };
    if let Some(why) = info.get("errorMessage").and_then(Value::as_str).filter(|m| !m.is_empty()) {
        bail!(why.to_string());
    }
    let size = |p: &str| info.pointer(p).and_then(Value::as_f64).filter(|v| *v > 0.).unwrap_or(0.) as u64;
    let download_size = size("/upload/size");
    let platforms = info.pointer("/upload/platforms");
    let has = |os: &str| platforms.and_then(|p| p.get(os)).is_some_and(|v| !v.is_null() && v != "");
    Ok(InstallInfo {
        download_size,
        disk_size: Some(size("/diskUsage/finalDiskUsage")).filter(|s| *s > 0).unwrap_or(download_size),
        windows: cfg!(windows) || (has("windows") && !has("linux")),
    })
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

/// Queues the newest download of the installed `game_id`; `None` when it has
/// none (up to date).
fn queue_update(paths: &DataPaths, daemon: &mut Daemon, game_id: i64, profile_id: i64) -> Result<Option<Value>> {
    let cave = installed_cave(paths, game_id)?;
    let found = daemon.call("CheckUpdate", json!({ "caveIds": [cave] }))?;
    let Some(choice) = found.pointer("/updates/0/choices/0") else { return Ok(None) };
    let queued = daemon.call(
        "Install.Queue",
        json!({ "caveId": cave, "reason": "update", "upload": choice["upload"], "build": choice["build"], "profileId": profile_id }),
    )?;
    Ok(Some(queued))
}

fn installed_cave(paths: &DataPaths, game_id: i64) -> Result<String> {
    let conn = db::open(paths)?.context(tr!("The game is not installed"))?;
    db::caves(&conn)?.into_iter().find(|c| c.game_id == game_id).map(|c| c.id).context(tr!("The game is not installed"))
}

/// butler's `Progress` (`progress` 0..1, `eta` seconds, `bps` bytes/s) as the
/// queue shows it.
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

/// butler removes the game's files (running its uninstaller when it has
/// one) and forgets it.
pub fn uninstall(paths: &DataPaths, app_name: &str) -> Result<()> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let cave = installed_cave(paths, game_id)?;
    let butler = Butler::locate_or_install(paths)?;
    let mut daemon = butler.start(paths)?;
    daemon.call("Uninstall.Perform", json!({ "caveId": cave }))?;
    drop(daemon);
    forget_update(paths, app_name);
    library::write_library(paths)?;
    Ok(())
}

/// Takes a game whose folder is gone off the installed games (butler
/// forgets it; with its folder still there, that would delete its files).
pub fn forget(paths: &DataPaths, app_name: &str) -> Result<()> {
    let game_id: i64 = app_name.parse().context("not an itch.io game")?;
    let conn = db::open(paths)?.context(tr!("The game is not installed"))?;
    let cave = db::caves(&conn)?.into_iter().find(|c| c.game_id == game_id).context(tr!("The game is not installed"))?;
    drop(conn);
    if cave.folder.exists() {
        bail!(tr!("The game's folder is still there: uninstall the game instead"));
    }
    let butler = Butler::locate_or_install(paths)?;
    let mut daemon = butler.start(paths)?;
    daemon.call("Uninstall.Perform", json!({ "caveId": cave.id, "hard": true }))?;
    drop(daemon);
    forget_update(paths, app_name);
    library::write_library(paths)?;
    Ok(())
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

/// Asks itch.io which installed games have a newer download, and keeps the
/// answer for [`cached_updates`].
pub fn check_updates(paths: &DataPaths, butler: &Butler) -> Result<Vec<String>> {
    let installed = match db::open(paths)? {
        Some(conn) => !db::caves(&conn)?.is_empty(),
        None => false,
    };
    if !installed {
        json_store::write(&updates_file(paths), &json!([]))?;
        return Ok(Vec::new());
    }
    let (mut daemon, _) = library::signed_in(paths, butler)?;
    let found = daemon.call("CheckUpdate", json!({}))?;
    let mut games: Vec<String> = found
        .get("updates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|u| u.pointer("/game/id").and_then(Value::as_i64))
        .map(|id| id.to_string())
        .collect();
    games.sort();
    games.dedup();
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

    #[test]
    fn butlers_progress_as_the_queue_shows_it() {
        let p = progress(&json!({ "progress": 0.25, "eta": 3725.4, "bps": 2097152.0 }));
        assert_eq!((p.percent, p.eta.as_str(), p.down_speed), (25., "01:02:05", 2.));
        let none = progress(&json!({}));
        assert_eq!((none.percent, none.eta.as_str()), (0., "00:00:00"));
    }

    #[test]
    fn the_install_plan_gives_the_sizes() {
        let plan = json!({"info": {"type": "archive", "upload": {"size": 850082169, "platforms": {"windows": "all"}},
            "diskUsage": {"finalDiskUsage": 2818784643_u64, "neededFreeSpace": 2818784643_u64, "accuracy": "computed"}}});
        assert_eq!(plan_info(&plan).unwrap(), InstallInfo { download_size: 850082169, disk_size: 2818784643, windows: true });
        let linux = json!({"info": {"upload": {"size": 10, "platforms": {"windows": "all", "linux": "all"}}}});
        let info = plan_info(&linux).unwrap();
        assert_eq!((info.disk_size, info.windows), (10, cfg!(windows)));
        assert!(plan_info(&json!({"info": null})).is_err());
        assert!(plan_info(&json!({"info": {"errorMessage": "No compatible uploads"}})).unwrap_err().to_string().contains("No compatible"));
    }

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
