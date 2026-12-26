//! Where a game's saves, prefix, install folder, Steam userdata and backup
//! folder are on this machine.

use std::path::{Path, PathBuf};

pub use heronite_saves::engine::roots::{
    expand_home, game_roots, join_path, legacy_ludusavi_backup_path, ludusavi_config_path, paths_same, prefix_shared_dirs,
    resolve_saves_path, root_base, wine_prefix_for, wine_user, GameRoots, DEFAULT_BACKUP_DIR, PREFIX_SHARED_DIRS,
};

/// Where new backups go, for callers holding Heronite's data paths.
pub fn backup_root(paths: &heronite_data::DataPaths, cfg: &heronite_saves::config::SavesSettings, home: &str) -> PathBuf {
    heronite_saves::engine::roots::backup_root(&paths.root, cfg, home)
}

/// Kept for callers that already have the host's data folder.
pub fn backup_root_for(data_root: &Path, cfg: &heronite_saves::config::SavesSettings, home: &str) -> PathBuf {
    heronite_saves::engine::roots::backup_root(data_root, cfg, home)
}
