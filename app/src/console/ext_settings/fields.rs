//! A Settings Schema v2 page as console rows: each field becomes the row
//! that edits it (the keyboard for text, ◀ ▶ for numbers and choices, the
//! file browser for folders and files) with a [`Bind`] saying what a press
//! on it does to the draft.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use gpui_kit::SharedString;
use heronite_ext::manifest::FileAccess;
use heronite_ext::permissions::GrantEntry;
use heronite_ext::schema::{ButtonVariant, FieldKind, SettingField, SettingsSchema, WellKnownFolder};
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use serde_json::Value;

use super::catalog::Catalog;
use super::rules::{format_num, is_enabled, is_visible};
use crate::console::list::Row;
use crate::console::number::{NumSpec, Shape};
use crate::icons::Icon;

/// The settings being edited: what the page shows and Save writes.
pub(super) struct Draft {
    pub ext_id: String,
    pub schema: SettingsSchema,
    pub values: BTreeMap<String, Value>,
    pub secrets_set: BTreeMap<String, bool>,
    /// A secret typed (`Some`) or cleared (`None`), not saved yet.
    pub secret_edits: BTreeMap<String, Option<String>>,
    pub errors: BTreeMap<String, String>,
    /// The `url` fields whose host the user allowed.
    pub url_ok: BTreeSet<String>,
    pub catalog: Catalog,
    pub dirty: bool,
}

/// What pressing a row of the page does.
#[derive(Clone, Debug)]
pub(super) enum Bind {
    Text {
        key: String,
        label: String,
    },
    Secret {
        key: String,
        label: String,
    },
    SecretClear {
        key: String,
    },
    Number {
        key: String,
        spec: NumSpec,
    },
    NumberText {
        key: String,
        label: String,
        spec: NumSpec,
    },
    Switch {
        key: String,
    },
    Select {
        key: String,
        values: Vec<String>,
    },
    Multi {
        key: String,
        value: String,
    },
    /// `start`: the folder a `folder` setting suggests, where the browser opens.
    Path {
        key: String,
        pick: String,
        access: FileAccess,
        directory: bool,
        filters: Vec<String>,
        start: Option<WellKnownFolder>,
    },
    PathClear {
        key: String,
    },
    UrlGrant {
        key: String,
    },
    Button {
        action: String,
        label: String,
        confirm: Option<String>,
    },
    Link(String),
    View(String),
}

pub(super) struct Built {
    pub rows: Vec<Row>,
    pub binds: HashMap<String, Bind>,
}

struct Out<'a> {
    draft: &'a Draft,
    snapshot: &'a ExtSnapshot,
    grants: &'a [GrantEntry],
    /// The action of the button whose command is running.
    running: Option<&'a str>,
    rows: Vec<Row>,
    binds: HashMap<String, Bind>,
}

impl Out<'_> {
    fn push(&mut self, row: Row, bind: Option<Bind>) {
        if let Some(b) = bind {
            self.binds.insert(row.id.to_string(), b);
        }
        self.rows.push(row);
    }
}

fn label_of(f: &SettingField) -> String {
    f.label.clone().unwrap_or_else(|| f.key.clone())
}

/// The pages the schema's fields sit on (the first when there are none).
pub(super) fn page_ids(schema: &SettingsSchema) -> Vec<(String, String)> {
    schema.pages.iter().map(|p| (p.id.clone(), p.label.clone())).collect()
}

/// The rows of `page` (`None`: the schema has no pages).
pub(super) fn build(draft: &Draft, page: Option<&str>, snapshot: &ExtSnapshot, grants: &[GrantEntry], running: Option<&str>) -> Built {
    let mut out = Out { draft, snapshot, grants, running, rows: Vec::new(), binds: HashMap::new() };
    let schema = &draft.schema;
    let shown =
        |f: &SettingField| page.is_none_or(|p| schema.page_of(f) == Some(p)) && is_visible(f, &draft.ext_id, &draft.values, snapshot);
    for f in schema.fields.iter().filter(|f| f.section.is_none() && shown(f)) {
        field(&mut out, f);
    }
    for section in &schema.sections {
        let fields: Vec<&SettingField> =
            schema.fields.iter().filter(|f| f.section.as_deref() == Some(section.id.as_str()) && shown(f)).collect();
        if fields.is_empty() {
            continue;
        }
        let mut head = Row::header(section.label.clone());
        head.id = format!("sec:{}", section.id).into();
        out.rows.push(head);
        if let Some(help) = &section.help {
            out.rows.push(Row::info(format!("sec:{}:help", section.id), help.clone(), ""));
        }
        for f in fields {
            field(&mut out, f);
        }
    }
    Built { rows: out.rows, binds: out.binds }
}

fn value_text<'a>(draft: &'a Draft, key: &str) -> &'a str {
    draft.values.get(key).and_then(Value::as_str).unwrap_or("")
}

fn field(out: &mut Out, f: &SettingField) {
    let draft = out.draft;
    let enabled = is_enabled(f, &draft.ext_id, &draft.values, out.snapshot);
    let id = format!("f:{}", f.key);
    let label = label_of(f);
    let error = draft.errors.get(&f.key).cloned();
    // The row says what is wrong with it while it is focused.
    let finish = |row: Row| -> Row {
        let row = row.enabled(enabled);
        match (&error, &f.help) {
            (Some(e), _) => row.desc(e.clone()).danger(),
            (None, Some(h)) => row.desc(h.clone()),
            _ => row,
        }
    };
    let start = out.rows.len();
    match &f.kind {
        FieldKind::Text | FieldKind::LocalOrigin | FieldKind::Url { .. } => {
            let key = f.key.clone();
            out.push(
                finish(Row::text(id.clone(), label.clone(), value_text(draft, &f.key).to_owned())),
                Some(Bind::Text { key, label: label.clone() }),
            );
            if let FieldKind::Url { grants_host: true } = f.kind {
                if let Some(host) = https_host(value_text(draft, &f.key)) {
                    let row = Row::toggle(
                        format!("{id}:grant"),
                        tr!("Allow this extension to connect to {host}", host = host),
                        draft.url_ok.contains(&f.key),
                    );
                    out.push(row.enabled(enabled).icon(Icon::Lock), Some(Bind::UrlGrant { key: f.key.clone() }));
                }
            }
        }
        FieldKind::Secret => {
            let stored = draft.secrets_set.get(&f.key).copied().unwrap_or(false);
            let shown = match draft.secret_edits.get(&f.key) {
                Some(Some(new)) => "\u{2022}".repeat(new.chars().count().clamp(1, 12)),
                Some(None) => tr!("Will be cleared").to_owned(),
                None if stored => tr!("Saved").to_owned(),
                None => tr!("Not set").to_owned(),
            };
            out.push(
                finish(Row::text(id.clone(), label.clone(), shown).icon(Icon::Lock)),
                Some(Bind::Secret { key: f.key.clone(), label: label.clone() }),
            );
            let pending_clear = matches!(draft.secret_edits.get(&f.key), Some(None));
            if (stored || draft.secret_edits.contains_key(&f.key)) && !pending_clear {
                let row = Row::action(format!("{id}:clear"), tr!("Clear {label}", label = label.clone()))
                    .enabled(enabled)
                    .icon(Icon::DeleteOutline);
                out.push(row, Some(Bind::SecretClear { key: f.key.clone() }));
            }
        }
        FieldKind::Number { min, max, step } => {
            let value = draft.values.get(&f.key).and_then(Value::as_f64);
            let lo = min.or(f.validate.min);
            let hi = max.or(f.validate.max);
            let spec = NumSpec::new(lo, hi, *step, value.unwrap_or(0.));
            let shown = value.or(lo).unwrap_or(0.);
            let row = finish(spec.row(id.clone(), label.clone(), shown));
            let bind = match spec.shape() {
                Shape::Typed => Bind::NumberText { key: f.key.clone(), label: label.clone(), spec },
                _ => Bind::Number { key: f.key.clone(), spec },
            };
            out.push(row, Some(bind));
        }
        FieldKind::Switch => {
            let on = draft.values.get(&f.key).and_then(Value::as_bool).unwrap_or(false);
            out.push(finish(Row::toggle(id.clone(), label.clone(), on)), Some(Bind::Switch { key: f.key.clone() }));
        }
        FieldKind::Select { options, options_from } => {
            let mut choices = draft.catalog.resolve(options, options_from.as_ref(), &draft.values);
            let current = value_text(draft, &f.key);
            let found = choices.iter().position(|(v, _)| v == current);
            if found.is_none() {
                choices.insert(0, (String::new(), tr!("Choose\u{2026}").to_owned()));
            }
            let names: Vec<SharedString> = choices.iter().map(|(_, l)| SharedString::from(l.clone())).collect();
            let values: Vec<String> = choices.into_iter().map(|(v, _)| v).collect();
            out.push(
                finish(Row::choice(id.clone(), label.clone(), names, found.unwrap_or(0))),
                Some(Bind::Select { key: f.key.clone(), values }),
            );
        }
        FieldKind::Multiselect { options, options_from } => {
            let choices = draft.catalog.resolve(options, options_from.as_ref(), &draft.values);
            let selected: Vec<&str> =
                draft.values.get(&f.key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            let names: Vec<&str> = choices.iter().filter(|(v, _)| selected.contains(&v.as_str())).map(|(_, l)| l.as_str()).collect();
            let summary = if names.is_empty() { tr!("None").to_owned() } else { names.join(", ") };
            out.push(finish(Row::group(id.clone(), label.clone()).summary(summary).always_folds()), None);
            if choices.is_empty() {
                out.rows.push(Row::info(format!("{id}:none"), tr!("No options available."), "").child_of(id.clone()));
            }
            for (i, (value, name)) in choices.iter().enumerate() {
                let row = Row::toggle(format!("{id}:o:{i}"), name.clone(), selected.contains(&value.as_str()))
                    .enabled(enabled)
                    .child_of(id.clone());
                out.push(row, Some(Bind::Multi { key: f.key.clone(), value: value.clone() }));
            }
        }
        FieldKind::Folder { pick, access, .. } | FieldKind::File { pick, access, .. } => {
            let directory = matches!(f.kind, FieldKind::Folder { .. });
            let (filters, start) = match &f.kind {
                FieldKind::File { filters, .. } => (filters.clone(), None),
                FieldKind::Folder { suggested, .. } => (Vec::new(), *suggested),
                _ => (Vec::new(), None),
            };
            let current = value_text(draft, &f.key);
            let shown = if current.is_empty() { tr!("Not selected").to_owned() } else { grant_title(out.grants, current) };
            let ic = if directory { Icon::Folder } else { Icon::Description };
            let row = Row::action(id.clone(), label.clone()).icon(ic).verb(if directory {
                tr!("Choose folder\u{2026}")
            } else {
                tr!("Choose file\u{2026}")
            });
            let row = if error.is_some() { finish(row) } else { finish(row).desc(shown) };
            out.push(row, Some(Bind::Path { key: f.key.clone(), pick: pick.clone(), access: *access, directory, filters, start }));
            if !current.is_empty() {
                let clear = Row::action(format!("{id}:clear"), tr!("Clear {label}", label = label.clone()))
                    .enabled(enabled)
                    .icon(Icon::DeleteOutline);
                out.push(clear, Some(Bind::PathClear { key: f.key.clone() }));
            }
        }
        FieldKind::List { item, .. } => {
            let records: Vec<&Value> = draft.values.get(&f.key).and_then(Value::as_array).into_iter().flatten().collect();
            let summary = tr!("{n} items", n = records.len());
            out.push(finish(Row::group(id.clone(), label.clone()).summary(summary).always_folds()), None);
            for (i, rec) in records.iter().enumerate() {
                let (title, detail) = record_text(rec, item, i);
                out.rows.push(Row::info(format!("{id}:r{i}"), title, detail).child_of(id.clone()));
            }
            out.rows.push(Row::info(format!("{id}:hint"), tr!("Edit this list on the desktop."), "").child_of(id.clone()));
        }
        FieldKind::Table { rows_from, column } => {
            let table = draft.values.get(&f.key).and_then(Value::as_object);
            let rows = draft.catalog.source(rows_from, &draft.values);
            out.push(finish(Row::group(id.clone(), label.clone()).summary(tr!("{n} items", n = rows.len())).always_folds()), None);
            for (i, (row_id, name)) in rows.iter().enumerate() {
                let rec = table.and_then(|t| t.get(row_id));
                let (_, detail) = rec.map_or((String::new(), String::new()), |r| record_text(r, column, i));
                out.rows.push(Row::info(format!("{id}:r{i}"), name.clone(), detail).child_of(id.clone()));
            }
            out.rows.push(Row::info(format!("{id}:hint"), tr!("Edit this table on the desktop."), "").child_of(id.clone()));
        }
        FieldKind::Button { action, variant, confirm } => {
            let busy = out.running == Some(action.as_str());
            let mut row = Row::action(id.clone(), label.clone()).enabled(enabled && out.running.is_none());
            if *variant == ButtonVariant::Danger {
                row = row.danger();
            }
            if busy {
                row = row.desc(tr!("Running\u{2026}"));
            } else if let Some(h) = &f.help {
                row = row.desc(h.clone());
            }
            out.push(row, Some(Bind::Button { action: action.clone(), label: label.clone(), confirm: confirm.clone() }));
        }
        FieldKind::Status { bind } => {
            let key = bind.strip_prefix("data:").unwrap_or(bind);
            let text = match out.snapshot.get_global(&draft.ext_id, key) {
                Some(Value::Object(map)) => map.get("text").and_then(Value::as_str).unwrap_or("").to_owned(),
                Some(Value::String(s)) => s.clone(),
                _ => tr!("Waiting for status\u{2026}").to_owned(),
            };
            out.rows
                .push(Row::info(id.clone(), f.label.clone().unwrap_or_else(|| tr!("Status").to_owned()), text).icon(Icon::InfoOutlined));
        }
        FieldKind::Info => {
            let mut row =
                Row::info(id.clone(), f.label.clone().or_else(|| f.help.clone()).unwrap_or_default(), "").icon(Icon::InfoOutlined);
            if f.label.is_some() {
                row = row.desc(f.help.clone().unwrap_or_default());
            }
            out.rows.push(row);
        }
        FieldKind::Link { url } => {
            out.push(Row::action(id.clone(), label.clone()).icon(Icon::OpenInNew).desc(url.clone()), Some(Bind::Link(url.clone())))
        }
        FieldKind::View { surface } => {
            let row = Row::action(id.clone(), f.label.clone().unwrap_or_else(|| tr!("Embedded view").to_owned())).icon(Icon::OpenInNew);
            out.push(finish(row), Some(Bind::View(surface.clone())));
        }
    }
    debug_assert!(out.rows.len() > start, "a field draws a row");
}

/// The title a grant gives the handle `value`, else `value`.
fn grant_title(grants: &[GrantEntry], value: &str) -> String {
    let id = format!("handle:{value}");
    grants.iter().find(|g| g.id == id).map_or_else(|| value.to_owned(), |g| g.title.clone())
}

/// The host of an `https://` address.
pub(super) fn https_host(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://")?;
    let host = rest.split('/').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// A record as its first text and the others, `name: value`.
fn record_text(record: &Value, fields: &[SettingField], index: usize) -> (String, String) {
    let obj = record.as_object();
    let mut parts: Vec<String> = fields
        .iter()
        .filter_map(|f| {
            let v = obj?.get(&f.key)?;
            let text = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => format_num(n.as_f64()?),
                Value::Bool(b) => if *b { tr!("On") } else { tr!("Off") }.to_owned(),
                _ => return None,
            };
            (!text.is_empty()).then_some(text)
        })
        .collect();
    if parts.is_empty() {
        return ((index + 1).to_string(), String::new());
    }
    let title = parts.remove(0);
    (title, parts.join(" \u{b7} "))
}

#[cfg(test)]
mod tests {
    use super::{https_host, record_text};
    use heronite_ext::schema::{FieldKind, SettingField, Validation};
    use serde_json::json;

    fn text_field(key: &str) -> SettingField {
        SettingField {
            key: key.into(),
            label: None,
            help: None,
            placeholder: None,
            page: None,
            section: None,
            visible: None,
            enabled: None,
            default: None,
            validate: Validation::default(),
            kind: FieldKind::Text,
        }
    }

    #[test]
    fn a_record_is_its_first_value_and_the_others() {
        let fields = [text_field("name"), text_field("url"), text_field("n")];
        let rec = json!({ "name": "Alpha", "n": 3, "url": "x" });
        assert_eq!(record_text(&rec, &fields, 0), ("Alpha".to_owned(), "x \u{b7} 3".to_owned()));
        assert_eq!(record_text(&json!({}), &fields, 4), ("5".to_owned(), String::new()));
    }

    #[test]
    fn only_an_https_address_has_a_host() {
        assert_eq!(https_host(" https://Api.Example.com:8080/x "), Some("api.example.com".to_owned()));
        assert_eq!(https_host("http://example.com"), None);
    }
}
