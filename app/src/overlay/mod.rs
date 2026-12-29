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
const ICON_PX: f32 = 44.;
/// Max wait for an achievement icon before showing the notice without it.
const ICON_WAIT: Duration = Duration::from_millis(1500);
/// Delay after opening on Windows before re-asserting foreground (`FocusReturn::hold`).
#[cfg(windows)]
const FOREGROUND_CHECK: Duration = Duration::from_millis(250);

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

#[derive(Clone, Debug)]
pub struct GameNow {
    pub game: RunningGame,
    pub info: Option<SessionInfo>,
    pub fps: Option<LiveNow>,
}

#[derive(Clone, Debug)]
pub struct LiveNow {
    pub live: LiveFps,
    /// `0` = no limit.
    pub limit: u32,
    /// `None` when HUD visibility cannot be toggled here (gamescope).
    pub hud: Option<bool>,
}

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

static PANEL_OPEN: AtomicBool = AtomicBool::new(false);

/// True while the overlay panel is open (focus-tracking still counts this as active play).
pub fn panel_open() -> bool {
    PANEL_OPEN.load(Ordering::Relaxed)
}

pub struct OverlayService {
    data_paths: DataPaths,
    runtime: Arc<GameRuntime>,
    prefs: OverlayPrefs,
    /// Oldest first; the panel targets the last entry.
    games: Vec<RunningGame>,
    watcher: Option<Watcher>,
    #[cfg(windows)]
    sdl_feed: Option<crate::console::input::PadThread>,
    controllers: Vec<Controller>,
    panel: Option<WindowHandle<OverlayPanel>>,
    #[cfg(windows)]
    focus_return: Option<heronite_platform::overlay_window::FocusReturn>,
    panel_opened: Option<Instant>,
    notice: Option<toast::NoticeWindow>,
    achievement_queue: toast::Queue,
    lost: Vec<toast::Notice>,
    notice_generation: u64,
    layer_shell: bool,
    debug_window: bool,
    debug_live_fps: Option<LiveFps>,
    live_changes: HashMap<String, LiveChange>,
    /// User MangoHud config files edited per game; restored when the game exits.
    hud_files: HashMap<String, Vec<std::path::PathBuf>>,
    hotkey: Option<(String, GlobalHotkey)>,
    hotkey_state: HotkeyState,
    hotkey_epoch: u64,
}

struct OverlayGlobal(Entity<OverlayService>);
impl Global for OverlayGlobal {}

/// Index into [`PadOpen::ALL`], or `u8::MAX` before load.
static PAD_OPEN: AtomicU8 = AtomicU8::new(u8::MAX);

pub fn pad_open() -> PadOpen {
    PadOpen::ALL.get(usize::from(PAD_OPEN.load(Ordering::Relaxed))).copied().unwrap_or_else(PadOpen::default_here)
}

static PAD_COMBO: AtomicU16 = AtomicU16::new(0);

pub fn pad_combo() -> PadCombo {
    let bits = PAD_COMBO.load(Ordering::Relaxed);
    PadKey::ALL.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).fold(PadCombo::EMPTY, |c, (_, k)| c.with(*k))
}

static RECORDING: AtomicBool = AtomicBool::new(false);

pub fn recording() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

pub fn set_recording(on: bool) {
    RECORDING.store(on, Ordering::Relaxed);
}

pub fn pad_uses(key: PadKey) -> bool {
    pad_open() == PadOpen::Custom && pad_combo().contains(key)
}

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

fn remember_pad_open(prefs: &OverlayPrefs) -> bool {
    let pad = prefs.pad();
    let index = PadOpen::ALL.iter().position(|p| *p == pad).unwrap_or_default() as u8;
    let bits = PadKey::ALL.iter().enumerate().filter(|(_, k)| prefs.pad_combo.contains(**k)).fold(0u16, |b, (i, _)| b | 1 << i);
    let open_changed = PAD_OPEN.swap(index, Ordering::Relaxed) != index;
    let combo_changed = PAD_COMBO.swap(bits, Ordering::Relaxed) != bits;
    open_changed || combo_changed
}

pub fn init(cx: &mut App, data_paths: DataPaths, runtime: Arc<GameRuntime>) {
    if cx.has_global::<OverlayGlobal>() {
        return;
    }
    let prefs = OverlayPrefs::load(&AppPaths::for_data(&data_paths));
    remember_pad_open(&prefs);
    // Restore any MangoHud config modified before a previous crash.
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
    entity.update(cx, |s, cx| s.sync_watcher(cx));
    debug::start(&entity, cx);
}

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

pub fn mangohud_record(data_paths: &DataPaths) -> std::path::PathBuf {
    AppPaths::for_data(data_paths).config.join("mangohud-overlay-files")
}

/// Clears tracked MangoHud edits and returns the record file for off-UI-thread restoration on exit.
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

// Only Windows' native notices fail after they open.
#[cfg_attr(not(windows), allow(dead_code))]
fn notice_window_failed(id: WindowId, cx: &mut App) {
    if let Some(service) = get(cx) {
        service.update(cx, |s, cx| s.notice_window_failed(id, cx));
    }
}

/// Takes the active global hotkey for off-UI-thread drop on exit (otherwise Hyprland binds outlive the app).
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

    fn game_pid(&self) -> Option<u32> {
        self.games.last().and_then(|g| g.pid)
    }

    pub fn current(&self) -> Option<GameNow> {
        let game = self.games.last()?.clone();
        let info = self.runtime.session_info(&game.app_name);
        let live = self.debug_live_fps.clone().or_else(|| self.runtime.live_fps(&game.app_name));
        let live = live.filter(|l| !l.is_gamescope() || heronite_overlay::gamescope::available());
        let fps = live.map(|l| match self.live_changes.get(&game.app_name) {
            Some(c) => LiveNow { limit: c.limit, hud: c.hud, live: l },
            None => LiveNow { limit: l.limit(), hud: l.hud(), live: l },
        });
        Some(GameNow { game, info, fps })
    }

    pub fn hud_edited(&mut self, app_name: &str, files: Vec<std::path::PathBuf>) {
        let list = self.hud_files.entry(app_name.to_string()).or_default();
        for f in files {
            if !list.contains(&f) {
                list.push(f);
            }
        }
    }

    /// Re-restores MangoHud config files if the game exited before the edit completed.
    pub fn hud_settled(&mut self, app_name: &str, files: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if self.games.iter().any(|g| g.app_name == app_name) {
            return;
        }
        self.hud_files.remove(app_name);
        let record = mangohud_record(&self.data_paths);
        cx.background_spawn(async move { heronite_overlay::mangohud::restore_files(&files, &record) }).detach();
    }

    pub fn live_changed(&mut self, app_name: &str, change: LiveChange) {
        self.live_changes.insert(app_name.to_string(), change);
    }

    fn send_options(&self) {
        if let Some(w) = &self.watcher {
            w.set_options(options(&self.prefs, self.games.is_empty()));
        }
    }

    pub fn summon_changed(cx: &mut App) {
        if let Some(g) = cx.try_global::<OverlayGlobal>() {
            g.0.read(cx).send_options();
        }
    }

    pub fn listening(cx: &App) -> bool {
        cx.try_global::<OverlayGlobal>().is_some_and(|g| g.0.read(cx).watcher.is_some())
    }

    fn active(&self) -> bool {
        self.prefs.enabled && (!self.games.is_empty() || self.prefs.without_game)
    }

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
        let (paths, prefs) = (self.data_paths.clone(), self.prefs.clone());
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
            cx.new(|cx| OverlayPanel::new(service, paths, &prefs, game, controllers, keyboard, scale, window, cx))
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

    fn can_notify(&self) -> bool {
        self.layer_shell || self.debug_window
    }

    fn notify(&mut self, notice: Notice, cx: &mut Context<Self>) {
        if !self.can_notify() {
            log::info!("overlay notice: {}", notice.title);
            return;
        }
        self.show_notice(notice, !self.debug_window, cx);
    }

    /// Shows an achievement toast even when the overlay panel itself is disabled.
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

    pub fn show_launcher(&mut self, cx: &mut Context<Self>) {
        self.close_panel(cx);
        crate::system::show_main_window(cx);
    }

    pub fn library_changed(&self, cx: &mut Context<Self>) {
        if let Some(session) = crate::services::session::get(cx) {
            session.update(cx, |_, cx| cx.emit(crate::services::session::SessionEvent::LibraryChanged));
        }
    }
}

/// Feeds SDL controller events (non-XInput pads) to `watcher` until dropped.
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
