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

struct Request {
    page: Page,
    waiting: Option<SharedString>,
}

/// A repeated shortcut joins the pending action and makes it current
/// again. Only the last action the user asked for can open a fallback.
#[derive(Default)]
pub(super) struct Pending {
    latest: Option<&'static str>,
    requests: HashMap<&'static str, Request>,
}

impl Pending {
    fn begin(&mut self, id: &'static str, page: Page) -> bool {
        self.latest = Some(id);
        if let Some(active) = self.requests.get_mut(id) {
            active.page = page;
            return false;
        }
        self.requests.insert(id, Request { page, waiting: None });
        true
    }

    fn waiting(&self) -> Option<(Page, &SharedString)> {
        let request = self.requests.get(self.latest?)?;
        Some((request.page, request.waiting.as_ref()?))
    }

    fn finish(&mut self, id: &str, result: &Result<Value, String>) -> Option<Page> {
        let request = self.requests.remove(id)?;
        if self.latest != Some(id) {
            return None;
        }
        self.latest = None;
        (!handled(result)).then_some(request.page)
    }
}

impl CollectionView {
    /// Never replace an existing notification, especially one offering Undo.
    pub(super) fn workflow_notice(&self, cx: &App) -> Option<(SharedString, bool)> {
        let (page, text) = self.workflows.waiting()?;
        (page == self.page && !crate::console::active() && !self.modal_open(cx) && !self.palette_open()).then(|| (text.clone(), false))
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
        if !self.workflows.begin(id, self.page) {
            cx.notify();
            return true;
        }
        let task = service.update(cx, |s, cx| s.invoke_command(&ext, &command, json!({"action": id}), true, cx));
        let name = hui::ext_display_name(&ext);
        // Keep the timer tied to this invocation. Finishing early drops
        // it, so an old timer cannot mark a new command as slow.
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(650)).await;
            this.update(cx, |this, cx| {
                if let Some(request) = this.workflows.requests.get_mut(id) {
                    let text = format!("{} · {}", name, heronite_i18n::tr!("Waiting…"));
                    request.waiting = Some(text.into());
                    cx.notify();
                }
            })
            .ok();
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            drop(timer);
            if let Err(reason) = &result {
                log::warn!("extension {ext} could not handle {id}: {reason}");
            }
            this.update_in(cx, |this, window, cx| {
                if this.workflows.finish(id, &result) == Some(this.page) {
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

    use super::{handled, provider, Page, Pending};

    #[test]
    fn repeated_shortcuts_keep_one_request_and_one_fallback() {
        let mut pending = Pending::default();
        for result in [Ok(json!({"handled":false})), Err("timeout".into())] {
            assert!(pending.begin("library.add", Page::Collection));
            assert!(!pending.begin("library.add", Page::Collection));
            assert_eq!(pending.finish("library.add", &result), Some(Page::Collection));
            assert_eq!(pending.finish("library.add", &result), None);
        }
    }

    #[test]
    fn a_late_or_handled_workflow_never_opens_a_second_dialog() {
        let mut pending = Pending::default();
        assert!(pending.begin("library.add", Page::Collection));
        assert!(pending.begin("library.fields", Page::Collection));
        assert_eq!(pending.finish("library.add", &Ok(Value::Null)), None);
        assert_eq!(pending.finish("library.fields", &Ok(json!({"handled":true}))), None);
        assert!(pending.begin("library.fields", Page::Collection));
    }

    #[test]
    fn rejoining_an_older_request_restores_its_notice_and_fallback_on_the_latest_page() {
        for earlier_finishes_first in [true, false] {
            let mut pending = Pending::default();
            let (add, categories) = ("library.add", "library.categories");
            assert!(pending.begin(add, Page::Collection));
            assert!(pending.begin(categories, Page::Collection));
            pending.requests.get_mut(add).unwrap().waiting = Some("slow".into());
            assert!(pending.waiting().is_none());
            assert!(!pending.begin(add, Page::Downloads));
            assert_eq!(pending.waiting(), Some((Page::Downloads, &"slow".into())));
            if !earlier_finishes_first {
                assert_eq!(pending.finish(categories, &Ok(Value::Null)), None);
            }
            assert_eq!(pending.finish(add, &Err("timeout".into())), Some(Page::Downloads));
            assert!(pending.waiting().is_none());
            if earlier_finishes_first {
                assert_eq!(pending.finish(categories, &Ok(Value::Null)), None);
            }
        }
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
