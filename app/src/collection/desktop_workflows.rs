//! An extension can offer its own library dialogs. Only direct desktop
//! interactions enter this dispatcher. Programmatic requests, file drops,
//! prefilled editors and the console keep the native path.
use std::sync::Arc;

use gpui_kit::*;
use heronite_ext::manifest::Manifest;
use heronite_package::desktop_action::DesktopAction as Action;
use serde_json::{json, Value};

use super::CollectionView;
use crate::services::extensions;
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

impl CollectionView {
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
        self.workflow_request = self.workflow_request.wrapping_add(1);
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
        let request = self.workflow_request;
        let task = service.update(cx, |s, cx| s.invoke_command(&ext, &command, json!({"action": id}), true, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            if handled(&result) {
                return;
            }
            if let Err(reason) = result {
                log::warn!("extension {ext} could not handle {id}: {reason}");
            }
            this.update_in(cx, |this, window, cx| {
                if request == this.workflow_request
                    && page == this.page
                    && !crate::console::active()
                    && !this.modal_open(cx)
                    && !this.palette_open()
                {
                    let _ = this.run_desktop_action(action, window, cx);
                }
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

    use super::{handled, provider};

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
