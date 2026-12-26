//! Integration tests of the save engine through the Heronite host adapter.

#[cfg(test)]
mod backup {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use crate::saves::notification;
    use crate::saves::SavesEnv;
    use crate::saves::BACKUP_IN_FLIGHT_LOCK;
    use crate::settings_ext::{
        set_saves_auto_backup, set_saves_auto_backup_override, set_saves_game_paths, set_saves_settings, SavesSettingsPatch,
    };
    use heronite_data::models::SavesPath;
    use heronite_data::settings;
    use heronite_data::DataPaths;
    use heronite_launch::probe::FakeProbe;
    use heronite_saves::engine::backup::{
        backup_after_play, backup_for_game, backup_for_game_within, AfterPlay, BackupReason, InFlight, SavesBackupResult, SavesGame,
        SKIP_SESSION_SECONDS,
    };
    use heronite_saves::engine::manifest;

    fn prepare_home_game(dir: &Path) -> (DataPaths, FakeProbe) {
        let home = dir.join("home");
        fs::create_dir_all(home.join("saves")).unwrap();
        let paths = DataPaths::at(dir.join("data"));
        let probe = FakeProbe::new(&home.to_string_lossy());
        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[SavesPath { root: "home".into(), path: "saves".into(), extra: Default::default() }],
        )
        .unwrap();
        // Isolate from the real Ludusavi config (XDG_CONFIG_HOME may point at
        // the user's actual backups folder).
        set_saves_settings(
            &paths,
            &SavesSettingsPatch { backup_path: Some(dir.join("backups").to_string_lossy().into_owned()), ..Default::default() },
        )
        .unwrap();
        (paths, probe)
    }

    fn simple_game() -> SavesGame {
        SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None }
    }

    #[test]
    fn manual_backup_writes_a_manifest_and_runs_again_when_unchanged() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        fs::write(dir.path().join("home/saves/save.sav"), b"hello").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        let first = backup_for_game(&env, &game, BackupReason::Manual);
        assert!(first.ran, "{first:?}");
        assert_eq!(first.skipped_reason, None);
        assert_eq!(first.files, Some(1));
        assert_eq!(first.bytes, Some(5));
        assert_eq!(first.error, None);
        let path = PathBuf::from(first.backup_path.clone().unwrap());
        let manifest = manifest::read_manifest(&path).unwrap();
        assert_eq!(manifest.app, "g");
        assert_eq!(manifest.title, "Game");
        assert_eq!(manifest.mode, "manual");
        assert!(manifest.is_own());
        let expected_home = dir.path().join("home").to_string_lossy().into_owned();
        assert_eq!(manifest.roots.get("home").map(String::as_str), Some(expected_home.as_str()));
        assert_eq!(manifest.files.len(), 1);
        assert_eq!(manifest.files[0].root, "home");
        assert_eq!(manifest.files[0].rel, "saves/save.sav");
        assert_eq!(manifest.files[0].sha256, manifest::sha256_bytes(b"hello"));
        assert!(path.join("home/saves/save.sav").is_file());

        let recorded = settings::load(&paths).unwrap().saves;
        assert_eq!(recorded.last_backup_game.as_deref(), Some("Game"));
        assert_eq!(recorded.last_backup_path.as_deref(), first.backup_path.as_deref());
        assert_eq!(recorded.last_backup_at, Some(manifest.created.clone()));
        assert_eq!(recorded.last_error, None);

        // Manual backups do not skip an unchanged scan.
        let second = backup_for_game(&env, &game, BackupReason::Manual);
        assert!(second.ran, "{second:?}");
        assert_ne!(second.backup_path, first.backup_path);
    }

    #[test]
    fn automatic_backup_skips_when_unchanged_and_runs_after_a_change() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("auto".into()), ..Default::default() }).unwrap();
        let save = dir.path().join("home/saves/save.sav");
        fs::write(&save, b"hello").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        let first = backup_for_game(&env, &game, BackupReason::Auto);
        assert!(first.ran, "{first:?}");

        let second = backup_for_game(&env, &game, BackupReason::Auto);
        assert!(!second.ran);
        assert_eq!(second.skipped_reason.as_deref(), Some("unchanged"));
        assert_eq!(second.error, None);
        let periodic = backup_for_game(&env, &game, BackupReason::Periodic);
        assert_eq!(periodic.skipped_reason.as_deref(), Some("unchanged"));

        std::thread::sleep(Duration::from_millis(10));
        fs::write(&save, b"changed bytes").unwrap();
        let third = backup_for_game(&env, &game, BackupReason::Auto);
        assert!(third.ran, "{third:?}");
        assert_ne!(third.backup_path, first.backup_path);

        std::thread::sleep(Duration::from_millis(10));
        fs::write(&save, b"periodic bytes!").unwrap();
        let fourth = backup_for_game(&env, &game, BackupReason::Periodic);
        assert!(fourth.ran, "{fourth:?}");
        let manifest = manifest::read_manifest(&PathBuf::from(fourth.backup_path.unwrap())).unwrap();
        assert_eq!(manifest.mode, "periodic");
    }

    #[test]
    fn backup_reasons_honor_mode_and_per_game_overrides() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        let save = dir.path().join("home/saves/save.sav");
        fs::write(&save, b"v1").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        assert!(backup_for_game(&env, &game, BackupReason::Auto).ran);

        // Automatic backups off for this game only.
        set_saves_auto_backup(&paths, "sideload", "g", false).unwrap();
        assert_eq!(backup_for_game(&env, &game, BackupReason::Auto).skipped_reason.as_deref(), Some("off-for-game"));
        assert_eq!(backup_for_game(&env, &game, BackupReason::Periodic).skipped_reason.as_deref(), Some("off-for-game"));
        fs::write(&save, b"v2--").unwrap();
        assert!(backup_for_game(&env, &game, BackupReason::Manual).ran, "manual backups stay allowed");

        // Manual mode: automatic backups stay off until this game is turned on.
        set_saves_auto_backup_override(&paths, "sideload", "g", None).unwrap();
        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("manual".into()), ..Default::default() }).unwrap();
        fs::write(&save, b"v3----").unwrap();
        assert_eq!(backup_for_game(&env, &game, BackupReason::Auto).skipped_reason.as_deref(), Some("off-for-game"));
        assert_eq!(backup_for_game(&env, &game, BackupReason::Periodic).skipped_reason.as_deref(), Some("off-for-game"));
        assert!(backup_for_game(&env, &game, BackupReason::Manual).ran);
        set_saves_auto_backup(&paths, "sideload", "g", true).unwrap();
        fs::write(&save, b"v4------").unwrap();
        assert!(backup_for_game(&env, &game, BackupReason::Auto).ran);

        // Off mode refuses every reason, including manual.
        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("off".into()), ..Default::default() }).unwrap();
        for reason in [BackupReason::Auto, BackupReason::Periodic, BackupReason::Manual] {
            let r = backup_for_game(&env, &game, reason);
            assert_eq!(r.skipped_reason.as_deref(), Some("disabled"), "{reason:?}: {r:?}");
            assert!(!r.ran);
        }
    }

    #[test]
    fn backup_without_save_files_reports_no_saves_and_creates_nothing() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(home.join("empty")).unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = FakeProbe::new(&home.to_string_lossy());
        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[SavesPath { root: "home".into(), path: "empty".into(), extra: Default::default() }],
        )
        .unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();
        for reason in [BackupReason::Manual, BackupReason::Auto, BackupReason::Periodic] {
            let r = backup_for_game(&env, &game, reason);
            assert!(!r.ran);
            assert_eq!(r.skipped_reason.as_deref(), Some("no-saves"), "{reason:?}: {r:?}");
        }
        assert!(!paths.root.join("saves").exists(), "no backup folder is created when nothing was found");
    }

    #[test]
    fn backups_skip_a_save_folder_holding_only_game_options() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let saves = home.join("saves");
        fs::create_dir_all(&saves).unwrap();
        fs::write(saves.join("dc_options.json"), b"{}").unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = FakeProbe::new(&home.to_string_lossy());
        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[SavesPath { root: "home".into(), path: "saves".into(), extra: Default::default() }],
        )
        .unwrap();
        let backups = dir.path().join("backups");
        set_saves_settings(&paths, &SavesSettingsPatch { backup_path: Some(backups.to_string_lossy().into_owned()), ..Default::default() })
            .unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        // Only the game's options file is present (no progress save yet): no backup.
        for reason in [BackupReason::Auto, BackupReason::Periodic, BackupReason::Manual] {
            let r = backup_for_game(&env, &game, reason);
            assert!(!r.ran, "{reason:?}: {r:?}");
            assert_eq!(r.skipped_reason.as_deref(), Some("no-saves"), "{reason:?}: {r:?}");
        }
        assert!(!backups.exists(), "options alone must not create a backup");

        // Once a real save appears it is backed up without the options file.
        fs::write(saves.join("user_0.dat"), b"progress").unwrap();
        let r = backup_for_game(&env, &game, BackupReason::Auto);
        assert!(r.ran, "{r:?}");
        assert_eq!(r.files, Some(1));
        let manifest = manifest::read_manifest(&PathBuf::from(r.backup_path.unwrap())).unwrap();
        let rels: Vec<&str> = manifest.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, vec!["saves/user_0.dat"]);
    }

    #[test]
    fn backup_is_skipped_while_another_backup_is_in_flight() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        fs::write(dir.path().join("home/saves/save.sav"), b"hello").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let game = simple_game();

        let held = InFlight::acquire().expect("the in-flight flag should start free");
        assert!(InFlight::acquire().is_none());
        assert!(InFlight::acquire_within(Duration::ZERO).is_none());
        for reason in [BackupReason::Manual, BackupReason::Periodic] {
            let r = backup_for_game(&env, &game, reason);
            assert_eq!(r.skipped_reason.as_deref(), Some("already-running"), "{reason:?}");
            assert!(!r.ran);
        }
        let started = std::time::Instant::now();
        let r = backup_for_game_within(&env, &game, BackupReason::Auto, Duration::from_millis(20));
        assert_eq!(r.skipped_reason.as_deref(), Some("already-running"));
        assert!(started.elapsed() >= Duration::from_millis(15));
        drop(held);
        assert!(InFlight::acquire().is_some());
        let r = backup_for_game(&env, &game, BackupReason::Manual);
        assert!(r.ran, "{r:?}");
    }

    #[test]
    fn backup_reports_and_records_settings_read_errors() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = FakeProbe::new(&dir.path().join("home").to_string_lossy());
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(paths.collection_settings(), b"{ not json").unwrap();
        let env = SavesEnv::new(&paths, &probe);

        let r = backup_for_game(&env, &simple_game(), BackupReason::Manual);
        assert!(!r.ran);
        assert_eq!(r.skipped_reason, None);
        let error = r.error.expect("a settings read failure must be reported");
        assert!(error.contains("settings.json"), "{error}");
        assert_eq!(fs::read(paths.collection_settings()).unwrap(), b"{ not json");
    }

    #[test]
    fn after_play_skips_short_sessions_and_runs_an_automatic_backup_otherwise() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = prepare_home_game(dir.path());
        fs::write(dir.path().join("home/saves/save.sav"), b"hello").unwrap();
        let env = SavesEnv::new(&paths, &probe);
        let play = |elapsed| AfterPlay { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), elapsed_seconds: elapsed };

        assert!(backup_after_play(&env, &play(SKIP_SESSION_SECONDS - 1)).is_none());
        assert!(!paths.root.join("saves").exists(), "a short session must not create backups");

        let result = backup_after_play(&env, &play(SKIP_SESSION_SECONDS)).expect("five seconds is long enough");
        assert!(result.ran, "{result:?}");
        let manifest = manifest::read_manifest(&PathBuf::from(result.backup_path.unwrap())).unwrap();
        assert_eq!(manifest.mode, "auto");

        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("off".into()), ..Default::default() }).unwrap();
        let skipped = backup_after_play(&env, &play(SKIP_SESSION_SECONDS)).unwrap();
        assert_eq!(skipped.skipped_reason.as_deref(), Some("disabled"));
    }

    #[test]
    fn of_session_reads_the_steam_app_id_from_the_overlay_meta() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(paths.local_meta().parent().unwrap()).unwrap();
        fs::write(
            paths.local_meta(),
            serde_json::json!({
                "games": {
                    "g": {
                        "appName": "g",
                        "runner": "steam",
                        "steamAppId": "12345",
                        "title": "Game"
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame::of_session(&env, "g", "Game", "steam");
        assert_eq!(game.steam_app_id.as_deref(), Some("12345"));
        let missing = SavesGame::of_session(&env, "other", "Other", "sideload");
        assert_eq!(missing.steam_app_id, None);
        assert_eq!(missing.app_name, "other");
        assert_eq!(missing.runner, "sideload");
    }

    #[test]
    fn notification_reports_only_finished_backups() {
        assert_eq!(notification(&SavesBackupResult::default(), "Game"), None);
        let skipped = SavesBackupResult { skipped_reason: Some("unchanged".into()), ..Default::default() };
        assert_eq!(notification(&skipped, "Game"), None);
        let failed = SavesBackupResult { error: Some("boom".into()), ..Default::default() };
        assert_eq!(notification(&failed, "Game"), None);

        let with_path = SavesBackupResult { ran: true, backup_path: Some("/b/1".into()), ..Default::default() };
        let expected = heronite_i18n::tr!("Saved {name} to {path}", name = "Game", path = "/b/1");
        assert_eq!(notification(&with_path, "Game"), Some(("Heronite".to_string(), expected)));
        let no_path = SavesBackupResult { ran: true, ..Default::default() };
        let expected = heronite_i18n::tr!("Saved a backup for {name}", name = "Game");
        assert_eq!(notification(&no_path, "Game"), Some(("Heronite".to_string(), expected)));
    }
}

#[cfg(test)]
mod list {
    use std::fs;
    use std::path::Path;

    use crate::saves::SavesEnv;
    use crate::settings_ext::{set_saves_settings, SavesSettingsPatch};
    use heronite_data::DataPaths;
    use heronite_launch::probe::FakeProbe;
    use heronite_saves::engine::backup::SavesGame;
    use heronite_saves::engine::list::{list_backups, BackupFormat};
    use heronite_saves::engine::manifest;

    fn probe(home: &Path) -> FakeProbe {
        FakeProbe::new(&home.to_string_lossy())
    }

    fn write_backup_dir(dir: &Path, manifest: &manifest::Manifest) {
        fs::create_dir_all(dir).unwrap();
        manifest::write_manifest(dir, manifest).unwrap();
    }

    fn game() -> SavesGame {
        SavesGame { app_name: "g".into(), title: "Game: Test".into(), runner: "sideload".into(), steam_app_id: None }
    }

    #[test]
    fn list_backups_finds_own_script_and_ludusavi_backups_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = probe(&home);
        let env = SavesEnv::new(&paths, &probe);
        let game = game();
        let backups = dir.path().join("backups");
        set_saves_settings(&paths, &SavesSettingsPatch { backup_path: Some(backups.to_string_lossy().into_owned()), ..Default::default() })
            .unwrap();

        let game_dir = backups.join(manifest::game_folder(&game.title, &game.app_name));
        let file = |rel: &str, size: u64| manifest::ManifestFile {
            root: "home".into(),
            rel: rel.into(),
            size,
            mtime_ns: 0,
            sha256: String::new(),
        };
        let own = manifest::Manifest {
            format: manifest::FORMAT,
            app: "g".into(),
            title: "Game: Test".into(),
            created: "2026-03-01T00:00:00.000Z".into(),
            mode: "manual".into(),
            files: vec![file("a.sav", 4), file("b.sav", 6)],
            writer: manifest::WRITER.into(),
            comment: "before boss".into(),
            locked: true,
            ..Default::default()
        };
        write_backup_dir(&game_dir.join("20260301T000000Z"), &own);
        let script = manifest::Manifest {
            format: manifest::FORMAT,
            app: "g".into(),
            title: "Old Script Title".into(),
            created: "2026-01-01T00:00:00.000Z".into(),
            mode: "auto".into(),
            files: vec![file("old.sav", 10)],
            writer: String::new(),
            ..Default::default()
        };
        write_backup_dir(&game_dir.join("20260101T000000Z"), &script);
        // Not a format 1 manifest, and a folder with no manifest: both ignored.
        fs::create_dir_all(game_dir.join("bad")).unwrap();
        fs::write(game_dir.join("bad/manifest.json"), r#"{"format":2}"#).unwrap();
        fs::create_dir_all(game_dir.join("empty")).unwrap();

        // Old Ludusavi backups under the sanitized title folder.
        let clean_dir = backups.join(manifest::sanitize_component(game.title.trim(), "Game"));
        fs::create_dir_all(&clean_dir).unwrap();
        fs::write(
                clean_dir.join("mapping.yaml"),
                "name: Game\nbackups:\n  - name: backup-a.zip\n    when: 2026-02-01T00:00:00Z\n    files:\n      '/home/u/a.sav': {size: 7}\n  - name: backup-a.zip\n    when: 2026-02-01T00:00:00Z\n    files:\n      '/home/u/a.sav': {size: 7}\n  - name: '.'\n    when: 2026-04-01T00:00:00Z\n    files:\n      '/home/u/b.sav': {size: 3}\n      '/home/u/c.sav': {size: 2}\n",
            )
            .unwrap();
        // A raw title folder different from the sanitized name is searched too.
        // The sample title contains `:`, which Windows cannot use in a folder
        // name, so that raw folder can only exist on Unix.
        #[cfg(not(windows))]
        let raw_dir = {
            let raw_dir = backups.join(game.title.trim());
            fs::create_dir_all(&raw_dir).unwrap();
            fs::write(
                    raw_dir.join("mapping.yaml"),
                    "name: Game\nbackups:\n  - name: backup-b.zip\n    when: 2026-02-15T00:00:00Z\n    files:\n      '/home/u/b.sav': {size: 1}\n",
                )
                .unwrap();
            raw_dir
        };

        let list = list_backups(&env, &game);
        let summary: Vec<(BackupFormat, &str, &str)> = list.iter().map(|e| (e.format, e.id.as_str(), e.when.as_str())).collect();
        #[allow(unused_mut)]
        let mut expected = vec![
            (BackupFormat::LegacyLudusavi, ".", "2026-04-01T00:00:00Z"),
            (BackupFormat::Own, "20260301T000000Z", "2026-03-01T00:00:00.000Z"),
        ];
        #[cfg(not(windows))]
        expected.push((BackupFormat::LegacyLudusavi, "backup-b.zip", "2026-02-15T00:00:00Z"));
        expected.extend([
            (BackupFormat::LegacyLudusavi, "backup-a.zip", "2026-02-01T00:00:00Z"),
            (BackupFormat::LegacyScript, "20260101T000000Z", "2026-01-01T00:00:00.000Z"),
        ]);
        assert_eq!(summary, expected);

        let own_entry = list.iter().find(|e| e.format == BackupFormat::Own).unwrap();
        assert_eq!(own_entry.mode, "manual");
        assert_eq!(own_entry.files, 2);
        assert_eq!(own_entry.bytes, 10);
        assert_eq!(own_entry.comment, "before boss");
        assert!(own_entry.locked);
        assert_eq!(own_entry.app, "g");
        assert_eq!(own_entry.title, "Game: Test");
        assert_eq!(own_entry.path, game_dir.join("20260301T000000Z"));
        assert!(!own_entry.read_only());

        let script_entry = list.iter().find(|e| e.format == BackupFormat::LegacyScript).unwrap();
        assert_eq!(script_entry.title, "Old Script Title");
        assert_eq!(script_entry.bytes, 10);
        assert_eq!(script_entry.app, "g");
        assert!(script_entry.read_only());

        let unpacked = list.iter().find(|e| e.id == ".").unwrap();
        assert_eq!(unpacked.format, BackupFormat::LegacyLudusavi);
        assert_eq!(unpacked.mode, "legacy");
        assert_eq!(unpacked.files, 2);
        assert_eq!(unpacked.bytes, 5);
        assert_eq!(unpacked.app, "g");
        assert_eq!(unpacked.title, "Game");
        assert_eq!(unpacked.path, clean_dir);
        assert_eq!(unpacked.comment, "");
        assert!(!unpacked.locked);
        assert!(unpacked.read_only());

        let zip_entry = list.iter().find(|e| e.id == "backup-a.zip").unwrap();
        assert_eq!(zip_entry.path, clean_dir.join("backup-a.zip"));
        assert_eq!(zip_entry.files, 1);
        assert_eq!(zip_entry.bytes, 7);
        #[cfg(not(windows))]
        {
            let raw_zip = list.iter().find(|e| e.id == "backup-b.zip").unwrap();
            assert_eq!(raw_zip.path, raw_dir.join("backup-b.zip"));
        }
    }

    #[test]
    fn list_backups_searches_expanded_restore_paths_and_ignores_bad_mappings() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = probe(&home);
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None };
        let primary = dir.path().join("primary");
        let extra = home.join("extra");
        set_saves_settings(
            &paths,
            &SavesSettingsPatch {
                backup_path: Some(primary.to_string_lossy().into_owned()),
                restore_paths: Some(vec!["~/extra".into(), primary.to_string_lossy().into_owned(), "  ".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        let folder = manifest::game_folder(&game.title, &game.app_name);
        let make = |root: &Path, name: &str, created: &str| {
            let m = manifest::Manifest {
                format: manifest::FORMAT,
                app: "g".into(),
                title: String::new(),
                created: created.into(),
                mode: "auto".into(),
                writer: manifest::WRITER.into(),
                ..Default::default()
            };
            write_backup_dir(&root.join(&folder).join(name), &m);
        };
        make(&primary, "a", "2026-01-01T00:00:00.000Z");
        make(&extra, "b", "2026-02-01T00:00:00.000Z");

        // A broken Ludusavi mapping next to the extra backups is skipped.
        let bad_legacy = extra.join(&game.title);
        fs::create_dir_all(&bad_legacy).unwrap();
        fs::write(bad_legacy.join("mapping.yaml"), "backups: [bad").unwrap();

        let list = list_backups(&env, &game);
        assert_eq!(list.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["b", "a"]);
        assert_eq!(list[0].title, "Game", "an empty manifest title falls back to the game's title");
        assert_eq!(list[0].path, extra.join(&folder).join("b"));
        assert_eq!(list[1].path, primary.join(&folder).join("a"));
        assert!(list.iter().all(|e| e.format == BackupFormat::Own));
    }

    #[test]
    fn list_backups_returns_empty_when_settings_are_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(paths.collection_settings(), b"{ broken").unwrap();
        let probe = probe(&home);
        let env = SavesEnv::new(&paths, &probe);
        // A name no real backup folder uses, so a fallback to the legacy
        // Ludusavi config path cannot pick up existing backups.
        let list = list_backups(
            &env,
            &SavesGame {
                app_name: "no-such-app-9f3a".into(),
                title: "No Such Game 9f3a".into(),
                runner: "sideload".into(),
                steam_app_id: None,
            },
        );
        assert!(list.is_empty());
    }
}

#[cfg(test)]
mod periodic {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use crate::saves::SavesEnv;
    use crate::saves::BACKUP_IN_FLIGHT_LOCK;
    use crate::settings_ext::{set_saves_auto_backup, set_saves_game_paths, set_saves_settings, SavesSettingsPatch};
    use heronite_data::models::SavesPath;
    use heronite_data::DataPaths;
    use heronite_launch::probe::FakeProbe;
    use heronite_saves::engine::backup::SavesGame;
    use heronite_saves::engine::periodic::{periodic_backup, PeriodicTick};

    fn setup(dir: &Path, with_save: bool) -> (DataPaths, FakeProbe) {
        let home = dir.join("home");
        fs::create_dir_all(home.join("saves")).unwrap();
        let paths = DataPaths::at(dir.join("data"));
        let probe = FakeProbe::new(&home.to_string_lossy());
        set_saves_game_paths(
            &paths,
            "sideload",
            "g",
            &[SavesPath { root: "home".into(), path: "saves".into(), extra: Default::default() }],
        )
        .unwrap();
        // Isolate from the real Ludusavi config (XDG_CONFIG_HOME may point at
        // the user's actual backups folder).
        set_saves_settings(
            &paths,
            &SavesSettingsPatch { backup_path: Some(dir.join("backups").to_string_lossy().into_owned()), ..Default::default() },
        )
        .unwrap();
        if with_save {
            fs::write(home.join("saves/slot1.sav"), b"save").unwrap();
        }
        (paths, probe)
    }

    fn game() -> SavesGame {
        SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None }
    }

    #[test]
    fn periodic_backup_returns_the_interval_and_runs_a_periodic_backup() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = setup(dir.path(), true);
        let env = SavesEnv::new(&paths, &probe);
        let game = game();

        // No interval configured: nothing is tried and the loop stops.
        let tick = periodic_backup(&env, &game, Duration::from_secs(60));
        assert_eq!(tick, PeriodicTick::default());

        set_saves_settings(&paths, &SavesSettingsPatch { interval_minutes: Some(Some(1)), ..Default::default() }).unwrap();
        let tick = periodic_backup(&env, &game, Duration::from_secs(60));
        assert_eq!(tick.next, Some(Duration::from_secs(5 * 60)), "1 minute is clamped to the 5 minute minimum");
        let result = tick.result.expect("an interval should run a backup");
        assert!(result.ran, "{result:?}");
        assert_eq!(result.files, Some(1));
        let manifest = crate::saves::manifest::read_manifest(&std::path::PathBuf::from(result.backup_path.unwrap())).unwrap();
        assert_eq!(manifest.mode, "periodic");
    }

    #[test]
    fn periodic_backup_stops_when_the_interval_or_automatic_backups_are_off() {
        let _serial = BACKUP_IN_FLIGHT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (paths, probe) = setup(dir.path(), true);
        let env = SavesEnv::new(&paths, &probe);
        let game = game();
        set_saves_settings(
            &paths,
            &SavesSettingsPatch { interval_minutes: Some(Some(10)), mode: Some("manual".into()), ..Default::default() },
        )
        .unwrap();
        let tick = periodic_backup(&env, &game, Duration::from_secs(60));
        assert_eq!(tick, PeriodicTick::default(), "manual mode without an override stops periodic backups");

        set_saves_auto_backup(&paths, "sideload", "g", true).unwrap();
        let tick = periodic_backup(&env, &game, Duration::from_secs(60));
        assert_eq!(tick.next, Some(Duration::from_secs(600)));
        assert!(tick.result.unwrap().ran);

        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("off".into()), ..Default::default() }).unwrap();
        assert_eq!(periodic_backup(&env, &game, Duration::from_secs(600)), PeriodicTick::default());

        set_saves_settings(&paths, &SavesSettingsPatch { mode: Some("auto".into()), interval_minutes: Some(None), ..Default::default() })
            .unwrap();
        assert_eq!(periodic_backup(&env, &game, Duration::from_secs(600)), PeriodicTick::default());
    }

    #[test]
    fn periodic_backup_reports_settings_errors_and_keeps_the_current_interval() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(paths.collection_settings(), b"{ broken").unwrap();
        let probe = FakeProbe::new(&dir.path().join("home").to_string_lossy());
        let env = SavesEnv::new(&paths, &probe);
        let current = Duration::from_secs(180);
        let tick = periodic_backup(&env, &game(), current);
        assert_eq!(tick.next, Some(current));
        let result = tick.result.unwrap();
        assert!(!result.ran);
        assert!(result.error.as_deref().is_some_and(|e| e.contains("settings.json")));
    }
}

#[cfg(test)]
mod roots {
    use std::fs;
    use std::path::{Path, PathBuf};

    use crate::saves::SavesEnv;
    use heronite_data::json_store;
    use heronite_data::models::{GameInfo, InstallInfo, LocalGameMeta, LocalMetaFile, SideloadLibraryFile};
    use heronite_data::DataPaths;
    use heronite_launch::probe::FakeProbe;
    use heronite_saves::engine::backup::SavesGame;
    use heronite_saves::engine::roots::{game_roots, join_path};

    #[test]
    fn legendary_install_path_comes_from_installed_json() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let install = dir.path().join("FIST");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(paths.legendary_config_dir()).unwrap();
        fs::write(
            paths.legendary_config_dir().join("installed.json"),
            serde_json::json!({
                "bf4808": {
                    "install_path": install.to_string_lossy().into_owned(),
                    "executable": "ZingangGame.exe",
                    "save_path": null
                }
            })
            .to_string(),
        )
        .unwrap();
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "bf4808".into(), title: "F.I.S.T.".into(), runner: "legendary".into(), steam_app_id: None };
        let roots = game_roots(&env, &game);
        let expected = install.to_string_lossy().into_owned();
        assert_eq!(roots.install.as_deref(), Some(expected.as_str()));
    }

    fn fake_probe(home: &Path) -> FakeProbe {
        FakeProbe::new(&home.to_string_lossy())
    }

    fn data(dir: &tempfile::TempDir) -> (DataPaths, PathBuf) {
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        (DataPaths::at(dir.path().join("data")), home)
    }

    fn game(app_name: &str, runner: &str) -> SavesGame {
        SavesGame { app_name: app_name.into(), title: "Game".into(), runner: runner.into(), steam_app_id: None }
    }

    #[test]
    fn game_roots_reads_local_meta_for_install_features_and_steam_id() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let home_str = home.to_string_lossy().into_owned();
        let mut meta = LocalMetaFile::default();
        meta.games.insert(
            "g".into(),
            LocalGameMeta {
                app_name: "g".into(),
                runner: "sideload".into(),
                steam_app_id: Some(" 123 ".into()),
                windows_install_directory: Some("~/win/Game".into()),
                windows_executable: Some("~/win/Game/game.exe".into()),
                ..Default::default()
            },
        );
        json_store::write(&paths.local_meta(), &meta).unwrap();
        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);
        let roots = game_roots(&env, &game("g", "sideload"));
        assert_eq!(roots.home, home_str);
        assert_eq!(roots.steam_app_id.as_deref(), Some("123"));
        assert_eq!(roots.install.as_deref(), Some(format!("{home_str}/win/Game").as_str()));
        assert_eq!(roots.prefix, None);
        assert_eq!(roots.userdata, None);
        assert!(!roots.dedicated_prefix);
        assert!(roots.windows_game, "a Windows install folder makes it a Windows game");
    }

    #[test]
    fn game_roots_install_comes_from_sideload_library_entries() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let home_str = home.to_string_lossy().into_owned();
        let write_lib = |install: InstallInfo, folder_name: Option<&str>, runner: &str| {
            let lib = SideloadLibraryFile {
                games: vec![GameInfo {
                    runner: runner.into(),
                    app_name: "sg".into(),
                    title: "SG".into(),
                    folder_name: folder_name.map(str::to_string),
                    install,
                    ..Default::default()
                }],
                ..Default::default()
            };
            json_store::write(&paths.sideload_library(), &lib).unwrap();
        };
        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);

        write_lib(
            InstallInfo {
                install_path: Some("~/games/SG".into()),
                platform: Some("windows".into()),
                executable: Some("~/ignored/x.exe".into()),
                ..Default::default()
            },
            None,
            "sideload",
        );
        let roots = game_roots(&env, &game("sg", "sideload"));
        assert_eq!(roots.install.as_deref(), Some(format!("{home_str}/games/SG").as_str()));
        assert!(roots.windows_game);
        assert_eq!(roots.prefix, None);

        write_lib(InstallInfo::default(), Some("~/games/Folder"), "sideload");
        let roots = game_roots(&env, &game("sg", "sideload"));
        assert_eq!(roots.install.as_deref(), Some(format!("{home_str}/games/Folder").as_str()));
        assert!(!roots.windows_game);

        write_lib(InstallInfo { executable: Some("~/games/Bin/run.exe".into()), ..Default::default() }, None, "sideload");
        let roots = game_roots(&env, &game("sg", "sideload"));
        assert_eq!(roots.install.as_deref(), Some(format!("{home_str}/games/Bin").as_str()));
        assert!(roots.windows_game, "a .exe executable marks it as a Windows game");

        write_lib(InstallInfo { install_path: Some("~/games/SG".into()), ..Default::default() }, None, "steam");
        let roots = game_roots(&env, &game("sg", "sideload"));
        assert_eq!(roots.install, None, "a library entry of another runner is ignored");
        assert!(!roots.windows_game);
    }

    #[test]
    fn game_roots_prefix_and_dedicated_flag_follow_the_game_config() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let home_str = home.to_string_lossy().into_owned();
        let game = game("g", "sideload");
        let set_prefix = |prefix: &str| {
            json_store::write(&paths.game_config("g"), &serde_json::json!({ "g": { "winePrefix": prefix } })).unwrap();
        };

        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);
        let roots = game_roots(&env, &game);
        assert_eq!(roots.prefix, None, "no drive_c anywhere means no prefix");
        assert!(!roots.dedicated_prefix);
        assert!(!roots.windows_game);

        set_prefix("~/wine/custom");
        let custom = format!("{home_str}/wine/custom");
        let probe = fake_probe(&home).with_path(&join_path(&custom, "drive_c"));
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.prefix.as_deref(), Some(custom.as_str()));
        assert!(roots.dedicated_prefix);
        assert!(roots.windows_game);

        set_prefix("~/wine/nested");
        let nested = format!("{home_str}/wine/nested");
        let nested_pfx = join_path(&nested, "pfx");
        let probe = fake_probe(&home).with_path(&join_path(&nested_pfx, "drive_c"));
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.prefix.as_deref(), Some(nested_pfx.as_str()));
        assert!(roots.dedicated_prefix);

        let shared = heronite_data::game_config::shared_wine_prefix(&home_str);
        set_prefix(&shared);
        let probe = fake_probe(&home).with_path(&join_path(&shared, "drive_c"));
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.prefix.as_deref(), Some(shared.as_str()));
        assert!(!roots.dedicated_prefix, "the shared prefix is not dedicated to one game");

        fs::remove_file(paths.game_config("g")).unwrap();
        let default = format!("{}/Games/Heronite/Prefixes/default", home_str);
        let probe = fake_probe(&home).with_path(&join_path(&default, "drive_c"));
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.prefix.as_deref(), Some(default.as_str()));
        assert!(!roots.dedicated_prefix, "the default shared prefix is not dedicated");
    }

    #[test]
    fn game_roots_steam_app_finds_install_userdata_and_dedicated_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let steam = home.join(".steam/steam");
        fs::create_dir_all(steam.join("config")).unwrap();
        fs::create_dir_all(steam.join("steamapps/common/MyGame")).unwrap();
        fs::create_dir_all(steam.join("steamapps/compatdata/1234/pfx/drive_c")).unwrap();
        fs::create_dir_all(steam.join("userdata/111/1234")).unwrap();
        fs::write(
                steam.join("steamapps/appmanifest_1234.acf"),
                "\"AppState\"\n{\n\t\"appid\"\t\t\"1234\"\n\t\"name\"\t\t\"My Game\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"installdir\"\t\t\"MyGame\"\n}\n",
            )
            .unwrap();
        let home_str = home.to_string_lossy().into_owned();
        let probe = fake_probe(&home).with_steam_roots(vec![steam.clone()]).with_path(&steam.join("config").to_string_lossy());
        let mut game = game("g", "steam");
        game.steam_app_id = Some("1234".into());
        let roots = game_roots(&SavesEnv::new(&paths, &probe), &game);
        assert_eq!(roots.steam_app_id.as_deref(), Some("1234"));
        let install_dir = steam.join("steamapps").join("common").join("MyGame");
        assert_eq!(roots.install.as_deref(), Some(install_dir.to_string_lossy().as_ref()));
        assert_eq!(roots.userdata.as_deref(), Some(steam.join("userdata").to_string_lossy().as_ref()));
        let pfx = steam.join("steamapps").join("compatdata").join("1234").join("pfx");
        assert_eq!(roots.prefix.as_deref(), Some(pfx.to_string_lossy().as_ref()));
        assert!(roots.dedicated_prefix, "Steam's compatdata prefix belongs to this game");
        assert!(roots.windows_game);
        assert_eq!(roots.home, home_str);
    }

    #[test]
    fn game_roots_steam_app_id_prefers_the_game_then_meta_and_needs_digits() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let mut meta = LocalMetaFile::default();
        meta.games.insert(
            "g".into(),
            LocalGameMeta { app_name: "g".into(), runner: "sideload".into(), steam_app_id: Some(" 42 ".into()), ..Default::default() },
        );
        json_store::write(&paths.local_meta(), &meta).unwrap();
        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);

        let roots = game_roots(&env, &game("g", "sideload"));
        assert_eq!(roots.steam_app_id.as_deref(), Some("42"));
        assert_eq!(roots.install, None);
        assert_eq!(roots.userdata, None);
        assert_eq!(roots.prefix, None);
        assert!(!roots.windows_game);

        let mut override_game = game("g", "sideload");
        override_game.steam_app_id = Some(" 99 ".into());
        let roots = game_roots(&env, &override_game);
        assert_eq!(roots.steam_app_id.as_deref(), Some("99"), "the game's own id wins over meta");

        let mut garbage = game("g", "sideload");
        garbage.steam_app_id = Some("not-a-number".into());
        let roots = game_roots(&env, &garbage);
        assert_eq!(roots.steam_app_id.as_deref(), Some("not-a-number"));
        assert_eq!(roots.install, None, "a non-numeric id cannot name a Steam folder");
        assert_eq!(roots.userdata, None);
        assert_eq!(roots.prefix, None);
        assert!(!roots.windows_game);
    }

    #[test]
    fn legendary_install_path_needs_the_runner_and_an_absolute_path() {
        let dir = tempfile::tempdir().unwrap();
        let (paths, home) = data(&dir);
        let install = dir.path().join("FIST");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(paths.legendary_config_dir()).unwrap();
        fs::write(
            paths.legendary_config_dir().join("installed.json"),
            serde_json::json!({
                "bf4808": { "install_path": install.to_string_lossy().into_owned(), "executable": "g.exe", "save_path": null },
                "rel1": { "install_path": "relative/dir", "executable": "g.exe", "save_path": null }
            })
            .to_string(),
        )
        .unwrap();
        let probe = fake_probe(&home);
        let env = SavesEnv::new(&paths, &probe);

        let roots = game_roots(&env, &game("bf4808", "sideload"));
        assert_eq!(roots.install, None, "legendary's installed.json only applies to legendary games");
        assert!(!roots.windows_game);

        let roots = game_roots(&env, &game("rel1", "legendary"));
        assert_eq!(roots.install, None, "a relative install path is ignored");

        let roots = game_roots(&env, &game("bf4808", "legendary"));
        assert_eq!(roots.install.as_deref(), Some(install.to_string_lossy().as_ref()));
    }
}

#[cfg(test)]
mod scan {
    use std::fs;

    use crate::saves::SavesEnv;
    use heronite_saves::config::SavesSettings;
    use heronite_saves::engine::backup::SavesGame;
    use heronite_saves::engine::roots::GameRoots;
    use heronite_saves::engine::scan::{scan_game, SaveSource};

    #[test]
    fn engine_verified_learned_location_is_scanned_after_one_session() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let install = dir.path().join("install");
        let user = prefix.join("drive_c/users/steamuser");
        let game_dir = user.join("AppData/Local/ZingangGame");
        fs::create_dir_all(game_dir.join("Saved/SaveGames")).unwrap();
        fs::write(game_dir.join("Saved/SaveGames/a.sav"), b"save").unwrap();
        fs::create_dir_all(game_dir.join("Other")).unwrap();
        fs::write(game_dir.join("Other/b.sav"), b"save").unwrap();
        fs::create_dir_all(install.join("Engine/Binaries")).unwrap();
        fs::create_dir_all(install.join("ZingangGame/Content")).unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: true,
        };
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        let paths = heronite_data::DataPaths::at(data.clone());
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "bf4808".into(), title: "F.I.S.T.".into(), runner: "legendary".into(), steam_app_id: None };
        let cfg: SavesSettings = serde_json::from_value(serde_json::json!({
            "learned": {
                "legendary:bf4808": [{
                    "root": "prefix",
                    "path": "drive_c/users/steamuser/AppData/Local/ZingangGame",
                    "sessions": 1
                }]
            }
        }))
        .unwrap();
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        let b = files
            .iter()
            .find(|f| f.rel == "drive_c/users/steamuser/AppData/Local/ZingangGame/Other/b.sav")
            .unwrap_or_else(|| panic!("learned location verified by the Unreal fingerprint should be scanned: {rels:?}"));
        assert_eq!(b.source, SaveSource::EngineFeature);
    }

    #[test]
    fn learned_unreal_saved_root_does_not_collect_config() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let install = dir.path().join("install");
        let user = prefix.join("drive_c/users/steamuser");
        let game_dir = user.join("AppData/Local/SB");
        fs::create_dir_all(game_dir.join("Saved/Config/WindowsNoEditor")).unwrap();
        fs::create_dir_all(game_dir.join("Saved/SaveGames")).unwrap();
        fs::write(game_dir.join("Saved/Config/WindowsNoEditor/Engine.ini"), b"cfg").unwrap();
        fs::write(game_dir.join("Saved/SaveGames/a.sav"), b"save").unwrap();
        fs::create_dir_all(install.join("Engine/Binaries")).unwrap();
        fs::create_dir_all(install.join("SB/Content")).unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: true,
        };
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        let paths = heronite_data::DataPaths::at(data);
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "Stellar Blade".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg: SavesSettings = serde_json::from_value(serde_json::json!({
            "learned": {
                "sideload:g": [{
                    "root": "prefix",
                    "path": "drive_c/users/steamuser/AppData/Local/SB/Saved",
                    "sessions": 1,
                    "verified": true
                }]
            }
        }))
        .unwrap();
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.iter().any(|r| r.ends_with("SB/Saved/SaveGames/a.sav")), "{rels:?}");
        assert!(!rels.iter().any(|r| r.contains("/Config/")), "{rels:?}");
    }

    #[test]
    fn stale_parent_and_child_learned_entries_both_scan_until_the_next_learning_trims() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(install.join("GameData/slotdata")).unwrap();
        fs::write(install.join("GameData/slotdata/slot1.sav"), b"save").unwrap();
        fs::create_dir_all(install.join("GameData/other")).unwrap();
        fs::write(install.join("GameData/other/other.bin"), b"data").unwrap();
        let data = dir.path().join("data");
        let paths = heronite_data::DataPaths::at(data);
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(
            paths.collection_settings(),
            serde_json::json!({
                "saves": {
                    "learned": {
                        "sideload:deadcell": [
                            { "root": "install", "path": "GameData", "sessions": 2 },
                            { "root": "install", "path": "GameData/slotdata", "sessions": 2 }
                        ]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let roots = GameRoots {
            prefix: None,
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: false,
        };
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "deadcell".into(), title: "Dead Cells".into(), runner: "sideload".into(), steam_app_id: None };

        // Saved settings written before the fix still hold both entries, and
        // scanning alone does not trim the parent.
        let cfg = heronite_data::settings::load(&paths).unwrap().saves;
        assert_eq!(cfg.learned_for("sideload", "deadcell").len(), 2);
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.contains(&"GameData/slotdata/slot1.sav"), "{rels:?}");
        assert!(rels.contains(&"GameData/other/other.bin"), "stale parent still scans its files: {rels:?}");

        // Learning the child again trims the stale parent.
        crate::settings_ext::record_learned_saves(
            &paths,
            "sideload",
            "deadcell",
            &[crate::settings_ext::LearnedObservation {
                root: "install".into(),
                path: "GameData/slotdata".into(),
                verified: false,
                at: Some("2026-12-21T05:45:15.880Z".into()),
            }],
        )
        .unwrap();
        let cfg = heronite_data::settings::load(&paths).unwrap().saves;
        let learned: Vec<&str> = cfg.learned_for("sideload", "deadcell").iter().map(|e| e.path.as_str()).collect();
        assert_eq!(learned, vec!["GameData/slotdata"]);
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.contains(&"GameData/slotdata/slot1.sav"), "{rels:?}");
        assert!(!rels.contains(&"GameData/other/other.bin"), "trimmed parent must not be scanned: {rels:?}");
    }

    #[test]
    fn settings_only_save_folder_and_wine_system_noise_are_not_saves() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        let prefix = dir.path().join("prefix");
        let save_dir = install.join("game/save");
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(save_dir.join("dc_options.json"), b"{}").unwrap();
        let inetcookies = prefix.join("drive_c/users/steamuser/AppData/Local/Microsoft/Windows/INetCookies");
        fs::create_dir_all(&inetcookies).unwrap();
        fs::write(inetcookies.join("index.dat"), b"cookies").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let env = SavesEnv::new(&paths, &heronite_launch::SystemProbe);
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: true,
            windows_game: true,
        };
        let game = SavesGame { app_name: "deadcell".into(), title: "Dead Cell".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg: SavesSettings = serde_json::from_value(serde_json::json!({
            "learned": {
                "sideload:deadcell": [{ "root": "install", "path": "game/save", "sessions": 2 }]
            }
        }))
        .unwrap();

        // Opening the game recreates only its options file: nothing to back up.
        assert!(scan_game(&env, &game, &roots, &cfg).is_empty());

        fs::write(save_dir.join("user_0.dat"), b"save").unwrap();
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, vec!["game/save/user_0.dat"]);
    }

    #[test]
    fn public_and_programdata_scan_only_when_the_prefix_belongs_to_the_game_or_was_learned() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let public = prefix.join("drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save");
        fs::create_dir_all(&public).unwrap();
        fs::write(public.join("data00-1.bin"), b"save").unwrap();
        let program_data = prefix.join("drive_c/ProgramData/MyGame");
        fs::create_dir_all(&program_data).unwrap();
        fs::write(program_data.join("slot.sav"), b"save").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let env = SavesEnv::new(&paths, &heronite_launch::SystemProbe);
        let game = SavesGame { app_name: "re2".into(), title: "Resident Evil 2".into(), runner: "sideload".into(), steam_app_id: None };
        let make = |dedicated_prefix| GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: None,
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix,
            windows_game: true,
        };
        let cfg = SavesSettings::default();
        let dedicated = scan_game(&env, &game, &make(true), &cfg);
        let rels: Vec<&str> = dedicated.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.contains(&"drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save/data00-1.bin"), "{rels:?}");
        assert!(rels.contains(&"drive_c/ProgramData/MyGame/slot.sav"), "{rels:?}");

        let shared = make(false);
        assert!(scan_game(&env, &game, &shared, &cfg).is_empty(), "a shared prefix has no static attribution for Public/ProgramData");

        let learned: SavesSettings = serde_json::from_value(serde_json::json!({
            "learned": {
                "sideload:re2": [{
                    "root": "prefix",
                    "path": "drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save",
                    "sessions": 2
                }]
            }
        }))
        .unwrap();
        let files = scan_game(&env, &game, &shared, &learned);
        let found = files
            .iter()
            .find(|f| f.rel.ends_with("win64_save/data00-1.bin"))
            .unwrap_or_else(|| panic!("learned Public location should scan in a shared prefix: {files:?}"));
        assert_eq!(found.source, SaveSource::Learned);
    }
}

#[cfg(test)]
mod snapshot {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use crate::saves::snapshot::{capture, changed_paths, finish_session_after, learn_observations};
    use crate::saves::watch::SessionWatcher;
    use crate::saves::SavesEnv;
    use heronite_saves::config::SavesSettings;
    use heronite_saves::engine::backup::SavesGame;
    use heronite_saves::engine::features::EngineFeatures;
    use heronite_saves::engine::roots::{self, GameRoots};

    fn roots(dir: &Path) -> GameRoots {
        GameRoots {
            prefix: Some(dir.join("prefix").to_string_lossy().into_owned()),
            install: Some(dir.join("install").to_string_lossy().into_owned()),
            userdata: Some(dir.join("userdata").to_string_lossy().into_owned()),
            home: dir.join("home").to_string_lossy().into_owned(),
            steam_app_id: Some("123".into()),
            dedicated_prefix: true,
            windows_game: true,
        }
    }

    #[test]
    fn snapshot_diff_finds_new_and_changed_files() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let save = dir.path().join("prefix/drive_c/users/steamuser/Documents/MyGame");
        fs::create_dir_all(&save).unwrap();
        fs::write(save.join("slot1.sav"), b"one").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game =
            SavesGame { app_name: "mygame".into(), title: "My Game".into(), runner: "steam".into(), steam_app_id: Some("123".into()) };
        let cfg = SavesSettings::default();
        let before = capture(&env, &game, &r, &cfg);
        fs::write(save.join("slot2.sav"), b"two").unwrap();
        let after = capture(&env, &game, &r, &cfg);
        let changed = changed_paths(&before, &after);
        assert_eq!(changed.len(), 1);
        assert!(changed[0].ends_with("slot2.sav"));
    }

    #[test]
    fn learns_a_public_codex_save_folder_in_a_dedicated_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let save = dir.path().join("prefix/drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save");
        fs::create_dir_all(&save).unwrap();
        let file = save.join("data00-1.bin");
        fs::write(&file, b"old").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "re2".into(), title: "Resident Evil 2".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg = SavesSettings::default();
        let before = capture(&env, &game, &r, &cfg);
        assert!(before.files.keys().any(|p| p.ends_with("win64_save/data00-1.bin")), "Public is observed in a dedicated prefix");
        assert!(before.files[&file].hash.is_some(), "small files are hashed");
        fs::write(&file, b"new save data").unwrap();
        let after = capture(&env, &game, &r, &cfg);
        let changed = changed_paths(&before, &after);
        assert_eq!(changed, vec![file]);
        let obs = learn_observations(&changed, &r, &EngineFeatures::default());
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].root, "prefix");
        assert_eq!(obs[0].path, "drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save");
    }

    #[test]
    fn shared_prefix_observes_the_whole_drive_c_while_a_dedicated_prefix_only_observes_its_roots() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prefix/drive_c/Games/Other/save.dat");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"one").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg = SavesSettings::default();

        let shared = GameRoots { dedicated_prefix: false, ..roots(dir.path()) };
        let before = capture(&env, &game, &shared, &cfg);
        assert!(before.files.contains_key(&file));
        fs::write(&file, b"two").unwrap();
        let after = capture(&env, &game, &shared, &cfg);
        assert_eq!(changed_paths(&before, &after), vec![file.clone()]);

        let dedicated = GameRoots { dedicated_prefix: true, ..roots(dir.path()) };
        assert!(!capture(&env, &game, &dedicated, &cfg).files.contains_key(&file));
    }

    #[test]
    fn shared_prefix_observes_public_and_programdata_but_skips_windows_system_trees() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let public = prefix.join("drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save");
        let program_data = prefix.join("drive_c/ProgramData/MyGame");
        let windows = prefix.join("drive_c/windows/System32");
        let program_files = prefix.join("drive_c/Program Files/Game");
        for save_dir in [&public, &program_data, &windows, &program_files] {
            fs::create_dir_all(save_dir).unwrap();
        }
        fs::write(public.join("data00-1.bin"), b"save").unwrap();
        fs::write(program_data.join("slot.sav"), b"save").unwrap();
        fs::write(windows.join("kernel32.dll"), b"system").unwrap();
        fs::write(program_files.join("engine.dll"), b"install").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "re2".into(), title: "Resident Evil 2".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg = SavesSettings::default();
        let shared = GameRoots { dedicated_prefix: false, ..roots(dir.path()) };
        let snap = capture(&env, &game, &shared, &cfg);
        assert!(snap.files.contains_key(&public.join("data00-1.bin")));
        assert!(snap.files.contains_key(&program_data.join("slot.sav")));
        assert!(!snap.files.contains_key(&windows.join("kernel32.dll")), "Windows system trees are skipped");
        assert!(!snap.files.contains_key(&program_files.join("engine.dll")), "Program Files is covered by the install root");
    }

    #[test]
    fn post_session_grace_learns_a_write_that_lands_after_the_game_exits() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let save_dir = prefix.join("drive_c/users/steamuser/Documents/MyGame");
        fs::create_dir_all(&save_dir).unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        heronite_data::json_store::write(&paths.game_config("g"), &serde_json::json!({ "g": { "winePrefix": prefix.to_string_lossy() } }))
            .unwrap();
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "My Game".into(), runner: "sideload".into(), steam_app_id: None };
        let game_roots = roots::game_roots(&env, &game);
        let cfg = SavesSettings::default();
        let before = capture(&env, &game, &game_roots, &cfg);
        let watcher = SessionWatcher::start_for_roots(&game_roots);
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            fs::write(save_dir.join("slot.sav"), b"late save").unwrap();
        });
        let learned = finish_session_after(&env, &game, Some(before), watcher, Duration::from_millis(200));
        writer.join().unwrap();
        assert_eq!(learned, 1);
        let settings = heronite_data::settings::load(&paths).unwrap().saves;
        let paths_learned: Vec<&str> = settings.learned_for("sideload", "g").iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths_learned, vec!["drive_c/users/steamuser/Documents/MyGame"]);
    }
}

#[cfg(test)]
mod restore {
    use std::fs;
    use std::path::Path;

    use crate::saves::SavesEnv;
    use heronite_data::DataPaths;
    use heronite_saves::engine::backup::SavesGame;
    use heronite_saves::engine::list::{BackupEntry, BackupFormat};
    use heronite_saves::engine::restore::plan_restore;

    fn entry(format: BackupFormat, id: &str, path: &Path) -> BackupEntry {
        BackupEntry {
            format,
            id: id.into(),
            path: path.to_path_buf(),
            when: "2026-01-01T00:00:00Z".into(),
            mode: "manual".into(),
            files: 0,
            bytes: 0,
            comment: String::new(),
            locked: false,
            app: "g".into(),
            title: "Game".into(),
        }
    }

    #[test]
    fn plan_restore_reports_a_missing_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "Game".into(), runner: "sideload".into(), steam_app_id: None };
        let backup = dir.path().join("empty backup");
        fs::create_dir_all(&backup).unwrap();
        let err = plan_restore(&env, &game, &entry(BackupFormat::Own, "b1", &backup)).unwrap_err();
        assert!(err.contains("manifest"), "{err}");
    }
}

#[cfg(test)]
mod manage {
    use std::fs;
    use std::path::{Path, PathBuf};

    use crate::saves::manage::{delete_backup, set_locked, set_name};
    use heronite_i18n::tr;
    use heronite_saves::engine::list::{BackupEntry, BackupFormat};
    use heronite_saves::engine::manifest;

    fn entry(format: BackupFormat, path: &Path) -> BackupEntry {
        BackupEntry {
            format,
            id: "id".into(),
            path: path.to_path_buf(),
            when: String::new(),
            mode: "manual".into(),
            files: 0,
            bytes: 0,
            comment: String::new(),
            locked: false,
            app: "g".into(),
            title: "Game".into(),
        }
    }

    fn own_manifest() -> manifest::Manifest {
        manifest::Manifest {
            format: manifest::FORMAT,
            app: "g".into(),
            title: "Game".into(),
            created: "2026-01-01T00:00:00.000Z".into(),
            mode: "manual".into(),
            writer: manifest::WRITER.into(),
            ..Default::default()
        }
    }

    fn own_dir(dir: &Path) -> (PathBuf, BackupEntry) {
        let path = dir.join("backup");
        fs::create_dir_all(&path).unwrap();
        manifest::write_manifest(&path, &own_manifest()).unwrap();
        (path.clone(), entry(BackupFormat::Own, &path))
    }

    #[test]
    fn set_name_and_lock_edit_an_own_manifest_and_keep_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let (path, e) = own_dir(dir.path());

        set_name(&e, "  before boss  ").unwrap();
        let stored = manifest::read_manifest(&path).unwrap();
        assert_eq!(stored.comment, "before boss");
        assert_eq!(stored.created, "2026-01-01T00:00:00.000Z");
        assert_eq!(stored.writer, manifest::WRITER);
        assert!(stored.is_own());

        set_locked(&e, true).unwrap();
        assert!(manifest::read_manifest(&path).unwrap().locked);
        set_locked(&e, false).unwrap();
        let stored = manifest::read_manifest(&path).unwrap();
        assert!(!stored.locked);
        assert_eq!(stored.comment, "before boss", "locking keeps the name");

        set_name(&e, "   ").unwrap();
        let stored = manifest::read_manifest(&path).unwrap();
        assert_eq!(stored.comment, "");
        assert!(!stored.locked);
    }

    #[test]
    fn old_backups_are_read_only_for_every_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy");
        fs::create_dir_all(&path).unwrap();
        let expected = tr!("Old backups are read-only.");

        for format in [BackupFormat::LegacyScript, BackupFormat::LegacyLudusavi] {
            let e = entry(format, &path);
            assert_eq!(set_name(&e, "x").unwrap_err(), expected);
            assert_eq!(set_locked(&e, true).unwrap_err(), expected);
            assert_eq!(delete_backup(&e).unwrap_err(), expected);
        }
        assert!(path.is_dir(), "a read-only backup is never deleted");
    }

    #[test]
    fn own_backups_with_missing_unreadable_or_foreign_manifests_fail_to_edit() {
        let dir = tempfile::tempdir().unwrap();
        let expected = tr!("The backup's manifest is missing or unreadable.");

        let missing = dir.path().join("missing");
        fs::create_dir_all(&missing).unwrap();
        let e = entry(BackupFormat::Own, &missing);
        assert_eq!(set_name(&e, "x").unwrap_err(), expected);
        assert_eq!(set_locked(&e, true).unwrap_err(), expected);

        let foreign = dir.path().join("foreign");
        fs::create_dir_all(&foreign).unwrap();
        let legacy = manifest::Manifest { format: manifest::FORMAT, mode: "manual".into(), writer: String::new(), ..Default::default() };
        manifest::write_manifest(&foreign, &legacy).unwrap();
        let e = entry(BackupFormat::Own, &foreign);
        assert_eq!(set_name(&e, "x").unwrap_err(), expected);
        assert_eq!(set_locked(&e, true).unwrap_err(), expected);

        let broken = dir.path().join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join(manifest::MANIFEST_NAME), b"{ not json").unwrap();
        let e = entry(BackupFormat::Own, &broken);
        assert_eq!(set_name(&e, "x").unwrap_err(), expected);
        assert_eq!(set_locked(&e, true).unwrap_err(), expected);
    }

    #[test]
    fn delete_backup_removes_the_own_folder_and_tolerates_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let (path, e) = own_dir(dir.path());
        fs::create_dir_all(path.join("home/saves")).unwrap();
        fs::write(path.join("home/saves/slot.sav"), b"save").unwrap();

        delete_backup(&e).unwrap();
        assert!(!path.exists());
        delete_backup(&e).unwrap();
    }
}
