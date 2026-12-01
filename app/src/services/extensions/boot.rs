//! The boot moment (`[[contributes.moments]] on = "boot"`): the Collection
//! found one due before its first frame (`heronite_ext::moments`) and keeps
//! the window black; this opens the extension's surface once the installed
//! extensions are loaded. Its first frame (an `overlay`) is what the window
//! shows next; when it will show nothing, [`ExtAppAction::BootMomentEnded`]
//! lets the app show at once instead of waiting for the Collection's limit.

use gpui_kit::*;
use serde_json::json;

use super::{ExtAppAction, ExtensionsEvent, ExtensionsService};

/// What to open for the boot moment.
#[derive(Clone, Debug)]
pub(super) struct BootRequest {
    ext_id: String,
    surface: String,
    /// `desktop` or `console`.
    mode: &'static str,
}

impl ExtensionsService {
    /// Opens the boot moment's surface `surface` of `ext_id` (with
    /// `props: { moment: "boot", mode }`), now or once the installed
    /// extensions are loaded.
    pub fn request_boot_moment(&mut self, ext_id: &str, surface: &str, console: bool, cx: &mut Context<Self>) {
        let req = BootRequest { ext_id: ext_id.to_owned(), surface: surface.to_owned(), mode: if console { "console" } else { "desktop" } };
        if self.loading {
            self.boot_request = Some(req);
        } else {
            self.open_boot_moment(req, cx);
        }
    }

    pub(super) fn open_boot_moment(&mut self, req: BootRequest, cx: &mut Context<Self>) {
        let props = json!({ "moment": "boot", "mode": req.mode });
        match self.open_surface_with(&req.ext_id, &req.surface, props, false, false, cx) {
            Ok(id) => self.boot_surface = Some(id),
            Err(e) => {
                log::info!("extension {}: boot moment: {e}", req.ext_id);
                cx.emit(ExtensionsEvent::Action(ExtAppAction::BootMomentEnded));
            }
        }
    }
}
