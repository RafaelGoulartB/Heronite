//! What extensions write to the library, through the same batch writers as
//! the Collection's own multi-selection: statuses, favourites, categories,
//! ratings, notes and metadata, each recorded with its value before
//! ([`FieldDelta`]) so an undo writes those back; games added from a granted
//! folder; the games of a store extension (`source = "ext:<store>"`) with
//! their installed flag, play time and install plan.
//!
//! Blocking: called from the worker threads that answer host calls.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use heronite_data::categories::Categories;
use heronite_data::json_store;
use heronite_data::library::CollectionGame;
use heronite_data::models::{CompletionStatus, LocalMetaFile};
use heronite_data::sideload::{self, SideloadPlatform};
use heronite_data::status::SetStatusExtras;
use heronite_ext::library_host::{LibraryChange, SideloadSpec};
use heronite_ext::manifest::PlaytimePolicy;
use heronite_ext::store_sync::{InstallPlan, StoreGameEntry, StoreLaunchKind, StoreSyncReport};
use heronite_ext::{FieldDelta, UndoEntry};
use heronite_metadata::types::DetailsPatch;
use serde_json::{json, Value};

use super::library_host::{AppLibraryHost, METADATA_FIELDS};

/// The most games one `store.sync` call may write.
const MAX_SYNC_GAMES: usize = 5_000;

/// The key of a store game's entry in the overlay file (`local_library/library.json`)
/// that holds its [`InstallPlan`] while the game is not installed: what the
/// Install action of the game reads to hand off to the store.
pub const INSTALL_PLAN_KEY: &str = "extInstallPlan";

/// Metadata fields that are lists of names (the others are text).
const LIST_FIELDS: &[&str] = &["developers", "publishers", "genres", "themes", "gameModes", "platforms", "features"];

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn extras_of(g: &CollectionGame) -> SetStatusExtras {
    SetStatusExtras {
        runner: Some(g.runner.clone()),
        title: Some(g.title.clone()),
        playnite_id: g.meta.as_ref().map(|m| m.playnite_id.clone()),
    }
}

/// The status id `wanted` names (an id, else a slug); `None` for no status
/// gives the "Not played" one.
fn status_id(wanted: Option<&str>, statuses: &[CompletionStatus]) -> Result<String, String> {
    match wanted.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(heronite_data::status::fallback_status_id("not-played", statuses)),
        Some(w) => statuses
            .iter()
            .find(|s| s.id == w)
            .or_else(|| statuses.iter().find(|s| s.slug == w))
            .map(|s| s.id.clone())
            .ok_or_else(|| format!("no status {w}")),
    }
}

fn stars(rating: Option<f32>) -> Option<u8> {
    rating.filter(|r| r.is_finite() && *r > 0.).map(|r| r.round().clamp(1., 5.) as u8)
}

/// A metadata value checked for its field: text, or a list of names, or `null`.
fn metadata_value(field: &str, value: &Value) -> Result<Value, String> {
    if !METADATA_FIELDS.contains(&field) {
        return Err(format!("metadata.{field} cannot be written"));
    }
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(s) if !LIST_FIELDS.contains(&field) => {
            Ok(s.trim().to_owned()).map(|s| if s.is_empty() { Value::Null } else { s.into() })
        }
        Value::Array(items) if LIST_FIELDS.contains(&field) && items.iter().all(Value::is_string) => Ok(value.clone()),
        _ => Err(format!("metadata.{field} takes {}", if LIST_FIELDS.contains(&field) { "a list of names" } else { "a text" })),
    }
}

/// The value `field` of `g` has now, as a [`FieldDelta`] stores it.
fn current(g: &CollectionGame, field: &str, cats: &Categories, ratings: &HashMap<String, u8>) -> Value {
    match field {
        "status" => g.status_raw.clone().map_or(Value::Null, Value::String),
        "favourite" => Value::Bool(g.favourite),
        "categories" => {
            let mut names: Vec<&str> = cats.of_game(&g.runner, &g.app_name);
            names.sort_unstable();
            json!(names)
        }
        "rating" => ratings.get(&g.key).map_or(Value::Null, |s| json!(s)),
        "notes" => g.details.notes.clone().map_or(Value::Null, Value::String),
        other => {
            let Some(name) = other.strip_prefix("metadata.") else { return Value::Null };
            let md = g.metadata.as_ref().and_then(|m| serde_json::to_value(m.as_ref()).ok());
            md.and_then(|m| m.get(name).cloned())
                .filter(|v| !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty()))
                .unwrap_or(Value::Null)
        }
    }
}

/// One value to write: the game, the field ([`FieldDelta::field`]) and the value.
type Assignment = (Arc<CollectionGame>, String, Value);

impl AppLibraryHost {
    /// Applies `changes` and gives what each field was before. Nothing is
    /// written when one change is wrong (an unknown game, status or field).
    pub(super) fn write_batch(&self, ext_id: &str, label: &str, changes: Vec<LibraryChange>) -> Result<UndoEntry, String> {
        let statuses = heronite_data::status::load_statuses(&self.paths).map_err(err)?;
        let cats = Categories::load(&self.paths);
        let ratings = heronite_data::ratings::load(&self.paths);
        let mut deltas: Vec<FieldDelta> = Vec::new();
        let mut sets: Vec<Assignment> = Vec::new();
        for change in changes {
            let g = self.game(&change.game_key)?;
            let mut wanted: Vec<(String, Value)> = Vec::new();
            if let Some(status) = &change.status {
                wanted.push(("status".into(), Value::String(status_id(status.as_deref(), &statuses)?)));
            }
            if let Some(fav) = change.favourite {
                wanted.push(("favourite".into(), Value::Bool(fav)));
            }
            if !change.add_categories.is_empty() || !change.remove_categories.is_empty() {
                let mut names: Vec<String> = cats.of_game(&g.runner, &g.app_name).into_iter().map(str::to_owned).collect();
                names.retain(|n| !change.remove_categories.contains(n));
                for add in &change.add_categories {
                    let add = add.trim();
                    if !add.is_empty() && !names.iter().any(|n| n == add) {
                        names.push(add.to_owned());
                    }
                }
                names.sort_unstable();
                wanted.push(("categories".into(), json!(names)));
            }
            if let Some(rating) = change.rating {
                wanted.push(("rating".into(), stars(rating).map_or(Value::Null, |s| json!(s))));
            }
            if let Some(notes) = &change.notes {
                let notes = notes.as_deref().map(str::trim).filter(|n| !n.is_empty());
                wanted.push(("notes".into(), notes.map_or(Value::Null, |n| Value::String(n.to_owned()))));
            }
            for (name, value) in &change.metadata {
                wanted.push((format!("metadata.{name}"), metadata_value(name, value)?));
            }
            for (field, after) in wanted {
                let before = current(&g, &field, &cats, &ratings);
                if before == after {
                    continue;
                }
                deltas.push(FieldDelta { game_key: g.key.clone(), field: field.clone(), before, after: after.clone() });
                sets.push((g.clone(), field, after));
            }
        }
        self.write_values(&sets, &statuses)?;
        for d in &deltas {
            self.note_write(ext_id, &d.game_key, &d.field);
        }
        let created_at = now_secs();
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        Ok(UndoEntry {
            id: format!("{created_at:x}{nanos:08x}"),
            ext_id: ext_id.to_owned(),
            label: label.to_owned(),
            created_at,
            changes: deltas,
        })
    }

    /// Writes back what `entry` changed (each field's value before). A game
    /// no longer in the library is skipped.
    pub(super) fn revert_batch(&self, ext_id: &str, entry: &UndoEntry) -> Result<(), String> {
        if entry.ext_id != ext_id {
            return Err("this change was made by another extension".into());
        }
        let statuses = heronite_data::status::load_statuses(&self.paths).map_err(err)?;
        let lib = self.library()?;
        let mut sets: Vec<Assignment> = Vec::new();
        for d in entry.changes.iter().rev() {
            let Some(g) = lib.get(&d.game_key) else {
                log::info!("extension {ext_id}: undo skips {}: no longer in the library", d.game_key);
                continue;
            };
            let before = if d.field == "status" { Value::String(status_id(d.before.as_str(), &statuses)?) } else { d.before.clone() };
            sets.push((g.clone(), d.field.clone(), before));
        }
        self.write_values(&sets, &statuses)?;
        for (g, field, _) in &sets {
            self.note_write(ext_id, &g.key, field);
        }
        Ok(())
    }

    /// One write per file for every assignment of `sets`.
    fn write_values(&self, sets: &[Assignment], statuses: &[CompletionStatus]) -> Result<(), String> {
        let mut status_writes = Vec::new();
        let mut favourites = Vec::new();
        let mut categories = Vec::new();
        let mut details: BTreeMap<String, (Arc<CollectionGame>, serde_json::Map<String, Value>)> = BTreeMap::new();
        for (g, field, value) in sets {
            match field.as_str() {
                "status" => {
                    let id = status_id(value.as_str(), statuses)?;
                    status_writes.push((g.app_name.clone(), id, extras_of(g)));
                }
                "favourite" => favourites.push((g.app_name.clone(), g.title.clone(), value.as_bool().unwrap_or(false))),
                "categories" => {
                    let names =
                        value.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                    categories.push((g.runner.clone(), g.app_name.clone(), names));
                }
                "rating" => {
                    let stars = value.as_f64().and_then(|r| stars(Some(r as f32)));
                    heronite_data::ratings::set_rating(&self.paths, &g.key, stars).map_err(err)?;
                }
                other => {
                    let name = if other == "notes" {
                        "notes"
                    } else {
                        other.strip_prefix("metadata.").ok_or_else(|| format!("unknown field {other}"))?
                    };
                    // `null` clears: an empty text, an empty list.
                    let value = match value {
                        Value::Null if LIST_FIELDS.contains(&name) => json!([]),
                        Value::Null => json!(""),
                        v => v.clone(),
                    };
                    details.entry(g.key.clone()).or_insert_with(|| (g.clone(), serde_json::Map::new())).1.insert(name.to_owned(), value);
                }
            }
        }
        if !status_writes.is_empty() {
            heronite_data::status::set_games_status(&self.paths, &status_writes).map_err(err)?;
        }
        heronite_data::config_games::set_favourites(&self.paths, &favourites).map_err(err)?;
        if !categories.is_empty() {
            heronite_data::categories::restore_categories(&self.paths, &categories).map_err(err)?;
        }
        for (g, mut fields) in details.into_values() {
            fields.insert("appName".into(), json!(g.app_name));
            fields.insert("runner".into(), json!(g.runner));
            let patch: DetailsPatch = serde_json::from_value(Value::Object(fields)).map_err(|e| e.to_string())?;
            heronite_metadata::edit::update_collection_game_details(&self.paths, &patch).map_err(err)?;
        }
        Ok(())
    }

    /// Adds the program `spec.exe_path` (the broker checked it is inside the
    /// granted folder `spec.handle_id`) as a local game owned by `ext_id`.
    pub(super) fn write_local_game(&self, ext_id: &str, spec: SideloadSpec) -> Result<String, String> {
        let exe = Path::new(&spec.exe_path);
        if !exe.is_absolute() || !exe.is_file() {
            return Err(format!("{} is not a program file", exe.display()));
        }
        if !spec.args.is_empty() {
            log::info!("extension {ext_id}: the arguments of {} are not kept (set them in the game's settings)", spec.title);
        }
        let app_name = sideload::generate_app_name();
        let platform = platform_of(spec.platform.as_deref(), &spec.exe_path);
        let data_spec = sideload_spec(&app_name, &spec.title, &spec.exe_path, platform, spec.work_dir.as_deref().unwrap_or(""));
        let data_spec = sideload::SideloadSpec { art_square: spec.cover_path.clone().unwrap_or_default(), ..data_spec };
        sideload::save_games(&self.paths, &[data_spec]).map_err(err)?;
        tag_owned(
            &self.paths,
            &[OwnedGame { app_name: app_name.clone(), title: spec.title.clone(), store_game_id: None, install_plan: None }],
            ext_id,
            None,
        )?;
        Ok(format!("sideload_{app_name}"))
    }

    /// Adds or updates the games of the store `store` (`ext:<store>`), each
    /// under its deterministic app name. Games the store no longer reports
    /// stay: only `store.removeOwned` removes them.
    pub(super) fn write_store_games(&self, ext_id: &str, store: &str, games: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
        if games.len() > MAX_SYNC_GAMES {
            return Err(format!("store.sync takes at most {MAX_SYNC_GAMES} games"));
        }
        let store = store.trim().to_ascii_lowercase();
        let library = json_store::read_value(&self.paths.sideload_library()).map_err(err)?;
        let known: std::collections::HashSet<&str> = library
            .get("games")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(|g| g.get("app_name").and_then(Value::as_str)).collect())
            .unwrap_or_default();
        let mut report = StoreSyncReport::default();
        let mut specs = Vec::with_capacity(games.len());
        let mut owned = Vec::with_capacity(games.len());
        let mut times = Vec::new();
        for entry in &games {
            let app_name = entry.app_name(&store);
            if known.contains(app_name.as_str()) {
                report.updated += 1;
            } else {
                report.added += 1;
            }
            let folder = entry.install_path.clone().unwrap_or_default();
            let spec = match &entry.launch {
                StoreLaunchKind::Exec { path, .. } => {
                    sideload_spec(&app_name, &entry.title, path, platform_of(entry.platform.as_deref(), path), &folder)
                }
                StoreLaunchKind::Uri { uri } => sideload::SideloadSpec {
                    browser_url: uri.clone(),
                    ..sideload_spec(&app_name, &entry.title, "", SideloadPlatform::Browser, &folder)
                },
                StoreLaunchKind::Steam { app_id } => sideload::SideloadSpec {
                    browser_url: format!("steam://rungameid/{app_id}"),
                    ..sideload_spec(&app_name, &entry.title, "", SideloadPlatform::Browser, &folder)
                },
                StoreLaunchKind::Emulator { .. } | StoreLaunchKind::None => {
                    sideload_spec(&app_name, &entry.title, "", SideloadPlatform::Linux, &folder)
                }
            };
            let cover = entry.cover_url.clone().filter(|u| u.starts_with("https://")).unwrap_or_default();
            specs.push(sideload::SideloadSpec { art_square: cover, ..spec });
            owned.push(OwnedGame {
                app_name: app_name.clone(),
                title: entry.title.clone(),
                store_game_id: Some(entry.store_game_id.clone()),
                install_plan: install_plan_value(entry),
            });
            if let Some(minutes) = entry.playtime_mins.filter(|m| *m > 0) {
                times.push((app_name, entry.title.clone(), minutes));
            }
        }
        sideload::save_games(&self.paths, &specs).map_err(err)?;
        set_installed(&self.paths, games.iter().map(|g| (g.app_name(&store), g.installed)))?;
        tag_owned(&self.paths, &owned, ext_id, Some(&store))?;
        apply_playtime(&self.paths, self.playtime_policy(ext_id), &times)?;
        Ok(report)
    }

    /// How the store extension `ext_id` wants its play time to meet the
    /// library's (`[library] playtime`); [`PlaytimePolicy::Raise`] when its
    /// manifest cannot be read.
    fn playtime_policy(&self, ext_id: &str) -> PlaytimePolicy {
        let store = heronite_ext::ExtStore::new(&self.paths.root);
        heronite_ext::package::read_installed(&store.packages_dir().join(ext_id))
            .ok()
            .and_then(|p| p.manifest.library.map(|l| l.playtime))
            .unwrap_or_default()
    }

    /// Removes the games `ext_id` added that `keys` name (a game key, an app
    /// name or a store's game id). Others' games are never touched.
    pub(super) fn delete_owned_games(&self, ext_id: &str, keys: &[String]) -> Result<usize, String> {
        let meta: LocalMetaFile = json_store::read(&self.paths.local_meta()).map_err(err)?;
        let gone: Vec<String> = meta
            .games
            .values()
            .filter(|m| m.plugin_id.as_deref() == Some(ext_id))
            .filter(|m| {
                keys.iter().any(|k| {
                    *k == m.app_name
                        || k.strip_prefix("sideload_") == Some(m.app_name.as_str())
                        || m.store_game_id.as_deref() == Some(k.as_str())
                })
            })
            .map(|m| m.app_name.clone())
            .collect();
        if gone.is_empty() {
            return Ok(0);
        }
        json_store::update_value(&self.paths.sideload_library(), |doc| {
            if let Some(list) = doc.get_mut("games").and_then(Value::as_array_mut) {
                list.retain(|g| {
                    g.get("app_name").or_else(|| g.get("appName")).and_then(Value::as_str).is_none_or(|a| !gone.iter().any(|x| x == a))
                });
            }
            Ok(())
        })
        .map_err(err)?;
        json_store::update::<LocalMetaFile, _>(&self.paths.local_meta(), |file| {
            for app in &gone {
                file.games.shift_remove(app);
            }
            Ok(())
        })
        .map_err(err)?;
        Ok(gone.len())
    }
}

/// `windows`, `linux` or `browser` when given, else by the file's extension.
fn platform_of(given: Option<&str>, exe: &str) -> SideloadPlatform {
    match given.map(str::to_ascii_lowercase).as_deref() {
        Some("windows") => SideloadPlatform::Windows,
        Some("linux") => SideloadPlatform::Linux,
        Some("browser") => SideloadPlatform::Browser,
        _ => {
            let ext = Path::new(exe).extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
            if cfg!(windows) || matches!(ext.as_deref(), Some("exe" | "bat" | "msi" | "lnk")) {
                SideloadPlatform::Windows
            } else {
                SideloadPlatform::Linux
            }
        }
    }
}

fn sideload_spec(app_name: &str, title: &str, exe: &str, platform: SideloadPlatform, folder: &str) -> sideload::SideloadSpec {
    sideload::SideloadSpec {
        app_name: app_name.to_owned(),
        title: title.trim().to_owned(),
        executable: exe.to_owned(),
        platform,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: folder.to_owned(),
        command: String::new(),
    }
}

/// A game a store extension or a folder scan added, as the overlay file notes it.
struct OwnedGame {
    app_name: String,
    title: String,
    store_game_id: Option<String>,
    /// How to install it while it is not installed ([`INSTALL_PLAN_KEY`]).
    install_plan: Option<Value>,
}

/// `entry`'s install plan as the overlay keeps it: only a game that is not
/// installed has one.
fn install_plan_value(entry: &StoreGameEntry) -> Option<Value> {
    let plan: &InstallPlan = entry.install_plan.as_ref().filter(|_| !entry.installed)?;
    serde_json::to_value(plan).ok()
}

/// Marks the overlay entries of `games` as `ext_id`'s, from the store
/// `store` when given (`source = "ext:<store>"`). A game with nothing to run
/// has no entry yet: it gets one, as the overlay makes them (`playniteId =
/// heroic_<appName>`). A store game keeps its install plan while it is not
/// installed and loses it once it is.
fn tag_owned(paths: &heronite_data::DataPaths, games: &[OwnedGame], ext_id: &str, store: Option<&str>) -> Result<(), String> {
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for g in games {
            let app = &g.app_name;
            let m = file.games.entry(app.clone()).or_insert_with(|| heronite_data::models::LocalGameMeta {
                app_name: app.clone(),
                runner: "sideload".into(),
                playnite_id: format!("heroic_{app}"),
                title: g.title.clone(),
                ..Default::default()
            });
            m.plugin_id = Some(ext_id.to_owned());
            if let Some(store) = store {
                m.source = format!("ext:{store}");
                m.store_game_id = g.store_game_id.clone();
                match &g.install_plan {
                    Some(plan) => m.extra.insert(INSTALL_PLAN_KEY.to_owned(), plan.clone()),
                    None => m.extra.remove(INSTALL_PLAN_KEY),
                };
            }
        }
        Ok(())
    })
    .map_err(err)
}

/// Sets `is_installed` of the sideload entries `flags` name (`(app name,
/// installed)`): a store game the store has not installed is listed, with
/// Install in place of Play. Save-game merges write it as installed.
fn set_installed(paths: &heronite_data::DataPaths, flags: impl Iterator<Item = (String, bool)>) -> Result<(), String> {
    let flags: HashMap<String, bool> = flags.collect();
    json_store::update_value(&paths.sideload_library(), |doc| {
        if let Some(list) = doc.get_mut("games").and_then(Value::as_array_mut) {
            for g in list.iter_mut().filter_map(Value::as_object_mut) {
                let installed = g.get("app_name").and_then(Value::as_str).and_then(|a| flags.get(a)).copied();
                if let Some(installed) = installed {
                    g.insert("is_installed".into(), Value::Bool(installed));
                }
            }
        }
        Ok(())
    })
    .map_err(err)
}

/// Writes the play time a store counted (`(app name, title, minutes)`) the
/// way the extension's `[library] playtime` says: [`PlaytimePolicy::Raise`]
/// takes the store's when it is larger than what the library has,
/// [`PlaytimePolicy::Initial`] only for a game never played here. A game
/// that gets time moves from "Not played" to "Played".
fn apply_playtime(paths: &heronite_data::DataPaths, policy: PlaytimePolicy, times: &[(String, String, u64)]) -> Result<(), String> {
    if times.is_empty() {
        return Ok(());
    }
    let changed: Vec<String> = match policy {
        PlaytimePolicy::Initial => {
            let items: Vec<heronite_data::playtime::StorePlaytime> = times
                .iter()
                .map(|(app, _, minutes)| heronite_data::playtime::StorePlaytime { app_name: app.clone(), minutes: *minutes })
                .collect();
            heronite_data::playtime::import_store_playtime(paths, &items).map_err(err)?
        }
        PlaytimePolicy::Raise => json_store::update_value(&paths.timestamps(), |root| {
            Ok(times.iter().filter(|(app, _, minutes)| raise_playtime(root, app, *minutes)).map(|(app, ..)| app.clone()).collect())
        })
        .map_err(err)?,
    };
    for (app, title, minutes) in times.iter().filter(|(app, ..)| changed.contains(app)) {
        heronite_data::playtime::promote_after_edit(paths, app, "sideload", title, *minutes);
    }
    Ok(())
}

/// Raises the minutes of `app` in the timestamps document `root` to
/// `minutes`; false when it has as many or more.
fn raise_playtime(root: &mut Value, app: &str, minutes: u64) -> bool {
    if !root.is_object() {
        *root = Value::Object(serde_json::Map::new());
    }
    let map = root.as_object_mut().expect("object");
    let entry = map.entry(app.to_owned()).or_insert_with(|| json!({"firstPlayed": "", "lastPlayed": "", "totalPlayed": 0}));
    let Some(entry) = entry.as_object_mut() else { return false };
    if entry.get("totalPlayed").and_then(Value::as_f64).unwrap_or(0.) >= minutes as f64 {
        return false;
    }
    entry.insert("totalPlayed".into(), json!(minutes));
    true
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc::unbounded;
    use heronite_data::library::Library;

    use super::*;

    fn host_with_game(dir: &Path) -> (AppLibraryHost, String) {
        let paths = heronite_data::DataPaths::at(dir);
        let spec = sideload_spec("Quail", "Quail Quest", "/opt/quail/run", SideloadPlatform::Linux, "");
        sideload::save_games(&paths, &[spec]).unwrap();
        let (tx, _rx) = unbounded();
        let host = AppLibraryHost::new(paths.clone(), tx);
        host.set_library(Arc::new(Library::load(&paths).unwrap()));
        (host, "sideload_Quail".to_owned())
    }

    fn reload(host: &AppLibraryHost) {
        host.set_library(Arc::new(Library::load(&host.paths).unwrap()));
    }

    #[test]
    fn a_batch_writes_through_the_library_and_its_undo_puts_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let (host, key) = host_with_game(dir.path());
        let before = host.game(&key).unwrap();
        assert!(!before.favourite);

        let change = LibraryChange {
            game_key: key.clone(),
            status: Some(Some("playing".into())),
            favourite: Some(true),
            add_categories: vec!["RPG".into()],
            rating: Some(Some(4.4)),
            notes: Some(Some("  Boss rush next ".into())),
            metadata: BTreeMap::from([("series".to_owned(), json!("Quail")), ("genres".to_owned(), json!(["Platformer"]))]),
            ..Default::default()
        };
        let entry = host.write_batch("tester", "Tidy up", vec![change]).unwrap();
        let fields: Vec<&str> = entry.changes.iter().map(|d| d.field.as_str()).collect();
        assert_eq!(fields, ["status", "favourite", "categories", "rating", "notes", "metadata.genres", "metadata.series"]);
        assert_eq!(host.cause_of(&key, "favourite"), heronite_ext::EventCause::Ext("tester".into()));

        reload(&host);
        let after = host.game(&key).unwrap();
        assert!(after.favourite);
        assert_eq!(after.details.notes.as_deref(), Some("Boss rush next"));
        assert_eq!(after.metadata.as_ref().and_then(|m| m.series.clone()).as_deref(), Some("Quail"));
        assert_eq!(heronite_data::ratings::load(&host.paths).get(&key), Some(&4));
        assert_eq!(Categories::load(&host.paths).of_game("sideload", "Quail"), ["RPG"]);
        let statuses = heronite_data::status::load_statuses(&host.paths).unwrap();
        assert_eq!(after.status_raw.as_deref(), Some(status_id(Some("playing"), &statuses).unwrap().as_str()));

        // The same batch again changes nothing.
        let again = LibraryChange { game_key: key.clone(), favourite: Some(true), ..Default::default() };
        assert!(host.write_batch("tester", "Again", vec![again]).unwrap().changes.is_empty());

        assert!(host.revert_batch("someone-else", &entry).is_err());
        host.revert_batch("tester", &entry).unwrap();
        reload(&host);
        let undone = host.game(&key).unwrap();
        assert!(!undone.favourite);
        assert_eq!(undone.details.notes, None);
        assert!(undone.metadata.as_ref().is_none_or(|m| m.series.is_none() && m.genres.is_empty()));
        assert!(!heronite_data::ratings::load(&host.paths).contains_key(&key));
        assert!(Categories::load(&host.paths).of_game("sideload", "Quail").is_empty());
    }

    #[test]
    fn a_reload_tells_what_changed_and_who_changed_it() {
        use heronite_ext::{EventCause, ExtEvent};
        let dir = tempfile::tempdir().unwrap();
        let (host, key) = host_with_game(dir.path());
        let before = host.library().unwrap();
        let change =
            LibraryChange { game_key: key.clone(), status: Some(Some("playing".into())), favourite: Some(true), ..Default::default() };
        host.write_batch("tester", "Play", vec![change]).unwrap();
        let after = Arc::new(Library::load(&host.paths).unwrap());

        let events = super::super::events::library_changes(&before, &after, &|k, f| host.cause_of(k, f));
        let by_ext = EventCause::Ext("tester".into());
        assert!(events.iter().any(|e| matches!(e, ExtEvent::GameStatusChanged { key: k, cause, .. } if *k == key && *cause == by_ext)));
        let Some(ExtEvent::GamesChanged { keys, changed, cause }) = events.iter().find(|e| matches!(e, ExtEvent::GamesChanged { .. }))
        else {
            panic!("{events:?}")
        };
        assert_eq!((keys.as_slice(), cause), (std::slice::from_ref(&key), &by_ext));
        assert_eq!(changed, &["favourite", "status"]);
        // Told once: the next change of the same field is the user's.
        assert_eq!(host.cause_of(&key, "status"), EventCause::User);
    }

    #[test]
    fn a_wrong_change_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (host, key) = host_with_game(dir.path());
        let bad = vec![
            LibraryChange { game_key: key.clone(), favourite: Some(true), ..Default::default() },
            LibraryChange { game_key: key.clone(), metadata: BTreeMap::from([("cover".to_owned(), json!("x"))]), ..Default::default() },
        ];
        assert!(host.write_batch("tester", "Bad", bad).is_err());
        assert!(host.write_batch("tester", "Unknown", vec![LibraryChange { game_key: "nope".into(), ..Default::default() }]).is_err());
        reload(&host);
        assert!(!host.game(&key).unwrap().favourite);
    }

    #[test]
    fn store_games_are_tagged_and_only_their_owner_removes_them() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = host_with_game(dir.path());
        let entry = |id: &str| StoreGameEntry {
            store_game_id: id.into(),
            title: format!("Game {id}"),
            installed: false,
            install_path: None,
            playtime_mins: None,
            cover_url: None,
            platform: None,
            launch: StoreLaunchKind::Uri { uri: format!("romm://play/{id}") },
            install_plan: None,
            extra: BTreeMap::new(),
        };
        let report = host.write_store_games("romm-ext", "RomM", vec![entry("1"), entry("2")]).unwrap();
        assert_eq!((report.added, report.updated), (2, 0));
        let report = host.write_store_games("romm-ext", "romm", vec![entry("1")]).unwrap();
        assert_eq!((report.added, report.updated), (0, 1));

        let app = heronite_ext::ext_store_app_name("romm", "1");
        let meta: LocalMetaFile = json_store::read(&host.paths.local_meta()).unwrap();
        let m = &meta.games[&app];
        assert_eq!((m.source.as_str(), m.store_game_id.as_deref(), m.plugin_id.as_deref()), ("ext:romm", Some("1"), Some("romm-ext")));

        assert_eq!(host.delete_owned_games("other-ext", &["1".into()]).unwrap(), 0);
        assert_eq!(
            host.delete_owned_games("romm-ext", &["1".into(), format!("sideload_{}", heronite_ext::ext_store_app_name("romm", "2"))])
                .unwrap(),
            2
        );
        let lib = Library::load(&host.paths).unwrap();
        assert!(lib.games.iter().all(|g| !g.app_name.starts_with("ext-romm-")));
        assert!(lib.get("sideload_Quail").is_some(), "the user's own game stays");
    }

    #[test]
    fn a_store_game_keeps_its_installed_flag_play_time_and_install_plan() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = host_with_game(dir.path());
        let mut entry = StoreGameEntry {
            store_game_id: "7".into(),
            title: "Game 7".into(),
            installed: false,
            install_path: None,
            playtime_mins: Some(120),
            cover_url: None,
            platform: None,
            launch: StoreLaunchKind::Uri { uri: "shop://play/7".into() },
            install_plan: Some(InstallPlan::Handoff { uri: "shop://install/7".into(), label: None }),
            extra: BTreeMap::new(),
        };
        host.write_store_games("shop-ext", "shop", vec![entry.clone()]).unwrap();
        let app = heronite_ext::ext_store_app_name("shop", "7");
        let lib = Library::load(&host.paths).unwrap();
        let game = lib.games.iter().find(|g| g.app_name == app).unwrap();
        assert!(!game.installed);
        assert_eq!(game.playtime_minutes, 120);
        let meta: LocalMetaFile = json_store::read(&host.paths.local_meta()).unwrap();
        assert_eq!(meta.games[&app].extra[INSTALL_PLAN_KEY]["kind"], "handoff");

        // The store counts less now (the library keeps its own) and the game got installed.
        entry.installed = true;
        entry.playtime_mins = Some(30);
        host.write_store_games("shop-ext", "shop", vec![entry]).unwrap();
        let lib = Library::load(&host.paths).unwrap();
        let game = lib.games.iter().find(|g| g.app_name == app).unwrap();
        assert!(game.installed);
        assert_eq!(game.playtime_minutes, 120);
        let meta: LocalMetaFile = json_store::read(&host.paths.local_meta()).unwrap();
        assert!(!meta.games[&app].extra.contains_key(INSTALL_PLAN_KEY), "an installed game has no plan");
    }

    #[test]
    fn the_stores_play_time_only_raises_the_librarys() {
        let mut root = json!({"a": {"firstPlayed": "x", "lastPlayed": "y", "totalPlayed": 60}});
        assert!(!raise_playtime(&mut root, "a", 60));
        assert!(!raise_playtime(&mut root, "a", 10));
        assert!(raise_playtime(&mut root, "a", 90));
        assert_eq!(root["a"]["totalPlayed"], 90);
        assert_eq!(root["a"]["firstPlayed"], "x");
        assert!(raise_playtime(&mut root, "new", 5));
        assert_eq!(root["new"]["totalPlayed"], 5);
    }
}
