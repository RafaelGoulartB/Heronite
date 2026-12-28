use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use heronite_launch::emulators::UserEmulator;

use super::System;
use crate::catalog::emulator_definition;
use crate::save_states::layouts::{duckstation_data_dirs, pcsx2_data_dirs};
use crate::save_states::{engine_id_for, EngineContext};
use crate::sysfiles::{resolve_configured_dir, HostEnv, Ini};

pub(super) fn roots(env: &HostEnv, emulators: &[UserEmulator]) -> Vec<(System, PathBuf)> {
    let mut roots = vec![];
    for (system, id) in [(System::Ps1, "duckstation"), (System::Ps2, "pcsx2")] {
        let mut add = |ctx: EngineContext| {
            let dirs = match system {
                System::Ps1 => duckstation_data_dirs(env, &ctx),
                System::Ps2 => pcsx2_data_dirs(env, &ctx),
            };
            for dir in dirs {
                if dir.is_dir() && !roots.contains(&(system, dir.clone())) {
                    roots.push((system, dir));
                }
            }
        };
        add(EngineContext::default());
        if !cfg!(windows) {
            let flatpak_id = emulator_definition(id).and_then(|def| def.flatpak_id.clone());
            add(EngineContext { flatpak_id, ..Default::default() });
        }
        for e in emulators.iter().filter(|e| engine_id_for(e) == id) {
            if e.launch_kind == "flatpak" {
                add(EngineContext { flatpak_id: e.flatpak_id.clone(), ..Default::default() });
            } else if (cfg!(windows) || e.launch_kind != "wine") && Path::new(&e.executable).is_absolute() {
                add(EngineContext { executable: Some(e.executable.clone()), ..Default::default() });
            }
        }
    }
    roots
}

fn configured_path(env: &HostEnv, root: &Path, value: Option<&str>) -> Option<PathBuf> {
    resolve_configured_dir(value, &root.to_string_lossy(), &env.home).map(PathBuf::from)
}

pub(super) fn settings(system: System, root: &Path) -> Ini {
    let path = match system {
        System::Ps1 => root.join("settings.ini"),
        System::Ps2 => root.join("inis/PCSX2.ini"),
    };
    if path.is_file() {
        Ini::read(&path).unwrap_or_default()
    } else {
        Ini::default()
    }
}

fn card_name(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else { return false };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mcd" | "mcr" | "mc" | "srm" | "psm" | "ps" | "ddf" | "gme" | "vgs" | "mem" | "psx" | "ps1" | "ps2" | "bin"
    )
}

#[derive(Clone, Debug)]
pub struct CardLocation {
    pub path: PathBuf,
    /// A hint from the emulator folder or extension. Manual selections may
    /// have no hint. The contents always decide the actual format.
    pub system: Option<System>,
}

/// Also look in native and Flatpak defaults when no emulator is registered.
/// Only list paths here. Opening a card is independent of the directory scan.
pub fn discover(env: &HostEnv, emulators: &[UserEmulator]) -> Vec<CardLocation> {
    let mut paths = vec![];
    let mut seen = HashSet::new();
    let mut scanned = HashSet::new();
    let mut add = |path: PathBuf, system: System| {
        if (path.is_file() || path.join("_pcsx2_superblock").is_file())
            && seen.insert(fs::canonicalize(&path).unwrap_or_else(|_| path.clone()))
        {
            let system = match path.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref() {
                Some("ps2") => System::Ps2,
                Some("mcd" | "mcr" | "ps1" | "gme" | "vgs") => System::Ps1,
                _ => system,
            };
            paths.push(CardLocation { path, system: Some(system) });
        }
    };
    for (system, root) in roots(env, emulators) {
        let ini = settings(system, &root);
        let configured = match system {
            System::Ps1 => ini.get("MemoryCards", "Directory").or_else(|| ini.get("Folders", "MemoryCards")),
            System::Ps2 => ini.get("Folders", "MemoryCards"),
        };
        let folder = configured_path(env, &root, configured).unwrap_or_else(|| root.join("memcards"));
        // A shared card may live outside the card folder or use a custom suffix.
        let mut slot = |key: &str| {
            if let Some(path) = configured_path(env, &folder, ini.get("MemoryCards", key)) {
                add(path, system);
            }
        };
        match system {
            System::Ps1 => {
                for number in 1..=8 {
                    slot(&format!("Card{number}Path"));
                }
            }
            System::Ps2 => {
                for port in 1..=2 {
                    slot(&format!("Slot{port}_Filename"));
                    for number in 2..=4 {
                        slot(&format!("Multitap{port}_Slot{number}_Filename"));
                    }
                }
            }
        }
        for dir in [folder, root.join("memcards")] {
            if !scanned.insert((system, dir.clone())) {
                continue;
            }
            let Ok(entries) = fs::read_dir(dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if card_name(&path) || (system == System::Ps2 && path.is_dir()) {
                    add(path, system);
                }
            }
        }
    }
    paths.sort_by(|a, b| (a.system, a.path.file_name(), &a.path).cmp(&(b.system, b.path.file_name(), &b.path)));
    paths
}
