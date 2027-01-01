// The extensions dialog, Settings → Extensions and the HUI renderers use most of this.
#![allow(dead_code, reason = "the API of the extensions dialog, Settings → Extensions and the HUI renderers")]

mod achievements_write;
mod art_write;
mod boot;
mod data;
mod dev;
mod downloads;
mod events;
mod history_write;
mod interaction;
mod launch;
mod library_host;
mod library_write;
mod lifecycle;
mod lists;
mod off;
pub(crate) mod pc_client;
mod revocations;
mod search;
mod settings;
mod store_covers;
mod store_download;
mod store_emulated;
pub(crate) mod store_pc;
mod structure_write;
mod surfaces;
mod view_follow;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::channel::mpsc::{unbounded, UnboundedReceiver};
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::ui_state::{DrawerMode, GridGap};
use heronite_data::DataPaths;
use heronite_ext::library_host::{
    GridPolicyPatch, NotificationAction, PermissionRequest, PickRequest, Question, QuestionAnswer, SaveAsRequest, WebLoginRequest,
};
use heronite_ext::manifest::Manifest;
use heronite_ext::permissions::{self, PermissionItem};
use heronite_ext::store::InstallRecord;
use heronite_ext::supervisor::{ActivityStats, ExtStatus, SupervisorConfig};
use heronite_ext::{ExtManager, OsSecretBackend, RiskLevel};
use heronite_i18n::tr;
use heronite_package::revocation::RevokedEntry;
use serde_json::Value;

pub use data::{epoch, game_theme_data, scope_epochs, theme_data};
pub use dev::{dev_folders, set_dev_folders};
pub use downloads::{downloads_changed, downloads_watched};
pub use events::{
    achievements_unlocked, game_running, mode_changed, page_changed, picked_changed, selection_changed, selection_cleared, view_changed,
};
pub use interaction::Reply;
pub use launch::before_launch;
pub use library_host::AppLibraryHost;
#[allow(unused_imports, reason = "the extensions dialog and Settings → Extensions reach these through here")]
pub use lists::{Inspected, ListsState};
pub use off::{any_enabled, off_for_this_run, set_off_for_this_run, OffExt, OffReason, DISABLE_ENV};
#[allow(unused_imports, reason = "Settings → Extensions reaches it through here")]
pub use settings::SettingsView;
pub use store_download::{
    can_remove_rom, has_download_plan, queue_element, remove_rom, run_job as run_download_job, store_of, RUNNER as STORE_RUNNER,
};
pub(crate) use store_emulated::{missing_emulator, store_rom_present};
pub(crate) use store_pc::{
    pc_cleanup, pc_clear, pc_download_allowed, pc_handoff_allowed, pc_has_record, pc_install_root, pc_link, pc_pending, pc_plan,
    pc_queue_element, pc_select, pc_staged,
};
pub use surfaces::{ActiveSurface, ActiveSurfaceId};
pub use view_follow::ViewFollow;

/// Heronite's own list of general extensions (`HERONITE_GENERAL_EXTENSIONS_INDEX` replaces it, see [`lists`]).
pub const HERONITE_GENERAL_EXTENSIONS_LIST: &str = heronite_ext::lists::HERONITE_LIST;

/// How long after the first library load `startup` reaches the extensions that activate on it: the first frames and the library come first.
const STARTUP_DELAY: Duration = Duration::from_secs(20);
/// How often the background scheduler is asked what is due (its own floor is 15 minutes).
const SCHEDULER_TICK: Duration = Duration::from_secs(60);
/// How often the runs while a game runs are asked for, while one may be due (their own floor is 10 seconds).
const PLAYING_TICK: Duration = Duration::from_secs(1);
/// How often the published data's epoch is compared, to redraw what reads it.
const EPOCH_POLL: Duration = Duration::from_millis(400);
/// Activity reports are gathered this long before one redraw.
const STATS_SETTLE: Duration = Duration::from_millis(250);

/// A grid policy an extension with `ui.layout` proposes; the user's and the theme's choices come first (`collection/grid_policy.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridProposal {
    pub columns: Option<u8>,
    pub gap: Option<GridGap>,
    pub drawer: Option<DrawerMode>,
}

impl GridProposal {
    /// What `patch` asks for; unknown spacing or drawer names are left out.
    pub fn from_patch(patch: &GridPolicyPatch) -> Self {
        Self {
            columns: patch.columns.map(heronite_data::ui_state::GridPolicy::clamp_columns),
            gap: patch.gap.as_deref().and_then(GridGap::parse),
            drawer: patch.drawer.as_deref().and_then(DrawerMode::parse),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DesktopRequest {
    Run(heronite_package::desktop_action::DesktopAction),
    SetView(heronite_ext::desktop::ViewPatch),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExtAppAction {
    Desktop {
        ext_id: String,
        request: DesktopRequest,
        reply: Reply<Result<(), String>>,
    },
    OpenMetadataEditor(String),
    OpenCovers(String),
    /// The game's settings, on `tab` when it names one.
    OpenGameSettings {
        key: String,
        tab: Option<String>,
    },
    FetchMetadata(String),
    /// A page by its route (`collection`, `stats`, `settings:…`).
    Navigate(String),
    /// A toast; `title` and `body` are one line each, already scrubbed; `action` (checked by the broker) is its button, which runs one of `ext_id`'s commands. `system` (`[permissions.ui] notifications`, within its rate, checked by the broker): also a notification of the system's while the window is not in front ([`system_notification`]).
    Notify {
        ext_id: String,
        title: Option<String>,
        body: String,
        error: bool,
        action: Option<NotificationAction>,
        system: bool,
    },
    /// `ui.copy` (checked by the broker): the service puts `text` on the clipboard and says so in a toast, "<label> copied" or "Copied".
    Copy {
        ext_id: String,
        text: String,
        label: Option<String>,
    },
    /// The grid policy `ext_id` proposes (empty: it withdraws its proposal).
    SetGridPolicy {
        ext_id: String,
        policy: GridProposal,
    },
    /// A HUI surface got its first frame: show it.
    OpenSurface(ActiveSurfaceId),
    /// A surface closed itself (its `close` effect) or its extension went away.
    CloseSurface(ActiveSurfaceId),
    /// `ext_id` wants the login window for `spec` (cookies end in its jar).
    RequestWebLogin {
        ext_id: String,
        spec: WebLoginRequest,
    },
    /// Play the game `key` (`launch.control`).
    Launch(String),
    /// Close the game `key` if it runs (`launch.control`).
    Stop(String),
    /// `downloads.pause` of `ext_id` (checked by the broker): the service
    /// pauses the download queue for this run, unless nothing runs or waits.
    PauseDownloads {
        ext_id: String,
    },
    /// `downloads.resume` of `ext_id` (checked by the broker): the service
    /// resumes the download queue when it is paused.
    ResumeDownloads {
        ext_id: String,
    },
    /// `launch.install` (checked by the broker): the Collection starts what
    /// Install on the game's page starts and answers `reply` once it did, or
    /// why it cannot.
    Install {
        ext_id: String,
        key: String,
        reply: Reply<Result<(), String>>,
    },
    /// `launch.uninstall` (checked by the broker): the Collection opens the
    /// game's Uninstall, with its confirmation, and answers `reply`.
    Uninstall {
        ext_id: String,
        key: String,
        reply: Reply<Result<(), String>>,
    },
    /// `app.removeGame` (checked by the broker): the Collection opens the
    /// game's "Remove from Collection", which the user confirms or cancels,
    /// and answers `reply`, or why it cannot.
    RemoveGame {
        ext_id: String,
        key: String,
        reply: Reply<Result<(), String>>,
    },
    /// An extension renamed or deleted a category or a smart category, or an
    /// undo put one back: the filter on screen and the saved views follow, as
    /// they follow the user's own edits. Sent before the library is read
    /// again.
    FollowViews(ViewFollow),
    /// An extension changed the library: read it again.
    ReloadLibrary,
    /// An extension imported achievements for these games (`runner_appName`), or an undo took them back: the achievements service reads their copies again.
    AchievementsChanged(Vec<String>),
    /// `ext_id` unlocked achievements it imported for the running game `key` (`games.updateAchievements`): announced as Heronite's own live unlocks are.
    AchievementsUnlocked {
        ext_id: String,
        key: String,
        title: String,
        unlocks: Vec<heronite_achievements::Achievement>,
    },
    /// The boot moment asked for ([`ExtensionsService::request_boot_moment`]) will show nothing: its extension did not load, or its surface answered no frame.
    BootMomentEnded,
    /// `ext_id` opens its HUI surface `surface` (`ui.openSurface`).
    OpenSurfaceFor {
        ext_id: String,
        surface: String,
        props: Value,
    },
    /// `files.pick`: the service shows the file chooser and answers. Never announced.
    PickPath {
        ext_id: String,
        req: PickRequest,
        reply: Reply<Result<Option<PathBuf>, String>>,
    },
    /// `files.saveAs`: the service shows the save dialog and answers. Never announced.
    SaveAs {
        ext_id: String,
        req: SaveAsRequest,
        reply: Reply<Result<Option<PathBuf>, String>>,
    },
    /// An optional permission `ext_id` asks for now: the Collection asks the user and answers `reply` (`true`: allowed).
    RequestPermission {
        ext_id: String,
        req: PermissionRequest,
        reply: Reply<bool>,
    },
    /// `ui.confirm`, `ui.prompt`, `ui.choose` (checked by the broker): the Collection asks the user in a dialog of its own and answers `reply`.
    AskUser {
        ext_id: String,
        question: Question,
        reply: Reply<Result<QuestionAnswer, String>>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExtensionsEvent {
    /// What is installed, enabled, running, or listed changed.
    Changed,
    Action(ExtAppAction),
    /// Something to tell the user (an install done, an extension that failed).
    Notice(String),
}

/// One installed extension as the dialog and Settings show it.
#[derive(Clone, Debug)]
pub struct InstalledExtSummary {
    pub id: String,
    /// `None` when its folder does not read (see [`Self::error`]).
    pub manifest: Option<Arc<Manifest>>,
    /// The manifest as written, with its translations: what [`Self::manifest`]
    /// is made from in the interface's language.
    pub source: Option<Arc<Manifest>>,
    pub record: Option<InstallRecord>,
    /// Why it cannot run (damaged, changed on disk, revoked).
    pub error: Option<String>,
    pub status: ExtStatus,
    /// What it did this session; `None` before it ever ran.
    pub stats: Option<ActivityStats>,
    pub risk_level: RiskLevel,
    pub permissions_summary: Vec<PermissionItem>,
    /// Folders, files, local addresses, hosts and optional permissions the user granted it at run time.
    pub grants_count: usize,
    pub has_settings: bool,
}

impl InstalledExtSummary {
    pub fn name(&self) -> &str {
        self.manifest.as_ref().map_or(self.id.as_str(), |m| m.name.as_str())
    }

    pub fn enabled(&self) -> bool {
        self.record.as_ref().is_some_and(|r| r.enabled)
    }

    /// Stopped by the circuit breaker (failed too often in a row).
    pub fn stopped(&self) -> Option<&str> {
        match &self.status {
            ExtStatus::Stopped { reason } => Some(reason),
            _ => self.record.as_ref().and_then(|r| r.stopped_reason.as_deref()),
        }
    }
}

pub struct ExtensionsService {
    data_paths: DataPaths,
    /// `None` when they are off for this run ([`off_for_this_run`]).
    manager: Option<Arc<ExtManager>>,
    off: Option<OffReason>,
    /// While they are off: what is installed, read from disk.
    off_list: Vec<OffExt>,
    host: Arc<AppLibraryHost>,
    installed: Vec<InstalledExtSummary>,
    /// The installed extensions are being read (the first time, or again).
    loading: bool,
    lists: ListsState,
    /// Every list's revocations, as last read: a revoked version is neither installed nor started.
    revoked: Arc<Vec<RevokedEntry>>,
    /// The extension whose grid proposal is in effect, and the proposal.
    grid: Option<(String, GridProposal)>,
    surfaces: BTreeMap<ActiveSurfaceId, ActiveSurface>,
    next_surface: u64,
    /// The library was handed over at least once ([`Self::library_loaded`]).
    library_seen: bool,
    /// Bumped by each library the Collection hands over; a full read of an older one that ends later is dropped.
    library_generation: u64,
    /// Events are queued and a flush is on its way.
    flush_scheduled: bool,
    /// Bumped by each read of the installed extensions; an older one that ends later is dropped.
    generation: u64,
    /// The published data's epoch the views were last told about.
    seen_epoch: Cell<u64>,
    /// `heronite://ext/...` addresses that came while the installed extensions were still being read (at startup).
    pending_uris: Vec<heronite_ext::ExtEvent>,
    /// The watchers of the `--ext-dev` folders.
    dev_watches: Vec<dev::DevWatch>,
    /// The boot moment waiting for the installed extensions to load.
    boot_request: Option<boot::BootRequest>,
    boot_surface: Option<ActiveSurfaceId>,
    /// The first library load came while the installed extensions were still being read: `library.loaded` goes out once they are.
    library_pending: bool,
    /// `startup` went out.
    startup_sent: bool,
    /// The lists are read from the network now and then ([`Self::start_background`]).
    background: bool,
    /// Held while queued events are delivered, so a flush that finds the queue empty still waits for the one that is delivering.
    deliver: Arc<std::sync::Mutex<()>>,
    /// The command palette's searches, by extension: one call of each at a time.
    searches: std::collections::HashMap<String, search::SearchQueue>,
}

impl EventEmitter<ExtensionsEvent> for ExtensionsService {}

struct ExtensionsGlobal(Entity<ExtensionsService>);
impl Global for ExtensionsGlobal {}

pub fn extensions_started(cx: &App) -> Option<Entity<ExtensionsService>> {
    cx.try_global::<ExtensionsGlobal>().map(|g| g.0.clone())
}

/// The interface's language changed: the installed extensions' manifests,
/// in memory, give their texts in it, so what the interface draws from them
/// follows it ([`heronite_ext::Manifest::localized`]). A read on its way
/// translates its list when it ends.
pub fn on_language_changed(cx: &mut App) {
    if let Some(service) = extensions_started(cx) {
        service.update(cx, |s, cx| {
            if s.manager.is_none() {
                return;
            }
            s.installed = data::relocalized(std::mem::take(&mut s.installed), heronite_i18n::current().code());
            s.installed_changed(cx);
            cx.emit(ExtensionsEvent::Changed);
            cx.notify();
        });
    }
}

/// `installed`, read in `language`, in the interface's language of now.
fn in_current_language(installed: Vec<InstalledExtSummary>, language: &str) -> Vec<InstalledExtSummary> {
    let now = heronite_i18n::current().code();
    if language == now {
        installed
    } else {
        data::relocalized(installed, now)
    }
}

/// What the system's notification of an extension says (`ui.notify` with
/// `system: true`), as `(title, body)`: headed by the extension's name
/// ("<name>: <title>" when the script gave a title), so it never passes for
/// one of Heronite's or of another app. `None` while Heronite's window is in
/// front: its toast is enough there.
pub(crate) fn system_notification(ext_name: &str, title: Option<&str>, body: &str, window_in_front: bool) -> Option<(String, String)> {
    if window_in_front {
        return None;
    }
    let head = match title.filter(|t| !t.trim().is_empty()) {
        Some(t) => format!("{ext_name}: {t}"),
        None => ext_name.to_owned(),
    };
    Some((head, body.to_owned()))
}

/// The service (started on first use: the installed extensions are read off the UI thread, then [`ExtensionsEvent::Changed`]).
pub fn extensions_service(cx: &mut App) -> Entity<ExtensionsService> {
    if let Some(e) = extensions_started(cx) {
        return e;
    }
    let entity = cx.new(|cx| ExtensionsService::new(DataPaths::detect(), cx));
    cx.set_global(ExtensionsGlobal(entity.clone()));
    entity
}

/// Starts the service with the app, window or not: it hears the games start and stop and runs the background schedules.
pub fn init(cx: &mut App, background: bool) -> Entity<ExtensionsService> {
    let entity = extensions_service(cx);
    if background {
        entity.update(cx, |s, cx| s.start_background(cx));
    }
    entity
}

/// Delivers the queued events now; the task ends once they are delivered (the post-game work of a headless launch waits for it before the app exits).
pub fn flush_events(cx: &mut App) -> Option<Task<()>> {
    let service = extensions_started(cx)?;
    Some(service.update(cx, |s, cx| s.flush_now(cx)))
}

/// The manager to end at quit ([`shutdown_blocking`]), when the service runs.
pub fn shutdown_handle(cx: &App) -> Option<Arc<ExtManager>> {
    extensions_started(cx).and_then(|e| e.read(cx).manager.clone())
}

/// How long the extensions get, all together, to hear the app quits.
const SHUTDOWN_CAP: Duration = Duration::from_secs(6);

/// Tells the running extensions the app quits (`shutdown`, the events' budget each, all at once, [`SHUTDOWN_CAP`] in all), then stops every process.
pub fn shutdown_blocking(manager: &Arc<ExtManager>) {
    let running: Vec<String> = data::registered_ids(manager).into_iter().filter(|id| manager.supervisor().is_running(id)).collect();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let mut waiting = 0;
    for id in running {
        let (manager, done) = (manager.clone(), done_tx.clone());
        let spawned = std::thread::Builder::new().name(format!("ext-shutdown-{id}")).spawn(move || {
            let event = heronite_ext::ExtEvent::Shutdown;
            if let Err(e) = manager.supervisor().event(&id, event.name(), event.payload(), heronite_ext::supervisor::InvokeOptions::event())
            {
                log::info!("extension {id}: shutdown: {e}");
            }
            let _ = done.send(());
        });
        waiting += usize::from(spawned.is_ok());
    }
    drop(done_tx);
    let deadline = std::time::Instant::now() + SHUTDOWN_CAP;
    for _ in 0..waiting {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if done_rx.recv_timeout(left).is_err() {
            log::warn!("some extensions did not answer shutdown in {SHUTDOWN_CAP:?}");
            break;
        }
    }
    manager.supervisor().shutdown_all();
}

/// `heronite-ext-host`, where the login window is looked for too: in the helpers folder of this executable's folder (the Windows setup and portable zip), next to it (a cargo build, the AppImage), else on `PATH`.
fn host_binary() -> PathBuf {
    let name = format!("heronite-ext-host{}", std::env::consts::EXE_SUFFIX);
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        let candidates = [dir.join(heronite_platform::dirs::HELPERS_DIR).join(&name), dir.join(&name)];
        if let Some(found) = candidates.into_iter().find(|c| c.exists()) {
            return found;
        }
    }
    std::env::var_os("PATH")
        .and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(&name)).find(|p| p.exists()))
        .unwrap_or_else(SupervisorConfig::default_host_binary)
}

impl ExtensionsService {
    fn new(data_paths: DataPaths, cx: &mut Context<Self>) -> Self {
        let (actions_tx, actions_rx) = unbounded();
        let host = Arc::new(AppLibraryHost::new(data_paths.clone(), actions_tx));
        let off = off_for_this_run();
        let manager = off.is_none().then(|| {
            Arc::new(ExtManager::with_paths(
                data_paths.root.clone(),
                data_paths.general_extensions_local_dir(),
                SupervisorConfig::new(host_binary()),
                host.clone(),
                Arc::new(OsSecretBackend),
            ))
        });
        let lists = ListsState::load(&data_paths);
        let mut service = Self {
            data_paths,
            manager,
            off,
            off_list: Vec::new(),
            host,
            installed: Vec::new(),
            loading: false,
            lists,
            revoked: Arc::new(Vec::new()),
            grid: None,
            surfaces: BTreeMap::new(),
            next_surface: 1,
            library_seen: false,
            library_generation: 0,
            flush_scheduled: false,
            generation: 0,
            seen_epoch: Cell::new(0),
            pending_uris: Vec::new(),
            dev_watches: Vec::new(),
            boot_request: None,
            boot_surface: None,
            library_pending: false,
            startup_sent: false,
            background: false,
            deliver: Default::default(),
            searches: Default::default(),
        };
        Self::pump_actions(actions_rx, cx);
        if let Some(manager) = service.manager.clone() {
            data::set_active(Some(manager.data_store().clone()));
            service.start(manager, cx);
        } else {
            store_download::set_manager(None);
            if !dev::folders().is_empty() {
                log::info!("the --ext-dev folders are not run: extensions are off for this run");
            }
            service.read_off_list(cx);
        }
        service
    }

    /// Reads what is installed for the Extensions window while they are off for the run (nothing is started), then [`ExtensionsEvent::Changed`].
    fn read_off_list(&mut self, cx: &mut Context<Self>) {
        let root = self.data_paths.root.clone();
        cx.spawn(async move |this, cx| {
            let list = cx.background_spawn(async move { off::read_off_list(&root) }).await;
            this.update(cx, |s, cx| {
                s.off_list = list;
                cx.emit(ExtensionsEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// While they are off for the run: turns `id` on or off for the next start (only its install record changes; nothing starts or stops).
    fn set_enabled_while_off(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let (id, root, lists, data) = (id.to_owned(), self.data_paths.root.clone(), self.lists.clone(), self.data_paths.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let store = heronite_ext::ExtStore::new(&root);
                    if enabled {
                        // As when they run: a revoked or damaged extension is never marked enabled.
                        store.load(&id, &lists.cached_revocations(&data)).map_err(|e| e.to_string())?;
                    }
                    store.set_enabled(&id, enabled).map(|_| ()).map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |s, cx| s.read_off_list(cx)).ok();
            result
        })
    }

    /// Reads the cached lists' revocations and the installed extensions, registers the enabled ones, then keeps the scheduler, the activity reports and the published data's epoch going.
    fn start(&mut self, manager: Arc<ExtManager>, cx: &mut Context<Self>) {
        let (stats_tx, stats_rx) = unbounded::<()>();
        manager.supervisor().set_listener(move |_, _| {
            let _ = stats_tx.unbounded_send(());
        });
        self.loading = true;
        let (lists, data, loader) = (self.lists.clone(), self.data_paths.clone(), manager.clone());
        let started = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn({
                    let manager = loader;
                    async move {
                        let copies = lists.cached(&data);
                        let revoked: Vec<_> =
                            copies.iter().filter_map(|c| c.index.as_ref()).flat_map(|i| i.revoked.iter().cloned()).collect();
                        // The folders being worked on first: the installed copy of the same id stays off.
                        let (dev, dev_problems) = dev::register_all(&manager, &dev::folders());
                        // Each package read and checked once: registered, then shown.
                        manager.store().recover();
                        let listed = manager.store().list(&revoked);
                        for (id, outcome) in manager.register_listed(&listed) {
                            if let Err(e) = outcome {
                                log::warn!("extension {id} was not started: {e}");
                            }
                        }
                        let language = heronite_i18n::current().code();
                        let available = heronite_ext::lists::updates(&copies, &lists::versions_of(&listed, &lists.own_key()));
                        let installed = data::summaries(&manager, listed, language);
                        (revoked, installed, language, dev, dev_problems, copies, available)
                    }
                })
                .await;
            this.update(cx, |s, cx| {
                let (revoked, installed, language, dev, dev_problems, copies, available) = loaded;
                log::info!("general extensions: {} installed in {} ms", installed.len(), started.elapsed().as_millis());
                let installed = in_current_language(installed, language);
                for (id, dir) in dev {
                    s.watch_dev(id, dir, cx);
                }
                for problem in dev_problems {
                    cx.emit(ExtensionsEvent::Notice(problem));
                }
                if s.lists.read_at.is_none() {
                    s.revoked = Arc::new(revoked);
                    s.lists.copies = copies;
                    s.lists.available = available;
                }
                s.installed = installed;
                s.loading = false;
                if let Some(req) = s.boot_request.take() {
                    s.open_boot_moment(req, cx);
                }
                s.installed_changed(cx);
                s.apply_revocations(cx);
                for ev in std::mem::take(&mut s.pending_uris) {
                    if let heronite_ext::ExtEvent::Uri { ext_id, path, query } = ev {
                        s.open_uri(&ext_id, &path, query, cx);
                    }
                }
                if std::mem::take(&mut s.library_pending) {
                    s.announce_library(cx);
                }
                if let Some(view) = events::desktop_view() {
                    s.dispatch_event(heronite_ext::ExtEvent::ViewChanged(view), cx);
                }
                cx.emit(ExtensionsEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self::pump_stats(stats_rx, cx);
        Self::poll_epoch(cx);
        Self::pump_selection(cx);
        Self::tick_playing(&manager, cx);
        self.tick_scheduler(manager, cx);
    }

    /// Hands what the host's worker threads ask for to the views.
    fn pump_actions(mut rx: UnboundedReceiver<ExtAppAction>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(action) = rx.next().await {
                let gone = this.update(cx, |s, cx| s.on_action(action, cx)).is_err();
                if gone {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_action(&mut self, action: ExtAppAction, cx: &mut Context<Self>) {
        match action {
            ExtAppAction::Desktop { ext_id, request, reply } => {
                if !crate::system::has_window(cx) || crate::console::active() {
                    reply.send(Err("no desktop window is open".into()));
                } else if !self.installed_ext(&ext_id).is_some_and(|e| e.enabled() && e.stopped().is_none()) {
                    reply.send(Err("extension is no longer active".into()));
                } else {
                    cx.emit(ExtensionsEvent::Action(ExtAppAction::Desktop { ext_id, request, reply }));
                }
            }
            ExtAppAction::SetGridPolicy { ext_id, policy } => {
                self.grid = (!policy.is_empty()).then(|| (ext_id.clone(), policy));
                cx.emit(ExtensionsEvent::Action(ExtAppAction::SetGridPolicy { ext_id, policy }));
            }
            ExtAppAction::OpenSurfaceFor { ext_id, surface, props } => {
                if let Err(e) = self.open_surface(&ext_id, &surface, props, cx) {
                    log::info!("extension {ext_id}: could not open its surface {surface}: {e}");
                }
            }
            ExtAppAction::AchievementsChanged(keys) => {
                crate::services::achievements::get(cx).update(cx, |s, cx| s.reload(&keys, cx));
            }
            // Once this service is no longer being updated: the announcement tells the other extensions through it.
            ExtAppAction::AchievementsUnlocked { ext_id, key, title, unlocks } => cx.defer(move |cx| {
                crate::services::achievements::get(cx).update(cx, |s, cx| s.announce_extension_unlocks(&ext_id, &key, &title, unlocks, cx));
            }),
            ExtAppAction::PickPath { req, reply, .. } => self.pick_path(req, reply, cx),
            ExtAppAction::PauseDownloads { ext_id } => self.pause_downloads(&ext_id, cx),
            ExtAppAction::ResumeDownloads { ext_id } => self.resume_downloads(&ext_id, cx),
            ExtAppAction::Copy { ext_id, text, label } => {
                // The system may still refuse it to a window without the focus (Wayland), and says nothing.
                log::info!("extension {ext_id}: a text of {} characters handed to the clipboard", text.chars().count());
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                let said = match label {
                    Some(label) => tr!("{label} copied", label = label),
                    None => tr!("Copied").to_owned(),
                };
                cx.emit(ExtensionsEvent::Notice(said));
            }
            ExtAppAction::Notify { ext_id, title, body, error, action, system: true } => {
                let shown = system_notification(self.ext_name(&ext_id), title.as_deref(), &body, crate::system::window_in_front(cx));
                match shown {
                    Some((head, text)) => crate::system::notify::send(head, text),
                    None => log::debug!("extension {ext_id}: Heronite's window is in front, so its notification is a toast only"),
                }
                cx.emit(ExtensionsEvent::Action(ExtAppAction::Notify { ext_id, title, body, error, action, system: false }));
            }
            ExtAppAction::SaveAs { req, reply, .. } => self.save_as(req, reply, cx),
            // Without a window nobody can answer: refused (the extension may ask again).
            ExtAppAction::RequestPermission { reply, .. } if !crate::system::has_window(cx) => reply.send(false),
            ExtAppAction::AskUser { reply, .. } if !crate::system::has_window(cx) => {
                reply.send(Err("Heronite has no window open to ask the user in".to_owned()));
            }
            ExtAppAction::Install { reply, .. } | ExtAppAction::Uninstall { reply, .. } | ExtAppAction::RemoveGame { reply, .. }
                if !crate::system::has_window(cx) =>
            {
                reply.send(Err("Heronite has no window open to show it in".to_owned()));
            }
            // No Collection to follow it: its file does, as the Collection would save it.
            ExtAppAction::FollowViews(follow) if !crate::system::has_window(cx) => {
                let app_paths = heronite_data::AppPaths::for_data(self.data_paths());
                let mut ui = heronite_data::ui_state::UiState::load(&app_paths);
                if follow.apply(&mut ui) {
                    if let Err(e) = ui.save(&app_paths) {
                        log::warn!("saving ui-state.json after an extension's change to the categories: {e:#}");
                    }
                }
            }
            other => cx.emit(ExtensionsEvent::Action(other)),
        }
    }

    /// Refreshes each extension's activity after the supervisor reports it.
    fn pump_stats(mut rx: UnboundedReceiver<()>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                cx.background_executor().timer(STATS_SETTLE).await;
                while rx.try_recv().is_ok() {}
                if this.update(cx, |s, cx| s.refresh_stats(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The supervisor's stats are in memory: read on the UI thread.
    fn refresh_stats(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = &self.manager else { return };
        for ext in &mut self.installed {
            if let Some(stats) = manager.supervisor().stats(&ext.id) {
                ext.status = stats.status.clone();
                ext.stats = Some(stats);
            }
        }
        // The circuit breaker may have stopped the extension that paused the downloads.
        self.release_downloads_if_stopped(cx);
        cx.emit(ExtensionsEvent::Changed);
        cx.notify();
    }

    /// Redraws what reads the published data (`$ext.*`, badges, shelves) once an extension published something new.
    fn poll_epoch(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(EPOCH_POLL).await;
            let alive = this.update(cx, |s, cx| {
                let now = epoch();
                if now != s.seen_epoch.get() {
                    s.seen_epoch.set(now);
                    cx.emit(ExtensionsEvent::Changed);
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }

    fn tick_scheduler(&self, manager: Arc<ExtManager>, cx: &mut Context<Self>) {
        let weak = Arc::downgrade(&manager);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(SCHEDULER_TICK).await;
            if this.update(cx, |_, _| ()).is_err() {
                break;
            }
            let Some(manager) = weak.upgrade() else { break };
            cx.background_spawn(async move {
                for (id, outcome) in manager.tick_scheduler(std::time::Instant::now()) {
                    if let Err(e) = outcome {
                        log::info!("extension {id}: background run: {e}");
                    }
                }
            })
            .await;
        })
        .detach();
    }

    /// The runs while a game runs (`[permissions.background] playing`): asked for each [`PLAYING_TICK`] only while a game runs and an extension has one; otherwise it waits for the scheduler's wake (a game started, or such an extension came).
    fn tick_playing(manager: &Arc<ExtManager>, cx: &mut Context<Self>) {
        let (wake, mut woken) = unbounded::<()>();
        manager.scheduler().set_playing_wake(move || {
            let _ = wake.unbounded_send(());
        });
        let weak = Arc::downgrade(manager);
        cx.spawn(async move |this, cx| loop {
            let wanted = weak.upgrade().is_some_and(|m| m.scheduler().playing_wanted());
            if !wanted {
                // None can be due: wait for the wake (gone with the manager).
                if woken.next().await.is_none() {
                    break;
                }
                continue;
            }
            while woken.try_recv().is_ok() {}
            cx.background_executor().timer(PLAYING_TICK).await;
            if this.update(cx, |_, _| ()).is_err() {
                break;
            }
            let Some(manager) = weak.upgrade() else { break };
            cx.background_spawn(async move { manager.tick_playing(std::time::Instant::now()) }).await;
        })
        .detach();
    }

    /// Reads the installed extensions again off the UI thread, then announces [`ExtensionsEvent::Changed`].
    pub fn refresh_installed(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = self.manager.clone() else { return };
        self.generation += 1;
        let generation = self.generation;
        let revoked = self.revoked.clone();
        cx.spawn(async move |this, cx| {
            let (installed, language) = cx
                .background_spawn(async move {
                    let language = heronite_i18n::current().code();
                    (data::summaries(&manager, manager.store().list(&revoked), language), language)
                })
                .await;
            this.update(cx, |s, cx| {
                if s.generation != generation {
                    return;
                }
                s.installed = in_current_language(installed, language);
                s.installed_changed(cx);
                crate::ui::hui::pictures::reload_assets(cx);
                cx.emit(ExtensionsEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn data_paths(&self) -> &DataPaths {
        &self.data_paths
    }

    /// Off for this run ([`off_for_this_run`]).
    pub fn disabled(&self) -> bool {
        self.manager.is_none()
    }

    /// Why they are off for this run, if they are.
    pub fn off_reason(&self) -> Option<OffReason> {
        self.off
    }

    /// While they are off for the run: what is installed (empty otherwise).
    pub fn off_list(&self) -> &[OffExt] {
        &self.off_list
    }

    pub fn manager(&self) -> Option<&Arc<ExtManager>> {
        self.manager.as_ref()
    }

    pub fn installed(&self) -> &[InstalledExtSummary] {
        &self.installed
    }

    pub fn installed_ext(&self, id: &str) -> Option<&InstalledExtSummary> {
        self.installed.iter().find(|e| e.id == id)
    }

    /// The name of extension `id` as its manifest gives it (never
    /// translated), else its id.
    fn ext_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.installed_ext(id).map_or(id, InstalledExtSummary::name)
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    /// The latest published data (an `Arc` clone; nothing is read).
    pub fn snapshot(&self) -> Arc<heronite_ext::ExtSnapshot> {
        self.manager.as_ref().map(|m| m.snapshot()).unwrap_or_default()
    }

    /// What themes read for the game `selected_game_key` (see [`theme_data`]).
    pub fn theme_data(&self, selected_game_key: Option<&str>) -> Option<Arc<heronite_themes::ExtThemeData>> {
        theme_data(selected_game_key)
    }

    /// The grid proposal in effect and whose it is.
    pub fn grid_proposal(&self) -> Option<&(String, GridProposal)> {
        self.grid.as_ref()
    }

    /// Turns `id` on (registered, started when needed) or off (its process stopped, its published data and grid proposal gone).
    pub fn set_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Some(manager) = self.manager.clone() else { return self.set_enabled_while_off(id, enabled, cx) };
        let (id, revoked) = (id.to_owned(), self.revoked.clone());
        let (library_seen, startup_sent) = (self.library_seen, self.startup_sent);
        if !enabled {
            self.forget_ext(&id, cx);
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if enabled {
                        // Read first: a revoked or damaged extension is never marked enabled.
                        let installed = manager.store().load(&id, &revoked).map_err(|e| e.to_string())?;
                        manager.store().set_enabled(&id, true).map_err(|e| e.to_string())?;
                        manager.register_installed(&installed).map_err(|e| e.to_string())?;
                        manager.supervisor().reenable(&id);
                        lifecycle::catch_up(&manager, &installed.package.manifest, library_seen, startup_sent);
                    } else {
                        manager.store().set_enabled(&id, false).map_err(|e| e.to_string())?;
                        manager.unregister(&id);
                    }
                    Ok(())
                })
                .await;
            this.update(cx, |s, cx| s.refresh_installed(cx)).ok();
            result
        })
    }

    /// Starts `id` again after the circuit breaker stopped it.
    pub fn reenable(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        self.set_enabled(id, true, cx)
    }

    /// Drops what the interface keeps of `id`: its grid proposal and open surfaces, and a pause of the downloads it holds.
    fn forget_ext(&mut self, id: &str, cx: &mut Context<Self>) {
        self.release_downloads(id, cx);
        if self.grid.as_ref().is_some_and(|(owner, _)| owner == id) {
            self.grid = None;
            cx.emit(ExtensionsEvent::Action(ExtAppAction::SetGridPolicy { ext_id: id.to_owned(), policy: GridProposal::default() }));
        }
        let gone: Vec<ActiveSurfaceId> = self.surfaces.iter().filter(|(_, s)| s.ext_id == id).map(|(k, _)| *k).collect();
        for sid in gone {
            self.close_surface(sid, cx);
        }
    }
}

fn disabled_error() -> String {
    "general extensions are off for this run".to_owned()
}

/// `permissions::summary` and `risk_level` of `m`, for an install prompt.
pub fn describe(m: &Manifest) -> (RiskLevel, Vec<PermissionItem>) {
    (permissions::risk_level(m), permissions::summary(m))
}

#[cfg(test)]
mod tests {
    use super::system_notification;

    #[test]
    fn a_system_notification_is_headed_by_the_extension_s_name_and_only_while_the_window_is_not_in_front() {
        let shown = system_notification("Capability Small", Some("News"), "A system notification from an extension", false);
        assert_eq!(shown, Some(("Capability Small: News".to_owned(), "A system notification from an extension".to_owned())));
        assert_eq!(system_notification("Capability Small", None, "Done", false), Some(("Capability Small".to_owned(), "Done".to_owned())));
        assert_eq!(system_notification("Capability Small", Some(" "), "Done", false).unwrap().0, "Capability Small");
        assert_eq!(system_notification("Capability Small", Some("News"), "Done", true), None, "in front, the toast is enough");
    }
}
