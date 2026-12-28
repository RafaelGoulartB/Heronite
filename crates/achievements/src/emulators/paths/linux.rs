//! Where the emulators keep their config on Linux: the XDG folders, the
//! older dotfiles some still read, and each Flatpak's sandbox.

use std::path::{Path, PathBuf};

use super::ConfigPaths;
use crate::emulators::procs::flatpak_id;
use crate::emulators::Emulator;

impl ConfigPaths {
    pub(in crate::emulators) fn linux(home: &Path) -> Self {
        let sandboxed = heronite_platform::flatpak::active();
        let writable = |dir: &Path| !sandboxed || heronite_platform::fs::writable_dir(dir);
        let paths = Emulator::ALL.into_iter().map(|emulator| (emulator, candidates(home, emulator, writable))).collect();
        Self { paths, ..Self::default() }
    }
}

/// An absolute `$name` that points inside `home`.
fn env_dir(name: &str, home: &Path) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(name)?);
    (dir.is_absolute() && dir.starts_with(home)).then_some(dir)
}

fn config_homes(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env_dir("XDG_CONFIG_HOME", home).into_iter().collect();
    let default = home.join(".config");
    if !dirs.contains(&default) {
        dirs.push(default);
    }
    dirs
}

fn candidates(home: &Path, emulator: Emulator, writable: impl FnOnce(&Path) -> bool) -> Vec<PathBuf> {
    let under = |config_home: PathBuf| -> PathBuf {
        match emulator {
            Emulator::RetroArch => config_home.join("retroarch/retroarch.cfg"),
            Emulator::DuckStation => config_home.join("duckstation/settings.ini"),
            Emulator::Pcsx2 => config_home.join("PCSX2/inis/PCSX2.ini"),
            Emulator::Ppsspp => config_home.join("ppsspp/PSP/SYSTEM/ppsspp.ini"),
            Emulator::Dolphin => config_home.join("dolphin-emu/RetroAchievements.ini"),
            Emulator::Flycast => config_home.join("flycast/emu.cfg"),
        }
    };
    let mut paths: Vec<PathBuf> = match emulator {
        // DuckStation (`src/core/core.cpp`) uses `$XDG_CONFIG_HOME/duckstation`
        // when it is set and `~/.local/share/duckstation` otherwise.
        Emulator::DuckStation => {
            let mut p: Vec<PathBuf> = env_dir("XDG_CONFIG_HOME", home).map(under).into_iter().collect();
            p.push(home.join(".local/share/duckstation/settings.ini"));
            p
        }
        _ => config_homes(home).into_iter().map(under).collect(),
    };
    match emulator {
        // RetroArch also reads the old `~/.retroarch.cfg`.
        Emulator::RetroArch => paths.push(home.join(".retroarch.cfg")),
        // Dolphin (`UICommon.cpp`) keeps using `~/.dolphin-emu` when it exists.
        Emulator::Dolphin => paths.insert(0, home.join(".dolphin-emu/Config/RetroAchievements.ini")),
        _ => {}
    }
    // Heronite Flatpak can read DuckStation and PCSX2 settings to locate
    // memory cards. Signing in needs a writable config folder.
    let config = under(home.join(".var/app").join(flatpak_id(emulator)).join("config"));
    if config.parent().is_some_and(writable) {
        paths.push(config);
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_flatpak_card_settings_are_excluded_from_sign_in() {
        let tmp = tempfile::tempdir().unwrap();
        for emulator in [Emulator::DuckStation, Emulator::Pcsx2] {
            let mut writable = candidates(tmp.path(), emulator, |_| true);
            let flatpak = writable.pop().unwrap();
            assert!(flatpak.starts_with(tmp.path().join(".var/app")));
            assert!(!writable.is_empty());
            let read_only = candidates(tmp.path(), emulator, |dir| Some(dir) != flatpak.parent());
            assert_eq!(read_only, writable);
        }
    }
}
