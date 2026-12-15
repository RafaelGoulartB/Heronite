mod idle;

use std::time::{Duration, Instant};

use gpui_kit::*;

use super::super::CollectionView;
use crate::console::{look, sound, startup, themes, Pad};

/// How often the idle screen checks for quiet.
const CHECK_EVERY: Duration = Duration::from_secs(20);

pub(super) struct ControlsState {
    last_press: Instant,
    /// Quiet time before the idle screen ([`idle::IDLE_AFTER`]).
    idle_after: Duration,
    idle: Option<idle::Idle>,
    idle_task: Option<Task<()>>,
}

impl Default for ControlsState {
    fn default() -> Self {
        Self { last_press: Instant::now(), idle_after: idle::IDLE_AFTER, idle: None, idle_task: None }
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
        // `HERONITE_DEBUG_IDLE_SECS=<n>`: the idle screen after `n` seconds of quiet (checked every second).
        let debug_secs = crate::env::parse::<u64>("HERONITE_DEBUG_IDLE_SECS");
        if let Some(n) = debug_secs {
            self.console.controls.idle_after = Duration::from_secs(n);
        }
        let check = if debug_secs.is_some() { Duration::from_secs(1) } else { CHECK_EVERY };
        self.console.controls.idle_task = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(check).await;
            if this.update_in(cx, |this, window, cx| this.idle_tick(window, cx)).is_err() {
                break;
            }
        }));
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
        if st.idle.is_some() {
            return;
        }
        if !window.is_window_active() {
            st.last_press = Instant::now();
            return;
        }
        if st.last_press.elapsed() < st.idle_after {
            return;
        }
        // Not set: look again after another quiet spell.
        st.last_press = Instant::now();
        let mode = themes::read(&self.app_paths, |p| p.idle);
        self.start_idle(mode, cx);
    }
}
