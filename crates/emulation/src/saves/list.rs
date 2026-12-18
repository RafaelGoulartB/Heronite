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
