//! The library's structure an extension organises: the names it gives a
//! category, a smart category or a status, and the rule of a smart category,
//! checked before anything is written. A name is one line of text as a
//! surface's (no control or invisible characters); a rule is the JSON
//! Heronite keeps for a smart category (`smart-groups.json`), read whole by
//! its own type and within the limits below. What depends on the library
//! (a name taken, a reserved one) is checked by the app.

use heronite_data::smart_groups::{Cond, Field, Op, Rule, ValueKind};
use serde_json::Value;

use crate::library_host::NewSmartGroup;
use crate::manifest::shown;

/// The longest name of a category or a smart category.
pub const MAX_NAME: usize = 64;
/// The longest name of a status (it shows on a pill).
pub const MAX_STATUS_NAME: usize = 40;
/// How deep `all`, `any` and `not` may nest in a rule (the editor's own
/// shape, conditions minus exceptions, is 3).
pub const MAX_RULE_DEPTH: usize = 6;
/// The most conditions a rule may hold.
pub const MAX_RULE_CONDITIONS: usize = 50;
/// The most names an `in` condition may list.
pub const MAX_RULE_NAMES: usize = 100;
/// The longest name an `in` condition may list.
pub const MAX_RULE_NAME: usize = 120;
const MAX_LABEL: usize = 120;

/// The text `key` of `args`, required: trimmed, one line of at most `max`
/// characters with no control or invisible characters.
pub fn name_of(args: &Value, key: &str, max: usize) -> Result<String, String> {
    match args.get(key) {
        Some(Value::String(s)) => {
            let name = s.trim();
            heronite_package::id::check_text(key, name, max, false)?;
            Ok(name.to_owned())
        }
        None | Some(Value::Null) => Err(format!("missing required string argument \"{key}\"")),
        Some(_) => Err(format!("{key} is not a string")),
    }
}

/// The undo entry's name: `label` when the call gives one, else `default`.
pub fn label_of(args: &Value, default: impl FnOnce() -> String) -> Result<String, String> {
    match args.get("label") {
        None | Some(Value::Null) => Ok(default()),
        Some(Value::String(s)) => heronite_package::id::check_text("label", s, MAX_LABEL, false).map(|()| s.clone()),
        Some(_) => Err("label is not a string".into()),
    }
}

/// `games.createSmartGroup`'s `{ name, rule, pinned? }`.
pub fn smart_group_of(args: &Value) -> Result<NewSmartGroup, String> {
    if !args.is_object() {
        return Err("games.createSmartGroup takes { name, rule, pinned? }".into());
    }
    let name = name_of(args, "name", MAX_NAME)?;
    let rule = rule_of(args.get("rule").ok_or("missing required argument \"rule\"")?)?;
    let pinned = match args.get("pinned") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or("pinned is true or false")?,
    };
    Ok(NewSmartGroup { name, rule, pinned })
}

/// A smart category's rule as Heronite keeps it, read whole: every part is
/// a list (`{ all }`, `{ any }`), an exception (`{ not }`) or a condition
/// (`{ field, op, value }`) Heronite knows, with nothing left out.
pub fn rule_of(value: &Value) -> Result<Rule, String> {
    let rule = Rule::from_value(value);
    let mut conditions = 0;
    check(&rule, value, "rule", 1, &mut conditions)?;
    Ok(rule)
}

fn check(rule: &Rule, raw: &Value, at: &str, depth: usize, conditions: &mut usize) -> Result<(), String> {
    if depth > MAX_RULE_DEPTH {
        return Err(format!("{at}: a rule nests at most {MAX_RULE_DEPTH} levels of all, any and not"));
    }
    match rule {
        Rule::All(list) | Rule::Any(list) => {
            let key = if matches!(rule, Rule::All(_)) { "all" } else { "any" };
            let items = raw.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            for (i, (r, raw)) in list.iter().zip(items).enumerate() {
                check(r, raw, &format!("{at}.{key}[{i}]"), depth + 1, conditions)?;
            }
            Ok(())
        }
        Rule::Not(inner) => check(inner, raw.get("not").unwrap_or(&Value::Null), &format!("{at}.not"), depth + 1, conditions),
        Rule::Cond(cond) => {
            *conditions += 1;
            if *conditions > MAX_RULE_CONDITIONS {
                return Err(format!("a rule holds at most {MAX_RULE_CONDITIONS} conditions"));
            }
            check_cond(cond, raw, at)
        }
        Rule::Unknown(raw) => Err(unknown(raw, at)),
    }
}

fn check_cond(cond: &Cond, raw: &Value, at: &str) -> Result<(), String> {
    if let Some(key) = cond.extra.keys().next() {
        return Err(format!("{at}: \"{}\" is not a key of a condition (it has field, op and value)", shown(key)));
    }
    let Op::In(names) = &cond.op else { return Ok(()) };
    // `Rule::from_value` keeps only the texts of the list: anything else would be lost.
    let given = raw.get("value").and_then(Value::as_array).map_or(0, Vec::len);
    if given != names.len() {
        return Err(format!("{at}: the value of \"in\" is a list of texts"));
    }
    if names.is_empty() {
        return Err(format!("{at}: pick at least one value for {}", cond.field.as_str()));
    }
    if names.len() > MAX_RULE_NAMES {
        return Err(format!("{at}: \"in\" lists at most {MAX_RULE_NAMES} values"));
    }
    for name in names {
        heronite_package::id::check_text("a value", name.trim(), MAX_RULE_NAME, false).map_err(|e| format!("{at}: {e}"))?;
    }
    Ok(())
}

/// Why `raw` is not a part of a rule Heronite reads.
fn unknown(raw: &Value, at: &str) -> String {
    let Some(obj) = raw.as_object() else {
        return format!("{at}: a rule is an object: {{ all }}, {{ any }}, {{ not }} or {{ field, op, value }}");
    };
    let Some(field) = obj.get("field") else {
        return format!("{at}: a rule is {{ all: [...] }}, {{ any: [...] }}, {{ not: rule }} or {{ field, op, value }}, each alone");
    };
    let Some(field) = field.as_str().and_then(Field::parse) else {
        return format!(
            "{at}: \"{}\" is not a field Heronite knows",
            shown(&field.as_str().map_or_else(|| field.to_string(), str::to_owned))
        );
    };
    let ops = match field.kind() {
        ValueKind::Flag => "op \"is\" with true or false",
        ValueKind::Names => "op \"in\" with a list of texts",
        ValueKind::Number => "op \"lt\", \"gt\" or \"eq\" with a number",
    };
    format!("{at}: {} takes {ops}", field.as_str())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_rule_heronite_reads_whole_is_taken_as_it_keeps_it() {
        let raw = json!({ "all": [
            { "field": "playtime", "op": "gt", "value": 10 },
            { "any": [{ "field": "genre", "op": "in", "value": ["RPG"] }, { "field": "favourite", "op": "is", "value": true }] },
            { "not": { "field": "category", "op": "in", "value": ["Later"] } },
        ] });
        let rule = rule_of(&raw).unwrap();
        assert_eq!(Rule::from_value(&rule.to_value()), rule);
        assert!(rule.uses(Field::Playtime) && rule.uses(Field::Category));
    }

    #[test]
    fn a_field_heronite_does_not_know_is_refused_by_its_place() {
        let e = rule_of(&json!({ "all": [{ "field": "installed", "op": "is", "value": true }, { "field": "deckVerified", "op": "is", "value": true }] }))
            .unwrap_err();
        assert_eq!(e, "rule.all[1]: \"deckVerified\" is not a field Heronite knows");
    }

    #[test]
    fn an_op_that_does_not_fit_the_field_says_which_one_does() {
        let e = rule_of(&json!({ "field": "playtime", "op": "is", "value": true })).unwrap_err();
        assert_eq!(e, "rule: playtime takes op \"lt\", \"gt\" or \"eq\" with a number");
        let e = rule_of(&json!({ "field": "installed", "op": "lt", "value": 3 })).unwrap_err();
        assert_eq!(e, "rule: installed takes op \"is\" with true or false");
    }

    #[test]
    fn a_rule_with_more_keys_than_it_reads_is_refused() {
        let e = rule_of(&json!({ "all": [], "any": [] })).unwrap_err();
        assert!(e.starts_with("rule: a rule is { all: [...] }"), "{e}");
        let e = rule_of(&json!({ "field": "installed", "op": "is", "value": true, "colour": "red" })).unwrap_err();
        assert_eq!(e, "rule: \"colour\" is not a key of a condition (it has field, op and value)");
        assert!(rule_of(&json!("installed")).unwrap_err().starts_with("rule: a rule is an object"));
    }

    #[test]
    fn a_list_of_values_is_texts_and_not_empty() {
        let e = rule_of(&json!({ "field": "genre", "op": "in", "value": ["RPG", 3] })).unwrap_err();
        assert_eq!(e, "rule: the value of \"in\" is a list of texts");
        let e = rule_of(&json!({ "field": "category", "op": "in", "value": [] })).unwrap_err();
        assert_eq!(e, "rule: pick at least one value for category");
        let e = rule_of(&json!({ "field": "category", "op": "in", "value": ["Shelf\u{202e}"] })).unwrap_err();
        assert_eq!(e, "rule: a value has invisible formatting characters");
    }

    #[test]
    fn a_rule_nests_and_holds_only_so_much() {
        let mut deep = json!({ "field": "installed", "op": "is", "value": true });
        for _ in 0..MAX_RULE_DEPTH {
            deep = json!({ "not": deep });
        }
        assert!(rule_of(&deep).unwrap_err().ends_with("a rule nests at most 6 levels of all, any and not"));
        let many: Vec<Value> = (0..=MAX_RULE_CONDITIONS).map(|i| json!({ "field": "releaseYear", "op": "gt", "value": i })).collect();
        assert_eq!(rule_of(&json!({ "any": many })).unwrap_err(), "a rule holds at most 50 conditions");
    }

    #[test]
    fn a_smart_category_has_a_name_a_rule_and_maybe_a_pin() {
        let made =
            smart_group_of(&json!({ "name": "  Long ones ", "rule": { "field": "playtime", "op": "gt", "value": 10 }, "pinned": true }))
                .unwrap();
        assert_eq!((made.name.as_str(), made.pinned), ("Long ones", true));
        assert_eq!(smart_group_of(&json!({ "name": "Long ones" })).unwrap_err(), "missing required argument \"rule\"");
        let e = smart_group_of(&json!({ "name": "Long ones", "rule": { "all": [] }, "pinned": "yes" })).unwrap_err();
        assert_eq!(e, "pinned is true or false");
    }

    #[test]
    fn a_name_is_one_clean_line_within_its_limit() {
        assert_eq!(name_of(&json!({ "name": "  Climbing " }), "name", MAX_NAME).unwrap(), "Climbing");
        assert_eq!(name_of(&json!({ "name": "  " }), "name", MAX_NAME).unwrap_err(), "name is empty");
        assert_eq!(name_of(&json!({ "name": "Two\nlines" }), "name", MAX_NAME).unwrap_err(), "name has control characters or line breaks");
        assert_eq!(name_of(&json!({ "to": "x".repeat(65) }), "to", MAX_NAME).unwrap_err(), "to is longer than 64 characters");
        assert_eq!(name_of(&json!({}), "from", MAX_NAME).unwrap_err(), "missing required string argument \"from\"");
        assert_eq!(name_of(&json!({ "name": 3 }), "name", MAX_NAME).unwrap_err(), "name is not a string");
    }
}
