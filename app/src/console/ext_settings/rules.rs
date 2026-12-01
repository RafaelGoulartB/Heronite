//! What a setting must satisfy before it is saved, and when it is shown or
//! enabled (`visible` / `enabled`): the same rules as the desktop page
//! (`pages/settings/extensions/validate.rs`), but for a console draft.
//! A `pattern` is not checked here (the app has no regex engine of its own).

use std::collections::BTreeMap;
use std::path::Path;

use heronite_ext::permissions::origin_of;
use heronite_ext::schema::{FieldKind, SettingField, SettingsSchema};
use heronite_ext::ExtSnapshot;
use heronite_i18n::tr;
use heronite_themes::ExtThemeData;
use serde_json::Value;

use crate::ui::hui::{eval_ext_when, ExtWhenGame};

/// `n` as text: whole numbers without a fraction.
pub(super) fn format_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn required() -> String {
    tr!("This field is required.").into()
}

fn text_rules(field: &SettingField, s: &str, trim_required_only: bool) -> Option<String> {
    let check = if trim_required_only { s } else { s.trim() };
    if check.is_empty() {
        return field.validate.required.then(required);
    }
    let len = s.chars().count() as u32;
    if field.validate.min_len.is_some_and(|min| len < min) {
        return Some(tr!("Must be at least {min} characters.", min = field.validate.min_len.unwrap_or(0)));
    }
    if field.validate.max_len.is_some_and(|max| len > max) {
        return Some(tr!("Must be at most {max} characters.", max = field.validate.max_len.unwrap_or(0)));
    }
    None
}

fn bounds(n: f64, lo: Option<f64>, hi: Option<f64>) -> Option<String> {
    if let Some(min) = lo.filter(|m| n < *m) {
        return Some(tr!("Must be at least {min}.", min = format_num(min)));
    }
    hi.filter(|m| n > *m).map(|max| tr!("Must be at most {max}.", max = format_num(max)))
}

/// The error of one non-secret value, if any.
pub(super) fn validate_field(field: &SettingField, value: Option<&Value>) -> Option<String> {
    let text = || value.and_then(Value::as_str).unwrap_or("");
    match &field.kind {
        FieldKind::Text => text_rules(field, text(), false),
        FieldKind::Secret => text_rules(field, text(), true),
        FieldKind::LocalOrigin => {
            let s = text().trim();
            if s.is_empty() {
                return field.validate.required.then(required);
            }
            if origin_of(s).is_err() {
                return Some(tr!("Enter a valid http:// or https:// address.").into());
            }
            text_rules(field, s, false)
        }
        FieldKind::Url { grants_host } => {
            let s = text().trim();
            if s.is_empty() {
                return field.validate.required.then(required);
            }
            let valid =
                if *grants_host { heronite_package::id::https_url(s) } else { s.starts_with("https://") || s.starts_with("http://") };
            if !valid {
                return Some(tr!("Enter a valid https:// URL.").into());
            }
            text_rules(field, s, false)
        }
        FieldKind::Number { min, max, .. } => {
            let (lo, hi) = (min.or(field.validate.min), max.or(field.validate.max));
            match value {
                None | Some(Value::Null) => field.validate.required.then(required),
                Some(Value::Number(n)) => match n.as_f64() {
                    Some(n) if n.is_finite() => bounds(n, lo, hi),
                    _ => Some(tr!("Enter a valid number.").into()),
                },
                _ => Some(tr!("Enter a valid number.").into()),
            }
        }
        FieldKind::Select { .. } => (field.validate.required && text().trim().is_empty()).then(|| tr!("Choose an option.").into()),
        FieldKind::Multiselect { .. } => {
            let len = value.and_then(Value::as_array).map_or(0, Vec::len);
            (field.validate.required && len == 0).then(|| tr!("Select at least one option.").into())
        }
        FieldKind::Folder { .. } | FieldKind::File { .. } => {
            let s = text().trim();
            if s.is_empty() {
                return field.validate.required.then(required);
            }
            // A handle id was granted by the host; only a path is checked.
            if Path::new(s).is_absolute() {
                if field.validate.must_exist && !Path::new(s).exists() {
                    return Some(tr!("The selected path does not exist.").into());
                }
                if matches!(field.kind, FieldKind::File { .. }) && !field.validate.ext.is_empty() {
                    let ext = Path::new(s).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
                    if !field.validate.ext.contains(&ext) {
                        return Some(tr!("Allowed file types: {types}", types = field.validate.ext.join(", ")));
                    }
                }
            }
            None
        }
        FieldKind::List { min, max, item } => {
            let items = value.and_then(Value::as_array);
            let len = items.map_or(0, Vec::len) as u32;
            if len < *min || (field.validate.required && len == 0) {
                return Some(tr!("Add at least {min} item(s).", min = (*min).max(u32::from(field.validate.required))));
            }
            if len > *max {
                return Some(tr!("At most {max} items are allowed.", max = *max));
            }
            for (idx, row) in items.into_iter().flatten().enumerate() {
                for sub in item {
                    if let Some(err) = validate_field(sub, row.as_object().and_then(|m| m.get(&sub.key))) {
                        let label = sub.label.clone().unwrap_or_else(|| sub.key.clone());
                        return Some(tr!("Item {n} ({label}): {err}", n = idx + 1, label = label, err = err));
                    }
                }
            }
            None
        }
        FieldKind::Table { column, .. } => {
            for (row_id, row) in value.and_then(Value::as_object).into_iter().flatten() {
                for col in column {
                    if let Some(err) = validate_field(col, row.as_object().and_then(|m| m.get(&col.key))) {
                        let label = col.label.clone().unwrap_or_else(|| col.key.clone());
                        return Some(tr!("{row} ({label}): {err}", row = row_id.clone(), label = label, err = err));
                    }
                }
            }
            None
        }
        FieldKind::Switch
        | FieldKind::Button { .. }
        | FieldKind::Status { .. }
        | FieldKind::Info
        | FieldKind::Link { .. }
        | FieldKind::View { .. } => None,
    }
}

/// `setting.<key>` as the name the expression evaluator reads it under.
fn setting_name(key: &str) -> String {
    format!("s_{}", key.to_ascii_lowercase())
}

/// Evaluates a `visible` / `enabled` expression over `setting.<key>` (the
/// draft's values) and `ext.<id>.*` (what the extension published).
pub(super) fn eval_when(expr: &str, ext_id: &str, values: &BTreeMap<String, Value>, snapshot: &ExtSnapshot) -> bool {
    let mut global = snapshot.global.clone();
    for (key, value) in values {
        global.insert(format!("{ext_id}.{}", setting_name(key)), value.clone());
    }
    let data = ExtThemeData { installed: [ext_id.to_owned()].into(), global, game: BTreeMap::new(), colors: BTreeMap::new() };
    let mut out = String::with_capacity(expr.len() + 16);
    let mut rest = expr;
    while let Some(at) = rest.find("setting.") {
        out.push_str(&rest[..at]);
        let after = &rest[at + "setting.".len()..];
        let len = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
        out.push_str(&format!("ext.{ext_id}.{}", setting_name(&after[..len])));
        rest = &after[len..];
    }
    out.push_str(rest);
    eval_ext_when(&out, ext_id, Some(&data), ExtWhenGame::default())
}

pub(super) fn is_visible(field: &SettingField, ext_id: &str, values: &BTreeMap<String, Value>, snapshot: &ExtSnapshot) -> bool {
    field.visible.as_deref().is_none_or(|e| eval_when(e, ext_id, values, snapshot))
}

pub(super) fn is_enabled(field: &SettingField, ext_id: &str, values: &BTreeMap<String, Value>, snapshot: &ExtSnapshot) -> bool {
    field.enabled.as_deref().is_none_or(|e| eval_when(e, ext_id, values, snapshot))
}

/// The errors of every shown, enabled field, by key. A secret is checked when
/// the user typed a new one (or has none saved and one is required).
pub(super) fn validate_all(
    schema: &SettingsSchema,
    ext_id: &str,
    values: &BTreeMap<String, Value>,
    secrets_set: &BTreeMap<String, bool>,
    secret_edits: &BTreeMap<String, Option<String>>,
    snapshot: &ExtSnapshot,
) -> BTreeMap<String, String> {
    let mut errors = BTreeMap::new();
    for field in schema.fields.iter().filter(|f| f.kind.has_value()) {
        if !is_visible(field, ext_id, values, snapshot) || !is_enabled(field, ext_id, values, snapshot) {
            continue;
        }
        let err = if field.kind == FieldKind::Secret {
            match secret_edits.get(&field.key) {
                Some(Some(new)) => text_rules(field, new, true),
                Some(None) => field.validate.required.then(required),
                None => (field.validate.required && !secrets_set.get(&field.key).copied().unwrap_or(false)).then(required),
            }
        } else {
            validate_field(field, values.get(&field.key))
        };
        if let Some(msg) = err {
            errors.insert(field.key.clone(), msg);
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heronite_ext::schema::{FieldKind, SettingField, Validation};
    use heronite_ext::ExtSnapshot;
    use serde_json::json;

    use super::{eval_when, validate_field};

    fn field(kind: FieldKind, validate: Validation) -> SettingField {
        SettingField {
            key: "k".into(),
            label: None,
            help: None,
            placeholder: None,
            page: None,
            section: None,
            visible: None,
            enabled: None,
            default: None,
            validate,
            kind,
        }
    }

    #[test]
    fn required_and_bounds_are_checked() {
        let required = Validation { required: true, ..Validation::default() };
        let text = field(FieldKind::Text, required.clone());
        assert!(validate_field(&text, Some(&json!("  "))).is_some());
        assert!(validate_field(&text, Some(&json!("x"))).is_none());
        let number = field(FieldKind::Number { min: Some(1.), max: Some(5.), step: None }, Validation::default());
        assert!(validate_field(&number, Some(&json!(9))).is_some());
        assert!(validate_field(&number, Some(&json!(3))).is_none());
        let url = field(FieldKind::Url { grants_host: true }, Validation::default());
        assert!(validate_field(&url, Some(&json!("http://x.y"))).is_some());
        assert!(validate_field(&url, Some(&json!("https://x.y"))).is_none());
    }

    #[test]
    fn visibility_reads_the_drafts_settings() {
        let snap = ExtSnapshot::default();
        let values = BTreeMap::from([("autoSync".to_owned(), json!(true)), ("mode".to_owned(), json!("fast"))]);
        assert!(eval_when("setting.autoSync", "x", &values, &snap));
        assert!(!eval_when("!setting.autoSync", "x", &values, &snap));
        assert!(eval_when("setting.mode == 'fast' && setting.autoSync", "x", &values, &snap));
        assert!(!eval_when("setting.mode == 'slow'", "x", &values, &snap));
    }
}
