//! The covers store extensions give on their own server (`cover` in `store.sync`): `store.sync`
//! only notes them in the games' overlay entries ([`EXT_COVER_KEY`]); one thread fetches the
//! missing ones afterwards, one at a time, through the extension's brokers
//! ([`heronite_ext::store_download::fetch_cover`]), into `<its data folder>/covers/`. It runs after
//! each sync and once a store extension runs (at start, or when one is turned on). A cover that fails is logged once and
//! noted as `failed` in its record, which the next sync clears: it is tried again then, never in a
//! loop (and meanwhile the automatic cover search may give the game one).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use heronite_data::art::EXT_COVER_KEY;
use heronite_data::models::{LocalGameMeta, LocalMetaFile};
use heronite_data::{json_store, DataPaths};
use heronite_ext::store_download::{cover_stem, existing_cover, fetch_cover, CoverError, DownloadError, DownloadTarget, COVERS_DIR};
use heronite_ext::{ExtStore, StoreCover};
use serde_json::{json, Value};

use super::library_host::AppLibraryHost;
use super::ExtAppAction;

/// How many covers are fetched before they are written and the library is read again.
const BATCH: usize = 50;
/// A sync right after the start (or another one) joins the same run.
const SETTLE: Duration = Duration::from_secs(2);
/// How long a cover waits for its slot in the extension's rate, at most, before it waits for the next run.
const RATE_WAITS: u32 = 30;

enum Kick {
    /// A store extension runs: every store's missing covers.
    Start,
    /// The store extension synced: its missing covers (the sync cleared their failures).
    Synced(String),
}

static WORKER: OnceLock<Mutex<Sender<Kick>>> = OnceLock::new();

/// A store extension runs (the first time only: a later call does nothing).
pub(super) fn started(host: &AppLibraryHost) {
    static ONCE: OnceLock<()> = OnceLock::new();
    if ONCE.set(()).is_ok() {
        send(host, Kick::Start);
    }
}

/// `ext_id` synced its store.
pub(super) fn synced(host: &AppLibraryHost, ext_id: &str) {
    send(host, Kick::Synced(ext_id.to_owned()));
}

fn send(host: &AppLibraryHost, kick: Kick) {
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let (paths, actions) = (host.paths.clone(), host.actions());
        if let Err(e) = std::thread::Builder::new().name("ext-store-covers".into()).spawn(move || run(&paths, &actions, &rx)) {
            log::warn!("the store covers' thread did not start: {e}");
        }
        Mutex::new(tx)
    });
    let _ = worker.lock().unwrap_or_else(|e| e.into_inner()).send(kick);
}

/// The fetched cover of the store game `meta`, if it has one.
pub(super) fn fetched_file(meta: &LocalGameMeta) -> Option<String> {
    meta.extra.get(EXT_COVER_KEY)?.get("file")?.as_str().map(str::to_owned)
}

/// Deletes fetched covers (a file of a `covers` folder only; a link is removed, never followed).
pub(super) fn remove_files(files: &[String]) {
    for file in files {
        let path = Path::new(file);
        let ours = path.parent().and_then(Path::file_name).is_some_and(|n| n == COVERS_DIR);
        if !ours || !std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_dir()) {
            continue;
        }
        if let Err(e) = std::fs::remove_file(path) {
            log::warn!("removing the store cover {}: {e}", path.display());
        }
    }
}

/// Where the fetched covers of `ext_id` are.
fn covers_dir(paths: &DataPaths, ext_id: &str) -> Option<PathBuf> {
    ExtStore::new(&paths.root).data_dir(ext_id).ok().map(|d| d.join(COVERS_DIR))
}

/// A cover to fetch, or to note (its file is there already).
struct Wanted {
    ext_id: String,
    app_name: String,
    cover: StoreCover,
    /// The `coverUrl` the store gave beside it: the game's art it may replace.
    cover_url: Option<String>,
    dir: PathBuf,
    stem: String,
}

/// A cover in place: its game, the address it came from, the file.
struct Fetched {
    app_name: String,
    url: String,
    file: PathBuf,
    dir: PathBuf,
    cover_url: Option<String>,
}

fn run(paths: &DataPaths, actions: &UnboundedSender<ExtAppAction>, rx: &Receiver<Kick>) {
    while let Ok(first) = rx.recv() {
        std::thread::sleep(SETTLE);
        let kicks: Vec<Kick> = std::iter::once(first).chain(rx.try_iter()).collect();
        let all = kicks.iter().any(|k| matches!(k, Kick::Start));
        let synced: HashSet<&str> = kicks.iter().filter_map(|k| if let Kick::Synced(id) = k { Some(id.as_str()) } else { None }).collect();
        let Some(manager) = super::store_download::running_manager() else { continue };
        let wanted = match wanted(paths, |ext| all || synced.contains(ext)) {
            Ok(w) => w,
            Err(e) => {
                log::warn!("store covers: the library could not be read: {e}");
                continue;
            }
        };
        let mut by_ext: HashMap<String, Vec<Wanted>> = HashMap::new();
        for w in wanted {
            by_ext.entry(w.ext_id.clone()).or_default().push(w);
        }
        for (ext_id, list) in by_ext {
            'batches: for batch in list.chunks(BATCH) {
                let (mut done, mut failed) = (Vec::new(), Vec::new());
                for w in batch {
                    // Turned off or removed meanwhile: what is left waits for its next run.
                    let Some(ctx) = manager.broker().context(&ext_id) else {
                        log::info!("extension {ext_id} is off or was removed: its covers are not fetched");
                        write_fetched(paths, actions, &done, &failed);
                        break 'batches;
                    };
                    let file = match existing_cover(&w.dir, &w.stem) {
                        Some(file) => Ok(file),
                        None => fetch_waiting(&DownloadTarget::of(&ctx), w),
                    };
                    match file {
                        Ok(file) => done.push(Fetched {
                            app_name: w.app_name.clone(),
                            url: w.cover.url.clone(),
                            file,
                            dir: w.dir.clone(),
                            cover_url: w.cover_url.clone(),
                        }),
                        Err(e) => {
                            let address = heronite_package::net::shown(&w.cover.url);
                            log::warn!("{}: the cover {address} of extension {ext_id} was not fetched: {e}", w.app_name);
                            failed.push((w.app_name.clone(), w.cover.url.clone()));
                        }
                    }
                }
                write_fetched(paths, actions, &done, &failed);
            }
        }
    }
}

/// [`fetch_cover`], waiting for a slot of the extension's rate when it has none in time.
fn fetch_waiting(t: &DownloadTarget<'_>, w: &Wanted) -> Result<PathBuf, CoverError> {
    let mut waits = 0;
    loop {
        match fetch_cover(t, &w.cover, &w.dir, &w.stem) {
            Err(CoverError::Fetch(DownloadError::RateLimited)) if waits < RATE_WAITS => {
                waits += 1;
                std::thread::sleep(Duration::from_secs(1));
            }
            other => return other,
        }
    }
}

/// The store games of the extensions `wanted_ext` takes whose cover is not fetched yet (none
/// noted, its file gone, or from another address), but those that failed since their last sync.
fn wanted(paths: &DataPaths, wanted_ext: impl Fn(&str) -> bool) -> Result<Vec<Wanted>, String> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).map_err(|e| format!("{e:#}"))?;
    let mut out = Vec::new();
    for meta in metas.games.values().filter(|m| m.source.starts_with("ext:")) {
        let Some(ext_id) = meta.plugin_id.as_deref().filter(|id| wanted_ext(id)) else { continue };
        let Some(record) = meta.extra.get(EXT_COVER_KEY) else { continue };
        let Ok(cover) = serde_json::from_value::<StoreCover>(record.clone()) else { continue };
        let Some(dir) = covers_dir(paths, ext_id) else { continue };
        let stem = cover_stem(&meta.app_name, &cover.url);
        let noted = fetched_file(meta).map(PathBuf::from);
        let current = noted.is_some_and(|f| f.is_file() && f.file_stem().is_some_and(|s| *s == *stem) && f.parent() == Some(dir.as_path()));
        if current || record.get("failed").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let cover_url = record.get("coverUrl").and_then(Value::as_str).map(str::to_owned);
        out.push(Wanted { ext_id: ext_id.to_owned(), app_name: meta.app_name.clone(), cover, cover_url, dir, stem });
    }
    Ok(out)
}

/// Notes the covers of `done` in their games' overlay entries and `failed` (`(game, address)`) as
/// failed, makes each cover the game's art when that is still the store's (none, an earlier fetched
/// cover, or the `coverUrl` it gave), removes the earlier files, and has the library read again.
fn write_fetched(paths: &DataPaths, actions: &UnboundedSender<ExtAppAction>, done: &[Fetched], failed: &[(String, String)]) {
    if done.is_empty() && failed.is_empty() {
        return;
    }
    let file_text = |f: &Fetched| f.file.to_string_lossy().into_owned();
    let noted = json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for f in done {
            let Some(record) = file.games.get_mut(&f.app_name).and_then(|m| m.extra.get_mut(EXT_COVER_KEY)) else { continue };
            // A sync gave another address meanwhile: this file is not its cover.
            if record.get("url").and_then(Value::as_str) == Some(f.url.as_str()) {
                record["file"] = json!(file_text(f));
            }
        }
        for (app_name, url) in failed {
            let Some(record) = file.games.get_mut(app_name).and_then(|m| m.extra.get_mut(EXT_COVER_KEY)) else { continue };
            if record.get("url").and_then(Value::as_str) == Some(url.as_str()) {
                record["failed"] = json!(true);
            }
        }
        Ok(())
    });
    if let Err(e) = noted {
        log::warn!("store covers: the library could not be written: {e:#}");
        return;
    }
    let art = json_store::update_value(&paths.sideload_library(), |doc| {
        let by_app: HashMap<&str, &Fetched> = done.iter().map(|f| (f.app_name.as_str(), f)).collect();
        for g in doc.get_mut("games").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
            let Some(f) = g.get("app_name").and_then(Value::as_str).and_then(|a| by_app.get(a)) else { continue };
            let current = g.get("art_square").and_then(Value::as_str).unwrap_or_default();
            if is_store_art(current, f) {
                g.insert("art_square".into(), json!(file_text(f)));
            }
        }
        Ok(())
    });
    if let Err(e) = art {
        log::warn!("store covers: the games' art could not be written: {e:#}");
    }
    for f in done {
        remove_earlier(f);
    }
    let _ = actions.unbounded_send(ExtAppAction::ReloadLibrary);
}

/// Whether the game's art `current` is the store's own, which its fetched cover replaces: none, a
/// cover fetched before, or the `coverUrl` it gave (marked or not). Anything else is the user's.
fn is_store_art(current: &str, f: &Fetched) -> bool {
    let marked = f.cover_url.as_deref().map(heronite_images::public::marked);
    current.is_empty()
        || Path::new(current).parent() == Some(f.dir.as_path())
        || f.cover_url.as_deref() == Some(current)
        || marked.as_deref() == Some(current)
}

/// Removes the covers fetched for the game before `f` (from an address it no longer gives).
fn remove_earlier(f: &Fetched) {
    let prefix = format!("{}-", f.app_name);
    let Ok(entries) = std::fs::read_dir(&f.dir) else { return };
    let earlier: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| *p != f.file && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix)))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    remove_files(&earlier);
}

#[cfg(test)]
#[path = "store_covers_tests.rs"]
mod tests;
