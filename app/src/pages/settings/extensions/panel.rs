//! Standardized, host-owned extension settings panel (`ExtensionSettingsPanel`).
//!
//! Embedded both in `Settings → Extensions` and inside `ExtensionsManagerDialog`
//! (Face 4) so users always get the exact same inviolable Heronite chrome:
//! fixed header (icon, name, version, author, origin, enable toggle, update,
//! remove) and 3 fixed tabs (`Configuration`, `Permissions & Access`, `UI & Activity`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ui_state::{ExtSlotPrefs, UiState};
use heronite_data::AppPaths;
use heronite_ext::manifest::FileAccess;
use heronite_ext::permissions::origin_of;
use heronite_ext::schema::{FieldKind, SettingField, SettingsSchema, WellKnownFolder};
use heronite_ext::store::InstallOrigin;
use heronite_ext::supervisor::{ExtStatus, InvokeOptions};
use heronite_ext::RiskLevel;
use heronite_i18n::tr;
use serde_json::{json, Map, Value};

use super::sources::{load_catalog, HostOptionsCatalog};
use super::validate;
use crate::icons::Icon;
use crate::pages::{status_pill, tag_pill};
use crate::services::extensions::{extensions_service, ExtensionsService, InstalledExtSummary, SettingsView};
use crate::theme;
use crate::ui::controls::{action_button, button_sm, checkbox, tabs, toggle, ButtonKind};
use crate::ui::fields::choose_path;
use crate::ui::icon;

/// Fixed host-owned tabs of [`ExtensionSettingsPanel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelTab {
    Configuration,
    Permissions,
    Activity,
}

/// Events emitted by [`ExtensionSettingsPanel`] to its host (Settings page or modal).
#[derive(Clone, Debug)]
pub enum PanelEvent {
    /// User clicked Update for this extension id.
    UpdateRequested(String),
    /// User removed this extension.
    Removed,
}

pub struct ExtensionSettingsPanel {
    pub(super) service: Entity<ExtensionsService>,
    pub(super) app_paths: AppPaths,
    pub(super) ext_id: String,
    pub(super) tab: PanelTab,
    /// Active sub-tab id when `schema.pages` is non-empty.
    pub(super) config_page: Option<String>,
    /// Loaded schema & values (`None` while loading or when disabled).
    pub(super) loaded: Option<SettingsView>,
    pub(super) loading: bool,
    pub(super) load_error: Option<String>,
    /// Draft non-secret values edited by the user.
    pub(super) values: BTreeMap<String, Value>,
    /// Whether each secret key currently has a stored value in the OS keyring.
    pub(super) secrets_set: BTreeMap<String, bool>,
    /// Pending secret mutations (`Some(s)` = save new secret, `None` = delete secret).
    pub(super) secret_edits: BTreeMap<String, Option<String>>,
    /// Secret keys currently unmasked by the user's reveal toggle.
    pub(super) secret_revealed: HashSet<String>,
    /// Text/number/secret/url/local-origin inputs keyed by logical input id.
    pub(super) inputs: HashMap<String, Entity<InputState>>,
    /// Which select dropdown is currently open.
    pub(super) open_select: Option<String>,
    /// Host-side validation errors by field key.
    pub(super) errors: BTreeMap<String, String>,
    /// Host options (`heronite:statuses`, `categories`, etc.), loaded off UI thread.
    pub(super) catalog: HostOptionsCatalog,
    /// For `FieldKind::Url { grants_host: true }`: keys where the user confirmed host access.
    pub(super) url_host_confirmed: HashSet<String>,
    /// Inline confirmation for a `FieldKind::Button` with `confirm` text: `(action, prompt)`.
    pub(super) pending_confirm_action: Option<(String, String)>,
    pub(super) action_running: Option<String>,
    pub(super) action_feedback: Option<(bool, String)>,
    pub(super) save_busy: bool,
    pub(super) save_feedback: Option<(bool, String)>,
    pub(super) confirm_reset: bool,
    pub(super) confirm_remove: bool,
    pub(super) remove_keep_settings: bool,
    pub(super) remove_busy: bool,
    pub(super) grants_busy: Option<String>,
    pub(super) reenable_busy: bool,
    pub(super) undo_busy: bool,
    pub(super) undo_feedback: Option<(bool, String)>,
    /// Persisted extension UI slot overrides (`UiState.ext_slots`).
    pub(super) ext_slots: BTreeMap<String, ExtSlotPrefs>,
    /// The well-known folders this system has, resolved off the UI thread,
    /// for a `folder` setting's one-click suggestion.
    pub(super) suggested_dirs: HashMap<WellKnownFolder, PathBuf>,
}

impl EventEmitter<PanelEvent> for ExtensionSettingsPanel {}

impl ExtensionSettingsPanel {
    pub fn new(ext_id: String, app_paths: AppPaths, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = extensions_service(cx);
        cx.observe(&service, |_: &mut Self, _, cx| {
            cx.notify();
        })
        .detach();
        let mut panel = Self {
            service,
            app_paths,
            ext_id,
            tab: PanelTab::Configuration,
            config_page: None,
            loaded: None,
            loading: false,
            load_error: None,
            values: BTreeMap::new(),
            secrets_set: BTreeMap::new(),
            secret_edits: BTreeMap::new(),
            secret_revealed: HashSet::new(),
            inputs: HashMap::new(),
            open_select: None,
            errors: BTreeMap::new(),
            catalog: HostOptionsCatalog::default(),
            url_host_confirmed: HashSet::new(),
            pending_confirm_action: None,
            action_running: None,
            action_feedback: None,
            save_busy: false,
            save_feedback: None,
            confirm_reset: false,
            confirm_remove: false,
            remove_keep_settings: true,
            remove_busy: false,
            grants_busy: None,
            reenable_busy: false,
            undo_busy: false,
            undo_feedback: None,
            ext_slots: BTreeMap::new(),
            suggested_dirs: HashMap::new(),
        };
        panel.load_all(window, cx);
        panel
    }

    pub fn set_ext(&mut self, ext_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.ext_id == ext_id {
            return;
        }
        self.ext_id = ext_id;
        self.tab = PanelTab::Configuration;
        self.config_page = None;
        self.loaded = None;
        self.load_error = None;
        self.values.clear();
        self.secrets_set.clear();
        self.secret_edits.clear();
        self.secret_revealed.clear();
        self.inputs.clear();
        self.open_select = None;
        self.errors.clear();
        self.url_host_confirmed.clear();
        self.pending_confirm_action = None;
        self.action_feedback = None;
        self.save_feedback = None;
        self.confirm_reset = false;
        self.confirm_remove = false;
        self.undo_feedback = None;
        self.load_all(window, cx);
        cx.notify();
    }

    /// Loads extension settings, host options catalog, and `UiState.ext_slots` off the UI thread.
    pub(super) fn load_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.load_error = None;
        let id = self.ext_id.clone();
        let data_paths = self.service.read(cx).data_paths().clone();
        let app_paths = self.app_paths.clone();
        let settings_task = self.service.update(cx, |s, cx| s.load_settings(&id, cx));
        cx.spawn_in(window, async move |this, cx| {
            let (catalog, slots, suggested_dirs) = cx
                .background_spawn(async move {
                    let cat = load_catalog(&data_paths);
                    let ui = UiState::load(&app_paths);
                    let dirs = WellKnownFolder::ALL.into_iter().filter_map(|f| Some((f, f.resolve()?))).collect::<HashMap<_, _>>();
                    (cat, ui.ext_slots, dirs)
                })
                .await;
            let loaded = settings_task.await;
            this.update_in(cx, |panel, window, cx| {
                if panel.ext_id != id {
                    return;
                }
                panel.loading = false;
                panel.catalog = catalog;
                panel.suggested_dirs = suggested_dirs;
                // One copy for every place that draws (see `ui::hui::slots`).
                crate::ui::hui::slots::seed_prefs(&slots);
                panel.ext_slots = crate::ui::hui::slots::prefs();
                match loaded {
                    Ok(view) => {
                        panel.apply_loaded_view(view, window, cx);
                    }
                    Err(err) => {
                        panel.loaded = None;
                        panel.load_error = Some(err);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_loaded_view(&mut self, view: SettingsView, window: &mut Window, cx: &mut Context<Self>) {
        if self.config_page.as_ref().is_none_or(|p| !view.schema.pages.iter().any(|x| &x.id == p)) {
            self.config_page = view.schema.pages.first().map(|p| p.id.clone());
        }
        self.values = view.values.clone();
        self.secrets_set = view.secrets_set.clone();
        self.secret_edits.clear();
        self.secret_revealed.clear();
        self.errors.clear();
        self.inputs.clear();
        self.open_select = None;
        // Pre-mark already-granted URL hosts as confirmed.
        self.url_host_confirmed.clear();
        let grants = self.service.read(cx).grants(&self.ext_id);
        for field in &view.schema.fields {
            if matches!(field.kind, FieldKind::Url { grants_host: true }) {
                if let Some(url) = self.values.get(&field.key).and_then(Value::as_str) {
                    if let Some(host) = extract_https_host(url) {
                        if grants.iter().any(|g| g.id == format!("host:{host}")) {
                            self.url_host_confirmed.insert(field.key.clone());
                        }
                    }
                }
            }
        }
        let schema = view.schema.clone();
        self.loaded = Some(view);
        self.rebuild_inputs(&schema, window, cx);
    }

    pub(super) fn rebuild_inputs(&mut self, schema: &SettingsSchema, window: &mut Window, cx: &mut Context<Self>) {
        self.inputs.clear();
        for field in &schema.fields {
            match &field.kind {
                FieldKind::Text | FieldKind::LocalOrigin | FieldKind::Url { .. } => {
                    let val = self.values.get(&field.key).and_then(Value::as_str).unwrap_or("").to_owned();
                    let ph = field.placeholder.as_deref().unwrap_or("");
                    let key = field.key.clone();
                    let input = self.make_text_input(key.clone(), &val, ph, false, window, cx, move |panel, text| {
                        panel.values.insert(key.clone(), Value::String(text));
                        panel.errors.remove(&key);
                        panel.save_feedback = None;
                    });
                    self.inputs.insert(field.key.clone(), input);
                }
                FieldKind::Secret => {
                    let is_set = self.secrets_set.get(&field.key).copied().unwrap_or(false);
                    let ph = if is_set {
                        tr!("Stored in keyring (enter new value to replace)")
                    } else {
                        field.placeholder.as_deref().unwrap_or(tr!("Enter secret\u{2026}"))
                    };
                    let key = field.key.clone();
                    let input = self.make_text_input(key.clone(), "", ph, true, window, cx, move |panel, text| {
                        if text.is_empty() {
                            panel.secret_edits.remove(&key);
                        } else {
                            panel.secret_edits.insert(key.clone(), Some(text));
                        }
                        panel.errors.remove(&key);
                        panel.save_feedback = None;
                    });
                    self.inputs.insert(field.key.clone(), input);
                }
                FieldKind::Number { .. } => {
                    let val = match self.values.get(&field.key) {
                        Some(Value::Number(n)) => n.to_string(),
                        Some(Value::String(s)) => s.clone(),
                        _ => String::new(),
                    };
                    let ph = field.placeholder.as_deref().unwrap_or("");
                    let key = field.key.clone();
                    let input = self.make_text_input(key.clone(), &val, ph, false, window, cx, move |panel, text| {
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            panel.values.remove(&key);
                        } else if let Ok(n) = trimmed.parse::<f64>() {
                            if let Some(num) = serde_json::Number::from_f64(n) {
                                panel.values.insert(key.clone(), Value::Number(num));
                            } else {
                                panel.values.insert(key.clone(), Value::String(text));
                            }
                        } else {
                            panel.values.insert(key.clone(), Value::String(text));
                        }
                        panel.errors.remove(&key);
                        panel.save_feedback = None;
                    });
                    self.inputs.insert(field.key.clone(), input);
                }
                FieldKind::List { item, .. } => {
                    self.rebuild_list_inputs(&field.key, item, window, cx);
                }
                FieldKind::Table { rows_from, column } => {
                    let rows = super::sources::resolve_source(rows_from, &self.catalog, &self.values);
                    for (row_id, _) in rows {
                        for col in column {
                            if matches!(col.kind, FieldKind::Text | FieldKind::Number { .. }) {
                                let input_key = table_input_key(&field.key, &row_id, &col.key);
                                let val = self
                                    .values
                                    .get(&field.key)
                                    .and_then(Value::as_object)
                                    .and_then(|m| m.get(&row_id))
                                    .and_then(Value::as_object)
                                    .and_then(|r| r.get(&col.key))
                                    .map(json_to_input_str)
                                    .unwrap_or_default();
                                let is_num = matches!(col.kind, FieldKind::Number { .. });
                                let ph = col.placeholder.as_deref().unwrap_or("");
                                let fkey = field.key.clone();
                                let rid = row_id.clone();
                                let ckey = col.key.clone();
                                let input = self.make_text_input(input_key.clone(), &val, ph, false, window, cx, move |panel, text| {
                                    panel.set_table_cell(&fkey, &rid, &ckey, parse_cell_value(&text, is_num));
                                });
                                self.inputs.insert(input_key, input);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn rebuild_list_inputs(
        &mut self,
        list_key: &str,
        item_fields: &[SettingField],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prefix = format!("list:{list_key}:");
        self.inputs.retain(|k, _| !k.starts_with(&prefix));
        let len = self.values.get(list_key).and_then(Value::as_array).map_or(0, Vec::len);
        for idx in 0..len {
            for sub in item_fields {
                if matches!(sub.kind, FieldKind::Text | FieldKind::Number { .. } | FieldKind::Url { .. }) {
                    let input_key = list_input_key(list_key, idx, &sub.key);
                    let val = self
                        .values
                        .get(list_key)
                        .and_then(Value::as_array)
                        .and_then(|a| a.get(idx))
                        .and_then(Value::as_object)
                        .and_then(|m| m.get(&sub.key))
                        .map(json_to_input_str)
                        .unwrap_or_default();
                    let is_num = matches!(sub.kind, FieldKind::Number { .. });
                    let ph = sub.placeholder.as_deref().unwrap_or("");
                    let lkey = list_key.to_owned();
                    let skey = sub.key.clone();
                    let input = self.make_text_input(input_key.clone(), &val, ph, false, window, cx, move |panel, text| {
                        panel.set_list_cell(&lkey, idx, &skey, parse_cell_value(&text, is_num));
                    });
                    self.inputs.insert(input_key, input);
                }
            }
        }
    }

    fn make_text_input(
        &self,
        _id: String,
        initial: &str,
        placeholder: &str,
        masked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_change: impl Fn(&mut Self, String) + 'static,
    ) -> Entity<InputState> {
        let (initial, placeholder) = (initial.to_owned(), placeholder.to_owned());
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).masked(masked);
            s.set_placeholder(placeholder, window, cx);
            s.set_value(initial, window, cx);
            s
        });
        cx.subscribe_in(&input, window, move |this: &mut Self, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let val = state.read(cx).value().to_string();
                on_change(this, val);
                cx.notify();
            }
        })
        .detach();
        input
    }

    pub(super) fn set_list_cell(&mut self, list_key: &str, idx: usize, sub_key: &str, val: Value) {
        let entry = self.values.entry(list_key.to_owned()).or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(arr) = entry {
            while arr.len() <= idx {
                arr.push(Value::Object(Map::new()));
            }
            if let Value::Object(obj) = &mut arr[idx] {
                if val.is_null() {
                    obj.remove(sub_key);
                } else {
                    obj.insert(sub_key.to_owned(), val);
                }
            }
        }
        self.errors.remove(list_key);
        self.save_feedback = None;
    }

    pub(super) fn set_table_cell(&mut self, table_key: &str, row_id: &str, col_key: &str, val: Value) {
        let entry = self.values.entry(table_key.to_owned()).or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(table) = entry {
            let row = table.entry(row_id.to_owned()).or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(obj) = row {
                if val.is_null() {
                    obj.remove(col_key);
                } else {
                    obj.insert(col_key.to_owned(), val);
                }
            }
        }
        self.errors.remove(table_key);
        self.save_feedback = None;
    }

    pub(super) fn pick_folder_or_file(
        &mut self,
        pick_id: String,
        access: FileAccess,
        is_dir: bool,
        setting_key: String,
        list_target: Option<(String, usize, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = if is_dir { tr!("Choose a folder") } else { tr!("Choose a file") };
        choose_path(window, cx, is_dir, prompt, move |panel: &mut Self, chosen, _, cx| {
            panel.grant_path(pick_id.clone(), access, setting_key.clone(), list_target.clone(), PathBuf::from(&chosen), cx);
        });
    }

    /// Grants `path`, which the user chose (in the picker, or with a
    /// suggested folder's button), to the setting `setting_key` (or the list
    /// cell `list_target`), after checking it against the field.
    pub(super) fn grant_path(
        &mut self,
        pick_id: String,
        access: FileAccess,
        setting_key: String,
        list_target: Option<(String, usize, String)>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        // The field, to check the pick against (`must_exist`, `ext`, filters).
        let field = self.pick_field(&setting_key, list_target.as_ref());
        let ext_id = self.ext_id.clone();
        let grant_setting = setting_key.clone();
        let probe = path.clone();
        cx.spawn(async move |this, cx| {
            // What the path is, off the UI thread; a handle hides it afterwards.
            let (path_is_dir, path_is_file) = cx.background_spawn(async move { (probe.is_dir(), probe.is_file()) }).await;
            let problem = field.as_ref().and_then(|f| validate::pick_problem(f, path_is_dir, path_is_file, &path));
            let task = this.update(cx, |panel, cx| {
                if let Some(msg) = &problem {
                    panel.errors.insert(setting_key.clone(), msg.clone());
                    cx.notify();
                    return None;
                }
                Some(
                    panel
                        .service
                        .update(cx, |s, cx| s.grant_folder_or_file(&ext_id, &pick_id, path, Some(access), Some(grant_setting), cx)),
                )
            });
            let Ok(Some(task)) = task else { return };
            let res = task.await;
            this.update(cx, |panel, cx| {
                match res {
                    Ok(granted) => {
                        let val = Value::String(granted.handle.0);
                        if let Some((lkey, idx, skey)) = list_target {
                            panel.set_list_cell(&lkey, idx, &skey, val);
                        } else {
                            panel.values.insert(setting_key.clone(), val);
                            panel.errors.remove(&setting_key);
                            panel.save_feedback = None;
                        }
                    }
                    Err(e) => {
                        panel.errors.insert(setting_key, e);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The folder or file field a pick is for (a list's item field when
    /// `list_target` names one).
    fn pick_field(&self, setting_key: &str, list_target: Option<&(String, usize, String)>) -> Option<heronite_ext::schema::SettingField> {
        let schema = &self.loaded.as_ref()?.schema;
        match list_target {
            Some((list_key, _, sub_key)) => match &schema.field(list_key)?.kind {
                FieldKind::List { item, .. } => item.iter().find(|f| &f.key == sub_key).cloned(),
                _ => None,
            },
            None => schema.field(setting_key).cloned(),
        }
    }

    /// Whether what is on screen differs from what is saved.
    pub(super) fn has_pending_edits(&self) -> bool {
        !self.secret_edits.is_empty() || self.loaded.as_ref().is_some_and(|l| l.values != self.values)
    }

    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_then(None, window, cx);
    }

    /// Saves, and when that went well runs the button `after` (its handler
    /// reads the saved settings, so it must see what is on screen).
    fn save_then(&mut self, after: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_busy {
            return;
        }
        let Some(loaded) = self.loaded.as_ref() else { return };
        let schema = loaded.schema.clone();
        let snapshot = self.service.read(cx).snapshot();
        let mut errors = validate::validate_all(&schema, &self.ext_id, &self.values, &self.secrets_set, &self.secret_edits, &snapshot);

        // Enforce host confirmation on `Url { grants_host: true }` when a non-empty URL is set.
        for field in &schema.fields {
            if matches!(field.kind, FieldKind::Url { grants_host: true }) && !errors.contains_key(&field.key) {
                let val = self.values.get(&field.key).and_then(Value::as_str).unwrap_or("").trim();
                if !val.is_empty() && !self.url_host_confirmed.contains(&field.key) {
                    errors.insert(field.key.clone(), tr!("Confirm allowing connections to this host before saving.").into());
                }
            }
        }
        if !errors.is_empty() {
            self.errors = errors;
            self.save_feedback = Some((true, tr!("Fix the highlighted fields before saving.").into()));
            cx.notify();
            return;
        }

        self.errors.clear();
        self.save_busy = true;
        self.save_feedback = None;
        let ext_id = self.ext_id.clone();

        // Collect non-secret values to persist.
        let mut values_to_save = BTreeMap::new();
        let mut local_origins_to_grant: Vec<(String, String)> = Vec::new();
        let mut hosts_to_grant: Vec<(String, String)> = Vec::new();
        for field in &schema.fields {
            if !field.kind.has_value() || field.kind == FieldKind::Secret {
                continue;
            }
            let val = self.values.get(&field.key).cloned().unwrap_or(Value::Null);
            if field.kind == FieldKind::LocalOrigin {
                if let Some(s) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    local_origins_to_grant.push((s.to_owned(), field.key.clone()));
                }
            }
            if matches!(field.kind, FieldKind::Url { grants_host: true }) {
                if let Some(s) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    hosts_to_grant.push((s.to_owned(), field.key.clone()));
                }
            }
            values_to_save.insert(field.key.clone(), val);
        }
        let secret_updates = self.secret_edits.clone();
        let manager = self.service.read(cx).manager().cloned();
        let task = self.service.update(cx, |s, cx| s.save_settings(&ext_id, values_to_save, secret_updates, cx));
        let ext_id_grant = ext_id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            if res.is_ok() {
                if let Some(manager) = manager {
                    cx.background_spawn(async move {
                        if let Some(grants) = manager.grants(&ext_id_grant) {
                            for (addr, key) in local_origins_to_grant {
                                let _ = grants.grant_local_origin(&addr, &key);
                            }
                            for (addr, key) in hosts_to_grant {
                                let _ = grants.grant_host(&addr, &key);
                            }
                        }
                    })
                    .await;
                }
            }
            this.update_in(cx, |panel, window, cx| {
                panel.save_busy = false;
                match res {
                    Ok(()) => {
                        panel.save_feedback = Some((false, tr!("Settings saved.").into()));
                        panel.service.update(cx, |s, cx| s.refresh_installed(cx));
                        panel.load_all(window, cx);
                        if let Some(action) = after {
                            panel.start_action(action, cx);
                        }
                    }
                    Err(e) => {
                        panel.save_feedback = Some((true, e));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn reset_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_busy {
            return;
        }
        self.confirm_reset = false;
        self.save_busy = true;
        self.save_feedback = None;
        let ext_id = self.ext_id.clone();
        let task = self.service.update(cx, |s, cx| s.reset_settings(&ext_id, cx));
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            this.update_in(cx, |panel, window, cx| {
                panel.save_busy = false;
                match res {
                    Ok(()) => {
                        panel.save_feedback = Some((false, tr!("Settings reset to defaults.").into()));
                        panel.load_all(window, cx);
                    }
                    Err(e) => {
                        panel.save_feedback = Some((true, e));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Runs a button's handler; edits not saved yet are saved first (when
    /// they are valid), so the handler sees them.
    pub(super) fn run_action(&mut self, action: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.action_running.is_some() {
            return;
        }
        self.pending_confirm_action = None;
        if self.has_pending_edits() {
            self.save_then(Some(action), window, cx);
        } else {
            self.start_action(action, cx);
        }
    }

    fn start_action(&mut self, action: String, cx: &mut Context<Self>) {
        if self.action_running.is_some() {
            return;
        }
        self.pending_confirm_action = None;
        self.action_running = Some(action.clone());
        self.action_feedback = None;
        let ext_id = self.ext_id.clone();
        let manager = self.service.read(cx).manager().cloned();
        let task = self.service.update(cx, |s, cx| s.invoke_command(&ext_id, &action, json!({}), true, cx));
        let action_fallback = action.clone();
        cx.spawn(async move |this, cx| {
            let mut res = task.await;
            // Schema buttons may declare an action not duplicated in `[contributes.commands]`.
            if let Err(ref msg) = res {
                if msg.contains("has no command") {
                    if let Some(manager) = manager {
                        let ext_id = ext_id.clone();
                        let payload = json!({ "command": action_fallback, "args": {} });
                        res = cx
                            .background_spawn(async move {
                                manager
                                    .invoke_with_gesture(&ext_id, "onCommand", payload, InvokeOptions::command())
                                    .map_err(|e| e.to_string())
                            })
                            .await;
                    }
                }
            }
            this.update(cx, |panel, cx| {
                panel.action_running = None;
                match res {
                    Ok(_) => panel.action_feedback = Some((false, tr!("Action completed.").into())),
                    Err(e) => panel.action_feedback = Some((true, e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn toggle_enabled(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.ext_id.clone();
        let task = self.service.update(cx, |s, cx| s.set_enabled(&id, next, cx));
        cx.spawn_in(window, async move |this, cx| {
            let _ = task.await;
            this.update_in(cx, |panel, window, cx| {
                panel.load_all(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn confirm_and_remove(&mut self, cx: &mut Context<Self>) {
        if self.remove_busy {
            return;
        }
        self.remove_busy = true;
        let id = self.ext_id.clone();
        let keep = self.remove_keep_settings;
        let task = self.service.update(cx, |s, cx| s.remove(&id, keep, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |panel, cx| {
                panel.remove_busy = false;
                panel.confirm_remove = false;
                if res.is_ok() {
                    cx.emit(PanelEvent::Removed);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn revoke_grant(&mut self, grant_id: String, cx: &mut Context<Self>) {
        if self.grants_busy.is_some() {
            return;
        }
        self.grants_busy = Some(grant_id.clone());
        let ext_id = self.ext_id.clone();
        let task = self.service.update(cx, |s, cx| s.revoke_grant(&ext_id, &grant_id, cx));
        cx.spawn(async move |this, cx| {
            let _ = task.await;
            this.update(cx, |panel, cx| {
                panel.grants_busy = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Allows or takes back the optional permission `key` (the manager
    /// does it off the UI thread; an optional `background` joins or leaves
    /// the schedule with it).
    pub(super) fn set_optional(&mut self, keys: Vec<String>, allow: bool, cx: &mut Context<Self>) {
        if self.grants_busy.is_some() || keys.is_empty() {
            return;
        }
        let Some(manager) = self.service.read(cx).manager().cloned() else { return };
        self.grants_busy = Some(format!("optional:{}", keys[0]));
        self.action_feedback = None;
        let ext_id = self.ext_id.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    for key in keys {
                        if allow {
                            manager.approve_optional(&ext_id, &key).map_err(|e| e.to_string())?;
                        } else {
                            manager.revoke_grant(&ext_id, &format!("optional:{key}")).map_err(|e| e.to_string())?;
                        }
                    }
                    Ok::<(), String>(())
                })
                .await;
            this.update(cx, |panel, cx| {
                panel.grants_busy = None;
                if let Err(e) = res {
                    panel.action_feedback = Some((true, e));
                }
                panel.service.update(cx, |s, cx| s.refresh_installed(cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn reenable_ext(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reenable_busy {
            return;
        }
        self.reenable_busy = true;
        let id = self.ext_id.clone();
        let task = self.service.update(cx, |s, cx| s.reenable(&id, cx));
        cx.spawn_in(window, async move |this, cx| {
            let _ = task.await;
            this.update_in(cx, |panel, window, cx| {
                panel.reenable_busy = false;
                panel.load_all(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn undo_last_batch(&mut self, cx: &mut Context<Self>) {
        if self.undo_busy {
            return;
        }
        self.undo_busy = true;
        self.undo_feedback = None;
        let id = self.ext_id.clone();
        let task = self.service.update(cx, |s, cx| s.undo_last(&id, cx));
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |panel, cx| {
                panel.undo_busy = false;
                match res {
                    Ok(Some(entry)) => {
                        panel.undo_feedback = Some((false, tr!("Undid: {label}", label = entry.label)));
                    }
                    Ok(None) => {
                        panel.undo_feedback = Some((false, tr!("Nothing to undo.").into()));
                    }
                    Err(e) => {
                        panel.undo_feedback = Some((true, e));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn is_slot_hidden(&self, slot: &str, item_id: &str) -> bool {
        self.ext_slots.get(slot).is_some_and(|p| p.hidden.iter().any(|h| h == item_id))
    }

    /// Shows the contribution that is (even in one place) hidden, hides the
    /// one that is shown; in every place it appears in.
    pub(super) fn toggle_slots_visibility(&mut self, places: &[(String, String)], cx: &mut Context<Self>) {
        let show = places.iter().any(|(slot, id)| self.is_slot_hidden(slot, id));
        for (slot, item_id) in places {
            let entry = self.ext_slots.entry(slot.clone()).or_default();
            entry.hidden.retain(|h| h != item_id);
            if !show {
                entry.hidden.push(item_id.clone());
            }
            if entry.is_empty() {
                self.ext_slots.remove(slot);
            }
        }
        let slots = self.ext_slots.clone();
        // The places that draw it read this at once, no restart.
        crate::ui::hui::slots::set_prefs(slots.clone());
        let app_paths = self.app_paths.clone();
        cx.background_spawn(async move {
            let mut ui = UiState::load(&app_paths);
            ui.ext_slots = slots;
            if let Err(e) = ui.save(&app_paths) {
                log::warn!("saving ui-state.json ext_slots: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    fn render_header(&self, ext: &InstalledExtSummary, cx: &mut Context<Self>) -> Div {
        let version = ext
            .manifest
            .as_ref()
            .map(|m| m.version.to_string())
            .or_else(|| ext.record.as_ref().map(|r| r.version.clone()))
            .unwrap_or_default();
        let author =
            ext.manifest.as_ref().map(|m| m.author.clone()).or_else(|| ext.record.as_ref().map(|r| r.author.clone())).unwrap_or_default();
        let origin_label = ext.record.as_ref().map(|r| origin_badge_text(&r.origin)).unwrap_or_else(|| tr!("Installed from a file").into());
        let has_update = self.service.read(cx).updates().iter().find(|u| u.id == ext.id).map(|u| u.entry.version.to_string());
        let enabled = ext.enabled();

        let status_badge = if ext.error.is_some() {
            status_pill(tr!("Could not be loaded"), theme::danger())
        } else if ext.stopped().is_some() {
            status_pill(tr!("Stopped after errors"), theme::danger())
        } else if !enabled {
            tag_pill(tr!("Disabled"))
        } else {
            match ext.status {
                ExtStatus::Running => status_pill(tr!("Running"), theme::success()),
                ExtStatus::Starting => status_pill(tr!("Starting"), theme::accent()),
                ExtStatus::Backoff { .. } => status_pill(tr!("Retrying"), theme::warning()),
                ExtStatus::Stopped { .. } => status_pill(tr!("Stopped after errors"), theme::danger()),
                ExtStatus::Idle => status_pill(tr!("Active"), theme::accent()),
            }
        };

        let risk_badge = risk_pill(ext.risk_level);

        let update_btn = has_update.map(|ver| {
            let id = ext.id.clone();
            button_sm("ext-hdr-update", ButtonKind::Primary, tr!("Update to {version}", version = ver)).on_click(cx.listener(
                move |_, _, _, cx| {
                    cx.emit(PanelEvent::UpdateRequested(id.clone()));
                },
            ))
        });

        let remove_btn = button_sm("ext-hdr-remove", ButtonKind::Ghost, tr!("Remove")).on_click(cx.listener(|this, _, _, cx| {
            this.confirm_remove = !this.confirm_remove;
            cx.notify();
        }));

        let top_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex_none()
                    .size(px(44.))
                    .rounded(px(12.))
                    .bg(theme::accent_tint())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Extension, px(22.), theme::accent())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(180.))
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_weight(theme::W_BOLD)
                                    .text_color(theme::text_primary())
                                    .child(ext.name().to_owned()),
                            )
                            .child(status_badge)
                            .children(risk_badge),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(theme::text_dim())
                            .child(format!("v{version}"))
                            .when(!author.is_empty(), |d| d.child("\u{b7}").child(author))
                            .child("\u{b7}")
                            .child(origin_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(toggle("ext-hdr-toggle", enabled, ext.error.is_some()).on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_enabled(!enabled, window, cx);
                    })))
                    .children(update_btn)
                    .child(remove_btn),
            );

        let remove_confirm = self.confirm_remove.then(|| {
            let keep = self.remove_keep_settings;
            div()
                .mt(px(12.))
                .pt(px(12.))
                .border_t_1()
                .border_color(theme::row_separator())
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div().text_size(px(13.)).text_color(theme::text_primary()).child(tr!("Remove {name}?", name = ext.name().to_owned())),
                )
                .child(checkbox("ext-remove-keep", keep, tr!("Keep settings and data for a later reinstall")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.remove_keep_settings = !this.remove_keep_settings;
                        cx.notify();
                    },
                )))
                .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(if keep {
                    tr!("Settings and data stay on disk; uninstalling deletes the extension's scripts.")
                } else {
                    tr!("All settings, saved secrets, login cookies, grants, and undo history will be permanently deleted.")
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .child(button_sm("ext-remove-cancel", ButtonKind::Glass, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_remove = false;
                            cx.notify();
                        })))
                        .child(action_button(
                            "ext-remove-confirm",
                            ButtonKind::Danger,
                            if self.remove_busy {
                                tr!("Removing\u{2026}")
                            } else if keep {
                                tr!("Remove (keep settings)")
                            } else {
                                tr!("Remove all data & secrets")
                            },
                            !self.remove_busy,
                            cx.listener(|this, _, _, cx| this.confirm_and_remove(cx)),
                        )),
                )
        });

        div()
            .flex()
            .flex_col()
            .p(px(16.))
            .rounded(px(theme::r_card()))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .child(top_row)
            .children(remove_confirm)
    }
}

impl Render for ExtensionSettingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ext) = self.service.read(cx).installed_ext(&self.ext_id).cloned() else {
            return div()
                .p(px(16.))
                .text_size(px(13.))
                .text_color(theme::text_muted())
                .child(tr!("This extension is not installed any more."))
                .into_any_element();
        };

        let header = self.render_header(&ext, cx);
        let tab_bar = {
            let entity = cx.entity().downgrade();
            tabs(
                "ext-settings-tabs",
                &[
                    (PanelTab::Configuration, tr!("Configuration")),
                    (PanelTab::Permissions, tr!("Permissions & Access")),
                    (PanelTab::Activity, tr!("UI & Activity")),
                ],
                self.tab,
                move |next, _, cx| {
                    entity
                        .update(cx, |panel, cx| {
                            panel.tab = next;
                            panel.open_select = None;
                            cx.notify();
                        })
                        .ok();
                },
            )
        };

        let body = match self.tab {
            PanelTab::Configuration => self.render_configuration_tab(&ext, window, cx),
            PanelTab::Permissions => self.render_permissions_tab(&ext, cx),
            PanelTab::Activity => self.render_activity_tab(&ext, cx),
        };

        div().flex().flex_col().w_full().gap(px(14.)).child(header).child(tab_bar).child(body).into_any_element()
    }
}

pub(super) fn list_input_key(list_key: &str, idx: usize, sub_key: &str) -> String {
    format!("list:{list_key}:{idx}:{sub_key}")
}

pub(super) fn table_input_key(table_key: &str, row_id: &str, col_key: &str) -> String {
    format!("table:{table_key}:{row_id}:{col_key}")
}

fn json_to_input_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn parse_cell_value(text: &str, is_num: bool) -> Value {
    if is_num {
        let t = text.trim();
        if t.is_empty() {
            Value::Null
        } else if let Ok(n) = t.parse::<f64>() {
            serde_json::Number::from_f64(n).map_or_else(|| Value::String(text.to_owned()), Value::Number)
        } else {
            Value::String(text.to_owned())
        }
    } else {
        Value::String(text.to_owned())
    }
}

pub(crate) fn extract_https_host(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://")?;
    let host_port = rest.split('/').next()?;
    let host = host_port.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

pub(crate) fn origin_badge_text(origin: &InstallOrigin) -> String {
    match origin {
        InstallOrigin::Heronite => tr!("Heronite list").into(),
        InstallOrigin::List(url) => {
            let host = url.strip_prefix("https://").and_then(|s| s.split('/').next()).unwrap_or(url);
            tr!("From {host}", host = host.to_owned())
        }
        InstallOrigin::Local(_) => tr!("Local list").into(),
        InstallOrigin::File => tr!("Installed from a file").into(),
    }
}

/// The badge of an extension (or a list's entry) whose access deserves a
/// look: only sensitive access has one, in the warning colour. Ordinary and
/// worth-knowing access shows none, so the badge keeps its meaning.
pub(crate) fn risk_pill(level: RiskLevel) -> Option<Div> {
    (level == RiskLevel::High).then(|| status_pill(tr!("Sensitive access"), theme::warning()))
}

pub(crate) fn format_origin_valid(addr: &str) -> Option<String> {
    origin_of(addr).ok()
}
