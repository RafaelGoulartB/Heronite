mod debug;
pub mod labels;
mod moment;
pub mod panel;
mod replay;
mod toast;
pub(crate) mod window;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_achievements::prefs::NoticeFields;
use heronite_data::overlay_prefs::{OverlayPrefs, PadCombo, PadKey, PadOpen};
use heronite_data::{AppPaths, DataPaths};
use heronite_i18n::tr;
use heronite_launch::live_fps::LiveFps;
use heronite_launch::LaunchEvent;
use heronite_media::capture::{CaptureOutcome, GlobalHotkey, HotkeySpec, ShortcutBackend, SkipReason};
use heronite_overlay::input::{Controller, Event, Options, Watcher};

use self::panel::OverlayPanel;
use self::toast::Notice;
pub use self::toast::{made_up_unlocks, Unlock};
use crate::icons::Icon;
use crate::runtime::{GameRuntime, SessionInfo};

/// Time for the compositor to take the panel off screen before a capture.
const HIDE_BEFORE_CAPTURE: Duration = Duration::from_millis(300);
/// Size of an achievement's icon in its notice (design px).
const ICON_PX: f32 = 44.;
/// An achievement's notice waits this long at most for its icon.
const ICON_WAIT: Duration = Duration::from_millis(1500);
/// Windows: how long after the panel opens it checks that it still has the foreground ([`heronite_platform::overlay_window::FocusReturn::hold`]).
#[cfg(windows)]
const FOREGROUND_CHECK: Duration = Duration::from_millis(250);

/// A game launched by the app that is running.
#[derive(Clone, Debug)]
pub struct RunningGame {
    pub app_name: String,
    pub pid: Option<u32>,
    pub started: Instant,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum HotkeyState {
    #[default]
    Idle,
    Registering,
    Ready(ShortcutBackend),
    Failed(String),
}

/// What the panel shows about the game it is open over.
#[derive(Clone, Debug)]
pub struct GameNow {
    pub game: RunningGame,
    pub info: Option<SessionInfo>,
    /// How its FPS limit can change now, and what it is now.
    pub fps: Option<LiveNow>,
}

/// A running game's limiter that changes while it runs, as it is now.
#[derive(Clone, Debug)]
pub struct LiveNow {
    pub live: LiveFps,
    /// `0` = none.
    pub limit: u32,
    /// MangoHud's HUD shows; `None` when it cannot be shown or hidden from here (gamescope).
    pub hud: Option<bool>,
}

/// What the panel changed in a running game's limiter (kept for its session).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveChange {
    pub limit: u32,
    pub hud: Option<bool>,
}

impl GameNow {
    pub fn title(&self) -> String {
        self.info.as_ref().map(|i| i.title.clone()).unwrap_or_else(|| self.game.app_name.clone())
    }
}

/// Whether the panel is open, for the thread that watches which window has the focus ([`panel_open`]).
static PANEL_OPEN: AtomicBool = AtomicBool::new(false);

/// Whether the in-game overlay's panel is open: it takes the focus from the game, and is still the game being played.
pub fn panel_open() -> bool {
    PANEL_OPEN.load(Ordering::Relaxed)
}

pub struct OverlayService {
    data_paths: DataPaths,
    runtime: Arc<GameRuntime>,
    prefs: OverlayPrefs,
    /// Oldest first; the panel is about the last one.
    games: Vec<RunningGame>,
    watcher: Option<Watcher>,
    /// SDL's events for the watcher (controllers XInput does not list): ends
    /// with it.
    #[cfg(windows)]
    sdl_feed: Option<crate::console::input::PadThread>,
    controllers: Vec<Controller>,
    panel: Option<WindowHandle<OverlayPanel>>,
    #[cfg(windows)]
    focus_return: Option<heronite_platform::overlay_window::FocusReturn>,
    /// When the panel opened (a replay saved from it cuts that time off).
    panel_opened: Option<Instant>,
    notice: Option<toast::NoticeWindow>,
    /// Achievement notices waiting for the screen.
    achievement_queue: toast::Queue,
    /// Achievement notices the overlay could not show, told on the desktop together (`toast::fall_back`).
    lost: Vec<toast::Notice>,
    /// The number of the last notice window shown (its timer ends only that one).
    notice_generation: u64,
    /// `false` once the compositor refused a layer-shell surface.
    layer_shell: bool,
    /// Debug: draw the panel in a normal window (`HERONITE_DEBUG_OVERLAY=window`).
    debug_window: bool,
    /// `HERONITE_DEBUG_OVERLAY_FPS`: a limiter the debug game pretends to have.
    debug_live_fps: Option<LiveFps>,
    /// FPS limits (and MangoHud's HUD) set from the panel, by game, while it runs.
    live_changes: HashMap<String, LiveChange>,
    /// MangoHud config files of the user's the panel showed or hid the HUD in, by game (see `heronite_overlay::mangohud`): restored when it ends.
    hud_files: HashMap<String, Vec<std::path::PathBuf>>,
    /// The keyboard shortcut registered (and its accelerator) while a game runs.
    hotkey: Option<(String, GlobalHotkey)>,
    hotkey_state: HotkeyState,
    /// Bumped per registration, so a late answer of an old one is ignored.
    hotkey_epoch: u64,
}

struct OverlayGlobal(Entity<OverlayService>);
impl Global for OverlayGlobal {}

/// [`pad_open`], as an index of [`PadOpen::ALL`] (`u8::MAX`: not loaded yet).
static PAD_OPEN: AtomicU8 = AtomicU8::new(u8::MAX);

/// What opens the overlay from a controller (the setting, resolved for this
/// system), for the labels and `console::summon`.
pub fn pad_open() -> PadOpen {
    PadOpen::ALL.get(usize::from(PAD_OPEN.load(Ordering::Relaxed))).copied().unwrap_or_else(PadOpen::default_here)
}

/// [`pad_combo`], as [`PadKey::ALL`] bits.
static PAD_COMBO: AtomicU16 = AtomicU16::new(0);

/// The buttons of [`PadOpen::Custom`] (saved even while another is chosen).
pub fn pad_combo() -> PadCombo {
    let bits = PAD_COMBO.load(Ordering::Relaxed);
    PadKey::ALL.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).fold(PadCombo::EMPTY, |c, (_, k)| c.with(*k))
}

/// A custom combination is being recorded (Settings): the desktop
/// controller lets the buttons alone meanwhile.
static RECORDING: AtomicBool = AtomicBool::new(false);

pub fn recording() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

pub fn set_recording(on: bool) {
    RECORDING.store(on, Ordering::Relaxed);
}

/// The overlay opens with a custom combination that has `key`: the desktop
/// controller leaves that button to it.
pub fn pad_uses(key: PadKey) -> bool {
    pad_open() == PadOpen::Custom && pad_combo().contains(key)
}

/// Console mode's hold setting with the same buttons as the overlay's
/// controller button, if one has them.
pub fn pad_as_console_button() -> Option<heronite_data::console_theme::ConsoleButton> {
    use heronite_data::console_theme::ConsoleButton;
    match pad_open() {
        PadOpen::Guide | PadOpen::GuideTwice => Some(ConsoleButton::Guide),
        PadOpen::BackStart => Some(ConsoleButton::BackStart),
        PadOpen::Sticks => None,
        PadOpen::Custom => {
            let combo = pad_combo();
            let is = |a: PadKey, b: PadKey| combo == PadCombo::EMPTY.with(a).with(b);
            if is(PadKey::Back, PadKey::Start) {
                Some(ConsoleButton::BackStart)
            } else if is(PadKey::LB, PadKey::RB) {
                Some(ConsoleButton::Bumpers)
            } else {
                None
            }
        }
    }
}

/// Keeps [`pad_open`] and [`pad_combo`]; `true` when either changed.
fn remember_pad_open(prefs: &OverlayPrefs) -> bool {
    let pad = prefs.pad();
    let index = PadOpen::ALL.iter().position(|p| *p == pad).unwrap_or_default() as u8;
    let bits = PadKey::ALL.iter().enumerate().filter(|(_, k)| prefs.pad_combo.contains(**k)).fold(0u16, |b, (i, _)| b | 1 << i);
    let open_changed = PAD_OPEN.swap(index, Ordering::Relaxed) != index;
    let combo_changed = PAD_COMBO.swap(bits, Ordering::Relaxed) != bits;
    open_changed || combo_changed
}

/// Creates the service (once). Called by the hub with the shared runtime.
pub fn init(cx: &mut App, data_paths: DataPaths, runtime: Arc<GameRuntime>) {
    if cx.has_global::<OverlayGlobal>() {
        return;
    }
    // A tiny file in the app's config folder.
    let prefs = OverlayPrefs::load(&AppPaths::for_data(&data_paths));
    remember_pad_open(&prefs);
    // A HUD hidden before the app crashed shows again in every game.
    let record = mangohud_record(&data_paths);
    cx.background_spawn(async move { heronite_overlay::mangohud::restore_recorded(&record) }).detach();
    let entity = cx.new(|_| OverlayService {
        data_paths,
        runtime,
        prefs,
        games: Vec::new(),
        watcher: None,
        #[cfg(windows)]
        sdl_feed: None,
        controllers: Vec::new(),
        panel: None,
        #[cfg(windows)]
        focus_return: None,
        panel_opened: None,
        notice: None,
        achievement_queue: toast::Queue::default(),
        lost: Vec::new(),
        notice_generation: 0,
        layer_shell: window::supported(),
        debug_window: false,
        debug_live_fps: None,
        live_changes: HashMap::new(),
        hud_files: HashMap::new(),
        hotkey: None,
        hotkey_state: HotkeyState::Idle,
        hotkey_epoch: 0,
    });
    cx.set_global(OverlayGlobal(entity.clone()));
    // Without a game it is ready from the start.
    entity.update(cx, |s, cx| s.sync_watcher(cx));
    debug::start(&entity, cx);
}

/// Whether this desktop can draw the overlay over games: it needs Wayland's layer-shell, which GNOME does not have.
pub fn desktop_status() -> (String, bool) {
    if cfg!(windows) {
        return (tr!("Supported over windowed and borderless games. Exclusive fullscreen is not supported.").into(), true);
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return (tr!("Not supported on X11: the overlay needs a Wayland session.").into(), false);
    }
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if desktop.to_ascii_lowercase().contains("gnome") {
        return (tr!("GNOME cannot draw over games (it lacks the layer-shell protocol).").into(), false);
    }
    (tr!("Supported (Wayland with layer-shell, like Hyprland, KDE Plasma and Sway).").into(), true)
}

/// The list of MangoHud config files of the user's that hold a block of ours.
pub fn mangohud_record(data_paths: &DataPaths) -> std::path::PathBuf {
    AppPaths::for_data(data_paths).config.join("mangohud-overlay-files")
}

/// The app is quitting: the list of MangoHud config files to restore, for the caller to restore off the UI thread (`heronite_overlay::mangohud::restore_recorded`).
pub fn take_mangohud_record(cx: &mut App) -> Option<std::path::PathBuf> {
    let service = get(cx)?;
    Some(service.update(cx, |s, _| {
        s.hud_files.clear();
        mangohud_record(&s.data_paths)
    }))
}

pub fn get(cx: &App) -> Option<Entity<OverlayService>> {
    cx.try_global::<OverlayGlobal>().map(|g| g.0.clone())
}

/// The notice window `id` could not show (`OverlayService::notice_window_failed`).
// Only Windows' native notices fail after they open.
#[cfg_attr(not(windows), allow(dead_code))]
fn notice_window_failed(id: WindowId, cx: &mut App) {
    if let Some(service) = get(cx) {
        service.update(cx, |s, cx| s.notice_window_failed(id, cx));
    }
}

/// The app is quitting: the keyboard shortcut, for the caller to drop off the UI thread (that removes it from the desktop; a Hyprland bind would otherwise outlive the app).
pub fn take_hotkey(cx: &mut App) -> Option<GlobalHotkey> {
    let service = get(cx)?;
    service.update(cx, |s, _| {
        s.hotkey_epoch += 1;
        s.hotkey_state = HotkeyState::Idle;
        s.hotkey.take().map(|(_, h)| h)
    })
}

impl OverlayService {
    pub fn set_prefs(&mut self, prefs: OverlayPrefs, cx: &mut Context<Self>) {
        if let Some(w) = &self.watcher {
            w.set_options(options(&prefs, self.games.is_empty()));
        }
        let enabled = prefs.enabled;
        if remember_pad_open(&prefs) {
            // Whether the overlay reads console mode's button follows it.
            cx.defer(crate::console::summon::options_changed);
        }
        self.prefs = prefs;
        // Achievement notices go on: they do not need the overlay on.
        if !enabled {
            self.close_panel(cx);
        }
        self.sync_watcher(cx);
        cx.notify();
    }

    pub fn hotkey_state(&self) -> &HotkeyState {
        &self.hotkey_state
    }

    pub fn on_launch_event(&mut self, ev: &LaunchEvent, cx: &mut Context<Self>) {
        match ev {
            LaunchEvent::Running { app_name, pid } => {
                match self.games.iter_mut().find(|g| &g.app_name == app_name) {
                    Some(g) => g.pid = Some(*pid),
                    None => self.games.push(RunningGame { app_name: app_name.clone(), pid: Some(*pid), started: Instant::now() }),
                }
                self.sync_watcher(cx);
                self.send_options();
            }
            LaunchEvent::Exited { app_name, .. } | LaunchEvent::Error { app_name, .. } => {
                self.games.retain(|g| &g.app_name != app_name);
                self.live_changes.remove(app_name);
                if let Some(files) = self.hud_files.remove(app_name) {
                    let record = mangohud_record(&self.data_paths);
                    cx.background_spawn(async move { heronite_overlay::mangohud::restore_files(&files, &record) }).detach();
                }
                if self.games.is_empty() {
                    self.close_panel(cx);
                }
                self.sync_watcher(cx);
                self.send_options();
            }
            LaunchEvent::Launching { .. } | LaunchEvent::Preparing { .. } | LaunchEvent::Status { .. } => {}
        }
    }

    /// The process of [`current`](Self::current)'s game, once known: the overlay shows on its window's monitor.
    fn game_pid(&self) -> Option<u32> {
        self.games.last().and_then(|g| g.pid)
    }

    /// The game the panel is about: the one started last.
    pub fn current(&self) -> Option<GameNow> {
        let game = self.games.last()?.clone();
        let info = self.runtime.session_info(&game.app_name);
        let live = self.debug_live_fps.clone().or_else(|| self.runtime.live_fps(&game.app_name));
        // gamescope's limit is set with xprop.
        let live = live.filter(|l| !l.is_gamescope() || heronite_overlay::gamescope::available());
        let fps = live.map(|l| match self.live_changes.get(&game.app_name) {
            Some(c) => LiveNow { limit: c.limit, hud: c.hud, live: l },
            None => LiveNow { limit: l.limit(), hud: l.hud(), live: l },
        });
        Some(GameNow { game, info, fps })
    }

    /// The panel showed or hid MangoHud's HUD through the user's config `files` (restored when the game ends).
    pub fn hud_edited(&mut self, app_name: &str, files: Vec<std::path::PathBuf>) {
        let list = self.hud_files.entry(app_name.to_string()).or_default();
        for f in files {
            if !list.contains(&f) {
                list.push(f);
            }
        }
    }

    /// A HUD change through the user's config `files` finished: when the game ended meanwhile, they are restored again (its end came first).
    pub fn hud_settled(&mut self, app_name: &str, files: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if self.games.iter().any(|g| g.app_name == app_name) {
            return;
        }
        self.hud_files.remove(app_name);
        let record = mangohud_record(&self.data_paths);
        cx.background_spawn(async move { heronite_overlay::mangohud::restore_files(&files, &record) }).detach();
    }

    /// The panel changed the running game's FPS limit or MangoHud's HUD (kept for this session).
    pub fn live_changed(&mut self, app_name: &str, change: LiveChange) {
        self.live_changes.insert(app_name.to_string(), change);
    }

    /// What the watcher does with Guide follows the games and `console::summon`'s options.
    fn send_options(&self) {
        if let Some(w) = &self.watcher {
            w.set_options(options(&self.prefs, self.games.is_empty()));
        }
    }

    /// `console::summon`'s options changed.
    pub fn summon_changed(cx: &mut App) {
        if let Some(g) = cx.try_global::<OverlayGlobal>() {
            g.0.read(cx).send_options();
        }
    }

    /// Whether the Guide button is the overlay's now (its input thread runs: a game runs, or it may open without one).
    pub fn listening(cx: &App) -> bool {
        cx.try_global::<OverlayGlobal>().is_some_and(|g| g.0.read(cx).watcher.is_some())
    }

    /// Whether it can open now: on, and a game runs (or it may open without).
    fn active(&self) -> bool {
        self.prefs.enabled && (!self.games.is_empty() || self.prefs.without_game)
    }

    /// The input thread runs, and the keyboard shortcut is registered, while it can open.
    fn sync_watcher(&mut self, cx: &mut Context<Self>) {
        self.sync_hotkey(cx);
        let wanted = self.active();
        if wanted == self.watcher.is_some() {
            return;
        }
        if !wanted {
            // Dropping it stops the thread and releases every grab.
            self.watcher = None;
            #[cfg(windows)]
            {
                self.sdl_feed = None;
            }
            self.controllers.clear();
            return;
        }
        let (tx, mut rx) = unbounded();
        match Watcher::start(options(&self.prefs, self.games.is_empty()), move |ev| {
            let _ = tx.unbounded_send(ev);
        }) {
            Ok(w) => {
                #[cfg(windows)]
                {
                    self.sdl_feed = start_sdl_feed(&w, cx);
                }
                self.watcher = Some(w);
            }
            Err(e) => {
                log::warn!("overlay: cannot read controllers: {e}");
                return;
            }
        }
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update(cx, |this, cx| this.on_input(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn sync_hotkey(&mut self, cx: &mut Context<Self>) {
        let p = &self.prefs;
        let wanted =
            (self.active() && p.keyboard_shortcut && (self.layer_shell || self.debug_window)).then(|| p.keyboard_accelerator.clone());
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
        log::info!("overlay: registering the keyboard shortcut {accelerator}");
        let (press_tx, mut presses) = unbounded();
        let (ready_tx, mut ready) = unbounded();
        let spec = HotkeySpec {
            id: "overlay",
            description: "Heronite overlay",
            #[cfg(target_os = "linux")]
            signal: signal_hook::consts::SIGUSR1,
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
        let epoch = self.hotkey_epoch;
        cx.spawn(async move |this, cx| {
            if let Some(result) = ready.next().await {
                let current = this
                    .update(cx, |this, cx| {
                        if this.hotkey_epoch != epoch {
                            return false;
                        }
                        this.hotkey_state = match result {
                            Ok(backend) => HotkeyState::Ready(backend),
                            Err(e) => {
                                log::warn!("overlay: keyboard shortcut: {e}");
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
            while presses.next().await.is_some() {
                let current = this
                    .update(cx, |this, cx| {
                        if this.hotkey_epoch == epoch {
                            this.toggle_from_keyboard(cx);
                        }
                        this.hotkey_epoch == epoch
                    })
                    .unwrap_or(false);
                if !current {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// The keyboard shortcut: opens the panel (taking the keyboard) or closes it.
    fn toggle_from_keyboard(&mut self, cx: &mut Context<Self>) {
        if self.panel.is_some() {
            self.close_panel(cx);
            return;
        }
        // The controllers are held as with Guide (and Guide closes it).
        if let Some(w) = &self.watcher {
            w.open();
        }
        self.open_panel_with(true, cx);
    }

    fn on_input(&mut self, ev: Event, cx: &mut Context<Self>) {
        match ev {
            Event::Open => self.open_panel(cx),
            Event::Close => self.close_panel(cx),
            Event::Screenshot => self.screenshot(cx),
            Event::Volume(dir) => self.step_volume(dir, cx),
            Event::Moment => self.mark_moment(cx),
            Event::Replay => self.save_replay(cx),
            Event::Press(b) => {
                if let Some(panel) = self.panel {
                    let pad = panel::pad_of(b);
                    // The controller is in use: the cursor steps aside until the mouse moves.
                    crate::console::pointer::hide_cursor();
                    // The compositor may have closed the surface: let go of the controllers.
                    if panel.update(cx, |p, window, cx| p.on_pad(pad, window, cx)).is_err() {
                        self.close_panel(cx);
                    }
                }
            }
            // Not during this update: `console::summon` asks about the overlay.
            Event::ConsoleHolding(since) => cx.defer(move |cx| crate::console::summon::overlay_hold(Some(since), cx)),
            Event::ConsoleCancelled => cx.defer(|cx| crate::console::summon::overlay_hold(None, cx)),
            Event::ConsoleMode => cx.defer(crate::console::summon::overlay_held),
            Event::Controllers(list) => {
                crate::console::look::controllers_found(&list);
                self.controllers = list;
                if let Some(panel) = self.panel {
                    let list = self.controllers.clone();
                    let _ = panel.update(cx, |p, _, cx| p.set_controllers(list, cx));
                }
                cx.notify();
            }
        }
    }

    fn open_panel(&mut self, cx: &mut Context<Self>) {
        self.open_panel_with(false, cx);
    }

    /// `keyboard`: opened from the keyboard, the panel takes it while open.
    fn open_panel_with(&mut self, keyboard: bool, cx: &mut Context<Self>) {
        if self.panel.is_some() {
            return;
        }
        let game = self.current();
        if game.is_none() && !self.prefs.without_game {
            self.release_input();
            return;
        }
        if !self.layer_shell && !self.debug_window {
            log::info!("overlay: this desktop cannot show it (no layer-shell)");
            self.release_input();
            return;
        }
        let layer = !self.debug_window;
        if layer && window::exclusive_fullscreen() {
            self.release_input();
            return;
        }
        let service = cx.entity().downgrade();
        let controllers = self.controllers.clone();
        let (paths, step) = (self.data_paths.clone(), self.prefs.volume_step);
        let display = window::Display::current(cx, self.game_pid());
        let scale = display.scale();
        match window::open_panel(cx, display, self.prefs.side, layer, keyboard, move |window, cx| {
            #[cfg(windows)]
            {
                let closing = service.clone();
                window.on_window_should_close(cx, move |_, cx| {
                    if let Some(service) = closing.upgrade() {
                        cx.defer(move |cx| service.update(cx, |s, cx| s.close_panel(cx)));
                    }
                    false
                });
            }
            cx.new(|cx| OverlayPanel::new(service, paths, step, game, controllers, keyboard, scale, window, cx))
        }) {
            Ok(opened) => {
                self.panel = Some(opened.handle);
                #[cfg(windows)]
                if let Some(shown) = opened.shown {
                    let handle = opened.handle;
                    cx.spawn(async move |this, cx| match shown.await {
                        Ok(mut focus) => {
                            let kept = this
                                .update(cx, |s, _| {
                                    if s.panel != Some(handle) {
                                        return false;
                                    }
                                    s.focus_return = focus.take();
                                    s.focus_return.is_some()
                                })
                                .unwrap_or(false);
                            drop(focus);
                            // Something can take the foreground back right after (the main window, when the shortcut was pressed in it): once more, the keys then reach the panel.
                            if kept {
                                cx.background_executor().timer(FOREGROUND_CHECK).await;
                                this.update(cx, |s, _| {
                                    if let Some(focus) = s.focus_return.as_ref().filter(|_| s.panel == Some(handle)) {
                                        focus.hold();
                                    }
                                })
                                .ok();
                            }
                        }
                        Err(error) => {
                            log::warn!("overlay: cannot show the native panel: {error:#}");
                            this.update(cx, |s, cx| {
                                if s.panel == Some(handle) {
                                    s.close_panel(cx);
                                }
                            })
                            .ok();
                        }
                    })
                    .detach();
                }
                self.panel_opened = Some(Instant::now());
                PANEL_OPEN.store(true, Ordering::Relaxed);
            }
            Err(e) => {
                log::warn!("overlay: cannot open the panel: {e:#}");
                if window::is_layer_shell_missing(&e) {
                    self.layer_shell = false;
                    crate::system::notify::send(
                        tr!("The overlay cannot open"),
                        tr!("This desktop cannot draw over games (it lacks the layer-shell protocol). Hyprland, KDE Plasma and Sway can."),
                    );
                }
                self.release_input();
            }
        }
    }

    /// Closes the panel (and gives the controllers back to the game).
    pub fn close_panel(&mut self, cx: &mut Context<Self>) {
        self.release_input();
        self.panel_opened = None;
        PANEL_OPEN.store(false, Ordering::Relaxed);
        if let Some(handle) = self.panel.take() {
            #[cfg(windows)]
            {
                let focus = self.focus_return.take();
                // Focus restoration also sends native messages; do it outside the App borrow, before GPUI destroys the panel's HWND.
                cx.spawn(async move |_, cx| {
                    drop(focus);
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                })
                .detach();
            }
            #[cfg(not(windows))]
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    fn release_input(&self) {
        if let Some(w) = &self.watcher {
            w.close();
        }
    }

    /// Captures the screen: the panel goes away first so it is not in the picture.
    pub fn screenshot(&mut self, cx: &mut Context<Self>) {
        let was_open = self.panel.is_some();
        self.close_panel(cx);
        let Some(capture) = crate::services::session::capture_of(cx) else {
            self.notify(Notice::text(Icon::PhotoCamera, tr!("Screenshots are not available"), true), cx);
            return;
        };
        let title = self.current().map(|g| g.title()).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            if was_open {
                cx.background_executor().timer(HIDE_BEFORE_CAPTURE).await;
            }
            let outcome = cx.background_spawn(async move { capture.capture_quiet() }).await;
            let notice = match outcome {
                CaptureOutcome::Saved(_) => Notice::text(Icon::PhotoCamera, tr!("Screenshot saved"), false).sub(title),
                CaptureOutcome::Skipped(SkipReason::FolderNotConfigured) => Notice::text(
                    Icon::PhotoCamera,
                    tr!("Choose a screenshots folder in {place}", place = crate::pages::settings::Section::Screenshots.place()),
                    true,
                ),
                CaptureOutcome::Skipped(SkipReason::Busy) => return,
                CaptureOutcome::Skipped(_) => Notice::text(Icon::PhotoCamera, tr!("No game to capture"), true),
                CaptureOutcome::Failed(e) => Notice::text(Icon::PhotoCamera, tr!("Screenshot failed"), true).sub(e),
            };
            this.update(cx, |this, cx| this.notify(notice, cx)).ok();
        })
        .detach();
    }

    /// One volume step up (`1`) or down (`-1`) of the default output.
    fn step_volume(&mut self, dir: i8, cx: &mut Context<Self>) {
        let delta = i32::from(dir) * i32::from(self.prefs.volume_step);
        cx.spawn(async move |this, cx| {
            let level = cx.background_spawn(async move { heronite_overlay::audio::step_volume(delta) }).await;
            let notice = match level {
                Some(v) => Notice::volume(v),
                None => Notice::text(Icon::VolumeUp, tr!("Volume control is not available"), true),
            };
            this.update(cx, |this, cx| this.notify(notice, cx)).ok();
        })
        .detach();
    }

    /// Whether notices can be drawn (a layer-shell surface, or the debug window).
    fn can_notify(&self) -> bool {
        self.layer_shell || self.debug_window
    }

    /// Shows a short notice in a corner of the screen (replacing the one shown).
    fn notify(&mut self, notice: Notice, cx: &mut Context<Self>) {
        if !self.can_notify() {
            log::info!("overlay notice: {}", notice.title);
            return;
        }
        self.show_notice(notice, !self.debug_window, cx);
    }

    /// Shows a new achievement over the game, after the ones already waiting, with the lines of `fields` its source gives. It needs only a surface over the game, not the overlay turned on (its panel, shortcuts and controller grab).
    pub fn show_achievement(&mut self, unlock: Unlock, fields: NoticeFields, cx: &mut Context<Self>) -> bool {
        if !self.can_notify() {
            return false;
        }
        let layer = !self.debug_window;
        if layer && window::exclusive_fullscreen() {
            return false;
        }
        let opts = heronite_images::Opts::new(self.data_paths.images_cache_dir(), Some(AppPaths::for_data(&self.data_paths).thumbs_dir()));
        let side = (ICON_PX * window::Display::current(cx, self.game_pid()).scale()).round() as u32;
        let ticket = self.achievement_queue.ticket();
        let icon_url = unlock.achievement.icon.clone();
        cx.spawn(async move |this, cx| {
            let image = if icon_url.is_empty() {
                None
            } else {
                let load = cx.background_spawn(async move {
                    let chain = if icon_url.starts_with("http") {
                        heronite_images::ImageRef::Url(icon_url)
                    } else {
                        heronite_images::ImageRef::File(icon_url.into())
                    };
                    heronite_images::load_cover(&[chain], side, side, &opts).ok().map(|decoded| {
                        let frame = image::Frame::new(decoded.into_image_buffer());
                        Arc::new(RenderImage::new(smallvec::smallvec![frame]))
                    })
                });
                let timeout = cx.background_executor().timer(ICON_WAIT);
                match futures::future::select(load, timeout).await {
                    futures::future::Either::Left((image, _)) => image,
                    futures::future::Either::Right(_) => None,
                }
            };
            this.update(cx, |this, cx| this.queue_achievement(ticket, Notice::achievement(&unlock, fields, image), layer, cx)).ok();
        })
        .detach();
        true
    }

    pub fn stop_game(&mut self, app_name: &str, cx: &mut Context<Self>) {
        self.close_panel(cx);
        log::info!("overlay: stopping {app_name}");
        if !self.runtime.stop(app_name) {
            self.runtime.force_clear(app_name);
        }
    }

    /// Brings the main window up (the game keeps running).
    pub fn show_launcher(&mut self, cx: &mut Context<Self>) {
        self.close_panel(cx);
        crate::system::show_main_window(cx);
    }

    /// A game's status changed here: the Collection reloads.
    pub fn library_changed(&self, cx: &mut Context<Self>) {
        if let Some(session) = crate::services::session::get(cx) {
            session.update(cx, |_, cx| cx.emit(crate::services::session::SessionEvent::LibraryChanged));
        }
    }
}

/// Hands SDL's controller events to `watcher` (PlayStation, Switch and other
/// controllers XInput does not list) until the returned thread is dropped.
#[cfg(windows)]
fn start_sdl_feed(watcher: &Watcher, cx: &mut Context<OverlayService>) -> Option<crate::console::input::PadThread> {
    let (thread, mut rx) = crate::console::input::start_raw()?;
    let feed = watcher.sdl_feed();
    cx.background_spawn(async move {
        while let Some(ev) = rx.next().await {
            if !feed.send(ev) {
                break;
            }
        }
    })
    .detach();
    Some(thread)
}

/// `idle`: no game runs (Guide held may enter console mode then).
fn options(prefs: &OverlayPrefs, idle: bool) -> Options {
    Options {
        open: prefs.pad(),
        combo: prefs.pad_combo,
        screenshot: prefs.screenshot_shortcut,
        screenshot_button: prefs.screenshot_button.into(),
        volume: prefs.volume_shortcut,
        moment: prefs.moment_shortcut,
        replay: prefs.replay_shortcut && heronite_platform::supported(heronite_platform::Feature::Replay),
        console_hold: idle && crate::console::summon::guide_held_wanted(),
    }
}
