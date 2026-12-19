//! The saves of the Collection: which library games have save backups or
//! save files on this PC (or in the account), and the backups no library
//! game owns ("orphans"), for the "Saved only" filter.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use heronite_data::models::{LocalMetaFile, SavesMode};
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
    /// At least the backups were read once.
    pub loaded: bool,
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
    let mut index = SaveIndex { loaded: true, ..Default::default() };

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
            let game_roots = roots::game_roots(&env, &sg);
            saved = !scan_game(&env, &sg, &game_roots, &cfg).is_empty();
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
