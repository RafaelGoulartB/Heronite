//! Published snapshot store for general extensions ([`ExtDataStore`]).
//!
//! The snapshot's maps are shared between snapshots (`Arc`): a write changes
//! the one map it touches, in place while no reader holds the snapshot
//! before it, and copies that map once after a reader took one. A write that
//! changes nothing keeps the snapshot and its epoch.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::{shown, CardBadge, DataKey, DataScope, DataType, Manifest, Tone};
use crate::ExtError;

/// Maximum serialized byte size of a single published `[[data]]` entry (64 KiB).
pub const MAX_DATA_ENTRY_BYTES: usize = 64 * 1024;
/// Maximum number of extension badges rendered on a single game card.
pub const MAX_CARD_BADGES_PER_GAME: usize = 3;
/// Maximum game keys in a single published game list.
pub const MAX_GAME_LIST_LEN: usize = 500;
/// Maximum game-scoped values one extension keeps published at a time.
pub const MAX_GAME_VALUES_PER_EXT: usize = 100_000;
/// Maximum values in one [`ExtDataStore::set_many`] call (global values, game
/// values and list entries each count).
pub const MAX_SET_MANY_VALUES: usize = 20_000;
/// Maximum bytes of a game key.
const MAX_GAME_KEY_LEN: usize = 256;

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
///
/// The maps are shared with the snapshots before and after it: cloning a
/// snapshot is cheap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtSnapshot {
    /// Bumped by every write that changed something.
    pub epoch: u64,
    /// The `epoch` of the last change to global values and colours (or to the installed extensions).
    pub global_epoch: u64,
    /// The `epoch` of the last change to game values, game colours and card badges (or to the installed extensions).
    pub game_epoch: u64,
    /// The `epoch` of the last change to the published lists (or to the installed extensions).
    pub lists_epoch: u64,
    pub installed_ids: BTreeSet<String>,
    pub global: Arc<BTreeMap<String, Value>>,
    pub game: Arc<BTreeMap<(String, String), Value>>,
    pub game_lists: Arc<BTreeMap<String, Vec<String>>>,
    pub colors: Arc<BTreeMap<String, String>>,
    pub game_colors: Arc<BTreeMap<(String, String), String>>,
    badges_by_game: Arc<BTreeMap<String, Vec<ExtCardBadge>>>,
}

impl ExtSnapshot {
    /// Returns the card badges for `game_key` (derived from game-scoped keys and manifest `contributes.card_badges`, capped at 3).
    pub fn card_badges(&self, game_key: &str) -> Vec<ExtCardBadge> {
        self.badges_by_game.get(game_key).cloned().unwrap_or_default()
    }

    /// Returns all `"<ext>.<key>" -> Value` entries for `game_key` (for cheap
    /// conversion into theme `ExtThemeData` in `app`).
    pub fn game_values_for(&self, game_key: &str) -> BTreeMap<String, Value> {
        of_game(&self.game, game_key).map(|(k, v)| (k.to_owned(), v.clone())).collect()
    }

    /// Returns merged global + optional per-game hex colours keyed by `"<ext>.<key>"`.
    pub fn colors_for(&self, game_key: Option<&str>) -> BTreeMap<String, String> {
        let mut out = (*self.colors).clone();
        if let Some(gk) = game_key {
            out.extend(of_game(&self.game_colors, gk).map(|(k, hex)| (k.to_owned(), hex.clone())));
        }
        out
    }

    /// Returns only `game_key`'s own hex colours keyed by `"<ext>.<key>"` (a range lookup; the global ones are [`Self::colors`]).
    pub fn game_colors_for(&self, game_key: &str) -> BTreeMap<String, String> {
        of_game(&self.game_colors, game_key).map(|(k, hex)| (k.to_owned(), hex.clone())).collect()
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

/// The entries of `game_key` in a map keyed `(game_key, "<ext>.<key>")`, as
/// `("<ext>.<key>", value)`: a range over that game only.
fn of_game<'a, V>(map: &'a BTreeMap<(String, String), V>, game_key: &'a str) -> impl Iterator<Item = (&'a str, &'a V)> + 'a {
    map.range((game_key.to_owned(), String::new())..).take_while(move |((gk, _), _)| gk == game_key).map(|((_, k), v)| (k.as_str(), v))
}

/// Many values of one extension published at once ([`ExtDataStore::set_many`]).
#[derive(Debug, Clone, Default)]
pub struct DataBatch {
    /// Global keys: `null` clears one.
    pub global: BTreeMap<String, Value>,
    /// Game-scoped keys per game key: `null` clears one.
    pub games: BTreeMap<String, BTreeMap<String, Value>>,
    /// Lists by id, as `publish_list` takes them: an empty one removes the list.
    pub lists: BTreeMap<String, Vec<String>>,
    /// Game-scoped keys cleared for every game `games` does not give that key.
    pub replace: BTreeSet<String>,
}

impl DataBatch {
    /// How many values the batch carries: each global value, game value and
    /// list entry (an empty list counts as one).
    pub fn value_count(&self) -> usize {
        self.global.len()
            + self.games.values().map(BTreeMap::len).sum::<usize>()
            + self.lists.values().map(|l| l.len().max(1)).sum::<usize>()
    }
}

struct Inner {
    schemas: BTreeMap<String, RegisteredExt>,
    current: Arc<ExtSnapshot>,
    /// Game-scoped values published per extension (for [`MAX_GAME_VALUES_PER_EXT`]).
    game_counts: BTreeMap<String, usize>,
}

/// The scopes a write changed, and how many values and lists.
#[derive(Default)]
struct Changes {
    global: bool,
    game: bool,
    lists: bool,
    count: usize,
}

impl Changes {
    fn any(&self) -> bool {
        self.global || self.game || self.lists
    }
}

impl Inner {
    /// Bumps the epoch, and the epoch of each scope `changes` touched, once
    /// for the whole write; answers the current epoch when nothing changed.
    fn finish(&mut self, changes: &Changes) -> u64 {
        if !changes.any() {
            return self.current.epoch;
        }
        let next = Arc::make_mut(&mut self.current);
        next.epoch = next.epoch.saturating_add(1);
        if changes.global {
            next.global_epoch = next.epoch;
        }
        if changes.game {
            next.game_epoch = next.epoch;
        }
        if changes.lists {
            next.lists_epoch = next.epoch;
        }
        next.epoch
    }

    fn game_count(&self, ext_id: &str) -> usize {
        self.game_counts.get(ext_id).copied().unwrap_or(0)
    }

    /// Sets (or with `null` clears) global `full_key`; whether it changed.
    fn put_global(&mut self, full_key: &str, value: Value, color: bool) -> bool {
        if value.is_null() {
            if !self.current.global.contains_key(full_key) {
                return false;
            }
            let next = Arc::make_mut(&mut self.current);
            Arc::make_mut(&mut next.global).remove(full_key);
            if next.colors.contains_key(full_key) {
                Arc::make_mut(&mut next.colors).remove(full_key);
            }
            return true;
        }
        if self.current.global.get(full_key) == Some(&value) {
            return false;
        }
        let next = Arc::make_mut(&mut self.current);
        if let Some(hex) = value.as_str().filter(|_| color) {
            Arc::make_mut(&mut next.colors).insert(full_key.to_owned(), hex.to_ascii_lowercase());
        }
        Arc::make_mut(&mut next.global).insert(full_key.to_owned(), value);
        true
    }

    /// Sets (or with `null` clears) `(game_key, "<ext_id>.<key>")`, keeping
    /// the extension's count; whether it changed. Badges are left to
    /// [`Inner::refresh_badges`].
    fn put_game(&mut self, ext_id: &str, map_key: (String, String), value: Value, color: bool) -> bool {
        let present = self.current.game.get(&map_key);
        if value.is_null() {
            if present.is_none() {
                return false;
            }
            let next = Arc::make_mut(&mut self.current);
            Arc::make_mut(&mut next.game).remove(&map_key);
            if next.game_colors.contains_key(&map_key) {
                Arc::make_mut(&mut next.game_colors).remove(&map_key);
            }
            if let Some(n) = self.game_counts.get_mut(ext_id) {
                *n = n.saturating_sub(1);
            }
            return true;
        }
        if present == Some(&value) {
            return false;
        }
        let added = present.is_none();
        let next = Arc::make_mut(&mut self.current);
        if let Some(hex) = value.as_str().filter(|_| color) {
            Arc::make_mut(&mut next.game_colors).insert(map_key.clone(), hex.to_ascii_lowercase());
        }
        Arc::make_mut(&mut next.game).insert(map_key, value);
        if added {
            *self.game_counts.entry(ext_id.to_owned()).or_default() += 1;
        }
        true
    }

    /// Sets (or when empty removes) list `full_key`; whether it changed.
    fn put_list(&mut self, full_key: &str, game_keys: Vec<String>) -> bool {
        if game_keys.is_empty() {
            if !self.current.game_lists.contains_key(full_key) {
                return false;
            }
            Arc::make_mut(&mut Arc::make_mut(&mut self.current).game_lists).remove(full_key);
            return true;
        }
        if self.current.game_lists.get(full_key) == Some(&game_keys) {
            return false;
        }
        Arc::make_mut(&mut Arc::make_mut(&mut self.current).game_lists).insert(full_key.to_owned(), game_keys);
        true
    }

    /// Derives the card badges of `game_key` again (after its values changed).
    fn refresh_badges(&mut self, game_key: &str) {
        let badges = badges_for(&self.schemas, &self.current.game, game_key);
        let same = match self.current.badges_by_game.get(game_key) {
            Some(now) => *now == badges,
            None => badges.is_empty(),
        };
        if same {
            return;
        }
        let map = Arc::make_mut(&mut Arc::make_mut(&mut self.current).badges_by_game);
        if badges.is_empty() {
            map.remove(game_key);
        } else {
            map.insert(game_key.to_owned(), badges);
        }
    }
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
        Self {
            inner: RwLock::new(Inner { schemas: BTreeMap::new(), current: Arc::new(ExtSnapshot::default()), game_counts: BTreeMap::new() }),
        }
    }

    /// Returns a cheap `Arc` clone of the latest immutable snapshot (0 ms on UI thread).
    pub fn snapshot(&self) -> Arc<ExtSnapshot> {
        self.inner.read().current.clone()
    }

    /// Current monotonic snapshot epoch.
    pub fn epoch(&self) -> u64 {
        self.inner.read().current.epoch
    }

    /// The epoch of the last change to global values and colours ([`ExtSnapshot::global_epoch`]).
    pub fn global_epoch(&self) -> u64 {
        self.inner.read().current.global_epoch
    }

    /// The epochs of the last change to global values and to game values ([`ExtSnapshot::global_epoch`], [`ExtSnapshot::game_epoch`]), read at once.
    pub fn scope_epochs(&self) -> (u64, u64) {
        let guard = self.inner.read();
        (guard.current.global_epoch, guard.current.game_epoch)
    }

    /// Registers an extension's manifest schema and marks it installed in the snapshot.
    pub fn register_manifest(&self, manifest: &Manifest) {
        let mut guard = self.inner.write();
        let data_keys = manifest.data.iter().map(|d| (d.key.clone(), d.clone())).collect();
        guard.schemas.insert(manifest.id.clone(), RegisteredExt { data_keys, card_badges: manifest.contributes.card_badges.clone() });
        let inner = &mut *guard;
        let next = Arc::make_mut(&mut inner.current);
        next.installed_ids.insert(manifest.id.clone());
        recompute_badges(&inner.schemas, next);
        bump_all(next);
    }

    /// Unregisters an extension and removes all of its published values from the snapshot.
    pub fn unregister(&self, ext_id: &str) {
        let mut guard = self.inner.write();
        guard.schemas.remove(ext_id);
        guard.game_counts.remove(ext_id);
        let prefix = format!("{ext_id}.");
        let inner = &mut *guard;
        let next = Arc::make_mut(&mut inner.current);
        next.installed_ids.remove(ext_id);
        retain_shared(&mut next.global, |k| !k.starts_with(&prefix));
        retain_shared(&mut next.game, |(_, k)| !k.starts_with(&prefix));
        retain_shared(&mut next.game_lists, |k| !k.starts_with(&prefix));
        retain_shared(&mut next.colors, |k| !k.starts_with(&prefix));
        retain_shared(&mut next.game_colors, |(_, k)| !k.starts_with(&prefix));
        recompute_badges(&inner.schemas, next);
        bump_all(next);
    }

    /// Publishes or clears (`Value::Null`) a global `[[data]]` key for `ext_id`.
    pub fn set_global(&self, ext_id: &str, key: &str, value: Value) -> Result<u64, ExtError> {
        let mut guard = self.inner.write();
        let spec = lookup_key(&guard.schemas, ext_id, key, DataScope::Global)?;
        if !value.is_null() {
            validate_value(spec, &value)?;
        }
        let color = spec.kind == DataType::Color;
        let changed = guard.put_global(&format!("{ext_id}.{key}"), value, color);
        Ok(guard.finish(&Changes { global: changed, ..Changes::default() }))
    }

    /// Publishes or clears (`Value::Null`) a game-scoped `[[data]]` key for `(ext_id, game_key)`.
    pub fn set_game(&self, ext_id: &str, game_key: &str, key: &str, value: Value) -> Result<u64, ExtError> {
        check_game_key(game_key)?;
        let mut guard = self.inner.write();
        let spec = lookup_key(&guard.schemas, ext_id, key, DataScope::Game)?;
        if !value.is_null() {
            validate_value(spec, &value)?;
        }
        let color = spec.kind == DataType::Color;
        let map_key = (game_key.to_owned(), format!("{ext_id}.{key}"));
        if !value.is_null() && !guard.current.game.contains_key(&map_key) && guard.game_count(ext_id) >= MAX_GAME_VALUES_PER_EXT {
            return Err(over_game_cap(ext_id));
        }
        let changed = guard.put_game(ext_id, map_key, value, color);
        if changed {
            guard.refresh_badges(game_key);
        }
        Ok(guard.finish(&Changes { game: changed, ..Changes::default() }))
    }

    /// Publishes an ordered list of game keys under `"<ext>.<list>"` (e.g. for Console shelves).
    pub fn publish_list(&self, ext_id: &str, list_id: &str, game_keys: Vec<String>) -> Result<u64, ExtError> {
        validate_list(list_id, &game_keys)?;
        let mut guard = self.inner.write();
        if !guard.schemas.contains_key(ext_id) {
            return Err(ExtError::NotInstalled(ext_id.to_owned()));
        }
        let changed = guard.put_list(&format!("{ext_id}.{list_id}"), game_keys);
        Ok(guard.finish(&Changes { lists: changed, ..Changes::default() }))
    }

    /// Publishes many values and lists of `ext_id` at once: all of `batch` is
    /// checked first as the single calls check it, and nothing is published
    /// when any of it is refused. One epoch for the whole batch (none when it
    /// changed nothing). Answers the epoch and how many values and lists changed.
    pub fn set_many(&self, ext_id: &str, batch: DataBatch) -> Result<(u64, usize), ExtError> {
        let total = batch.value_count();
        if total > MAX_SET_MANY_VALUES {
            return Err(ExtError::Quota(format!(
                "data.setMany takes at most {MAX_SET_MANY_VALUES} values in one call (got {total}): split the call"
            )));
        }
        let mut guard = self.inner.write();
        if !guard.schemas.contains_key(ext_id) {
            return Err(ExtError::NotInstalled(ext_id.to_owned()));
        }

        let mut global_colors = BTreeSet::new();
        for (key, value) in &batch.global {
            let at = format!("global.{}", shown(key));
            let spec = lookup_key(&guard.schemas, ext_id, key, DataScope::Global).map_err(|e| within(&at, e))?;
            if !value.is_null() {
                validate_value(spec, value).map_err(|e| within(&at, e))?;
            }
            if spec.kind == DataType::Color {
                global_colors.insert(key.clone());
            }
        }
        let mut game_colors = BTreeSet::new();
        let mut count = guard.game_count(ext_id);
        for (game_key, values) in &batch.games {
            check_game_key(game_key).map_err(|e| within(&format!("games[\"{}\"]", shown(game_key)), e))?;
            for (key, value) in values {
                let at = format!("games[\"{}\"].{}", shown(game_key), shown(key));
                let spec = lookup_key(&guard.schemas, ext_id, key, DataScope::Game).map_err(|e| within(&at, e))?;
                if !value.is_null() {
                    validate_value(spec, value).map_err(|e| within(&at, e))?;
                }
                if spec.kind == DataType::Color {
                    game_colors.insert(key.clone());
                }
                let present = guard.current.game.contains_key(&(game_key.clone(), format!("{ext_id}.{key}")));
                match (present, value.is_null()) {
                    (false, false) => count += 1,
                    (true, true) => count = count.saturating_sub(1),
                    _ => {}
                }
            }
        }
        for key in &batch.replace {
            let at = format!("replace: \"{}\"", shown(key));
            lookup_key(&guard.schemas, ext_id, key, DataScope::Game).map_err(|e| within(&at, e))?;
        }
        for (list_id, game_keys) in &batch.lists {
            validate_list(list_id, game_keys).map_err(|e| within(&format!("lists[\"{}\"]", shown(list_id)), e))?;
        }
        // The values `replace` clears: published under one of its keys for a
        // game the batch does not give that key.
        let prefix = format!("{ext_id}.");
        let stale: Vec<(String, String)> = if batch.replace.is_empty() {
            Vec::new()
        } else {
            guard
                .current
                .game
                .keys()
                .filter(|(game_key, full)| {
                    full.strip_prefix(&prefix)
                        .is_some_and(|key| batch.replace.contains(key) && !batch.games.get(game_key).is_some_and(|v| v.contains_key(key)))
                })
                .cloned()
                .collect()
        };
        count = count.saturating_sub(stale.len());
        if count > MAX_GAME_VALUES_PER_EXT {
            return Err(over_game_cap(ext_id));
        }

        let mut changes = Changes::default();
        let mut touched = BTreeSet::new();
        for (game_key, full) in stale {
            if guard.put_game(ext_id, (game_key.clone(), full), Value::Null, false) {
                changes.count += 1;
                touched.insert(game_key);
            }
        }
        for (key, value) in batch.global {
            let color = global_colors.contains(&key);
            if guard.put_global(&format!("{prefix}{key}"), value, color) {
                changes.count += 1;
                changes.global = true;
            }
        }
        for (game_key, values) in batch.games {
            let mut changed = false;
            for (key, value) in values {
                let color = game_colors.contains(&key);
                if guard.put_game(ext_id, (game_key.clone(), format!("{prefix}{key}")), value, color) {
                    changes.count += 1;
                    changed = true;
                }
            }
            if changed {
                touched.insert(game_key);
            }
        }
        for (list_id, game_keys) in batch.lists {
            if guard.put_list(&format!("{prefix}{list_id}"), game_keys) {
                changes.count += 1;
                changes.lists = true;
            }
        }
        changes.game = !touched.is_empty();
        for game_key in &touched {
            guard.refresh_badges(game_key);
        }
        let epoch = guard.finish(&changes);
        Ok((epoch, changes.count))
    }
}

/// Marks every scope changed (an extension came or went).
fn bump_all(next: &mut ExtSnapshot) {
    next.epoch = next.epoch.saturating_add(1);
    next.global_epoch = next.epoch;
    next.game_epoch = next.epoch;
    next.lists_epoch = next.epoch;
}

/// `map.retain(keep)`, copying a shared map only when something goes.
fn retain_shared<K: Clone + Ord, V: Clone>(map: &mut Arc<BTreeMap<K, V>>, keep: impl Fn(&K) -> bool) {
    if map.keys().all(&keep) {
        return;
    }
    Arc::make_mut(map).retain(|k, _| keep(k));
}

/// `err` with `at` (where in a batch) in front of its message.
fn within(at: &str, err: ExtError) -> ExtError {
    match err {
        ExtError::Permission(m) => ExtError::Permission(format!("{at}: {m}")),
        ExtError::Quota(m) => ExtError::Quota(format!("{at}: {m}")),
        other => other,
    }
}

fn over_game_cap(ext_id: &str) -> ExtError {
    ExtError::Quota(format!("extension \"{}\" publishes more than 100,000 values for games", shown(ext_id)))
}

fn check_game_key(game_key: &str) -> Result<(), ExtError> {
    if game_key.trim().is_empty() || game_key.len() > MAX_GAME_KEY_LEN {
        return Err(ExtError::Permission("invalid game key".into()));
    }
    Ok(())
}

fn validate_list(list_id: &str, game_keys: &[String]) -> Result<(), ExtError> {
    if !crate::library_views::is_list_id(list_id) {
        return Err(ExtError::Permission(format!("invalid list id \"{}\"", shown(list_id))));
    }
    if game_keys.len() > MAX_GAME_LIST_LEN {
        return Err(ExtError::Quota(format!("published list exceeds {MAX_GAME_LIST_LEN} games")));
    }
    let encoded_len: usize = game_keys.iter().map(|s| s.len() + 3).sum();
    if encoded_len > MAX_DATA_ENTRY_BYTES {
        return Err(ExtError::Quota(format!("published list exceeds {MAX_DATA_ENTRY_BYTES} bytes")));
    }
    Ok(())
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
        .ok_or_else(|| ExtError::Permission(format!("extension \"{ext_id}\" does not declare [[data]] key \"{}\"", shown(key))))?;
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
                return Err(ExtError::Permission(format!("data \"{}\": \"{}\" is not one of {:?}", spec.key, shown(s), spec.values)));
            }
        }
        DataType::Color => {
            let Some(s) = value.as_str() else {
                return Err(ExtError::Permission(format!("data \"{}\" expects a hex color string", spec.key)));
            };
            if !is_hex_color(s) {
                return Err(ExtError::Permission(format!("data \"{}\": \"{}\" is not #rrggbb or #rrggbbaa", spec.key, shown(s))));
            }
        }
        DataType::Status => {
            const TONES: [&str; 7] = ["neutral", "accent", "info", "success", "warning", "danger", "muted"];
            let bad = |why: &str| Err(ExtError::Permission(format!("data \"{}\" expects {{ tone, text }}: {why}", spec.key)));
            let Some(map) = value.as_object() else { return bad("not an object") };
            if let Some(extra) = map.keys().find(|k| *k != "tone" && *k != "text") {
                return bad(&format!("no field \"{}\"", shown(extra)));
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

/// The card badges of `game_key`, as its values in `game` and the manifests' `contributes.card_badges` make them.
fn badges_for(schemas: &BTreeMap<String, RegisteredExt>, game: &BTreeMap<(String, String), Value>, game_key: &str) -> Vec<ExtCardBadge> {
    let mut badges = Vec::new();
    for (ext_id, reg) in schemas {
        for spec in &reg.card_badges {
            let Some(data_key) = reg.data_keys.get(&spec.from) else { continue };
            // A badge reads a game-scoped key whether or not it is exposed
            // (`expose` is about other extensions' scripts).
            if data_key.scope != DataScope::Game {
                continue;
            }
            let full = format!("{ext_id}.{}", spec.from);
            let Some(val) = game.get(&(game_key.to_owned(), full)) else { continue };
            if !badge_matches(val, spec.when.as_deref()) {
                continue;
            }
            let text = spec.text.clone().unwrap_or_else(|| match val {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => spec.from.clone(),
            });
            badges.push(ExtCardBadge { ext_id: ext_id.clone(), key: spec.from.clone(), icon: spec.icon.clone(), tone: spec.tone, text });
            if badges.len() >= MAX_CARD_BADGES_PER_GAME {
                return badges;
            }
        }
    }
    badges
}

/// Derives every game's card badges again (an extension came or went).
fn recompute_badges(schemas: &BTreeMap<String, RegisteredExt>, snapshot: &mut ExtSnapshot) {
    let mut by_game: BTreeMap<String, Vec<ExtCardBadge>> = BTreeMap::new();
    if schemas.values().any(|r| !r.card_badges.is_empty()) {
        let game_keys: BTreeSet<&str> = snapshot.game.keys().map(|(gk, _)| gk.as_str()).collect();
        for gk in game_keys {
            let badges = badges_for(schemas, &snapshot.game, gk);
            if !badges.is_empty() {
                by_game.insert(gk.to_owned(), badges);
            }
        }
    }
    if *snapshot.badges_by_game != by_game {
        snapshot.badges_by_game = Arc::new(by_game);
    }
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
        let own = snap.game_colors_for("sideload_a");
        assert_eq!((own.len(), own.get("capability-test.tint").map(String::as_str)), (1, Some("#112233")), "its own colours only");
        assert!(snap.game_colors_for("sideload_b").is_empty());
        assert_eq!(s.scope_epochs(), (snap.global_epoch, snap.game_epoch));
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

    #[test]
    fn many_writes_do_not_copy_the_whole_store_each() {
        // Guards against a copy of every map per write: 12,000 writes with a
        // reader holding a snapshot now and then finish in well under a
        // second; a copy per write takes far longer than the limit.
        let s = store();
        let started = std::time::Instant::now();
        let mut held = Vec::new();
        for i in 0..4_000 {
            let game = format!("game_{i}");
            s.set_game("capability-test", &game, "tier", json!(if i % 2 == 0 { "gold" } else { "silver" })).unwrap();
            s.set_game("capability-test", &game, "mood", json!("calm")).unwrap();
            s.set_game("capability-test", &game, "tint", json!("#112233")).unwrap();
            if i % 133 == 0 {
                held.push(s.snapshot());
            }
        }
        let elapsed = started.elapsed();
        assert!(elapsed < std::time::Duration::from_secs(5), "12,000 writes took {elapsed:?}");
        let snap = s.snapshot();
        assert_eq!(snap.game.len(), 12_000);
        assert_eq!(snap.card_badges("game_0").len(), 1);
        assert!(snap.card_badges("game_1").is_empty());
        assert_eq!(held[0].game.len(), 3, "a snapshot taken before stays as it was");
    }

    #[test]
    fn a_write_that_changes_nothing_keeps_the_epoch_and_the_snapshot() {
        let s = store();
        let e = s.set_global("capability-test", "ready", json!(true)).unwrap();
        let before = s.snapshot();
        assert_eq!(s.set_global("capability-test", "ready", json!(true)).unwrap(), e);
        assert_eq!(s.set_global("capability-test", "accent", Value::Null).unwrap(), e, "clearing what is not there");
        let g = s.set_game("capability-test", "a", "tier", json!("gold")).unwrap();
        assert_eq!(g, e + 1);
        assert_eq!(s.set_game("capability-test", "a", "tier", json!("gold")).unwrap(), g);
        assert_eq!(s.set_game("capability-test", "b", "tier", Value::Null).unwrap(), g);
        let l = s.publish_list("capability-test", "picks", vec!["a".into()]).unwrap();
        assert_eq!(s.publish_list("capability-test", "picks", vec!["a".into()]).unwrap(), l);
        assert_eq!(s.publish_list("capability-test", "other", Vec::new()).unwrap(), l);
        assert_eq!(s.epoch(), l);
        assert!(Arc::ptr_eq(&before.global, &s.snapshot().global), "the global map is still the same one");
        let after = s.snapshot();
        assert!(Arc::ptr_eq(&after, &s.snapshot()), "an unchanged write keeps the snapshot");
        s.set_global("capability-test", "ready", json!(true)).unwrap();
        assert!(Arc::ptr_eq(&after, &s.snapshot()));
    }

    #[test]
    fn each_scope_has_its_own_epoch() {
        let s = store();
        let start = s.snapshot();
        assert_eq!((start.global_epoch, start.game_epoch, start.lists_epoch), (start.epoch, start.epoch, start.epoch));
        let e = s.set_global("capability-test", "ready", json!(true)).unwrap();
        let snap = s.snapshot();
        assert_eq!((snap.global_epoch, snap.game_epoch, snap.lists_epoch), (e, start.epoch, start.epoch));
        assert_eq!(s.global_epoch(), e);
        let g = s.set_game("capability-test", "a", "tier", json!("gold")).unwrap();
        let snap = s.snapshot();
        assert_eq!((snap.global_epoch, snap.game_epoch, snap.lists_epoch), (e, g, start.epoch));
        let l = s.publish_list("capability-test", "picks", vec!["a".into()]).unwrap();
        let snap = s.snapshot();
        assert_eq!((snap.global_epoch, snap.game_epoch, snap.lists_epoch, snap.epoch), (e, g, l, l));
        s.unregister("capability-test");
        let snap = s.snapshot();
        assert_eq!((snap.global_epoch, snap.game_epoch, snap.lists_epoch), (snap.epoch, snap.epoch, snap.epoch));
    }

    #[test]
    fn a_games_values_are_its_own_and_not_its_neighbours() {
        let s = store();
        for game in ["a", "a2", "ab", "b", ""] {
            if game.is_empty() {
                continue;
            }
            s.set_game("capability-test", game, "tier", json!(format!("t-{game}"))).unwrap();
            s.set_game("capability-test", game, "tint", json!("#112233")).unwrap();
        }
        s.set_game("capability-test", "a", "mood", json!("busy")).unwrap();
        let snap = s.snapshot();
        let a = snap.game_values_for("a");
        assert_eq!(a.len(), 3);
        assert_eq!(a["capability-test.tier"], json!("t-a"));
        assert_eq!(snap.game_values_for("a2").len(), 2);
        assert_eq!(snap.game_values_for("ab")["capability-test.tier"], json!("t-ab"));
        assert!(snap.game_values_for("").is_empty() && snap.game_values_for("a1").is_empty() && snap.game_values_for("c").is_empty());
        s.set_game("capability-test", "a2", "tint", json!("#445566")).unwrap();
        let snap = s.snapshot();
        assert_eq!(snap.colors_for(Some("a"))["capability-test.tint"], "#112233");
        assert_eq!(snap.colors_for(Some("a2"))["capability-test.tint"], "#445566");
        assert!(!snap.colors_for(Some("a1")).contains_key("capability-test.tint"));
    }

    #[test]
    fn a_write_changes_that_games_badges_only() {
        let s = store();
        s.set_game("capability-test", "a", "tier", json!("gold")).unwrap();
        s.set_game("capability-test", "b", "tier", json!("gold")).unwrap();
        s.set_game("capability-test", "a", "tier", json!("silver")).unwrap();
        let snap = s.snapshot();
        assert!(snap.card_badges("a").is_empty());
        assert_eq!(snap.card_badges("b")[0].text, "gold");
        s.set_game("capability-test", "a", "tier", json!("gold")).unwrap();
        assert_eq!(s.snapshot().card_badges("a").len(), 1);

        // Another extension's badges come and go with it.
        let other = MANIFEST.replace("id = \"capability-test\"", "id = \"second\"");
        s.register_manifest(&crate::manifest::parse(&other).unwrap());
        s.set_game("second", "b", "tier", json!("gold")).unwrap();
        assert_eq!(s.snapshot().card_badges("b").len(), 2);
        s.unregister("second");
        let snap = s.snapshot();
        assert_eq!(snap.card_badges("b").len(), 1);
        assert_eq!(snap.card_badges("a").len(), 1);
        s.register_manifest(&crate::manifest::parse(&other).unwrap());
        assert_eq!(s.snapshot().card_badges("b").len(), 1, "a registered extension with nothing published adds no badge");
    }

    fn batch_of(games: &[(&str, &str, Value)]) -> DataBatch {
        let mut b = DataBatch::default();
        for (game, key, value) in games {
            b.games.entry((*game).to_owned()).or_default().insert((*key).to_owned(), value.clone());
        }
        b
    }

    #[test]
    fn set_many_publishes_everything_in_one_epoch() {
        let s = store();
        let before = s.epoch();
        let mut b = batch_of(&[("a", "tier", json!("gold")), ("a", "tint", json!("#AABBCC")), ("b", "mood", json!("calm"))]);
        b.global.insert("ready".into(), json!(true));
        b.global.insert("accent".into(), json!("#FF0000"));
        b.lists.insert("picks".into(), vec!["b".into(), "a".into()]);
        let (epoch, changed) = s.set_many("capability-test", b.clone()).unwrap();
        assert_eq!(epoch, before + 1, "one epoch for the whole call");
        assert_eq!(changed, 6);
        let snap = s.snapshot();
        assert_eq!((snap.global_epoch, snap.game_epoch, snap.lists_epoch), (epoch, epoch, epoch));
        assert_eq!(snap.get_game("a", "capability-test", "tier"), Some(&json!("gold")));
        assert_eq!(snap.colors_for(Some("a"))["capability-test.tint"], "#aabbcc");
        assert_eq!(snap.colors_for(None)["capability-test.accent"], "#ff0000");
        assert_eq!(snap.get_list("capability-test", "picks"), Some(&["b".to_owned(), "a".to_owned()][..]));
        assert_eq!(snap.card_badges("a").len(), 1);

        assert_eq!(s.set_many("capability-test", b).unwrap(), (epoch, 0), "the same batch again changes nothing");
        let mut only_games = batch_of(&[("b", "mood", json!("busy")), ("a", "tier", Value::Null)]);
        only_games.lists.insert("picks".into(), Vec::new());
        let (e2, changed) = s.set_many("capability-test", only_games).unwrap();
        assert_eq!(changed, 3);
        let snap = s.snapshot();
        assert_eq!((snap.global_epoch, snap.game_epoch, snap.lists_epoch), (epoch, e2, e2));
        assert!(snap.card_badges("a").is_empty() && snap.get_list("capability-test", "picks").is_none());
    }

    #[test]
    fn set_many_publishes_nothing_when_one_value_is_refused() {
        let s = store();
        s.set_game("capability-test", "a", "tier", json!("gold")).unwrap();
        let before = s.snapshot();
        let bad = [
            batch_of(&[("b", "tier", json!("x")), ("c", "mood", json!("angry"))]),
            batch_of(&[("b", "tier", json!("x")), ("c", "ready", json!(true))]),
            batch_of(&[("b", "tier", json!("x")), ("c", "nope", json!(1))]),
            batch_of(&[("b", "tier", json!("x")), (" ", "tier", json!("y"))]),
            batch_of(&[("b", "tier", json!("x".repeat(MAX_DATA_ENTRY_BYTES)))]),
        ];
        for b in bad {
            assert!(s.set_many("capability-test", b).is_err());
        }
        let mut b = batch_of(&[("b", "tier", json!("x"))]);
        b.global.insert("tier".into(), json!("x"));
        assert!(s.set_many("capability-test", b).is_err(), "a game key is not global");
        let mut b = batch_of(&[("b", "tier", json!("x"))]);
        b.lists.insert("Bad".into(), vec!["a".into()]);
        assert!(s.set_many("capability-test", b).is_err());
        let mut b = batch_of(&[("b", "tier", json!("x"))]);
        b.replace.insert("ready".into());
        assert!(s.set_many("capability-test", b).is_err(), "replace names a game-scoped key");
        assert!(s.set_many("not-registered", DataBatch::default()).is_err());
        let err = s.set_many("capability-test", batch_of(&[("b", "tier", json!("x")), ("c", "mood", json!("angry"))])).unwrap_err();
        assert!(err.to_string().contains("games[\"c\"].mood"), "{err}");
        assert!(Arc::ptr_eq(&before, &s.snapshot()), "nothing was published");
    }

    #[test]
    fn set_many_replace_clears_the_games_it_does_not_name() {
        let s = store();
        for game in ["a", "b", "c"] {
            s.set_game("capability-test", game, "tier", json!("gold")).unwrap();
            s.set_game("capability-test", game, "mood", json!("calm")).unwrap();
        }
        let mut b = batch_of(&[("a", "tier", json!("gold")), ("b", "mood", json!("busy"))]);
        b.replace.insert("tier".into());
        let (_, changed) = s.set_many("capability-test", b).unwrap();
        assert_eq!(changed, 3, "b's mood, and the tier of b and c");
        let snap = s.snapshot();
        assert_eq!(snap.get_game("a", "capability-test", "tier"), Some(&json!("gold")));
        assert!(snap.get_game("b", "capability-test", "tier").is_none() && snap.get_game("c", "capability-test", "tier").is_none());
        assert_eq!(snap.get_game("c", "capability-test", "mood"), Some(&json!("calm")), "a key not in replace stays");
        assert_eq!(snap.card_badges("a").len(), 1);
        assert!(snap.card_badges("b").is_empty() && snap.card_badges("c").is_empty());
    }

    #[test]
    fn set_many_has_a_size_limit() {
        let s = store();
        let mut b = DataBatch::default();
        for i in 0..=MAX_SET_MANY_VALUES {
            b.games.entry(format!("g{i}")).or_default().insert("tier".into(), json!("x"));
        }
        let err = s.set_many("capability-test", b).unwrap_err();
        assert!(matches!(err, ExtError::Quota(_)) && err.to_string().contains("split"), "{err}");
        assert_eq!(s.snapshot().game.len(), 0);
        let mut b = DataBatch::default();
        b.lists.insert("picks".into(), vec!["a".into(); MAX_GAME_LIST_LEN]);
        for i in 0..MAX_SET_MANY_VALUES - MAX_GAME_LIST_LEN {
            b.games.entry(format!("g{i}")).or_default().insert("tier".into(), json!("x"));
        }
        assert!(s.set_many("capability-test", b).is_ok(), "list entries count, up to the limit");
    }

    #[test]
    fn an_extension_has_a_limit_of_values_for_games() {
        let s = store();
        let mut b = DataBatch::default();
        for i in 0..MAX_GAME_VALUES_PER_EXT {
            b.games.entry(format!("g{i}")).or_default().insert("tier".into(), json!("x"));
            if (i + 1) % MAX_SET_MANY_VALUES == 0 {
                s.set_many("capability-test", std::mem::take(&mut b)).unwrap();
            }
        }
        s.set_many("capability-test", b).unwrap();
        let full = s.snapshot();
        assert_eq!(full.game.len(), MAX_GAME_VALUES_PER_EXT);
        let err = s.set_game("capability-test", "one_more", "tier", json!("x")).unwrap_err();
        assert!(matches!(err, ExtError::Quota(_)) && err.to_string().contains("100,000"), "{err}");
        assert!(s.set_many("capability-test", batch_of(&[("one_more", "tier", json!("x"))])).is_err());
        assert!(Arc::ptr_eq(&full, &s.snapshot()));
        // Changing a value, or one cleared to make room, is allowed.
        s.set_game("capability-test", "g0", "tier", json!("y")).unwrap();
        let swap = batch_of(&[("g1", "tier", Value::Null), ("one_more", "tier", json!("x"))]);
        assert_eq!(s.set_many("capability-test", swap).unwrap().1, 2);
        s.set_game("capability-test", "g2", "tier", Value::Null).unwrap();
        s.set_game("capability-test", "two_more", "tier", json!("x")).unwrap();
        // Turned off and on, it starts again from nothing.
        s.unregister("capability-test");
        s.register_manifest(&crate::manifest::parse(MANIFEST).unwrap());
        s.set_game("capability-test", "one_more", "tier", json!("x")).unwrap();
    }
}
