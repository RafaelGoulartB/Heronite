mod account;
mod amazon_app;
mod connectivity;
mod debug;
mod eos;
mod epic_launcher;
mod ext;
mod free_games;
mod gog_galaxy;
mod gog_saves;
mod itch_app;
mod launch_setup;
mod library_file;
mod ops;
mod queue;
mod relocate;
mod store_launcher;
mod stores;
mod types;
mod updates;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_epic::manager::{DownloadManager, Event as DmEvent, Job, Snapshot};
use heronite_epic::progress::Progress;
use heronite_epic::queue::DmElement;
use heronite_epic::user::UserInfo;
use heronite_epic::{library, user};
use heronite_i18n::tr;
use heronite_launch::store_launcher::{Stamp, StoreLauncher};

use eos::EosEntry;
use queue::LazyJob;

pub use eos::global as eos_global;
pub use free_games::FreeGamesState;
pub use launch_setup::EpicLaunchSetup;
pub use library_file::library_entry;
pub use ops::LAUNCHER_IMPORT;
pub use queue::{left_bytes, starts_over};
pub use stores::{gog_sync_saves_flag, GogGalaxyAccount, StoreLaunchSetup};
pub use types::*;

pub struct Downloads {
    data_paths: DataPaths,
    manager: DownloadManager,
    snapshot: Snapshot,
    progress: HashMap<String, Progress>,
    /// Download speeds (MiB/s) of the running element's last reports, oldest first, for the Downloads page's chart: `(app name, samples)`.
    speed: (String, VecDeque<f32>),
    /// Pauses the queue while the connection is down.
    offline: connectivity::OfflineWatch,
    updates: HashSet<String>,
    /// The stores' own launchers the user chose in place of Heronite's tools.
    launchers: Vec<StoreLauncher>,
    launcher_recheck: heronite_epic::egl::Recheck,
    /// `HERONITE_DEBUG_FAKE_UPDATE=<appName>`: shows an update for screenshots.
    fake_update: Option<String>,
    busy: HashMap<String, Busy>,
    account: Account,
    stats: Stats,
    pub refreshing: bool,
    /// Queue the updates found by the refresh in progress (`autoUpdateGames`).
    auto_update_after_refresh: bool,
    /// The refresh in progress is a background check: no success toast.
    quiet_refresh: bool,
    /// Games being played (the hub tells us): they are updated after they exit.
    playing: HashSet<String>,
    deferred: HashSet<String>,
    /// Games whose automatic update failed: not retried until the next start (the periodic check would otherwise fail again every few hours).
    auto_failed: HashSet<String>,
    /// Collection keys (`runner_appName`) currently missing or on an offline drive, mirrored from `InstallHealth` so stale updates are hidden.
    unhealthy: HashSet<String>,
    pub logging_in: bool,
    /// An Epic logout runs: the account going away is not an expired sign-in.
    pub(super) logging_out: bool,
    /// Last problem of login / refresh, for the Epic page.
    pub last_error: Option<String>,
    eos: EosStatus,
    eos_games: HashMap<String, EosEntry>,
    free_games: FreeGamesState,
    gog: StoreState,
    amazon: StoreState,
    itch: StoreState,
    /// The Amazon sign-in in progress (nile's verifier, needed to register).
    amazon_login: Option<heronite_amazon::user::LoginRequest>,
    itch_oauth: Option<heronite_itch::user::OAuthLoginRequest>,
    /// What the extensions were told of the queue last (`downloads.changed`).
    ext_told: ext::Told,
    /// The queue as the extensions see it, kept while one observes it.
    ext_view: Option<heronite_ext::downloads::DownloadQueue>,
    /// The extension whose pause holds the queue now.
    ext_pause: ext::ExtPause,
    /// Games of the Amazon Games app are being brought in (`amazon_app`).
    amazon_app_importing: bool,
    /// GOG Galaxy's games are being looked for (`gog_galaxy`).
    gog_galaxy_importing: bool,
    itch_scanning: bool,
    itch_rescan: Option<itch_app::Scan>,
    /// The Amazon Games app's list of installed games as it was last read.
    amazon_app_seen: Option<Stamp>,
    itch_app_seen: itch_app::Seen,
}

impl EventEmitter<DownloadsEvent> for Downloads {}

impl Downloads {
    pub fn new(data_paths: DataPaths, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = unbounded::<DmEvent>();
        let fake = crate::env::value("HERONITE_DEBUG_FAKE_DOWNLOAD");
        let job: Arc<dyn Job> = if fake.is_some() {
            Arc::new(debug::FakeJob)
        } else {
            // legendary is located when the first element runs.
            Arc::new(LazyJob { data_paths: data_paths.clone() })
        };
        let notify = move |ev| {
            let _ = tx.unbounded_send(ev);
        };
        // The fake queue must never reach download-manager.json.
        let manager = if fake.is_some() {
            let file =
                if fake.as_deref() == Some(debug::SAVED_QUEUE) { heronite_epic::queue::load(&data_paths) } else { Default::default() };
            DownloadManager::new_ephemeral(data_paths.clone(), job, notify, file)
        } else {
            DownloadManager::new(data_paths.clone(), job, notify)
        };
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update(cx, |this, cx| this.on_manager_event(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let health = crate::services::install_health(cx);
        let unhealthy = health.read(cx).unhealthy_keys();
        cx.subscribe(&health, |this, health, _: &crate::services::install_health::InstallHealthEvent, cx| {
            let next = health.read(cx).unhealthy_keys();
            if this.unhealthy != next {
                this.unhealthy = next;
                cx.notify();
            }
        })
        .detach();

        let paths = data_paths.clone();
        manager.set_folder_check(Arc::new(move |folder| store_launcher::holds_a_launchers_game(&paths, folder)));
        let snapshot = manager.snapshot();
        let launchers = store_launcher::chosen(&data_paths);
        let free_games = free_games::initial_state(&data_paths);
        let mut this = Self {
            data_paths,
            launchers,
            launcher_recheck: Default::default(),
            manager,
            snapshot,
            progress: HashMap::new(),
            speed: Default::default(),
            offline: Default::default(),
            updates: HashSet::new(),
            fake_update: crate::env::value("HERONITE_DEBUG_FAKE_UPDATE"),
            busy: HashMap::new(),
            account: Account::default(),
            stats: Stats::default(),
            refreshing: false,
            auto_update_after_refresh: false,
            quiet_refresh: false,
            playing: HashSet::new(),
            deferred: HashSet::new(),
            auto_failed: HashSet::new(),
            unhealthy,
            logging_in: false,
            logging_out: false,
            last_error: None,
            eos: EosStatus::default(),
            eos_games: HashMap::new(),
            free_games,
            gog: StoreState::default(),
            amazon: StoreState::default(),
            itch: StoreState::default(),
            amazon_login: None,
            itch_oauth: None,
            ext_told: Default::default(),
            ext_view: None,
            ext_pause: Default::default(),
            amazon_app_importing: false,
            gog_galaxy_importing: false,
            itch_scanning: false,
            itch_rescan: None,
            amazon_app_seen: None,
            itch_app_seen: Default::default(),
        };
        this.reload_local(cx);
        this.eos_reload(false, cx);
        // Runs one operation at startup (end-to-end checks with a fake legendary); see `debug_op`.
        if let Some(op) = crate::env::value("HERONITE_DEBUG_EPIC_OP") {
            this.debug_op(&op, cx);
        }
        if let Some(app) = fake {
            this.seed_fake(&app);
        } else if let Some(app) = crate::env::value("HERONITE_DEBUG_QUEUE_INSTALL") {
            // Integration check with a fake legendary (HERONITE_LEGENDARY_BIN): queues a real install.
            this.debug_queue_install(&app, cx);
        } else if !crate::env::flag("HERONITE_DISABLE_IDLE_JOBS") && heronite_platform::features::any_store() {
            this.spawn_idle_jobs(cx);
            this.spawn_offline_watch(cx);
        }
        this
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn account(&self) -> &Account {
        &self.account
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// `dlcList` / `thirdPartyManagedApp` of an Epic game from the library file.
    pub fn game_flags(&self, app_name: &str) -> GameFlags {
        self.stats.flags.get(app_name).copied().unwrap_or_default()
    }

    fn is_healthy(&self, runner: &str, app_name: &str) -> bool {
        is_healthy_in(&self.unhealthy, runner, app_name)
    }

    pub(super) fn healthy_epic_updates(&self) -> impl Iterator<Item = &String> {
        self.updates.iter().filter(|a| self.launcher_of("legendary", a).is_none() && self.is_healthy("legendary", a))
    }

    pub(super) fn healthy_store_updates(&self, store: Store) -> impl Iterator<Item = &String> {
        let runner = store.runner();
        self.store(store).updates.iter().filter(move |a| self.launcher_of(runner, a).is_none() && self.is_healthy(runner, a))
    }

    /// Updates of `store` whose install is currently present on disk.
    pub fn store_updates_count(&self, store: Store) -> usize {
        self.healthy_store_updates(store).count()
    }

    /// A GOG game installed on an older build: it gets no updates until "Update to the latest version".
    pub fn is_pinned(&self, app_name: &str) -> bool {
        self.store(Store::Gog).pinned.contains(app_name)
    }

    pub fn has_update(&self, app_name: &str) -> bool {
        self.has_real_update(app_name) || self.fake_update.as_deref() == Some(app_name)
    }

    /// The Collection's keys (`runner_appName`) of the games whose update is not in the queue, in a fixed order.
    pub fn updates_to_queue(&self) -> Vec<String> {
        let of = |runner: &'static str, app: &String| self.queued(app).is_none().then(|| format!("{runner}_{app}"));
        let mut keys: Vec<String> = self.healthy_epic_updates().filter_map(|a| of("legendary", a)).collect();
        for store in Store::ALL {
            keys.extend(self.healthy_store_updates(store).filter_map(|a| of(store.runner(), a)));
        }
        keys.extend(self.fake_update.iter().filter(|a| !self.has_real_update(a)).filter_map(|a| of("legendary", a)));
        keys.sort();
        keys
    }

    /// App names of every game with an update waiting (any store).
    pub fn update_apps(&self) -> HashSet<String> {
        let mut all: HashSet<String> = self
            .healthy_epic_updates()
            .chain(self.healthy_store_updates(Store::Gog))
            .chain(self.healthy_store_updates(Store::Amazon))
            .chain(self.healthy_store_updates(Store::Itch))
            .cloned()
            .collect();
        all.extend(self.fake_update.clone());
        all
    }

    fn has_real_update(&self, app_name: &str) -> bool {
        let waits = |updates: &HashSet<String>, runner: &str| {
            updates.contains(app_name) && self.launcher_of(runner, app_name).is_none() && self.is_healthy(runner, app_name)
        };
        waits(&self.updates, "legendary") || Store::ALL.into_iter().any(|s| waits(&self.store(s).updates, s.runner()))
    }

    /// Epic's updates only (the Epic page).
    pub fn epic_updates_count(&self) -> usize {
        let n = self.healthy_epic_updates().count();
        let fake = self.fake_update.as_ref().is_some_and(|a| !(self.updates.contains(a) && self.is_healthy("legendary", a)));
        n + usize::from(fake)
    }

    pub fn busy_of(&self, app_name: &str) -> Option<&Busy> {
        self.busy.get(app_name)
    }

    /// App names currently busy or waiting in the download queue.
    pub fn active_app_names(&self) -> std::collections::BTreeSet<String> {
        self.busy.keys().chain(self.snapshot.queue.iter().map(|e| &e.params.app_name)).cloned().collect()
    }

    pub fn playing_app_names(&self) -> std::collections::BTreeSet<String> {
        self.playing.iter().cloned().collect()
    }

    pub fn progress_of(&self, app_name: &str) -> Option<&Progress> {
        self.progress.get(app_name)
    }

    /// The download speeds (MiB/s) of `app_name`'s last reports, oldest first; empty unless it is the running element.
    pub fn speed_samples(&self, app_name: &str) -> &VecDeque<f32> {
        static NONE: VecDeque<f32> = VecDeque::new();
        if self.speed.0 == app_name {
            &self.speed.1
        } else {
            &NONE
        }
    }

    /// Queue element for the game (running first, then waiting).
    pub fn queued(&self, app_name: &str) -> Option<(usize, &DmElement)> {
        self.snapshot.queue.iter().enumerate().find(|(_, e)| e.params.app_name == app_name)
    }

    fn emit(&self, cx: &mut Context<Self>, ev: DownloadsEvent) {
        cx.emit(ev);
    }

    pub fn toast(&self, cx: &mut Context<Self>, text: impl Into<String>, error: bool) {
        let text = text.into();
        log::info!("downloads: {text}");
        self.emit(cx, DownloadsEvent::Toast(text, error));
    }

    /// Account, stats and updates of every store from files on disk.
    pub fn reload_local(&mut self, cx: &mut Context<Self>) {
        for store in Store::ALL {
            self.store_reload_local(store, cx);
        }
        self.epic_reload_local(cx);
    }

    pub(super) fn epic_reload_local(&self, cx: &mut Context<Self>) {
        let data_paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (info, signed_in, updates, stats) = cx
                .background_spawn(async move {
                    let info = user::sync_user_info(&data_paths).ok().flatten();
                    let signed_in = user::is_logged_in(&data_paths);
                    (info, signed_in, library::updates_available(&data_paths), library_file::read_stats(&data_paths))
                })
                .await;
            this.update(cx, |this, cx| {
                // legendary deletes its login when Epic refuses it.
                let lost = this.account.logged_in && !signed_in && !this.logging_out;
                this.apply_account(info);
                if lost {
                    this.mark_expired(None, cx);
                }
                this.updates = updates.into_iter().collect();
                this.stats = stats;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_account(&mut self, info: Option<UserInfo>) {
        self.account = match info {
            Some(i) => Account { logged_in: true, name: i.display_name, expired: false },
            None => Account { expired: self.account.expired, ..Account::default() },
        };
    }

    /// The saved sign-in of a store (`None`: Epic) stopped working: it shows as logged out with "Log in again" and a message in place of the raw failure, said once.
    pub(super) fn mark_expired(&mut self, store: Option<Store>, cx: &mut Context<Self>) {
        let name = store.map_or("Epic Games", Store::name);
        let message = tr!("Your {store} sign-in expired. Log in again to download, update and sync saves.", store = name);
        let (account, last_error) = match store {
            None => (&mut self.account, &mut self.last_error),
            Some(s) => {
                let st = self.store_mut(s);
                (&mut st.account, &mut st.last_error)
            }
        };
        let first = !account.expired;
        account.logged_in = false;
        account.expired = true;
        *last_error = Some(message.clone());
        log::warn!("downloads: the {name} sign-in expired");
        if first {
            if !crate::system::has_window(cx) {
                crate::system::notify::send(name.to_string(), message.clone());
            }
            self.toast(cx, message, true);
        }
        cx.notify();
    }
}

/// Whether `(runner, app_name)` is not currently flagged as missing or offline by `InstallHealth`.
fn is_healthy_in(unhealthy: &HashSet<String>, runner: &str, app_name: &str) -> bool {
    if unhealthy.is_empty() {
        return true;
    }
    !unhealthy.contains(&format!("{runner}_{app_name}"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::is_healthy_in;

    #[test]
    fn unhealthy_keys_filter_only_matching_runner_and_app() {
        let unhealthy = HashSet::from(["legendary_Fortnite".to_string(), "gog_1234".to_string()]);
        assert!(!is_healthy_in(&unhealthy, "legendary", "Fortnite"));
        assert!(is_healthy_in(&unhealthy, "legendary", "Calluna"));
        assert!(!is_healthy_in(&unhealthy, "gog", "1234"));
        assert!(is_healthy_in(&unhealthy, "nile", "1234"));
        assert!(is_healthy_in(&HashSet::new(), "legendary", "Fortnite"));
    }
}
