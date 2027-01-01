//! Who manages a store's games: Heronite's tool or the store's own launcher.
//! Shown even without the launcher, so that the user finds out it can be used.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::store_launcher::StoreLauncher;

use crate::console::list::Row;
use crate::services::{self, Downloads};
use crate::theme;
use crate::ui::controls::{card, row, segmented_locked};

/// The id of [`LauncherChoice::console_row`].
pub(super) const ROW: &str = "store-launcher";

pub(super) struct LauncherChoice {
    launcher: StoreLauncher,
    svc: Entity<Downloads>,
    official: bool,
    /// Whether it is installed; `None` until looked for.
    available: Option<bool>,
    /// Screenshots: the launcher is made up, and nothing is saved.
    fake: bool,
    focus: FocusHandle,
}

impl LauncherChoice {
    /// The choice of `runner`'s store, when it has a launcher for this system. `debug` is
    /// `launcher` or `launcher-missing`: shown with it installed or not, on any system.
    pub fn of(runner: &str, debug: Option<&str>, window: &mut Window, cx: &mut App) -> Option<Entity<Self>> {
        let fake = match debug.filter(|_| cfg!(debug_assertions)) {
            Some("launcher") => Some(true),
            Some("launcher-missing") => Some(false),
            _ => None,
        };
        let launcher = match fake {
            Some(_) if runner == "gog" => StoreLauncher::Galaxy,
            _ => StoreLauncher::of(runner)?,
        };
        Some(cx.new(|cx| {
            // Installed or removed while Heronite was behind.
            cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                if window.is_window_active() {
                    this.refresh(cx);
                }
            })
            .detach();
            let svc = services::downloads(cx);
            let official = svc.read(cx).uses_launcher(launcher);
            let focus = cx.focus_handle().tab_stop(true);
            let mut this = Self { launcher, svc, official, available: fake, fake: fake.is_some(), focus };
            this.refresh(cx);
            this
        }))
    }

    pub fn official(&self) -> bool {
        self.official
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.fake {
            return;
        }
        let launcher = self.launcher;
        cx.spawn(async move |this, cx| {
            let available = cx.background_spawn(async move { launcher.available() }).await;
            this.update(cx, |this, cx| {
                if this.available != Some(available) {
                    this.available = Some(available);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn choose(&mut self, official: bool, cx: &mut Context<Self>) {
        if official == self.official {
            return;
        }
        let launcher = self.launcher;
        if official && self.available != Some(true) {
            if self.available == Some(false) {
                self.svc.update(cx, |s, cx| s.toast(cx, launcher.missing(), false));
            }
            return;
        }
        if !self.fake {
            if let Err(error) = self.svc.update(cx, |s, cx| s.set_launcher(launcher, official, cx)) {
                self.svc.update(cx, |s, cx| s.toast(cx, tr!("Could not save the setting: {error}", error = error), true));
                return;
            }
        }
        self.official = official;
        cx.notify();
    }

    fn description(&self) -> String {
        if self.available == Some(false) {
            self.launcher.missing()
        } else if self.official {
            tr!(
                "{launcher} handles new downloads and the games it installed. Other copies stay with {tool}.",
                launcher = self.launcher.name(),
                tool = self.launcher.tool()
            )
        } else {
            tr!("Install, update and play games directly in Heronite.").into()
        }
    }

    /// Never disabled: choosing a launcher that is not installed says so.
    pub fn console_row(&self) -> Row {
        let options = vec![self.launcher.tool().into(), self.launcher.name().into()];
        Row::choice(ROW, tr!("Game launcher"), options, usize::from(self.official)).desc(self.description())
    }
}

impl Render for LauncherChoice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let tabs = segmented_locked(
            ROW,
            &[(false, self.launcher.tool()), (true, self.launcher.name())],
            self.official,
            (self.available == Some(false)).then_some(true),
            move |on, _, cx| {
                weak.update(cx, |this, cx| this.choose(on, cx)).ok();
            },
        )
        .id("store-launcher-choice")
        .track_focus(&self.focus)
        .focus_visible(|s| s.rounded_full().border_1().border_color(theme::accent()))
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            let on = match event.keystroke.key.as_str() {
                "left" => false,
                "right" => true,
                _ => return,
            };
            cx.stop_propagation();
            this.choose(on, cx);
        }));
        card([row(tr!("Game launcher"), Some(&self.description()), tabs).into_any_element()]).mt(px(12.))
    }
}
