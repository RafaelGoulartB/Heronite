//! Published snapshot store for general extensions ([`ExtDataStore`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::{CardBadge, DataKey, DataScope, DataType, Manifest, Tone};
use crate::ExtError;

/// Maximum serialized byte size of a single published `[[data]]` entry (64 KiB).
pub const MAX_DATA_ENTRY_BYTES: usize = 64 * 1024;
/// Maximum number of extension badges rendered on a single game card.
pub const MAX_CARD_BADGES_PER_GAME: usize = 3;
/// Maximum game keys in a single published game list.
pub const MAX_GAME_LIST_LEN: usize = 500;

/// One derived badge ready to display on a game card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtCardBadge {
    pub ext_id: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub tone: Tone,
    pub text: String,
}

#[derive(Debug, Clone)]
struct RegisteredExt {
    data_keys: BTreeMap<String, DataKey>,
    card_badges: Vec<CardBadge>,
}

/// Immutable snapshot of all published extension data at a given `epoch`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtSnapshot {
    pub epoch: u64,
    pub installed_ids: BTreeSet<String>,
    pub global: BTreeMap<String, Value>,
    pub game: BTreeMap<(String, String), Value>,
    pub game_lists: BTreeMap<String, Vec<String>>,
    pub colors: BTreeMap<String, String>,
    pub game_colors: BTreeMap<(String, String), String>,
    badges_by_game: BTreeMap<String, Vec<ExtCardBadge>>,
}

impl ExtSnapshot {
    /// Returns the card badges for `game_key` (derived from game-scoped keys and manifest `contributes.card_badges`, capped at 3).
    pub fn card_badges(&self, game_key: &str) -> Vec<ExtCardBadge> {
        self.badges_by_game.get(game_key).cloned().unwrap_or_default()
    }

    /// Returns all `"<ext>.<key>" -> Value` entries for `game_key` (for cheap
    /// conversion into theme `ExtThemeData` in `app`).
    pub fn game_values_for(&self, game_key: &str) -> BTreeMap<String, Value> {
        let mut out = BTreeMap::new();
        for ((gk, full_key), val) in &self.game {
            if gk == game_key {
                out.insert(full_key.clone(), val.clone());
            }
        }
        out
    }

    /// Returns merged global + optional per-game hex colours keyed by `"<ext>.<key>"`.
    pub fn colors_for(&self, game_key: Option<&str>) -> BTreeMap<String, String> {
        let mut out = self.colors.clone();
        if let Some(gk) = game_key {
            for ((g, full_key), hex) in &self.game_colors {
                if g == gk {
                    out.insert(full_key.clone(), hex.clone());
                }
            }
        }
        out
    }

    /// Looks up a global value `"<ext>.<key>"`.
    pub fn get_global(&self, ext_id: &str, key: &str) -> Option<&Value> {
        self.global.get(&format!("{ext_id}.{key}"))
    }

    /// Looks up a per-game value `(game_key, "<ext>.<key>")`.
    pub fn get_game(&self, game_key: &str, ext_id: &str, key: &str) -> Option<&Value> {
        self.game.get(&(game_key.to_owned(), format!("{ext_id}.{key}")))
    }

    /// Looks up a published game list `"<ext>.<list>"`.
    pub fn get_list(&self, ext_id: &str, list: &str) -> Option<&[String]> {
        self.game_lists.get(&format!("{ext_id}.{list}")).map(Vec::as_slice)
    }
}

struct Inner {
    schemas: BTreeMap<String, RegisteredExt>,
    current: Arc<ExtSnapshot>,
}

/// Thread-safe published data store with immutable snapshot publishing.
pub struct ExtDataStore {
    inner: RwLock<Inner>,
}

impl Default for ExtDataStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtDataStore {
    pub fn new() -> Self {
        Self { inner: RwLock::new(Inner { schemas: BTreeMap::new(), current: Arc::new(ExtSnapshot::default()) }) }
    }

    /// Returns a cheap `Arc` clone of the latest immutable snapshot (0 ms on UI thread).
    pub fn snapshot(&self) -> Arc<ExtSnapshot> {
        self.inner.read().current.clone()
    }

    /// Current monotonic snapshot epoch.
    pub fn epoch(&self) -> u64 {
        self.inner.read().current.epoch
    }

    /// Registers an extension's manifest schema and marks it installed in the snapshot.
    pub fn register_manifest(&self, manifest: &Manifest) {
        let mut guard = self.inner.write();
        let data_keys = manifest.data.iter().map(|d| (d.key.clone(), d.clone())).collect();
        guard.schemas.insert(manifest.id.clone(), RegisteredExt { data_keys, card_badges: manifest.contributes.card_badges.clone() });
        let mut next = (*guard.current).clone();
        next.installed_ids.insert(manifest.id.clone());
        recompute_badges(&guard.schemas, &mut next);
        next.epoch = next.epoch.saturating_add(1);
        guard.current = Arc::new(next);
    }

    /// Unregisters an extension and removes all of its published values from the snapshot.
    pub fn unregister(&self, ext_id: &str) {
        let mut guard = self.inner.write();
        guard.schemas.remove(ext_id);
        let prefix = format!("{ext_id}.");
        let mut next = (*guard.current).clone();
        next.installed_ids.remove(ext_id);
        next.global.retain(|k, _| !k.starts_with(&prefix));
        next.game.retain(|(_, k), _| !k.starts_with(&prefix));
        next.game_lists.retain(|k, _| !k.starts_with(&prefix));
        next.colors.retain(|k, _| !k.starts_with(&prefix));
        next.game_colors.retain(|(_, k), _| !k.starts_with(&prefix));
        recompute_badges(&guard.schemas, &mut next);
        next.epoch = next.epoch.saturating_add(1);
        guard.current = Arc::new(next);
    }

    /// Publishes or clears (`Value::Null`) a global `[[data]]` key for `ext_id`.
    pub fn set_global(&self, ext_id: &str, key: &str, value: Value) -> Result<u64, ExtError> {
        let mut guard = self.inner.write();
        let spec = lookup_key(&guard.schemas, ext_id, key, DataScope::Global)?;
        if !value.is_null() {
            validate_value(spec, &value)?;
        }
        let full_key = format!("{ext_id}.{key}");
        let mut next = (*guard.current).clone();
        if value.is_null() {
            next.global.remove(&full_key);
            next.colors.remove(&full_key);
        } else {
            if spec.kind == DataType::Color {
                if let Some(hex) = value.as_str() {
                    next.colors.insert(full_key.clone(), hex.to_ascii_lowercase());
                }
            }
            next.global.insert(full_key, value);
        }
        next.epoch = next.epoch.saturating_add(1);
        let epoch = next.epoch;
        guard.current = Arc::new(next);
        Ok(epoch)
    }

    /// Publishes or clears (`Value::Null`) a game-scoped `[[data]]` key for `(ext_id, game_key)`.
    pub fn set_game(&self, ext_id: &str, game_key: &str, key: &str, value: Value) -> Result<u64, ExtError> {
        if game_key.trim().is_empty() || game_key.len() > 256 {
            return Err(ExtError::Permission("invalid game key".into()));
        }
        let mut guard = self.inner.write();
        let spec = lookup_key(&guard.schemas, ext_id, key, DataScope::Game)?;
        if !value.is_null() {
            validate_value(spec, &value)?;
        }
        let full_key = format!("{ext_id}.{key}");
        let map_key = (game_key.to_owned(), full_key);
        let mut next = (*guard.current).clone();
        if value.is_null() {
            next.game.remove(&map_key);
            next.game_colors.remove(&map_key);
        } else {
            if spec.kind == DataType::Color {
                if let Some(hex) = value.as_str() {
                    next.game_colors.insert(map_key.clone(), hex.to_ascii_lowercase());
                }
            }
            next.game.insert(map_key, value);
        }
        recompute_badges(&guard.schemas, &mut next);
        next.epoch = next.epoch.saturating_add(1);
        let epoch = next.epoch;
        guard.current = Arc::new(next);
        Ok(epoch)
    }

    /// Publishes an ordered list of game keys under `"<ext>.<list>"` (e.g. for Console shelves).
    pub fn publish_list(&self, ext_id: &str, list_id: &str, game_keys: Vec<String>) -> Result<u64, ExtError> {
        if list_id.is_empty()
            || list_id.len() > 64
            || !list_id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
        {
            return Err(ExtError::Permission(format!("invalid list id \"{}\"", crate::manifest::shown(list_id))));
        }
        if game_keys.len() > MAX_GAME_LIST_LEN {
            return Err(ExtError::Quota(format!("published list exceeds {MAX_GAME_LIST_LEN} games")));
        }
        let encoded_len: usize = game_keys.iter().map(|s| s.len() + 3).sum();
        if encoded_len > MAX_DATA_ENTRY_BYTES {
            return Err(ExtError::Quota(format!("published list exceeds {MAX_DATA_ENTRY_BYTES} bytes")));
        }
        let mut guard = self.inner.write();
        if !guard.schemas.contains_key(ext_id) {
            return Err(ExtError::NotInstalled(ext_id.to_owned()));
        }
        let full_key = format!("{ext_id}.{list_id}");
        let mut next = (*guard.current).clone();
        if game_keys.is_empty() {
            next.game_lists.remove(&full_key);
        } else {
            next.game_lists.insert(full_key, game_keys);
        }
        next.epoch = next.epoch.saturating_add(1);
        let epoch = next.epoch;
        guard.current = Arc::new(next);
        Ok(epoch)
    }
}

fn lookup_key<'a>(
    schemas: &'a BTreeMap<String, RegisteredExt>,
    ext_id: &str,
    key: &str,
    expected_scope: DataScope,
) -> Result<&'a DataKey, ExtError> {
    let reg = schemas.get(ext_id).ok_or_else(|| ExtError::NotInstalled(ext_id.to_owned()))?;
    let spec = reg
        .data_keys
        .get(key)
        .ok_or_else(|| ExtError::Permission(format!("extension \"{ext_id}\" does not declare [[data]] key \"{key}\"")))?;
    if spec.scope != expected_scope {
        return Err(ExtError::Permission(format!("[[data]] key \"{key}\" has scope {:?}, not {:?}", spec.scope, expected_scope)));
    }
    Ok(spec)
}

fn validate_value(spec: &DataKey, value: &Value) -> Result<(), ExtError> {
    let encoded = serde_json::to_vec(value).map_err(|e| ExtError::Permission(e.to_string()))?;
    if encoded.len() > MAX_DATA_ENTRY_BYTES {
        return Err(ExtError::Quota(format!("data entry \"{}\" exceeds {} bytes (got {})", spec.key, MAX_DATA_ENTRY_BYTES, encoded.len())));
    }
    match spec.kind {
        DataType::Bool => {
            if !value.is_boolean() {
                return Err(ExtError::Permission(format!("data \"{}\" expects a bool", spec.key)));
            }
        }
        DataType::Number => {
            if !value.as_f64().is_some_and(f64::is_finite) {
                return Err(ExtError::Permission(format!("data \"{}\" expects a finite number", spec.key)));
            }
        }
        DataType::String => {
            if !value.is_string() {
                return Err(ExtError::Permission(format!("data \"{}\" expects a string", spec.key)));
            }
        }
        DataType::Enum => {
            let Some(s) = value.as_str() else {
                return Err(ExtError::Permission(format!("data \"{}\" expects an enum string", spec.key)));
            };
            if !spec.values.iter().any(|v| v == s) {
                return Err(ExtError::Permission(format!(
                    "data \"{}\": \"{}\" is not one of {:?}",
                    spec.key,
                    crate::manifest::shown(s),
                    spec.values
                )));
            }
        }
        DataType::Color => {
            let Some(s) = value.as_str() else {
                return Err(ExtError::Permission(format!("data \"{}\" expects a hex color string", spec.key)));
            };
            if !is_hex_color(s) {
                return Err(ExtError::Permission(format!(
                    "data \"{}\": \"{}\" is not #rrggbb or #rrggbbaa",
                    spec.key,
                    crate::manifest::shown(s)
                )));
            }
        }
        DataType::Status => {
            const TONES: [&str; 7] = ["neutral", "accent", "info", "success", "warning", "danger", "muted"];
            let bad = |why: &str| Err(ExtError::Permission(format!("data \"{}\" expects {{ tone, text }}: {why}", spec.key)));
            let Some(map) = value.as_object() else { return bad("not an object") };
            if let Some(extra) = map.keys().find(|k| *k != "tone" && *k != "text") {
                return bad(&format!("no field \"{}\"", crate::manifest::shown(extra)));
            }
            match map.get("tone") {
                None | Some(Value::Null) => {}
                Some(Value::String(t)) if TONES.contains(&t.as_str()) => {}
                Some(_) => return bad("tone is neutral, accent, info, success, warning, danger or muted"),
            }
            match map.get("text") {
                Some(Value::String(t)) if t.chars().count() <= 200 && !t.chars().any(char::is_control) => {}
                _ => return bad("text is one line of at most 200 characters"),
            }
        }
        DataType::List => {
            if !value.is_array() {
                return Err(ExtError::Permission(format!("data \"{}\" expects a JSON array", spec.key)));
            }
        }
    }
    Ok(())
}

fn is_hex_color(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else { return false };
    (hex.len() == 6 || hex.len() == 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn badge_matches(value: &Value, when: Option<&str>) -> bool {
    match when.map(str::trim) {
        None | Some("") => match value {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
            Value::String(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(m) => !m.is_empty(),
        },
        Some("true") => value == &Value::Bool(true),
        Some("false") => value == &Value::Bool(false),
        Some(expr) => {
            let unquoted = expr
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .or_else(|| expr.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
                .unwrap_or(expr);
            match value {
                Value::String(s) => s == unquoted,
                Value::Number(n) => n.to_string() == unquoted,
                Value::Bool(b) => b.to_string() == unquoted,
                _ => false,
            }
        }
    }
}

fn recompute_badges(schemas: &BTreeMap<String, RegisteredExt>, snapshot: &mut ExtSnapshot) {
    let mut by_game: BTreeMap<String, Vec<ExtCardBadge>> = BTreeMap::new();
    let game_keys: BTreeSet<String> = snapshot.game.keys().map(|(gk, _)| gk.clone()).collect();

    for gk in game_keys {
        let mut badges = Vec::new();
        'outer: for (ext_id, reg) in schemas {
            for spec in &reg.card_badges {
                let Some(data_key) = reg.data_keys.get(&spec.from) else { continue };
                // A badge reads a game-scoped key whether or not it is exposed
                // to themes (`expose` is about themes and smart groups).
                if data_key.scope != DataScope::Game {
                    continue;
                }
                let full = format!("{ext_id}.{}", spec.from);
                let Some(val) = snapshot.game.get(&(gk.clone(), full)) else { continue };
                if !badge_matches(val, spec.when.as_deref()) {
                    continue;
                }
                let text = spec.text.clone().unwrap_or_else(|| match val {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => spec.from.clone(),
                });
                badges.push(ExtCardBadge {
                    ext_id: ext_id.clone(),
                    key: spec.from.clone(),
                    icon: spec.icon.clone(),
                    tone: spec.tone,
                    text,
                });
                if badges.len() >= MAX_CARD_BADGES_PER_GAME {
                    break 'outer;
                }
            }
        }
        if !badges.is_empty() {
            by_game.insert(gk, badges);
        }
    }
    snapshot.badges_by_game = by_game;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const MANIFEST: &str = r#"
api = 1
id = "capability-test"
name = "Capability Test"
version = "0.1.0"
author = "Heronite"
description = "Publishes data."
main = "main.js"

[[data]]
key = "accent"
scope = "global"
type = "color"

[[data]]
key = "ready"
scope = "global"
type = "bool"

[[data]]
key = "tier"
scope = "game"
type = "string"

[[data]]
key = "mood"
scope = "game"
type = "enum"
values = ["calm", "busy"]

[[data]]
key = "account"
scope = "global"
type = "status"

[[data]]
key = "tint"
scope = "game"
type = "color"

[[contributes.card_badges]]
from = "tier"
when = "'gold'"
tone = "accent"
"#;

    fn store() -> ExtDataStore {
        let s = ExtDataStore::new();
        s.register_manifest(&crate::manifest::parse(MANIFEST).expect("the manifest reads"));
        s
    }

    #[test]
    fn values_are_kept_as_their_type_says() {
        let s = store();
        s.set_global("capability-test", "accent", json!("#FF5A36")).unwrap();
        s.set_global("capability-test", "ready", json!(true)).unwrap();
        s.set_game("capability-test", "sideload_a", "tier", json!("gold")).unwrap();
        s.set_game("capability-test", "sideload_a", "mood", json!("calm")).unwrap();
        s.set_global("capability-test", "account", json!({ "tone": "success", "text": "Signed in" })).unwrap();

        for (key, bad) in [
            ("accent", json!("red")),
            ("accent", json!("#ff5a3")),
            ("ready", json!("true")),
            ("account", json!({ "tone": "loud", "text": "x" })),
            ("account", json!({ "text": "x", "extra": 1 })),
        ] {
            assert!(s.set_global("capability-test", key, bad.clone()).is_err(), "{key} = {bad}");
        }
        assert!(s.set_game("capability-test", "sideload_a", "mood", json!("angry")).is_err());
        assert!(s.set_global("capability-test", "tier", json!("gold")).is_err(), "a game's key is not global");
        assert!(s.set_game("capability-test", "sideload_a", "ready", json!(true)).is_err(), "a global key is not a game's");
        assert!(s.set_global("capability-test", "undeclared", json!(1)).is_err());
        assert!(s.set_game("capability-test", " ", "tier", json!("gold")).is_err());
        assert!(s.set_global("capability-test", "ready", json!("x".repeat(MAX_DATA_ENTRY_BYTES))).is_err());
        assert!(s.set_global("not-registered", "ready", json!(true)).is_err());

        let snap = s.snapshot();
        assert_eq!(snap.get_global("capability-test", "ready"), Some(&json!(true)));
        assert_eq!(snap.colors_for(None)["capability-test.accent"], "#ff5a36", "a colour is kept in lowercase");
        assert_eq!(snap.game_values_for("sideload_a")["capability-test.tier"], json!("gold"));
        assert!(snap.game_values_for("sideload_b").is_empty());
    }

    #[test]
    fn a_games_colour_is_read_over_the_global_ones_for_that_game_only() {
        let s = store();
        s.set_global("capability-test", "accent", json!("#ff5a36")).unwrap();
        s.set_game("capability-test", "sideload_a", "tint", json!("#112233")).unwrap();
        let snap = s.snapshot();
        assert_eq!(snap.colors_for(Some("sideload_a")).get("capability-test.tint").map(String::as_str), Some("#112233"));
        assert_eq!(snap.colors_for(Some("sideload_b")).get("capability-test.tint"), None);
        assert_eq!(snap.colors_for(Some("sideload_b")).get("capability-test.accent").map(String::as_str), Some("#ff5a36"));
    }

    #[test]
    fn null_clears_a_value_and_its_badge() {
        let s = store();
        s.set_game("capability-test", "sideload_a", "tier", json!("gold")).unwrap();
        s.set_global("capability-test", "accent", json!("#ff5a36")).unwrap();
        assert_eq!(s.snapshot().card_badges("sideload_a").len(), 1);
        s.set_game("capability-test", "sideload_a", "tier", Value::Null).unwrap();
        s.set_global("capability-test", "accent", Value::Null).unwrap();
        let snap = s.snapshot();
        assert!(snap.card_badges("sideload_a").is_empty());
        assert!(snap.get_global("capability-test", "accent").is_none());
        assert!(snap.colors_for(None).is_empty());
    }

    #[test]
    fn an_extension_turned_off_leaves_nothing_behind() {
        let s = store();
        s.set_global("capability-test", "ready", json!(true)).unwrap();
        s.set_global("capability-test", "accent", json!("#ff5a36")).unwrap();
        s.set_game("capability-test", "sideload_a", "tier", json!("gold")).unwrap();
        s.publish_list("capability-test", "picks", vec!["sideload_a".into()]).unwrap();
        let before = s.epoch();
        s.unregister("capability-test");
        let snap = s.snapshot();
        assert!(snap.epoch > before);
        assert!(!snap.installed_ids.contains("capability-test"));
        assert!(snap.global.is_empty() && snap.game.is_empty() && snap.colors.is_empty() && snap.game_lists.is_empty());
        assert!(snap.card_badges("sideload_a").is_empty());
        assert!(s.set_global("capability-test", "ready", json!(true)).is_err());
    }

    #[test]
    fn a_published_list_keeps_its_order_within_its_limits() {
        let s = store();
        s.publish_list("capability-test", "picks", vec!["b".into(), "a".into()]).unwrap();
        assert_eq!(s.snapshot().get_list("capability-test", "picks"), Some(&["b".to_owned(), "a".to_owned()][..]));
        assert!(s.publish_list("capability-test", "Picks", vec![]).is_err());
        assert!(s.publish_list("capability-test", "picks", vec!["k".into(); MAX_GAME_LIST_LEN + 1]).is_err());
        s.publish_list("capability-test", "picks", Vec::new()).unwrap();
        assert_eq!(s.snapshot().get_list("capability-test", "picks"), None, "an empty list clears it");
    }
}
