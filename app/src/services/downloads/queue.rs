use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::*;
use heronite_amazon::cmd::Nile;
use heronite_amazon::ops::NileJob;
use heronite_data::DataPaths;
use heronite_epic::cmd::{Cancel, Legendary};
use heronite_epic::manager::{DmState, DownloadManager, Event as DmEvent, Job, JobResult};
use heronite_epic::ops::{self, LegendaryJob};
use heronite_epic::progress::Progress;
use heronite_epic::queue::{DmElement, DmStatus, ElementKind, InstallParams};
use heronite_epic::util::parse_size;
use heronite_gog::cmd::Gogdl;
use heronite_gog::ops::GogJob;
use heronite_i18n::tr;
use heronite_launch::net::{Net, SystemNet};
use serde_json::Value;

use super::connectivity::{self, Check};
use super::{library_entry, Downloads, DownloadsEvent, InstallRequest, QueueState};

/// Reports kept for the speed chart (legendary, gogdl and nile report about once a second: about a minute and a half).
const SPEED_SAMPLES: usize = 90;

/// Xbox and store extensions share the Collection's sideload runner. A
/// store label alone can belong to an extension with the same name.
pub(super) fn xbox_game(el: &DmElement) -> bool {
    cfg!(target_os = "linux")
        && el.params.runner == "sideload"
        && heronite_data::xbox::pc_id(&el.params.app_name).is_some()
        && el.params.game_info.get("xbox_pc") == Some(&Value::Bool(true))
}

/// What an element still has to download, in bytes, when its size is known.
pub fn left_bytes(el: &DmElement, progress: Option<&Progress>) -> Option<f64> {
    let size = el.params.size.as_deref().and_then(parse_size)?;
    // Not `downloaded_mib`: it leaves out what earlier runs brought.
    let done = progress.map_or(0., |p| p.percent.clamp(0., 100.) / 100.);
    Some(size * (1. - done))
}

/// Butler, Xodus and extension downloads start over after a pause or stop.
pub fn starts_over(el: &DmElement) -> bool {
    matches!(el.params.runner.as_str(), "itch" | crate::services::extensions::STORE_RUNNER)
}

/// Updates and DLCs have no folder of their own. A sideload's installer
/// manages its partial files even if a saved queue names a folder.
pub(crate) fn can_delete(el: &DmElement) -> bool {
    el.params.runner != "sideload" && !starts_over(el) && el.partial_folder().is_some()
}

impl Downloads {
    pub fn queue_state(&self, app_name: &str) -> Option<QueueState> {
        let (index, _) = self.queued(app_name)?;
        Some(match (index, self.snapshot.state) {
            (0, DmState::Running) => QueueState::Downloading,
            (0, DmState::Paused) => QueueState::Paused,
            _ => QueueState::Waiting,
        })
    }

    /// What the queued downloads (all but `except`'s) still have to bring: `(install path, bytes)`, for the install dialogs' free space.
    pub fn queued_needs(&self, except: &str) -> Vec<(String, f64)> {
        self.snapshot
            .queue
            .iter()
            .filter(|e| e.params.app_name != except)
            .filter_map(|e| Some((e.params.path.clone(), left_bytes(e, self.progress.get(&e.params.app_name))?)))
            .collect()
    }

    pub fn is_running(&self) -> bool {
        self.snapshot.state == DmState::Running
    }

    /// The app is quitting: pauses the queue the way the Pause button does (the element stays queued and resumes at the next start).
    pub fn pause_for_shutdown(&mut self) {
        self.manager.pause_for_shutdown();
    }

    /// The queue's worker is gone (nothing of it is running any more).
    pub fn queue_idle(&self) -> bool {
        self.manager.is_idle()
    }

    pub(super) fn on_manager_event(&mut self, ev: DmEvent, cx: &mut Context<Self>) {
        match ev {
            DmEvent::Progress { app_name, progress } => {
                let prev = self.progress.get(&app_name);
                if prev.is_none_or(|p| p.percent != progress.percent || p.downloaded_mib != progress.downloaded_mib) {
                    self.offline.moved(Instant::now());
                }
                if self.speed.0 != app_name {
                    self.speed = (app_name.clone(), VecDeque::new());
                }
                if self.speed.1.len() == SPEED_SAMPLES {
                    self.speed.1.pop_front();
                }
                self.speed.1.push_back(progress.down_speed as f32);
                self.progress.insert(app_name, progress);
                self.tell_extensions(true, cx);
            }
            DmEvent::Changed => {
                let next = self.manager.snapshot();
                // Removing a paused item emits no Finished event. Its
                // partial files may now be retried or uninstalled.
                if self.snapshot.state == DmState::Paused
                    && self.snapshot.queue.first().is_some_and(|el| {
                        el.start_time > 0 && xbox_game(el) && next.queue.first().is_none_or(|n| n.params.app_name != el.params.app_name)
                    })
                {
                    self.emit(cx, DownloadsEvent::LibraryChanged);
                }
                self.snapshot = next;
                let alive: HashSet<&str> = self.snapshot.queue.iter().map(|e| e.params.app_name.as_str()).collect();
                self.progress.retain(|app, _| alive.contains(app.as_str()));
                // How far it was is gone with its files.
                if let Some(cur) = self.snapshot.queue.first().filter(|e| self.snapshot.state != DmState::Running && starts_over(e)) {
                    self.progress.remove(&cur.params.app_name);
                }
                if !alive.contains(self.speed.0.as_str()) {
                    self.speed = Default::default();
                }
                self.ext_pause.on_state(self.snapshot.state);
                self.tell_extensions(false, cx);
            }
            DmEvent::Finished { element, error } => {
                let title = element.params.title();
                let install = element.kind == ElementKind::Install;
                // Both a first install and an update can leave partial
                // files, which the worker has reconciled with the library.
                if element.status != Some(DmStatus::Done) && xbox_game(&element) {
                    self.emit(cx, DownloadsEvent::LibraryChanged);
                }
                match element.status {
                    Some(DmStatus::Done) => {
                        self.auto_failed.remove(&element.params.app_name);
                        let done = if install {
                            tr!("{title}: installation finished", title = title.clone())
                        } else {
                            tr!("{title}: update finished", title = title.clone())
                        };
                        self.toast(cx, done, false);
                        if !crate::system::has_window(cx) {
                            crate::system::notify::send(
                                title.clone(),
                                if install { tr!("Installation finished") } else { tr!("Update finished") },
                            );
                        }
                        self.progress.remove(&element.params.app_name);
                        self.emit(cx, DownloadsEvent::LibraryChanged);
                        self.reload_local(cx);
                        if xbox_game(&element) {
                            crate::services::xbox_library(cx).update(cx, |s, cx| s.sync_quietly(cx));
                        }
                        if element.kind == ElementKind::Install {
                            // Desktop / menu / Steam shortcuts from the General settings.
                            let runner = if element.params.runner.is_empty() { "legendary" } else { element.params.runner.as_str() };
                            crate::system::shortcuts::spawn_on_game_added(
                                cx,
                                &self.data_paths,
                                runner,
                                &element.params.app_name,
                                |this, o, cx| {
                                    if let Some(m) = o.summary() {
                                        this.toast(cx, m.text, m.error);
                                    }
                                },
                            );
                        }
                    }
                    Some(DmStatus::Error) => {
                        if element.kind == ElementKind::Update {
                            self.auto_failed.insert(element.params.app_name.clone());
                        }
                        let why = error.unwrap_or_default();
                        // A store extension's download ("sideload") is not legendary's either.
                        let legendary = !matches!(element.params.runner.as_str(), "gog" | "nile" | "itch" | "sideload");
                        if legendary && heronite_epic::session::legendary_expired(&why) && !self.account.expired {
                            // Its message says what to do; the history keeps legendary's.
                            self.mark_expired(None, cx);
                            self.reload_local(cx);
                            return cx.notify();
                        }
                        let first = why.lines().next().unwrap_or("").to_string();
                        let failed = match (install, first.is_empty()) {
                            (true, true) => tr!("{title}: installation failed", title = title.clone()),
                            (true, false) => tr!("{title}: installation failed ({reason})", title = title.clone(), reason = first),
                            (false, true) => tr!("{title}: update failed", title = title.clone()),
                            (false, false) => tr!("{title}: update failed ({reason})", title = title.clone(), reason = first),
                        };
                        self.toast(cx, failed, true);
                        if !crate::system::has_window(cx) {
                            crate::system::notify::send(
                                title.clone(),
                                if install { tr!("Installation failed") } else { tr!("Update failed") },
                            );
                        }
                    }
                    _ => {}
                }
            }
            DmEvent::HeldOffline { element } => {
                log::info!("downloads: {} failed while offline, the queue waits", element.params.app_name);
                if xbox_game(&element) {
                    self.emit(cx, DownloadsEvent::LibraryChanged);
                }
                // Paused already: the tick must not read the old state and let go.
                self.snapshot = self.manager.snapshot();
                self.offline.did_pause();
                self.offline_notice(tr!("No internet connection: downloads paused"), true, cx);
            }
            DmEvent::RemoveFailed { title, folder } => {
                self.toast(cx, tr!("{title}: the downloaded files could not be deleted from {folder}", title, folder), true);
            }
        }
        cx.notify();
    }

    /// Queues an install (and its DLCs) the way Heroic's `install` handler does.
    pub fn queue_install(&mut self, req: InstallRequest, cx: &mut Context<Self>) {
        let manager = self.manager.clone();
        let data_paths = self.data_paths.clone();
        let app_name = req.game_info.get("app_name").and_then(Value::as_str).unwrap_or_default().to_string();
        let runner = req.game_info.get("runner").and_then(Value::as_str).filter(|r| !r.is_empty()).unwrap_or("legendary").to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if req.wine_prefix.is_some() || req.wine_version.is_some() {
                        ops::write_wine_config(
                            &data_paths,
                            &app_name,
                            req.wine_prefix.as_deref().unwrap_or(""),
                            req.wine_version.as_ref(),
                        )?;
                    }
                    let base = InstallParams {
                        app_name: app_name.clone(),
                        path: req.path.clone(),
                        install_dlcs: req.dlcs.clone(),
                        sdl_list: req.sdl_tags.clone(),
                        install_language: req.language.clone(),
                        runner: runner.clone(),
                        platform_to_install: req.platform.clone(),
                        game_info: req.game_info.clone(),
                        size: req.size.clone(),
                        ignore_free_space: req.ignore_free_space,
                        build: req.build.clone(),
                        upload: req.upload,
                        ..Default::default()
                    };
                    add_install(&manager, &data_paths, base);
                    anyhow::Ok(())
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(()) => this.toast(cx, tr!("Added to the download queue"), false),
                Err(err) => this.toast(cx, tr!("Could not queue the installation: {error}", error = format!("{err:#}")), true),
            })
            .ok();
        })
        .detach();
    }

    /// Install of a store extension's game whose plan is a `download`:
    /// Heronite downloads its ROM as a job of the queue
    /// ([`crate::services::extensions::run_download_job`]).
    pub fn queue_store_download(&mut self, game: &heronite_data::CollectionGame, cx: &mut Context<Self>) {
        if self.queued(&game.app_name).is_some() {
            self.toast(cx, tr!("{title} is already in the download queue", title = game.title.clone()), false);
            return;
        }
        let Some(params) = crate::services::extensions::queue_element(game) else { return };
        let manager = self.manager.clone();
        cx.background_spawn(async move { manager.add(DmElement::new(ElementKind::Install, params)) }).detach();
        self.toast(cx, tr!("Added to the download queue"), false);
    }

    /// `updateGame`: queues an update of an installed game (any store).
    pub fn queue_update(&mut self, game_info: Value, cx: &mut Context<Self>) {
        let manager = self.manager.clone();
        let app = game_info.get("app_name").and_then(Value::as_str).unwrap_or_default().to_string();
        // Patching the files of a running game, or while a verify or move works on them.
        if self.playing.contains(&app) {
            self.toast(cx, tr!("The game is running: close it first"), true);
            return;
        }
        if self.busy.contains_key(&app) {
            self.toast(cx, tr!("Another operation is running for this game"), true);
            return;
        }
        let runner = game_info.get("runner").and_then(Value::as_str).filter(|r| !r.is_empty()).unwrap_or("legendary").to_string();
        let path = game_info.pointer("/install/install_path").and_then(Value::as_str).unwrap_or_default().to_string();
        let platform = game_info.pointer("/install/platform").and_then(Value::as_str).unwrap_or("Windows").to_string();
        cx.background_spawn(async move {
            // No size: the stores only tell the whole game's, and an update brings the changed files.
            manager.add(DmElement::new(
                ElementKind::Update,
                InstallParams { app_name: app, path, runner, platform_to_install: platform, game_info, ..Default::default() },
            ));
        })
        .detach();
        self.toast(cx, tr!("Update added to the download queue"), false);
    }

    /// The user's pause: it also holds after a restart (the connection's and the shutdown's pauses do not).
    pub fn pause(&mut self) {
        self.offline.release();
        self.ext_pause.forget();
        self.manager.pause_by_user();
    }

    pub fn resume(&mut self) {
        self.offline.release();
        self.ext_pause.forget();
        self.manager.resume();
    }

    /// The queue waits for the connection to come back (it resumes alone).
    pub fn paused_offline(&self) -> bool {
        self.offline.is_paused()
    }

    /// Looks at the connection while the queue downloads or waits for it.
    pub(super) fn spawn_offline_watch(&mut self, cx: &mut Context<Self>) {
        // A failure while offline holds the queue (this watch resumes it).
        self.manager.set_offline_check(Arc::new(|| !(connectivity::has_network() && SystemNet.is_online())));
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(connectivity::TICK).await;
            if this.update(cx, |this, cx| this.offline_tick(cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    fn offline_tick(&mut self, cx: &mut Context<Self>) {
        let state = self.snapshot.state;
        // Resumed, paused again or emptied by the user meanwhile.
        if self.offline.is_paused() && (state != DmState::Paused || self.snapshot.queue.is_empty()) {
            self.offline.release();
        }
        let running = state == DmState::Running && !self.snapshot.queue.is_empty();
        if !running && !self.offline.is_paused() {
            self.offline.idle();
            return;
        }
        match self.offline.check(running, connectivity::has_network(), Instant::now()) {
            Check::Nothing => {}
            Check::Pause => self.pause_offline(cx),
            Check::Resume => self.resume_online(cx),
            check @ (Check::PauseIfOffline | Check::ResumeIfOnline) => {
                self.offline.probe_started();
                cx.spawn(async move |this, cx| {
                    let online = cx.background_spawn(async { SystemNet.is_online() }).await;
                    this.update(cx, |this, cx| {
                        this.offline.probe_ended();
                        // The queue may have changed while the probe ran.
                        let state = this.snapshot.state;
                        match check {
                            Check::PauseIfOffline if !online && state == DmState::Running && this.offline.stalled(Instant::now()) => {
                                this.pause_offline(cx)
                            }
                            Check::ResumeIfOnline if online && this.offline.is_paused() && state == DmState::Paused => {
                                this.resume_online(cx)
                            }
                            _ => {}
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Pauses for the connection: the element stays first and resumes later.
    fn pause_offline(&mut self, cx: &mut Context<Self>) {
        log::info!("downloads: no internet connection, pausing the queue");
        self.manager.pause();
        self.offline.did_pause();
        self.offline_notice(tr!("No internet connection: downloads paused"), true, cx);
    }

    fn resume_online(&mut self, cx: &mut Context<Self>) {
        log::info!("downloads: back online, resuming the queue");
        self.offline.release();
        self.manager.resume();
        self.offline_notice(tr!("Back online: downloads resumed"), false, cx);
    }

    fn offline_notice(&self, text: &str, error: bool, cx: &mut Context<Self>) {
        if !crate::system::has_window(cx) {
            crate::system::notify::send(tr!("Downloads"), text);
        }
        self.toast(cx, text, error);
    }

    /// At start: a queue left from the last run waits for the network instead of failing its first element.
    pub(super) fn start_queue_when_online(&mut self, cx: &mut Context<Self>) {
        // A queue the user paused stays paused (and needs no network check).
        if self.snapshot.queue.is_empty() || self.manager.is_user_paused() {
            self.manager.start();
            return;
        }
        cx.spawn(async move |this, cx| {
            let online = cx.background_spawn(async { connectivity::has_network() && SystemNet.is_online() }).await;
            this.update(cx, |this, cx| {
                if online {
                    this.manager.start();
                } else {
                    log::info!("downloads: offline at start, the queue waits for the connection");
                    this.manager.pause();
                    this.offline.did_pause();
                    this.offline_notice(tr!("No internet connection: downloads paused"), true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Stops `app_name`, while it is the one at the head of the queue.
    pub fn cancel_current(&mut self, app_name: &str, remove_downloaded: bool) {
        let delete = remove_downloaded && self.queued(app_name).is_some_and(|(_, el)| can_delete(el));
        self.manager.cancel_current(app_name, delete);
    }

    pub fn remove_from_queue(&mut self, app_name: &str) {
        self.manager.remove(app_name);
    }

    pub fn move_in_queue(&mut self, app_name: &str, up: bool) {
        self.manager.move_element(app_name, up);
    }

    /// Moves a waiting element to `index` of the queue (1 = next).
    pub fn move_in_queue_to(&mut self, app_name: &str, index: usize) {
        self.manager.move_to(app_name, index);
    }

    pub fn clear_finished(&mut self) {
        self.manager.clear_finished();
    }

    pub fn clear_finished_item(&mut self, app_name: &str) {
        self.manager.clear_finished_item(app_name);
    }

    /// Queues a failed install or update of the history again, with what it was queued with (an install brings its DLCs again).
    pub fn retry(&mut self, app_name: &str, cx: &mut Context<Self>) {
        let Some(el) = self.snapshot.finished.iter().find(|e| e.params.app_name == app_name).cloned() else { return };
        if self.queued(app_name).is_some() {
            return;
        }
        if el.kind == ElementKind::Update || xbox_game(&el) {
            if self.playing.contains(app_name) {
                self.toast(cx, tr!("The game is running: close it first"), true);
                return;
            }
            if self.busy.contains_key(app_name) {
                self.toast(cx, tr!("Another operation is running for this game"), true);
                return;
            }
        }
        self.manager.clear_finished_item(app_name);
        let (manager, data_paths) = (self.manager.clone(), self.data_paths.clone());
        cx.background_spawn(async move {
            match el.kind {
                ElementKind::Install => add_install(&manager, &data_paths, el.params),
                ElementKind::Update => manager.add(DmElement::new(ElementKind::Update, el.params)),
            }
        })
        .detach();
        self.toast(cx, tr!("Added to the download queue"), false);
    }

    /// Installs one owned DLC of an installed game into the game's folder (Heroic's `DLC` row: a normal install of the DLC with the base game's path and platform, no components of its own).
    pub fn install_dlc(&mut self, dlc_info: Value, base_path: &str, platform: &str, size: Option<String>, cx: &mut Context<Self>) {
        self.queue_install(
            InstallRequest {
                game_info: dlc_info,
                path: base_path.to_string(),
                platform: platform.to_string(),
                sdl_tags: Vec::new(),
                dlcs: Vec::new(),
                language: "en-US".into(),
                size,
                wine_prefix: None,
                wine_version: None,
                ignore_free_space: false,
                build: None,
                upload: None,
            },
            cx,
        );
    }
}

/// Queues an install and, for Epic, its DLCs as elements of their own (GOG installs the chosen DLCs with the game: gogdl takes them along).
fn add_install(manager: &DownloadManager, data_paths: &DataPaths, mut base: InstallParams) {
    if base.runner == "nile" {
        // The folder nile creates, which "Stop, delete files" deletes.
        let title = base.game_info.get("title").and_then(Value::as_str).map(str::to_string);
        let folder = heronite_amazon::ops::install_folder_name(title.as_deref(), &base.app_name);
        if let Some(info) = base.game_info.as_object_mut() {
            info.insert("folder_name".into(), Value::String(folder));
        }
    }
    if base.runner == "itch" {
        // butler names the folder and its job deletes an unfinished one. This one is of the game's other installed file:
        // "Stop, delete files" must not reach it.
        if let Some(info) = base.game_info.as_object_mut() {
            info.remove("folder_name");
        }
    }
    manager.add(DmElement::new(ElementKind::Install, base.clone()));
    let separate_dlcs = if base.runner == "legendary" { base.install_dlcs.as_slice() } else { &[] };
    for dlc in separate_dlcs {
        // The queue lists the DLC under its own title and cover.
        let game_info = library_entry(data_paths, dlc).unwrap_or_else(|| {
            // It installs into the base game's folder: never one to delete.
            let mut info = base.game_info.clone();
            if let Some(obj) = info.as_object_mut() {
                obj.insert("install".into(), serde_json::json!({"is_dlc": true}));
            }
            info
        });
        manager.add(DmElement::new(
            ElementKind::Install,
            InstallParams { app_name: dlc.clone(), install_dlcs: Vec::new(), game_info, size: None, ..base.clone() },
        ));
    }
}

/// Locates the element's tool (legendary, gogdl or nile; itch.io's job finds butler itself) when it runs (cheap to create, and picks up a binary changed in the settings).
pub(super) struct LazyJob {
    pub(super) data_paths: DataPaths,
}

impl Job for LazyJob {
    fn run(&self, element: &DmElement, cancel: &Cancel, on_progress: &mut dyn FnMut(Progress)) -> JobResult {
        let paths = self.data_paths.clone();
        let failed = |err: anyhow::Error| JobResult { status: DmStatus::Error, error: Some(format!("{err:#}")) };
        match element.params.runner.as_str() {
            "gog" => match Gogdl::locate_or_install(&paths) {
                Ok(gogdl) => GogJob { paths, gogdl }.run(element, cancel, on_progress),
                Err(err) => failed(err),
            },
            "nile" => match Nile::locate_or_install(&paths) {
                Ok(nile) => NileJob { paths, nile }.run(element, cancel, on_progress),
                Err(err) => failed(err),
            },
            "itch" => heronite_itch::ops::ItchJob { paths }.run(element, cancel, on_progress),
            #[cfg(target_os = "linux")]
            _ if xbox_game(element) => super::xbox::run(&paths, element, cancel, on_progress),
            // A store extension's game: Heronite downloads the file its plan names.
            crate::services::extensions::STORE_RUNNER => {
                crate::services::extensions::run_download_job(&paths, element, cancel, on_progress)
            }
            _ => match Legendary::locate(&paths) {
                Ok(legendary) => LegendaryJob { data_paths: paths, legendary }.run(element, cancel, on_progress),
                Err(err) => failed(err),
            },
        }
    }
}
