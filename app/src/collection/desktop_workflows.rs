//! An extension can offer its own library dialogs. Only direct desktop
//! interactions enter this dispatcher. Programmatic requests, file drops,
//! prefilled editors and the console keep the native path.
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use heronite_ext::manifest::Manifest;
use heronite_package::desktop_action::DesktopAction as Action;
use serde_json::{json, Value};

use super::CollectionView;
use crate::pages::Page;
use crate::services::extensions::{self, DesktopRequest};
use crate::ui::hui::{self, contribution_slot, Contribution};

/// Resolve on the click, with the same stable conflict rule as page
/// replacements. An extension can be removed while a menu stays open.
fn provider(manifests: &[Arc<Manifest>], id: &str, hidden: impl Fn(&str, &str) -> bool) -> Option<(String, String)> {
    manifests
        .iter()
        .filter_map(|m| {
            let cmd = m.contributes.commands.iter().find(|cmd| cmd.replaces.as_deref() == Some(id))?;
            let (slot, item) = contribution_slot(Contribution::Workflow, &m.id, id);
            (!hidden(slot, &item)).then_some((&m.id, &cmd.id))
        })
        .min()
        .map(|(ext, cmd)| (ext.clone(), cmd.clone()))
}

/// The command explicitly claims the action. A missing export, error,
/// timeout, or ordinary null command return must leave the original usable.
fn handled(response: &Result<Value, String>) -> bool {
    matches!(response, Ok(v) if v.get("handled").and_then(Value::as_bool) == Some(true))
}

/// A repeated shortcut joins the pending action. Only the most recent
/// distinct request can open a fallback dialog once the extension answers.
#[derive(Default)]
pub(super) struct Pending {
    serial: u64,
    requests: HashMap<&'static str, u64>,
    waiting: Option<(Page, SharedString)>,
}

impl Pending {
    fn begin(&mut self, id: &'static str) -> Option<u64> {
        if self.requests.contains_key(id) {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        self.waiting = None;
        self.requests.insert(id, self.serial);
        Some(self.serial)
    }

    fn current(&self, id: &str, request: u64) -> bool {
        self.serial == request && self.requests.get(id) == Some(&request)
    }

    fn finish(&mut self, id: &str, request: u64, result: &Result<Value, String>) -> bool {
        if self.requests.get(id) != Some(&request) {
            return false;
        }
        self.requests.remove(id);
        if self.serial != request {
            return false;
        }
        self.waiting = None;
        !handled(result)
    }
}

impl CollectionView {
    /// Never replace an existing notification, especially one offering Undo.
    pub(super) fn workflow_notice(&self, cx: &App) -> Option<(SharedString, bool)> {
        let (page, text) = self.workflows.waiting.as_ref()?;
        (*page == self.page && !crate::console::active() && !self.modal_open(cx) && !self.palette_open()).then(|| (text.clone(), false))
    }

    pub(super) fn open_add_game(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.try_workflow(Action::AddGame, window, cx) {
            self.native_add_game(window, cx);
        }
    }

    pub(super) fn open_scan_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.try_workflow(Action::ScanFolder, window, cx) {
            self.native_scan_folder(window, cx);
        }
    }

    pub(super) fn open_manage_categories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.try_workflow(Action::Categories, window, cx) {
            self.native_categories(window, cx);
        }
    }

    pub(super) fn open_manage_statuses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.try_workflow(Action::Statuses, window, cx) {
            self.native_statuses(window, cx);
        }
    }

    pub(super) fn try_workflow(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if crate::console::active() || self.modal_open(cx) || self.palette_open() {
            return false;
        }
        let Some((id, _)) = action.workflow() else {
            return false;
        };
        let Some((ext, command)) = provider(&hui::cached_manifests(), id, hui::slots::is_hidden) else {
            return false;
        };
        let Some(service) = extensions::extensions_started(cx) else {
            return false;
        };
        self.open_menu = None;
        self.context_menu = None;
        let page = self.page;
        let Some(request) = self.workflows.begin(id) else {
            cx.notify();
            return true;
        };
        let task = service.update(cx, |s, cx| s.invoke_command(&ext, &command, json!({"action": id}), true, cx));
        let name = hui::ext_display_name(&ext);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(650)).await;
            this.update(cx, |this, cx| {
                if this.workflows.current(id, request) {
                    let text = format!("{} · {}", name, heronite_i18n::tr!("Waiting…"));
                    this.workflows.waiting = Some((page, text.into()));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            if let Err(reason) = &result {
                log::warn!("extension {ext} could not handle {id}: {reason}");
            }
            this.update_in(cx, |this, window, cx| {
                if this.workflows.finish(id, request, &result) && page == this.page {
                    let _ = this.desktop_request(None, DesktopRequest::Run(action), window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use heronite_ext::manifest::Manifest;
    use serde_json::{json, Value};

    use super::{handled, provider, Pending};

    #[test]
    fn repeated_shortcuts_keep_one_request_and_one_fallback() {
        let mut pending = Pending::default();
        for result in [Ok(json!({"handled":false})), Err("timeout".into())] {
            let first = pending.begin("library.add").unwrap();
            assert!(pending.begin("library.add").is_none());
            assert!(pending.current("library.add", first));
            assert!(pending.finish("library.add", first, &result));
            assert!(!pending.current("library.add", first));
            assert!(!pending.finish("library.add", first, &result));
        }
    }

    #[test]
    fn a_late_or_handled_workflow_never_opens_a_second_dialog() {
        let mut pending = Pending::default();
        let first = pending.begin("library.add").unwrap();
        let second = pending.begin("library.fields").unwrap();
        assert!(!pending.finish("library.add", first, &Ok(Value::Null)));
        assert!(pending.current("library.fields", second));
        assert!(!pending.finish("library.fields", second, &Ok(json!({"handled":true}))));
        assert!(pending.begin("library.fields").is_some());
    }

    fn extension(id: &str, action: &str) -> Arc<Manifest> {
        let manifest = format!(
            r#"
            api = 1
            id = "{id}"
            name = "Demo"
            author = "T"
            version = "1.0.0"
            main = "main.js"
            [[contributes.commands]]
            id = "wizard"
            label = "Import"
            replaces = "{action}"
        "#
        );
        Arc::new(heronite_ext::manifest::parse(&manifest).unwrap())
    }

    #[test]
    fn the_same_provider_wins_in_any_order_and_a_switch_restores_the_native_action() {
        let id = "library.add";
        let a = extension("abc", id);
        let b = extension("xyz", id);
        for both in [[a.clone(), b.clone()], [b, a]] {
            assert_eq!(provider(&both, id, |_, _| false), Some(("abc".into(), "wizard".into())));
            assert_eq!(
                provider(&both, id, |slot, item| slot == "library.actions" && item == "ext:abc.library.add"),
                Some(("xyz".into(), "wizard".into()))
            );
            assert!(provider(&both, id, |_, _| true).is_none());
            assert!(provider(&both, "library.categories", |_, _| false).is_none());
        }
        assert!(provider(&[], id, |_, _| false).is_none());
    }

    #[test]
    fn the_host_keeps_the_action_unless_explicitly_handled() {
        assert!(handled(&Ok(json!({"handled":true}))));
        for response in [Err("disabled".into()), Ok(Value::Null), Ok(json!({"handled":false})), Ok(json!({"handled":"yes"}))] {
            assert!(!handled(&response));
        }
    }
}
