use std::collections::BTreeSet;

use heronite_data::categories::Categories;
use heronite_data::{json_store, ratings, Library};
use rusqlite::Connection;

use super::*;
use crate::{collection, sync, Include, Report};

const USER: i64 = 70_000_000_000_000_001;
const OTHER: i64 = USER + 1;
const APP: &str = "galaxy_70000000000000001_gog_1900000001";
const KEY: &str = "sideload_galaxy_70000000000000001_gog_1900000001";
const HIDDEN: &str = "galaxy_70000000000000001_gog_1900000005";
const ALL: Include = Include { not_installed: true, store_games: true };

fn fixture(root: &Path) -> Connection {
    let storage = root.join("storage");
    fs::create_dir_all(&storage).unwrap();
    let db = Connection::open(storage.join(DATABASE)).unwrap();
    db.execute_batch(include_str!("../../tests/fixtures/galaxy/library.sql")).unwrap();
    let game = root.join("Games/Amber Horizon");
    fs::create_dir_all(&game).unwrap();
    db.execute("INSERT INTO InstalledBaseProducts VALUES (1900000001, ?1)", [game.to_str().unwrap()]).unwrap();
    let missing = root.join("Gone");
    db.execute("INSERT INTO InstalledBaseProducts VALUES (1900000003, ?1)", [missing.to_str().unwrap()]).unwrap();
    let manual = root.join("Games/Fallow Skies/game.exe");
    fs::create_dir_all(manual.parent().unwrap()).unwrap();
    fs::write(&manual, []).unwrap();
    db.execute("INSERT INTO PlayTaskLaunchParameters VALUES (1,?1,'--must-not-run')", [manual.to_str().unwrap()]).unwrap();
    let cache = root.join("webcache").join(USER.to_string()).join("gog/1900000001");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("portrait.png"), b"cover").unwrap();
    fs::write(cache.join("landscape.png"), b"background").unwrap();
    db
}

fn library(root: &Path) -> Found {
    read(root, None).unwrap().unwrap()
}

#[test]
fn detects_program_data_only_on_windows_without_a_debug_override() {
    // Cargo runs tests concurrently. Change ProgramData only in a child
    // running this test so no other test can see the synthetic installation.
    const CHILD: &str = "HERONITE_TEST_GALAXY_ROOT";
    if let Some(home) = std::env::var_os(CHILD).map(PathBuf::from) {
        let paths = DataPaths::at(home.join("data"));
        let found = crate::detect_one(Launcher::Galaxy, &home, &paths, None).unwrap();
        assert_eq!(found.is_some(), cfg!(windows));
        if let Some(found) = found {
            assert_eq!(found.location, home.join("ProgramData/GOG.com/Galaxy/storage"));
            assert_eq!(found.count(ALL), 8);
        }
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("ProgramData");
    drop(fixture(&data.join("GOG.com/Galaxy")));
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "galaxy::tests::detects_program_data_only_on_windows_without_a_debug_override"])
        .env(CHILD, dir.path())
        .env("ProgramData", data)
        .env_remove("HERONITE_DEBUG_GALAXY")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "{output:?}");
}

#[test]
fn reads_owned_releases_and_distinguishes_installations_and_integrations() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _db = fixture(root);
    let found = library(root);
    assert_eq!(found.galaxy, Some(Accounts { available: vec![USER], selected: Some(USER) }));
    assert_eq!(found.count(Include::default()), 2, "GOG install and manual game");
    assert_eq!(found.count(Include { not_installed: true, store_games: false }), 6);
    assert_eq!(found.count(Include { not_installed: false, store_games: true }), 3);
    assert_eq!(found.count(ALL), 8);
    assert_eq!(
        found.games.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(),
        [
            "Amber Horizon",
            "Boreal Signal",
            "Clockwork Harbor",
            "Dusk Relay",
            "Ember Archive",
            "Fallow Skies",
            "Glass Frontier",
            "Hollow Atlas"
        ]
    );
    let game = &found.games[0];
    assert_eq!(game.minutes, 1487);
    assert_eq!(game.rating, Some(100));
    assert_eq!(game.last_played.as_deref(), Some("2026-11-21T19:32:05.000Z"));
    assert_eq!(game.folder.as_deref().map(Path::new), Some(root.join("Games/Amber Horizon").as_path()));
    assert!(game.cover.as_ref().unwrap().ends_with("portrait.png"));
    assert!(game.banner.as_ref().unwrap().ends_with("landscape.png"));
    let details = game.galaxy.as_ref().unwrap();
    assert_eq!(details.acquired.as_deref(), Some("2024-04-09T08:21:17.000Z"));
    assert_eq!(details.genres, ["Adventure", "Exploration"]);
    assert!(found.games[2].not_installed, "a stale install path");
    assert!(found.games[4].galaxy.as_ref().unwrap().hidden);
    assert!(!found.games[5].not_installed && found.games[5].command.is_empty());
    assert!(found.games[6].store && !found.games[6].not_installed);
    assert_eq!(found.games[6].galaxy.as_ref().unwrap().acquired.as_deref(), Some("2023-08-27T14:40:11.000Z"));
    assert!(found.games[7].store && found.games[7].not_installed);
}

#[test]
fn accounts_never_share_titles_history_or_art_and_a_missing_user_does_not_switch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    db.execute_batch(include_str!("../../tests/fixtures/galaxy/second-account.sql")).unwrap();
    let pending = library(root);
    assert!(pending.games.is_empty());
    assert_eq!(pending.galaxy, Some(Accounts { available: vec![USER, OTHER], selected: None }));
    let paths = DataPaths::at(root.join("data"));
    assert!(sync(&paths, root, &pending, &BTreeSet::new(), false, ALL).is_err());
    let first = read(root, Some(USER)).unwrap().unwrap();
    let second = read(root, Some(OTHER)).unwrap().unwrap();
    assert_eq!(first.games[0].title, "Amber Horizon");
    assert_eq!(first.games[0].minutes, 1487);
    assert_eq!(second.games.len(), 1);
    let other = &second.games[0];
    assert_eq!(other.title, "Amber Horizon II");
    assert_eq!((other.minutes, other.rating), (7, Some(40)));
    assert_eq!(other.galaxy.as_ref().unwrap().tags, ["Second account"]);
    assert!(other.last_played.is_none() && other.cover.is_none());
    assert_ne!(first.games[0].id, other.id);
    db.execute("DELETE FROM LibraryReleases WHERE userId = ?1", [USER]).unwrap();
    let missing = read(root, Some(USER)).unwrap().unwrap();
    assert!(missing.games.is_empty() && missing.galaxy.unwrap().selected.is_none());
}

#[test]
fn refresh_is_idempotent_and_keeps_local_edits_and_higher_play_time() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    let paths = DataPaths::at(root.join("data"));
    let bring = || sync(&paths, root, &library(root), &BTreeSet::new(), false, ALL).unwrap();
    assert_eq!(bring(), Report { added: 8, updated: 0 });
    assert_eq!(bring(), Report::default());
    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.games.len(), 7, "the eighth game is hidden");
    let game = lib.get(KEY).unwrap();
    assert_eq!(game.source_label, "GOG Galaxy");
    assert!(game.installed);
    assert_eq!(game.game.developer.as_deref(), Some("Meridian Works"));
    assert_eq!(game.game.extra.as_ref().unwrap()["releaseDate"], "2022-09-15");
    assert!(game.game.description.as_ref().unwrap().contains("airship"));
    assert_eq!(game.meta.as_ref().unwrap().store_game_id.as_deref(), Some("gog_1900000001"));
    assert_eq!(game.meta.as_ref().unwrap().launcher_args, None);
    assert_eq!(game.playtime_minutes, 1487);
    assert_eq!(ratings::load(&paths).get(KEY), Some(&100));
    assert_eq!(Categories::load(&paths).of_game("sideload", APP), ["Exploration", "Weekend"]);

    ratings::set(&paths, [(KEY, None)]).unwrap();
    categories::set_in_category(&paths, "Weekend", "sideload", APP, false).unwrap();
    config_games::set_hidden(&paths, &[(HIDDEN.to_string(), "Ember Archive".into(), false)]).unwrap();
    db.execute_batch(
        "DELETE FROM InstalledBaseProducts;
         UPDATE GameTimes SET minutesInGame = 15 WHERE releaseKey = 'gog_1900000001';
         UPDATE GamePieces SET value = '{\"title\":\"Amber II\"}' WHERE releaseKey = 'gog_1900000001' AND gamePieceTypeId = 7;",
    )
    .unwrap();
    assert!(bring().updated > 0);
    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.games.len(), 8);
    let game = lib.get(KEY).unwrap();
    assert_eq!(game.title, "Amber II");
    assert!(!game.installed);
    assert_eq!(game.playtime_minutes, 1487);
    assert!(!ratings::load(&paths).contains_key(KEY));
    assert_eq!(Categories::load(&paths).of_game("sideload", APP), ["Exploration"]);
    db.execute("UPDATE GameTimes SET minutesInGame = 1500 WHERE releaseKey = 'gog_1900000001'", []).unwrap();
    assert_eq!(bring().added, 0);
    assert_eq!(Library::load(&paths).unwrap().get(KEY).unwrap().playtime_minutes, 1500);
}

#[test]
fn groups_the_store_copy_without_double_counting_and_removes_only_imports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _db = fixture(root);
    let paths = DataPaths::at(root.join("data"));
    json_store::write(
        &paths.gog_library(),
        &json!({"__timestamp":{"games":"1"},"games":[{"app_name":"1900000001","runner":"gog","title":"Other title"}]}),
    )
    .unwrap();
    json_store::write(&paths.timestamps(), &json!({"1900000001":{"totalPlayed":732}})).unwrap();
    let skip = BTreeSet::from([HIDDEN.to_string()]);
    assert_eq!(sync(&paths, root, &library(root), &skip, false, ALL).unwrap().added, 7);
    let lib = Library::load_with(&paths, true).unwrap();
    assert_eq!(lib.games.len(), 8);
    assert_eq!(lib.copies_of(KEY).len(), 2);
    assert_eq!(lib.copy_totals(KEY).playtime_minutes, 1487);
    assert_eq!(collection::remove(&paths, Launcher::Galaxy).unwrap(), 7);
    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.games.len(), 1);
    assert_eq!(lib.get("gog_1900000001").unwrap().playtime_minutes, 732);
    assert!(root.join("Games/Amber Horizon").is_dir());
}

#[test]
fn reads_a_live_wal_without_writing_to_the_source_or_copying_uncommitted_changes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
        UPDATE GameTimes SET minutesInGame=1234;
        BEGIN IMMEDIATE;
        UPDATE GameTimes SET minutesInGame=4321;",
    )
    .unwrap();
    // SQLite holds mandatory byte-range locks inside -shm on Windows.
    // Heronite never opens that file, even when Galaxy is running.
    let files = || [DATABASE.to_owned(), format!("{DATABASE}-wal")].map(|name| fs::read(root.join("storage").join(name)).unwrap());
    let before = files();
    assert_eq!(library(root).games[0].minutes, 1234);
    assert_eq!(files(), before);
    db.execute_batch("ROLLBACK;").unwrap();
}

#[test]
fn missing_incomplete_and_corrupt_databases_are_distinct_from_an_empty_library() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(read(root, None).unwrap().is_none());
    let db = fixture(root);
    db.execute_batch("DELETE FROM LibraryReleases;").unwrap();
    assert!(library(root).galaxy.unwrap().available.is_empty());
    db.execute_batch("DROP TABLE LibraryReleases;").unwrap();
    assert!(read(root, None).is_err());
    drop(db);
    fs::write(root.join("storage").join(DATABASE), b"corrupt file").unwrap();
    assert!(read(root, None).is_err());
}

#[test]
fn accepts_custom_storage_optional_tables_and_an_original_title_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    db.execute_batch(
        "DROP TABLE GameTimes; DROP TABLE ProductPurchaseDates; DROP TABLE WebCache;
        DROP TABLE UserReleaseProperties; DROP TABLE UserReleaseTags; DROP TABLE LastPlayedDates;
        UPDATE GamePieces SET value='broken' WHERE gamePieceTypeId=7 AND releaseKey='gog_1900000001';",
    )
    .unwrap();
    drop(db);
    let custom = root.join("Local Storage");
    fs::rename(root.join("storage"), &custom).unwrap();
    fs::write(root.join("config.json"), format!("\u{feff}{}", json!({"storagePath":custom}))).unwrap();
    let found = library(root);
    assert_eq!(found.location, custom);
    assert_eq!(found.games[0].title, "Amber Horizon Classic");
    assert!(found.games[0].cover.is_none());
}

#[test]
fn rejects_unsafe_cache_names_release_ids_and_command_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    db.execute_batch(
        "UPDATE WebCacheResources SET filename = '../portrait.png' WHERE webCacheId = 1;
        UPDATE LibraryReleases SET releaseKey='generic_123 /command=other' WHERE id=2;
        UPDATE LibraryReleases SET releaseKey='gog_../9' WHERE id=3;
        INSERT INTO GamePieces VALUES ('generic_123 /command=other',7,NULL,'{\"title\":\"Invalid\"}'),
                                     ('gog_../9',7,NULL,'{\"title\":\"Invalid\"}');",
    )
    .unwrap();
    fs::write(root.join("webcache").join(USER.to_string()).join("gog/portrait.png"), b"outside").unwrap();
    let found = library(root);
    assert_eq!(found.games.len(), 6);
    assert!(found.games[0].cover.is_none() && found.games[0].banner.is_none());
    assert!(found.games.iter().all(|g| g.command.is_empty()));
}

#[test]
fn a_newer_galaxy_play_never_displaces_the_installed_steam_entry_or_the_users_choice() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    let paths = DataPaths::at(root.join("data"));
    db.execute("INSERT INTO LastPlayedDates VALUES (?1,'steam_9800101','2026-11-21 19:32:05')", [USER]).unwrap();
    json_store::write(
        &paths.steam_owned(),
        &json!({
            "games": [{"appId":"9800101", "name":"Glass Frontier", "installed":true}],
            "updatedAt":"2026-10-13T00:00:00Z"
        }),
    )
    .unwrap();
    json_store::write(
        &paths.sideload_library(),
        &json!({
            "games": [{"runner":"sideload","app_name":"steam_9800101","title":"Glass Frontier","is_installed":true,"install":{}}]
        }),
    )
    .unwrap();
    json_store::write(
        &paths.local_meta(),
        &json!({"games":{"steam_9800101":{
            "appName":"steam_9800101","runner":"sideload","source":"steam","launchKind":"steam-uri",
            "steamAppId":"9800101","heroniteSteamAuto":true
        }}}),
    )
    .unwrap();
    sync(&paths, root, &library(root), &BTreeSet::new(), false, ALL).unwrap();
    let steam = "sideload_steam_9800101";
    let mirror = "sideload_galaxy_70000000000000001_steam_9800101";
    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.copies_of(mirror).len(), 2);
    assert_eq!(lib.launch_copy(mirror).unwrap().key, steam);
    assert_eq!(lib.copy_totals(steam).playtime_minutes, 182);
    heronite_data::copies::set_preferred(&paths, mirror, &[steam.to_string(), mirror.to_string()]).unwrap();
    assert_eq!(Library::load(&paths).unwrap().launch_copy(steam).unwrap().key, mirror);
}

#[test]
fn switching_accounts_keeps_the_installed_mirror_with_the_store_and_histories_separate() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    let paths = DataPaths::at(root.join("data"));
    db.execute_batch(include_str!("../../tests/fixtures/galaxy/second-account.sql")).unwrap();
    json_store::write(
        &paths.gog_library(),
        &json!({"__timestamp":{"games":"1"},"games":[{"app_name":"1900000001","runner":"gog","title":"Game"}]}),
    )
    .unwrap();
    let run = |user| {
        let found = read(root, Some(user)).unwrap().unwrap();
        sync(&paths, root, &found, &BTreeSet::new(), false, ALL).unwrap();
        Library::load(&paths).unwrap()
    };
    let other_key = "sideload_galaxy_70000000000000002_gog_1900000001";
    assert_eq!(run(USER).copies_of(KEY).len(), 2);
    let lib = run(OTHER);
    assert_eq!(lib.copies_of(other_key).len(), 2);
    assert_eq!(lib.copy_totals(other_key).playtime_minutes, 7);
    assert_eq!(lib.copies_of(KEY).len(), 1);
    assert_eq!(lib.get(KEY).unwrap().playtime_minutes, 1487);
    assert_eq!(run(USER).copies_of(KEY).len(), 2);

    db.execute("DELETE FROM InstalledBaseProducts", []).unwrap();
    assert_eq!(run(USER).copies_of(KEY).len(), 2);
    let lib = run(OTHER);
    assert!(!lib.get(other_key).unwrap().installed);
    let absent = |key| lib.get(key).unwrap().game.rest.contains_key(heronite_data::launchers::GALAXY_ABSENT_KEY);
    assert!(absent(KEY) && !absent(other_key));
    assert_eq!(lib.copies_of(other_key).len(), 2);
    assert_eq!(lib.copies_of(KEY).len(), 1);
    assert_eq!(run(USER).copies_of(KEY).len(), 2);
}

#[test]
fn exact_platform_mapping_wins_and_optional_cache_layouts_do_not_block_import() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    db.execute_batch(
        "UPDATE InstalledExternalProducts SET productId='different-platform-id';
        ALTER TABLE WebCacheResources RENAME COLUMN filename TO futureColumn;
        ALTER TABLE UserReleaseTags RENAME COLUMN tag TO futureColumn;",
    )
    .unwrap();
    let found = library(root);
    assert_eq!(found.games.len(), 8);
    assert!(found.games[0].cover.is_none());
    assert!(found.games[0].galaxy.as_ref().unwrap().tags.is_empty());
    assert!(!found.games[6].not_installed);
    db.execute_batch("DROP TABLE ProductsToReleaseKeys; UPDATE InstalledExternalProducts SET productId='9800101';").unwrap();
    let legacy = library(root);
    assert!(!legacy.games[0].not_installed && !legacy.games[6].not_installed);
}

#[test]
fn a_retained_rollback_journal_is_safe_only_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = fixture(root);
    db.execute_batch("PRAGMA journal_mode=PERSIST; UPDATE GameTimes SET minutesInGame=90;").unwrap();
    let journal = root.join("storage").join(format!("{DATABASE}-journal"));
    assert!(fs::metadata(&journal).unwrap().len() > 0);
    assert_eq!(library(root).games[0].minutes, 90);
    drop(db);
    fs::write(journal, [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]).unwrap();
    assert!(read(root, None).is_err());
}
