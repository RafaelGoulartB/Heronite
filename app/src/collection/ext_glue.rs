//! The Collection's side of the general extensions: what they ask of the
//! interface (`ExtAppAction`), HUI surface hosting (`OpenSurface` /
//! `CloseSurface`), `heronite-epic-login --store ext` web-login bridge,
//! library/launch events, slot preference ordering, and grid policy proposals.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::*;
use heronite_ext::library_host::{PermissionRequest, WebLoginRequest};
use heronite_i18n::tr;
use serde_json::Value;

use super::CollectionView;
use crate::console::ext_surface::ExtSurfaceView;
use crate::dialogs::extensions_manager::PermissionPromptDialog;
use crate::services::extensions::{self, ActiveSurfaceId, ExtAppAction, ExtensionsEvent, Reply};
use crate::ui::hui::effects::{spawn_web_login, WebLoginOutcome};
use crate::ui::hui::{ext_display_name, sync_ext_cache, HuiSurfaceView};

/// How long the toast that says the extensions are off after a failed start stays.
const EXTENSIONS_OFF_TOAST: Duration = Duration::from_secs(15);

impl CollectionView {
    /// Starts the extensions service (it reads the installed extensions off
    /// the UI thread), mirrors its snapshot/manifests into the 0 ms UI cache,
    /// and acts on what extensions ask.
    pub(super) fn init_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let service = extensions::extensions_service(cx);
        {
            let read = service.read(cx);
            sync_ext_cache(read.snapshot(), read.installed());
        }
        cx.subscribe_in(&service, window, |this, svc, ev: &ExtensionsEvent, window, cx| match ev {
            ExtensionsEvent::Changed => {
                let (proposal, snap, installed) = {
                    let read = svc.read(cx);
                    (read.grid_proposal().map(|(_, p)| *p).unwrap_or_default(), read.snapshot(), read.installed().to_vec())
                };
                sync_ext_cache(snap, &installed);
                this.note_boot_intro(cx);
                if proposal != this.ext_grid {
                    this.ext_grid = proposal;
                    this.grid.reveal = true;
                }
                cx.notify();
            }
            ExtensionsEvent::Notice(text) => this.show_toast(text.clone(), false, cx),
            ExtensionsEvent::Action(action) => this.on_ext_action(action.clone(), window, cx),
        })
        .detach();
        self.tell_extensions_off_after_failed_start(cx);
    }

    /// The start guard turned the extensions off for this run: said once,
    /// in the first window of the run, with a way to the Extensions window.
    fn tell_extensions_off_after_failed_start(&mut self, cx: &mut Context<Self>) {
        static TOLD: AtomicBool = AtomicBool::new(false);
        if extensions::off_for_this_run() != Some(extensions::OffReason::PreviousStartFailed) || TOLD.swap(true, Ordering::SeqCst) {
            return;
        }
        self.show_toast_for(
            tr!(
                "Heronite did not open properly last time, so extensions are off for now. If an extension caused it, turn it off in Extensions."
            ),
            false,
            EXTENSIONS_OFF_TOAST,
            cx,
        );
        self.toast_action = Some(super::ToastAction::OpenExtensions);
    }

    fn on_ext_action(&mut self, action: ExtAppAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            ExtAppAction::OpenMetadataEditor(key) => self.open_metadata_for(&key, window, cx),
            ExtAppAction::OpenCovers(key) => self.open_covers_for(&key, window, cx),
            ExtAppAction::OpenGameSettings { key, .. } => {
                self.select(key.into(), false);
                self.open_game_settings(window, cx);
            }
            // The idle fill's next pass looks the game up (with the others that have none).
            ExtAppAction::FetchMetadata(_) => self.fill_metadata_now(cx),
            ExtAppAction::Navigate(route) => match crate::pages::Page::from_debug(&route) {
                Some(page) => self.navigate(page, window, cx),
                None => log::info!("an extension asked for the unknown page {route:?}"),
            },
            ExtAppAction::Notify { title, body, error, .. } => {
                let text = match title.filter(|t| !t.is_empty()) {
                    Some(t) => format!("{t}: {body}"),
                    None => body,
                };
                self.show_toast(text, error, cx);
            }
            ExtAppAction::SetGridPolicy { policy, .. } => {
                if policy != self.ext_grid {
                    self.ext_grid = policy;
                    self.grid.reveal = true;
                }
            }
            ExtAppAction::Launch(key) => {
                if let Some(game) = self.game_for(&key) {
                    crate::system::play_game(cx, game);
                }
            }
            ExtAppAction::Stop(key) => {
                if let Some(game) = self.game_for(&key) {
                    crate::system::stop_running(cx, &game.app_name);
                }
            }
            ExtAppAction::ReloadLibrary => self.reload(cx),
            ExtAppAction::BootMomentEnded => self.end_boot_cover(cx),
            ExtAppAction::OpenSurface(surface_id) => self.open_ext_surface(surface_id, window, cx),
            ExtAppAction::CloseSurface(surface_id) => self.close_ext_surface(surface_id, cx),
            ExtAppAction::RequestWebLogin { ext_id, spec } => self.start_ext_web_login(ext_id, spec, cx),
            ExtAppAction::RequestPermission { ext_id, req, reply } => self.ask_ext_permission(&ext_id, req, reply, cx),
            // The service answers these itself.
            ExtAppAction::OpenSurfaceFor { .. } | ExtAppAction::PickPath { .. } | ExtAppAction::SaveAs { .. } => {}
        }
        cx.notify();
    }

    /// Asks the user whether `ext_id` may have the optional permission `req`
    /// (the extension waits for `reply`). The question comes over whatever
    /// dialog is open, the extension's own surface included, which is shown
    /// again once the question is answered.
    fn ask_ext_permission(&mut self, ext_id: &str, req: PermissionRequest, reply: Reply<bool>, cx: &mut Context<Self>) {
        let prompt = cx.new(|_| PermissionPromptDialog::new(ext_display_name(ext_id), req, reply));
        let behind = (self.dialog.take(), self.dialog_sub.take(), self.dialog_hook.take());
        self.open_dialog(prompt.clone(), cx);
        let mut behind = Some(behind).filter(|(dialog, ..)| dialog.is_some());
        cx.observe_release(&prompt, move |this, _, cx| {
            // Closed (answered, Esc or X): what was open before comes back,
            // unless something else was opened meanwhile.
            if let Some((dialog, sub, hook)) = behind.take() {
                if this.dialog.is_none() {
                    (this.dialog, this.dialog_sub, this.dialog_hook) = (dialog, sub, hook);
                    cx.notify();
                }
            }
        })
        .detach();
    }

    fn open_ext_surface(&mut self, surface_id: ActiveSurfaceId, window: &mut Window, cx: &mut Context<Self>) {
        // Closed meanwhile (a moment that answered too late): nothing to show.
        if !extensions::extensions_started(cx).is_some_and(|svc| svc.read(cx).surface(surface_id).is_some()) {
            log::info!("extension surface {}: closed before it could show", surface_id.0);
            return;
        }
        // An overlay covers the whole window, above dialogs, in both modes.
        let is_overlay = extensions::extensions_started(cx)
            .and_then(|svc| {
                svc.read(cx)
                    .surface(surface_id)
                    .and_then(|s| s.surface.as_ref())
                    .map(|t| matches!(t, heronite_ext::hui::HuiSurface::Overlay { .. }))
            })
            .unwrap_or(false);
        if is_overlay {
            self.show_ext_overlay(surface_id, cx);
            return;
        }
        // Inline `HuiSurface::Widget` surfaces render inside Focus / Drawer panels,
        // never hijacking the modal dialog slot.
        let is_inline_widget = extensions::extensions_started(cx)
            .and_then(|svc| {
                svc.read(cx)
                    .surface(surface_id)
                    .and_then(|s| s.surface.as_ref())
                    .map(|t| matches!(t, heronite_ext::hui::HuiSurface::Widget { .. }))
            })
            .unwrap_or(false);
        if is_inline_widget {
            cx.notify();
            return;
        }
        if crate::console::active() {
            let view = cx.new(|cx| ExtSurfaceView::new(surface_id, cx));
            self.open_dialog(view, cx);
        } else {
            let view = cx.new(|cx| HuiSurfaceView::new(surface_id, window, cx));
            self.open_dialog(view, cx);
        }
    }

    fn close_ext_surface(&mut self, surface_id: ActiveSurfaceId, cx: &mut Context<Self>) {
        if self.close_ext_overlay(surface_id, cx) {
            return;
        }
        let matches_open = self.dialog.as_ref().is_some_and(|view| {
            view.clone().downcast::<HuiSurfaceView>().ok().is_some_and(|v| v.read(cx).surface_id() == surface_id)
                || view.clone().downcast::<ExtSurfaceView>().ok().is_some_and(|v| v.read(cx).surface_id() == surface_id)
        });
        if matches_open {
            self.dialog = None;
            self.dialog_sub = None;
            self.dialog_hook = None;
            cx.notify();
        }
    }

    fn start_ext_web_login(&mut self, ext_id: String, spec: WebLoginRequest, cx: &mut Context<Self>) {
        let Some(svc) = extensions::extensions_started(cx) else { return };
        let Some(manager) = svc.read(cx).manager().cloned() else { return };
        let ext_name = ext_display_name(&ext_id);
        let task = spawn_web_login(ext_id.clone(), ext_name.clone(), spec, self.data_paths.clone(), manager, cx);
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            this.update(cx, |this, cx| match outcome {
                WebLoginOutcome::SignedIn { .. } => {
                    this.show_toast(tr!("Signed in to {name}", name = ext_name), false, cx);
                }
                WebLoginOutcome::Cancelled => {}
                WebLoginOutcome::Failed(err) => {
                    this.show_toast(tr!("{name}: {err}", name = ext_name, err = err), true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Invokes a contributed extension command with `with_gesture = true` and
    /// surfaces any failure as a toast.
    pub(super) fn invoke_ext_command(&mut self, ext_id: String, command: String, args: Value, cx: &mut Context<Self>) {
        let Some(svc) = extensions::extensions_started(cx) else { return };
        let ext_name = ext_display_name(&ext_id);
        let task = svc.update(cx, |s, cx| s.invoke_command(&ext_id, &command, args, true, cx));
        cx.spawn(async move |this, cx| {
            if let Err(err) = task.await {
                this.update(cx, |this, cx| {
                    this.show_toast(tr!("{name}: {err}", name = ext_name, err = err), true, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// Applies `UiState.ext_slots` visibility (`hidden`) and custom ordering
    /// (`order`) to a list of `(item_key, T)` contributions for `slot_id`.
    pub(super) fn ext_slot_filter_and_order<T>(&self, slot_id: &str, items: Vec<(String, T)>) -> Vec<(String, T)> {
        let Some(prefs) = self.ui.ext_slots.get(slot_id) else {
            return items;
        };
        let mut kept: Vec<(String, T)> = items.into_iter().filter(|(k, _)| !prefs.hidden.iter().any(|h| h == k)).collect();
        if !prefs.order.is_empty() {
            kept.sort_by_key(|(k, _)| prefs.order.iter().position(|o| o == k).unwrap_or(usize::MAX));
        }
        kept
    }

    /// Hands a freshly loaded library to the extensions (`library.loaded`,
    /// then what changed at each reload).
    pub(super) fn ext_library_loaded(&mut self, cx: &mut Context<Self>) {
        let (Some(lib), Some(service)) = (self.lib.clone(), extensions::extensions_started(cx)) else { return };
        service.update(cx, |s, cx| s.library_loaded(lib, cx));
    }
}
