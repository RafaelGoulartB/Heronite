//! The library's structure an extension organises: categories it creates,
//! renames and deletes, smart categories it creates and deletes (only its
//! own), statuses it adds. Each is written as the user's own editors write it
//! (Manage categories, the smart category editor, Manage statuses) and is one
//! entry of the extension's undo history, which puts back what was there and
//! never takes away what the user did since: a category renamed back keeps
//! the games put in it meanwhile, one deleted comes back with its games and
//! where the filter and the saved views picked it, a smart category or a
//! status it made stays when the user changed or used it.

use std::time::{SystemTime, UNIX_EPOCH};

use heronite_data::categories::{self, Categories};
use heronite_data::json_store;
use heronite_data::models::LocalMetaFile;
use heronite_data::smart_groups::{self, Rule, SmartGroup, SmartGroups};
use heronite_data::status;
use heronite_data::ui_state::UiState;
use heronite_ext::library_host::{NamedItem, NewSmartGroup};
use heronite_ext::{FieldDelta, UndoEntry};
use serde_json::{json, Value};

use super::library_host::AppLibraryHost;
use super::view_follow::{category_refs, smart_group_refs, ViewFollow, ViewRefs};

/// The start of the field of every change below: none names a game.
pub(super) const STRUCTURE_PREFIX: &str = "library.";
/// A category made (`before` null, `after` `{ name }`), renamed (`before`
/// `{ name }`, `after` `{ name, groups: [{ id, before, after }] }`: the
/// rules of the smart categories that followed) or deleted (`before`
/// `{ name, games, views }`, `after` null).
const CATEGORY_FIELD: &str = "library.category";
/// A smart category made (`after` `{ group }`) or deleted (`before`
/// `{ group, index, views }`).
const SMART_GROUP_FIELD: &str = "library.smartGroup";
/// A status made (`after` `{ id, name }`).
const STATUS_FIELD: &str = "library.status";
/// The key of a smart category that says which extension made it (one of
/// the keys the editor and Heronite's other versions keep as they are).
const MADE_BY_KEY: &str = "extension";

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn entry(ext_id: &str, label: &str, field: &str, before: Value, after: Value) -> UndoEntry {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    UndoEntry {
        id: format!("{:x}{:08x}", now.as_secs(), now.subsec_nanos()),
        ext_id: ext_id.to_owned(),
        label: label.to_owned(),
        created_at: now.as_secs(),
        changes: vec![FieldDelta { game_key: String::new(), field: field.to_owned(), before, after }],
    }
}

/// The name of `names` that is `name` whatever its case, but `except`.
fn taken<'a>(names: impl IntoIterator<Item = &'a str>, name: &str, except: Option<&str>) -> Option<&'a str> {
    let wanted = name.to_lowercase();
    names.into_iter().find(|n| Some(*n) != except && n.to_lowercase() == wanted)
}

/// The extension that made smart category `g`, if one did.
fn made_by(g: &SmartGroup) -> Option<&str> {
    g.extra.get(MADE_BY_KEY).and_then(Value::as_str)
}

fn views_of(value: &Value) -> ViewRefs {
    ViewRefs::from_value(value.get("views").unwrap_or(&Value::Null))
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

impl AppLibraryHost {
    /// `games.createCategory`: a new, empty category.
    pub(super) fn write_new_category(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, String), String> {
        let name = categories::checked_name(name).map_err(err)?;
        if let Some(other) = taken(Categories::load(&self.paths).names(), &name, None) {
            return Err(format!("a category named “{other}” exists already"));
        }
        categories::add_category(&self.paths, &name).map_err(err)?;
        Ok((entry(ext_id, label, CATEGORY_FIELD, Value::Null, json!({ "name": name })), name))
    }

    /// `games.renameCategory`, as Manage categories renames: its games, the
    /// smart categories' rules and (through the [`ViewFollow`]) the filter
    /// and the saved views follow. Never onto another category.
    pub(super) fn write_category_rename(&self, ext_id: &str, label: &str, from: &str, to: &str) -> Result<(UndoEntry, ViewFollow), String> {
        let to = categories::checked_name(to).map_err(err)?;
        let cats = Categories::load(&self.paths);
        if !cats.exists(from) {
            return Err(format!("there is no category “{from}”"));
        }
        if from == to {
            return Err(format!("the category is named “{to}” already"));
        }
        if let Some(other) = taken(cats.names(), &to, Some(from)) {
            return Err(format!("a category named “{other}” exists already: two categories are not merged"));
        }
        let mut groups = SmartGroups::load(&self.paths).groups;
        let rules: Vec<Value> = groups.iter().map(|g| g.rule.to_value()).collect();
        let followed = smart_groups::rename_category(&mut groups, from, Some(&to));
        categories::rename_category(&self.paths, from, &to).map_err(err)?;
        let mut changed = Vec::new();
        if followed {
            for (g, before) in groups.iter().zip(rules) {
                let after = g.rule.to_value();
                if after != before {
                    changed.push(json!({ "id": g.id, "before": before, "after": after }));
                }
            }
            smart_groups::save(&self.paths, &groups).map_err(err)?;
        }
        let entry = entry(ext_id, label, CATEGORY_FIELD, json!({ "name": from }), json!({ "name": to, "groups": changed }));
        Ok((entry, ViewFollow::CategoryRenamed { from: from.to_owned(), to }))
    }

    /// `games.deleteCategory`, as Manage categories removes one: its games
    /// stay in the library, the smart categories' rules keep naming it (as
    /// they do after the user removes one), and what an undo needs is kept:
    /// its games and where it was picked. `None`: there is no such category.
    pub(super) fn write_category_delete(&self, ext_id: &str, label: &str, name: &str) -> Result<Option<(UndoEntry, ViewFollow)>, String> {
        let cats = Categories::load(&self.paths);
        if !cats.exists(name) {
            return Ok(None);
        }
        let games = cats.games_in(name);
        let refs = category_refs(&UiState::load(&self.app_paths), name);
        categories::remove_category(&self.paths, name).map_err(err)?;
        let before = json!({ "name": name, "games": games, "views": refs.to_value() });
        Ok(Some((entry(ext_id, label, CATEGORY_FIELD, before, Value::Null), ViewFollow::CategoryRemoved(name.to_owned()))))
    }

    /// `games.createSmartGroup`: a smart category after the others, marked as
    /// `ext_id`'s.
    pub(super) fn write_new_smart_group(&self, ext_id: &str, label: &str, group: NewSmartGroup) -> Result<(UndoEntry, String), String> {
        let mut all = SmartGroups::load(&self.paths);
        if let Some(other) = taken(all.groups.iter().map(|g| g.name.as_str()), &group.name, None) {
            return Err(format!("a smart category named “{other}” exists already"));
        }
        let mut made = SmartGroup::new(all.new_id(), group.name, group.rule);
        made.pinned = group.pinned;
        made.extra.insert(MADE_BY_KEY.into(), json!(ext_id));
        let id = made.id.clone();
        let after = json!({ "group": made.to_value() });
        all.groups.push(made);
        smart_groups::save(&self.paths, &all.groups).map_err(err)?;
        Ok((entry(ext_id, label, SMART_GROUP_FIELD, Value::Null, after), id))
    }

    /// `games.deleteSmartGroup`: only a smart category `ext_id` made.
    /// `None`: there is none with that id (the user deleted it).
    pub(super) fn write_smart_group_delete(&self, ext_id: &str, label: &str, id: &str) -> Result<Option<(UndoEntry, ViewFollow)>, String> {
        let mut all = SmartGroups::load(&self.paths).groups;
        let Some(index) = all.iter().position(|g| g.id == id) else { return Ok(None) };
        if made_by(&all[index]) != Some(ext_id) {
            return Err(format!(
                "the smart category “{}” was not created by this extension: only the user deletes it, in Manage categories",
                all[index].name
            ));
        }
        let refs = smart_group_refs(&UiState::load(&self.app_paths), id);
        let gone = all.remove(index);
        smart_groups::save(&self.paths, &all).map_err(err)?;
        let before = json!({ "group": gone.to_value(), "index": index, "views": refs.to_value() });
        Ok(Some((entry(ext_id, label, SMART_GROUP_FIELD, before, Value::Null), ViewFollow::SmartGroupRemoved(id.to_owned()))))
    }

    /// `games.createStatus`: a status of the user's own, after the others,
    /// as Manage statuses adds one.
    pub(super) fn write_new_status(&self, ext_id: &str, label: &str, name: &str) -> Result<(UndoEntry, NamedItem), String> {
        let statuses = status::load_statuses(&self.paths).map_err(err)?;
        let names = statuses.iter().flat_map(|s| [s.name.as_str(), status::status_label(&s.name)]);
        if let Some(other) = taken(names, name, None) {
            return Err(format!("a status named “{other}” exists already"));
        }
        let mut made = status::new_custom_status(name, &statuses);
        // Two in the same millisecond would share the clock's id.
        let base = made.id.clone();
        let mut n = 1;
        while statuses.iter().any(|s| s.id == made.id) {
            made.id = format!("{base}_{n}");
            n += 1;
        }
        let item = NamedItem { id: made.id.clone(), name: made.name.clone() };
        status::upsert_status(&self.paths, made).map_err(err)?;
        Ok((entry(ext_id, label, STATUS_FIELD, Value::Null, json!({ "id": item.id, "name": item.name })), item))
    }

    /// Takes back the structure changes of an undo entry (the newest first);
    /// gives how the view state follows.
    pub(super) fn revert_structure(&self, ext_id: &str, deltas: &[&FieldDelta]) -> Result<Vec<ViewFollow>, String> {
        let mut follows = Vec::new();
        for d in deltas.iter().rev() {
            let follow = match d.field.as_str() {
                CATEGORY_FIELD => self.revert_category(ext_id, &d.before, &d.after)?,
                SMART_GROUP_FIELD => self.revert_smart_group(ext_id, &d.before, &d.after)?,
                STATUS_FIELD => self.revert_status(ext_id, &d.after)?,
                other => return Err(format!("unknown field {other}")),
            };
            follows.extend(follow);
        }
        Ok(follows)
    }

    fn revert_category(&self, ext_id: &str, before: &Value, after: &Value) -> Result<Option<ViewFollow>, String> {
        let cats = Categories::load(&self.paths);
        match (before.is_null(), after.is_null()) {
            // Made: taken away while it is empty (games the user put in it keep it).
            (true, false) => {
                let name = text(after, "name");
                if !cats.exists(name) {
                    return Ok(None);
                }
                if cats.len_of(name) > 0 {
                    log::info!("extension {ext_id}: undo keeps the category {name:?}, which has games now");
                    return Ok(None);
                }
                categories::remove_category(&self.paths, name).map_err(err)?;
                Ok(Some(ViewFollow::CategoryRemoved(name.to_owned())))
            }
            // Deleted: back with its games (and the ones a category of that name has now).
            (false, true) => {
                let name = text(before, "name");
                let games: Vec<String> = before
                    .get("games")
                    .and_then(Value::as_array)
                    .map(|l| l.iter().filter_map(|g| g.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                categories::put_back_category(&self.paths, name, &games).map_err(err)?;
                Ok(Some(ViewFollow::CategoryBack { name: name.to_owned(), refs: views_of(before) }))
            }
            _ => self.revert_rename(ext_id, &cats, text(before, "name"), after),
        }
    }

    /// Renames the category back, and the smart categories' rules with it:
    /// a rule still as the rename left it gets back what it had, one the user
    /// changed since keeps the change and has the name renamed back in it.
    fn revert_rename(&self, ext_id: &str, cats: &Categories, from: &str, after: &Value) -> Result<Option<ViewFollow>, String> {
        let to = text(after, "name");
        if !cats.exists(to) {
            log::info!("extension {ext_id}: undo skips the category {to:?}, which is no longer there");
            return Ok(None);
        }
        if cats.exists(from) {
            return Err(format!("a category named “{from}” exists again: rename or remove it in Manage categories, then undo"));
        }
        categories::rename_category(&self.paths, to, from).map_err(err)?;
        let mut groups = SmartGroups::load(&self.paths).groups;
        let followed = after.get("groups").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut changed = false;
        for g in &mut groups {
            let record = followed.iter().find(|r| text(r, "id") == g.id);
            match record {
                Some(r) if r.get("after") == Some(&g.rule.to_value()) => {
                    g.rule = Rule::from_value(r.get("before").unwrap_or(&Value::Null));
                    changed = true;
                }
                _ => changed |= smart_groups::rename_category(std::slice::from_mut(g), to, Some(from)),
            }
        }
        if changed {
            smart_groups::save(&self.paths, &groups).map_err(err)?;
        }
        Ok(Some(ViewFollow::CategoryRenamed { from: to.to_owned(), to: from.to_owned() }))
    }

    fn revert_smart_group(&self, ext_id: &str, before: &Value, after: &Value) -> Result<Option<ViewFollow>, String> {
        let mut all = SmartGroups::load(&self.paths).groups;
        if before.is_null() {
            // Made: taken away while it is as made (one the user edited is theirs).
            let made = after.get("group").unwrap_or(&Value::Null);
            let Some(index) = all.iter().position(|g| g.id == text(made, "id")) else { return Ok(None) };
            if all[index].to_value() != *made {
                log::info!("extension {ext_id}: undo keeps the smart category {:?}, which the user changed", all[index].name);
                return Ok(None);
            }
            let gone = all.remove(index);
            smart_groups::save(&self.paths, &all).map_err(err)?;
            return Ok(Some(ViewFollow::SmartGroupRemoved(gone.id)));
        }
        let group = SmartGroup::from_value(before.get("group").unwrap_or(&Value::Null))
            .ok_or("the smart category kept for the undo does not read")?;
        if all.iter().any(|g| g.id == group.id) {
            return Ok(None);
        }
        let index = before.get("index").and_then(Value::as_u64).map_or(all.len(), |i| (i as usize).min(all.len()));
        let id = group.id.clone();
        all.insert(index, group);
        smart_groups::save(&self.paths, &all).map_err(err)?;
        Ok(Some(ViewFollow::SmartGroupBack { id, refs: views_of(before) }))
    }

    /// A status made is taken away while no game is on it.
    fn revert_status(&self, ext_id: &str, after: &Value) -> Result<Option<ViewFollow>, String> {
        let id = text(after, "id");
        if !status::load_statuses(&self.paths).map_err(err)?.iter().any(|s| s.id == id) {
            return Ok(None);
        }
        let meta: LocalMetaFile = json_store::read(&self.paths.local_meta()).map_err(err)?;
        if meta.games.values().any(|m| m.completion_status_id.as_deref() == Some(id)) {
            log::info!("extension {ext_id}: undo keeps the status {:?}, which games are on now", text(after, "name"));
            return Ok(None);
        }
        status::delete_status(&self.paths, id).map_err(err)?;
        Ok(None)
    }
}

#[cfg(test)]
#[path = "structure_write_tests.rs"]
mod tests;
