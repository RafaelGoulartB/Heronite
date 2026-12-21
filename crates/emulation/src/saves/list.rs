//! Listing the backups of a game: this engine's folders, the old helper
//! script's `format: 1` folders and old Ludusavi `mapping.yaml` backups,
//! all read-only for the old formats.

use std::fs;
use std::path::PathBuf;

use heronite_data::settings;

use super::backup::SavesGame;
use super::legacy;
use super::manifest;
use super::roots;
use super::SavesEnv;

/// Which engine wrote a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupFormat {
    /// This engine (`manifest.json` with `writer: "heronite-saves"`).
    Own,
    /// The old helper script (`format: 1` without `writer`).
    LegacyScript,
    /// Old Ludusavi (`mapping.yaml` + zip / drive folders).
    LegacyLudusavi,
}

/// One backup of a game, as listed in the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupEntry {
    pub format: BackupFormat,
    /// Folder name, zip name, or `.` for an unpacked Ludusavi backup.
    pub id: String,
    /// Backup folder (own / legacy script) or zip / game folder (Ludusavi).
    pub path: PathBuf,
    /// ISO date-time of the backup.
    pub when: String,
    /// `auto` | `periodic` | `manual` | `pre-restore` | `legacy`.
    pub mode: String,
    pub files: usize,
    pub bytes: u64,
    pub comment: String,
    pub locked: bool,
    pub app: String,
    pub title: String,
}

impl BackupEntry {
    /// Old formats are never changed, renamed, deleted or pruned.
    pub fn read_only(&self) -> bool {
        self.format != BackupFormat::Own
    }
}

fn legacy_dir_names(title: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let raw = title.trim();
    if !raw.is_empty() {
        out.push(raw.to_owned());
    }
    let clean = manifest::sanitize_component(raw, "Game");
    if !out.iter().any(|n| n == &clean) {
        out.push(clean);
    }
    out
}

/// Every backup of `game` in the backup folder and the extra restore
/// folders, newest first.
pub fn list_backups(env: &SavesEnv, game: &SavesGame) -> Vec<BackupEntry> {
    let cfg = settings::load(env.paths).map(|s| s.saves).unwrap_or_default();
    let home = env.probe.home();
    let mut search_roots: Vec<PathBuf> = vec![roots::backup_root(env.paths, &cfg, &home)];
    for p in &cfg.restore_paths {
        if let Some(expanded) = roots::expand_home(p, &home) {
            let pb = PathBuf::from(expanded);
            if !search_roots.iter().any(|r| roots::paths_same(r, &pb)) {
                search_roots.push(pb);
            }
        }
    }
    let app_folder = manifest::game_folder(&game.title, &game.app_name);
    let legacy_names = legacy_dir_names(&game.title);
    let mut out: Vec<BackupEntry> = Vec::new();
    for root in &search_roots {
        let game_dir = root.join(&app_folder);
        if let Ok(entries) = fs::read_dir(&game_dir) {
            for e in entries.filter_map(Result::ok) {
                if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let dir = e.path();
                let Some(m) = manifest::read_manifest(&dir) else { continue };
                if !m.is_valid() {
                    continue;
                }
                let format = if m.is_own() { BackupFormat::Own } else { BackupFormat::LegacyScript };
                if out.iter().any(|x| x.format == format && x.path == dir) {
                    continue;
                }
                out.push(BackupEntry {
                    format,
                    id: e.file_name().to_string_lossy().into_owned(),
                    path: dir,
                    when: m.created.clone(),
                    mode: m.mode.clone(),
                    files: m.files.len(),
                    bytes: m.total_bytes(),
                    comment: m.comment.clone(),
                    locked: m.locked,
                    app: m.app.clone(),
                    title: if m.title.is_empty() { game.title.clone() } else { m.title.clone() },
                });
            }
        }
        for name in &legacy_names {
            let dir = root.join(name);
            if !dir.join("mapping.yaml").is_file() {
                continue;
            }
            let Ok(backups) = legacy::read_mapping(&dir) else { continue };
            for b in backups {
                let path = legacy::backup_path(&b);
                if out.iter().any(|x| x.format == BackupFormat::LegacyLudusavi && x.path == path) {
                    continue;
                }
                out.push(BackupEntry {
                    format: BackupFormat::LegacyLudusavi,
                    id: b.name.clone(),
                    path,
                    when: b.when.clone(),
                    mode: "legacy".into(),
                    files: b.files.len(),
                    bytes: b.files.iter().map(|f| f.size).sum(),
                    comment: String::new(),
                    locked: false,
                    app: game.app_name.clone(),
                    title: if b.game_name.is_empty() { game.title.clone() } else { b.game_name.clone() },
                });
            }
        }
    }
    out.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| b.id.cmp(&a.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use heronite_data::DataPaths;
    use heronite_launch::probe::FakeProbe;

    use crate::settings_ext::{set_saves_settings, SavesSettingsPatch};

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
