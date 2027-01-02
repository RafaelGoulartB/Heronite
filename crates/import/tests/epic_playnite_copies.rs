use std::collections::BTreeSet;
use std::path::Path;

use heronite_data::{copies, json_store, DataPaths, Library};
use heronite_import::playnite::{self, Install};
use heronite_import::{Found, Include, Report};
use serde_json::{json, Value};

const APP_NAME: &str = "a1b2c3d4e5f6";
const OTHER: &str = "different-epic-id";
const PN_ID: &str = "a67e1158-3da6-4373-8c5c-7afa091455fe";
const ALL: Include = Include { not_installed: true, store_games: true };

/// Use the repository's existing synthetic Playnite 10 database. Skyforge Arena
/// belongs to the official Epic library plugin; its database UUID is not GameId.
fn fixture() -> Found {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/playnite10");
    playnite::read(&Install { library: root.join("library"), config: root.clone(), program: root }).unwrap()
}

fn epic_fixture() -> Found {
    let mut found = fixture();
    found.games.retain(|game| game.id == PN_ID);
    assert_eq!(found.games.len(), 1);
    let game = &found.games[0];
    assert!(game.store && game.not_installed);
    assert_eq!(game.transfer.as_ref().unwrap().epic_app_name.as_deref(), Some(APP_NAME));
    assert_eq!(game.minutes, 60);
    found
}

fn native_library(paths: &DataPaths) {
    // Independent title spelling and a same-name but unrelated Epic title.
    json_store::write(
        &paths.legendary_library(),
        &json!({
            "library": [
                {"runner": "legendary", "app_name": APP_NAME, "title": "Renamed fixture", "install": {}},
                {"runner": "legendary", "app_name": OTHER, "title": "Skyforge Arena", "install": {}}
            ],
            "__timestamp": {"library": "fixture"}
        }),
    )
    .unwrap();
}

fn import(paths: &DataPaths, home: &Path, found: &Found, include: Include) -> Report {
    heronite_import::sync(paths, home, found, &BTreeSet::new(), false, include).unwrap()
}

#[test]
fn playnite_epic_grouping_through_import_reload_and_unlink() {
    for native_first in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(temp.path().join("data"));
        let found = epic_fixture();
        let game = &found.games[0];
        let pn_app = format!("playnite_{PN_ID}");
        let pn_key = format!("sideload_{pn_app}");
        let epic_key = format!("legendary_{APP_NAME}");
        let other_key = format!("legendary_{OTHER}");

        if native_first {
            native_library(&paths);
        }
        // Import defaults remain unchanged: an uninstalled store game is not
        // brought in unless both opt-ins are enabled.
        assert_eq!(import(&paths, temp.path(), &found, Include::default()), Report::default());
        assert_eq!(import(&paths, temp.path(), &found, ALL), Report { added: 1, updated: 0 });
        if !native_first {
            native_library(&paths);
        }

        // The two lifetime counters may overlap. Only the grouped figure
        // changes, and neither original is overwritten.
        json_store::update::<Value, _>(&paths.timestamps(), |time| {
            time[APP_NAME] = json!({"totalPlayed": 30});
            Ok(())
        })
        .unwrap();

        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.games.len(), 3);
        let pn = lib.get(&pn_key).unwrap();
        let epic = lib.get(&epic_key).unwrap();
        let meta = pn.meta.as_ref().unwrap();
        assert_eq!(meta.source, "playnite");
        assert_eq!(meta.store_game_id.as_deref(), Some(PN_ID));
        assert_eq!(meta.playnite_epic_app_name.as_deref(), Some(APP_NAME));
        assert_eq!(meta.launcher_args.as_deref(), Some(game.command.as_str()));
        assert_eq!(pn.playtime_minutes, 60);
        assert_eq!(epic.playtime_minutes, 30);
        assert_eq!(epic.app_name, APP_NAME);
        assert_eq!(lib.copy_totals(&pn_key).playtime_minutes, 60);
        let group: BTreeSet<_> = lib.copies_of(&pn_key).iter().map(|game| game.key.as_str()).collect();
        assert_eq!(group, BTreeSet::from([pn_key.as_str(), epic_key.as_str()]));
        assert_eq!(lib.copies_of(&other_key).len(), 1);
        let cards = lib.copies.collapse(lib.games.clone());
        assert_eq!(cards.len(), 2);
        assert!(cards.iter().any(|g| g.key == epic_key), "keep the native Install action");

        // Re-reading the same import cannot replace either record or add
        // another card to the grouped library.
        assert_eq!(import(&paths, temp.path(), &found, ALL), Report::default());
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.games.len(), 3);
        assert_eq!(lib.copies.collapse(lib.games.clone()).len(), 2);
        assert_eq!(lib.copy_totals(&pn_key).playtime_minutes, 60);

        copies::set_preferred(&paths, &pn_key, &[pn_key.clone(), epic_key.clone()]).unwrap();
        let preferred = Library::load(&paths).unwrap();
        assert_eq!(preferred.copies_of(&epic_key)[0].key, pn_key);
        assert_eq!(preferred.copy_totals(&epic_key).playtime_minutes, 60);

        // Persist the user's ungrouping decision, reimport, and load again.
        copies::unlink(&paths, &[pn_key.clone(), epic_key.clone()]).unwrap();
        assert_eq!(import(&paths, temp.path(), &found, ALL), Report::default());
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.games.len(), 3);
        assert_eq!(lib.copies.collapse(lib.games.clone()).len(), 3);
        assert_eq!(lib.copy_totals(&pn_key).playtime_minutes, 60);
        assert_eq!(lib.copy_totals(&epic_key).playtime_minutes, 30);
    }
}

#[test]
fn a_connected_steam_library_keeps_its_own_playnite_pair() {
    let temp = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(temp.path().join("data"));
    native_library(&paths);
    let mut found = fixture();
    found.games.retain(|g| g.id == PN_ID || g.title == "Ashen Ring");
    let steam = found.games.iter().find(|g| g.title == "Ashen Ring").unwrap();
    let steam_import = format!("sideload_playnite_{}", steam.id);
    let steam_key = "sideload_steam_1245620";
    json_store::write(&paths.steam_owned(), &json!({"games":[{"appId":"1245620","name":"Ashen Ring"}],"updatedAt":"x"})).unwrap();
    json_store::write(&paths.sideload_library(), &json!({"games":[{"runner":"sideload","app_name":"steam_1245620","title":"Ashen Ring"}]}))
        .unwrap();
    json_store::write(&paths.local_meta(), &json!({"games":{"steam_1245620":{
        "appName":"steam_1245620","runner":"sideload","source":"steam","launchKind":"steam-uri","steamAppId":"1245620","heroniteSteamAuto":true
    }}})).unwrap();
    assert_eq!(import(&paths, temp.path(), &found, ALL).added, 2);
    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.games.len(), 5);
    let imported = lib.get(&steam_import).unwrap();
    assert_eq!(imported.steam_copy_key.as_deref(), Some(steam_key));
    assert_eq!(imported.meta.as_ref().unwrap().launcher_args.as_deref(), Some(steam.command.as_str()));
    assert_eq!(lib.get(steam_key).unwrap().steam_launch_id.as_deref(), Some("1245620"));
    assert_eq!(lib.copies_of(steam_key).len(), 2);
    assert_eq!(lib.copies_of(&format!("legendary_{APP_NAME}")).len(), 2);
    assert_eq!(lib.copies.collapse(lib.games.clone()).len(), 3);
}
