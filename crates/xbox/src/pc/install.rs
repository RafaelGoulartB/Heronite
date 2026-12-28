use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{anyhow, ensure, Result};
use heronite_data::install_health::{is_path_storage_unavailable, MountCache, Mounts};
use heronite_data::models::LocalMetaFile;
use heronite_data::proc::{Cancel, Run};
use heronite_data::xbox::PcRecord;
use heronite_data::{game_config, install_size, json_store, sideload, xbox, DataPaths};
use heronite_i18n::tr;
use heronite_launch::xbox::pc::{client, default_prefix, market, root};
use heronite_launch::{Probe, SystemProbe};
use heronite_platform::flatpak;

use super::library::{download_bytes, game_key, installed, pending, record, refresh};
use super::{busy, checked, signed_in, SESSION};

// The per-game lock also covers retries and removals from another instance.
fn product(paths: &DataPaths, app: &str) -> Result<(String, u64, File)> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let meta = metas.games.get(app).filter(|m| m.app_name == app);
    let id = meta.and_then(xbox::product_id).ok_or_else(|| anyhow!(tr!("This game has no install action.")))?.to_ascii_uppercase();
    let locks = root(paths).join("locks");
    fs::create_dir_all(&locks)?;
    let lock = File::options().write(true).create(true).truncate(false).open(locks.join(&id))?;
    lock.try_lock().map_err(|_| anyhow!(tr!("Another operation is running for this game")))?;
    Ok((id, meta.and_then(download_bytes).unwrap_or(0), lock))
}

fn clear_records(paths: &DataPaths, id: &str) -> Result<()> {
    for file in [pending(paths, id), installed(paths, id)] {
        if let Err(e) = fs::remove_file(file) {
            if e.kind() != ErrorKind::NotFound {
                return Err(e.into());
            }
        }
    }
    Ok(())
}

pub fn forget(paths: &DataPaths, app: &str) -> Result<()> {
    let _session = SESSION.try_read().map_err(|_| busy())?;
    let (id, _, _lock) = product(paths, app)?;
    ensure!(record(paths, &id)?.is_none_or(|r| !r.owned()), "{}", tr!("Invalid install path"));
    clear_records(paths, &id)?;
    refresh(paths, Vec::new())?;
    Ok(())
}

// While checking for links, remember the inode, length and change time of
// each file. A failed update may have touched only its temporary container.
type Snapshot = Vec<(u64, u64, i64, i64)>;

fn check_tree(dir: &Path, cancel: &Cancel) -> Result<Snapshot> {
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(folder) = dirs.pop() {
        for entry in fs::read_dir(&folder)? {
            ensure!(!cancel.is_requested(), "cancelled");
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                dirs.push(entry.path());
            } else {
                ensure!(metadata.is_file() && metadata.nlink() == 1, "{}", tr!("Invalid install path"));
                if folder != dir || entry.file_name() != xbox::PC_PARTIAL {
                    files.push((metadata.ino(), metadata.len(), metadata.ctime(), metadata.ctime_nsec()));
                }
            }
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn prepare(paths: &DataPaths, id: &str, folder: &Path) -> Result<PcRecord> {
    let invalid = tr!("Invalid install path");
    let reconnect = tr!("Reconnect the drive where this game is installed.");
    ensure!(folder.is_absolute() && folder.parent().is_some() && !folder.components().any(|c| c == Component::ParentDir), "{invalid}");
    if let Some(row) = record(paths, id)? {
        ensure!(row.owned(), "{reconnect}");
        ensure!(row.dir == folder || row.dir.parent() == Some(folder), "{invalid}");
        return Ok(row);
    }
    // A stale retry can still point directly at a replaced game folder.
    let leaf = id.to_ascii_lowercase();
    ensure!(folder.file_name().and_then(|s| s.to_str()) != Some(leaf.as_str()), "{invalid}");
    let dir = folder.join(leaf);
    ensure!(install_size::walkable(&dir, heronite_platform::dirs::home().as_deref()), "{invalid}");
    let mounts = Mounts::current();
    ensure!(!is_path_storage_unavailable(&dir, None, &mounts), "{reconnect}");
    let reservation = getrandom::u64().map_err(|_| anyhow!("{invalid}"))?;
    let row = PcRecord { product_id: id.to_owned(), dir, reservation, installed_at: None, executable: None };
    fs::create_dir_all(folder)?;
    // Always claim a new leaf. Never adopt an existing folder, even an empty one.
    fs::create_dir(&row.dir)?;
    let tag = xbox::pc_marker(&row.dir, reservation);
    if let Err(e) = File::create_new(&tag) {
        let _ = fs::remove_dir(&row.dir);
        return Err(e.into());
    }
    if let Err(e) = clear_records(paths, id).and_then(|()| json_store::write(&pending(paths, id), &row)) {
        let _ = fs::remove_file(&tag);
        let _ = fs::remove_dir(&row.dir);
        return Err(e);
    }
    // Partial installs aren't included in the normal mount scan yet.
    let mut cache = MountCache::load(paths);
    cache.observe(&game_key(id), &row.dir, &mounts);
    cache.save(paths);
    Ok(row)
}

fn transfer(mut cmd: Command, row: &PcRecord, total: u64, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64, u64)) -> Result<()> {
    let dir = &row.dir;
    let final_path = dir.join(xbox::PC_CONTAINER);
    let old = match File::open(&final_path) {
        Ok(file) => Some(file),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    cmd.args(["streaming", &row.product_id]).arg(dir).args(["--market", &market()]);
    let partial = dir.join(xbox::PC_PARTIAL);
    let fresh = partial.symlink_metadata().is_err_and(|e| e.kind() == ErrorKind::NotFound);
    let mut refusal = None;
    let mut error = tr!("Could not install this Xbox game.");
    let mut on_line = |line: &str| {
        // Do not pass through raw account details or signed URLs.
        let line = line.trim_start();
        if line.starts_with("not entitled to this content") || line.starts_with("Package was not found, is it owned by the user?") {
            refusal = Some(tr!("Check that you own this game or have an active Game Pass subscription."));
        } else if line.starts_with("not enough free disk space on ") {
            refusal = Some(tr!("Not enough disk space"));
        } else if line.starts_with("No .msixvc file found") {
            error = tr!("Could not verify the Xbox package. Try again later.");
        }
    };
    // Upstream hides its progress bar on pipes. Estimate first downloads
    // from files on disk. An update's changed bytes are unknown.
    let size = || {
        let start = Instant::now();
        install_size::folder_bytes(dir, &|| cancel.is_requested() || start.elapsed() > Duration::from_millis(200))
    };
    let base = if old.is_none() { size() } else { None };
    let progress = RefCell::new(progress);
    let last = Cell::new(Instant::now());
    let poll = || {
        if let Some(base) = base.filter(|_| last.get().elapsed() >= Duration::from_secs(3)) {
            if let Some(now) = size() {
                progress.borrow_mut()(now.min(total.saturating_sub(1)), total, now.saturating_sub(base));
            }
            last.set(Instant::now());
        }
        false
    };
    ensure!(!cancel.is_requested(), "cancelled");
    ensure!(row.owned(), "{}", tr!("Invalid install path"));
    let result = Run::new().cancel(cancel).poll(&poll).no_capture().on_line(&mut on_line).run(&mut flatpak::host(cmd))?;
    if let Some(message) = refusal {
        // These checks happen before streaming writes any game files, but
        // the CLI may already have opened a temporary container.
        if fresh && row.installed_at.is_none() && row.owned() {
            let _ = fs::remove_file(partial);
        }
        return Err(anyhow!(message));
    }
    checked(&result, error)?;
    // Some failures return success. A successful streaming run always
    // replaces the old container, which we hold open to prevent inode reuse.
    ensure!(row.owned() && xbox::pc_game_files(dir), "{error}");
    if let Some(file) = old {
        let before = file.metadata()?;
        let after = final_path.symlink_metadata()?;
        ensure!((before.dev(), before.ino()) != (after.dev(), after.ino()), "{error}");
    }
    progress.into_inner()(total, total, base.and_then(|n| size().map(|bytes| bytes.saturating_sub(n))).unwrap_or(0));
    Ok(())
}

pub fn install(paths: &DataPaths, app: &str, folder: &Path, cancel: &Cancel, progress: &mut dyn FnMut(u64, u64, u64)) -> Result<()> {
    let _session = SESSION.try_read().map_err(|_| busy())?;
    ensure!(signed_in(paths), "{}", tr!("Sign in to Xbox in Stores and apps to play this game."));
    ensure!(!cancel.is_requested(), "cancelled");
    let (id, total, _lock) = product(paths, app)?;
    let cmd = client(paths)?;
    let mut row = prepare(paths, &id, folder)?;
    let before = check_tree(&row.dir, cancel)?;
    let partial = row.dir.join(xbox::PC_PARTIAL);
    let updating = row.installed_at.is_some() && xbox::pc_game_files(&row.dir);
    if row.installed_at.is_none() && partial.is_file() && !row.dir.join(xbox::PC_CONTAINER).try_exists()? {
        // Streaming reuses only a completed container. An initial download
        // starts over and needs the space occupied by the previous attempt.
        clear_files(&row)?;
    }
    let result = transfer(cmd, &row, total, cancel, progress);
    if result.is_ok() {
        if row.installed_at.is_none() {
            let settings = game_config::game_overrides(paths, app);
            if settings.get("winePrefix").and_then(|v| v.as_str()).is_none_or(|s| s.trim().is_empty()) {
                game_config::set_game_setting(paths, app, &SystemProbe.home(), "winePrefix", default_prefix(paths, &id).into())?;
            }
        }
        row.executable = crate::files::pc_executable(&row.dir);
        row.installed_at = Some(chrono::Utc::now().to_rfc3339());
        json_store::write(&installed(paths, &id), &row)?;
        let _ = fs::remove_file(pending(paths, &id));
    } else if updating && row.owned() && partial.is_file() {
        // Even a cancelled request can leave a new partial before writing
        // any blocks. Keep the installed game playable only if unchanged.
        if check_tree(&row.dir, &Cancel::default()).is_ok_and(|after| after == before) {
            let _ = fs::remove_file(partial);
        }
    } else if row.installed_at.is_none() && row.owned() {
        // A refusal before the first block leaves nothing to retry.
        let tag = xbox::pc_marker(&row.dir, row.reservation);
        if fs::read_dir(&row.dir)?.all(|e| e.is_ok_and(|e| e.path() == tag)) {
            let _ = fs::remove_file(tag);
            let _ = fs::remove_dir(&row.dir);
            let _ = fs::remove_file(pending(paths, &id));
        }
    }
    let snapshot = refresh(paths, Vec::new());
    result?;
    snapshot?;
    Ok(())
}

pub fn uninstall(paths: &DataPaths, app: &str) -> Result<()> {
    let _session = SESSION.try_read().map_err(|_| busy())?;
    let (id, _, _lock) = product(paths, app)?;
    let invalid = tr!("Invalid install path");
    let game = sideload::find_game(paths, app)?.unwrap_or_default();
    let dir = game["install"]["install_path"].as_str().map(Path::new);
    let row = record(paths, &id)?.ok_or_else(|| anyhow!("{invalid}"))?;
    ensure!(Some(row.dir.as_path()) == dir && row.owned(), "{invalid}");
    clear_files(&row)?;
    fs::remove_file(xbox::pc_marker(&row.dir, row.reservation))?;
    fs::remove_dir(&row.dir)?;
    clear_records(paths, &id)?;
    refresh(paths, Vec::new())?;
    Ok(())
}

// Keep the reservation in place until removal succeeds so it can be retried.
fn clear_files(row: &PcRecord) -> Result<()> {
    ensure!(row.owned(), "{}", tr!("Invalid install path"));
    let tag = xbox::pc_marker(&row.dir, row.reservation);
    for entry in fs::read_dir(&row.dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else if entry.path() != tag {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
