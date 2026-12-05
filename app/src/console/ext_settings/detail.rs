//! One extension's page in the console: its settings (one tab per page of
//! its schema), the permissions it was granted (with Revoke) and its
//! activity (status, errors, Re-enable after the circuit breaker).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::permissions::{merged, GrantEntry, ItemKind};
use heronite_ext::schema::{FieldKind, WellKnownFolder};
use heronite_ext::supervisor::{ExtStatus, InvokeOptions};
use heronite_ext::RiskLevel;
use heronite_i18n::{tr, trn};
use serde_json::{json, Value};

use super::catalog::Catalog;
use super::fields::{self, https_host, Bind, Draft};
use super::rules::validate_all;
use super::ExtensionsConsole;
use crate::console::browser::PickKind;
use crate::console::layers::{open_browser, open_osk, open_sheet};
use crate::console::list::{ListNav, Outcome, Row, RowStyle, Value as RowValue};
use crate::console::{hint, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::pages::settings::extensions::{area_icon, combined_note_text};
use crate::services::extensions::{InstalledExtSummary, SettingsView};
use crate::ui::open_external;

/// A tab of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DTab {
    /// The settings (a page of the schema, or all when it has none).
    Settings(Option<String>, String),
    Permissions,
    Activity,
}

pub(super) enum Load {
    Loading,
    Failed(String),
    Ready(Box<Draft>),
}

pub(super) struct Detail {
    pub ext_id: String,
    pub tabs: Vec<DTab>,
    pub tab: usize,
    pub nav: ListNav,
    pub load: Load,
    /// Saving, resetting.
    pub busy: bool,
    /// The action of the button whose command runs.
    pub running: Option<String>,
    pub feedback: Option<(bool, String)>,
}

impl Detail {
    pub(super) fn new(ext_id: String) -> Self {
        let mut nav = ListNav::default();
        nav.set_style(RowStyle::Card);
        Self {
            ext_id,
            tabs: vec![DTab::Settings(None, tr!("Settings").to_owned()), DTab::Permissions, DTab::Activity],
            tab: 0,
            nav,
            load: Load::Loading,
            busy: false,
            running: None,
            feedback: None,
        }
    }

    pub(super) fn tab_names(&self) -> Vec<SharedString> {
        self.tabs
            .iter()
            .map(|t| match t {
                DTab::Settings(_, label) => SharedString::from(label.clone()),
                DTab::Permissions => tr!("Permissions").into(),
                DTab::Activity => tr!("Activity").into(),
            })
            .collect()
    }

    pub(super) fn dirty(&self) -> bool {
        matches!(&self.load, Load::Ready(d) if d.dirty)
    }

    fn draft(&mut self) -> Option<&mut Draft> {
        match &mut self.load {
            Load::Ready(d) => Some(d),
            _ => None,
        }
    }
}

/// What a row of the page does besides editing a field.
#[derive(Clone, Debug)]
pub(super) enum Act {
    Field(Bind),
    Save,
    Reset,
    Enable,
    Reenable,
    Revoke(String),
    Undo,
}

pub(super) struct Page {
    pub rows: Vec<Row>,
    pub acts: HashMap<String, Act>,
}

fn message_row(id: &str, text: impl Into<SharedString>) -> Row {
    Row::info(id.to_owned(), text, "")
}

fn status_text(s: &ExtStatus) -> SharedString {
    match s {
        ExtStatus::Idle => tr!("Idle").into(),
        ExtStatus::Starting => tr!("Starting").into(),
        ExtStatus::Running => tr!("Running").into(),
        ExtStatus::Backoff { .. } => tr!("Retrying").into(),
        ExtStatus::Stopped { .. } => tr!("Stopped after errors").into(),
    }
}

fn time_text(at: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = at.into();
    dt.format("%Y-%m-%d %H:%M:%S").to_string()
}

impl Detail {
    /// The rows of the tab shown.
    pub(super) fn page(
        &self,
        ext: Option<&InstalledExtSummary>,
        grants: &[GrantEntry],
        undo: usize,
        snapshot: &heronite_ext::ExtSnapshot,
    ) -> Page {
        let mut page = Page { rows: Vec::new(), acts: HashMap::new() };
        let Some(ext) = ext else {
            page.rows.push(message_row("gone", tr!("This extension is not installed.")));
            return page;
        };
        match self.tabs.get(self.tab).unwrap_or(&DTab::Activity) {
            DTab::Settings(p, _) => self.settings_rows(&mut page, ext, p.as_deref(), grants, snapshot),
            DTab::Permissions => permission_rows(&mut page, ext, grants),
            DTab::Activity => self.activity_rows(&mut page, ext, undo),
        }
        page
    }

    fn settings_rows(
        &self,
        page: &mut Page,
        ext: &InstalledExtSummary,
        which: Option<&str>,
        grants: &[GrantEntry],
        snapshot: &heronite_ext::ExtSnapshot,
    ) {
        if ext.error.is_some() {
            page.rows.push(message_row("unavailable", tr!("Settings are unavailable while this extension cannot be loaded.")));
            return;
        }
        if !ext.enabled() {
            page.rows.push(message_row("off", tr!("Enable this extension to view and edit its configuration.")));
            page.rows.push(Row::action("enable", tr!("Enable extension")).icon(Icon::Check));
            page.acts.insert("enable".into(), Act::Enable);
            return;
        }
        match &self.load {
            Load::Loading => page.rows.push(message_row("loading", tr!("Loading extension settings\u{2026}"))),
            Load::Failed(err) => page.rows.push(message_row("failed", err.clone()).danger()),
            Load::Ready(draft) if draft.schema.is_empty() => {
                page.rows.push(message_row("empty", tr!("This extension has no configurable settings.")));
            }
            Load::Ready(draft) => {
                let built = fields::build(draft, which, snapshot, grants, self.running.as_deref());
                page.rows.extend(built.rows);
                page.acts.extend(built.binds.into_iter().map(|(k, b)| (k, Act::Field(b))));
                if draft.schema.fields.iter().any(|f| f.kind.has_value()) {
                    page.rows.push(Row::header(tr!("Save")));
                    if let Some((error, text)) = &self.feedback {
                        let row = message_row("feedback", text.clone()).icon(if *error { Icon::Warning } else { Icon::Check });
                        page.rows.push(if *error { row.danger() } else { row });
                    }
                    let save = if self.busy { tr!("Saving\u{2026}") } else { tr!("Save changes") };
                    page.rows.push(Row::action("save", save).icon(Icon::Save).enabled(draft.dirty && !self.busy));
                    page.rows.push(Row::action("reset", tr!("Reset to defaults")).icon(Icon::Undo).danger().enabled(!self.busy));
                    page.acts.insert("save".into(), Act::Save);
                    page.acts.insert("reset".into(), Act::Reset);
                }
            }
        }
    }

    fn activity_rows(&self, page: &mut Page, ext: &InstalledExtSummary, undo: usize) {
        if let Some(reason) = ext.stopped() {
            page.rows.push(
                message_row("stopped", tr!("Stopped automatically after repeated errors"))
                    .icon(Icon::Warning)
                    .desc(reason.to_owned())
                    .danger(),
            );
            page.rows.push(Row::action("reenable", tr!("Re-enable")).icon(Icon::Refresh));
            page.acts.insert("reenable".into(), Act::Reenable);
        } else if let Some(err) = &ext.error {
            page.rows.push(message_row("error", tr!("Could not be loaded")).icon(Icon::Warning).desc(err.clone()).danger());
        }
        page.rows.push(Row::header(tr!("Activity")));
        page.rows.push(Row::info("status", tr!("Process status"), status_text(&ext.status)));
        match &ext.stats {
            Some(stats) => {
                let last = stats.last_run.map_or_else(|| tr!("Never").to_owned(), time_text);
                page.rows.push(Row::info("last", tr!("Last run"), last));
                let counts = tr!(
                    "{inv} invocations \u{b7} {ev} events \u{b7} {sp} starts",
                    inv = stats.invocations,
                    ev = stats.events,
                    sp = stats.spawns
                );
                page.rows.push(Row::info("counts", tr!("Session activity"), counts));
                for (host, n) in &stats.requests_by_host {
                    page.rows.push(Row::info(format!("host:{host}"), host.clone(), trn!(*n as usize, "{n} request", "{n} requests")));
                }
                if !stats.errors.is_empty() {
                    page.rows.push(Row::header(tr!("Recent errors")));
                    for (i, e) in stats.errors.iter().rev().take(5).enumerate() {
                        page.rows.push(Row::info(format!("err:{i}"), e.message.clone(), time_text(e.at)).danger());
                    }
                }
            }
            None => page.rows.push(message_row("idle", tr!("This extension has not run in this session yet."))),
        }
        if undo > 0 {
            page.rows.push(Row::header(tr!("Undo history")));
            page.rows.push(
                Row::action("undo", tr!("Undo last batch"))
                    .icon(Icon::Undo)
                    .desc(tr!("Restores every game field modified by the most recent batch.")),
            );
            page.acts.insert("undo".into(), Act::Undo);
        }
    }
}

fn permission_rows(page: &mut Page, ext: &InstalledExtSummary, grants: &[GrantEntry]) {
    let items = merged(&ext.permissions_summary);
    let perms: Vec<_> = items.iter().filter(|i| i.item.kind == ItemKind::Permission).collect();
    // What deserves a look first, on its own (only sensitive access).
    let note = ext.manifest.as_deref().and_then(heronite_ext::permissions::combined_note).map(|_| combined_note_text());
    let sensitive: Vec<_> = perms.iter().filter(|p| p.item.level == RiskLevel::High).collect();
    if !sensitive.is_empty() || note.is_some() {
        page.rows.push(Row::header(tr!("Worth a look")));
        for p in &sensitive {
            page.rows.push(Row::info(format!("look:{}", p.item.key), p.item.title.clone(), "").icon(Icon::InfoOutlined));
        }
        if let Some(n) = note {
            page.rows.push(message_row("look:combined", n));
        }
    }
    page.rows.push(Row::header(tr!("What it can access")));
    if perms.is_empty() {
        page.rows.push(message_row("noperms", tr!("Nothing beyond its own settings and storage.")));
    }
    for p in perms {
        let desc = [
            Some(p.item.detail.clone()).filter(|d| !d.is_empty()),
            (!p.purposes.is_empty()).then(|| tr!("For: {purposes}", purposes = p.purposes.join(" \u{b7} ")).to_owned()),
        ];
        let desc = desc.into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ");
        let value = match (p.item.level == RiskLevel::High, p.item.optional) {
            (true, _) => tr!("Sensitive").to_owned(),
            (false, true) => tr!("Asked when used").to_owned(),
            (false, false) => String::new(),
        };
        page.rows.push(Row::info(format!("perm:{}", p.item.key), p.item.title.clone(), value).icon(area_icon(p.area)).desc(desc));
    }
    page.rows.push(Row::header(tr!("Active runtime grants")));
    if grants.is_empty() {
        page.rows
            .push(message_row("nogrants", tr!("No folders, files, local addresses, or hosts have been granted to this extension yet.")));
    }
    for g in grants {
        let ic = if g.id.starts_with("handle:") {
            Icon::Folder
        } else if g.id.starts_with("origin:") || g.id.starts_with("host:") {
            Icon::Link
        } else {
            Icon::Lock
        };
        let id = format!("grant:{}", g.id);
        page.rows.push(Row::action(id.clone(), g.title.clone()).icon(ic).desc(g.detail.clone()).verb(tr!("Revoke")));
        page.acts.insert(id, Act::Revoke(g.id.clone()));
    }
}

impl ExtensionsConsole {
    /// The extension `id`'s page, its settings loading.
    pub(super) fn open_detail(&mut self, id: String, cx: &mut Context<Self>) {
        self.detail = Some(Detail::new(id.clone()));
        self.load_detail(id, cx);
        cx.notify();
    }

    /// Reads the settings and the app's lists off the UI thread.
    pub(super) fn load_detail(&mut self, id: String, cx: &mut Context<Self>) {
        let enabled = self.svc.read(cx).installed_ext(&id).is_some_and(|e| e.enabled() && e.error.is_none());
        let Some(detail) = self.detail.as_mut().filter(|d| d.ext_id == id) else { return };
        if !enabled {
            detail.load = Load::Failed(tr!("Enable this extension to view and edit its configuration.").to_owned());
            return;
        }
        detail.load = Load::Loading;
        let task = self.svc.update(cx, |s, cx| s.load_settings(&id, cx));
        let paths = self.svc.read(cx).data_paths().clone();
        cx.spawn(async move |this, cx| {
            let catalog = cx.background_spawn(async move { Catalog::load(&paths) }).await;
            let res = task.await;
            this.update(cx, |this, cx| this.loaded(&id, res, catalog, cx)).ok();
        })
        .detach();
    }

    fn loaded(&mut self, id: &str, res: Result<SettingsView, String>, catalog: Catalog, cx: &mut Context<Self>) {
        let grants = self.svc.read(cx).grants(id);
        let Some(detail) = self.detail.as_mut().filter(|d| d.ext_id == id) else { return };
        match res {
            Err(err) => detail.load = Load::Failed(err),
            Ok(view) => {
                let pages = fields::page_ids(&view.schema);
                if !pages.is_empty() {
                    let keep = detail.tabs.iter().filter(|t| !matches!(t, DTab::Settings(..))).cloned();
                    detail.tabs = pages.into_iter().map(|(p, label)| DTab::Settings(Some(p), label)).chain(keep).collect();
                    detail.tab = detail.tab.min(detail.tabs.len() - 1);
                }
                // A host the user allowed before stays allowed.
                let url_ok: BTreeSet<String> = view
                    .schema
                    .fields
                    .iter()
                    .filter(|f| matches!(f.kind, FieldKind::Url { grants_host: true }))
                    .filter(|f| {
                        let host = view.values.get(&f.key).and_then(Value::as_str).and_then(https_host);
                        host.is_some_and(|h| grants.iter().any(|g| g.id == format!("host:{h}")))
                    })
                    .map(|f| f.key.clone())
                    .collect();
                detail.load = Load::Ready(Box::new(Draft {
                    ext_id: id.to_owned(),
                    schema: view.schema,
                    values: view.values,
                    secrets_set: view.secrets_set,
                    secret_edits: BTreeMap::new(),
                    errors: BTreeMap::new(),
                    url_ok,
                    catalog,
                    dirty: false,
                }));
            }
        }
        cx.notify();
    }

    /// What a press on the row `id` of the page does.
    pub(super) fn detail_activate(&mut self, page: &Page, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(act) = page.acts.get(id).cloned() else { return };
        let ext_id = match &self.detail {
            Some(d) => d.ext_id.clone(),
            None => return,
        };
        match act {
            Act::Save => self.save_detail(cx),
            Act::Reset => {
                let rows =
                    vec![Row::action("yes", tr!("Reset")).danger().icon(Icon::Undo), Row::action("no", tr!("Cancel")).icon(Icon::Close)];
                open_sheet(&mut self.layer, tr!("Reset all settings and clear secrets?"), None, rows, window, cx, |this, pick, _, cx| {
                    if pick == "yes" {
                        this.reset_detail(cx);
                    }
                });
            }
            Act::Enable | Act::Reenable => {
                let task = self.svc.update(cx, |s, cx| s.set_enabled(&ext_id, true, cx));
                self.after(task, cx, move |this, cx| this.load_detail(ext_id.clone(), cx));
            }
            Act::Revoke(grant) => {
                let task = self.svc.update(cx, |s, cx| s.revoke_grant(&ext_id, &grant, cx));
                self.after(task, cx, |_, _| {});
            }
            Act::Undo => {
                let task = self.svc.update(cx, |s, cx| s.undo_last(&ext_id, cx));
                let notice = |r: Result<Option<heronite_ext::UndoEntry>, String>| match r {
                    Ok(Some(e)) => (false, tr!("Undid: {label}", label = e.label)),
                    Ok(None) => (false, tr!("Nothing to undo.").to_owned()),
                    Err(e) => (true, e),
                };
                cx.spawn(async move |this, cx| {
                    let n = notice(task.await);
                    this.update(cx, |this, cx| {
                        this.notice = Some(n);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            Act::Field(bind) => self.field_activate(bind, window, cx),
        }
    }

    /// Waits for `task`, shows its error, then `then`.
    fn after<T: 'static>(
        &mut self,
        task: Task<Result<T, String>>,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| {
                if let Err(e) = res {
                    this.notice = Some((true, e));
                }
                then(this, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn edit<R>(&mut self, f: impl FnOnce(&mut Draft) -> R) -> Option<R> {
        let draft = self.detail.as_mut()?.draft()?;
        draft.dirty = true;
        Some(f(draft))
    }

    fn set_value(&mut self, key: &str, value: Option<Value>) {
        let key = key.to_owned();
        self.edit(|d| {
            d.errors.remove(&key);
            match value {
                Some(v) => d.values.insert(key, v),
                None => d.values.remove(&key),
            };
        });
        if let Some(d) = self.detail.as_mut() {
            d.feedback = None;
        }
    }

    fn current_text(&self, key: &str) -> String {
        match self.detail.as_ref().map(|d| &d.load) {
            Some(Load::Ready(d)) => d.values.get(key).and_then(Value::as_str).unwrap_or("").to_owned(),
            _ => String::new(),
        }
    }

    fn field_activate(&mut self, bind: Bind, window: &mut Window, cx: &mut Context<Self>) {
        match bind {
            Bind::Text { key, label } => {
                let initial = self.current_text(&key);
                open_osk(&mut self.layer, &label, &initial, window, cx, move |this, text, _, _| this.set_value(&key, Some(json!(text))));
            }
            Bind::Secret { key, label } => {
                open_osk(&mut self.layer, &label, "", window, cx, move |this, text, _, _| {
                    if !text.is_empty() {
                        this.edit(|d| {
                            d.errors.remove(&key);
                            d.secret_edits.insert(key.clone(), Some(text))
                        });
                    }
                });
            }
            Bind::SecretClear { key } => {
                self.edit(|d| d.secret_edits.insert(key, None));
            }
            Bind::NumberText { key, label, spec } => {
                let initial = self.current_text_number(&key, &spec);
                open_osk(&mut self.layer, &label, &initial, window, cx, move |this, text, _, cx| match spec.parse(&text) {
                    Some(v) => this.set_value(&key, Some(spec.to_json(v))),
                    None => {
                        this.notice = Some((true, tr!("Enter a valid number.").to_owned()));
                        cx.notify();
                    }
                });
            }
            Bind::Path { key, pick, access, directory, filters, start } => {
                let kind = if directory {
                    PickKind::Folder
                } else {
                    PickKind::File(filters.iter().map(|f| f.trim_start_matches('.').to_ascii_lowercase()).collect())
                };
                let title = if directory { tr!("Choose a folder") } else { tr!("Choose a file") };
                // Only where the browser opens: nothing is granted until a folder is picked.
                let start = start.and_then(WellKnownFolder::resolve);
                open_browser(&mut self.layer, title, kind, start.as_deref(), window, cx, move |this, path, _, cx| {
                    this.grant_path(key.clone(), pick.clone(), access, path, cx);
                });
            }
            Bind::PathClear { key } => self.set_value(&key, None),
            Bind::Button { action, label, confirm } => match confirm {
                Some(prompt) => {
                    let rows = vec![Row::action("yes", label).icon(Icon::Check), Row::action("no", tr!("Cancel")).icon(Icon::Close)];
                    open_sheet(&mut self.layer, tr!("Are you sure?"), Some(prompt), rows, window, cx, move |this, pick, _, cx| {
                        if pick == "yes" {
                            this.run_action(action.clone(), cx);
                        }
                    });
                }
                None => self.run_action(action, cx),
            },
            Bind::Link(url) => open_external(&url),
            Bind::View(surface) => {
                let ext_id = self.detail.as_ref().map(|d| d.ext_id.clone()).unwrap_or_default();
                let res = self.svc.update(cx, |s, cx| s.open_surface(&ext_id, &surface, json!({}), cx));
                if let Err(e) = res {
                    self.notice = Some((true, e));
                }
            }
            // Switches, choices and numbers change with ◀ ▶ (A flips a switch too).
            Bind::Switch { .. } | Bind::Select { .. } | Bind::Multi { .. } | Bind::UrlGrant { .. } | Bind::Number { .. } => {}
        }
    }

    fn current_text_number(&self, key: &str, spec: &crate::console::number::NumSpec) -> String {
        match self.detail.as_ref().map(|d| &d.load) {
            Some(Load::Ready(d)) => d.values.get(key).and_then(Value::as_f64).map(|v| spec.format(v)).unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// ◀ ▶ (or A) on a switch, a choice or a number.
    pub(super) fn detail_changed(&mut self, page: &Page, id: &str, value: RowValue, cx: &mut Context<Self>) {
        let Some(Act::Field(bind)) = page.acts.get(id).cloned() else { return };
        match (bind, value) {
            (Bind::Switch { key }, RowValue::Toggle(on)) => self.set_value(&key, Some(json!(on))),
            (Bind::Select { key, values }, RowValue::Choice { index, .. }) => {
                let chosen = values.get(index).filter(|v| !v.is_empty()).map(|v| json!(v));
                self.set_value(&key, chosen);
            }
            (Bind::Number { key, spec }, value) => {
                if let Some(v) = spec.read(&value) {
                    self.set_value(&key, Some(spec.to_json(v)));
                }
            }
            (Bind::Multi { key, value }, RowValue::Toggle(on)) => {
                let mut list: Vec<String> = self.edit_list(&key);
                list.retain(|v| *v != value);
                if on {
                    list.push(value);
                }
                self.set_value(&key, Some(Value::Array(list.into_iter().map(Value::String).collect())));
            }
            (Bind::UrlGrant { key }, RowValue::Toggle(on)) => {
                self.edit(|d| {
                    d.errors.remove(&key);
                    if on {
                        d.url_ok.insert(key);
                    } else {
                        d.url_ok.remove(&key);
                    }
                });
            }
            _ => {}
        }
        cx.notify();
    }

    fn edit_list(&self, key: &str) -> Vec<String> {
        match self.detail.as_ref().map(|d| &d.load) {
            Some(Load::Ready(d)) => {
                d.values.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect()
            }
            _ => Vec::new(),
        }
    }

    fn grant_path(&mut self, key: String, pick: String, access: heronite_ext::manifest::FileAccess, path: PathBuf, cx: &mut Context<Self>) {
        let Some(ext_id) = self.detail.as_ref().map(|d| d.ext_id.clone()) else { return };
        let setting = key.clone();
        let task = self.svc.update(cx, |s, cx| s.grant_folder_or_file(&ext_id, &pick, path, Some(access), Some(setting), cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(granted) => this.set_value(&key, Some(json!(granted.handle.0))),
                    Err(e) => {
                        this.edit(|d| d.errors.insert(key, e));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs a button's command (its action, with a user gesture).
    fn run_action(&mut self, action: String, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_mut().filter(|d| d.running.is_none()) else { return };
        detail.running = Some(action.clone());
        detail.feedback = None;
        let ext_id = detail.ext_id.clone();
        let manager = self.svc.read(cx).manager().cloned();
        let task = self.svc.update(cx, |s, cx| s.invoke_command(&ext_id, &action, json!({}), true, cx));
        cx.spawn(async move |this, cx| {
            let mut res = task.await;
            // A button's action need not be a contributed command.
            if let (Err(msg), Some(manager)) = (&res, manager) {
                if msg.contains("has no command") {
                    let payload = json!({ "command": action, "args": {} });
                    let id = ext_id.clone();
                    res = cx
                        .background_spawn(async move {
                            manager.invoke_with_gesture(&id, "onCommand", payload, InvokeOptions::command()).map_err(|e| e.to_string())
                        })
                        .await;
                }
            }
            this.update(cx, |this, cx| {
                if let Some(d) = this.detail.as_mut() {
                    d.running = None;
                    d.feedback = Some(match res {
                        Ok(_) => (false, tr!("Action completed.").to_owned()),
                        Err(e) => (true, e),
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn save_detail(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.svc.read(cx).snapshot();
        let Some(detail) = self.detail.as_mut().filter(|d| !d.busy) else { return };
        let Load::Ready(draft) = &mut detail.load else { return };
        let mut errors = validate_all(&draft.schema, &draft.ext_id, &draft.values, &draft.secrets_set, &draft.secret_edits, &snapshot);
        for f in &draft.schema.fields {
            if matches!(f.kind, FieldKind::Url { grants_host: true }) && !errors.contains_key(&f.key) {
                let has = !draft.values.get(&f.key).and_then(Value::as_str).unwrap_or("").trim().is_empty();
                if has && !draft.url_ok.contains(&f.key) {
                    errors.insert(f.key.clone(), tr!("Confirm allowing connections to this host before saving.").to_owned());
                }
            }
        }
        if !errors.is_empty() {
            draft.errors = errors;
            detail.feedback = Some((true, tr!("Fix the highlighted fields before saving.").to_owned()));
            cx.notify();
            return;
        }
        draft.errors.clear();
        let mut values = BTreeMap::new();
        let (mut origins, mut hosts) = (Vec::new(), Vec::new());
        for f in draft.schema.fields.iter().filter(|f| f.kind.has_value() && f.kind != FieldKind::Secret) {
            let v = draft.values.get(&f.key).cloned().unwrap_or(Value::Null);
            let addr = v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
            match (&f.kind, addr) {
                (FieldKind::LocalOrigin, Some(a)) => origins.push((a, f.key.clone())),
                (FieldKind::Url { grants_host: true }, Some(a)) => hosts.push((a, f.key.clone())),
                _ => {}
            }
            values.insert(f.key.clone(), v);
        }
        let ext_id = draft.ext_id.clone();
        let secrets = draft.secret_edits.clone();
        detail.busy = true;
        detail.feedback = None;
        let manager = self.svc.read(cx).manager().cloned();
        let task = self.svc.update(cx, |s, cx| s.save_settings(&ext_id, values, secrets, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            if let (Ok(()), Some(manager)) = (&res, manager) {
                let id = ext_id.clone();
                cx.background_spawn(async move {
                    if let Some(grants) = manager.grants(&id) {
                        for (addr, key) in origins {
                            let _ = grants.grant_local_origin(&addr, &key);
                        }
                        for (addr, key) in hosts {
                            let _ = grants.grant_host(&addr, &key);
                        }
                    }
                })
                .await;
            }
            this.update(cx, |this, cx| {
                if let Some(d) = this.detail.as_mut() {
                    d.busy = false;
                    d.feedback = Some(match &res {
                        Ok(()) => (false, tr!("Settings saved.").to_owned()),
                        Err(e) => (true, e.clone()),
                    });
                }
                if res.is_ok() {
                    this.svc.update(cx, |s, cx| s.refresh_installed(cx));
                    this.load_detail(ext_id, cx);
                    if let Some(d) = this.detail.as_mut() {
                        d.feedback = Some((false, tr!("Settings saved.").to_owned()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn reset_detail(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_mut().filter(|d| !d.busy) else { return };
        detail.busy = true;
        let ext_id = detail.ext_id.clone();
        let task = self.svc.update(cx, |s, cx| s.reset_settings(&ext_id, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| {
                if let Some(d) = this.detail.as_mut() {
                    d.busy = false;
                }
                if res.is_ok() {
                    this.load_detail(ext_id, cx);
                }
                if let Some(d) = this.detail.as_mut() {
                    d.feedback = Some(match res {
                        Ok(()) => (false, tr!("Settings reset to defaults.").to_owned()),
                        Err(e) => (true, e),
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// A press in the page. `false` lets B leave it.
    pub(super) fn detail_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(detail) = self.detail.as_ref() else { return false };
        let ext = self.svc.read(cx).installed_ext(&detail.ext_id).cloned();
        let grants = self.svc.read(cx).grants(&detail.ext_id);
        let undo = self.svc.read(cx).undo_entries(&detail.ext_id).len();
        let snapshot = self.svc.read(cx).snapshot();
        let page = detail.page(ext.as_ref(), &grants, undo, &snapshot);
        let busy = detail.busy;
        let on_settings = matches!(detail.tabs.get(detail.tab), Some(DTab::Settings(..)));
        match pad {
            Pad::B if detail.dirty() => {
                let rows = vec![
                    Row::action("yes", tr!("Discard")).danger().icon(Icon::Close),
                    Row::action("no", tr!("Keep editing")).icon(Icon::Check),
                ];
                open_sheet(&mut self.layer, tr!("Discard unsaved changes?"), None, rows, window, cx, |this, pick, _, cx| {
                    if pick == "yes" {
                        this.detail = None;
                        cx.notify();
                    }
                });
                return true;
            }
            Pad::B => {
                self.detail = None;
                self.nav.reset();
                return true;
            }
            Pad::LB | Pad::RB => {
                if let Some(d) = self.detail.as_mut() {
                    let n = d.tabs.len();
                    d.tab = if pad == Pad::RB { (d.tab + 1) % n } else { (d.tab + n - 1) % n };
                    d.nav.reset();
                }
                return true;
            }
            Pad::X if on_settings && !busy => {
                self.save_detail(cx);
                return true;
            }
            _ => {}
        }
        let Some(detail) = self.detail.as_mut() else { return false };
        match detail.nav.on_pad(pad, &page.rows) {
            Outcome::Activate(id) => self.detail_activate(&page, &id, window, cx),
            Outcome::Changed(id, value) => self.detail_changed(&page, &id, value, cx),
            Outcome::Moved | Outcome::Edge(_) | Outcome::Ignored => {}
        }
        cx.notify();
        true
    }

    pub(super) fn detail_hints(&self) -> Vec<Hint> {
        let mut h = vec![hint(Btn::A, tr!("Select"))];
        if let Some(d) = &self.detail {
            h.push(hint(Btn::Bumpers, tr!("Tab")));
            if matches!(d.tabs.get(d.tab), Some(DTab::Settings(..))) && matches!(d.load, Load::Ready(_)) {
                h.push(hint(Btn::X, tr!("Save")));
            }
        }
        h.push(hint(Btn::B, tr!("Back")));
        h
    }
}
