use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::*;
use heronite_ext::library_host::{PermissionRequest, Question, QuestionAnswer, WebLoginRequest};
use heronite_i18n::tr;
use serde_json::Value;

use super::CollectionView;
use crate::console::ext_surface::ExtSurfaceView;
use crate::dialogs::extensions_manager::{ExtQuestionDialog, PermissionPromptDialog};
use crate::services::extensions::{self, ActiveSurfaceId, ExtAppAction, ExtensionsEvent, Reply};
use crate::ui::hui::effects::{spawn_web_login, WebLoginOutcome};
use crate::ui::hui::{ext_display_name, sync_ext_cache, GameFieldAction, HuiSurfaceView, OnGameField};

/// How long the toast that says the extensions are off after a failed start stays.
const EXTENSIONS_OFF_TOAST: Duration = Duration::from_secs(15);
/// How long an extension's toast with a button stays.
const ACTION_TOAST: Duration = Duration::from_secs(10);

impl CollectionView {
    pub(super) fn init_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let service = extensions::extensions_service(cx);
        {
            let read = service.read(cx);
            sync_ext_cache(read.snapshot(), read.installed());
        }
        // The initial debug route can name a page registered asynchronously.
        let mut pending = crate::env::value("HERONITE_DEBUG_PAGE").filter(|route| route.starts_with("ext:"));
        if !service.read(cx).loading() {
            if let Some(page) = pending.take().and_then(|s| crate::pages::Page::from_debug(&s)) {
                self.navigate(page, window, cx);
            }
        }
        cx.subscribe_in(&service, window, move |this, svc, ev: &ExtensionsEvent, window, cx| match ev {
            ExtensionsEvent::Changed => {
                let (proposal, snap, installed) = {
                    let read = svc.read(cx);
                    (read.grid_proposal().map(|(_, p)| *p).unwrap_or_default(), read.snapshot(), read.installed().to_vec())
                };
                sync_ext_cache(snap, &installed);
                this.pages.refresh_extension_stores();
                if matches!(this.page, crate::pages::Page::Ext(p) if p.is_store() && !p.available()) {
                    this.navigate(this.pages.stores_page(), window, cx);
                }
                if !svc.read(cx).loading() {
                    if let Some(page) = pending.take().and_then(|s| crate::pages::Page::from_debug(&s)) {
                        this.navigate(page, window, cx);
                    }
                }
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
            ExtAppAction::Desktop { ext_id, request, reply } => reply.send(self.desktop_request(Some(&ext_id), request, window, cx)),
            ExtAppAction::OpenMetadataEditor(key) => self.open_metadata_for(&key, window, cx),
            ExtAppAction::OpenCovers(key) => self.open_covers_for(&key, window, cx),
            ExtAppAction::OpenGameSettings { key, .. } => {
                self.select(key.into(), false);
                self.open_game_settings(window, cx);
            }
            // The idle fill's next pass looks the game up (with the others that have none).
            ExtAppAction::FetchMetadata(_) => self.fill_metadata_now(cx),
            ExtAppAction::Navigate(route) => match route.strip_prefix("game:") {
                Some(key) => self.open_game_for_ext(key, window, cx),
                None => match crate::pages::Page::from_debug(&route) {
                    Some(page) => self.navigate(page, window, cx),
                    None => log::info!("an extension asked for the unknown page {route:?}"),
                },
            },
            ExtAppAction::Notify { ext_id, title, body, error, action, .. } => {
                let text = match title.filter(|t| !t.is_empty()) {
                    Some(t) => format!("{t}: {body}"),
                    None => body,
                };
                match action {
                    Some(action) => {
                        self.show_toast_for(text, error, ACTION_TOAST, cx);
                        self.toast_action = Some(super::ToastAction::ExtCommand {
                            ext_id,
                            label: action.label,
                            command: action.command,
                            args: action.args,
                        });
                    }
                    None => self.show_toast(text, error, cx),
                }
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
            ExtAppAction::Install { ext_id, key, reply } => reply.send(self.install_for_ext(&ext_id, &key, window, cx)),
            ExtAppAction::Uninstall { key, reply, .. } => reply.send(self.uninstall_for_ext(&key, window, cx)),
            ExtAppAction::RemoveGame { key, reply, .. } => reply.send(self.remove_for_ext(&key, cx)),
            // The library read again next shows it.
            ExtAppAction::FollowViews(follow) => {
                if follow.apply(&mut self.ui) {
                    self.save_ui();
                }
            }
            ExtAppAction::ReloadLibrary => self.reload(cx),
            ExtAppAction::BootMomentEnded => self.end_boot_cover(cx),
            ExtAppAction::OpenSurface(surface_id) => self.open_ext_surface(surface_id, window, cx),
            ExtAppAction::CloseSurface(surface_id) => self.close_ext_surface(surface_id, cx),
            ExtAppAction::RequestWebLogin { ext_id, spec } => self.start_ext_web_login(ext_id, spec, cx),
            ExtAppAction::RequestPermission { ext_id, req, reply } => self.ask_ext_permission(&ext_id, req, reply, window, cx),
            ExtAppAction::AskUser { ext_id, question, reply } => self.ask_ext_question(&ext_id, question, reply, window, cx),
            // The service answers these itself.
            ExtAppAction::OpenSurfaceFor { .. }
            | ExtAppAction::Copy { .. }
            | ExtAppAction::PickPath { .. }
            | ExtAppAction::SaveAs { .. }
            | ExtAppAction::AchievementsChanged(_)
            | ExtAppAction::AchievementsUnlocked { .. }
            | ExtAppAction::PauseDownloads { .. }
            | ExtAppAction::ResumeDownloads { .. } => {}
        }
        cx.notify();
    }

    /// `game:<key>`: the game's page, as a click on its cover shows it (the
    /// Collection with the game selected and its drawer open), or console
    /// mode's game page while console mode is on.
    fn open_game_for_ext(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.lib.as_ref().is_some_and(|l| l.get(key).is_some()) {
            // Hidden while "Show hidden games" is off, or gone since.
            log::info!("an extension asked for the game {key:?}, which the Collection does not show");
            return;
        }
        if crate::console::active() {
            self.open_game_page(key.to_owned().into());
            return;
        }
        self.show_game(key, window, cx);
        self.grid.drawer_closed = false;
    }

    fn ask_ext_permission(&mut self, ext_id: &str, req: PermissionRequest, reply: Reply<bool>, window: &Window, cx: &mut Context<Self>) {
        let prompt = cx.new(|cx| PermissionPromptDialog::new(ext_id, req, reply, cx));
        self.open_over(prompt, window, cx);
    }

    fn ask_ext_question(
        &mut self,
        ext_id: &str,
        question: Question,
        reply: Reply<Result<QuestionAnswer, String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = cx.new(|cx| ExtQuestionDialog::new(ext_id, question, reply, window, cx));
        self.open_over(dialog, window, cx);
    }

    /// Opens `prompt` (a question for the user) over the dialog that is open, which comes back once it closes.
    fn open_over<V>(&mut self, prompt: Entity<V>, window: &Window, cx: &mut Context<Self>)
    where
        V: Render + EventEmitter<crate::dialogs::DialogEvent>,
    {
        // A prompt can open its own keyboard over a page or another dialog's editor.
        let editing = crate::console::active() && crate::console::input::text_entry_focused(&window.context_stack(), self.dialog.is_some());
        let focus = window.focused(cx).filter(|_| editing).map(|f| f.downgrade());
        let behind = (self.dialog.take(), self.dialog_sub.take(), self.dialog_hook.take());
        self.open_dialog(prompt.clone(), cx);
        let mut behind = Some(behind).filter(|(dialog, ..)| dialog.is_some());
        cx.observe_release_in(&prompt, window, move |this, _, window, cx| {
            // Closed (answered, Esc or X): what was open before comes back,
            // unless something else was opened meanwhile.
            if this.dialog.is_some() {
                return;
            }
            if let Some((dialog, sub, hook)) = behind.take() {
                (this.dialog, this.dialog_sub, this.dialog_hook) = (dialog, sub, hook);
                cx.notify();
            }
            if let Some(focus) = focus.as_ref().and_then(WeakFocusHandle::upgrade) {
                window.focus(&focus, cx);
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

    /// Only the extension currently handling its own dialog can hand off
    /// to a native action. A permission prompt, another extension or a
    /// system dialog always stays in front.
    pub(super) fn release_desktop_dialog(&mut self, owner: &str, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.dialog.clone().and_then(|view| view.downcast::<HuiSurfaceView>().ok()) else {
            return false;
        };
        let id = view.read(cx).surface_id();
        let Some(service) = extensions::extensions_started(cx) else { return false };
        if !service.read(cx).surface(id).is_some_and(|s| s.can_handoff(owner)) {
            return false;
        }
        self.close_ext_surface(id, cx);
        service.update(cx, |s, cx| s.close_surface(id, cx));
        true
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

    /// Runs a command of an extension as something the user did, with the
    /// game selected in the Collection (its palette entry, its shortcut).
    pub(super) fn run_ext_command_for_user(&mut self, ext_id: String, command: String, cx: &mut Context<Self>) {
        let args = self.selected.as_deref().map(|k| serde_json::json!({ "gameKey": k })).unwrap_or(serde_json::Value::Null);
        self.invoke_ext_command(ext_id, command, args, cx);
    }

    /// Both native sections use the game shown by Focus or the drawer, even
    /// when the library has a multi-selection or a different copy to play.
    pub(super) fn on_game_field(&self, cx: &mut Context<Self>) -> OnGameField {
        use crate::ui::hidden_parts;
        use heronite_ext::manifest::GameFieldTarget;

        Rc::new(cx.listener(|this, action: &GameFieldAction, _, cx| {
            if !this.list_free() || (this.ui.mode.uses_drawer() && !this.drawer_open()) {
                return;
            }
            let shown = match action.target {
                GameFieldTarget::QuickFacts => !hidden_parts::hidden(heronite_package::ui_parts::UiPart::QuickFacts),
                GameFieldTarget::Details => {
                    hidden_parts::sections(crate::theme::appearance().sections).shown(heronite_data::appearance::Section::Details)
                }
            };
            let displayed = this.focus.as_ref().map(|vm| vm.key.as_ref());
            let Some(service) = extensions::extensions_started(cx) else { return };
            if shown && action.is_current(displayed, service.read(cx)) {
                this.invoke_ext_command(action.ext_id.clone(), action.command.clone(), action.args(), cx);
            }
        }))
    }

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

    pub(super) fn ext_library_loaded(&mut self, cx: &mut Context<Self>) {
        let (Some(lib), Some(service)) = (self.lib.clone(), extensions::extensions_started(cx)) else { return };
        service.update(cx, |s, cx| s.library_loaded(lib, cx));
    }
}
