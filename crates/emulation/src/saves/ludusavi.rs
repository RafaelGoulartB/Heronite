//! Importing save locations from a Ludusavi `manifest.yaml`.

use std::path::Path;

pub use heronite_saves::engine::ludusavi::{default_manifest_path, import_for_game, import_manifest, manifest_available, resolve_entry};

use super::backup::SavesGame;
use super::roots;
use super::SavesEnv;

/// `DataPaths` variant for callers that only have paths.
pub fn import_from_paths(
    paths: &heronite_data::DataPaths,
    runner: &str,
    app_name: &str,
    title: &str,
    manifest_path: Option<&Path>,
) -> usize {
    let probe = heronite_launch::SystemProbe;
    let env = SavesEnv::new(paths, &probe);
    let game = SavesGame::of_session(&env, app_name, title, runner);
    let roots = roots::game_roots(&env, &game);
    match manifest_path {
        Some(p) => import_manifest(&env, &game, &roots, p),
        None => import_for_game(&env, &game),
    }
}
