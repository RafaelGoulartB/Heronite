use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;
use heronite_data::Library;
use serde_json::json;

use super::*;
use crate::db::tests::{cave, library, verdict};
use crate::ops;

fn file(folder: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

fn receipt(folder: &Path, data: Value) -> PathBuf {
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&serde_json::to_vec(&data).unwrap()).unwrap();
    file(folder, ".itch/receipt.json.gz", &gz.finish().unwrap())
}

fn game(folder: &Path, id: i64) -> PathBuf {
    receipt(
        folder,
        json!({
            "game": {"id":id, "title":"An older title", "url":"https://studio.itch.io/sample",
                     "coverUrl":"https://img.itch.zone/picture.png", "shortText":"Local description"},
            "upload":{"id": id * 10, "filename":"sample.zip", "displayName":"Windows build", "type":"default"},
            "files":["setup.exe", "UnityCrashHandler64.exe", "bin/game.exe"]
        }),
    );
    file(folder, "setup.exe", b"MZ");
    file(folder, "UnityCrashHandler64.exe", b"MZ");
    file(&folder.join("bin"), "game.exe", b"MZ")
}

#[test]
fn matches_the_id_preserves_the_account_and_adds_games_outside_it() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let conn = library(&paths);
    conn.execute_batch(
        "INSERT INTO profiles (id, api_key, user_id) VALUES (7, 'test', 7);
         INSERT INTO games (id, title, windows) VALUES (1, 'Renamed', 'all'), (2, 'An older title', 'all');
         INSERT INTO download_keys (id, game_id, owner_id, created_at) VALUES
           (1, 1, 7, '2024-05-01 00:00:00+00:00'), (2, 2, 7, NULL);",
    )
    .unwrap();
    let root = dir.path().join("Games");
    let exe = game(&root.join("unrelated-folder-name"), 1);
    game(&root.join("free"), 3);
    file(&root, "different-store/An older title.exe", b"MZ");
    game(&root.join("downloads"), 4);

    assert_eq!(scan(&paths, &root).unwrap(), 2);
    assert_eq!(scan(&paths, &root).unwrap(), 2);
    assert_eq!(library::write_library(&paths).unwrap(), 3);
    let lib = Library::load(&paths).unwrap();
    let one = lib.get("itch_1").unwrap();
    assert!(one.store_installed() && has_links(&one.game));
    assert_eq!(one.title, "Renamed");
    assert_eq!(one.game.acquired.as_deref(), Some("2024-05-01T00:00:00Z"));
    assert_eq!(one.game.install.executable.as_deref().map(Path::new), Some(exe.as_path()));
    assert_eq!(one.game.install.platform.as_deref(), Some("Windows"));
    assert!(!lib.get("itch_2").unwrap().store_installed());
    let three = lib.get("itch_3").unwrap();
    assert_eq!(three.game.art_cover.as_deref(), Some("https://img.itch.zone/picture.png"));
    assert_eq!(three.game.description.as_deref(), Some("Local description"));
    assert_eq!(files::installed(&paths, "1").unwrap().len(), 1);
    assert!(db::caves(&conn).unwrap().is_empty());

    ops::forget(&paths, "1").unwrap();
    let owned = library::game_info(&paths, "1").unwrap();
    assert_eq!(owned["title"], "Renamed");
    assert_eq!(owned["is_installed"], false);
    assert_eq!(owned["acquired"], "2024-05-01T00:00:00Z");
    assert!(owned["extra"]["itchApp"].is_null() && exe.is_file());
    assert_eq!(scan(&paths, &root).unwrap(), 2);

    conn.execute("DELETE FROM profiles", []).unwrap();
    crate::user::logout(&paths).unwrap();
    assert_eq!(library::stats(&paths), library::Stats { owned: 2, installed: 2 });
    assert!(library::game_info(&paths, "1").unwrap().get("acquired").is_none());
}

#[test]
fn offline_installs_are_reconciled_per_folder_and_unlinked_without_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let first = dir.path().join("One");
    let second = dir.path().join("Two");
    let exe = game(&first.join("one"), 1);
    let original = fs::read(first.join("one/.itch/receipt.json.gz")).unwrap();
    game(&second.join("another"), 2);

    Source::Itch.set_enabled(&paths, false).unwrap();
    assert_eq!(scan(&paths, &first).unwrap(), 0);
    assert!(!links_file(&paths).exists());
    Source::Itch.set_enabled(&paths, true).unwrap();
    scan(&paths, &first).unwrap();
    scan(&paths, &second).unwrap();
    assert!(!paths.itch_db().exists());
    assert_eq!(library::stats(&paths).installed, 2);
    assert!(ops::uninstall(&paths, "1", None).is_err());
    ops::forget(&paths, "1").unwrap();
    assert!(library::game_info(&paths, "1").is_none());
    assert_eq!(fs::read(first.join("one/.itch/receipt.json.gz")).unwrap(), original);
    assert_eq!(fs::read(&exe).unwrap(), b"MZ");

    scan(&paths, &first).unwrap();
    fs::remove_dir_all(second.join("another")).unwrap();
    assert_eq!(scan(&paths, &second).unwrap(), 0);
    assert_eq!(library::stats(&paths).installed, 1);
    fs::rename(&first, dir.path().join("disconnected")).unwrap();
    assert!(scan(&paths, &first).is_err());
    assert_eq!(library::stats(&paths).installed, 1);
}

#[test]
fn the_original_managed_install_wins_until_the_user_picks_another_version() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let conn = library(&paths);
    conn.execute("INSERT INTO games (id,title) VALUES (1,'Multiple')", []).unwrap();
    let root = dir.path().join("Games");
    let managed = root.join("managed");
    game(&managed, 1);
    let other = game(&root.join("another"), 1);
    cave(&conn, "one", 1, ("", managed.to_str().unwrap()), &verdict(&[("bin/game.exe", "windows", "amd64")]), "2026-01-01T00:00:00Z");

    assert_eq!(scan(&paths, &root).unwrap(), 1);
    let versions = files::installed(&paths, "1").unwrap();
    assert_eq!(versions.len(), 2);
    assert!(versions[0].main && !linked(&versions[0].cave) && linked(&versions[1].cave));
    assert_eq!(versions[1].name, "Windows build");
    let link = &versions[1].cave;
    files::set_main(&paths, "1", link).unwrap();
    scan(&paths, &root).unwrap();
    let info = library::game_info(&paths, "1").unwrap();
    assert_eq!(Path::new(info["install"]["executable"].as_str().unwrap()), other);
    assert_eq!(info[heronite_data::models::OTHER_INSTALLS], json!([managed]));
    assert!(ops::uninstall(&paths, "1", Some(link)).is_err());
    unlink(&paths, "1", link).unwrap();
    assert_eq!(files::installed(&paths, "1").unwrap().len(), 1);
    assert_eq!(library::game_info(&paths, "1").unwrap()["install"]["install_path"], managed.to_str().unwrap());
    assert!(other.is_file());
}

#[test]
fn bad_receipts_and_non_games_are_skipped_while_old_receipts_still_work() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("Games");
    file(&root, "broken/.itch/receipt.json.gz", b"broken");
    file(&root, "broken/game.exe", b"MZ");
    for (folder, data) in [
        ("invalid", json!({"game":{"id":0}})),
        ("music", json!({"game":{"id":21,"classification":"soundtrack"}})),
        ("bonus", json!({"game":{"id":22},"upload":{"type":"book"}})),
        ("missing", json!({"game":{"id":23},"files":["absent.exe"]})),
        ("arm", json!({"game":{"id":24},"upload":{"filename":"linux-arm64.zip"}})),
    ] {
        receipt(&root.join(folder), data);
        file(&root.join(folder), "game.exe", b"MZ");
    }
    let old = root.join("Old-game");
    file(&old, ".itch/receipt.json", br#"{"cave":{"gameId":42,"uploadId":1},"files":null}"#);
    file(&old, "win64/Game.exe", b"MZ");
    assert_eq!(scan(&paths, &root).unwrap(), 1);
    assert_eq!(library::game_info(&paths, "42").unwrap()["title"], "Old game");
}

#[cfg(unix)]
#[test]
fn only_a_local_program_can_be_launched_and_native_is_preferred() {
    use heronite_launch::{build_plan_with_settings, settings::GameSettings, LaunchPlan, PlanContext, SystemProbe};
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("Games");
    let outside = dir.path().join("elsewhere");
    let unsafe_exe = game(&outside, 11);
    let bad = root.join("bad");
    receipt(&bad, json!({"game":{"id":12},"files":["../../elsewhere/bin/game.exe","bad.exe","bin/game.exe","/tmp/bad.exe"]}));
    symlink(&outside, root.join("symlink")).unwrap();
    symlink(&unsafe_exe, bad.join("bad.exe")).unwrap();
    symlink(outside.join("bin"), bad.join("bin")).unwrap();
    let no_list = root.join("without-a-file-list");
    receipt(&no_list, json!({"game":{"id":14}}));
    symlink(&unsafe_exe, no_list.join("game.exe")).unwrap();
    symlink(outside.join("bin"), no_list.join("bin")).unwrap();
    let native = root.join("native");
    let script = file(&native, "Other Title.sh", b"#!/bin/sh\nexit 0\n");
    file(&native, "game.exe", b"MZ");
    receipt(
        &native,
        json!({
            "game":{"id":13, "url":"file:///tmp/local", "coverUrl":"https://img.itch.zone.example.com/foo"},
            "upload":{"launchTargets":[{"flavor":"windows","path":"game.exe"},{"flavor":"script","path":"Other Title.sh"}]},
            "files":["game.exe","Other Title.sh"]
        }),
    );
    assert_eq!(scan(&paths, &root).unwrap(), 1);
    let info = library::game_info(&paths, "13").unwrap();
    assert_eq!(info["extra"]["storeUrl"], "");
    assert_eq!(info["art_cover"], "");
    assert_eq!(info["install"]["platform"], "linux");
    let game = serde_json::from_value(info).unwrap();
    let plan =
        build_plan_with_settings(&PlanContext::load(&paths), &SystemProbe, &game, None, &GameSettings::default(), &Default::default());
    let LaunchPlan::Native(launch) = plan else { panic!("{plan:?}") };
    assert_eq!(launch.command.program, script.to_str().unwrap());
}

#[test]
fn unlink_with_reading_off_only_removes_the_selected_link() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("Games");
    let first = game(&root.join("first"), 1);
    let second = game(&root.join("second"), 2);
    scan(&paths, &root).unwrap();
    Source::Itch.set_enabled(&paths, false).unwrap();
    ops::forget(&paths, "1").unwrap();
    assert!(library::game_info(&paths, "1").is_none());
    assert!(library::game_info(&paths, "2").is_some());
    assert!(first.is_file() && second.is_file());
}

#[test]
fn the_installer_cannot_select_an_unlisted_file_and_linked_uploads_are_not_offered_again() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("Games");
    let folder = root.join("wherever");
    file(&folder, "outside-the-list.exe", b"MZ");
    let exe = file(&folder, "actual.exe", b"MZ");
    receipt(
        &folder,
        json!({
            "game":{"id":1},
            "upload":{"id":123,"launchTargets":[{"flavor":"windows","path":"outside-the-list.exe"}]},
            "files":["actual.exe"]
        }),
    );
    scan(&paths, &root).unwrap();
    let caves = files::playable(&paths, 1).unwrap();
    assert_eq!(caves[0].program.as_ref().unwrap().path, exe);
    let listing = json!({"uploads":[{"id":123}, {"id":456}], "incompatibleUploads":[{"id":123}]});
    assert_eq!(files::remaining(&listing, &caves), [json!({"id":456})]);
}

#[test]
fn refresh_follows_updates_without_losing_unreadable_or_readding_unlinked_games() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("Games");
    let folder = root.join("one");
    let old = game(&folder, 1);
    game(&root.join("two"), 2);
    assert!(!refresh(&paths).unwrap());
    assert_eq!(scan(&paths, &root).unwrap(), 2);
    file(&folder, ".itch/receipt.json.gz", b"partial");
    assert_eq!(scan(&paths, &root).unwrap(), 1);
    assert!(!refresh(&paths).unwrap());
    assert_eq!(files::playable(&paths, 1).unwrap()[0].program.as_ref().unwrap().path, old);
    ops::forget(&paths, "2").unwrap();

    let new = file(&folder, "game-v2.exe", b"MZ");
    receipt(&folder, json!({"game":{"id":1,"title":"Version 2"},"files":["game-v2.exe"]}));
    fs::remove_file(&old).unwrap();
    Source::Itch.set_enabled(&paths, false).unwrap();
    assert!(!refresh(&paths).unwrap());
    Source::Itch.set_enabled(&paths, true).unwrap();
    assert!(refresh(&paths).unwrap());
    assert_eq!(files::playable(&paths, 1).unwrap()[0].program.as_ref().unwrap().path, new);
    assert_eq!(library::game_info(&paths, "1").unwrap()["title"], "Version 2");
    assert!(library::game_info(&paths, "2").is_none());
    let disconnected = dir.path().join("disconnected");
    fs::rename(&root, &disconnected).unwrap();
    assert!(!refresh(&paths).unwrap());
    assert_eq!(library::stats(&paths).installed, 1);
    fs::rename(disconnected, &root).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    assert!(refresh(&paths).unwrap());
    assert_eq!(library::stats(&paths).installed, 0);
}

#[cfg(unix)]
#[test]
fn an_aliased_root_keeps_the_configured_path_and_never_duplicates_installs() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("real");
    let alias = dir.path().join("Games");
    let folder = root.join("demo");
    game(&folder, 1);
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    assert_eq!(scan(&paths, &root).unwrap(), 1);
    assert_eq!(scan(&paths, &alias).unwrap(), 1);
    let caves = files::playable(&paths, 1).unwrap();
    assert_eq!(caves.len(), 1);
    assert_eq!(caves[0].folder, alias.join("demo"));
    let conn = library(&paths);
    conn.execute("INSERT INTO games (id,title) VALUES (1,'Managed')", []).unwrap();
    cave(&conn, "one", 1, ("", folder.to_str().unwrap()), &verdict(&[("bin/game.exe", "windows", "amd64")]), "2026-01-01T00:00:00Z");
    assert_eq!(files::playable(&paths, 1).unwrap().len(), 1);
    assert_eq!(scan(&paths, &alias).unwrap(), 0);
    assert!(!linked(&files::playable(&paths, 1).unwrap()[0].id));
}

#[test]
fn raw_upload_targets_exclude_helpers_and_prefer_the_game_over_a_nested_tool_or_editor() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("example");
    let paths = ["setup.exe", "Editor.exe", "bin/tool.exe", "helper.exe", "Game.exe", "bundle.exe", "arm.exe", "remove.exe"];
    for name in paths {
        file(&folder, name, b"MZ");
    }
    let targets = json!([
        {"path":"setup.exe","flavor":"windows"},
        {"path":"Editor.exe","flavor":"windows","arch":"amd64"},
        {"path":"bin/tool.exe","flavor":"windows","arch":"amd64"},
        {"path":"helper.exe","flavor":"windows","helper":"prereq"},
        {"path":"bundle.exe","flavor":"windows","windows_info":{"installerType":"inno"}},
        {"path":"arm.exe","flavor":"windows","arch":"arm64"},
        {"path":"remove.exe","flavor":"windows","windows_info":{"uninstaller":true}},
        {"path":"Game.exe","flavor":"windows","arch":"386"}
    ]);
    receipt(&folder, json!({"game":{"id":1},"upload":{"launchTargets":targets},"files":paths}));
    let program = || read_install(&folder).map(|i| i.unwrap().program.path);
    assert_eq!(program().unwrap(), folder.join("Game.exe"));
    for name in ["Editor.exe", "Game.exe", "bin/tool.exe"] {
        fs::remove_file(folder.join(name)).unwrap();
    }
    assert!(matches!(program(), Err(Incomplete::NoProgram(1))));
    receipt(&folder, json!({"game":{"id":1},"upload":{"launchTargets":targets}}));
    assert!(matches!(program(), Err(Incomplete::NoProgram(1))));

    let unusual = file(&folder, "Elevated Dread.exe", b"MZ");
    receipt(&folder, json!({"game":{"id":1},"upload":{"launchTargets":[{"path":"Elevated Dread.exe","flavor":"windows"}]}}));
    assert_eq!(program().unwrap(), unusual);

    file(&folder, "Config.exe", b"MZ");
    let nested = file(&folder.join("bin"), "MyGame.exe", b"MZ");
    receipt(
        &folder,
        json!({"game":{"id":1},"upload":{"launchTargets":[
            {"path":"Config.exe","flavor":"windows"},{"path":"bin/MyGame.exe","flavor":"windows"}
        ]}}),
    );
    assert_eq!(program().unwrap(), nested);
}

#[cfg(unix)]
#[test]
fn a_declared_binary_can_have_a_nonstandard_extension_but_must_be_an_elf() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("game");
    let exe = file(&folder, "sample-1.2", b"\x7fELF");
    receipt(&folder, json!({"game":{"id":1},"upload":{"launchTargets":[{"path":"sample-1.2","flavor":"linux"}]}}));
    assert_eq!(read_install(&folder).unwrap().unwrap().program.path, exe);
    fs::write(&exe, b"data").unwrap();
    assert!(matches!(read_install(&folder), Err(Incomplete::NoProgram(1))));
}

#[test]
fn the_manifest_can_prefer_only_a_compatible_local_play_action() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Game");
    let default = file(&folder, "game.exe", b"MZ");
    let play = file(&folder.join("bin"), "Release.exe", b"MZ");
    file(&folder, "unlisted.exe", b"MZ");
    file(dir.path(), "outside.exe", b"MZ");
    receipt(&folder, json!({"game":{"id":1},"files":["game.exe","bin/Release.exe",".itch.toml"]}));
    let program = || read_install(&folder).unwrap().unwrap().program.path;
    assert_eq!(program(), default);
    file(
        &folder,
        ".itch.toml",
        br#"
        [[actions]]
        name = "play"
        platform = "osx"
        path = "game.exe"

        [[actions]]
        name = "play"
        platform = "linux"
        path = "missing"

        [[actions]]
        name = "play"
        platform = "windows"
        path = "./bin/Release.exe"
        args = ["ignored"]
    "#,
    );
    assert_eq!(program(), play);
    for path in ["unlisted.exe", "../outside.exe", "https://example.org", "C:/game.exe"] {
        file(&folder, ".itch.toml", format!("[[actions]]\nname='play'\npath='{path}'").as_bytes());
        assert_eq!(program(), default);
    }
}

#[cfg(unix)]
#[test]
fn a_native_launch_target_beats_a_windows_play_action_when_the_native_action_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Game");
    let windows = file(&folder, "game.exe", b"MZ");
    let native = file(&folder, "game", b"\x7fELF");
    file(
        &folder,
        ".itch.toml",
        br#"
        [[actions]]
        name = "play"
        platform = "linux"
        path = "missing"
        [[actions]]
        name = "play"
        platform = "windows"
        path = "game.exe"
    "#,
    );
    receipt(
        &folder,
        json!({
            "game":{"id":1},
            "upload":{"launchTargets":[{"path":"game","flavor":"linux"},{"path":"game.exe","flavor":"windows"}]},
            "files":["game","game.exe"]
        }),
    );
    let selected = || read_install(&folder).unwrap().unwrap().program.path;
    assert_eq!(selected(), native);
    fs::remove_file(native).unwrap();
    assert_eq!(selected(), windows);
}

#[test]
fn refresh_and_rescan_keep_a_link_while_the_itch_app_replaces_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("Games");
    let folder = root.join("demo");
    let exe = game(&folder, 9);
    scan(&paths, &root).unwrap();
    fs::remove_file(&exe).unwrap();
    assert!(!refresh(&paths).unwrap());
    assert_eq!(scan(&paths, &root).unwrap(), 0);
    assert_eq!(library::stats(&paths).installed, 1);

    file(&folder, "updater.exe", b"MZ");
    let new = file(&folder, "game-v2.exe", b"MZ");
    receipt(&folder, json!({"game":{"id":9},"files":["updater.exe", "game-v2.exe"]}));
    assert!(refresh(&paths).unwrap());
    assert_eq!(files::playable(&paths, 9).unwrap()[0].program.as_ref().unwrap().path, new);
    // Something else installed at the same path cannot inherit this link.
    game(&folder, 10);
    assert!(refresh(&paths).unwrap());
    assert_eq!(library::stats(&paths).installed, 0);
}

#[cfg(target_os = "linux")]
#[test]
fn an_unmounted_volume_can_leave_an_empty_games_folder() {
    use heronite_data::install_health::MountPoint;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("Games");
    game(&root.join("demo"), 1);
    scan(&paths, &root).unwrap();

    let mounts =
        Mounts::from_entries(vec![MountPoint { point: root.canonicalize().unwrap(), fs: "ext4".into(), source: "/dev/example".into() }]);
    let mut cache = MountCache::load(&paths);
    cache.observe(&link_id(&root), &root, &mounts);
    cache.save(&paths);
    let disconnected = dir.path().join("offline");
    fs::rename(&root, &disconnected).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(!refresh(&paths).unwrap());
    assert_eq!(scan(&paths, &root).unwrap(), 0);
    assert_eq!(files::playable(&paths, 1).unwrap().len(), 1);

    fs::remove_dir(&root).unwrap();
    fs::rename(&disconnected, &root).unwrap();
    assert!(!refresh(&paths).unwrap());
    assert_eq!(library::stats(&paths).installed, 1);
    // A successful refresh must learn which drive is now mounted there.
    let current = Mounts::current();
    let mounted = current.mount_of(&root).unwrap();
    let latest = MountCache::load(&paths);
    assert_eq!(latest.get(&link_id(&root)).unwrap().mount_point, mounted.point.to_string_lossy());
    fs::remove_dir_all(root.join("demo")).unwrap();
    assert!(refresh(&paths).unwrap());
    assert_eq!(library::stats(&paths).installed, 0);
}

#[test]
fn re_enabling_reading_restores_links_even_when_the_default_folder_does_not_exist() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = dir.path().join("Games");
    let default = dir.path().join("never used");
    game(&root.join("demo"), 8);
    scan(&paths, &root).unwrap();
    Source::Itch.set_enabled(&paths, false).unwrap();
    fs::remove_file(paths.itch_library()).unwrap();
    assert_eq!(scan_if_available(&paths, &default).unwrap(), 0);
    assert!(!paths.itch_library().exists());
    Source::Itch.set_enabled(&paths, true).unwrap();
    assert_eq!(scan_if_available(&paths, &default).unwrap(), 0);
    assert!(Library::load(&paths).unwrap().get("itch_8").unwrap().store_installed());
    assert!(!default.exists());
}

#[test]
fn the_chosen_app_brings_its_games_from_any_folder_and_keeps_the_ones_it_lists() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let db = dir.path().join("config/itch/db/butler.db");
    let app = crate::db::tests::library_at(&db);
    // As the running app has it: what it wrote last is not in the file itself yet.
    app.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(())).unwrap();
    let conn = library(&paths);
    conn.execute("INSERT INTO games (id,title) VALUES (3,'Both')", []).unwrap();
    let (one, two) = (dir.path().join("One"), dir.path().join("Two"));
    let folders = [one.join("solo"), two.join("twice"), two.join("twice 2"), one.join("both"), one.join("left behind")];
    for (folder, id) in folders.iter().zip([1, 2, 2, 3, 4]) {
        game(folder, id);
    }
    let found = verdict(&[("bin/game.exe", "windows", "amd64")]);
    for (i, (folder, id)) in folders.iter().zip([1, 2, 2, 3]).enumerate() {
        cave(&app, &format!("a{i}"), id, ("", folder.to_str().unwrap()), &found, &format!("2026-01-0{}T00:00:00Z", i + 1));
        app.execute("UPDATE caves SET upload_id = ?1 WHERE id = ?2", rusqlite::params![i as i64 + 70, format!("a{i}")]).unwrap();
    }
    let managed = dir.path().join("Heronite/both");
    game(&managed, 3);
    cave(&conn, "h", 3, ("", managed.to_str().unwrap()), &found, "2026-01-01T00:00:00Z");

    let follow = || follow_app(&paths, &db, false);
    assert_eq!(follow().unwrap(), Followed { added: 4, ..Default::default() }, "not the one the app no longer lists");
    assert_eq!(follow().unwrap(), Followed::default());
    assert!(library::of_the_app(&paths).is_empty(), "butler is the default");

    let mark = |id: &str| -> Option<Mark> {
        // As the Collection reads it, and Play gets it.
        let games = library::build_with(&paths, Some(Listed::read(&db))).unwrap();
        json_store::write(&paths.itch_library(), &json!({"library": games, "__timestamp": {"library": "2026"}})).unwrap();
        heronite_launch::itch_launcher::mark(&Library::load(&paths).unwrap().get(&format!("itch_{id}"))?.game)
    };
    assert_eq!(mark("1"), Some(Mark { alone: true, upload: None }));
    assert!(matches!(mark("2"), Some(Mark { alone: true, upload: Some(71 | 72) })), "one of two");
    assert_eq!(mark("3"), None, "Play starts Heronite's copy");
    let link = files::installed(&paths, "3").unwrap().into_iter().find(|f| linked(&f.cave)).unwrap().cave;
    files::set_main(&paths, "3", &link).unwrap();
    assert_eq!(mark("3"), Some(Mark { alone: false, upload: None }));

    // Uninstalled in the app, and one only forgotten by it.
    fs::remove_dir_all(&folders[0]).unwrap();
    app.execute("DELETE FROM caves WHERE id IN ('a0', 'a1')", []).unwrap();
    assert_eq!(follow().unwrap(), Followed { changed: true, ..Default::default() });
    assert_eq!(mark("1"), None);
    assert!(library::game_info(&paths, "1").is_none());
    let only = folders[2].to_str().unwrap();
    files::set_main(&paths, "2", &files::installed(&paths, "2").unwrap().iter().find(|f| f.folder == folders[2]).unwrap().cave).unwrap();
    assert_eq!(library::game_info(&paths, "2").unwrap()["install"]["install_path"], only);
    assert_eq!(mark("2"), Some(Mark { alone: false, upload: None }), "Heronite starts the other one itself");

    drop(app);
    let _ = fs::remove_file(db.with_file_name("butler.db-wal"));
    fs::write(&db, b"not a database").unwrap();
    assert!(follow().is_err());
    assert_eq!(mark("2").map(|m| m.alone), Some(true), "unreadable: the receipts are believed");
}

#[test]
fn the_app_wins_a_reused_folder_and_a_missing_drive_is_looked_for_again() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let db = dir.path().join("itch/butler.db");
    let app = crate::db::tests::library_at(&db);
    let conn = library(&paths);
    conn.execute("INSERT INTO games (id,title) VALUES (1,'Installed again')", []).unwrap();
    let found = verdict(&[("bin/game.exe", "windows", "amd64")]);
    let (shared, drive) = (dir.path().join("Games/shared"), dir.path().join("drive/two"));
    // Heronite's record of a copy deleted by hand, where the app then installed the game.
    game(&shared, 1);
    cave(&conn, "old", 1, ("", shared.to_str().unwrap()), &found, "2026-01-01T00:00:00Z");
    cave(&app, "new", 1, ("", shared.to_str().unwrap()), &found, "2026-02-01T00:00:00Z");
    cave(&app, "two", 2, ("", drive.to_str().unwrap()), &found, "2026-02-01T00:00:00Z");

    let follow = || follow_app(&paths, &db, false).unwrap();
    let shown = || library::build_with(&paths, Some(Listed::read(&db))).unwrap();
    let installed =
        |id: &str| shown().iter().any(|g| g["app_name"] == id && g["is_installed"] == true && g["install"]["itchApp"]["alone"] == true);
    assert_eq!(follow(), Followed { added: 1, waiting: true, ..Default::default() });
    assert!(installed("1"));
    let old = || db::all_caves(&paths).unwrap();
    let mut caves = old();
    leave_known(&mut caves, &db).unwrap();
    assert!(caves.is_empty(), "butler leaves the app's files alone");
    let owns = |folder: &Path| owns_folder_in(&db, &folder.to_string_lossy());
    assert_eq!([owns(&shared), owns(shared.parent().unwrap()), owns(&shared.join("save"))], [Some(true), Some(true), Some(false)]);
    assert_eq!(owns_folder_in(&dir.path().join("none.db"), "/games"), None);
    app.execute("UPDATE caves SET upload_id = 71 WHERE id = 'new'", []).unwrap();
    let has = |id: &str, upload| has_installed_in(&db, id, upload);
    assert!(has("1", None) && has("1", Some(71)) && !has("1", Some(72)) && !has("9", None));
    assert!(leave_known(&mut old(), &dir.path().join("none.db")).is_err(), "nor when the app's list cannot be read");

    // Another game of the app in the folder of butler's record.
    fs::remove_dir_all(&shared).unwrap();
    game(&shared, 4);
    app.execute("UPDATE caves SET game_id = 4 WHERE id = 'new'", []).unwrap();
    assert_eq!(follow(), Followed { added: 1, changed: true, waiting: true });
    assert!(installed("4") && !installed("1"));

    // And once more, with a receipt being written: the old link waits for it.
    app.execute("UPDATE caves SET game_id = 1 WHERE id = 'new'", []).unwrap();
    fs::remove_file(shared.join(".itch/receipt.json.gz")).unwrap();
    file(&shared, ".itch/receipt.json.gz", b"half");
    assert_eq!(follow(), Followed { waiting: true, ..Default::default() });
    game(&shared, 1);
    assert_eq!(follow(), Followed { added: 1, changed: true, waiting: true });
    assert!(installed("1") && !installed("4"));

    // A receipt the app has not written yet.
    fs::create_dir_all(&drive).unwrap();
    assert_eq!(follow(), Followed { waiting: true, ..Default::default() });
    fs::remove_dir(&drive).unwrap();
    game(&drive, 2);
    assert_eq!(follow(), Followed { added: 1, ..Default::default() });
    // The app replaced it with another game, in the same folder.
    fs::remove_dir_all(&drive).unwrap();
    game(&drive, 3);
    app.execute("UPDATE caves SET game_id = 3 WHERE id = 'two'", []).unwrap();
    assert_eq!(follow(), Followed { added: 1, changed: true, waiting: false });
    assert!(library::game_info(&paths, "2").is_none());
    assert_eq!(library::game_info(&paths, "3").unwrap()["is_installed"], true);
}
