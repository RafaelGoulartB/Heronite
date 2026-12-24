//! The Steam store's portrait cover and background ([`STEAM_CAPSULE_KEY`]) of
//! the Collection's Steam games, asked once per app in the idle pass: a newer
//! app's plain CDN paths have neither, or a grey placeholder.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::Result;
use heronite_data::art::{steam_library_cover, steam_library_hero, STEAM_CAPSULE_KEY, STEAM_LISTED_FIELDS};
use heronite_data::json_store;
use heronite_data::library::Library;
use heronite_data::models::{CollectionGameMetadata, MetadataFile};
use serde_json::{json, Value};

use super::MetadataService;
use crate::record;
use crate::sources::{is_field_on, is_on};
use crate::steam;
use crate::steam_capsules::{self, Listed, Picture, BATCH};
use crate::types::MetadataApplyArgs;

const GAP: Duration = Duration::from_secs(1);

/// A game whose record does not say yet what the store lists for its app.
struct Game {
    /// Its key in the metadata file.
    key: String,
    steam_id: String,
    app_name: String,
    runner: String,
    title: String,
    /// The fields its record has at the app's plain CDN path ([`at_plain_path`]), and their key in [`STEAM_CAPSULE_KEY`].
    guessed: Vec<(&'static str, &'static str)>,
    /// What the store listed when it was asked before ([`known`]).
    known: Option<Value>,
}

/// A picture for a field that had a guessed address.
struct Replacement {
    url: String,
    /// The source it is from; `None`: Steam, as before.
    source: Option<String>,
}

/// What the record says the store lists for app `steam_id`, if it was asked.
fn known<'a>(md: &'a CollectionGameMetadata, steam_id: &str) -> Option<&'a Value> {
    md.extra.get(STEAM_CAPSULE_KEY).filter(|c| c.get("appId").and_then(Value::as_str) == Some(steam_id))
}

/// Whether it says so for each of `fields` (2.4.0 kept the cover only).
fn asked(md: &CollectionGameMetadata, steam_id: &str, fields: &[(&str, &str)]) -> bool {
    known(md, steam_id).is_some_and(|c| fields.iter().all(|(_, key)| c.get(*key).is_some()))
}

fn plain_path(field: &str, steam_id: &str) -> String {
    match field {
        "cover" => steam_library_cover(steam_id),
        _ => steam_library_hero(steam_id),
    }
}

fn picture_of<'a>(md: &'a mut CollectionGameMetadata, field: &str) -> &'a mut Option<String> {
    match field {
        "cover" => &mut md.cover_url,
        _ => &mut md.hero_url,
    }
}

/// Whether the record has the app's plain CDN path for `field`, and not because the user chose it.
fn at_plain_path(md: &CollectionGameMetadata, field: &str, steam_id: &str) -> bool {
    let value = if field == "cover" { &md.cover_url } else { &md.hero_url };
    value.as_deref() == Some(plain_path(field, steam_id).as_str()) && !record::is_by_hand(md, field)
}

/// The picture the store lists for `field`, or the address it gave before ([`known`], under `key`)
/// when it does not say: an app it stops listing keeps its pictures.
fn listed_picture(listed: &Listed, known: Option<&Value>, field: &str, key: &str) -> Picture {
    let picture = if field == "cover" { &listed.cover } else { &listed.hero };
    let before = || known?.get(key)?.as_str().filter(|url| !url.is_empty()).map(|url| Picture::At(url.to_owned()));
    match picture {
        Picture::Unknown => before().unwrap_or_default(),
        said => said.clone(),
    }
}

impl MetadataService {
    /// Asks Steam for the portrait cover and the background (each while the
    /// Steam source gives it) of each game linked to a Steam app whose
    /// metadata record does not say yet what the store lists for that app
    /// (when the background fill is on), checking `should_stop` before each
    /// request. A record that has the app's plain CDN path for one of them
    /// gets the listed address, or another source's picture when the app has
    /// none; what the user set or locked stays. Gives way to a bulk job.
    /// Returns how many games got a picture.
    pub fn fill_steam_capsules_while(&self, should_stop: &dyn Fn() -> bool) -> Result<usize> {
        let settings = self.metadata_settings();
        let fields: Vec<(&'static str, &'static str)> = STEAM_LISTED_FIELDS
            .into_iter()
            .filter(|(field, _)| is_on(&settings, "steam") && is_field_on(&settings, "steam", field))
            .collect();
        if !settings.auto_fill_missing || fields.is_empty() || self.job_pending() {
            return Ok(0);
        }
        let should_stop = &|| should_stop() || self.job_pending();
        // The library is dropped before the requests.
        let todo: Vec<Game> = {
            let lib = Library::load_with(&self.paths, true)?;
            let games = lib.games.iter().filter_map(|g| {
                let id = g.tag_steam_id()?;
                let md = g.metadata.as_deref()?;
                (!asked(md, id, &fields)).then(|| Game {
                    key: g.metadata_key(),
                    steam_id: id.to_owned(),
                    app_name: g.app_name.clone(),
                    runner: g.runner.clone(),
                    title: g.title.clone(),
                    guessed: fields.iter().copied().filter(|(field, _)| at_plain_path(md, field, id)).collect(),
                    known: known(md, id).cloned(),
                })
            });
            games.collect()
        };
        let mut seen = HashSet::new();
        let ids: Vec<String> = todo.iter().map(|g| g.steam_id.clone()).filter(|id| seen.insert(id.clone())).collect();
        if ids.is_empty() {
            return Ok(0);
        }
        log::info!("Asking Steam for the pictures of {} app(s)", ids.len());
        let mut found: HashMap<String, Listed> = HashMap::new();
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
                    log::warn!("Steam pictures: GetItems failed: {e:#}");
                    break;
                }
            }
        }
        if found.is_empty() {
            return Ok(0);
        }

        // What goes in the place of each guessed picture, by metadata key and field.
        let mut right: HashMap<(&str, &str), Replacement> = HashMap::new();
        // Those nobody could answer for now: asked again in the next pass.
        let mut open: HashSet<(&str, &str)> = HashSet::new();
        for game in &todo {
            let Some(listed) = found.get(&game.steam_id) else { continue };
            for &(field, name) in &game.guessed {
                let at = (game.key.as_str(), field);
                let plain = plain_path(field, &game.steam_id);
                let answer = if should_stop() {
                    None
                } else {
                    let picture = listed_picture(listed, game.known.as_ref(), field, name);
                    match steam::address(&self.http, &self.steam, &picture, &plain) {
                        Some(Some(url)) => Some(Some(Replacement { url, source: None })),
                        Some(None) => self.picture_of_another_source(game, field),
                        None => None,
                    }
                };
                match answer {
                    Some(Some(replacement)) => {
                        right.insert(at, replacement);
                    }
                    Some(None) => {}
                    None => {
                        open.insert(at);
                    }
                }
            }
        }

        json_store::update::<MetadataFile, _>(&self.paths.metadata(), |file| {
            let mut pictured = 0;
            for game in &todo {
                let (key, id) = (game.key.as_str(), game.steam_id.as_str());
                let (Some(listed), Some(md)) = (found.get(id), file.games.get_mut(key)) else { continue };
                if asked(md, id, &fields) {
                    continue;
                }
                let mut entry = known(md, id).cloned().unwrap_or_else(|| json!({ "appId": id }));
                let mut found_one = false;
                for (field, name) in &fields {
                    if open.contains(&(key, *field)) {
                        continue;
                    }
                    let picture = listed_picture(listed, Some(&entry), field, name);
                    found_one |= picture.own().is_some();
                    entry[*name] = json!(picture.own().unwrap_or_default());
                    // The user may have chosen another one meanwhile.
                    if let Some(right) = right.get(&(key, *field)).filter(|_| at_plain_path(md, field, id)) {
                        *picture_of(md, field) = Some(right.url.clone());
                        if let Some(source) = &right.source {
                            md.field_sources.insert((*field).to_owned(), source.clone());
                            found_one = true;
                        }
                    }
                }
                pictured += usize::from(found_one);
                md.extra.insert(STEAM_CAPSULE_KEY.to_owned(), entry);
            }
            Ok(pictured)
        })
    }

    /// The `field` picture of a game whose Steam app has none, from the first source that has it.
    /// Nothing is saved. `Some(None)`: no source has it; `None`: one of them did not answer.
    fn picture_of_another_source(&self, game: &Game, field: &str) -> Option<Option<Replacement>> {
        let args = MetadataApplyArgs {
            app_name: game.app_name.clone(),
            runner: game.runner.clone(),
            title: game.title.clone(),
            steam_app_id: Some(game.steam_id.clone()),
            source: Some("auto".into()),
            overwrite_existing: Some(true),
            preserve_manual: Some(true),
            only_fields: Some(vec![field.to_owned()]),
            ..Default::default()
        };
        let (preview, asked) =
            self.preview(&args).inspect_err(|e| log::warn!("Another picture than Steam's for {}: {e:#}", game.key)).ok()?;
        let mut proposed = preview.proposed;
        let url =
            picture_of(&mut proposed, field).take().filter(|url| url.starts_with("http") && *url != plain_path(field, &game.steam_id));
        // A picture of a game the sources are not sure of is not used.
        match url.filter(|_| preview.review.is_none()) {
            Some(url) => Some(Some(Replacement { url, source: proposed.field_sources.get(field).cloned() })),
            None if preview.offline || !asked.unreachable.is_empty() => None,
            None => Some(None),
        }
    }
}
