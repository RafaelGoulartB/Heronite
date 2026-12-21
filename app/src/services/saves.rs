//! The saves of the Collection: which library games have save backups or
//! save files on this PC (or in the account), and the backups no library
//! game owns ("orphans"), for the "Saved only" filter.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use heronite_data::models::{LocalMetaFile, SavesMode, SavesSettings};
use heronite_data::{json_store, settings, AppPaths, DataPaths};
use heronite_emulation::saves::{legacy, list_backups, manifest, roots, scan_game, SavesEnv, SavesGame};
use heronite_launch::{Probe, SystemProbe};

/// A library game, as the saves scan sees it.
#[derive(Clone)]
pub struct GameRef {
    pub key: String,
    pub app_name: String,
    pub title: String,
    pub runner: String,
}

/// A backup no library game owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrphanSave {
    /// `save:<hex>` card key.
    pub key: String,
    pub title: String,
    pub app: String,
    /// ISO date-time of its newest backup.
    pub when: String,
    pub count: usize,
}

/// What the Collection knows about saves (`ui_state.json` not involved).
#[derive(Clone, Default)]
pub struct SaveIndex {
    /// Keys of the library games with a backup, cloud save, or save files.
    pub games: HashSet<String>,
    /// Oldest first is not needed: sorted by title.
    pub orphans: Vec<OrphanSave>,
    /// A scan is running.
    pub loading: bool,
    /// Bumped per request: an older result is dropped.
    pub generation: u64,
}

impl SaveIndex {
    pub fn orphan(&self, key: &str) -> Option<&OrphanSave> {
        self.orphans.iter().find(|o| o.key == key)
    }
}

fn orphan_key(app: &str, title: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    app.hash(&mut h);
    title.hash(&mut h);
    format!("save:{:016x}", h.finish())
}

fn push_orphan(by_key: &mut HashMap<String, OrphanSave>, title: &str, app: &str, when: &str, count: usize) {
    let key = orphan_key(app, title);
    let entry = by_key.entry(key.clone()).or_insert_with(|| OrphanSave {
        key,
        title: title.to_string(),
        app: app.to_string(),
        when: when.to_string(),
        count: 0,
    });
    entry.count += count;
    if when > entry.when.as_str() {
        entry.when = when.to_string();
    }
}

/// How long a deep scan result of one game is reused (its settings and
/// metadata fingerprint must match too).
const SCAN_CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct ScanCacheEntry {
    fingerprint: u64,
    at: Instant,
    saved: bool,
}

static SCAN_CACHE: OnceLock<Mutex<HashMap<String, ScanCacheEntry>>> = OnceLock::new();

fn scan_fingerprint(paths: &DataPaths, cfg: &SavesSettings, g: &GameRef, sg: &SavesGame) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    g.key.hash(&mut h);
    g.title.hash(&mut h);
    g.runner.hash(&mut h);
    g.app_name.hash(&mut h);
    sg.steam_app_id.hash(&mut h);
    if let Some(ps) = cfg.game_paths_for(&g.runner, &g.app_name) {
        for p in &ps.paths {
            p.root.hash(&mut h);
            p.path.hash(&mut h);
        }
    }
    for l in cfg.learned_for(&g.runner, &g.app_name) {
        l.root.hash(&mut h);
        l.path.hash(&mut h);
        l.sessions.hash(&mut h);
        l.verified.hash(&mut h);
    }
    for file in [
        paths.collection_settings(),
        paths.local_meta(),
        paths.legendary_config_dir().join("installed.json"),
        paths.game_config(&g.app_name),
    ] {
        if let Ok(meta) = fs::metadata(&file) {
            meta.len().hash(&mut h);
            if let Ok(t) = meta.modified() {
                if let Ok(d) = t.duration_since(UNIX_EPOCH) {
                    d.as_nanos().hash(&mut h);
                }
            }
        }
    }
    h.finish()
}

/// Reads the backups of every game (fast) and, when `deep`, also scans save
/// files on disk and the account's `Saves/<PC>/` folders. Blocking: run it
/// in `background_spawn`.
pub fn build(paths: &DataPaths, games: &[GameRef], deep: bool) -> SaveIndex {
    let probe = SystemProbe;
    let env = SavesEnv::new(paths, &probe);
    let cfg = settings::load(paths).map(|s| s.saves).unwrap_or_default();
    // Off: old backups stay listed, but nothing is scanned on disk or in the account.
    let deep = deep && cfg.mode() != SavesMode::Off;
    let home = probe.home();
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    let mut index = SaveIndex::default();

    let mut owned_folders: HashSet<String> = HashSet::new();
    let mut owned_titles: HashSet<String> = HashSet::new();
    for g in games {
        owned_folders.insert(manifest::game_folder(&g.title, &g.app_name));
        owned_titles.insert(heronite_data::text::title_key(&g.title));
        let sg = SavesGame {
            app_name: g.app_name.clone(),
            title: g.title.clone(),
            runner: g.runner.clone(),
            steam_app_id: metas.games.get(&g.app_name).and_then(|m| m.steam_app_id.clone()).filter(|s| !s.trim().is_empty()),
        };
        let mut saved = !list_backups(&env, &sg).is_empty();
        if !saved && deep {
            let fingerprint = scan_fingerprint(paths, &cfg, g, &sg);
            let now = Instant::now();
            let cached = SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().ok().and_then(|map| {
                map.get(&g.key).filter(|e| e.fingerprint == fingerprint && now.duration_since(e.at) < SCAN_CACHE_TTL).map(|e| e.saved)
            });
            saved = match cached {
                Some(hit) => hit,
                None => {
                    let game_roots = roots::game_roots(&env, &sg);
                    let found = !scan_game(&env, &sg, &game_roots, &cfg).is_empty();
                    if let Ok(mut map) = SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
                        map.insert(g.key.clone(), ScanCacheEntry { fingerprint, at: now, saved: found });
                    }
                    found
                }
            };
        }
        if saved {
            index.games.insert(g.key.clone());
        }
    }

    if deep {
        let app_paths = AppPaths::for_data(paths);
        if let Ok(by_pc) = heronite_sync::cloud::cloud_save_folders(paths, &app_paths) {
            let folders: HashSet<String> = by_pc.into_values().flatten().collect();
            for g in games {
                if folders.contains(&manifest::game_folder(&g.title, &g.app_name)) {
                    index.games.insert(g.key.clone());
                }
            }
        }
    }

    let mut search_roots: Vec<PathBuf> = vec![roots::backup_root(paths, &cfg, &home)];
    for p in &cfg.restore_paths {
        if let Some(expanded) = roots::expand_home(p, &home) {
            let pb = PathBuf::from(expanded);
            if !search_roots.iter().any(|r| roots::paths_same(r, &pb)) {
                search_roots.push(pb);
            }
        }
    }
    let mut by_key: HashMap<String, OrphanSave> = HashMap::new();
    for root in &search_roots {
        let Ok(entries) = fs::read_dir(root) else { continue };
        for e in entries.filter_map(Result::ok) {
            if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let dir = e.path();
            let dir_name = e.file_name().to_string_lossy().into_owned();
            // An old Ludusavi game folder: `<name>/mapping.yaml`.
            if dir.join("mapping.yaml").is_file() {
                let Ok(backups) = legacy::read_mapping(&dir) else { continue };
                let title = backups.iter().map(|b| b.game_name.trim()).find(|n| !n.is_empty()).unwrap_or(dir_name.as_str());
                if owned_titles.contains(&heronite_data::text::title_key(&dir_name))
                    || owned_titles.contains(&heronite_data::text::title_key(title))
                {
                    continue;
                }
                let when = backups.iter().map(|b| b.when.as_str()).max().unwrap_or("");
                if !backups.is_empty() {
                    push_orphan(&mut by_key, title, "", when, backups.len());
                }
                continue;
            }
            // A game folder of this engine's or the old script's backups:
            // `<title> [app]/<stamp>/manifest.json`.
            if owned_folders.contains(&dir_name) {
                continue;
            }
            let Ok(subs) = fs::read_dir(&dir) else { continue };
            for s in subs.filter_map(Result::ok) {
                if !s.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let Some(m) = manifest::read_manifest(&s.path()) else { continue };
                let title = if m.title.trim().is_empty() { dir_name.clone() } else { m.title.clone() };
                if owned_folders.contains(&manifest::game_folder(&title, &m.app))
                    || owned_titles.contains(&heronite_data::text::title_key(&title))
                {
                    continue;
                }
                push_orphan(&mut by_key, &title, &m.app, &m.created, 1);
            }
        }
    }
    let mut orphans: Vec<OrphanSave> = by_key.into_values().collect();
    orphans.sort_by(|a, b| {
        heronite_data::text::title_key(&a.title).cmp(&heronite_data::text::title_key(&b.title)).then_with(|| a.title.cmp(&b.title))
    });
    index.orphans = orphans;
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_emulation::saves::manifest::{self, Manifest};

    fn write_json(path: &std::path::Path, value: serde_json::Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }

    fn game(key: &str, title: &str) -> GameRef {
        let (runner, app_name) = key.split_once(':').unwrap();
        GameRef { key: key.into(), app_name: app_name.into(), title: title.into(), runner: runner.into() }
    }

    #[test]
    fn build_lists_backed_up_games_and_merges_orphans_from_all_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = DataPaths::at(root.join("data"));
        let backups = root.join("backups");
        let extra = root.join("extra-backups");
        fs::create_dir_all(&backups).unwrap();
        fs::create_dir_all(&extra).unwrap();
        write_json(
            &paths.collection_settings(),
            serde_json::json!({
                "saves": {
                    "mode": "manual",
                    "backupPath": backups.to_string_lossy(),
                    "restorePaths": [format!("{}/", backups.display()), extra.to_string_lossy()]
                }
            }),
        );

        // Own backup of a library game.
        let own_dir = backups.join(manifest::game_folder("My Game", "g")).join("20260101T000000Z");
        fs::create_dir_all(&own_dir).unwrap();
        manifest::write_manifest(
            &own_dir,
            &Manifest {
                format: manifest::FORMAT,
                writer: manifest::WRITER.into(),
                app: "g".into(),
                title: "My Game".into(),
                created: "2026-01-01T00:00:00.000Z".into(),
                ..Default::default()
            },
        )
        .unwrap();

        // Legacy Ludusavi backup of an owned title: it is not an orphan.
        let legacy_owned = backups.join("Owned Legacy");
        fs::create_dir_all(&legacy_owned).unwrap();
        fs::write(
            legacy_owned.join("mapping.yaml"),
            "name: Owned Legacy\nbackups:\n  - name: backup-a.zip\n    when: 2026-02-01T00:00:00Z\n    files:\n      '/home/u/a.sav': {size: 7}\n",
        )
        .unwrap();

        // Two orphan folders that name the same title and app merge into one entry.
        for (folder, when) in [("Orphan One [zz]", "2025-01-01T00:00:00.000Z"), ("Orphan Alias [zz]", "2025-03-01T00:00:00.000Z")] {
            let d = backups.join(folder).join("b1");
            fs::create_dir_all(&d).unwrap();
            manifest::write_manifest(
                &d,
                &Manifest {
                    format: manifest::FORMAT,
                    writer: manifest::WRITER.into(),
                    app: "zz".into(),
                    title: "Orphan Game".into(),
                    created: when.into(),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        // Orphan legacy Ludusavi backups, one under each root.
        let legacy_orphan = backups.join("Legacy Orphan");
        fs::create_dir_all(&legacy_orphan).unwrap();
        fs::write(
            legacy_orphan.join("mapping.yaml"),
            "name: Legacy Orphan\nbackups:\n  - name: backup-a.zip\n    when: 2026-01-01T00:00:00Z\n    files:\n      '/home/u/a.sav': {size: 1}\n  - name: backup-b.zip\n    when: 2026-04-01T00:00:00Z\n    files:\n      '/home/u/b.sav': {size: 2}\n",
        )
        .unwrap();
        let extra_orphan = extra.join("Extra Old");
        fs::create_dir_all(&extra_orphan).unwrap();
        fs::write(
            extra_orphan.join("mapping.yaml"),
            "name: Extra Old\nbackups:\n  - name: backup-c.zip\n    when: 2025-05-01T00:00:00Z\n    files:\n      '/home/u/c.sav': {size: 3}\n",
        )
        .unwrap();

        // A plain file at the backup root is ignored.
        fs::write(backups.join("not-a-folder"), b"x").unwrap();

        let games = vec![game("sideload:g", "My Game"), game("sideload:owned-legacy", "Owned Legacy"), game("sideload:unsaved", "Unsaved")];
        let index = build(&paths, &games, false);
        assert!(index.games.contains("sideload:g"));
        assert!(index.games.contains("sideload:owned-legacy"), "a legacy backup marks the game saved");
        assert!(!index.games.contains("sideload:unsaved"));
        assert_eq!(index.generation, 0);
        assert!(!index.loading);

        let found: Vec<(String, String, String, usize)> =
            index.orphans.iter().map(|o| (o.title.clone(), o.app.clone(), o.when.clone(), o.count)).collect();
        assert_eq!(
            found,
            vec![
                ("Extra Old".into(), "".into(), "2025-05-01T00:00:00Z".into(), 1),
                ("Legacy Orphan".into(), "".into(), "2026-04-01T00:00:00Z".into(), 2),
                ("Orphan Game".into(), "zz".into(), "2025-03-01T00:00:00.000Z".into(), 2),
            ],
            "the trailing-slash duplicate root was deduplicated"
        );
        let orphan_game = index.orphans.iter().find(|o| o.title == "Orphan Game").unwrap();
        assert!(orphan_game.key.starts_with("save:"));
        assert_eq!(index.orphan(&orphan_game.key), Some(orphan_game));
        assert_eq!(index.orphan("save:missing"), None);
    }

    #[test]
    fn build_scans_save_files_only_when_deep_and_the_mode_is_not_off() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = DataPaths::at(root.join("data"));
        let backups = root.join("backups");
        let saves = root.join("game-saves");
        fs::create_dir_all(&backups).unwrap();
        fs::create_dir_all(&saves).unwrap();
        let save_file = saves.join("slot1.sav");
        fs::write(&save_file, b"progress").unwrap();
        let write_settings = |mode: &str| {
            write_json(
                &paths.collection_settings(),
                serde_json::json!({
                    "saves": {
                        "mode": mode,
                        "backupPath": backups.to_string_lossy(),
                        "gamePaths": {
                            "sideload:saved": { "paths": [ { "root": "absolute", "path": save_file.to_string_lossy() } ] }
                        }
                    }
                }),
            );
        };
        let games = vec![game("sideload:saved", "Saved Game")];

        write_settings("manual");
        assert!(build(&paths, &games, false).games.is_empty(), "a fast scan only lists backups");
        assert!(build(&paths, &games, true).games.contains("sideload:saved"), "a deep scan finds save files");

        write_settings("off");
        assert!(build(&paths, &games, true).games.is_empty(), "mode off skips disk scans even when deep");
    }
}
