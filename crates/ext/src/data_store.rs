//! Published snapshot store for general extensions ([`ExtDataStore`]).
//!
//! Extensions publish typed values declared in their manifest's `[[data]]`
//! section (global values, per-game values, and named game lists for shelves).
//! Every write is validated against the extension's schema (scope, type, enum
//! variants, colour syntax, and <= 64 KiB per entry) and atomically swaps in a
//! new immutable [`Arc<ExtSnapshot>`] with a monotonically increasing `epoch`,
//! allowing 0 ms lock-free-style reads from GPUI render paths without any
//! dependency on `heronite-themes` or GPUI.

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
    /// Monotonically incremented on every change (used for cheap UI diffing).
    pub epoch: u64,
    /// Installed and registered extension IDs.
    pub installed_ids: BTreeSet<String>,
    /// Global values keyed by `"<ext>.<key>"`.
    pub global: BTreeMap<String, Value>,
    /// Per-game values keyed by `(game_key, "<ext>.<key>")`.
    pub game: BTreeMap<(String, String), Value>,
    /// Published ordered game lists keyed by `"<ext>.<list>"` (Console shelves, PlayNext, etc.).
    pub game_lists: BTreeMap<String, Vec<String>>,
    /// Global hex colour strings (`#rrggbb` / `#rrggbbaa`) keyed by `"<ext>.<key>"`.
    pub colors: BTreeMap<String, String>,
    /// Per-game hex colour strings keyed by `(game_key, "<ext>.<key>")`.
    pub game_colors: BTreeMap<(String, String), String>,
    /// Pre-derived card badges per `game_key` (capped at [`MAX_CARD_BADGES_PER_GAME`]).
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
    use crate::fixtures::{ANIKI_HELPER, BACKLOGGD_STATUS};
    use crate::manifest::parse;

    #[test]
    fn bumps_epoch_validates_schema_and_derives_card_badges() {
        let store = ExtDataStore::new();
        assert_eq!(store.epoch(), 0);

        let backloggd = parse(BACKLOGGD_STATUS).unwrap();
        let aniki = parse(ANIKI_HELPER).unwrap();
        store.register_manifest(&backloggd);
        store.register_manifest(&aniki);
        assert_eq!(store.epoch(), 2);

        // Global number + color + enum validation.
        let e1 = store.set_global("aniki-helper", "stats.month_h", json!(42.5)).unwrap();
        assert!(e1 > 2);
        assert!(store.set_global("aniki-helper", "stats.month_h", json!("not-a-number")).is_err());
        assert!(store.set_global("aniki-helper", "unknown_key", json!(1)).is_err());
        assert!(store.set_global("backloggd-status", "playing", json!(true)).is_err(), "wrong scope");

        // Game-scoped enum & color validation.
        store.set_game("backloggd-status", "steam:100", "played", json!("completed")).unwrap();
        assert!(store.set_game("backloggd-status", "steam:100", "played", json!("invalid-enum")).is_err());
        store.set_game("aniki-helper", "steam:100", "accent", json!("#33aaFF")).unwrap();
        assert!(store.set_game("aniki-helper", "steam:100", "accent", json!("red")).is_err());

        // Oversized entry (> 64 KiB) rejected.
        assert!(matches!(
            store.set_game("backloggd-status", "steam:100", "slug", json!("a".repeat(MAX_DATA_ENTRY_BYTES + 1))),
            Err(ExtError::Quota(_))
        ));

        // Card badge derivation: backloggd-status.playing has expose=true -> produces badge.
        // aniki-helper.has_update has expose=false -> produces a badge too.
        store.set_game("backloggd-status", "steam:100", "playing", json!(true)).unwrap();
        store.set_game("aniki-helper", "steam:100", "has_update", json!(true)).unwrap();

        // Publish a game list for a console shelf.
        store.publish_list("aniki-helper", "suggested", vec!["steam:100".into(), "gog:200".into()]).unwrap();

        let snap = store.snapshot();
        assert!(snap.installed_ids.contains("backloggd-status"));
        assert_eq!(snap.get_global("aniki-helper", "stats.month_h"), Some(&json!(42.5)));
        assert_eq!(snap.colors_for(Some("steam:100")).get("aniki-helper.accent").map(String::as_str), Some("#33aaff"));
        assert_eq!(snap.get_list("aniki-helper", "suggested"), Some(&["steam:100".to_owned(), "gog:200".to_owned()][..]));

        // A badge reads its key whether or not it is `expose`d to themes: aniki-helper's
        // `has_update` (expose = false) shows too.
        let badges = snap.card_badges("steam:100");
        assert_eq!(badges.len(), 2);
        assert_eq!(badges[0].ext_id, "aniki-helper");
        assert_eq!(badges[0].text, "Updated");
        assert_eq!(badges[1].ext_id, "backloggd-status");
        assert_eq!(badges[1].text, "Playing");
        assert_eq!(badges[1].icon.as_deref(), Some("play"));
        assert_eq!(badges[1].tone, Tone::Accent);
    }

    #[test]
    fn card_badges_are_capped_at_three_per_game() {
        let manifest_toml = r#"
api = 1
id = "multi-badge"
name = "Multi Badge"
version = "1.0.0"
author = "Tests"
main = "main.js"

[[data]]
key = "b1"
scope = "game"
type = "bool"
expose = true

[[data]]
key = "b2"
scope = "game"
type = "bool"
expose = true

[[data]]
key = "b3"
scope = "game"
type = "bool"
expose = true

[[data]]
key = "b4"
scope = "game"
type = "bool"
expose = true

[contributes]
card_badges = [
  { from = "b1", when = "true", tone = "accent", text = "One" },
  { from = "b2", when = "true", tone = "success", text = "Two" },
  { from = "b3", when = "true", tone = "warning", text = "Three" },
  { from = "b4", when = "true", tone = "danger", text = "Four" },
]
"#;
        let m = parse(manifest_toml).unwrap();
        let store = ExtDataStore::new();
        store.register_manifest(&m);
        for k in ["b1", "b2", "b3", "b4"] {
            store.set_game("multi-badge", "g1", k, json!(true)).unwrap();
        }
        let badges = store.snapshot().card_badges("g1");
        assert_eq!(badges.len(), MAX_CARD_BADGES_PER_GAME);
    }
}
