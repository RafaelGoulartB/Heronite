//! A store extension's `download` install plan as a job of the download queue
//! ([`crate::services::downloads`]): Install queues it, the queue's worker runs
//! it ([`run_job`]) through [`heronite_ext::store_download`], and Uninstall
//! removes the file ([`remove_rom`]).
//!
//! The queued element names the game only (its app name, title and cover): the
//! job reads the plan from the library overlay when it runs, and the token the
//! plan names from the keyring, on the queue's thread. Neither the address nor
//! the token is ever in `download-manager.json`, the overlay keeps the secret's
//! name only, and no message says its value.

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use heronite_data::models::{LocalGameMeta, LocalMetaFile};
use heronite_data::proc::Cancel;
use heronite_data::{json_store, CollectionGame, DataPaths};
use heronite_epic::manager::JobResult;
use heronite_epic::progress::Progress;
use heronite_epic::queue::{DmElement, InstallParams};
use heronite_epic::util::file_size;
use heronite_ext::store_download::{download_rom, remove_rom as remove_file, DownloadError, DownloadProgress, DownloadTarget};
use heronite_ext::{ExtManager, InstallPlan};
use heronite_i18n::tr;
use serde_json::{json, Value};

use super::library_write::INSTALL_PLAN_KEY;
use super::store_emulated::EXT_LAUNCH_KEY;

/// The runner of a store extension's games, and so of their queue elements.
pub const RUNNER: &str = "sideload";

/// Whether the extensions run, as the queue's worker sees it.
#[derive(Clone)]
enum Extensions {
    /// Not read yet (the app is starting).
    Starting,
    /// Off for this run.
    Off,
    Running(Arc<ExtManager>),
}

static EXTENSIONS: RwLock<Extensions> = RwLock::new(Extensions::Starting);

/// The installed extensions were read (`manager` `None`: they are off for this run).
pub(super) fn set_manager(manager: Option<Arc<ExtManager>>) {
    *EXTENSIONS.write().unwrap_or_else(|e| e.into_inner()) = match manager {
        Some(m) => Extensions::Running(m),
        None => Extensions::Off,
    };
}

/// The extensions, when they run.
pub(super) fn running_manager() -> Option<Arc<ExtManager>> {
    match EXTENSIONS.read().unwrap_or_else(|e| e.into_inner()).clone() {
        Extensions::Running(m) => Some(m),
        _ => None,
    }
}

/// How long a job that resumed at start waits for the extensions to be read.
const START_WAIT: Duration = Duration::from_secs(90);

/// What a store game's `download` plan needs, from its overlay entry.
struct RomPlan {
    ext_id: String,
    store: String,
    plan: InstallPlan,
    handle_id: String,
    rom_path: String,
}

impl RomPlan {
    fn of(meta: &LocalGameMeta) -> Option<Self> {
        if !meta.source.starts_with("ext:") {
            return None;
        }
        let plan: InstallPlan = serde_json::from_value(meta.extra.get(INSTALL_PLAN_KEY)?.clone()).ok()?;
        if !matches!(plan, InstallPlan::Download { .. }) {
            return None;
        }
        let launch = meta.extra.get(EXT_LAUNCH_KEY)?;
        let text = |key: &str| launch.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        Some(Self {
            ext_id: meta.plugin_id.clone().filter(|id| !id.is_empty())?,
            store: store_label(meta),
            plan,
            handle_id: text("handleId")?,
            rom_path: text("romPath")?,
        })
    }
}

pub(super) fn store_label(meta: &LocalGameMeta) -> String {
    heronite_data::library::ext_store_label(&meta.source).unwrap_or(meta.source.trim_start_matches("ext:")).to_owned()
}

/// Whether Install downloads `game`: a store extension's ROM with a `download` plan.
pub fn has_download_plan(game: &CollectionGame) -> bool {
    game.meta.as_deref().and_then(RomPlan::of).is_some()
}

/// Whether Uninstall removes `game`'s file: an installed store ROM Heronite can download again.
pub fn can_remove_rom(game: &CollectionGame) -> bool {
    game.installed && game.runner == RUNNER && has_download_plan(game)
}

/// The queue element of `game`'s download: its name, title, cover and store,
/// the folder it goes to (for the free space shown), the plan's size; never
/// the address or the secret.
pub fn queue_element(game: &CollectionGame) -> Option<InstallParams> {
    let meta = game.meta.as_deref()?;
    let plan = RomPlan::of(meta)?;
    let InstallPlan::Download { size, .. } = &plan.plan else { return None };
    let folder = meta
        .roms
        .iter()
        .flatten()
        .find_map(|r| std::path::Path::new(&r.path).parent().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let cover = game.game.art_square.clone().filter(|s| !s.is_empty());
    Some(InstallParams {
        app_name: game.app_name.clone(),
        path: folder,
        runner: RUNNER.into(),
        // The console, as the Downloads page names it; not the sideload's own
        // `linux` / `windows`, which is not what the user downloads.
        platform_to_install: meta
            .platform_id
            .as_deref()
            .and_then(heronite_metadata::platforms::by_id)
            .map(|p| p.name.to_owned())
            .unwrap_or_else(|| game.game.install.platform.clone().unwrap_or_default()),
        game_info: json!({
            "app_name": game.app_name,
            "title": game.title,
            "runner": RUNNER,
            "art_square": cover,
            "store_label": plan.store,
        }),
        size: size.map(|s| file_size(s as f64)),
        ..Default::default()
    })
}

/// The store a queue element of [`RUNNER`] downloads from (the Downloads page's line).
pub fn store_of(el: &DmElement) -> Option<String> {
    el.params.game_info.get("store_label").and_then(Value::as_str).map(str::to_owned)
}

/// Why a download failed, in a sentence for the user (`Err`), or that it was stopped (`Ok`).
pub(super) type Outcome = Result<(), Option<String>>;

/// Runs the queued download of a store game (on the queue's thread).
pub fn run_job(paths: &DataPaths, el: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult {
    match download(paths, el, cancel, on_progress) {
        Ok(()) => JobResult::done(),
        Err(None) => JobResult::abort(),
        Err(Some(why)) => {
            log::warn!("{}: the store's download failed: {why}", el.params.app_name);
            JobResult::error(why)
        }
    }
}

pub(super) fn read_meta(paths: &DataPaths, app_name: &str) -> Option<LocalGameMeta> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).ok()?;
    metas.games.get(app_name).cloned()
}

fn download(paths: &DataPaths, el: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> Outcome {
    let app_name = el.params.app_name.as_str();
    let meta = read_meta(paths, app_name).ok_or_else(|| Some(tr!("The game is no longer in the library").to_owned()))?;
    // The store's name as it was queued: the extensions' own names are not
    // known while they are off.
    let store = store_of(el).filter(|s| !s.is_empty()).unwrap_or_else(|| store_label(&meta));
    if el.params.game_info.get("pcJob").is_some() {
        let manager = running_extensions(cancel, &store)?;
        return super::store_pc::run(paths, el, &manager, cancel, on_progress);
    }
    let plan = RomPlan::of(&meta).ok_or_else(|| Some(tr!("{store} gives no download for this game any more", store = store.clone())))?;
    let manager = running_extensions(cancel, &store)?;
    let ctx = manager
        .broker()
        .context(&plan.ext_id)
        .ok_or_else(|| Some(tr!("{store} is off or was removed: turn it on in Extensions to download this game", store = store.clone())))?;
    let mut report = |p: DownloadProgress| on_progress(progress(p));
    let done = download_rom(&DownloadTarget::of(&ctx), &plan.plan, &plan.handle_id, &plan.rom_path, cancel, &mut report);
    match done {
        Ok(path) => {
            log::info!("{app_name}: {store} downloaded its ROM to {}", path.display());
            refresh_installed(paths);
            Ok(())
        }
        Err(DownloadError::Cancelled) => Err(None),
        Err(e) => Err(Some(why(&e, &store))),
    }
}

/// The extensions once they are read: a job resumed at start waits for them (it may be stopped meanwhile).
pub(super) fn running_extensions(cancel: &Cancel, store: &str) -> Result<Arc<ExtManager>, Option<String>> {
    let started = Instant::now();
    loop {
        let state = EXTENSIONS.read().unwrap_or_else(|e| e.into_inner()).clone();
        match state {
            Extensions::Running(m) => return Ok(m),
            Extensions::Off => {
                return Err(Some(tr!("Extensions are off for this run: turn them back on to download from {store}", store)));
            }
            Extensions::Starting if started.elapsed() > START_WAIT => {
                return Err(Some(tr!("{store} is off or was removed: turn it on in Extensions to download this game", store)));
            }
            Extensions::Starting => {}
        }
        if cancel.is_requested() {
            return Err(None);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The game is installed once its ROM is there: the library says so at its next read.
fn refresh_installed(paths: &DataPaths) {
    if let Err(e) = heronite_launch::install_state::refresh_local_install_states(paths, &heronite_launch::SystemProbe) {
        log::warn!("refreshing install states after a store download: {e:#}");
    }
}

fn why(e: &DownloadError, store: &str) -> String {
    let store = store.to_owned();
    match e {
        DownloadError::Cancelled => String::new(),
        DownloadError::Plan(reason) => tr!("{store}'s download plan is not valid: {reason}", store, reason),
        DownloadError::SecretMissing(secret) => {
            tr!("{store} has no secret \"{secret}\" saved: set it in its settings in Extensions", store, secret)
        }
        DownloadError::SecretUnusable(secret) => {
            tr!("{store}'s secret \"{secret}\" could not be read from the system's keyring, or cannot be sent", store, secret)
        }
        DownloadError::NotAllowed(address) => {
            tr!("{address} is neither a local server you granted to {store} nor a site it may reach: nothing was sent", address, store)
        }
        DownloadError::ReadOnly => tr!("{store}'s ROM folder was granted read-only: Heronite cannot write the ROM into it", store),
        DownloadError::Place(reason) => tr!("The ROM's place in {store}'s folder is not valid: {reason}", store, reason),
        DownloadError::Status(status) => tr!("{store}'s server answered HTTP {status}", store, status),
        DownloadError::Network(reason) => tr!("{store}'s server could not be reached: {reason}", store, reason),
        DownloadError::RateLimited => {
            tr!("{store}'s server could not be reached: {reason}", store, reason = heronite_ext::net_broker::RATE_LIMITED)
        }
        DownloadError::NoSpace { needed, free } => {
            tr!("Not enough free space: {needed} needed, {free} free", needed = file_size(*needed as f64), free = file_size(*free as f64))
        }
        DownloadError::Incomplete { got, expected } => tr!(
            "The server stopped sending after {got} of {expected}",
            got = file_size(*got as f64),
            expected = file_size(*expected as f64)
        ),
        DownloadError::Stalled { secs } => {
            tr!("{store}'s server stopped sending: nothing came for {seconds} seconds", store, seconds = secs)
        }
        DownloadError::Checksum => {
            tr!("The downloaded file is not the one {store} described (its SHA-256 differs), so it was deleted", store)
        }
        DownloadError::Disk(reason) => tr!("The ROM could not be written: {reason}", reason),
    }
}

pub(super) fn progress(p: DownloadProgress) -> Progress {
    const MIB: f64 = 1024. * 1024.;
    let secs = p.elapsed.as_secs_f64().max(0.001);
    let speed = p.done as f64 / secs;
    let total = p.total.unwrap_or(0);
    let eta = if total > p.done && speed > 0. {
        let left = ((total - p.done) as f64 / speed) as u64;
        format!("{:02}:{:02}:{:02}", left / 3600, left / 60 % 60, left % 60)
    } else {
        "00:00:00".into()
    };
    Progress {
        percent: if total > 0 { (p.done as f64 / total as f64 * 100.).min(100.) } else { 0. },
        downloaded_mib: p.done as f64 / MIB,
        eta,
        down_speed: speed / MIB,
        disk_speed: speed / MIB,
    }
}

/// Uninstall of a store ROM Heronite can download again (off the UI thread):
/// removes that one file, inside its granted folder, never through a link;
/// the game stays listed, not installed.
pub fn remove_rom(paths: &DataPaths, app_name: &str) -> Result<(), String> {
    let meta = read_meta(paths, app_name).ok_or_else(|| tr!("The game is no longer in the library").to_owned())?;
    let store = store_label(&meta);
    let plan = RomPlan::of(&meta).ok_or_else(|| tr!("{store} gives no download for this game any more", store = store.clone()))?;
    let manager = match EXTENSIONS.read().unwrap_or_else(|e| e.into_inner()).clone() {
        Extensions::Running(m) => m,
        _ => return Err(tr!("Extensions are off for this run: turn them back on to uninstall a game of {store}", store)),
    };
    let ctx = manager
        .broker()
        .context(&plan.ext_id)
        .ok_or_else(|| tr!("{store} is off or was removed: turn it on in Extensions to uninstall this game", store = store.clone()))?;
    match remove_file(&DownloadTarget::of(&ctx), &plan.handle_id, &plan.rom_path) {
        Ok(removed) => {
            log::info!("{app_name}: uninstalled, its ROM {}", if removed { "was removed" } else { "was not there" });
            refresh_installed(paths);
            Ok(())
        }
        Err(e) => Err(why(&e, &store)),
    }
}

#[cfg(test)]
#[path = "store_download_tests.rs"]
mod tests;
