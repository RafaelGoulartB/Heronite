//! The extensions' full-window layer: an `overlay` surface drawn over
//! everything ([`CollectionView::show_ext_overlay`]), and the boot moment.
//!
//! At the first window of a run, the moments due at boot are looked for
//! before anything is drawn (`heronite_ext::moments::boot_moments`: a few
//! small files). When one is, the window draws black from its very first
//! frame ([`CollectionView::boot_cover_active`]) and the extension's surface
//! is asked for; its overlay is the first thing seen, and the app shows when
//! it closes (its video ended, or the user pressed a key, clicked or pressed
//! a controller button). An extension that does not load, answers nothing,
//! or takes longer than [`FIRST_FRAME_WAIT`] never holds the app back.
//! Without such an extension nothing here runs and the app opens as before.
//!
//! Entering console mode while the app runs is a moment too
//! (`console_enter`): the window goes black at once and the extension's
//! overlay follows, the same way.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::*;
use heronite_ext::hui::HuiSurface;
use heronite_ext::manifest::{MomentKind, MomentMode};

use super::CollectionView;
use crate::dialogs::DialogEvent;
use crate::services::extensions::{self, ActiveSurfaceId};
use crate::ui::hui::HuiSurfaceView;

/// The longest the window stays black waiting for the boot moment's frame.
const FIRST_FRAME_WAIT: Duration = Duration::from_millis(3500);

/// Whether this run looked for its boot moment already (a window reopened
/// from the tray does not play it again).
static LOOKED: AtomicBool = AtomicBool::new(false);

/// The black window of a boot moment, until its overlay closes.
pub(super) struct BootCover {
    /// Its overlay showed (from then on, only its closing ends the cover).
    pub(super) shown: bool,
}

impl CollectionView {
    /// Looks for a boot moment (once a run) and, when one is due, covers the
    /// window and asks for its surface.
    pub(super) fn start_boot_moment(&mut self, cx: &mut Context<Self>) {
        if LOOKED.swap(true, Ordering::SeqCst) {
            return;
        }
        self.start_moment(MomentKind::Boot, cx);
    }

    /// Console mode was entered while the app shows: its moment, if one is due.
    /// At startup (nothing drawn yet) the boot moment is the one.
    pub(super) fn start_console_enter_moment(&mut self, cx: &mut Context<Self>) {
        if !self.first_frame_logged || self.boot_cover.is_some() || self.ext_overlay.is_some() {
            return;
        }
        self.start_moment(MomentKind::ConsoleEnter, cx);
    }

    /// When a `kind` moment is due: covers the window and asks for its surface.
    fn start_moment(&mut self, kind: MomentKind, cx: &mut Context<Self>) {
        // Off for this run (safe mode, a start that failed): nothing of theirs plays.
        if extensions::off_for_this_run().is_some() {
            return;
        }
        let console = crate::console::active();
        let mode = if console { MomentMode::Console } else { MomentMode::Desktop };
        let root = heronite_data::DataPaths::detect().root;
        let due = heronite_ext::moments::due_moments(&root, &extensions::dev_folders(), kind, mode);
        let Some(moment) = due.into_iter().next() else { return };
        log::info!("{} moment of extension {}: surface {}", kind.text(), moment.ext_id, moment.surface);
        self.boot_cover = Some(BootCover { shown: false });
        // Until it ends, this start does not count as one that worked (`system::start_guard`).
        if kind == MomentKind::Boot {
            crate::system::start_guard::boot_cover_started();
        }
        let svc = extensions::extensions_service(cx);
        svc.update(cx, |s, cx| s.request_moment(&moment.ext_id, &moment.surface, kind.text(), console, cx));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_FRAME_WAIT).await;
            this.update(cx, |this, cx| {
                if this.boot_cover.as_ref().is_some_and(|b| !b.shown) {
                    log::info!("moment: no frame in time, the app shows");
                    // Its frame, if it ever comes, is not shown over the app.
                    extensions::extensions_service(cx).update(cx, |s, cx| s.moment_timed_out(cx));
                    this.end_boot_cover(cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The window is black for a boot moment (nothing of the app is drawn).
    pub(super) fn boot_cover_active(&self) -> bool {
        self.boot_cover.is_some()
    }

    pub(super) fn end_boot_cover(&mut self, cx: &mut Context<Self>) {
        crate::system::start_guard::boot_cover_ended(cx);
        if self.boot_cover.take().is_some() {
            cx.notify();
        }
    }

    /// Shows the `overlay` surface `surface_id` over everything (one at a time).
    pub(super) fn show_ext_overlay(&mut self, surface_id: ActiveSurfaceId, cx: &mut Context<Self>) {
        let view = cx.new(|cx| HuiSurfaceView::new_overlay(surface_id, cx));
        self.ext_overlay_sub = Some(cx.subscribe(&view, move |this, _, ev: &DialogEvent, cx| {
            if matches!(ev, DialogEvent::Close | DialogEvent::ChangedAndClose) {
                this.close_ext_overlay(surface_id, cx);
            }
        }));
        if let Some(old) = self.ext_overlay.replace(view) {
            old.update(cx, |v, cx| {
                v.dismiss(cx);
            });
        }
        if let Some(b) = self.boot_cover.as_mut() {
            b.shown = true;
        }
        self.note_boot_intro(cx);
        cx.notify();
    }

    /// Tells the start guard whether the intro covering the window can be
    /// dismissed (its latest frame says; called again as frames come).
    pub(super) fn note_boot_intro(&self, cx: &App) {
        let (Some(cover), Some(view)) = (self.boot_cover.as_ref(), self.ext_overlay.as_ref()) else { return };
        if !cover.shown {
            return;
        }
        let id = view.read(cx).surface_id();
        let dismissible = extensions::extensions_started(cx)
            .and_then(|svc| {
                svc.read(cx)
                    .surface(id)
                    .and_then(|s| s.surface.as_ref())
                    .map(|t| matches!(t, HuiSurface::Overlay { dismissible: true, .. }))
            })
            .unwrap_or(true);
        crate::system::start_guard::boot_intro_dismissible(dismissible);
    }

    /// The overlay `surface_id` closed: the app shows again. `false` when
    /// it is not the one shown.
    pub(super) fn close_ext_overlay(&mut self, surface_id: ActiveSurfaceId, cx: &mut Context<Self>) -> bool {
        if !self.ext_overlay.as_ref().is_some_and(|v| v.read(cx).surface_id() == surface_id) {
            return false;
        }
        self.ext_overlay = None;
        self.ext_overlay_sub = None;
        self.end_boot_cover(cx);
        cx.notify();
        true
    }

    /// A key, click or controller button while an overlay shows: it is
    /// dismissed when it may be. `true` when an overlay took the press.
    pub(super) fn dismiss_ext_overlay(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.ext_overlay.clone() else { return self.boot_cover_active() };
        view.update(cx, |v, cx| {
            v.dismiss(cx);
        });
        true
    }

    /// `main` with the overlay over it, when one shows.
    pub(super) fn with_ext_overlay(&self, main: AnyElement) -> AnyElement {
        match self.ext_overlay.clone() {
            Some(overlay) => div()
                .relative()
                .size_full()
                .child(main)
                .child(deferred(div().absolute().inset_0().child(overlay)).with_priority(2000))
                .into_any_element(),
            None => main,
        }
    }

    /// The window while a boot moment is due: black, with its overlay once
    /// it has a frame. Keys reach the Collection (they dismiss the overlay).
    pub(super) fn render_boot_cover(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("collection")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key_down(ev, window, cx)))
            .relative()
            .size_full()
            .bg(gpui_kit::black())
            .children(self.ext_overlay.clone().map(|o| div().absolute().inset_0().child(o)))
            .into_any_element()
    }
}
