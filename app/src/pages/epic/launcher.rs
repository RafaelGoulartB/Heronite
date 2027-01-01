use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::epic_launcher;

use super::EpicPage;
use crate::console::list::Row;
use crate::theme;
use crate::ui::controls::{card, row, segmented};

pub(super) struct LauncherChoice {
    available: bool,
    pub official: bool,
    focus: FocusHandle,
}

impl LauncherChoice {
    pub fn new(official: bool, debug: Option<&str>, cx: &mut App) -> Option<Self> {
        // HERONITE_DEBUG_EPIC_PAGE=launcher|launcher-missing previews the
        // Windows control without registering or starting a client.
        let available = match debug {
            Some("launcher") if cfg!(debug_assertions) => true,
            Some("launcher-missing") if cfg!(debug_assertions) => false,
            _ if cfg!(windows) => epic_launcher::available(),
            _ => return None,
        };
        Some(Self { available, official, focus: cx.focus_handle().tab_stop(true) })
    }

    fn enabled(&self) -> bool {
        self.available || self.official
    }

    fn description(&self) -> &'static str {
        if !self.available {
            tr!("Install the Epic Games Launcher to use it here.")
        } else if self.official {
            tr!("Epic handles new downloads and games it installed. Other copies stay with Legendary.")
        } else {
            tr!("Install, update and play games directly in Heronite.")
        }
    }

    pub fn console_row(&self) -> Row {
        Row::choice(
            "epic-launcher",
            tr!("Game launcher"),
            vec!["Legendary".into(), tr!("Epic Games Launcher").into()],
            usize::from(self.official),
        )
        .desc(self.description())
        .enabled(self.enabled())
    }
}

impl EpicPage {
    pub(super) fn choose_launcher(&mut self, official: bool, cx: &mut Context<Self>) {
        let Some(choice) = &mut self.launcher_choice else { return };
        if choice.official == official || (official && !choice.available) {
            return;
        }
        if cfg!(windows) {
            if let Err(error) = self.svc.update(cx, |s, cx| s.set_epic_launcher(official, cx)) {
                self.notice = Some((tr!("Could not save the setting: {error}", error = error).into(), true));
                cx.notify();
                return;
            }
        }
        choice.official = official;
        self.notice = None;
        cx.notify();
    }

    pub(super) fn launcher_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let choice = self.launcher_choice.as_ref()?;
        let weak = cx.entity().downgrade();
        let tabs = segmented(
            "epic-launcher",
            &[(false, "Legendary"), (true, tr!("Epic Games Launcher"))],
            choice.official,
            choice.enabled(),
            move |on, _, cx| {
                weak.update(cx, |this, cx| this.choose_launcher(on, cx)).ok();
            },
        )
        .id("epic-launcher-choice")
        .when(choice.enabled(), |d| {
            d.track_focus(&choice.focus).focus_visible(|s| s.rounded_full().border_1().border_color(theme::accent())).on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    let on = match event.keystroke.key.as_str() {
                        "left" => false,
                        "right" => true,
                        _ => return,
                    };
                    cx.stop_propagation();
                    this.choose_launcher(on, cx);
                }),
            )
        });
        Some(card([row(tr!("Game launcher"), Some(choice.description()), tabs).into_any_element()]).mt(px(12.)))
    }
}
