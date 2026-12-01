//! What extensions publish, for the render paths ([`theme_data`], [`epoch`])
//! and the summaries of the installed extensions.
//!
//! The data store is kept in a process-wide slot like the active desktop
//! theme (`theme::pack`), so layouts read it without the entity; its
//! snapshots are immutable, so a read is a lock and an `Arc` clone. The
//! conversion to [`ExtThemeData`] is cached on the UI thread per game for
//! the snapshot's epoch.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use heronite_ext::supervisor::ExtStatus;
use heronite_ext::{ExtDataStore, ExtManager, ExtSnapshot};
use heronite_package::revocation::RevokedEntry;
use heronite_themes::ExtThemeData;

use super::InstalledExtSummary;

static ACTIVE: RwLock<Option<Arc<ExtDataStore>>> = RwLock::new(None);

/// Games whose [`ExtThemeData`] stays cached for one epoch (the focused
/// game, the drawer's and the shell's are usually the same few).
const CACHED_GAMES: usize = 32;

#[derive(Default)]
struct Cache {
    epoch: u64,
    by_game: HashMap<Option<String>, Arc<ExtThemeData>>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

pub(super) fn set_active(store: Option<Arc<ExtDataStore>>) {
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = store;
    CACHE.with(|c| *c.borrow_mut() = Cache::default());
}

fn snapshot() -> Option<Arc<ExtSnapshot>> {
    ACTIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.snapshot())
}

/// The published data's epoch (`0` with extensions off): bumped by every
/// value an extension publishes or clears.
pub fn epoch() -> u64 {
    ACTIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |s| s.epoch())
}

/// What `$ext.*`, `{ext.*}` and `ext.*` read: every extension's global
/// values and colours, with those of the game `game_key` over them. `None`
/// when no extension is installed, so a theme draws as it does without them.
pub fn theme_data(game_key: Option<&str>) -> Option<Arc<ExtThemeData>> {
    let snap = snapshot()?;
    if snap.installed_ids.is_empty() {
        return None;
    }
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.epoch != snap.epoch {
            cache.epoch = snap.epoch;
            cache.by_game.clear();
        }
        let key = game_key.map(str::to_owned);
        if let Some(hit) = cache.by_game.get(&key) {
            return Some(hit.clone());
        }
        if cache.by_game.len() >= CACHED_GAMES {
            cache.by_game.clear();
        }
        let data = Arc::new(to_theme_data(&snap, game_key));
        cache.by_game.insert(key, data.clone());
        Some(data)
    })
}

/// `snap` as themes read it, for the game `game_key` when given.
pub(super) fn to_theme_data(snap: &ExtSnapshot, game_key: Option<&str>) -> ExtThemeData {
    ExtThemeData {
        installed: snap.installed_ids.clone(),
        global: snap.global.clone(),
        game: game_key.map(|k| snap.game_values_for(k)).unwrap_or_default(),
        colors: snap.colors_for(game_key),
    }
}

/// The extensions registered now (enabled and loaded).
pub(super) fn registered_ids(manager: &ExtManager) -> Vec<String> {
    manager.snapshot().installed_ids.iter().cloned().collect()
}

/// Every installed extension, as read from disk now. Blocking.
pub(super) fn summaries(manager: &ExtManager, revoked: &[RevokedEntry]) -> Vec<InstalledExtSummary> {
    let mut out: Vec<InstalledExtSummary> = manager
        .store()
        .list(revoked)
        .into_iter()
        .map(|(id, loaded)| {
            let record = manager.store().read_record(&id);
            let stats = manager.supervisor().stats(&id);
            let grants_count = manager.grants(&id).map_or(0, |g| g.entries().len());
            let status =
                stats.as_ref().map(|s| s.status.clone()).unwrap_or_else(|| match record.as_ref().and_then(|r| r.stopped_reason.clone()) {
                    Some(reason) => ExtStatus::Stopped { reason },
                    None => ExtStatus::Idle,
                });
            match loaded {
                Ok(installed) => {
                    let m = installed.package.manifest;
                    let (risk_level, permissions_summary) = super::describe(&m);
                    InstalledExtSummary {
                        id,
                        has_settings: !m.settings.is_empty(),
                        manifest: Some(Arc::new(m)),
                        record: Some(installed.record),
                        error: None,
                        status,
                        stats,
                        risk_level,
                        permissions_summary,
                        grants_count,
                    }
                }
                Err(e) => InstalledExtSummary {
                    id,
                    manifest: None,
                    record,
                    error: Some(e.to_string()),
                    status,
                    stats,
                    risk_level: heronite_ext::RiskLevel::Low,
                    permissions_summary: Vec::new(),
                    grants_count,
                    has_settings: false,
                },
            }
        })
        .collect();
    // The folders being worked on (`--ext-dev`), in place of an installed copy.
    for (id, dir) in manager.dev_extensions() {
        let Some(m) = manager.manifest(&id) else { continue };
        out.retain(|e| e.id != id);
        out.push(dev_summary(manager, id, &dir, m));
    }
    out.sort_by_cached_key(|e| e.name().to_lowercase());
    out
}

/// A development extension as the dialog and Settings show it: always on,
/// "installed" from its folder (a local origin), never damaged.
fn dev_summary(manager: &ExtManager, id: String, dir: &std::path::Path, m: heronite_ext::Manifest) -> InstalledExtSummary {
    let stats = manager.supervisor().stats(&id);
    let status = stats.as_ref().map_or(ExtStatus::Idle, |s| s.status.clone());
    let grants_count = manager.grants(&id).map_or(0, |g| g.entries().len());
    let (risk_level, permissions_summary) = super::describe(&m);
    let record = heronite_ext::InstallRecord {
        from: dir.display().to_string(),
        origin: heronite_ext::InstallOrigin::Local(dir.display().to_string()),
        version: m.version.to_string(),
        author: m.author.clone(),
        permissions_digest: heronite_ext::permissions::permissions_digest(&m),
        enabled: true,
        ..Default::default()
    };
    InstalledExtSummary {
        id,
        has_settings: !m.settings.is_empty(),
        manifest: Some(Arc::new(m)),
        record: Some(record),
        error: None,
        status,
        stats,
        risk_level,
        permissions_summary,
        grants_count,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const MANIFEST: &str = r#"
api = 1
id = "tint"
name = "Tint"
version = "1.0.0"
author = "Tests"
main = "main.js"

[[data]]
key = "accent"
scope = "global"
type = "color"

[[data]]
key = "score"
scope = "game"
type = "number"
"#;

    #[test]
    fn theme_data_merges_global_and_game_values() {
        let store = ExtDataStore::new();
        store.register_manifest(&heronite_ext::manifest::parse(MANIFEST).unwrap());
        store.set_global("tint", "accent", json!("#FF2E97")).unwrap();
        store.set_game("tint", "sideload_a", "score", json!(91)).unwrap();
        let snap = store.snapshot();

        let global = to_theme_data(&snap, None);
        assert!(global.is_installed("tint"));
        assert!(global.game.is_empty());
        assert_eq!(global.colors.get("tint.accent").map(String::as_str), Some("#ff2e97"));

        let game = to_theme_data(&snap, Some("sideload_a"));
        assert_eq!(game.get("tint", "score"), Some(&json!(91)));
        assert_eq!(to_theme_data(&snap, Some("sideload_b")).get("tint", "score"), None);
    }
}
