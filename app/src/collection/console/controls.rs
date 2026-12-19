mod idle;

use std::time::{Duration, Instant};

use gpui_kit::*;

use super::super::CollectionView;
use crate::console::{look, sound, startup, themes, Pad};

/// How often the idle screen checks for quiet.
const CHECK_EVERY: Duration = Duration::from_secs(20);
/// How far the mouse moves before it counts, window px: the move event the
/// window gets when a surface over it goes away leaves it where it was.
const POINTER_SLACK: f32 = 3.;

pub(super) struct ControlsState {
    last_press: Instant,
    /// `HERONITE_DEBUG_IDLE_SECS`: the quiet time before the idle screen, in place of the one chosen.
    debug_after: Option<Duration>,
    /// Where the mouse was last seen.
    pointer: Option<Point<Pixels>>,
    idle: Option<idle::Idle>,
    idle_task: Option<Task<()>>,
}

impl Default for ControlsState {
    fn default() -> Self {
        Self { last_press: Instant::now(), debug_after: None, pointer: None, idle: None, idle_task: None }
    }
}

impl CollectionView {
    /// The idle screen covers everything (the background is not seen).
    pub(super) fn console_idle_shown(&self) -> bool {
        self.console.controls.idle.is_some()
    }

    pub(super) fn console_startup(&mut self, reopened: bool) {
        // `console_init` enters console mode from this flag.
        self.ui.console_mode = reopened || startup::opens_in_console(self.ui.console_open_in, self.ui.console_mode);
    }

    pub(in crate::collection) fn console_start_options_changed(&mut self) {
        let prefs = themes::prefs(&self.app_paths);
        self.ui.console_open_in = prefs.open_in;
        self.ui.console_auto = prefs.auto_console;
    }

    /// Console mode just started, its theme installed.
    pub(super) fn console_controls_started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.console.controls.last_press = Instant::now();
        // `HERONITE_DEBUG_IDLE_SECS=<n>`: the idle screen after `n` seconds of
        // quiet, checked every second, the window in front or not (screenshots).
        let debug_after = crate::env::parse::<u64>("HERONITE_DEBUG_IDLE_SECS").map(Duration::from_secs);
        self.console.controls.debug_after = debug_after;
        let check = if debug_after.is_some() { Duration::from_secs(1) } else { CHECK_EVERY };
        self.console.controls.idle_task = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(check).await;
            if this.update_in(cx, |this, window, cx| this.idle_tick(window, cx)).is_err() {
                break;
            }
        }));
    }

    /// The mouse moved to `at`: past [`POINTER_SLACK`], like a press.
    pub(super) fn console_pointer_moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let before = self.console.controls.pointer.replace(at);
        let far = |p: Point<Pixels>| f32::from(p.x - at.x).abs().max(f32::from(p.y - at.y).abs()) > POINTER_SLACK;
        if before.is_some_and(far) {
            self.console_pointer_used(cx);
        }
    }

    /// The mouse was used: like a press, it puts the idle screen away and
    /// starts the quiet time again.
    pub(super) fn console_pointer_used(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.console.controls;
        st.last_press = Instant::now();
        if st.idle.take().is_some() {
            cx.notify();
        }
    }

    /// Every press, before it is routed.
    pub(super) fn console_controls_press(&mut self, pad: Pad, cx: &mut Context<Self>) -> bool {
        let st = &mut self.console.controls;
        st.last_press = Instant::now();
        if st.idle.take().is_some() {
            cx.notify();
            return true;
        }
        let theme = look::theme();
        if theme.controls.sounds {
            if let Some(sound) = sound::for_pad(pad) {
                sound::play(&self.app_paths.cache, sound, sound::Settings::of(&theme.controls));
            }
        }
        false
    }

    fn idle_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let st = &mut self.console.controls;
        let behind = !window.is_window_active() && st.debug_after.is_none();
        if st.idle.is_some() {
            // Another window came in front (a game, Alt+Tab): the slideshow
            // would go on drawing behind it on Windows and X11.
            if behind {
                st.idle = None;
                st.last_press = Instant::now();
                cx.notify();
            }
            return;
        }
        if behind {
            st.last_press = Instant::now();
            return;
        }
        let (mode, after) = themes::read(&self.app_paths, |p| (p.idle, p.idle_after()));
        if st.last_press.elapsed() < st.debug_after.unwrap_or(after) {
            return;
        }
        // Not set: look again after another quiet spell.
        st.last_press = Instant::now();
        self.start_idle(mode, cx);
    }
}
