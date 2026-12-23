//! The Steam store's portrait cover ([`STEAM_CAPSULE_KEY`]) of the Collection's
//! Steam games, asked once per app in the idle pass: a newer app's plain CDN
//! path has no cover, or a grey placeholder.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::Result;
use heronite_data::art::STEAM_CAPSULE_KEY;
use heronite_data::json_store;
use heronite_data::library::Library;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use serde_json::{json, Value};

use super::MetadataService;
use crate::sources::{is_field_on, is_on};
use crate::steam_capsules::{self, BATCH};

const GAP: Duration = Duration::from_secs(1);

/// Whether the record already says what the store lists for app `steam_id`.
fn asked(md: &CollectionGameMetadata, steam_id: &str) -> bool {
    md.extra.get(STEAM_CAPSULE_KEY).and_then(|c| c.get("appId")).and_then(Value::as_str) == Some(steam_id)
}

impl MetadataService {
    /// Asks Steam for the portrait cover of each game linked to a Steam app
    /// whose metadata record does not say yet what the store lists for that
    /// app (when the background fill and the Steam source's covers are on), checking
    /// `should_stop` before each request. Gives way to a bulk job. Returns
    /// how many games got a cover.
    pub fn fill_steam_capsules_while(&self, should_stop: &dyn Fn() -> bool) -> Result<usize> {
        let settings = self.metadata_settings();
        let steam_covers = is_on(&settings, "steam") && is_field_on(&settings, "steam", "cover");
        if !settings.auto_fill_missing || !steam_covers || self.job_pending() {
            return Ok(0);
        }
        let should_stop = &|| should_stop() || self.job_pending();
        // (metadata key, Steam app id); the library is dropped before the requests.
        let todo: Vec<(String, String)> = {
            let lib = Library::load_with(&self.paths, true)?;
            lib.games
                .iter()
                .filter_map(|g| {
                    let id = g.tag_steam_id()?;
                    let md = g.metadata.as_deref()?;
                    (!asked(md, id)).then(|| (g.metadata_key(), id.to_owned()))
                })
                .collect()
        };
        let mut seen = HashSet::new();
        let ids: Vec<String> = todo.iter().map(|(_, id)| id.clone()).filter(|id| seen.insert(id.clone())).collect();
        if ids.is_empty() {
            return Ok(0);
        }
        log::info!("Asking Steam for the covers of {} app(s)", ids.len());
        let mut found: HashMap<String, Option<String>> = HashMap::new();
        for (i, chunk) in ids.chunks(BATCH).enumerate() {
            if should_stop() {
                break;
            }
            if i > 0 {
                std::thread::sleep(GAP);
            }
            match steam_capsules::fetch(&self.http, chunk) {
                Ok(answer) => found.extend(answer),
                Err(e) => {
                    log::warn!("Steam covers: GetItems failed: {e:#}");
                    break;
                }
            }
        }
        if found.is_empty() {
            return Ok(0);
        }
        json_store::update::<MetadataFile, _>(&self.paths.metadata(), |file| {
            let mut covered = 0;
            for (key, id) in &todo {
                let (Some(url), Some(md)) = (found.get(id), file.games.get_mut(key)) else { continue };
                if asked(md, id) {
                    continue;
                }
                covered += usize::from(url.is_some());
                md.extra.insert(STEAM_CAPSULE_KEY.to_owned(), json!({ "appId": id, "url": url.clone().unwrap_or_default() }));
            }
            Ok(covered)
        })
    }
}
