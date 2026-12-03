//! Moments (`[[contributes.moments]]`: `boot`, `console_enter`): the
//! Collection found one due (`heronite_ext::moments`) and keeps the window
//! black; this opens the extension's surface (at boot, once the installed
//! extensions are loaded). Its first frame (an `overlay`) is what the
//! window shows next; when it will show nothing,
//! [`ExtAppAction::BootMomentEnded`] lets the app show at once instead of
//! waiting for the Collection's limit.

use gpui_kit::*;
use serde_json::json;

use super::{ExtAppAction, ExtensionsEvent, ExtensionsService};

/// What to open for a moment.
#[derive(Clone, Debug)]
pub(super) struct BootRequest {
    ext_id: String,
    surface: String,
    /// `boot` or `console_enter`.
    moment: &'static str,
    /// `desktop` or `console`.
    mode: &'static str,
}

impl ExtensionsService {
    /// Opens the surface `surface` of `ext_id` for `moment` (with
    /// `props: { moment, mode }`), now or once the installed extensions are
    /// loaded.
    pub fn request_moment(&mut self, ext_id: &str, surface: &str, moment: &'static str, console: bool, cx: &mut Context<Self>) {
        let req = BootRequest {
            ext_id: ext_id.to_owned(),
            surface: surface.to_owned(),
            moment,
            mode: if console { "console" } else { "desktop" },
        };
        if self.loading {
            self.boot_request = Some(req);
        } else {
            self.open_boot_moment(req, cx);
        }
    }

    /// The Collection stopped waiting for the moment's first frame and
    /// showed the app: a frame that comes later must not cover it. The
    /// moment's surface is closed (the extension hears nothing more of it,
    /// its late answer is dropped), and one still waiting for the
    /// extensions to load never opens.
    pub fn moment_timed_out(&mut self, cx: &mut Context<Self>) {
        if let Some(req) = self.boot_request.take() {
            log::info!("extension {}: {} moment: no frame in time, it is not opened", req.ext_id, req.moment);
        }
        let Some(id) = self.boot_surface.take() else { return };
        if let Some(s) = self.surfaces.get(&id) {
            log::info!("extension {}: {} moment: no frame in time, its surface {} is closed", s.ext_id, s.surface_id, id.0);
            self.close_surface(id, cx);
        }
    }

    pub(super) fn open_boot_moment(&mut self, req: BootRequest, cx: &mut Context<Self>) {
        let props = json!({ "moment": req.moment, "mode": req.mode });
        match self.open_surface_with(&req.ext_id, &req.surface, props, false, false, cx) {
            Ok(id) => self.boot_surface = Some(id),
            Err(e) => {
                log::info!("extension {}: {} moment: {e}", req.ext_id, req.moment);
                cx.emit(ExtensionsEvent::Action(ExtAppAction::BootMomentEnded));
            }
        }
    }
}
