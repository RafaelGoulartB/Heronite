//! The same library in Playnite's backup and in a zipped portable install.

use std::fs::{self, File};
use std::io::Write;

use heronite_import::playnite::Backup;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::*;

fn archive(path: &Path, files: impl IntoIterator<Item = (String, Vec<u8>)>) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, bytes) in files {
        zip.start_file(name, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap();
}

fn backup(pn: &Playnite, portable: bool) -> PathBuf {
    let file = pn.dir.path().join(if portable { "portable.zip" } else { "Playnite Backup 日本語.zip" });
    let entries = written(&pn.program).into_iter().filter_map(|(path, bytes)| {
        let name = path.strip_prefix(&pn.program).unwrap().to_string_lossy().replace('\\', "/");
        if !name.starts_with("library/") && !name.starts_with("ExtensionsData/") && name != "config.json" {
            return None;
        }
        let name = if portable {
            format!("Playnite/{}", name.replace("library/", "Library/"))
        } else {
            name.replace("library/files/", "libraryfiles/").replace("ExtensionsData/", "extensiondata/").replace('/', "\\")
        };
        Some((name, bytes))
    });
    archive(&file, entries);
    file
}

#[test]
fn backup_carries_library_and_history_without_the_original_machine() {
    let pn = playnite();
    let found = playnite::read(&pn.install).unwrap();
    let file = backup(&pn, false);
    let portable = backup(&pn, true);
    fs::remove_dir_all(&pn.program).unwrap();
    let paths = DataPaths::at(pn.dir.path().join("data"));
    let preview = Backup::open(&file).unwrap();
    for include in [ALL, Include::default(), Include { not_installed: false, ..ALL }, Include { store_games: false, ..ALL }] {
        assert_eq!(preview.count(include), found.count(include));
    }
    assert!(!paths.root.exists(), "preview should not write");
    assert_eq!(preview.import(&paths, &BTreeSet::new(), ALL).unwrap(), Report { added: 23, updated: 0 });
    fs::remove_file(file).unwrap();

    let lib = Library::load_with(&paths, true).unwrap();
    let rated = heronite_data::ratings::load(&paths);
    let added = heronite_data::added::load(&paths);
    let sessions = read_json(&paths.sessions());
    let store = read_json(&paths.store_config());
    let categories = &store["games"]["customCategories"];
    assert_eq!(categories.as_object().unwrap().len(), 6);
    assert!(heronite_data::game_actions::load(&paths).is_empty());
    assert!(!paths.launcher_imports().exists());
    for g in &found.games {
        let e = lib.get(&key(g)).unwrap();
        let meta = e.meta.as_ref().unwrap();
        let t = g.transfer.as_deref().unwrap();
        assert!(!e.installed);
        assert_eq!(meta.launch_kind, "unavailable");
        assert!(meta.launcher_args.is_none() && meta.remapped_executable.is_none() && meta.roms.is_none());
        assert!(e.game.install.install_path.is_none());
        assert!(e.game.install.executable.as_deref().is_none_or(str::is_empty));
        assert_eq!((&e.title, e.favourite, e.hidden), (&g.title, t.favourite, t.hidden));
        assert_eq!((&meta.notes, &meta.steam_app_id), (&t.notes, &t.steam_app_id));
        assert_eq!(meta.playnite_epic_app_name, t.epic_app_name);
        assert!(!meta.playnite_epic_identity_from_live);
        let (pid, name) = t.status.as_ref().unwrap();
        assert_eq!(e.status_id, status_id(name, pid));
        assert_eq!(rated.get(&key(g)).copied(), g.rating);
        assert_eq!(added.get(&key(g)), t.added.as_ref());
        assert_eq!(e.playtime_minutes, g.minutes);
        for c in &t.categories {
            let id = heronite_data::categories::game_ref("sideload", &app(g));
            assert!(categories[c].as_array().unwrap().contains(&json!(id)));
        }
        let list = sessions["sessions"][app(g)].as_array().cloned().unwrap_or_default();
        assert_eq!(list.len(), g.sessions.len());
        for s in &g.sessions {
            assert!(list.contains(&json!(s)));
        }
        let md = heronite_metadata::store::get_game_metadata(&paths, "sideload", &app(g)).unwrap().unwrap();
        assert_eq!((md.genres, md.developers), (t.details.genres.clone(), t.details.developers.clone()));
    }
    let s1 = game(&found, S1);
    let md = heronite_metadata::store::get_game_metadata(&paths, "sideload", &app(s1)).unwrap().unwrap();
    assert!(md.description.unwrap().contains("日本語の説明"));
    assert_eq!(md.cover_url, Some(format!("localart://metadata-art/{}/cover.png", key(s1))));
    assert_eq!(md.hero_url, Some(format!("localart://metadata-art/{}/hero.png", key(s1))));
    let art = paths.metadata_art_dir().join(key(s1));
    assert!(art.join("cover.png").is_file());
    assert!(fs::metadata(art.join("hero.png")).unwrap().len() > 3 * 1024 * 1024);
    assert!(!fs::read_dir(paths.local_library()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".playnite-")));
    let before = written(&paths.root);
    assert!(!before
        .iter()
        .filter(|(p, _)| p.extension().is_some_and(|e| e == "json"))
        .any(|(_, b)| String::from_utf8_lossy(b).contains(".playnite-")));
    let report = Backup::open(&portable).unwrap().import(&paths, &BTreeSet::new(), ALL).unwrap();
    assert_eq!(report, Report::default());
    assert!(written(&paths.root) == before, "the same backup from another file changed the Collection");

    // Changes made here after moving to this PC survive another import.
    let program = pn.dir.path().join("games").join("my-game.exe").to_string_lossy().into_owned();
    assert!(heronite_data::sideload::set_program(&paths, &app(s1), &program, heronite_data::sideload::SideloadPlatform::Windows).unwrap());
    heronite_data::config_games::set_favourites(&paths, &[(app(s1), s1.title.clone(), false)]).unwrap();
    heronite_data::ratings::set(&paths, [(key(s1).as_str(), Some(42))]).unwrap();
    Backup::open(&portable).unwrap().import(&paths, &BTreeSet::new(), ALL).unwrap();
    let edited = Library::load_with(&paths, true).unwrap();
    let e = edited.get(&key(s1)).unwrap();
    assert!(e.installed && !e.favourite);
    assert_eq!(e.game.install.executable.as_deref(), Some(program.as_str()));
    assert_eq!(heronite_data::ratings::load(&paths)[&key(s1)], 42);
}

#[test]
fn a_backup_fills_older_sessions_without_moving_the_live_sync_cutoff_back() {
    let pn = playnite();
    let mut found = playnite::read(&pn.install).unwrap();
    let paths = DataPaths::at(pn.dir.path().join("data"));
    let full = backup(&pn, false);
    let s1 = found.games.iter_mut().find(|g| g.title == S1).unwrap();
    let app = app(s1);
    let mut expected = s1.sessions.clone();
    let recent = heronite_data::sessions::session_from("2026-01-01T00:00:00Z".parse().unwrap(), 1800, "playnite");
    s1.sessions = vec![recent.clone()];
    expected.push(recent.clone());
    sync(&pn, &paths, &found, ALL);

    for repeat in [false, true] {
        let report = Backup::open(&full).unwrap().import(&paths, &BTreeSet::new(), ALL).unwrap();
        assert_eq!(report.updated == 0, repeat);
        let sessions = read_json(&paths.sessions());
        let list = sessions["sessions"][&app].as_array().unwrap();
        assert_eq!(list.len(), expected.len());
        assert!(expected.iter().all(|s| list.contains(&json!(s))));
        assert_eq!(read_json(&paths.local_meta())["games"][&app]["heroniteLauncherSessionsUntil"], recent.started_at);
    }
}

#[test]
fn a_local_command_for_a_backup_game_does_not_belong_to_playnite() {
    use heronite_data::launchers::managed_paths;
    use heronite_data::sideload::{save_game, SideloadPlatform, SideloadSpec};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("backup.zip");
    let paths = DataPaths::at(dir.path().join("data"));
    archive(&file, [("library/games.db".into(), litedb::write::file(&[doc("sample")]))]);
    Backup::open(&file).unwrap().import(&paths, &BTreeSet::new(), ALL).unwrap();
    let spec = SideloadSpec {
        app_name: "playnite_sample".into(),
        title: "Test".into(),
        executable: String::new(),
        platform: SideloadPlatform::Linux,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: dir.path().join("game").to_string_lossy().into_owned(),
        command: "./start".into(),
    };
    save_game(&paths, &spec).unwrap();
    let lib = Library::load_with(&paths, true).unwrap();
    let game = lib.get("sideload_playnite_sample").unwrap();
    assert_eq!(game.meta.as_ref().unwrap().launch_kind, "executable");
    assert_eq!(game.game.install.install_path.as_ref(), Some(&spec.install_folder));
    assert!(managed_paths(&paths, "").iter().all(|m| m.app_name != spec.app_name));
}

#[test]
fn backup_can_fill_in_pictures_later_and_does_not_undo_live_installs() {
    let pn = playnite();
    let found = playnite::read(&pn.install).unwrap();
    let paths = DataPaths::at(pn.dir.path().join("data"));
    let file = pn.dir.path().join("library.zip");
    let s1 = game(&found, S1);
    let skipped = game(&found, "Ashen Ring");
    let removed = BTreeSet::from([app(skipped)]);
    archive(&file, [("GAMES.DB".into(), fs::read(pn.install.library.join("games.db")).unwrap())]);
    let mut preview = Backup::open(&file).unwrap();
    preview.skip_removed(&removed);
    assert_eq!(preview.count(ALL), 22);
    assert_eq!(preview.import(&paths, &removed, ALL).unwrap().added, 22);
    let lib = Library::load_with(&paths, true).unwrap();
    assert!(lib.get(&key(skipped)).is_none());
    let cover = paths.metadata_art_dir().join(key(s1)).join("cover.png");
    assert!(!cover.exists());

    let full = backup(&pn, false);
    assert_eq!(Backup::open(&full).unwrap().import(&paths, &removed, ALL).unwrap().added, 0);
    assert!(cover.is_file());
    assert_eq!(read_json(&paths.sessions())["sessions"][app(s1)].as_array().unwrap().len(), s1.sessions.len());
    heronite_data::config_games::set_favourites(&paths, &[(app(s1), s1.title.clone(), false)]).unwrap();
    assert_eq!(sync(&pn, &paths, &found, ALL).added, 1);
    let live = Library::load_with(&paths, true).unwrap();
    assert!(!live.get(&key(s1)).unwrap().favourite);
    assert_eq!(heronite_data::game_actions::load(&paths)[&key(s1)][0].name, "Official Wiki");
    let installs: Vec<_> = found.games.iter().filter(|g| !g.not_installed).map(key).collect();
    assert!(!installs.is_empty());
    for k in &installs {
        let e = live.get(k).unwrap();
        assert!(e.installed, "{k} did not take the live installation");
        assert_ne!(e.meta.as_ref().unwrap().launch_kind, "unavailable");
        assert!(!e.meta.as_ref().unwrap().extra.contains_key(heronite_data::launchers::BACKUP_ONLY_KEY));
    }
    let include = Include::default();
    assert!(found.count(include) < installs.len());
    assert_eq!(Backup::open(&full).unwrap().import(&paths, &BTreeSet::new(), include).unwrap().added, 0);
    let after = Library::load_with(&paths, true).unwrap();
    for k in &installs {
        let (a, b) = (live.get(k).unwrap(), after.get(k).unwrap());
        assert!(b.installed, "{k} lost its live installation");
        assert_eq!(a.game.install.executable, b.game.install.executable);
        assert_eq!(a.meta.as_ref().unwrap().launcher_args, b.meta.as_ref().unwrap().launcher_args);
    }
}

fn doc(id: &str) -> Document {
    Document(vec![("_id".into(), Bson::String(id.into())), ("Name".into(), Bson::String("Test".into()))])
}

#[test]
fn automatic_cover_lookup_skips_restored_art_while_it_exists() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("backup.zip");
    let paths = DataPaths::at(dir.path().join("data"));
    let mut game = doc("sample");
    // A Steam ID makes the fallback deterministic and entirely offline.
    game.0.extend([
        ("PluginId".into(), Bson::String("cb91dfc9-b977-43bf-8e70-55f46e410fab".into())),
        ("GameId".into(), Bson::String("42".into())),
        ("CoverImage".into(), Bson::String("cover.png".into())),
    ]);
    archive(&file, [("library/games.db".into(), litedb::write::file(&[game])), ("libraryfiles/cover.png".into(), png(8, 8, 0))]);
    Backup::open(&file).unwrap().import(&paths, &BTreeSet::new(), ALL).unwrap();
    let service = heronite_metadata::MetadataService::new(paths.clone());
    assert_eq!(service.refresh_missing_local_covers().unwrap(), 0);
    fs::remove_file(paths.metadata_art_dir().join("sideload_playnite_sample/cover.png")).unwrap();
    assert_eq!(service.refresh_missing_local_covers().unwrap(), 1);
}

#[test]
fn backup_does_not_resolve_paths_or_copy_programs_from_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("backup.zip");
    let paths = DataPaths::at(dir.path().join("data"));
    let local = dir.path().join("private.png");
    fs::write(&local, png(8, 8, 0)).unwrap();
    let mut game = doc("sample");
    game.0.extend([
        ("CoverImage".into(), Bson::String(local.to_string_lossy().into_owned())),
        ("BackgroundImage".into(), Bson::String(r"folder\evil.png".into())),
        ("InstallDirectory".into(), Bson::String(dir.path().to_string_lossy().into_owned())),
        ("IsInstalled".into(), Bson::Bool(true)),
        ("Description".into(), Bson::String("Description".into())),
    ]);
    archive(
        &file,
        [
            ("library/games.db".into(), litedb::write::file(&[game])),
            ("libraryfiles/folder/evil.png".into(), b"MZ not a picture".to_vec()),
            ("extension/addon/ignored.exe".into(), b"ignored".to_vec()),
        ],
    );
    let removed = BTreeSet::from(["playnite_sample".into()]);
    assert_eq!(Backup::open(&file).unwrap().import(&paths, &removed, ALL).unwrap(), Report::default());
    assert!(!paths.root.exists());
    assert_eq!(Backup::open(&file).unwrap().import(&paths, &BTreeSet::new(), Include::default()).unwrap().added, 1);
    let md = heronite_metadata::store::get_game_metadata(&paths, "sideload", "playnite_sample").unwrap().unwrap();
    assert!(md.cover_url.is_none() && md.hero_url.is_none());
    assert!(written(&paths.root).iter().all(|(path, _)| path.extension().is_none_or(|e| e != "exe" && e != "png")));
}

#[test]
fn rejects_invalid_or_ambiguous_backups_before_import() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("invalid.zip");
    fs::write(&path, b"not an archive").unwrap();
    assert!(Backup::open(&path).is_err());
    let games = "library/games.db";
    let db = litedb::write::file(&[doc("safe")]);
    archive(&path, [(games.into(), db.clone())]);
    let mut bytes = fs::read(&path).unwrap();
    // The central directory claims a 1 GiB database. Reject it without
    // allocating or decompressing that much.
    let size = bytes.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap() + 24;
    bytes[size..size + 4].copy_from_slice(&(1_u32 << 30).to_le_bytes());
    fs::write(&path, bytes).unwrap();
    assert!(Backup::open(&path).is_err());
    for (name, bytes) in [
        ("config.json", b"{}".to_vec()),
        (games, b"corrupt LiteDB".to_vec()),
        (games, litedb::write::file(&[doc("../unsafe")])),
        (games, litedb::write::file(&[doc("a"), doc("A")])),
    ] {
        archive(&path, [(name.to_string(), bytes)]);
        assert!(Backup::open(&path).is_err(), "{name}");
    }
    for name in [r"..\outside", "/outside", r"C:\outside", "folder/library/games.db", r"LIBRARY\Games.DB"] {
        archive(&path, [(games.into(), db.clone()), (name.into(), vec![])]);
        assert!(Backup::open(&path).is_err(), "{name}");
    }
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    zip.add_symlink(games, "outside", SimpleFileOptions::default()).unwrap();
    zip.finish().unwrap();
    assert!(Backup::open(&path).is_err());
}

#[test]
fn a_bad_picture_is_read_only_if_selected_and_fails_before_the_collection_changes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bad-picture.zip");
    let paths = DataPaths::at(dir.path().join("data"));
    let mut one = doc("one");
    one.0.push(("IsInstalled".into(), Bson::Bool(true)));
    one.0.push(("CoverImage".into(), Bson::String("one.png".into())));
    let mut two = doc("two");
    two.0.push(("CoverImage".into(), Bson::String("two.png".into())));
    archive(
        &file,
        [
            ("library/games.db".into(), litedb::write::file(&[one, two])),
            ("libraryfiles/one.png".into(), png(8, 8, 1)),
            ("libraryfiles/two.png".into(), png(8, 8, 2)),
        ],
    );
    let mut bytes = fs::read(&file).unwrap();
    let crc = bytes.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap() + 16;
    bytes[crc] ^= 1;
    fs::write(&file, bytes).unwrap();
    let preview = Backup::open(&file).unwrap();
    assert_eq!(preview.count(ALL), 2);
    assert!(preview.import(&paths, &BTreeSet::new(), ALL).is_err());
    assert!(written(&paths.root).is_empty());
    let selected = Backup::open(&file).unwrap().import(&paths, &BTreeSet::new(), Include::default()).unwrap();
    assert_eq!(selected, Report { added: 1, updated: 0 });
    assert!(paths.metadata_art_dir().join("sideload_playnite_one/cover.png").is_file());
}

#[test]
fn a_backup_does_not_replace_the_live_epic_identity() {
    let pn = playnite();
    let mut found = playnite::read(&pn.install).unwrap();
    let original = backup(&pn, false);
    let epic = found.games.iter_mut().find(|g| g.title == "Skyforge Arena").unwrap();
    assert_eq!(epic.transfer.as_ref().unwrap().epic_app_name.as_deref(), Some("a1b2c3d4e5f6"));
    // A newer live import can know a different store identity than the ZIP.
    epic.transfer.as_mut().unwrap().epic_app_name = Some("new-live-app".into());
    let epic_key = key(epic);
    let paths = DataPaths::at(pn.dir.path().join("data"));
    sync(&pn, &paths, &found, ALL);
    let live = Library::load_with(&paths, true).unwrap();
    let before = live.get(&epic_key).unwrap().meta.as_ref().unwrap();
    assert_eq!(before.playnite_epic_app_name.as_deref(), Some("new-live-app"));
    Backup::open(&original).unwrap().import(&paths, &BTreeSet::new(), ALL).unwrap();
    let restored = Library::load_with(&paths, true).unwrap();
    let after = restored.get(&epic_key).unwrap().meta.as_ref().unwrap();
    assert_eq!(after.playnite_epic_app_name, before.playnite_epic_app_name);
    assert_eq!(after.store_game_id, before.store_game_id);
    assert_eq!(after.launcher_args, before.launcher_args);
}

#[test]
fn a_user_assigned_program_does_not_let_an_old_backup_replace_live_epic_identity() {
    use heronite_data::launchers::{managed_paths, BACKUP_ONLY_KEY};
    use heronite_data::sideload::{self, SideloadPlatform};

    let pn = playnite();
    let mut found = playnite::read(&pn.install).unwrap();
    let original = backup(&pn, false);
    let epic = found.games.iter().find(|g| g.title == "Skyforge Arena").unwrap();
    let epic_app = app(epic);
    let epic_key = key(epic);
    let paths = DataPaths::at(pn.dir.path().join("data"));
    Backup::open(&original).unwrap().import(&paths, &BTreeSet::new(), ALL).unwrap();
    let restored = Library::load_with(&paths, true).unwrap();
    let original_meta = restored.get(&epic_key).unwrap().meta.as_ref().unwrap();
    assert_eq!(original_meta.extra.get(BACKUP_ONLY_KEY), Some(&json!(true)));
    assert_eq!(original_meta.playnite_epic_app_name.as_deref(), Some("a1b2c3d4e5f6"));
    assert!(!original_meta.playnite_epic_identity_from_live);

    // A program chosen by the user still belongs to the user, not Playnite,
    // even after a live import refreshes the game's store identity.
    let exe = pn.dir.path().join("my-game.exe").to_string_lossy().into_owned();
    assert!(sideload::set_program(&paths, &epic_app, &exe, SideloadPlatform::Windows).unwrap());
    for id in [Some("new-live-app"), None] {
        let epic = found.games.iter_mut().find(|g| g.title == "Skyforge Arena").unwrap();
        epic.transfer.as_mut().unwrap().epic_app_name = id.map(str::to_owned);
        sync(&pn, &paths, &found, ALL);
        let live = Library::load_with(&paths, true).unwrap();
        let before = live.get(&epic_key).unwrap().meta.as_ref().unwrap();
        assert_eq!(before.playnite_epic_app_name.as_deref(), id);
        assert!(before.playnite_epic_identity_from_live);
        assert_eq!(before.extra.get(BACKUP_ONLY_KEY), Some(&json!(true)));
        assert_eq!(before.launch_kind, "executable");
        assert_eq!(before.remapped_executable.as_deref(), Some(exe.as_str()));
        assert!(managed_paths(&paths, "").iter().all(|m| m.app_name != epic_app));

        Backup::open(&original).unwrap().import(&paths, &BTreeSet::new(), ALL).unwrap();
        let restored = Library::load_with(&paths, true).unwrap();
        let after = restored.get(&epic_key).unwrap().meta.as_ref().unwrap();
        assert_eq!(after.playnite_epic_app_name.as_deref(), id);
        assert!(after.playnite_epic_identity_from_live);
        assert_eq!(after.extra.get(BACKUP_ONLY_KEY), Some(&json!(true)));
        assert_eq!(after.store_game_id, before.store_game_id);
        assert_eq!(after.launch_kind, "executable");
        assert_eq!(after.remapped_executable.as_deref(), Some(exe.as_str()));
        assert!(managed_paths(&paths, "").iter().all(|m| m.app_name != epic_app));
    }
}
