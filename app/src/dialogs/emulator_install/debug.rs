//! Hooks for screenshots and manual checks (`HERONITE_DEBUG_EMU_PAGE` on the Emulators page,
//! `HERONITE_DEBUG_EMU_INSTALL_DIR` in `services::emulator_installs`).

use gpui_kit::*;

use super::EmulatorInstallDialog;
use crate::services::emulator_installs::EmulatorInstalls;

impl EmulatorInstallDialog {
    /// Picks the folder `HERONITE_DEBUG_EMU_INSTALL_DIR` names, as Change… does.
    pub(super) fn debug_pick_downloads(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = EmulatorInstalls::debug_downloads_pick() {
            self.set_downloads(folder, cx);
        }
    }

    pub fn debug_open_menu(&mut self, id: &str, cx: &mut Context<Self>) {
        self.menu = Some(id.to_string());
        self.debug_show(id, cx);
    }

    /// Scrolls the list to `id`'s row.
    pub fn debug_show(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.shown().iter().position(|d| d.id == id) {
            self.list_scroll.scroll_to_item(i);
        }
        // The scroll needs the rows laid out once: one more frame.
        cx.spawn(async |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    pub fn debug_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
        self.query = text.trim().to_lowercase();
        cx.notify();
    }

    /// Starts installing `id` with its recommended option, as Install does.
    pub fn debug_install(&mut self, id: &str, cx: &mut Context<Self>) {
        self.install_when_ready = Some(id.to_string());
        self.install_pending(cx);
    }
}
