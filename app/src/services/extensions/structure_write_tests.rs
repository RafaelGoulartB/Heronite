use std::path::Path;
use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use heronite_data::categories::{self, Categories};
use heronite_data::library::Library;
use heronite_data::sideload::{self, SideloadPlatform, SideloadSpec};
use heronite_data::smart_groups::{Field, SmartGroups};
use heronite_data::ui_state::{SavedView, UiState, ViewFilters};
use heronite_data::DataPaths;
use heronite_ext::library_host::{LibraryChange, LibraryHost};
use serde_json::json;

use super::*;

const EXT: &str = "organiser";

fn spec(name: &str) -> SideloadSpec {
    SideloadSpec {
        app_name: name.into(),
        title: name.into(),
        executable: format!("/opt/{name}/run"),
        platform: SideloadPlatform::Linux,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: String::new(),
        command: String::new(),
    }
}

/// A library of Alpha and Bravo, Alpha in "Shelf"; a smart category of the
/// user's names "Shelf", which the filter on screen and a saved view pick.
fn host(dir: &Path) -> AppLibraryHost {
    let paths = DataPaths::at(dir);
    sideload::save_games(&paths, &[spec("Alpha"), spec("Bravo")]).unwrap();
    categories::set_in_category(&paths, "Shelf", "sideload", "Alpha", true).unwrap();
    let rule = Rule::from_value(&json!({ "field": "category", "op": "in", "value": ["Shelf"] }));
    smart_groups::save(&paths, &[SmartGroup::new("mine", "On the shelf", rule)]).unwrap();
    let (tx, _rx) = unbounded();
    let host = AppLibraryHost::new(paths.clone(), tx);
    host.set_library(Arc::new(Library::load_with(&paths, true).unwrap()));
    let mut ui = UiState::default();
    ui.categories.insert("Shelf".into());
    let mut picks = ViewFilters::default();
    picks.categories.insert("Shelf".into());
    ui.saved_views = vec![SavedView::new("Shelved", picks)];
    ui.set_category_look("Shelf", |l| l.pinned = true);
    ui.save(&host.app_paths).unwrap();
    host
}

/// The view state as the Collection keeps it once `follows` reached it.
fn followed(host: &AppLibraryHost, follows: &[ViewFollow]) -> UiState {
    let mut ui = UiState::load(&host.app_paths);
    for f in follows {
        f.apply(&mut ui);
    }
    ui.save(&host.app_paths).unwrap();
    ui
}

fn rule_names(host: &AppLibraryHost) -> Vec<String> {
    let groups = SmartGroups::load(&host.paths);
    smart_groups::names_used(&groups.get("mine").unwrap().rule, Field::Category).into_iter().map(str::to_owned).collect()
}

#[test]
fn a_category_is_created_empty_and_its_undo_takes_it_away_while_it_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let (entry, name) = host.write_new_category(EXT, "New", "  Climbing ").unwrap();
    assert_eq!(name, "Climbing");
    assert!(Categories::load(&host.paths).exists("Climbing"));
    assert_eq!(host.list_categories().unwrap().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Climbing", "Shelf"]);
    host.revert_batch(EXT, &entry).unwrap();
    assert!(!Categories::load(&host.paths).exists("Climbing"));

    let (entry, _) = host.write_new_category(EXT, "New", "Climbing").unwrap();
    categories::set_in_category(&host.paths, "Climbing", "sideload", "Bravo", true).unwrap();
    host.revert_batch(EXT, &entry).unwrap();
    assert!(Categories::load(&host.paths).contains("Climbing", "sideload", "Bravo"), "a game the user put in it keeps it");
}

#[test]
fn adding_a_game_to_a_category_that_is_not_there_still_creates_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let change = LibraryChange { game_key: "sideload_Bravo".into(), add_categories: vec!["Climbing".into()], ..Default::default() };
    host.write_batch(EXT, "Batch", vec![change]).unwrap();
    assert!(Categories::load(&host.paths).contains("Climbing", "sideload", "Bravo"));
}

#[test]
fn a_name_is_refused_as_the_editor_refuses_it_and_a_clash_whatever_its_case() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    assert_eq!(host.write_new_category(EXT, "New", "shelf").unwrap_err(), "a category named “Shelf” exists already");
    assert!(host.write_new_category(EXT, "New", categories::UNCATEGORIZED).is_err(), "a reserved name");
    host.write_new_category(EXT, "New", "Later").unwrap();
    let e = host.write_category_rename(EXT, "Rename", "Shelf", "LATER").unwrap_err();
    assert_eq!(e, "a category named “Later” exists already: two categories are not merged");
    assert_eq!(host.write_category_rename(EXT, "Rename", "Gone", "Else").unwrap_err(), "there is no category “Gone”");
    host.write_category_rename(EXT, "Rename", "Later", "later").unwrap();
    assert!(Categories::load(&host.paths).exists("later"), "its own name in another case is no clash");
}

#[test]
fn a_renamed_category_takes_its_games_rules_and_views_along_and_its_undo_brings_them_back() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let ui_before = UiState::load(&host.app_paths);
    let (entry, follow) = host.write_category_rename(EXT, "Rename", "Shelf", "Later").unwrap();
    let cats = Categories::load(&host.paths);
    assert!(!cats.exists("Shelf") && cats.contains("Later", "sideload", "Alpha"));
    assert_eq!(rule_names(&host), ["Later"]);
    let ui = followed(&host, &[follow]);
    assert!(ui.categories.contains("Later") && ui.saved_views[0].filters.categories.contains("Later") && ui.category_look("Later").pinned);

    // The user puts Bravo in it meanwhile: it stays in it.
    categories::set_in_category(&host.paths, "Later", "sideload", "Bravo", true).unwrap();
    let reverted = host.revert_batch(EXT, &entry).unwrap();
    let cats = Categories::load(&host.paths);
    assert!(!cats.exists("Later") && cats.contains("Shelf", "sideload", "Alpha") && cats.contains("Shelf", "sideload", "Bravo"));
    assert_eq!(rule_names(&host), ["Shelf"]);
    assert_eq!(followed(&host, &reverted.follows), ui_before);
}

#[test]
fn a_rename_undone_after_the_user_edited_the_rule_keeps_the_edit() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let (entry, _) = host.write_category_rename(EXT, "Rename", "Shelf", "Later").unwrap();
    let mut groups = SmartGroups::load(&host.paths).groups;
    groups[0].rule = Rule::from_value(&json!({ "all": [
        { "field": "category", "op": "in", "value": ["Later"] },
        { "field": "installed", "op": "is", "value": true },
    ] }));
    smart_groups::save(&host.paths, &groups).unwrap();
    host.revert_batch(EXT, &entry).unwrap();
    let rule = SmartGroups::load(&host.paths).get("mine").unwrap().rule.clone();
    assert!(rule.uses(Field::Installed), "the user's edit stays");
    assert_eq!(rule_names(&host), ["Shelf"]);
}

#[test]
fn a_rename_is_not_undone_onto_a_category_the_user_made_since() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let (entry, _) = host.write_category_rename(EXT, "Rename", "Shelf", "Later").unwrap();
    categories::add_category(&host.paths, "Shelf").unwrap();
    let e = host.revert_batch(EXT, &entry).unwrap_err();
    assert!(e.starts_with("a category named “Shelf” exists again"), "{e}");
    assert!(Categories::load(&host.paths).contains("Later", "sideload", "Alpha"), "nothing is merged");
}

#[test]
fn a_deleted_category_comes_back_with_its_games_and_where_it_was_picked() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    // A game no longer in the library is kept in it too.
    categories::set_in_category(&host.paths, "Shelf", "gog", "Gone", true).unwrap();
    let ui_before = UiState::load(&host.app_paths);
    assert!(host.write_category_delete(EXT, "Delete", "Missing").unwrap().is_none());
    let (entry, follow) = host.write_category_delete(EXT, "Delete", "Shelf").unwrap().unwrap();
    assert!(!Categories::load(&host.paths).exists("Shelf"));
    assert_eq!(rule_names(&host), ["Shelf"], "the rules keep naming it, as after the user removes one");
    let ui = followed(&host, &[follow]);
    assert!(ui.categories.is_empty() && ui.saved_views[0].filters.categories.is_empty() && ui.category_looks.is_empty());

    let reverted = host.revert_batch(EXT, &entry).unwrap();
    assert_eq!(Categories::load(&host.paths).games_in("Shelf"), ["Alpha_sideload", "Gone_gog"]);
    assert_eq!(followed(&host, &reverted.follows), ui_before);
}

#[test]
fn a_smart_category_is_listed_with_its_id_and_deleted_only_by_its_creator() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let rule = Rule::from_value(&json!({ "field": "playtime", "op": "gt", "value": 10 }));
    let made = NewSmartGroup { name: "Long ones".into(), rule: rule.clone(), pinned: true };
    let (_, id) = host.write_new_smart_group(EXT, "New", made.clone()).unwrap();
    let listed = host.list_smart_groups().unwrap();
    assert!(listed.iter().any(|g| g.id == id && g.name == "Long ones"), "{listed:?}");
    let group = SmartGroups::load(&host.paths).get(&id).cloned().unwrap();
    assert!(group.pinned && group.rule == rule);
    assert_eq!(host.write_new_smart_group(EXT, "New", made).unwrap_err(), "a smart category named “Long ones” exists already");

    let e = host.write_smart_group_delete("someone-else", "Delete", &id).unwrap_err();
    assert!(e.starts_with("the smart category “Long ones” was not created by this extension"), "{e}");
    let e = host.write_smart_group_delete(EXT, "Delete", "mine").unwrap_err();
    assert!(e.contains("only the user deletes it"), "the user's own: {e}");
    assert!(host.write_smart_group_delete(EXT, "Delete", "gone").unwrap().is_none(), "one the user deleted answers false");
    host.write_smart_group_delete(EXT, "Delete", &id).unwrap().unwrap();
    assert!(SmartGroups::load(&host.paths).get(&id).is_none());
}

#[test]
fn a_deleted_smart_category_comes_back_in_its_place_and_where_it_was_picked() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let made = NewSmartGroup { name: "Long ones".into(), rule: Rule::default(), pinned: false };
    let (_, id) = host.write_new_smart_group(EXT, "New", made).unwrap();
    let mut groups = SmartGroups::load(&host.paths).groups;
    groups.rotate_right(1);
    smart_groups::save(&host.paths, &groups).unwrap();
    let mut ui = UiState::load(&host.app_paths);
    ui.smart_groups.insert(id.clone());
    ui.saved_views[0].filters.smart_groups.insert(id.clone());
    ui.save(&host.app_paths).unwrap();
    let before = (SmartGroups::load(&host.paths), UiState::load(&host.app_paths));

    let (entry, follow) = host.write_smart_group_delete(EXT, "Delete", &id).unwrap().unwrap();
    let ui = followed(&host, &[follow]);
    assert!(ui.smart_groups.is_empty() && ui.saved_views[0].filters.smart_groups.is_empty());
    let reverted = host.revert_batch(EXT, &entry).unwrap();
    let ui = followed(&host, &reverted.follows);
    assert_eq!((SmartGroups::load(&host.paths), ui), before, "first in the list again, picked where it was");
}

#[test]
fn a_smart_category_made_is_undone_unless_the_user_changed_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let made = || NewSmartGroup { name: "Long ones".into(), rule: Rule::default(), pinned: false };
    let (entry, id) = host.write_new_smart_group(EXT, "New", made()).unwrap();
    host.revert_batch(EXT, &entry).unwrap();
    assert!(SmartGroups::load(&host.paths).get(&id).is_none());

    let (entry, id) = host.write_new_smart_group(EXT, "New", made()).unwrap();
    smart_groups::set_pinned(&host.paths, &id, true).unwrap();
    host.revert_batch(EXT, &entry).unwrap();
    assert!(SmartGroups::load(&host.paths).get(&id).is_some(), "the user pinned it: it is theirs");
}

#[test]
fn a_status_is_added_after_the_others_and_its_undo_keeps_it_once_a_game_is_on_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let e = host.write_new_status(EXT, "New", "playing").unwrap_err();
    assert!(e.starts_with("a status named"), "{e}");
    let (entry, made) = host.write_new_status(EXT, "New", "Shelved").unwrap();
    let statuses = host.list_statuses().unwrap();
    assert_eq!(statuses.last().map(|s| (s.id.as_str(), s.name.as_str())), Some((made.id.as_str(), "Shelved")));
    let (_, second) = host.write_new_status(EXT, "New", "Paused").unwrap();
    assert_ne!(second.id, made.id, "two made at once have their own ids");
    host.revert_batch(EXT, &entry).unwrap();
    assert!(!host.list_statuses().unwrap().iter().any(|s| s.id == made.id));

    let (entry, made) = host.write_new_status(EXT, "New", "Shelved").unwrap();
    let change = LibraryChange { game_key: "sideload_Alpha".into(), status: Some(Some(made.id.clone())), ..Default::default() };
    host.write_batch(EXT, "Batch", vec![change]).unwrap();
    host.revert_batch(EXT, &entry).unwrap();
    assert!(host.list_statuses().unwrap().iter().any(|s| s.id == made.id), "a game is on it: it stays");
}

#[test]
fn a_game_hidden_by_an_extension_is_shown_again_by_its_undo() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let hide = LibraryChange { game_key: "sideload_Bravo".into(), hidden: Some(true), ..Default::default() };
    let entry = host.write_batch(EXT, "Hide", vec![hide]).unwrap();
    assert_eq!(entry.changes.iter().map(|d| d.field.as_str()).collect::<Vec<_>>(), ["hidden"]);
    assert_eq!(host.cause_of("sideload_Bravo", "hidden"), heronite_ext::EventCause::Ext(EXT.into()), "not told back to it");
    let lib = Library::load_with(&host.paths, true).unwrap();
    assert!(lib.get("sideload_Bravo").unwrap().hidden);
    host.set_library(Arc::new(lib));
    host.revert_batch(EXT, &entry).unwrap();
    assert!(!Library::load_with(&host.paths, true).unwrap().get("sideload_Bravo").unwrap().hidden);
}
