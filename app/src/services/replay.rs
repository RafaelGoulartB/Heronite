pub(super) mod moments;
mod saving;

use saving::{Recording, Saving};

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures::channel::mpsc::unbounded;
use futures::future::{FutureExt, Shared};
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::journal::collection_key;
use heronite_data::replay_prefs::{Audio, Codec, Options, ReplayPrefs};
use heronite_data::{AppPaths, DataPaths};
use heronite_i18n::tr;
use heronite_launch::LaunchEvent;
use heronite_media::capture::{replay_folder, unique_capture_path, ActiveGame, GlobalHotkey, HotkeySpec};
use heronite_media::list::resolve_path;
use heronite_overlay::replay::plan::buffer_seconds;
use heronite_overlay::replay::{self as backend, Encoding, Info, Plan, Program, Recorder, State};

use crate::overlay::HotkeyState;
use crate::runtime::GameRuntime;

/// After the game is running: its loading goes first.
const START_AFTER: Duration = Duration::from_secs(8);
/// A change of the options waits this long, so several clicks restart once.
const RESTART_AFTER: Duration = Duration::from_millis(1500);
/// Backoff intervals (seconds) while waiting for a game's PipeWire audio
/// stream to appear: catches fast-booting games early, then backs off to
/// minimise background polling (~191 s total, 10 checks instead of 36).
const AUDIO_POLL_SECS: &[u64] = &[3, 5, 8, 12, 18, 25, 30, 30, 30, 30];
/// Hidden folder of the captures root where the recorder writes a save before it moves into the game's folder (same disk: a rename), and its buffer when kept on disk.
const STAGING: &str = ".heronite-replay";
/// A save left in [`STAGING`] this long was never moved (the app ended meanwhile): it goes.
const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Turned off in Settings (and for the game running, if any).
    Off,
    Idle,
    /// The game running has it off (Game settings → Performance).
    OffForGame,
    /// Turned off from the overlay until the game ends.
    OffForSession,
    Starting,
    /// Keeping the last seconds of the screen `monitor`.
    Recording {
        monitor: String,
        codec: Codec,
        /// Through Vulkan video, else the card's usual encoder.
        vulkan: bool,
    },
    /// It cannot record here, and why.
    Unavailable(String),
}

/// What Settings shows about this PC (`detect`).
#[derive(Clone, Debug)]
pub struct Detected {
    pub program: Option<Program>,
    /// What it can do (`Err`: `--info` failed).
    pub info: Result<Info, String>,
}

/// Blocking: whether gpu-screen-recorder is installed and what it can do.
pub fn detect() -> Detected {
    match Program::find() {
        None => Detected { program: None, info: Err(tr!("gpu-screen-recorder is not installed").into()) },
        Some(p) => {
            let info = p.info();
            Detected { program: Some(p), info }
        }
    }
}

/// The replay as the overlay's panel shows it, when it applies to the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelState {
    pub seconds: u32,
    /// Not turned off until the game ends.
    pub on: bool,
}

#[derive(Clone, Debug)]
pub struct Saved {
    pub path: PathBuf,
    /// Seconds it holds after trimming.
    pub seconds: u32,
}

impl Saved {
    fn complete(result: Result<PathBuf, String>, seconds: u32) -> Result<Self, String> {
        match &result {
            Ok(path) => log::info!("replay: saved {}", path.display()),
            Err(e) => log::warn!("replay: saving failed: {e}"),
        }
        result.map(|path| Self { path, seconds })
    }
}

struct Running {
    recorder: Arc<Recorder>,
    root: PathBuf,
    monitor: String,
    codec: Codec,
    /// The game and process the audio and screen were selected for.
    moment_target: Option<(String, u32)>,
    game_audio: Option<String>,
    seeking_audio: bool,
    /// Invalidated on every stop, including the recorder's own restarts.
    recording: Option<Recording>,
}

struct GameRun {
    app_name: String,
    /// `journal::collection_key`, once known: its own switch.
    key: Option<String>,
}

pub struct ReplayService {
    data_paths: DataPaths,
    runtime: Arc<GameRuntime>,
    prefs: ReplayPrefs,
    /// Games running, oldest first: the last one decides.
    games: Vec<GameRun>,
    running: Option<Running>,
    /// What the running (or starting) recorder records with.
    target: Option<Options>,
    status: Status,
    /// Bumped by every start and stop: late answers of an older one are dropped.
    epoch: u64,
    saving: Saving,
    /// The recorder must change once the save in progress ends.
    resync: bool,
    /// Turned off from the overlay until the last game ends.
    session_off: bool,
    /// The recorders ending, one after the other: a new one starts after them.
    stopping: Option<Shared<Task<()>>>,
    /// What gpu-screen-recorder can do, kept across games so subsequent
    /// launches only refresh monitors instead of re-running `--info` (which
    /// wakes the graphics card).
    detected: Option<(Program, Info)>,
    /// `replay.json` is being written; `dirty`: changed again meanwhile.
    writing: bool,
    dirty: bool,
    /// The keyboard shortcut registered (and its accelerator) while a game records.
    hotkey: Option<(String, GlobalHotkey)>,
    hotkey_state: HotkeyState,
    /// Bumped per registration, so a late answer of an old one is ignored.
    hotkey_epoch: u64,
}

struct ReplayGlobal(Entity<ReplayService>);
impl Global for ReplayGlobal {}

/// Creates the service (once). Called by the hub with the shared runtime.
pub fn init(cx: &mut App, data_paths: DataPaths, runtime: Arc<GameRuntime>) {
    if !heronite_platform::supported(heronite_platform::Feature::Replay) || cx.has_global::<ReplayGlobal>() {
        return;
    }
    // A tiny file in the app's config folder.
    let prefs = ReplayPrefs::load(&AppPaths::for_data(&data_paths));
    let status = if prefs.any_enabled() { Status::Idle } else { Status::Off };
    let entity = cx.new(|_| ReplayService {
        data_paths,
        runtime,
        prefs,
        games: Vec::new(),
        running: None,
        target: None,
        status,
        epoch: 0,
        saving: Saving::Idle,
        resync: false,
        session_off: false,
        stopping: None,
        detected: None,
        writing: false,
        dirty: false,
        hotkey: None,
        hotkey_state: HotkeyState::Idle,
        hotkey_epoch: 0,
    });
    cx.set_global(ReplayGlobal(entity));
}

pub fn get(cx: &App) -> Option<Entity<ReplayService>> {
    cx.try_global::<ReplayGlobal>().map(|g| g.0.clone())
}

/// The options as they are now (read from `app` without the service).
pub fn prefs(cx: &App, app: &AppPaths) -> ReplayPrefs {
    match get(cx) {
        Some(s) => s.read(cx).prefs.clone(),
        None => ReplayPrefs::load(app),
    }
}

/// Changes the options: the service writes them and restarts the recorder when the game running records with other ones.
pub fn change(cx: &mut App, app: &AppPaths, f: impl FnOnce(&mut ReplayPrefs)) -> ReplayPrefs {
    match get(cx) {
        Some(service) => service.update(cx, |s, cx| {
            s.change_prefs(f, cx);
            s.prefs.clone()
        }),
        None => {
            let mut prefs = ReplayPrefs::load(app);
            f(&mut prefs);
            if let Err(e) = prefs.save(app) {
                log::warn!("saving the replay options: {e:#}");
            }
            prefs
        }
    }
}

/// What the recorder found while a game runs, so Settings does not wake the graphics card again.
/// Returns `None` unless a recorder is actively running (with freshly refreshed monitors).
pub fn cached_detected(cx: &App) -> Option<Detected> {
    let service = get(cx)?;
    let s = service.read(cx);
    s.running.as_ref()?;
    let (program, info) = s.detected.clone()?;
    Some(Detected { program: Some(program), info: Ok(info) })
}

/// The app is quitting: the recorder ends (off the UI thread; it saves nothing).
pub fn shutdown(cx: &mut App) {
    let Some(service) = get(cx) else { return };
    let running = service.update(cx, |s, _| {
        s.epoch += 1;
        s.target = None;
        s.running.take()
    });
    if let Some(r) = running {
        std::thread::spawn(move || drop(r));
    }
}

/// The app is quitting: the keyboard shortcut, for the caller to drop off the UI thread (that removes it from the desktop; a Hyprland bind would otherwise outlive the app).
pub fn take_hotkey(cx: &mut App) -> Option<GlobalHotkey> {
    get(cx)?.update(cx, |s, _| {
        s.hotkey_epoch += 1;
        s.hotkey_state = HotkeyState::Idle;
        s.hotkey.take().map(|(_, h)| h)
    })
}

impl ReplayService {
    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn hotkey_state(&self) -> &HotkeyState {
        &self.hotkey_state
    }

    /// Registers the keyboard shortcut while a game records (or is about to), and removes it otherwise or when it changes.
    fn sync_hotkey(&mut self, cx: &mut Context<Self>) {
        let accelerator = self.prefs.keyboard_accelerator.trim();
        let wanted = (!accelerator.is_empty() && self.wanted().is_some()).then(|| accelerator.to_string());
        if wanted.as_deref() == self.hotkey.as_ref().map(|(a, _)| a.as_str()) {
            return;
        }
        self.hotkey_epoch += 1;
        if let Some((_, old)) = self.hotkey.take() {
            // Removing it waits for hyprctl / the portal.
            cx.background_spawn(async move { drop(old) }).detach();
        }
        let Some(accelerator) = wanted else {
            self.hotkey_state = HotkeyState::Idle;
            cx.notify();
            return;
        };
        log::info!("replay: registering the keyboard shortcut {accelerator}");
        let (press_tx, mut presses) = unbounded();
        let (ready_tx, mut ready) = unbounded();
        let spec = HotkeySpec {
            id: "replay",
            description: "Heronite: save the replay",
            // SIGUSR1 is the overlay's and SIGUSR2 the screenshot's.
            #[cfg(target_os = "linux")]
            signal: libc::SIGRTMIN() + 1,
            accelerator: accelerator.clone(),
            consume: true,
            portal_app_id: Some("app.heronite.Heronite".into()),
        };
        let hotkey = GlobalHotkey::start(
            spec,
            Arc::new(move || {
                let _ = press_tx.unbounded_send(());
            }),
            Box::new(move |result| {
                let _ = ready_tx.unbounded_send(result);
            }),
        );
        self.hotkey = Some((accelerator, hotkey));
        self.hotkey_state = HotkeyState::Registering;
        cx.notify();
        let epoch = self.hotkey_epoch;
        cx.spawn(async move |this, cx| {
            if let Some(result) = ready.next().await {
                let current = this
                    .update(cx, |s, cx| {
                        if s.hotkey_epoch != epoch {
                            return false;
                        }
                        s.hotkey_state = match result {
                            Ok(backend) => HotkeyState::Ready(backend),
                            Err(e) => {
                                log::warn!("replay: keyboard shortcut: {e}");
                                HotkeyState::Failed(e)
                            }
                        };
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
            // Saved like Guide + X: the overlay marks it in the journal and shows the notice.
            while presses.next().await.is_some() {
                if !this.read_with(cx, |s, _| s.hotkey_epoch == epoch).unwrap_or(false) {
                    break;
                }
                cx.update(|cx| {
                    if let Some(overlay) = crate::overlay::get(cx) {
                        overlay.update(cx, |o, cx| o.save_replay(cx));
                    }
                });
            }
        })
        .detach();
    }

    /// Applies `f` to the options, writes them and brings the recorder in line (after [`RESTART_AFTER`], so several changes restart once).
    pub fn change_prefs(&mut self, f: impl FnOnce(&mut ReplayPrefs), cx: &mut Context<Self>) {
        let before = self.prefs.clone();
        f(&mut self.prefs);
        if self.prefs == before {
            return;
        }
        self.persist(cx);
        self.sync(RESTART_AFTER, cx);
        cx.notify();
    }

    /// The replay in the overlay's panel: `None` when it does not apply to the game running.
    pub fn panel_state(&self) -> Option<PanelState> {
        let key = self.current_key();
        (!self.games.is_empty() && self.prefs.enabled_for(key))
            .then_some(PanelState { seconds: self.prefs.options.seconds, on: !self.session_off })
    }

    /// The overlay turns the replay off until the last game ends, or back on.
    pub fn set_session_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.session_off == !on {
            return;
        }
        self.session_off = !on;
        log::info!("replay: turned {} until the game ends", if on { "on" } else { "off" });
        self.sync(Duration::ZERO, cx);
        cx.notify();
    }

    pub fn on_launch_event(&mut self, ev: &LaunchEvent, cx: &mut Context<Self>) {
        match ev {
            LaunchEvent::Running { app_name, .. } => {
                let key = self.runtime.session_info(app_name).map(|i| collection_key(&i.runner, &i.app_name));
                match self.games.iter_mut().find(|g| &g.app_name == app_name) {
                    Some(g) => {
                        g.key = key.or(g.key.take());
                    }
                    None => self.games.push(GameRun { app_name: app_name.clone(), key }),
                }
                // One recorder records the screen, whatever runs on it.
                self.sync(START_AFTER, cx);
            }
            LaunchEvent::Exited { app_name, .. } | LaunchEvent::Error { app_name, .. } => {
                self.games.retain(|g| &g.app_name != app_name);
                if self.games.is_empty() {
                    self.session_off = false;
                }
                self.sync(RESTART_AFTER, cx);
            }
            LaunchEvent::Launching { .. } | LaunchEvent::Preparing { .. } | LaunchEvent::Status { .. } => {}
        }
    }

    /// The Steam app id of the last game started, when Steam runs it: its processes run apart from the pid Steam names (see `heronite_overlay::audio::game_stream_names`).
    fn steam_app_id(&self) -> Option<String> {
        let game = self.games.last()?;
        game.app_name
            .strip_prefix("steam_")
            .map(String::from)
            .or_else(|| self.runtime.session_info(&game.app_name).filter(|i| i.runner == "steam").and_then(|i| i.steam_app_id))
    }

    /// The process being followed can change within a session without
    /// another Running event, including when the user picks it.
    fn current_pid(&self) -> Option<u32> {
        self.runtime.pid_of(&self.games.last()?.app_name)
    }

    /// The game that decides: the last one started.
    fn current_key(&self) -> Option<&str> {
        self.games.last().and_then(|g| g.key.as_deref())
    }

    /// The options to record with now; `None`: no recorder should run.
    fn wanted(&self) -> Option<Options> {
        decide(&self.prefs, !self.games.is_empty(), self.current_key(), self.session_off).ok()
    }

    fn idle_status(&self) -> Status {
        decide(&self.prefs, !self.games.is_empty(), self.current_key(), self.session_off).err().unwrap_or(Status::Idle)
    }

    fn set_status(&mut self, status: Status, cx: &mut Context<Self>) {
        if self.status != status {
            self.status = status;
            cx.notify();
        }
    }

    /// Brings the recorder in line with [`Self::wanted`]: starts it (after `delay`), starts it again with other options, or ends it.
    fn sync(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.sync_hotkey(cx);
        let wanted = self.wanted();
        if wanted == self.target {
            if wanted.is_none() {
                let idle = self.idle_status();
                self.set_status(idle, cx);
            }
            return;
        }
        if self.saving.busy() {
            // A pending save must recheck its permission even while a manual
            // save keeps the old recorder alive until it finishes.
            if let Some(recording) = self.running.as_mut().and_then(|r| r.recording.as_mut()) {
                recording.invalidate_moments();
            }
            self.resync = true;
            return;
        }
        self.stop(cx);
        if let Some(opts) = wanted {
            self.start(opts, delay, cx);
        }
    }

    /// Starts the recorder again with the same options (the game's sound appeared).
    fn restart(&mut self, cx: &mut Context<Self>) {
        self.target = None;
        self.sync(Duration::ZERO, cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.target = None;
        if let Some(r) = self.running.take() {
            self.retire(r.recorder, cx);
        }
        let idle = self.idle_status();
        self.set_status(idle, cx);
    }

    /// Ends a recorder off the UI thread, after the ones already ending.
    fn retire(&mut self, recorder: Arc<Recorder>, cx: &mut Context<Self>) {
        let before = self.stopping.take();
        let ended = cx.background_spawn(async move {
            if let Some(before) = before {
                before.await;
            }
            drop(recorder);
        });
        self.stopping = Some(ended.shared());
    }

    /// Writes `replay.json` off the UI thread, one write at a time, the last options last.
    fn persist(&mut self, cx: &mut Context<Self>) {
        if self.writing {
            self.dirty = true;
            return;
        }
        self.writing = true;
        let prefs = self.prefs.clone();
        let app = AppPaths::for_data(&self.data_paths);
        cx.spawn(async move |this, cx| {
            if let Err(e) = cx.background_spawn(async move { prefs.save(&app) }).await {
                log::warn!("saving the replay options: {e:#}");
            }
            this.update(cx, |s, cx| {
                s.writing = false;
                if std::mem::take(&mut s.dirty) {
                    s.persist(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Starts the recorder with `opts` after `delay`, once the last one has ended: finds the program, the monitor and the game's sound off the UI thread.
    fn start(&mut self, opts: Options, delay: Duration, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        self.target = Some(opts.clone());
        self.set_status(Status::Starting, cx);
        let data_paths = self.data_paths.clone();
        let stopping = self.stopping.clone();
        let cached = self.detected.clone();
        cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            if this.update(cx, |s, _| s.epoch != epoch).unwrap_or(true) {
                return;
            }
            // Never two recorders at once (twice the memory, one socket).
            if let Some(stopping) = stopping {
                stopping.await;
            }
            let Ok(Some((game_key, game_pid, steam_app_id))) =
                this.update(cx, |s, _| (s.epoch == epoch).then(|| (s.current_key().map(str::to_owned), s.current_pid(), s.steam_app_id())))
            else {
                return;
            };
            let (tx, mut rx) = unbounded();
            let launched = cx
                .background_spawn(async move {
                    launch(&data_paths, &opts, game_pid, steam_app_id.as_deref(), cached, move |state| {
                        let _ = tx.unbounded_send(state.clone());
                    })
                })
                .await;
            let ok = this
                .update(cx, |s, cx| {
                    if s.epoch != epoch {
                        // Stopped meanwhile: let it go.
                        if let Ok(l) = launched {
                            s.retire(Arc::new(l.recorder), cx);
                        }
                        return false;
                    }
                    match launched {
                        Ok(l) => {
                            s.detected = Some(l.detected);
                            s.running = Some(Running {
                                recorder: Arc::new(l.recorder),
                                root: l.root,
                                monitor: l.monitor,
                                codec: l.codec,
                                moment_target: game_key.zip(game_pid),
                                game_audio: l.game_audio,
                                seeking_audio: l.waits_for_game_audio,
                                recording: None,
                            });
                            if l.waits_for_game_audio {
                                s.wait_for_game_audio(epoch, cx);
                            }
                            true
                        }
                        Err(why) => {
                            log::warn!("replay: cannot record: {why}");
                            s.target = None;
                            s.detected = None;
                            s.set_status(Status::Unavailable(why), cx);
                            false
                        }
                    }
                })
                .unwrap_or(false);
            if !ok {
                return;
            }
            // The recorder's own news: recording, or it gave up after dying.
            while let Some(state) = rx.next().await {
                let current = this
                    .update(cx, |s, cx| {
                        if s.epoch != epoch {
                            return false;
                        }
                        match state {
                            State::Failed(why) => {
                                // Its thread has ended: the next change or game tries again.
                                if let Some(r) = s.running.take() {
                                    s.retire(r.recorder, cx);
                                }
                                s.target = None;
                                s.detected = None;
                                s.set_status(Status::Unavailable(why), cx);
                            }
                            state @ (State::Starting | State::Stopped | State::WaitingForAudio(_)) => {
                                if let Some(r) = &mut s.running {
                                    r.recording = None;
                                }
                                let status = match state {
                                    State::WaitingForAudio(why) => Status::Unavailable(why),
                                    _ => Status::Starting,
                                };
                                s.set_status(status, cx);
                            }
                            State::Recording { vulkan } => {
                                if let Some(r) = &mut s.running {
                                    r.recording = Some(Recording::default());
                                    let status = Status::Recording { monitor: r.monitor.clone(), codec: r.codec, vulkan };
                                    s.set_status(status, cx);
                                }
                            }
                        }
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    break;
                }
            }
        })
        .detach();
    }

    /// The game's streams were not found when the recorder started, so it records everything the PC plays: once they are, start again with only the game's sound.
    fn wait_for_game_audio(&mut self, epoch: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for &wait_secs in AUDIO_POLL_SECS {
                cx.background_executor().timer(Duration::from_secs(wait_secs)).await;
                let Ok(Some((pid, steam_app_id))) = this.update(cx, |s, _| (s.epoch == epoch).then(|| (s.current_pid(), s.steam_app_id())))
                else {
                    return;
                };
                let Some(pid) = pid else { continue };
                let names =
                    cx.background_spawn(async move { heronite_overlay::audio::game_stream_names(pid, steam_app_id.as_deref()) }).await;
                if names.is_empty() {
                    continue;
                }
                this.update(cx, |s, cx| {
                    if s.epoch == epoch {
                        log::info!("replay: the game plays sound now ({}): recording only it", names.join(", "));
                        // After the save in progress, if any.
                        s.restart(cx);
                    }
                })
                .ok();
                return;
            }
            this.update(cx, |s, cx| {
                if let Some(running) = s.running.as_mut().filter(|_| s.epoch == epoch) {
                    running.seeking_audio = false;
                    log::info!("replay: the game's own sound was not found: recording everything the PC plays");
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn track_titles(&self) -> Vec<String> {
        if self.target.as_ref().is_some_and(|opts| opts.audio == Audio::Custom) {
            self.prefs.options.tracks.iter().map(|t| t.name.clone()).collect()
        } else {
            Vec::new()
        }
    }

    /// Saves the last seconds of the game `app_name` plus `extra` seconds (the time the panel was open, cut off later) into its `replays` folder.
    pub fn save(&mut self, app_name: &str, extra: Duration, cx: &mut Context<Self>) -> Task<Result<Saved, String>> {
        let (Some(_), Some(opts)) = (&self.running, &self.target) else {
            let why = match &self.status {
                Status::Off => tr!("Replay is off ({place})", place = crate::pages::settings::Section::Replay.place()),
                Status::OffForGame => tr!("Replay is off for this game (Game settings → Performance)").to_string(),
                Status::OffForSession => tr!("Replay is off until the game ends: turn it on in the overlay").to_string(),
                Status::Unavailable(why) => why.clone(),
                _ => tr!("Still starting: try again in a moment").to_string(),
            };
            return Task::ready(Err(why));
        };
        if self.saving.busy() {
            return self.queue_manual(app_name, extra, cx);
        }
        let Some(info) = self.runtime.session_info(app_name) else {
            return Task::ready(Err(tr!("No game to save a replay of").to_string()));
        };
        let game = ActiveGame {
            app_name: info.app_name,
            runner: info.runner,
            title: info.title,
            aliases: info.aliases,
            steam_app_id: info.steam_app_id,
            started_at: SystemTime::now(),
        };
        // The recorder only accepts whole seconds. Keep the precise duration
        // for the cut so the clip ends when the user asked for it.
        let padding = extra.as_secs_f64().ceil() as u32;
        let seconds = opts.seconds.saturating_add(padding);
        let kept = opts.seconds.min(buffer_seconds(opts).saturating_sub(padding));
        let titles = self.track_titles();
        let request = self.request_save(
            Saving::Manual,
            move |recorder, root| {
                let staged = recorder.save(seconds)?;
                move_into(&staged, &replay_folder(&game, root), false)
            },
            cx,
        );
        cx.spawn(async move |_, _| {
            let saved = Saved::complete(request.await, kept)?;
            finish_replay(&saved.path, extra.as_secs_f64(), titles).await;
            Ok(saved)
        })
    }

    /// Hold the recorder only until its output is safe from being reused by
    /// the next save. In particular, a manual request never waits for FFmpeg.
    fn request_save<T: Send + 'static>(
        &mut self,
        saving: Saving,
        save: impl FnOnce(&Recorder, &Path) -> Result<T, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<T, String>> {
        let running = self.running.as_ref().expect("checked before saving");
        let recorder = running.recorder.clone();
        let root = running.root.clone();
        self.saving = saving;
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { save(&recorder, &root) }).await;
            this.update(cx, |s, cx| s.finish_save(cx)).ok();
            saved
        })
    }
}

/// Publish named tracks to the journal after FFmpeg exits. The recorder
/// can already accept the next save. A panel-only trim stays asynchronous.
async fn finish_replay(path: &Path, seconds: f64, titles: Vec<String>) {
    let named = titles.iter().any(|s| !s.is_empty());
    if !named && seconds <= 0. {
        return;
    }
    let path = path.to_owned();
    let (done, finished) = futures::channel::oneshot::channel();
    let spawned = std::thread::Builder::new().name("replay-trim".into()).spawn(move || {
        heronite_data::proc::idle_priority();
        if let Err(e) = backend::trim::finish(&path, seconds, &titles) {
            log::warn!("replay: could not finish {}: {e}", path.display());
        }
        let _ = done.send(());
    });
    if let Err(e) = spawned {
        log::warn!("replay: could not start finishing a replay: {e}");
    } else if named {
        let _ = finished.await;
    }
}

/// What the replay does with a game running (`playing`; `key`: the last one started): record with these options, or not, and its status then.
fn decide(prefs: &ReplayPrefs, playing: bool, key: Option<&str>, session_off: bool) -> Result<Options, Status> {
    if !playing {
        return Err(if prefs.any_enabled() { Status::Idle } else { Status::Off });
    }
    if !prefs.enabled_for(key) {
        let off_here = key.and_then(|k| prefs.game(k)) == Some(false);
        return Err(if off_here { Status::OffForGame } else { Status::Off });
    }
    if session_off {
        return Err(Status::OffForSession);
    }
    // Only changes to the actual recording may discard the rolling buffer.
    // Track titles are metadata applied at save time.
    let mut opts = prefs.options.clone();
    if opts.audio == Audio::Custom {
        if opts.tracks.is_empty() || opts.tracks.iter().any(|t| t.sources.is_empty()) {
            return Err(Status::Unavailable(tr!("Choose at least one source for each audio track.").into()));
        }
        opts.microphone = false;
        for track in &mut opts.tracks {
            track.name.clear();
        }
    } else {
        opts.tracks.clear();
    }
    Ok(opts)
}

/// A recorder started, and what the service keeps of it.
struct Launched {
    recorder: Recorder,
    root: PathBuf,
    monitor: String,
    codec: Codec,
    detected: (Program, Info),
    /// It records everything the PC plays: the game's own streams were not found yet.
    waits_for_game_audio: bool,
    game_audio: Option<String>,
}

/// Blocking: everything a recording needs, then the recorder.
fn launch(
    data_paths: &DataPaths,
    opts: &Options,
    game_pid: Option<u32>,
    steam_app_id: Option<&str>,
    cached: Option<(Program, Info)>,
    on_state: impl Fn(&State) + Send + Sync + 'static,
) -> Result<Launched, String> {
    let settings = heronite_data::settings::load(data_paths).map_err(|e| e.to_string())?;
    let folder = settings.screenshots.folder.trim().to_string();
    if folder.is_empty() {
        return Err(tr!(
            "Choose a screenshots folder in {place}: replays are saved there",
            place = crate::pages::settings::Section::Screenshots.place()
        ));
    }
    let root = resolve_path(Path::new(&folder));
    let (program, info) = match cached {
        Some((program, mut info)) => match program.monitors() {
            // Codecs and vendor are static; only refresh connected monitors
            // via `--list-monitors` (~3x faster than `--info`, matching GSR's
            // own rotated dimensions and capturable outputs).
            Ok(screens) if !screens.is_empty() => {
                info.screens = screens;
                (program, info)
            }
            // Fall back to full discovery if the monitor refresh fails or
            // returns no screens (e.g. disconnected display or binary changed).
            _ => {
                let program = Program::find().ok_or_else(|| tr!("gpu-screen-recorder is not installed").to_string())?;
                let info = program.info()?;
                (program, info)
            }
        },
        None => {
            let program = Program::find().ok_or_else(|| tr!("gpu-screen-recorder is not installed").to_string())?;
            let info = program.info()?;
            (program, info)
        }
    };
    if !info.recent_enough() {
        return Err(tr!(
            "gpu-screen-recorder {found} is too old: {needed} or newer is needed",
            found = info.version_text(),
            needed = format!("{}.{}", backend::MIN_VERSION.0, backend::MIN_VERSION.1)
        ));
    }
    let codec =
        info.codec_for(opts.codec).ok_or_else(|| tr!("The graphics card has no video encoder gpu-screen-recorder can use").to_string())?;
    let encoding = Encoding { codec, vulkan: info.uses_vulkan(opts.encoder, codec) };
    let screen = pick_screen(&info, opts, game_pid).ok_or_else(|| tr!("No monitor to record was found").to_string())?;
    let names = match (opts.audio, game_pid) {
        (Audio::Game, Some(pid)) if info.app_audio => heronite_overlay::audio::game_stream_names(pid, steam_app_id),
        _ => Vec::new(),
    };
    let (game_audio, waits_for_game_audio) = game_audio(opts.audio, info.app_audio, &names);
    let monitor = screen.name.clone();
    let staging = root.join(STAGING);
    clean_staging(&staging);
    let plan = Plan::new(opts, screen, encoding, info.is_nvidia(), game_audio.clone(), staging, program.socket_path());
    let recorder = Recorder::start(program.clone(), plan, on_state).map_err(|e| e.to_string())?;
    Ok(Launched { recorder, root, monitor, codec, detected: (program, info), waits_for_game_audio, game_audio })
}

/// The `-a` of the game's sound, from its streams' `names`, and whether to keep looking for them.
fn game_audio(audio: Audio, app_audio: bool, names: &[String]) -> (Option<String>, bool) {
    const ALL: &str = "default_output";
    match audio {
        // Without PipeWire one app cannot be recorded alone: everything is.
        Audio::Game if !app_audio => (Some(ALL.to_string()), false),
        Audio::Game => match backend::plan::app_audio(names) {
            Some(game) => (Some(game), false),
            None => (Some(ALL.to_string()), true),
        },
        _ => (None, false),
    }
}

/// The monitor chosen in the options, else the game's, else the first.
fn pick_screen(info: &Info, opts: &Options, game_pid: Option<u32>) -> Option<backend::Screen> {
    let named = |name: &str| info.screens.iter().find(|s| s.name == name).cloned();
    (!opts.monitor.is_empty())
        .then(|| named(&opts.monitor))
        .flatten()
        .or_else(|| backend::target::game_monitor(game_pid).and_then(|n| named(&n)))
        .or_else(|| info.screens.first().cloned())
}

/// Removes what earlier recorders left in the staging folder: their buffers on disk (`gsr-replay-*`, left when one was killed) and saves never moved (`Replay_*`, older than [`STALE_AFTER`]).
fn clean_staging(dir: &Path) {
    heronite_data::temps::sweep_dir(dir);
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        let stale = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE_AFTER);
        let removed = if name.starts_with("gsr-replay-") && path.is_dir() {
            std::fs::remove_dir_all(&path).is_ok()
        } else if stale && (name.starts_with("Replay_") || (name.starts_with(".Replay_") && name.ends_with(".mp4.cut.mp4"))) {
            std::fs::remove_file(&path).is_ok()
        } else {
            false
        };
        if removed {
            log::info!("replay: removed the leftover {}", path.display());
        }
    }
}

/// Moves a saved replay into `folder` under the captures' name (its date and time), copying when the folders are on different disks.
fn move_into(staged: &Path, folder: &Path, moment: bool) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let ext = if moment { "moment.mp4" } else { staged.extension().and_then(|e| e.to_str()).unwrap_or("mp4") };
    let target = unique_capture_path(folder, chrono::Local::now().naive_local(), ext);
    if std::fs::rename(staged, &target).is_err() {
        if let Err(e) = std::fs::copy(staged, &target) {
            let _ = std::fs::remove_file(&target);
            return Err(tr!(
                "Saved in {staged} but not moved to {folder}: {err}",
                staged = staged.display(),
                folder = folder.display(),
                err = e
            ));
        }
        let _ = std::fs::remove_file(staged);
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's prelude has a `test` attribute of its own.
    use heronite_data::replay_prefs::{Audio, ReplayPrefs};

    use super::{decide, game_audio, Status};

    #[test]
    fn named_replays_are_ready_with_both_tracks_when_the_save_completes() {
        use heronite_data::ffmpeg::{command, Tool};
        use heronite_data::proc::Run;
        use std::time::Duration;

        if !heronite_data::ffmpeg::available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Two tracks.mp4");
        let mut cmd = command(Tool::Ffmpeg);
        cmd.args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=black:s=32x32:r=10:d=3"])
            .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono", "-t", "3"])
            .args(["-map", "0:v", "-map", "1:a", "-map", "1:a", "-c:v", "mpeg4", "-c:a", "aac"])
            .arg(&path);
        let sample = Run::new().timeout(Duration::from_secs(30)).run(&mut cmd).unwrap();
        if !sample.success() {
            // Some packaged builds lack the test sources or encoders.
            eprintln!("Could not create the sample: {}", sample.stderr_text());
            return;
        }

        futures::executor::block_on(super::finish_replay(&path, 1., vec!["Game + Voice".into(), "Game".into()]));
        let mut probe = command(Tool::Ffprobe);
        probe
            .args(["-v", "error", "-show_entries", "stream=codec_type:stream_tags=handler_name:format=duration", "-of", "json"])
            .arg(&path);
        let out = Run::new().timeout(Duration::from_secs(20)).run(&mut probe).unwrap();
        let info: serde_json::Value = serde_json::from_str(&out.stdout_text()).unwrap();
        let duration: f64 = info["format"]["duration"].as_str().unwrap().parse().unwrap();
        assert!((duration - 2.).abs() < 0.1, "{duration}");
        let streams = info["streams"].as_array().unwrap();
        assert_eq!(streams.len(), 3);
        assert_eq!(streams[0]["codec_type"], "video");
        assert_eq!(streams[1]["tags"]["handler_name"], "Game + Voice");
        assert_eq!(streams[2]["tags"]["handler_name"], "Game");
    }

    #[test]
    fn renaming_a_track_keeps_the_buffer_but_changing_the_mix_restarts_it() {
        use heronite_data::audio_prefs::{Device, Track};
        let mut p = ReplayPrefs { enabled: true, ..Default::default() };
        p.options.audio = Audio::Custom;
        assert!(matches!(decide(&p, true, None, false), Err(Status::Unavailable(_))));
        p.options.tracks.push(Track::default());
        assert!(matches!(decide(&p, true, None, false), Err(Status::Unavailable(_))));
        p.options.tracks[0].sources.push(Device::Output("Game".into()));
        let before = decide(&p, true, None, false).unwrap();
        p.options.tracks[0].name = "Clean".into();
        p.options.microphone = true;
        assert_eq!(decide(&p, true, None, false).unwrap(), before);
        p.options.tracks[0].sources.push(Device::Input("Mic".into()));
        assert_ne!(decide(&p, true, None, false).unwrap(), before);
    }

    #[test]
    fn a_game_whose_sound_is_not_found_records_everything() {
        let all = Some("default_output".to_string());
        let game = ["witcher3.exe".to_string()];
        assert_eq!(game_audio(Audio::Game, true, &game), (Some("app:witcher3.exe".into()), false));
        assert_eq!(game_audio(Audio::Game, true, &[]), (all.clone(), true), "never a silent replay; keeps looking");
        assert_eq!(game_audio(Audio::Game, false, &game), (all.clone(), false), "no app audio without PipeWire");
        assert_eq!(game_audio(Audio::All, true, &[]), (None, false), "the plan adds everything itself");
        assert_eq!(game_audio(Audio::Off, true, &game), (None, false));
    }

    #[test]
    fn each_game_decides_whether_it_records() {
        let mut p = ReplayPrefs { enabled: true, ..Default::default() };
        p.set_game("steam_off", Some(false));
        let all = Ok(p.options.clone());

        assert_eq!(decide(&p, false, None, false), Err(Status::Idle), "waiting for a game");
        assert_eq!(decide(&p, true, Some("any"), false), all);
        assert_eq!(decide(&p, true, None, false), all, "a game not in the library");
        assert_eq!(decide(&p, true, Some("steam_off"), false), Err(Status::OffForGame));
        assert_eq!(decide(&p, true, Some("any"), true), Err(Status::OffForSession), "turned off in the overlay");

        p.enabled = false;
        assert_eq!(decide(&p, false, None, false), Err(Status::Off));
        assert_eq!(decide(&p, true, Some("gog_on"), false), Err(Status::Off));
        p.set_game("gog_on", Some(true));
        assert_eq!(decide(&p, false, None, false), Err(Status::Idle), "a game has it on");
        assert_eq!(decide(&p, true, Some("gog_on"), false), all, "with the options of every game");
    }
}
