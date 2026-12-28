use std::path::{Path, PathBuf};

use heronite_data::{CollectionGame, DataPaths};
use heronite_launch::probe::{Probe, SystemProbe};
use heronite_mods::fomod::resolve;
use heronite_mods::{store, ModsRoot};

use super::facts;

/// [`SystemProbe`] that also sees the files the enabled mods put in the game's folder.
pub struct ModsProbe {
    game_dir: Option<PathBuf>,
    layers: Vec<PathBuf>,
}

impl ModsProbe {
    /// Reads the game's list; without mods that apply it adds nothing.
    pub fn for_game(paths: &DataPaths, game: &CollectionGame) -> Self {
        let dirs = ModsRoot::default_for(paths).game(&game.key);
        if !super::available() || !dirs.list_file().is_file() {
            return Self { game_dir: None, layers: Vec::new() };
        }
        let list = store::load(&dirs);
        if !list.active {
            return Self { game_dir: None, layers: Vec::new() };
        }
        let layers: Vec<_> = heronite_mods::fluffy::enabled_layers(&list).iter().map(|layer| layer.path(&dirs)).collect();
        if layers.is_empty() {
            return Self { game_dir: None, layers };
        }
        Self { game_dir: facts::game_dir(paths, game, &list.links), layers }
    }

    /// Whether an enabled mod brings `path`, a file in the game's folder.
    fn mods_bring(&self, path: &str) -> bool {
        let Some(game_dir) = &self.game_dir else { return false };
        let Ok(rel) = Path::new(path).strip_prefix(game_dir) else { return false };
        let rel = rel.to_string_lossy();
        !rel.is_empty() && self.layers.iter().any(|layer| resolve(layer, &rel).is_some_and(|p| p.is_file()))
    }
}

impl Probe for ModsProbe {
    fn steam_roots(&self) -> Vec<PathBuf> {
        SystemProbe.steam_roots()
    }

    fn steam_system_roots(&self) -> Vec<PathBuf> {
        SystemProbe.steam_system_roots()
    }

    fn running_steam_root(&self) -> Option<PathBuf> {
        SystemProbe.running_steam_root()
    }

    fn exists(&self, path: &str) -> bool {
        SystemProbe.exists(path) || self.mods_bring(path)
    }

    fn read_head(&self, path: &str, n: usize) -> Option<Vec<u8>> {
        SystemProbe.read_head(path, n)
    }

    fn which(&self, name: &str) -> Option<String> {
        SystemProbe.which(name)
    }

    fn env_var(&self, key: &str) -> Option<String> {
        SystemProbe.env_var(key)
    }

    fn home(&self) -> String {
        SystemProbe.home()
    }

    fn is_executable(&self, path: &str) -> bool {
        SystemProbe.is_executable(path) || self.mods_bring(path)
    }

    fn list_dir(&self, path: &str) -> Vec<String> {
        SystemProbe.list_dir(path)
    }

    fn gamescope_is_old(&self, bin: &str) -> bool {
        SystemProbe.gamescope_is_old(bin)
    }

    fn bwrap(&self) -> Option<heronite_launch::sandbox::Bwrap> {
        SystemProbe.bwrap()
    }
}
