use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use heronite_data::art::EXT_COVER_KEY;
use heronite_data::categories::Categories;
use heronite_data::json_store;
use heronite_data::library::CollectionGame;
use heronite_data::models::{CompletionStatus, LocalMetaFile, MetadataFile};
use heronite_data::sideload::{self, SideloadPlatform};
use heronite_data::status::SetStatusExtras;
use heronite_ext::library_host::{LibraryChange, SideloadSpec};
use heronite_ext::manifest::PlaytimePolicy;
use heronite_ext::store_sync::{InstallPlan, StoreGameEntry, StoreLaunchKind, StoreSyncReport};
use heronite_ext::{FieldDelta, UndoEntry};
use heronite_metadata::types::DetailsPatch;
use serde_json::{json, Value};

use super::achievements_write::ACHIEVEMENTS_FIELD;
use super::art_write::ART_FIELD_PREFIX;
use super::history_write::PLAYTIME_FIELD;
use super::library_host::{AppLibraryHost, METADATA_FIELDS};
use super::store_emulated::{emulated_store_game, launch_record, public_cover, EmulatedStoreGame, EXT_LAUNCH_KEY};
use super::structure_write::STRUCTURE_PREFIX;
use super::view_follow::ViewFollow;

/// The most games one `store.sync` call may write.
const MAX_SYNC_GAMES: usize = 5_000;

/// The key of a store game's entry in the overlay file (`local_library/library.json`) that holds its [`InstallPlan`] as the store gave it (also while the game is installed, so it can be installed again): what the Install action of the game reads (a `download` plan is queued, [`super::store_download`]). It names a secret, never its value.
pub const INSTALL_PLAN_KEY: &str = "extInstallPlan";

/// The local installation recorded by Heronite. A store can only supply the plan.
pub const PC_INSTALL_KEY: &str = "extPcInstall";

/// Metadata fields that are lists of names (the others are text, but `criticScore`, `websites` and `ageRatings`: see [`metadata_value`]).
const LIST_FIELDS: &[&str] = &["developers", "publishers", "genres", "themes", "gameModes", "platforms", "features"];
/// Metadata fields that `null` clears to an empty list.
const EMPTY_LIST_FIELDS: &[&str] = &["websites", "ageRatings"];
/// The most links a game may be given.
const MAX_WEBSITES: usize = 20;
const MAX_URL: usize = 2048;
const MAX_DESCRIPTORS: usize = 20;
const MAX_DESCRIPTOR: usize = 120;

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

/// The status id `wanted` names (an id, else a slug); `None` for no status gives the "Not played" one.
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

/// A metadata value checked for its field: text, or a list of names, the score, links and age ratings in their own shapes, or `null`; as `games.get` gives it back.
fn metadata_value(field: &str, value: &Value) -> Result<Value, String> {
    if !METADATA_FIELDS.contains(&field) {
        return Err(format!("metadata.{field} cannot be written"));
    }
    match (field, value) {
        (_, Value::Null) => Ok(Value::Null),
        ("criticScore", v) => critic_score(v),
        ("websites", v) => websites(v),
        ("ageRatings", v) => age_ratings(v),
        (_, value) => text_or_names(field, value),
    }
}

fn text_or_names(field: &str, value: &Value) -> Result<Value, String> {
    match value {
        Value::String(s) if !LIST_FIELDS.contains(&field) => {
            Ok(s.trim().to_owned()).map(|s| if s.is_empty() { Value::Null } else { s.into() })
        }
        Value::Array(items) if LIST_FIELDS.contains(&field) && items.iter().all(Value::is_string) => Ok(value.clone()),
        _ => Err(format!("metadata.{field} takes {}", if LIST_FIELDS.contains(&field) { "a list of names" } else { "a text" })),
    }
}

/// A text an extension gave, on one line and clipped, for an error message.
fn shown(text: &str) -> String {
    heronite_package::id::one_line(&text.chars().take(80).collect::<String>())
}

/// The score critics gave, as the game's Details tab takes it: a whole number from 0 to 100 (a fraction is rounded).
fn critic_score(value: &Value) -> Result<Value, String> {
    match value.as_f64().filter(|n| n.is_finite() && (0.0..=100.0).contains(n)) {
        Some(n) => Ok(json!(n.round() as u64)),
        None => Err("metadata.criticScore takes a number from 0 to 100".into()),
    }
}

/// The game's links: up to [`MAX_WEBSITES`] `https://` or `http://` addresses, each once (an empty list clears them).
fn websites(value: &Value) -> Result<Value, String> {
    let list = value.as_array().ok_or("metadata.websites takes a list of web addresses")?;
    if list.len() > MAX_WEBSITES {
        return Err(format!("metadata.websites takes at most {MAX_WEBSITES} links"));
    }
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for (i, item) in list.iter().enumerate() {
        let fail = |why: &str| format!("metadata.websites: link {}: {why}", i + 1);
        let text = item.as_str().ok_or_else(|| fail("it is not a text"))?.trim();
        heronite_package::id::check_text("the address", text, MAX_URL, false).map_err(|e| fail(&e))?;
        let url = url::Url::parse(text).map_err(|_| fail("it is not a web address such as https://example.org"))?;
        if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none_or(str::is_empty) {
            return Err(fail("only https:// and http:// addresses are links"));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(fail("an address with a user name or password is not a link"));
        }
        if out.iter().any(|o| o.trim_end_matches('/').eq_ignore_ascii_case(text.trim_end_matches('/'))) {
            return Err(fail("the list has it twice"));
        }
        out.push(text.to_owned());
    }
    Ok(if out.is_empty() { Value::Null } else { json!(out) })
}

/// The game's age ratings: a list of `{ system, rating, descriptors? }`, one per board, each a rating the board gives (written as `ageRatings` keeps them: `"e10"` is ESRB `"E10+"`); an empty list clears them.
fn age_ratings(value: &Value) -> Result<Value, String> {
    use heronite_data::age_rating::{AgeRating, RatingSystem};
    let shape = "metadata.ageRatings takes a list of { system, rating, descriptors? }";
    let list = value.as_array().ok_or(shape)?;
    let boards: Vec<RatingSystem> = RatingSystem::BOARDS.into_iter().chain([RatingSystem::Steam]).collect();
    let board_ids = || boards.iter().map(|b| b.id()).collect::<Vec<_>>().join(", ");
    let mut out: Vec<AgeRating> = Vec::with_capacity(list.len());
    for item in list {
        let item = item.as_object().ok_or(shape)?;
        let system = item.get("system").and_then(Value::as_str).unwrap_or_default();
        let board = RatingSystem::parse(&system.trim().to_ascii_lowercase())
            .ok_or_else(|| format!("metadata.ageRatings: \"{}\" is not a rating board Heronite knows ({})", shown(system), board_ids()))?;
        let raw = match item.get("rating") {
            Some(Value::String(r)) => r.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let descriptors = descriptors_of(board, item.get("descriptors"))?;
        let rating = AgeRating::new(board, &raw, descriptors).ok_or_else(|| {
            let given = shown(&raw);
            match board.codes() {
                [] => format!("metadata.ageRatings: {} has no rating \"{given}\" (it rates by age, from 1 to 21)", board.name()),
                codes => format!("metadata.ageRatings: {} has no rating \"{given}\" (it has {})", board.name(), codes.join(", ")),
            }
        })?;
        if out.iter().any(|r| r.system == rating.system) {
            return Err(format!("metadata.ageRatings: {} is given twice (one rating per board)", board.name()));
        }
        out.push(rating);
    }
    if out.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::to_value(out).map_err(|e| e.to_string())
}

/// An age rating's reasons (`"Violence"`, `"In-game purchases"`): up to [`MAX_DESCRIPTORS`] one-line texts.
fn descriptors_of(board: heronite_data::age_rating::RatingSystem, value: Option<&Value>) -> Result<Vec<String>, String> {
    let fail = |why: String| format!("metadata.ageRatings: {}: {why}", board.name());
    let list = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(fail("descriptors is a list of texts".into())),
    };
    if list.len() > MAX_DESCRIPTORS {
        return Err(fail(format!("descriptors holds at most {MAX_DESCRIPTORS} texts")));
    }
    list.iter()
        .map(|d| {
            let d = d.as_str().ok_or_else(|| fail("descriptors is a list of texts".into()))?.trim();
            heronite_package::id::check_text("a descriptor", d, MAX_DESCRIPTOR, false).map_err(fail)?;
            Ok(d.to_owned())
        })
        .collect()
}

/// The value `field` of `g` has now, as a [`FieldDelta`] stores it.
fn current(g: &CollectionGame, field: &str, cats: &Categories, ratings: &HashMap<String, u8>) -> Value {
    match field {
        "status" => g.status_raw.clone().map_or(Value::Null, Value::String),
        "favourite" => Value::Bool(g.favourite),
        "hidden" => Value::Bool(g.hidden),
        "categories" => {
            let mut names: Vec<&str> = cats.of_game(&g.runner, &g.app_name);
            names.sort_unstable();
            json!(names)
        }
        "rating" => ratings.get(&g.key).map_or(Value::Null, |r| heronite_data::ratings::stored(*r)),
        "notes" => g.notes().map_or(Value::Null, |n| Value::String(n.to_owned())),
        other => {
            let Some(name) = other.strip_prefix("metadata.") else { return Value::Null };
            let md = g.metadata.as_ref().and_then(|m| serde_json::to_value(m.as_ref()).ok());
            md.and_then(|m| m.get(name).cloned())
                .filter(|v| !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty()))
                .unwrap_or(Value::Null)
        }
    }
}

/// What an undo took back that others must know of.
#[derive(Debug, Default)]
pub(super) struct Reverted {
    /// The achievements service's keys of the games whose imported achievements it took back.
    pub achievements: Vec<String>,
    /// How the Collection's view state follows the library's structure put back.
    pub follows: Vec<ViewFollow>,
}

/// One value to write: the game, the field ([`FieldDelta::field`]) and the value.
type Assignment = (Arc<CollectionGame>, String, Value);

impl AppLibraryHost {
    /// Applies `changes` and gives what each field was before.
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
            if let Some(hidden) = change.hidden {
                wanted.push(("hidden".into(), Value::Bool(hidden)));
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
                wanted.push((
                    "rating".into(),
                    rating.and_then(heronite_data::ratings::from_stars).map_or(Value::Null, heronite_data::ratings::stored),
                ));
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

    /// Writes back what `entry` changed (each field's value before, the play history it imported taken back, the pictures it gave replaced by the ones before, the library's structure as it was).
    pub(super) fn revert_batch(&self, ext_id: &str, entry: &UndoEntry) -> Result<Reverted, String> {
        if entry.ext_id != ext_id {
            return Err("this change was made by another extension".into());
        }
        let (structure, changes): (Vec<&FieldDelta>, Vec<&FieldDelta>) =
            entry.changes.iter().partition(|d| d.field.starts_with(STRUCTURE_PREFIX));
        let follows = self.revert_structure(ext_id, &structure)?;
        let achievements = self.revert_changes(ext_id, &entry.id, changes)?;
        Ok(Reverted { achievements, follows })
    }

    /// [`Self::revert_batch`] for the changes that name a game; gives the achievements service's keys of the games whose imported achievements it took back.
    fn revert_changes(&self, ext_id: &str, entry_id: &str, changes: Vec<&FieldDelta>) -> Result<Vec<String>, String> {
        let (imports, fields): (Vec<&FieldDelta>, Vec<&FieldDelta>) = changes.into_iter().partition(|d| d.field == ACHIEVEMENTS_FIELD);
        let (history, fields): (Vec<&FieldDelta>, Vec<&FieldDelta>) = fields.into_iter().partition(|d| d.field == PLAYTIME_FIELD);
        let (art, fields): (Vec<&FieldDelta>, Vec<&FieldDelta>) = fields.into_iter().partition(|d| d.field.starts_with(ART_FIELD_PREFIX));
        self.revert_history(ext_id, entry_id, &history)?;
        self.revert_art(ext_id, &art)?;
        let achievements = self.revert_achievements(ext_id, &imports)?;
        if fields.is_empty() {
            return Ok(achievements);
        }
        let statuses = heronite_data::status::load_statuses(&self.paths).map_err(err)?;
        let lib = self.library()?;
        let mut sets: Vec<Assignment> = Vec::new();
        for d in fields.into_iter().rev() {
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
        Ok(achievements)
    }

    /// One write per file for every assignment of `sets`.
    fn write_values(&self, sets: &[Assignment], statuses: &[CompletionStatus]) -> Result<(), String> {
        let mut status_writes = Vec::new();
        let mut favourites = Vec::new();
        let mut categories = Vec::new();
        let mut hidden = Vec::new();
        let mut ratings = Vec::new();
        let mut details: BTreeMap<String, (Arc<CollectionGame>, serde_json::Map<String, Value>)> = BTreeMap::new();
        for (g, field, value) in sets {
            match field.as_str() {
                "status" => {
                    let id = status_id(value.as_str(), statuses)?;
                    status_writes.push((g.app_name.clone(), id, extras_of(g)));
                }
                "favourite" => favourites.push((g.app_name.clone(), g.title.clone(), value.as_bool().unwrap_or(false))),
                "hidden" => hidden.push((g.app_name.clone(), g.title.clone(), value.as_bool().unwrap_or(false))),
                "categories" => {
                    let names =
                        value.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                    categories.push((g.runner.clone(), g.app_name.clone(), names));
                }
                "rating" => {
                    ratings.push((g.key.as_str(), value.as_f64().and_then(heronite_data::ratings::from_stars)));
                }
                other => {
                    let name = if other == "notes" {
                        "notes"
                    } else {
                        other.strip_prefix("metadata.").ok_or_else(|| format!("unknown field {other}"))?
                    };
                    // `null` clears: an empty text, an empty list, no score.
                    let value = match value {
                        Value::Null if LIST_FIELDS.contains(&name) || EMPTY_LIST_FIELDS.contains(&name) => json!([]),
                        Value::Null if name == "criticScore" => Value::Null,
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
        heronite_data::config_games::set_hidden(&self.paths, &hidden).map_err(err)?;
        if !categories.is_empty() {
            heronite_data::categories::restore_categories(&self.paths, &categories).map_err(err)?;
        }
        if !ratings.is_empty() {
            heronite_data::ratings::set(&self.paths, ratings).map_err(err)?;
        }
        for (g, mut fields) in details.into_values() {
            fields.insert("appName".into(), json!(g.app_name));
            fields.insert("runner".into(), json!(g.runner));
            let patch: DetailsPatch = serde_json::from_value(Value::Object(fields)).map_err(|e| e.to_string())?;
            heronite_metadata::edit::update_collection_game_details(&self.paths, &patch).map_err(err)?;
        }
        Ok(())
    }

    /// Adds the program `spec.exe_path` (the broker checked it is inside the granted folder `spec.handle_id`) as a local game owned by `ext_id`.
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
            &[OwnedGame {
                app_name: app_name.clone(),
                title: spec.title.clone(),
                store_game_id: None,
                install_plan: None,
                cover: None,
                platform_id: None,
                launch: None,
                emulated: false,
                local_install: false,
                rom: None,
            }],
            ext_id,
            None,
        )?;
        Ok(format!("sideload_{app_name}"))
    }

    /// Adds or updates the games of the store `store` (`ext:<store>`), each under its deterministic app name.
    pub(super) fn write_store_games(&self, ext_id: &str, store: &str, games: Vec<StoreGameEntry>) -> Result<StoreSyncReport, String> {
        let _guard = super::store_pc::commit_guard();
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
        let any_emulated = games.iter().any(|g| matches!(g.launch, StoreLaunchKind::Emulator { .. }));
        let emulators = if any_emulated { heronite_emulation::store::list_user_emulators(&self.paths).map_err(err)? } else { Vec::new() };
        let metas: LocalMetaFile = json_store::read(&self.paths.local_meta()).map_err(err)?;
        let not_played = if any_emulated {
            heronite_data::status::inferred_status_id(0.0, &heronite_data::status::load_statuses(&self.paths).map_err(err)?)
        } else {
            String::new()
        };
        let mut specs = Vec::with_capacity(games.len());
        let mut emulated = Vec::new();
        let mut owned = Vec::with_capacity(games.len());
        let mut times = Vec::new();
        let mut dates = Vec::new();
        let mut flags = HashMap::with_capacity(games.len());
        for entry in &games {
            let app_name = entry.app_name(&store);
            if known.contains(app_name.as_str()) {
                report.updated += 1;
            } else {
                report.added += 1;
            }
            let folder = entry.install_path.clone().unwrap_or_default();
            let mut installed = entry.installed;
            let mut missing = None;
            let mut missing_rom = None;
            let mut emulated_platform = None;
            if matches!(entry.launch, StoreLaunchKind::Emulator { .. }) {
                let made = emulated_store_game(entry, &app_name, &store, &emulators, metas.games.get(&app_name), &not_played)?;
                let rom_there = match made {
                    EmulatedStoreGame::Ready { entry: made, installed } => {
                        emulated_platform = Some(made.meta.platform_id.clone());
                        emulated.push(*made);
                        installed
                    }
                    EmulatedStoreGame::Missing { why, installed, rom } => {
                        missing = Some(why);
                        missing_rom = Some(rom);
                        installed
                    }
                };
                if entry.installed && !rom_there {
                    report.missing_rom.push(entry.store_game_id.clone());
                }
                installed = rom_there;
            }
            let system = listed_system(entry).filter(|_| emulated_platform.is_none());
            let launch = launch_record(entry, missing.as_ref(), &emulators);
            // A listing has no say over a program Heronite installed or the user linked.
            // save_games would clear both the program and its overlay mapping, even
            // for an unchanged listing. Leave the current install (including false) alone.
            let local_install = matches!(entry.launch, StoreLaunchKind::None)
                && known.contains(app_name.as_str())
                && metas.games.get(&app_name).is_some_and(|m| {
                    m.runner == "sideload"
                        && m.app_name == app_name
                        && m.plugin_id.as_deref() == Some(ext_id)
                        && m.source.strip_prefix("ext:") == Some(store.as_str())
                        && m.store_game_id.as_deref() == Some(entry.store_game_id.as_str())
                        && (super::store_pc::local_program(m) || m.extra.contains_key(PC_INSTALL_KEY))
                });
            // Store sync may update a listing, but must not silently orphan a
            // managed folder by assigning its game to another owner or launch.
            if !local_install && metas.games.get(&app_name).and_then(super::store_pc::managed_root).is_some() {
                return Err(format!("Uninstall {app_name} before changing its store or launch method."));
            }
            if local_install {
                flags.insert(app_name.clone(), InstallUpdate::Local(entry));
            } else if emulated_platform.is_none() {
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
                specs.push(sideload::SideloadSpec { art_square: public_cover(entry).unwrap_or_default(), ..spec });
                flags.insert(app_name.clone(), InstallUpdate::Store { installed, system: system.map(|p| p.id) });
            }
            report.not_playable.extend(missing);
            owned.push(OwnedGame {
                app_name: app_name.clone(),
                title: entry.title.clone(),
                store_game_id: Some(entry.store_game_id.clone()),
                install_plan: install_plan_value(entry),
                cover: cover_record(entry),
                platform_id: emulated_platform.clone().unwrap_or_else(|| system.map(|p| p.id.to_owned())),
                launch,
                emulated: emulated_platform.is_some(),
                local_install,
                rom: missing_rom,
            });
            if let Some(minutes) = entry.playtime_mins.filter(|m| *m > 0) {
                times.push((app_name.clone(), entry.title.clone(), minutes));
            }
            if let Some(at) = &entry.last_played {
                dates.push((app_name, at.clone()));
            }
        }
        sideload::save_games(&self.paths, &specs).map_err(err)?;
        // Not through `save_games`: it would take a game with no program of its own for one that cannot start.
        heronite_emulation::import::write_emulated_entries(&self.paths, &emulated).map_err(err)?;
        set_install_fields(&self.paths, &flags)?;
        let dropped = tag_owned(&self.paths, &owned, ext_id, Some(&store))?;
        super::store_covers::remove_files(&dropped);
        seed_platforms(&self.paths, &owned)?;
        // After the play time: [`PlaytimePolicy::Initial`] fills only a game with no date.
        apply_playtime(&self.paths, self.playtime_policy(ext_id), &times)?;
        apply_last_played(&self.paths, &dates)?;
        Ok(report)
    }

    /// How the store extension `ext_id` wants its play time to meet the library's (`[library] playtime`); [`PlaytimePolicy::Raise`] when its manifest cannot be read.
    fn playtime_policy(&self, ext_id: &str) -> PlaytimePolicy {
        let store = heronite_ext::ExtStore::new(&self.paths.root);
        heronite_ext::package::read_installed(&store.packages_dir().join(ext_id))
            .ok()
            .and_then(|p| p.manifest.library.map(|l| l.playtime))
            .unwrap_or_default()
    }

    /// Removes the games `ext_id` added that `keys` name (a game key, an app name or a store's game id).
    pub(super) fn delete_owned_games(&self, ext_id: &str, keys: &[String]) -> Result<usize, String> {
        let _guard = super::store_pc::commit_guard();
        let meta: LocalMetaFile = json_store::read(&self.paths.local_meta()).map_err(err)?;
        let gone_metas: Vec<&heronite_data::models::LocalGameMeta> = meta
            .games
            .values()
            .filter(|m| m.plugin_id.as_deref() == Some(ext_id))
            .filter(|m| super::store_pc::managed_root(m).is_none())
            .filter(|m| {
                keys.iter().any(|k| {
                    *k == m.app_name
                        || k.strip_prefix("sideload_") == Some(m.app_name.as_str())
                        || m.store_game_id.as_deref() == Some(k.as_str())
                })
            })
            .collect();
        let gone: Vec<String> = gone_metas.iter().map(|m| m.app_name.clone()).collect();
        let covers: Vec<String> = gone_metas.iter().filter_map(|m| super::store_covers::fetched_file(m)).collect();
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
        super::store_covers::remove_files(&covers);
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

/// The system of a game Heronite does not start (`launch` `none`, or `emulator` with an emulator or profile the user does not have): its `platform` when that is one of the app's platform ids.
fn listed_system(entry: &StoreGameEntry) -> Option<&'static heronite_metadata::platforms::Platform> {
    if !matches!(entry.launch, StoreLaunchKind::None | StoreLaunchKind::Emulator { .. }) {
        return None;
    }
    heronite_metadata::platforms::by_id(&entry.platform.as_deref()?.trim().to_ascii_lowercase())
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
    /// How to install it ([`INSTALL_PLAN_KEY`]).
    install_plan: Option<Value>,
    /// Its cover on the store's server ([`EXT_COVER_KEY`]).
    cover: Option<Value>,
    /// The system of a store game Heronite does not start ([`listed_system`]), or of an emulated one.
    platform_id: Option<String>,
    /// Its `emulator` launch as the store gave it ([`EXT_LAUNCH_KEY`]).
    launch: Option<Value>,
    /// Started by one of the user's emulators: its overlay entry was written as an emulated game's.
    emulated: bool,
    /// Only the store's listing changes. Keep the program and installation under the same ownership.
    local_install: bool,
    /// The ROM of an `emulator` game listed for an emulator or a profile the user does not have:
    /// the game is installed while it is there.
    rom: Option<heronite_data::models::LocalGameRom>,
}

/// `entry`'s install plan as the overlay keeps it, installed or not.
fn install_plan_value(entry: &StoreGameEntry) -> Option<Value> {
    let plan: &InstallPlan = entry.install_plan.as_ref()?;
    serde_json::to_value(plan).ok()
}

/// `entry`'s cover on its server as the overlay keeps it ([`EXT_COVER_KEY`]): the address and the secret's name (never its value), and the `coverUrl` given beside it, which the fetched picture may replace as the game's art.
fn cover_record(entry: &StoreGameEntry) -> Option<Value> {
    let mut record = serde_json::to_value(entry.cover.as_ref()?).ok()?;
    if let Some(url) = &entry.cover_url {
        record["coverUrl"] = json!(url);
    }
    Some(record)
}

/// Marks the overlay entries of `games` as `ext_id`'s, from the store `store` when given (`source = "ext:<store>"`). Answers the fetched covers no game has any more (the store gives none now).
fn tag_owned(paths: &heronite_data::DataPaths, games: &[OwnedGame], ext_id: &str, store: Option<&str>) -> Result<Vec<String>, String> {
    let mut dropped = Vec::new();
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
                if g.local_install {
                    m.title = g.title.trim().to_owned();
                } else {
                    m.extra.remove(PC_INSTALL_KEY);
                }
                if !g.local_install || g.platform_id.is_some() {
                    m.platform_id = g.platform_id.clone();
                }
                match &g.install_plan {
                    Some(plan) => m.extra.insert(INSTALL_PLAN_KEY.to_owned(), plan.clone()),
                    None => m.extra.remove(INSTALL_PLAN_KEY),
                };
                match &g.launch {
                    Some(launch) => m.extra.insert(EXT_LAUNCH_KEY.to_owned(), launch.clone()),
                    None => m.extra.remove(EXT_LAUNCH_KEY),
                };
                let fetched = m.extra.get(EXT_COVER_KEY).and_then(|c| Some((c.get("url")?.clone(), c.get("file")?.clone())));
                match (&g.cover, fetched) {
                    (Some(cover), fetched) => {
                        let mut record = cover.clone();
                        // The same address: the file fetched from it is still the cover.
                        if let Some((_, file)) = fetched.filter(|(url, _)| Some(url) == cover.get("url")) {
                            record["file"] = file;
                        }
                        m.extra.insert(EXT_COVER_KEY.to_owned(), record);
                    }
                    (None, fetched) => {
                        dropped.extend(fetched.and_then(|(_, file)| file.as_str().map(str::to_owned)));
                        m.extra.remove(EXT_COVER_KEY);
                    }
                }
                if !g.emulated && !g.local_install {
                    not_emulated(m);
                    if let Some(exe) = &m.remapped_executable {
                        m.extra.insert("extStoreExecutable".into(), Value::String(exe.clone()));
                    } else {
                        m.extra.remove("extStoreExecutable");
                    }
                    m.roms = g.rom.clone().map(|rom| vec![rom]);
                }
            }
        }
        Ok(())
    })
    .map_err(err)?;
    Ok(dropped)
}

/// Makes the overlay entry `m` of a store game no emulator starts (any more) read as such: its program's (`exec`), else none.
fn not_emulated(m: &mut heronite_data::models::LocalGameMeta) {
    if m.launch_kind == "emulator" {
        m.emulator_id = None;
        m.emulator_profile_id = None;
        m.emulator_name = None;
        m.roms = None;
        m.launcher_args = None;
    }
    let program = m.remapped_executable.as_deref().is_some_and(|e| !e.trim().is_empty());
    m.launch_kind = if program { "executable".into() } else { String::new() };
}

enum InstallUpdate<'a> {
    Store { installed: bool, system: Option<&'static str> },
    Local(&'a StoreGameEntry),
}

/// Apply the store's installed flag and listed system, or just the title and public cover of a local installation.
fn set_install_fields(paths: &heronite_data::DataPaths, flags: &HashMap<String, InstallUpdate<'_>>) -> Result<(), String> {
    json_store::update_value(&paths.sideload_library(), |doc| {
        if let Some(list) = doc.get_mut("games").and_then(Value::as_array_mut) {
            for g in list.iter_mut().filter_map(Value::as_object_mut) {
                let Some(update) = g.get("app_name").and_then(Value::as_str).and_then(|a| flags.get(a)) else { continue };
                let (installed, system) = match update {
                    InstallUpdate::Store { installed, system } => (*installed, *system),
                    InstallUpdate::Local(entry) => {
                        g.insert("title".into(), json!(entry.title.trim()));
                        if let Some(cover) = public_cover(entry) {
                            g.insert("art_square".into(), json!(cover));
                        }
                        continue;
                    }
                };
                g.insert("is_installed".into(), Value::Bool(installed));
                if let Some(system) = system {
                    g.insert("is_linux_native".into(), Value::Bool(false));
                    if let Some(install) = g.get_mut("install").and_then(Value::as_object_mut) {
                        install.insert("platform".into(), json!(system));
                    }
                }
            }
        }
        Ok(())
    })
    .map_err(err)
}

/// Adds the name of each game's system ([`OwnedGame::platform_id`]) to its metadata's platforms, as a ROM import does, so the game page, the Platform filter and `games.get` name it.
fn seed_platforms(paths: &heronite_data::DataPaths, games: &[OwnedGame]) -> Result<(), String> {
    // An emulated game's system is its profile's, named when it was written.
    let names: Vec<(&str, &str)> = games
        .iter()
        .filter(|g| !g.emulated)
        .filter_map(|g| Some((g.app_name.as_str(), heronite_metadata::platforms::by_id(g.platform_id.as_deref()?)?.name)))
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    let has = |file: &MetadataFile, app: &str, name: &str| {
        file.games.get(&format!("sideload:{app}")).is_some_and(|m| m.platforms.iter().any(|p| p.eq_ignore_ascii_case(name)))
    };
    // Nothing new: the file is not written again.
    let current: MetadataFile = json_store::read(&paths.metadata()).map_err(err)?;
    if names.iter().all(|(app, name)| has(&current, app, name)) {
        return Ok(());
    }
    json_store::update::<MetadataFile, _>(&paths.metadata(), |file| {
        for (app, name) in &names {
            heronite_emulation::import::seed_platforms(file, app, Some(name));
        }
        Ok(())
    })
    .map_err(err)
}

/// Writes the play time a store counted (`(app name, title, minutes)`) the way the extension's `[library] playtime` says: [`PlaytimePolicy::Raise`] takes the store's when it is larger than what the library has, [`PlaytimePolicy::Initial`] only for a game never played here.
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

/// Writes the dates a store last saw its games played (`(app name, date)`, in the library's form) where the library has none or an earlier one: a game's last play never goes back.
fn apply_last_played(paths: &heronite_data::DataPaths, dates: &[(String, String)]) -> Result<(), String> {
    if dates.is_empty() {
        return Ok(());
    }
    json_store::update_value_if_changed(&paths.timestamps(), |root| {
        for (app, at) in dates {
            raise_last_played(root, app, at);
        }
        Ok(())
    })
    .map_err(err)
}

/// The timestamps entry of `app` in the document `root`, made when it has none; `None` when it is not an object.
fn timestamps_entry<'a>(root: &'a mut Value, app: &str) -> Option<&'a mut serde_json::Map<String, Value>> {
    if !root.is_object() {
        *root = Value::Object(serde_json::Map::new());
    }
    let map = root.as_object_mut()?;
    map.entry(app.to_owned()).or_insert_with(|| json!({"firstPlayed": "", "lastPlayed": "", "totalPlayed": 0})).as_object_mut()
}

/// Raises the minutes of `app` in the timestamps document `root` to `minutes`; false when it has as many or more.
fn raise_playtime(root: &mut Value, app: &str, minutes: u64) -> bool {
    let Some(entry) = timestamps_entry(root, app) else { return false };
    if entry.get("totalPlayed").and_then(Value::as_f64).unwrap_or(0.) >= minutes as f64 {
        return false;
    }
    entry.insert("totalPlayed".into(), json!(minutes));
    true
}

/// Sets the last play of `app` in the timestamps document `root` to `at` when that is later (a date that does not read as one loses); false when it is not.
fn raise_last_played(root: &mut Value, app: &str, at: &str) -> bool {
    let Some(entry) = timestamps_entry(root, app) else { return false };
    let current = entry.get("lastPlayed").and_then(Value::as_str).filter(|d| !d.is_empty()).map(str::to_owned);
    if current.as_deref() == Some(at) || heronite_data::xbox::later(current, Some(at.to_owned())).as_deref() != Some(at) {
        return false;
    }
    entry.insert("lastPlayed".into(), json!(at));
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
        assert_eq!(after.notes(), Some("Boss rush next"));
        assert_eq!(after.metadata.as_ref().and_then(|m| m.series.clone()).as_deref(), Some("Quail"));
        assert_eq!(heronite_data::ratings::load(&host.paths).get(&key), Some(&88), "4.4 stars");
        assert_eq!(Categories::load(&host.paths).of_game("sideload", "Quail"), ["RPG"]);
        let statuses = heronite_data::status::load_statuses(&host.paths).unwrap();
        assert_eq!(after.status_raw.as_deref(), Some(status_id(Some("playing"), &statuses).unwrap().as_str()));

        let again = LibraryChange { game_key: key.clone(), favourite: Some(true), ..Default::default() };
        assert!(host.write_batch("tester", "Again", vec![again]).unwrap().changes.is_empty());

        assert!(host.revert_batch("someone-else", &entry).is_err());
        host.revert_batch("tester", &entry).unwrap();
        reload(&host);
        let undone = host.game(&key).unwrap();
        assert!(!undone.favourite);
        assert_eq!(undone.notes(), None);
        assert!(undone.metadata.as_ref().is_none_or(|m| m.series.is_none() && m.genres.is_empty()));
        assert!(!heronite_data::ratings::load(&host.paths).contains_key(&key));
        assert!(Categories::load(&host.paths).of_game("sideload", "Quail").is_empty());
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

    fn details() -> BTreeMap<String, Value> {
        BTreeMap::from([
            ("criticScore".to_owned(), json!(87.4)),
            ("websites".to_owned(), json!(["https://quail.example.org", "http://wiki.example.org/Quail_Quest"])),
            (
                "ageRatings".to_owned(),
                json!([{ "system": "pegi", "rating": "12", "descriptors": ["Violence"] }, { "system": "ESRB", "rating": "e10" }]),
            ),
        ])
    }

    #[test]
    fn the_score_links_and_age_ratings_round_trip_and_their_undo_clears_them() {
        use heronite_ext::library_host::LibraryHost;
        let dir = tempfile::tempdir().unwrap();
        let (host, key) = host_with_game(dir.path());
        let change = |metadata| LibraryChange { game_key: key.clone(), metadata, ..Default::default() };
        let entry = host.write_batch("tester", "Details", vec![change(details())]).unwrap();
        let fields: Vec<&str> = entry.changes.iter().map(|d| d.field.as_str()).collect();
        assert_eq!(fields, ["metadata.ageRatings", "metadata.criticScore", "metadata.websites"]);

        reload(&host);
        let md = host.get_game(&key).unwrap().unwrap().metadata;
        assert_eq!(md["criticScore"], json!(87), "rounded, as the Details tab rounds it");
        assert_eq!(md["websites"], json!(["https://quail.example.org", "http://wiki.example.org/Quail_Quest"]));
        assert_eq!(
            md["ageRatings"],
            json!([{ "system": "pegi", "rating": "12", "descriptors": ["Violence"] }, { "system": "esrb", "rating": "E10+" }])
        );
        let given_back: BTreeMap<String, Value> =
            ["criticScore", "websites", "ageRatings"].into_iter().map(|f| (f.to_owned(), md[f].clone())).collect();
        assert!(
            host.write_batch("tester", "Again", vec![change(given_back)]).unwrap().changes.is_empty(),
            "what games.get gives is what was written"
        );

        host.revert_batch("tester", &entry).unwrap();
        reload(&host);
        let md = host.get_game(&key).unwrap().unwrap().metadata;
        assert!(!md.contains_key("criticScore") && !md.contains_key("ageRatings"), "{md:?}");
        assert_eq!(md["websites"], json!([]));

        let cleared = BTreeMap::from([("criticScore".to_owned(), Value::Null), ("websites".to_owned(), json!([]))]);
        host.write_batch("tester", "Details", vec![change(details())]).unwrap();
        reload(&host);
        host.write_batch("tester", "Clear", vec![change(cleared)]).unwrap();
        reload(&host);
        let md = host.get_game(&key).unwrap().unwrap().metadata;
        assert!(!md.contains_key("criticScore") && md["websites"] == json!([]) && md.contains_key("ageRatings"));
    }

    fn refused(field: &str, value: Value) -> String {
        metadata_value(field, &value).unwrap_err()
    }

    #[test]
    fn a_score_is_a_number_from_0_to_100() {
        assert_eq!(refused("criticScore", json!(100.5)), "metadata.criticScore takes a number from 0 to 100");
        assert_eq!(refused("criticScore", json!("92")), "metadata.criticScore takes a number from 0 to 100");
        assert_eq!(metadata_value("criticScore", &json!(0)).unwrap(), json!(0));
    }

    #[test]
    fn links_are_a_list() {
        assert_eq!(refused("websites", json!("https://example.org")), "metadata.websites takes a list of web addresses");
    }

    #[test]
    fn a_link_is_an_https_or_http_address() {
        assert_eq!(
            refused("websites", json!(["ftp://example.org/game"])),
            "metadata.websites: link 1: only https:// and http:// addresses are links"
        );
        assert!(refused("websites", json!(["https://ok.example.org", "example.org"]))
            .starts_with("metadata.websites: link 2: it is not a web address"));
    }

    #[test]
    fn a_link_with_a_user_name_or_password_is_refused() {
        assert!(refused("websites", json!(["https://me:secret@example.org"]))
            .ends_with("an address with a user name or password is not a link"));
    }

    #[test]
    fn a_link_is_checked_as_a_surface_text() {
        assert!(refused("websites", json!(["https://example.org/\u{202e}gpj.exe"])).contains("invisible formatting characters"));
    }

    #[test]
    fn a_link_is_given_once() {
        assert_eq!(
            refused("websites", json!(["https://example.org", "https://EXAMPLE.org/"])),
            "metadata.websites: link 2: the list has it twice"
        );
    }

    #[test]
    fn a_game_takes_at_most_20_links() {
        let many: Vec<String> = (0..21).map(|i| format!("https://example.org/{i}")).collect();
        assert_eq!(refused("websites", json!(many)), "metadata.websites takes at most 20 links");
    }

    #[test]
    fn an_age_rating_names_a_board_heronite_knows() {
        assert_eq!(
            refused("ageRatings", json!([{ "system": "bbfc", "rating": "12" }])),
            "metadata.ageRatings: \"bbfc\" is not a rating board Heronite knows (esrb, pegi, usk, classind, acb, cero, grac, steam)"
        );
    }

    #[test]
    fn an_age_rating_is_one_the_board_gives() {
        assert_eq!(
            refused("ageRatings", json!([{ "system": "pegi", "rating": "13" }])),
            "metadata.ageRatings: PEGI has no rating \"13\" (it has 3, 7, 12, 16, 18)"
        );
        assert!(refused("ageRatings", json!([{ "system": "steam", "rating": 0 }])).ends_with("(it rates by age, from 1 to 21)"));
        assert_eq!(
            metadata_value("ageRatings", &json!([{ "system": "steam", "rating": 16 }])).unwrap(),
            json!([{ "system": "steam", "rating": "16" }])
        );
    }

    #[test]
    fn a_board_is_given_once() {
        assert_eq!(
            refused("ageRatings", json!([{ "system": "pegi", "rating": "12" }, { "system": "PEGI", "rating": "16" }])),
            "metadata.ageRatings: PEGI is given twice (one rating per board)"
        );
    }

    #[test]
    fn an_age_rating_s_descriptors_are_checked_as_surface_texts() {
        let e = refused("ageRatings", json!([{ "system": "esrb", "rating": "T", "descriptors": ["Blood\nand gore"] }]));
        assert_eq!(e, "metadata.ageRatings: ESRB: a descriptor has control characters or line breaks");
    }

    #[test]
    fn age_ratings_are_a_list_of_objects() {
        assert_eq!(refused("ageRatings", json!("PEGI 12")), "metadata.ageRatings takes a list of { system, rating, descriptors? }");
    }

    #[test]
    fn pictures_and_what_runs_a_game_cannot_be_written() {
        for field in ["cover", "hero", "logo", "hidden", "executable"] {
            assert_eq!(refused(field, json!("x")), format!("metadata.{field} cannot be written"));
        }
    }

    fn store_entry(id: &str, launch: StoreLaunchKind) -> StoreGameEntry {
        StoreGameEntry {
            store_game_id: id.into(),
            title: format!("Game {id}"),
            installed: false,
            install_path: None,
            playtime_mins: None,
            last_played: None,
            cover_url: None,
            cover: None,
            platform: None,
            launch,
            install_plan: None,
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn sync_updates_the_listing_and_plan_without_replacing_a_local_install() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = host_with_game(dir.path());
        let mut entry = store_entry("showcase:quail", StoreLaunchKind::None);
        let app = entry.app_name("indiegala");
        let key = format!("sideload_{app}");
        let sync = |entry| {
            host.write_store_games("indiegala-library", "indiegala", vec![entry]).unwrap();
            reload(&host);
            host.game(&key).unwrap()
        };
        entry.platform = Some("pc".into());
        entry.install_plan = Some(InstallPlan::PcDownload { platforms: vec!["windows".into()] });
        entry.extra.insert(PC_INSTALL_KEY.into(), json!({"state":"external", "root":"/not-from-the-store"}));
        let before = sync(entry.clone());
        assert!(!before.installed);
        assert!(!before.meta.as_ref().unwrap().extra.contains_key(PC_INSTALL_KEY));
        assert_eq!(super::super::pc_client::supported(&before), cfg!(windows));
        for state in ["choose", "installer"] {
            let pending = json!({"state":state, "root":dir.path(), "platform":"windows", "file":null});
            json_store::update::<LocalMetaFile, _>(&host.paths.local_meta(), |meta| {
                meta.games.get_mut(&app).unwrap().extra.insert(PC_INSTALL_KEY.into(), pending.clone());
                Ok(())
            })
            .unwrap();
            let game = sync(entry.clone());
            assert!(!game.installed);
            assert_eq!(game.meta.as_ref().unwrap().extra[PC_INSTALL_KEY], pending);
        }
        let file = dir.path().join("Quail.exe");
        let exe = file.to_str().unwrap();
        assert!(sideload::set_program(&host.paths, &app, exe, SideloadPlatform::Windows).unwrap());
        let record = json!({"state":"ready", "root":dir.path(), "platform":"windows", "file":"Quail.exe"});
        json_store::update::<LocalMetaFile, _>(&host.paths.local_meta(), |meta| {
            let m = meta.games.get_mut(&app).unwrap();
            m.extra.insert(PC_INSTALL_KEY.into(), record.clone());
            m.notes = Some("keep my notes".into());
            Ok(())
        })
        .unwrap();
        entry.title = "Quail Returns".into();
        entry.cover_url = Some("https://example.org/updated.jpg".into());
        entry.install_plan =
            Some(InstallPlan::Handoff { uri: "https://example.org/library".into(), label: None, provider: None, product_id: None });
        sync(entry.clone());
        let probe = heronite_launch::probe::FakeProbe::new("/home/test").with_path(exe);
        heronite_launch::install_state::refresh_local_install_states(&host.paths, &probe).unwrap();
        reload(&host);
        let game = host.game(&key).unwrap();
        let m = game.meta.as_deref().unwrap();
        assert!(game.installed);
        assert!(!super::super::pc_client::supported(&game));
        assert_eq!(game.game.install.platform.as_deref(), Some("Windows"));
        assert_eq!(game.game.is_linux_native, Some(false));
        assert_eq!(game.game.install.executable.as_deref(), Some(exe));
        assert_eq!(m.remapped_executable.as_deref(), Some(exe));
        assert_eq!(m.launch_kind, "executable");
        assert_eq!(m.notes.as_deref(), Some("keep my notes"));
        assert_eq!(m.title, entry.title);
        assert_eq!(game.game.title, entry.title);
        assert_eq!(game.game.art_square, public_cover(&entry));
        assert_eq!(m.extra[INSTALL_PLAN_KEY]["kind"], "handoff");
        assert_eq!(m.extra[PC_INSTALL_KEY], record);

        // The overlay still has the same app name, but the new owner cannot inherit a program.
        host.write_store_games("another-extension", "indiegala", vec![entry]).unwrap();
        reload(&host);
        let game = host.game(&key).unwrap();
        assert!(!game.installed);
        let m = game.meta.as_deref().unwrap();
        assert!(m.remapped_executable.is_none() && !m.extra.contains_key(PC_INSTALL_KEY));
        assert_eq!(game.game.install.executable.as_deref(), Some(""));
    }

    #[test]
    fn manual_links_survive_sync_and_uninstall_sticks_even_if_the_file_remains() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = host_with_game(dir.path());
        let entry = store_entry("quail", StoreLaunchKind::None);
        let app = entry.app_name("humble");
        let key = format!("sideload_{app}");
        let file = dir.path().join("run");
        let exe = file.to_str().unwrap();
        let probe = heronite_launch::probe::FakeProbe::new("/home/test").with_path(exe);
        let sync = || {
            host.write_store_games("humble-library", "humble", vec![entry.clone()]).unwrap();
            heronite_launch::install_state::refresh_local_install_states(&host.paths, &probe).unwrap();
            reload(&host);
            host.game(&key).unwrap()
        };
        assert!(!sync().installed);
        assert!(sideload::set_program(&host.paths, &app, exe, SideloadPlatform::Linux).unwrap());
        let game = sync();
        assert!(game.installed);
        assert_eq!(game.game.install.executable.as_deref(), Some(exe));
        assert_eq!(game.game.is_linux_native, Some(true));
        assert_eq!(game.meta.as_ref().unwrap().remapped_executable.as_deref(), Some(exe));
        let offline = heronite_launch::probe::FakeProbe::new("/home/test");
        heronite_launch::install_state::refresh_local_install_states(&host.paths, &offline).unwrap();
        assert!(sync().installed, "the local program is available again");
        assert!(super::super::pc_has_record(&game));
        super::super::store_pc::pc_clear(&host.paths, &app).unwrap();
        assert!(!sync().installed);
        assert!(!sync().installed);
    }

    #[test]
    fn store_games_are_tagged_and_only_their_owner_removes_them() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = host_with_game(dir.path());
        let entry = |id: &str| store_entry(id, StoreLaunchKind::Uri { uri: format!("romm://play/{id}") });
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
    fn a_store_moves_the_last_play_forward_only() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = host_with_game(dir.path());
        let key = format!("sideload_{}", heronite_ext::ext_store_app_name("psn", "1"));
        let sync = |last: Option<&str>| {
            let entry = StoreGameEntry { last_played: last.map(str::to_owned), ..store_entry("1", StoreLaunchKind::None) };
            host.write_store_games("psn-ext", "psn", vec![entry]).unwrap();
            Library::load(&host.paths).unwrap().get(&key).unwrap().last_played.clone()
        };
        assert_eq!(sync(None), None, "no date, none written");
        assert_eq!(sync(Some("2026-03-01T10:00:00.000Z")).as_deref(), Some("2026-03-01T10:00:00.000Z"));
        assert_eq!(sync(Some("2026-01-01T10:00:00.000Z")).as_deref(), Some("2026-03-01T10:00:00.000Z"), "an older date is ignored");
        assert_eq!(sync(None).as_deref(), Some("2026-03-01T10:00:00.000Z"));
        assert_eq!(sync(Some("2026-04-02T08:30:00.000Z")).as_deref(), Some("2026-04-02T08:30:00.000Z"));
        let times = json_store::read_value(&host.paths.timestamps()).unwrap();
        let app = heronite_ext::ext_store_app_name("psn", "1");
        assert_eq!(times[&app]["totalPlayed"], 0, "a date alone gives no play time");

        let mut root = json!({ "a": { "firstPlayed": "", "lastPlayed": "not a date", "totalPlayed": 3 } });
        assert!(raise_last_played(&mut root, "a", "2026-01-01T00:00:00.000Z"), "a date that does not read as one loses");
        assert!(!raise_last_played(&mut root, "a", "2026-01-01T00:00:00.000Z"));
        assert_eq!(root["a"], json!({ "firstPlayed": "", "lastPlayed": "2026-01-01T00:00:00.000Z", "totalPlayed": 3 }));
    }

    #[test]
    fn a_listed_console_game_keeps_its_platform_and_says_why_it_does_not_start() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = host_with_game(dir.path());
        let with_platform = |id: &str, platform: &str, launch: StoreLaunchKind| StoreGameEntry {
            platform: Some(platform.into()),
            ..store_entry(id, launch)
        };
        let games = vec![
            with_platform("ps4", "Sony_PlayStation4", StoreLaunchKind::None),
            with_platform("unknown", "sony_playstation9", StoreLaunchKind::None),
            with_platform("web", "sony_playstation4", StoreLaunchKind::Uri { uri: "https://store.example.org/play".into() }),
        ];
        host.write_store_games("psn-ext", "psn-test", games.clone()).unwrap();
        host.write_store_games("psn-ext", "psn-test", games).unwrap();

        let app = |id: &str| heronite_ext::ext_store_app_name("psn-test", id);
        let lib = Library::load(&host.paths).unwrap();
        let game = |id: &str| lib.get(&format!("sideload_{}", app(id))).unwrap().clone();
        let ps4 = game("ps4");
        assert_eq!(ps4.game.install.platform.as_deref(), Some("sony_playstation4"));
        assert_eq!(ps4.game.is_linux_native, Some(false));
        assert_eq!(ps4.meta.as_ref().and_then(|m| m.platform_id.as_deref()), Some("sony_playstation4"));
        let metadata: MetadataFile = json_store::read(&host.paths.metadata()).unwrap();
        assert_eq!(metadata.games[&format!("sideload:{}", app("ps4"))].platforms, ["PlayStation 4"], "named once, also after two syncs");
        let systems = crate::collection::organize::system_extras(&lib).systems;
        assert_eq!(systems.get(&ps4.key).map(String::as_str), Some("PlayStation 4"));
        assert_eq!(
            crate::runtime::listed_only(&ps4).as_deref(),
            Some("Game ps4 is listed by psn-test and cannot be started from Heronite")
        );

        // A platform the app does not know, or a game it starts: as before.
        let unknown = game("unknown");
        assert_eq!(unknown.game.install.platform.as_deref(), Some("linux"));
        assert_eq!(unknown.meta.as_ref().and_then(|m| m.platform_id.as_deref()), None);
        assert!(!systems.contains_key(&unknown.key));
        assert!(crate::runtime::listed_only(&unknown).is_some(), "it does not start either");
        let web = game("web");
        assert_eq!(web.meta.as_ref().and_then(|m| m.platform_id.as_deref()), None);
        assert_eq!(crate::runtime::listed_only(&web), None);
    }
}
