//! Which sources a game of the Collection can have achievements on, and
//! what each source needs to find it.

use std::path::{Path, PathBuf};

use heronite_data::CollectionGame;

use crate::model::{LocalPin, Source};
use crate::prefs::Prefs;

/// One source to read for a game.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceTarget {
    Steam {
        app_id: String,
    },
    Gog {
        product_id: String,
    },
    /// Epic games by legendary's app name (the sandbox comes from its metadata).
    Epic {
        app_name: String,
    },
    Retro(RetroTarget),
    Local(LocalTarget),
    Trophies(TrophyTarget),
}

/// The emulator that keeps a console game's trophies in its own files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrophyEmulator {
    Rpcs3,
    ShadPs4,
    Xenia,
}

impl TrophyEmulator {
    pub fn source(self) -> Source {
        match self {
            TrophyEmulator::Rpcs3 => Source::Rpcs3,
            TrophyEmulator::ShadPs4 => Source::ShadPs4,
            TrophyEmulator::Xenia => Source::Xenia,
        }
    }

    fn of(emulator_name: &str, platform_id: &str) -> Option<TrophyEmulator> {
        let name = emulator_name.to_ascii_lowercase();
        if name.contains("rpcs3") {
            return Some(TrophyEmulator::Rpcs3);
        }
        if name.contains("shadps4") {
            return Some(TrophyEmulator::ShadPs4);
        }
        if name.contains("xenia") {
            return Some(TrophyEmulator::Xenia);
        }
        match platform_id {
            "sony_playstation3" => Some(TrophyEmulator::Rpcs3),
            "sony_playstation4" => Some(TrophyEmulator::ShadPs4),
            "microsoft_xbox360" => Some(TrophyEmulator::Xenia),
            _ => None,
        }
    }
}

/// A console game whose emulator keeps its trophies (RPCS3, shadPS4) or
/// achievements (Xenia) in its own files.
#[derive(Debug, Clone, PartialEq)]
pub struct TrophyTarget {
    pub emulator: TrophyEmulator,
    /// The game's files (an `EBOOT.BIN`, a `default.xex`, an image), the
    /// one picked to play first.
    pub roms: Vec<PathBuf>,
    pub title: String,
    /// The Collection's emulator: its executable and Flatpak tell where it
    /// keeps its files.
    pub emulator_id: Option<String>,
}

/// Where a game that keeps its achievements in its own files may have them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LocalTarget {
    /// For its launch settings (the Wine prefix, `SteamAppId`).
    pub app_name: String,
    /// The executable's folder, then the install folder (absolute, no repeats).
    pub folders: Vec<PathBuf>,
    /// The Wine prefix of a game imported from Lutris, Bottles or Faugus.
    pub launcher_prefix: Option<PathBuf>,
    /// The Steam app id the Collection knows: a hint, used only when the
    /// game's files confirm it.
    pub steam_app_id: Option<String>,
    /// The choice made by hand (filled in from the copy at refresh).
    pub pin: Option<LocalPin>,
}

/// What identifies a ROM on RetroAchievements.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RetroTarget {
    /// The ROM files, the one picked to play first.
    pub roms: Vec<PathBuf>,
    /// The Collection's platform id (`sony_playstation2`), when it is a real one.
    pub platform_id: Option<String>,
    /// Platform names of the metadata (`PlayStation 2`).
    pub platforms: Vec<String>,
    pub title: String,
    /// The game picked by hand for a ROM no set matches.
    pub pinned_game_id: Option<u32>,
}

impl SourceTarget {
    pub fn source(&self) -> Source {
        match self {
            SourceTarget::Steam { .. } => Source::Steam,
            SourceTarget::Gog { .. } => Source::Gog,
            SourceTarget::Epic { .. } => Source::Epic,
            SourceTarget::Retro(_) => Source::RetroAchievements,
            SourceTarget::Local(_) => Source::Local,
            SourceTarget::Trophies(t) => t.emulator.source(),
        }
    }
}

/// The sources of a game, the one it plays from first.
pub fn targets_of(game: &CollectionGame) -> Vec<SourceTarget> {
    let meta = game.meta.as_deref();
    let source = meta.map(|m| m.source.as_str()).unwrap_or("");
    let mut out = Vec::new();
    match game.runner.as_str() {
        "legendary" => out.push(SourceTarget::Epic { app_name: game.app_name.clone() }),
        "gog" => out.push(SourceTarget::Gog { product_id: game.app_name.clone() }),
        _ => {}
    }
    if source == "steam" {
        if let Some(id) = game.steam_app_id.clone().filter(|id| !id.is_empty()) {
            out.push(SourceTarget::Steam { app_id: id });
        }
    }
    if is_emulated(game) {
        let roms = rom_paths(game);
        if !roms.is_empty() {
            let platform_id = meta.and_then(|m| m.platform_id.clone()).filter(|p| !p.is_empty() && p != "other");
            out.push(SourceTarget::Retro(RetroTarget {
                roms,
                platform_id,
                platforms: game.platforms(),
                title: game.title.clone(),
                pinned_game_id: None,
            }));
        }
    }
    if let Some(link) = &game.steam_link {
        if !out.iter().any(|t| matches!(t, SourceTarget::Steam { .. })) {
            out.push(SourceTarget::Steam { app_id: link.app_id.clone() });
        }
    }
    out
}

fn is_emulated(game: &CollectionGame) -> bool {
    game.meta.as_deref().is_some_and(|m| m.source == "emulator") || game.launch_kind.as_deref() == Some("emulator")
}

fn rom_paths(game: &CollectionGame) -> Vec<PathBuf> {
    let meta = game.meta.as_deref();
    meta.and_then(|m| m.selected_rom_path.as_deref())
        .into_iter()
        .chain(meta.and_then(|m| m.roms.as_ref()).into_iter().flatten().map(|r| r.path.as_str()))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .fold(Vec::new(), |mut v, p| {
            if !v.contains(&p) {
                v.push(p);
            }
            v
        })
}

fn trophy_target(game: &CollectionGame) -> Option<TrophyTarget> {
    if !is_emulated(game) {
        return None;
    }
    let meta = game.meta.as_deref()?;
    let emulator = TrophyEmulator::of(meta.emulator_name.as_deref().unwrap_or(""), meta.platform_id.as_deref().unwrap_or(""))?;
    Some(TrophyTarget {
        emulator,
        roms: rom_paths(game),
        title: game.title.clone(),
        emulator_id: meta.emulator_id.clone().filter(|id| !id.is_empty()),
    })
}

/// [`targets_of`] with the options: game files (off by default) add the
/// [`LocalTarget`], after the game's own store and before its Steam copy;
/// emulator trophies (on by default) add the [`TrophyTarget`] of a console
/// game first.
pub fn targets_with(game: &CollectionGame, prefs: &Prefs) -> Vec<SourceTarget> {
    let mut out = targets_of(game);
    if prefs.emulator_trophies {
        if let Some(trophies) = trophy_target(game) {
            out.insert(0, SourceTarget::Trophies(trophies));
        }
    }
    if prefs.game_files {
        if let Some(local) = local_target(game) {
            let at = out.iter().position(|t| matches!(t, SourceTarget::Steam { .. })).unwrap_or(out.len());
            out.insert(at, SourceTarget::Local(local));
        }
    }
    out
}

fn plays_its_own_files(source: &str, launch_kind: &str, via_steam: bool) -> bool {
    !(via_steam || matches!(source, "steam" | "emulator") || matches!(launch_kind, "steam-uri" | "emulator"))
}

/// The UI can offer setup before the first file exists, without building
/// a target (including copies of all the paths) on every frame.
pub fn supports_local(game: &CollectionGame) -> bool {
    let source = game.meta.as_deref().map(|m| m.source.as_str()).unwrap_or("");
    !game.game.install.platform.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("browser"))
        && plays_its_own_files(source, game.launch_kind.as_deref().unwrap_or(""), game.via_steam)
        && (game.installed || local_folders(game).next().is_some())
}

fn local_folders(game: &CollectionGame) -> impl Iterator<Item = &Path> {
    let meta = game.meta.as_deref();
    let exe = [
        meta.and_then(|m| m.remapped_executable.as_deref()),
        meta.and_then(|m| m.windows_executable.as_deref()),
        game.game.install.executable.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(Path::new)
    .find(|p| p.is_absolute())
    .and_then(Path::parent);
    let installs = [meta.and_then(|m| m.windows_install_directory.as_deref()), game.game.install.install_path.as_deref()]
        .into_iter()
        .flatten()
        .map(Path::new);
    exe.into_iter().chain(installs).filter(|p| p.is_absolute())
}

/// Local files this game can use, independently of the global option
/// and whether any saves have been detected yet.
pub fn local_target(game: &CollectionGame) -> Option<LocalTarget> {
    if !supports_local(game) {
        return None;
    }
    let meta = game.meta.as_deref();
    let mut folders: Vec<PathBuf> = Vec::new();
    for f in local_folders(game) {
        if !folders.iter().any(|p| p == f) {
            folders.push(f.to_owned());
        }
    }
    let launcher_prefix = meta
        .and_then(|m| m.extra.get(heronite_data::launchers::PREFIX_KEY))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let steam_app_id = game.steam_app_id.clone().or_else(|| game.steam_link.as_ref().map(|l| l.app_id.clone())).filter(|s| !s.is_empty());
    Some(LocalTarget { app_name: game.app_name.clone(), folders, launcher_prefix, steam_app_id, pin: None })
}

/// The order the sets of a game are shown in: the order of its targets, then
/// what an extension imported, always last, so any source of the game's own
/// that has achievements is shown in its place.
pub fn order_of(targets: &[SourceTarget]) -> Vec<Source> {
    targets.iter().map(SourceTarget::source).chain([Source::Extension]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_setup_and_scanning_agree_before_the_first_save() {
        let dir = tempfile::tempdir().unwrap();
        let paths = heronite_data::DataPaths::at(dir.path());
        let library = paths.sideload_library();
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::write(&library, br#"{"games":[{"runner":"sideload","app_name":"Beacon","title":"Beacon"}]}"#).unwrap();
        let lib = heronite_data::Library::load(&paths).unwrap();
        let mut game = (**lib.get("sideload_Beacon").unwrap()).clone();
        let check = |game: &CollectionGame, expected: bool| {
            assert_eq!(supports_local(game), expected);
            assert_eq!(local_target(game).is_some(), expected);
        };
        game.installed = false;
        check(&game, false);
        game.installed = true;
        check(&game, true);
        game.installed = false;
        let install = &mut std::sync::Arc::make_mut(&mut game.game).install;
        install.install_path = Some(dir.path().to_string_lossy().into_owned());
        install.executable = Some(dir.path().join("Beacon").to_string_lossy().into_owned());
        check(&game, true);
        assert_eq!(local_target(&game).unwrap().folders, [dir.path()]);
        game.via_steam = true;
        check(&game, false);
        game.via_steam = false;
        game.launch_kind = Some("emulator".into());
        check(&game, false);
        game.launch_kind = None;
        std::sync::Arc::make_mut(&mut game.game).install.platform = Some("Browser".into());
        check(&game, false);
    }

    #[test]
    fn the_emulator_comes_from_its_name_then_the_platform() {
        assert_eq!(TrophyEmulator::of("RPCS3", ""), Some(TrophyEmulator::Rpcs3));
        assert_eq!(TrophyEmulator::of("shadPS4 (Qt)", "other"), Some(TrophyEmulator::ShadPs4));
        assert_eq!(TrophyEmulator::of("Xenia Edge", ""), Some(TrophyEmulator::Xenia));
        assert_eq!(TrophyEmulator::of("My PS3", "sony_playstation3"), Some(TrophyEmulator::Rpcs3));
        assert_eq!(TrophyEmulator::of("", "sony_playstation4"), Some(TrophyEmulator::ShadPs4));
        assert_eq!(TrophyEmulator::of("", "microsoft_xbox360"), Some(TrophyEmulator::Xenia));
        assert_eq!(TrophyEmulator::of("PCSX2", "sony_playstation2"), None);
        assert_eq!(TrophyEmulator::of("", ""), None);
    }
}
