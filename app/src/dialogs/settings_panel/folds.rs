//! Settings with more of their own under them (frame generation, gamescope...):
//! a chevron in their row shows or hides those.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_launch::gpu;

use super::layout::Setting;
use super::{SettingsPanel, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

pub(super) const GAMESCOPE: &str = "gamescope";
pub(super) const FRAME_GEN: &str = "frame-gen";
pub(super) const FPS: &str = "fps";
pub(super) const DLSS: &str = gpu::KEY_DLSS_UPGRADE;
pub(super) const RESHADE: &str = "reshade";

fn of(setting: Setting) -> Option<&'static str> {
    match setting {
        Setting::Gamescope => Some(GAMESCOPE),
        Setting::FrameGen => Some(FRAME_GEN),
        Setting::FpsLimit => Some(FPS),
        Setting::Dlss => Some(DLSS),
        Setting::ReShade => Some(RESHADE),
        _ => None,
    }
}

impl SettingsPanel {
    /// Whether what is under `id` shows: as the user left it, else closed, or
    /// open in "Changed" and the search, which may have found something in it.
    pub(super) fn is_open(&self, id: &str) -> bool {
        self.folds.get(id).copied().unwrap_or(self.view != View::Section)
    }

    pub(super) fn set_open(&mut self, id: &'static str, open: bool) {
        self.folds.insert(id, open);
    }

    /// Opens what is under `setting`.
    pub(super) fn unfold(&mut self, setting: Setting) {
        if setting == Setting::Sandbox {
            self.sandbox_advanced_open = true;
        }
        if let Some(id) = of(setting) {
            self.set_open(id, true);
        }
    }

    pub(super) fn fold_button(&self, id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.is_open(id);
        div()
            .id(SharedString::from(format!("fold-{id}")))
            .flex_none()
            .size(px(30.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(theme::button_fill())
            .border_1()
            .border_color(theme::button_border())
            .hover(|s| s.bg(theme::button_fill_hover()))
            .child(icon(if open { Icon::FaChevronUp } else { Icon::FaChevronDown }, px(12.), theme::button_text()))
            .on_click(cx.listener(move |this, _, _, cx| {
                // Not the row's click: the setting stays as it is.
                cx.stop_propagation();
                this.set_open(id, !open);
                cx.notify();
            }))
    }
}
