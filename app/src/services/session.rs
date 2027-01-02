use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::hooks::Hook;
use heronite_data::DataPaths;
use heronite_emulation::ludusavi::{
    backup_after_play, notification, periodic_backup, AfterPlay, CommandRunner, LudusaviBackupResult, LudusaviEnv, LudusaviGame,
    PeriodicBackups, SystemRunner,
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
    /// Runner and start time of each capture session, including pending ones.
    capture_games: HashMap<String, (String, SystemTime)>,
    /// Games launched and not exited yet (`app_name`).
    running: HashSet<String>,
    /// Save backups of each running game that has them (`app_name`).
    periodic: HashMap<String, PeriodicBackups>,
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

/// The capture session, launch record and achievement source must all name
/// the same game. Keep its process id for a second check on the worker.
#[derive(Clone)]
pub(super) struct MomentGame {
    pub game: ActiveGame,
    pub root: std::path::PathBuf,
    pub pid: u32,
    capture: CaptureService,
    runtime: Arc<GameRuntime>,
}

impl MomentGame {
    pub fn current(cx: &App, key: &str, app_name: &str) -> Option<Self> {
        let service = get(cx)?;
        let s = service.read(cx);
        let capture = s.capture.clone()?;
        let game = capture.active_game()?;
        if game.app_name != app_name || heronite_data::journal::collection_key(&game.runner, app_name) != key {
            return None;
        }
        let info = s.runtime.session_info(app_name)?;
        if !info.followed || info.runner != game.runner || info.app_name != game.app_name {
            return None;
        }
        let pid = s.runtime.pid_of(app_name).filter(|pid| *pid > 1)?;
        let root = s.capture_cfg.as_ref()?.folder.clone();
        if root.as_os_str().is_empty() {
            return None;
        }
        Some(Self { game, root, pid, capture, runtime: s.runtime.clone() })
    }

    pub fn active(&self) -> bool {
        let app = &self.game.app_name;
        !crate::overlay::panel_open()
            && self.runtime.game_is_playing(app)
            && self.runtime.pid_of(app) == Some(self.pid)
            && self.capture.active_game().as_ref() == Some(&self.game)
    }

    pub fn foreground(&self) -> Option<heronite_overlay::game_window::capture::Foreground> {
        if !self.active() {
            return None;
        }
        let app = &self.game.app_name;
        // Auto-imported Steam URI launches use the sideload runner. Only
        // the tracked launch can vouch for a separate Steam reaper tree.
        let tracked;
        let steam = match self.game.runner.as_str() {
            "steam" => app.strip_prefix("steam_").or(self.game.steam_app_id.as_deref()),
            "sideload" => {
                tracked = self.runtime.capture_steam_app(app, self.pid);
                tracked.as_deref().filter(|id| app.strip_prefix("steam_") == Some(*id))
            }
            _ => None,
        };
        heronite_overlay::game_window::capture::foreground(self.pid, steam)
    }
}

impl Session {
    pub fn on_launch_event(&mut self, ev: &LaunchEvent, cx: &mut Context<Self>) {
        match ev {
            LaunchEvent::Launching { app_name } => {
                self.running.insert(app_name.clone());
                self.run_hook(Hook::GameStart, app_name, cx);
                self.begin_capture(app_name, cx);
                self.begin_periodic(app_name, cx);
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
                self.game_ended(app_name, *elapsed, record.is_some(), periodic, cx);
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
            }
            // A game picked up again after the app restarted starts here.
            LaunchEvent::Running { app_name, .. } if !self.running.contains(app_name) => {
                self.running.insert(app_name.clone());
                self.begin_capture(app_name, cx);
                self.begin_periodic(app_name, cx);
                self.tell_client(app_name, true, cx);
                crate::services::sync::game_started(cx);
                self.tell_extensions(app_name, None, cx);
            }
            LaunchEvent::Running { app_name, .. } => self.tell_extensions(app_name, None, cx),
            LaunchEvent::Status { .. } | LaunchEvent::Preparing { .. } => {}
        }
    }

    /// The user's hook of every game (Settings → Hooks). A game picked up again
    /// after a restart had its [`Hook::GameStart`] in the run that launched it; one started outside
    /// Heronite has neither.
    fn run_hook(&self, hook: Hook, app_name: &str, cx: &mut Context<Self>) {
        let Some(info) = self.runtime.session_info(app_name).filter(|i| i.followed && !i.outside) else { return };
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
        self.capture_games.insert(info.app_name.clone(), (info.runner.clone(), started_at));
        let data_paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let settings = cx.background_spawn(async move { heronite_data::settings::load(&data_paths) }).await;
            this.update(cx, |this, cx| {
                // The game may have ended while the settings were read.
                if !this.capture_games.get(&info.app_name).is_some_and(|(runner, at)| runner == &info.runner && *at == started_at) {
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

    fn end_capture(&mut self, app_name: &str) {
        if let (Some(svc), Some((runner, _))) = (self.capture.clone(), self.capture_games.remove(app_name)) {
            svc.end_session(&runner, app_name);
        } else {
            self.capture_games.remove(app_name);
        }
    }

    /// Starts the save backups of a launched game while it runs, when `ludusavi.intervalMinutes` is set.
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
                        Ok(s) => s.ludusavi.periodic_interval_for(&info.runner, &info.app_name)?,
                        Err(e) => {
                            log::warn!("reading the settings for periodic save backups: {e:#}");
                            return None;
                        }
                    };
                    let game = LudusaviGame::of_session(&paths, &info.app_name, &info.title, &info.runner);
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
                    let runner = SystemRunner::default();
                    let env = LudusaviEnv { paths: &paths, runner: &runner, probe: &SystemProbe };
                    let tick = periodic_backup(&env, &game, current);
                    let only_failures = heronite_data::settings::load(&paths).map(|s| s.ludusavi.notify_only_on_failure).unwrap_or(false);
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

    /// The save-state key of emulated games and the Ludusavi backup, off the UI thread.
    fn game_ended(&mut self, app_name: &str, elapsed: Duration, recorded: bool, periodic: Option<PeriodicBackups>, cx: &mut Context<Self>) {
        if let Some(p) = &periodic {
            p.cancel();
        }
        let Some(info) = self.runtime.take_session(app_name) else { return };
        let exited_at = SystemTime::now();
        let paths = self.data_paths.clone();
        let gog_sync = (recorded && counts_on_gog(&info))
            .then(|| {
                exited_at
                    .checked_sub(elapsed)
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .filter(|&s| s > 0)
                    .map(|started_unix| (paths.clone(), info.app_name.clone(), started_unix))
            })
            .flatten();
        PENDING.fetch_add(1, Ordering::SeqCst);
        cx.spawn(async move |this, cx| {
            let notice = cx
                .background_spawn(async move {
                    if let Some(p) = periodic {
                        p.finish();
                    }
                    let runner = SystemRunner::default();
                    after_play(&paths, &info, elapsed, &runner, &SystemProbe)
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

/// Whether the user's GOG account is told of the session. Not of one played from Steam, which can be under
/// the GOG copy's entry when the two are joined.
fn counts_on_gog(info: &SessionInfo) -> bool {
    info.runner == "gog" && !info.galaxy && !info.outside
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

pub fn after_play(
    paths: &DataPaths,
    info: &SessionInfo,
    elapsed: Duration,
    runner: &dyn CommandRunner,
    probe: &dyn Probe,
) -> Option<Notice> {
    // A setting restored from Linux does not run it where it is off.
    let (ludusavi, only_failures) = match heronite_data::settings::load(paths) {
        Ok(s) => (
            s.ludusavi.auto_backup_for(&info.runner, &info.app_name)
                && heronite_platform::supported(heronite_platform::Feature::SaveBackups),
            s.ludusavi.notify_only_on_failure,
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
    if !ludusavi {
        return None;
    }
    let env = LudusaviEnv { paths, runner, probe };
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
pub fn backup_notice(result: &LudusaviBackupResult, title: &str) -> Option<Notice> {
    if let Some((t, body)) = notification(result, title) {
        return Some(Notice { title: t, text: body, error: false, desktop: true });
    }
    result.error.as_ref().map(|e| Notice {
        title: "Ludusavi".into(),
        text: tr!("Ludusavi backup failed: {error}", error = e),
        error: true,
        desktop: false,
    })
}

/// A backup while the game runs: saved ones only in the Collection (one every interval would flood the desktop); failures like after play.
pub fn periodic_notice(result: &LudusaviBackupResult, title: &str) -> Option<Notice> {
    if result.ran {
        let name = result.game_name.as_deref().unwrap_or(title);
        return Some(Notice { title: "Ludusavi".into(), text: tr!("Backed up {name} while playing", name), error: false, desktop: false });
    }
    backup_notice(result, title)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use heronite_data::DataPaths;
    use heronite_emulation::ludusavi::{CommandOutput, CommandRunner};
    use heronite_launch::probe::FakeProbe;

    use super::{after_play, counts_on_gog, periodic_notice, LudusaviBackupResult, Notice};
    use crate::runtime::SessionInfo;

    static TURN: Mutex<()> = Mutex::new(());

    fn turn() -> std::sync::MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[derive(Default)]
    struct FakeLudusavi(Mutex<Vec<String>>);

    impl CommandRunner for FakeLudusavi {
        fn run(&self, _binary: &str, args: &[String]) -> Result<CommandOutput, String> {
            self.0.lock().unwrap().push(args.join(" "));
            let stdout = r#"{"overall":{"totalGames":1},"games":{"Hades":{}}}"#.to_string();
            Ok(CommandOutput { stdout, stderr: String::new(), code: 0 })
        }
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
            outside: false,
        }
    }

    fn data_dir(settings: &str) -> (tempfile::TempDir, DataPaths) {
        let d = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(d.path());
        std::fs::create_dir_all(paths.local_library()).unwrap();
        std::fs::write(paths.collection_settings(), settings).unwrap();
        (d, paths)
    }

    const ENABLED: &str = r#"{"ludusavi":{"enabled":true,"useInstalledConfig":false,"binaryPath":"","backupPath":"/backups","format":"zip","compression":"zstd"}}"#;

    #[test]
    fn a_session_played_from_steam_is_not_told_to_gog() {
        let gog = SessionInfo { runner: "gog".into(), ..info() };
        assert!(counts_on_gog(&gog) && !counts_on_gog(&info()));
        assert!(!counts_on_gog(&SessionInfo { outside: true, ..gog }));
    }

    #[test]
    fn backup_after_play_needs_no_window_and_reports_the_result() {
        let _turn = turn();
        let (_d, paths) = data_dir(ENABLED);
        let runner = FakeLudusavi::default();
        let probe = FakeProbe::new("/h").with_bin("ludusavi", "/usr/bin/ludusavi");
        let n = after_play(&paths, &info(), Duration::from_secs(120), &runner, &probe);
        if !heronite_platform::supported(heronite_platform::Feature::SaveBackups) {
            assert_eq!(n, None, "save backups are off on this system, whatever the setting");
            assert!(runner.0.lock().unwrap().is_empty());
            return;
        }
        let n = n.expect("a backup notice");
        assert!(!n.error && n.desktop);
        assert_eq!(n.title, "Ludusavi");
        assert!(n.text.contains("Hades"), "{}", n.text);
        assert!(runner.0.lock().unwrap().iter().any(|c| c.starts_with("backup")));
    }

    #[test]
    fn opt_in_game_backs_up_when_global_is_off_and_respects_notify_only_on_failure() {
        let _turn = turn();
        let (_d, paths) = data_dir(
            r#"{"ludusavi":{"enabled":false,"useInstalledConfig":false,"binaryPath":"","backupPath":"/backups","format":"zip","compression":"zstd","autoBackupOn":["sideload:hades"],"notifyOnlyOnFailure":true}}"#,
        );
        let runner = FakeLudusavi::default();
        let probe = FakeProbe::new("/h").with_bin("ludusavi", "/usr/bin/ludusavi");
        let n = after_play(&paths, &info(), Duration::from_secs(120), &runner, &probe);
        assert_eq!(n, None, "success notice is hidden when notifyOnlyOnFailure is on");
        if heronite_platform::supported(heronite_platform::Feature::SaveBackups) {
            assert!(runner.0.lock().unwrap().iter().any(|c| c.starts_with("backup")));
            let err = after_play(&paths, &info(), Duration::from_secs(120), &runner, &FakeProbe::new("/h"));
            let err = err.expect("failure notice is never hidden");
            assert!(err.error);
        }
    }

    #[test]
    fn periodic_backups_announce_saves_only_in_the_collection() {
        let saved =
            LudusaviBackupResult { ran: true, game_name: Some("Hades".into()), backup_path: Some("/b".into()), ..Default::default() };
        let n = periodic_notice(&saved, "hades").unwrap();
        assert_eq!(n, Notice { title: "Ludusavi".into(), text: "Backed up Hades while playing".into(), error: false, desktop: false });
        let failed = LudusaviBackupResult { error: Some("boom".into()), ..Default::default() };
        let n = periodic_notice(&failed, "x").unwrap();
        assert!(n.error && !n.desktop, "a failure is never silent");
        assert_eq!(n.text, "Ludusavi backup failed: boom");
        let busy = LudusaviBackupResult { skipped_reason: Some("already-running".into()), ..Default::default() };
        assert_eq!(periodic_notice(&busy, "x"), None);
    }
}
