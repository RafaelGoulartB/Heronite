use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::hooks::Hook;
use heronite_data::DataPaths;
use heronite_emulation::saves::{
    backup_after_play, capture_snapshot, finish_session_after, notification, periodic_backup, roots as save_roots, AfterPlay,
    PeriodicBackups, SavesBackupResult, SavesEnv, SavesGame, SessionWatcher, Snapshot, AFTER_SESSION_GRACE,
};
use heronite_emulation::{remember_save_state_key, HostEnv};
use heronite_i18n::tr;
use heronite_launch::hooks::HookGame;
use heronite_launch::probe::Probe;
use heronite_launch::{LaunchEvent, SystemProbe};
use heronite_media::capture::{ActiveGame, CaptureConfig, CaptureEvent, CaptureService, GameOutput, ServiceOptions};

use crate::runtime::{GameRuntime, SessionInfo};

static PENDING: AtomicUsize = AtomicUsize::new(0);

pub fn busy() -> bool {
    PENDING.load(Ordering::SeqCst) > 0
}

#[derive(Clone, Debug)]
pub enum SessionEvent {
    /// Result of the post-game work (backup saved / failed).
    Toast { text: String, error: bool },
    /// The capture service reported something (a saved screenshot...).
    Capture(CaptureEvent),
    /// Something outside the Collection changed a game (the in-game overlay's status row): read the library again.
    LibraryChanged,
    /// The in-game overlay wrote to the journal of this game (its key).
    JournalChanged(String),
}

pub struct Session {
    data_paths: DataPaths,
    runtime: Arc<GameRuntime>,
    capture: Option<CaptureService>,
    capture_cfg: Option<CaptureConfig>,
    /// Runner of each game with a capture session (`app_name` -> runner).
    capture_games: HashMap<String, String>,
    /// Games launched and not exited yet (`app_name`).
    running: HashSet<String>,
    /// Save backups of each running game that has them (`app_name`).
    periodic: HashMap<String, PeriodicBackups>,
    /// Before-launch snapshot of the folders a running game can write saves
    /// into (`app_name`), from which the session's changes are learned.
    snapshots: Arc<Mutex<HashMap<String, Snapshot>>>,
    /// Real-time inotify watches of the running games' save folders (`app_name`).
    watchers: Arc<Mutex<HashMap<String, SessionWatcher>>>,
    /// Per-launch cancel flags: set when the game exits so a snapshot still
    /// being taken is not stored for the next launch.
    cancelled: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl EventEmitter<SessionEvent> for Session {}

struct SessionGlobal(Entity<Session>);
impl Global for SessionGlobal {}

/// Creates the service (once). Called by the hub with the shared runtime.
pub fn init(cx: &mut App, data_paths: DataPaths, runtime: Arc<GameRuntime>) -> Entity<Session> {
    if let Some(g) = cx.try_global::<SessionGlobal>() {
        return g.0.clone();
    }
    let entity = cx.new(|_| Session {
        data_paths,
        runtime,
        capture: None,
        capture_cfg: None,
        capture_games: HashMap::new(),
        running: HashSet::new(),
        periodic: HashMap::new(),
        snapshots: Arc::new(Mutex::new(HashMap::new())),
        watchers: Arc::new(Mutex::new(HashMap::new())),
        cancelled: Arc::new(Mutex::new(HashMap::new())),
    });
    cx.set_global(SessionGlobal(entity.clone()));
    entity
}

pub fn get(cx: &App) -> Option<Entity<Session>> {
    cx.try_global::<SessionGlobal>().map(|g| g.0.clone())
}

/// Whether a game this app launched is still running (the save restore waits for it to close).
pub fn is_running(cx: &App, app_name: &str) -> bool {
    get(cx).is_some_and(|s| s.read(cx).running.contains(app_name))
}

/// Whether any game this app launched is running.
pub fn any_running(cx: &App) -> bool {
    get(cx).is_some_and(|s| !s.read(cx).running.is_empty())
}

/// The capture service, once a game was launched (the settings dialog shows its status).
pub fn capture_of(cx: &App) -> Option<CaptureService> {
    get(cx)?.read(cx).capture.clone()
}

impl Session {
    pub fn on_launch_event(&mut self, ev: &LaunchEvent, cx: &mut Context<Self>) {
        match ev {
            LaunchEvent::Launching { app_name } => {
                self.running.insert(app_name.clone());
                self.run_hook(Hook::GameStart, app_name, cx);
                self.begin_capture(app_name, cx);
                self.begin_periodic(app_name, cx);
                self.begin_save_snapshot(app_name);
                self.tell_client(app_name, true, cx);
                crate::services::sync::game_started(cx);
            }
            LaunchEvent::Exited { app_name, elapsed, record, .. } => {
                self.running.remove(app_name);
                self.end_capture(app_name);
                // Before the session is taken out.
                self.run_hook(Hook::GameStop, app_name, cx);
                self.tell_client(app_name, false, cx);
                self.tell_extensions(app_name, Some((*elapsed, record.is_some())), cx);
                let periodic = self.periodic.remove(app_name);
                if let Ok(mut flags) = self.cancelled.lock() {
                    if let Some(flag) = flags.remove(app_name) {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
                let before = self.snapshots.lock().ok().and_then(|mut m| m.remove(app_name));
                let watcher = self.watchers.lock().ok().and_then(|mut m| m.remove(app_name));
                self.game_ended(app_name, *elapsed, record.is_some(), periodic, before, watcher, cx);
            }
            LaunchEvent::Error { app_name, .. } => {
                if self.running.remove(app_name) {
                    self.run_hook(Hook::GameStop, app_name, cx);
                }
                // Not running any more for `launch.running` either.
                if let Some(info) = self.runtime.session_info(app_name) {
                    crate::services::extensions::game_running(&format!("{}_{}", info.runner, info.app_name), false);
                }
                self.end_capture(app_name);
                // Dropping cancels them; one still copying ends on its own.
                self.periodic.remove(app_name);
                if let Ok(mut m) = self.snapshots.lock() {
                    m.remove(app_name);
                }
                if let Ok(mut m) = self.watchers.lock() {
                    m.remove(app_name);
                }
                if let Ok(mut flags) = self.cancelled.lock() {
                    if let Some(flag) = flags.remove(app_name) {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
            }
            // A game picked up again after the app restarted starts here.
            LaunchEvent::Running { app_name, .. } if !self.running.contains(app_name) => {
                self.running.insert(app_name.clone());
                self.begin_capture(app_name, cx);
                self.begin_periodic(app_name, cx);
                self.begin_save_snapshot(app_name);
                self.tell_client(app_name, true, cx);
                crate::services::sync::game_started(cx);
                self.tell_extensions(app_name, None, cx);
            }
            LaunchEvent::Running { app_name, .. } => self.tell_extensions(app_name, None, cx),
            LaunchEvent::Status { .. } | LaunchEvent::Preparing { .. } => {}
        }
    }

    /// The user's hook of every game (Settings → Hooks). A game picked up again
    /// after a restart had its [`Hook::GameStart`] in the run that launched it.
    fn run_hook(&self, hook: Hook, app_name: &str, cx: &mut Context<Self>) {
        let Some(info) = self.runtime.session_info(app_name).filter(|i| i.followed) else { return };
        crate::services::hooks::game(hook, HookGame { app_name: info.app_name, runner: info.runner, title: info.title }, cx);
    }

    /// `game.started` (`ended` none) or `game.stopped` / `session.recorded` (`ended`: how long it ran, and whether its session was written) of the game the launch event is about.
    fn tell_extensions(&mut self, app_name: &str, ended: Option<(Duration, bool)>, cx: &mut Context<Self>) {
        let Some(info) = self.runtime.session_info(app_name) else { return };
        let key = format!("{}_{}", info.runner, info.app_name);
        crate::services::extensions::game_running(&key, ended.is_none());
        let Some(service) = crate::services::extensions::extensions_started(cx) else { return };
        service.update(cx, |s, cx| match ended {
            None => s.game_started(&key, cx),
            Some((elapsed, recorded)) => s.game_stopped(&key, elapsed.as_secs(), recorded, cx),
        });
    }

    /// A game started through a store client (Battle.net...) began or ended: the client is followed until it closes, and looked at when the game ends (what is installed may have changed).
    fn tell_client(&mut self, app_name: &str, started: bool, cx: &mut Context<Self>) {
        let Some(client) = self.runtime.session_info(app_name).and_then(|i| i.client) else { return };
        let Some(clients) = crate::services::clients_started(cx) else { return };
        clients.update(cx, |c, cx| if started { c.game_started(client, cx) } else { c.game_ended(client, cx) });
    }

    /// The Collection applies changed settings while it is open.
    pub fn apply_capture_config(&mut self, settings: &heronite_data::models::ScreenshotsSettings) {
        let cfg = CaptureConfig::from_settings(settings);
        if self.capture_cfg.as_ref() == Some(&cfg) {
            return;
        }
        self.capture_cfg = Some(cfg.clone());
        if let Some(svc) = &self.capture {
            svc.set_config(cfg);
        }
    }

    fn capture_service(&mut self, cx: &mut Context<Self>) -> CaptureService {
        if let Some(svc) = &self.capture {
            return svc.clone();
        }
        let (std_tx, std_rx) = std::sync::mpsc::channel();
        let (tx, mut rx) = unbounded();
        let _ = std::thread::Builder::new().name("capture-events".into()).spawn(move || {
            for ev in std_rx {
                if tx.unbounded_send(ev).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update(cx, |_, cx| cx.emit(SessionEvent::Capture(ev))).is_err() {
                    break;
                }
            }
        })
        .detach();
        // The display of the game's window (Hyprland, Sway), once its pid is known.
        let runtime = self.runtime.clone();
        let game_output = GameOutput(Arc::new(move |game: &ActiveGame| {
            runtime.pid_of(&game.app_name).filter(|pid| *pid > 1).and_then(heronite_overlay::game_window::monitor)
        }));
        let svc = CaptureService::new(
            std_tx,
            ServiceOptions { portal_app_id: Some("app.heronite.Heronite".into()), game_output: Some(game_output), ..Default::default() },
        );
        if let Some(cfg) = self.capture_cfg.clone() {
            svc.set_config(cfg);
        }
        self.capture = Some(svc.clone());
        svc
    }

    /// Starts the capture session of a launched game.
    fn begin_capture(&mut self, app_name: &str, cx: &mut Context<Self>) {
        let Some(info) = self.runtime.session_info(app_name) else { return };
        let started_at = SystemTime::now();
        self.capture_games.insert(info.app_name.clone(), info.runner.clone());
        let data_paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let settings = cx.background_spawn(async move { heronite_data::settings::load(&data_paths) }).await;
            this.update(cx, |this, cx| {
                // The game may have ended while the settings were read.
                if !this.capture_games.contains_key(&info.app_name) {
                    return;
                }
                match settings {
                    Ok(s) => this.apply_capture_config(&s.screenshots),
                    Err(e) => log::warn!("reading the screenshot settings: {e:#}"),
                }
                let svc = this.capture_service(cx);
                svc.begin_session(ActiveGame {
                    app_name: info.app_name,
                    runner: info.runner,
                    title: info.title,
                    aliases: info.aliases,
                    steam_app_id: info.steam_app_id,
                    started_at,
                });
            })
            .ok();
        })
        .detach();
    }

    /// Takes the before-launch snapshot of the folders the running game can
    /// write saves into, off the UI thread, to learn changes at session end.
    fn begin_save_snapshot(&mut self, app_name: &str) {
        if self.snapshots.lock().map(|m| m.contains_key(app_name)).unwrap_or(false) {
            return;
        }
        let Some(info) = self.runtime.session_info(app_name) else { return };
        let paths = self.data_paths.clone();
        let snapshots = self.snapshots.clone();
        let watchers = self.watchers.clone();
        let cancelled = self.cancelled.clone();
        let key = info.app_name.clone();
        let flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut map) = cancelled.lock() {
            map.entry(key.clone()).or_insert_with(|| flag.clone());
        }
        let _ = std::thread::Builder::new().name("save-snapshot".into()).spawn(move || {
            let probe = SystemProbe;
            let env = SavesEnv::new(&paths, &probe);
            let game = SavesGame::of_session(&env, &info.app_name, &info.title, &info.runner);
            let roots = save_roots::game_roots(&env, &game);
            let cfg = heronite_data::settings::load(&paths).map(|s| s.saves).unwrap_or_default();
            let snap = capture_snapshot(&env, &game, &roots, &cfg);
            if flag.load(Ordering::SeqCst) {
                return;
            }
            if let Ok(mut map) = snapshots.lock() {
                if !flag.load(Ordering::SeqCst) {
                    map.entry(key.clone()).or_insert(snap);
                } else {
                    return;
                }
            }
            if cfg.realtime_learning {
                if let Some(w) = SessionWatcher::start_for_roots(&roots) {
                    if flag.load(Ordering::SeqCst) {
                        drop(w);
                    } else if let Ok(mut map) = watchers.lock() {
                        if flag.load(Ordering::SeqCst) {
                            drop(w);
                        } else {
                            map.entry(key).or_insert(w);
                        }
                    }
                }
            }
        });
    }

    fn end_capture(&mut self, app_name: &str) {
        if let (Some(svc), Some(runner)) = (self.capture.clone(), self.capture_games.remove(app_name)) {
            svc.end_session(&runner, app_name);
        } else {
            self.capture_games.remove(app_name);
        }
    }

    /// Starts the save backups of a launched game while it runs, when `saves.intervalMinutes` is set.
    fn begin_periodic(&mut self, app_name: &str, cx: &mut Context<Self>) {
        if self.periodic.contains_key(app_name) || !heronite_platform::supported(heronite_platform::Feature::SaveBackups) {
            return;
        }
        let Some(info) = self.runtime.session_info(app_name) else { return };
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let interval = match heronite_data::settings::load(&paths) {
                        Ok(s) => s.saves.periodic_interval_for(&info.runner, &info.app_name)?,
                        Err(e) => {
                            log::warn!("reading the settings for periodic save backups: {e:#}");
                            return None;
                        }
                    };
                    let probe = SystemProbe;
                    let env = SavesEnv::new(&paths, &probe);
                    let game = SavesGame::of_session(&env, &info.app_name, &info.title, &info.runner);
                    Some((interval, game, paths))
                })
                .await;
            let Some((interval, game, paths)) = found else { return };
            let (tx, mut rx) = unbounded::<Notice>();
            let started = this.update(cx, |this, _| {
                // The game may have ended while the settings were read.
                if !this.running.contains(&game.app_name) || this.periodic.contains_key(&game.app_name) {
                    return false;
                }
                let key = game.app_name.clone();
                let mut current = interval;
                let job = move || {
                    let probe = SystemProbe;
                    let env = SavesEnv::new(&paths, &probe);
                    let tick = periodic_backup(&env, &game, current);
                    let only_failures = heronite_data::settings::load(&paths).map(|s| s.saves.notify_only_on_failure).unwrap_or(false);
                    if let Some(n) =
                        tick.result.as_ref().and_then(|r| periodic_notice(r, &game.title)).filter(|n| !only_failures || n.error)
                    {
                        // Fails only once the Session is gone: nobody to tell.
                        let _ = tx.unbounded_send(n);
                    }
                    current = tick.next.unwrap_or(current);
                    tick.next
                };
                match PeriodicBackups::start(&key, interval, job) {
                    Ok(p) => {
                        log::info!("save backups every {} min while {key} runs", interval.as_secs() / 60);
                        this.periodic.insert(key, p);
                        true
                    }
                    Err(e) => {
                        log::error!("starting the periodic save backups of {key}: {e}");
                        false
                    }
                }
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            while let Some(n) = rx.next().await {
                if this.update(cx, |_, cx| show_notice(n, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The save-state key of emulated games and the save backup, off the UI thread.
    fn game_ended(
        &mut self,
        app_name: &str,
        elapsed: Duration,
        recorded: bool,
        periodic: Option<PeriodicBackups>,
        before_snapshot: Option<Snapshot>,
        watcher: Option<SessionWatcher>,
        cx: &mut Context<Self>,
    ) {
        if let Some(p) = &periodic {
            p.cancel();
        }
        let Some(info) = self.runtime.take_session(app_name) else { return };
        let exited_at = SystemTime::now();
        let paths = self.data_paths.clone();
        let gog_sync = (info.runner == "gog" && recorded && !info.galaxy)
            .then(|| {
                exited_at
                    .checked_sub(elapsed)
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .filter(|&s| s > 0)
                    .map(|started_unix| (paths.clone(), info.app_name.clone(), started_unix))
            })
            .flatten();
        // Save learning keeps watching for a grace window after the game
        // exits: exit handlers and launchers often flush saves late. It runs
        // on its own thread so the post-game backup and notice are not delayed.
        if before_snapshot.is_some() || watcher.is_some() {
            let learn_paths = paths.clone();
            let learn_app = info.app_name.clone();
            let learn_title = info.title.clone();
            let learn_runner = info.runner.clone();
            let spawned = std::thread::Builder::new().name("save-learn".into()).spawn(move || {
                let probe = SystemProbe;
                let env = SavesEnv::new(&learn_paths, &probe);
                let game = SavesGame::of_session(&env, &learn_app, &learn_title, &learn_runner);
                let learned = finish_session_after(&env, &game, before_snapshot, watcher, AFTER_SESSION_GRACE);
                if learned > 0 {
                    log::info!("learned {learned} save location(s) of {learn_title}");
                }
            });
            if let Err(e) = spawned {
                log::warn!("starting the post-session save learning: {e}");
            }
        }
        PENDING.fetch_add(1, Ordering::SeqCst);
        cx.spawn(async move |this, cx| {
            let notice = cx
                .background_spawn(async move {
                    if let Some(p) = periodic {
                        p.finish();
                    }
                    let probe = SystemProbe;
                    after_play(&paths, &info, elapsed, &probe)
                })
                .await;
            let had_notice = notice.is_some();
            this.update(cx, |_, cx| {
                if let Some(n) = notice {
                    show_notice(n, cx);
                }
            })
            .ok();
            // The extensions hear the game ended before a headless launch exits.
            if let Some(delivered) = cx.update(crate::services::extensions::flush_events) {
                delivered.await;
            }
            // Runs after the backup notice so slow GOG auth/network never delays save-backup feedback, while still holding `PENDING` for headless launches.
            if let Some((gog_paths, gog_app, started_unix)) = gog_sync {
                cx.background_spawn(async move {
                    heronite_gog::playtime::sync_session(&gog_paths, &gog_app, started_unix, elapsed);
                })
                .await;
            }
            PENDING.fetch_sub(1, Ordering::SeqCst);
            log::info!("post-game work of the session ended (result shown: {had_notice})");
            cx.update(crate::services::sync::after_game);
            cx.update(crate::system::post_game_idle);
        })
        .detach();
    }
}

/// A toast (Collection open) and, when it says so or for a failure with no window, a desktop notification.
fn show_notice(n: Notice, cx: &mut Context<Session>) {
    if n.desktop || (n.error && !crate::system::has_window(cx)) {
        crate::system::notify::send(n.title, n.text.clone());
    }
    cx.emit(SessionEvent::Toast { text: n.text, error: n.error });
}

#[derive(Debug, PartialEq)]
pub struct Notice {
    pub title: String,
    pub text: String,
    pub error: bool,
    /// Worth a desktop notification even with the window open.
    pub desktop: bool,
}

pub fn after_play(paths: &DataPaths, info: &SessionInfo, elapsed: Duration, probe: &dyn Probe) -> Option<Notice> {
    // A setting restored from Linux does not run it where it is off.
    let (auto_backup, only_failures) = match heronite_data::settings::load(paths) {
        Ok(s) => (
            s.saves.auto_backup_for(&info.runner, &info.app_name) && heronite_platform::supported(heronite_platform::Feature::SaveBackups),
            s.saves.notify_only_on_failure,
        ),
        Err(e) => {
            log::warn!("reading the settings after the game: {e:#}");
            (false, false)
        }
    };
    if info.is_emulator {
        let rom = info.rom.clone().or_else(|| info.selected_rom.clone());
        let started = SystemTime::now().checked_sub(elapsed).unwrap_or_else(SystemTime::now);
        if let Err(e) = remember_save_state_key(paths, &HostEnv::system(), &info.app_name, rom.as_deref(), started) {
            log::warn!("remembering save state key: {e:#}");
        }
    }
    if !auto_backup {
        return None;
    }
    let env = SavesEnv::new(paths, probe);
    let result = backup_after_play(
        &env,
        &AfterPlay {
            app_name: info.app_name.clone(),
            title: info.title.clone(),
            runner: info.runner.clone(),
            elapsed_seconds: elapsed.as_secs(),
        },
    )?;
    backup_notice(&result, &info.title).filter(|n| !only_failures || n.error)
}

/// Saved backups are announced on the desktop; problems show in the Collection (and on the desktop only when it has no window).
pub fn backup_notice(result: &SavesBackupResult, title: &str) -> Option<Notice> {
    if let Some((t, body)) = notification(result, title) {
        return Some(Notice { title: t, text: body, error: false, desktop: true });
    }
    result.error.as_ref().map(|e| Notice {
        title: "Heronite".into(),
        text: tr!("Save backup failed: {error}", error = e),
        error: true,
        desktop: false,
    })
}

/// A backup while the game runs: saved ones only in the Collection (one every interval would flood the desktop); failures like after play.
pub fn periodic_notice(result: &SavesBackupResult, title: &str) -> Option<Notice> {
    if result.ran {
        return Some(Notice {
            title: "Heronite".into(),
            text: tr!("Backed up {name} while playing", name = title),
            error: false,
            desktop: false,
        });
    }
    backup_notice(result, title)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use heronite_data::DataPaths;
    use heronite_emulation::saves::SavesBackupResult;
    use heronite_launch::probe::FakeProbe;

    use super::{after_play, periodic_notice, Notice};
    use crate::runtime::SessionInfo;

    static TURN: Mutex<()> = Mutex::new(());

    fn turn() -> std::sync::MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn info() -> SessionInfo {
        SessionInfo {
            app_name: "hades".into(),
            runner: "sideload".into(),
            title: "Hades".into(),
            steam_app_id: None,
            aliases: Vec::new(),
            is_emulator: false,
            rom: None,
            selected_rom: None,
            client: None,
            galaxy: false,
            followed: true,
        }
    }

    fn data_dir(settings: &str) -> (tempfile::TempDir, DataPaths) {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path().join("data"));
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.collection_settings(), settings).unwrap();
        (d, paths)
    }

    fn settings_with_save(home: &std::path::Path, mode: &str, notify_only_on_failure: bool, extra: &str) -> String {
        std::fs::write(home.join("hades.sav"), b"save").unwrap();
        let backups = home.join("backups").to_string_lossy().replace('\\', "/");
        format!(
            r#"{{"saves":{{"mode":"{mode}","backupPath":"{backups}","gamePaths":{{"sideload:hades":{{"paths":[{{"root":"home","path":"hades.sav"}}]}}}},"autoBackupOn":["sideload:hades"],"notifyOnlyOnFailure":{notify_only_on_failure}{extra}}}}}"#,
        )
    }

    #[test]
    fn backup_after_play_needs_no_window_and_reports_the_result() {
        let _turn = turn();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let settings = settings_with_save(&home, "auto", false, "");
        let (_d, paths) = data_dir(&settings);
        let probe = FakeProbe::new(home.to_str().unwrap());
        let n = after_play(&paths, &info(), Duration::from_secs(120), &probe);
        if !heronite_platform::supported(heronite_platform::Feature::SaveBackups) {
            assert_eq!(n, None, "save backups are off on this system, whatever the setting");
            return;
        }
        let n = n.expect("a backup notice");
        assert!(!n.error && n.desktop);
        assert_eq!(n.title, "Heronite");
        assert!(n.text.contains("Hades"), "{}", n.text);
    }

    #[test]
    fn opt_in_game_backs_up_when_global_mode_is_manual_and_respects_notify_only_on_failure() {
        let _turn = turn();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let settings = settings_with_save(&home, "manual", true, "");
        let (_d, paths) = data_dir(&settings);
        let probe = FakeProbe::new(home.to_str().unwrap());
        let n = after_play(&paths, &info(), Duration::from_secs(120), &probe);
        assert_eq!(n, None, "success notice is hidden when notifyOnlyOnFailure is on");
        if heronite_platform::supported(heronite_platform::Feature::SaveBackups) {
            assert!(home.join("backups").is_dir(), "the backup folder was written");
        }
        let dir2 = tempfile::tempdir().unwrap();
        let home2 = dir2.path().join("home");
        std::fs::create_dir_all(&home2).unwrap();
        let off = settings_with_save(&home2, "off", true, "");
        let (_d2, paths) = data_dir(&off);
        let probe2 = FakeProbe::new(home2.to_str().unwrap());
        assert_eq!(after_play(&paths, &info(), Duration::from_secs(120), &probe2), None);
        assert!(!home2.join("backups").is_dir(), "off mode never backs up");
    }

    #[test]
    fn periodic_backups_announce_saves_only_in_the_collection() {
        let saved = SavesBackupResult { ran: true, backup_path: Some("/b".into()), ..Default::default() };
        let n = periodic_notice(&saved, "Hades").unwrap();
        assert_eq!(n, Notice { title: "Heronite".into(), text: "Backed up Hades while playing".into(), error: false, desktop: false });
        let failed = SavesBackupResult { error: Some("boom".into()), ..Default::default() };
        let n = periodic_notice(&failed, "x").unwrap();
        assert!(n.error && !n.desktop, "a failure is never silent");
        assert_eq!(n.text, "Save backup failed: boom");
        let busy = SavesBackupResult { skipped_reason: Some("already-running".into()), ..Default::default() };
        assert_eq!(periodic_notice(&busy, "x"), None);
    }
}
