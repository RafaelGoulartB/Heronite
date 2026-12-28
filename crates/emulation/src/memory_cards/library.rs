use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use heronite_data::models::LocalMetaFile;
use heronite_data::{json_store, DataPaths};
use heronite_launch::emulators::UserEmulator;
use regex::Regex;

use super::discover::{roots, settings};
use super::System;
use crate::disc_id::{cached_discs, playstation_image_serial, resolve_image_path};
use crate::save_states::engine_id_for;
use crate::sysfiles::{resolve_configured_dir, HostEnv};

/// The region prefix and suffix belong to the save, not the disc serial.
pub(super) fn save_serial(name: &str) -> Option<String> {
    static SERIAL: OnceLock<Regex> = OnceLock::new();
    let re = SERIAL.get_or_init(|| Regex::new(r"(?i)^(?:B[A-Z])?([A-Z]{4})[-_]?([0-9]{3})\.?([0-9]{2})").unwrap());
    let c = re.captures(name)?;
    Some(format!("{}-{}{}", c[1].to_ascii_uppercase(), &c[2], &c[3]))
}

type Matches = HashMap<System, HashMap<String, Option<String>>>;

fn record(matches: &mut Matches, system: System, key: &str, value: &str) {
    let found = matches.entry(system).or_default().entry(key.to_owned()).or_insert_with(|| Some(value.to_owned()));
    if found.as_deref() != Some(value) {
        *found = None;
    }
}

/// Only unambiguous matches on the same console get a library name.
#[derive(Default)]
pub struct GameIndex {
    titles: Matches,
}

impl GameIndex {
    pub fn load(paths: &DataPaths, env: &HostEnv, emulators: &[UserEmulator], stop: &dyn Fn() -> bool) -> Self {
        let mut index = Self::default();
        if stop() {
            return index;
        }
        let Ok(library) = json_store::read::<LocalMetaFile>(&paths.local_meta()) else { return index };
        let mut caches = None;
        for meta in library.games.values().filter(|m| m.launch_kind == "emulator" && !m.title.is_empty()) {
            let system = match meta.platform_id.as_deref() {
                Some("sony_playstation") => System::Ps1,
                Some("sony_playstation2") => System::Ps2,
                Some(_) => continue,
                None => {
                    let emulator = emulators.iter().find(|e| Some(&e.id) == meta.emulator_id.as_ref());
                    match emulator.map(engine_id_for).as_deref() {
                        Some("duckstation") => System::Ps1,
                        Some("pcsx2") => System::Ps2,
                        _ => continue,
                    }
                }
            };
            for rom in meta.roms.iter().flatten() {
                if stop() {
                    // Later games may contradict a match in a partial index.
                    return Self::default();
                }
                let image = resolve_image_path(Path::new(&rom.path));
                let serial = playstation_image_serial(&image).or_else(|| {
                    let cache = caches.get_or_insert_with(|| game_caches(env, emulators, stop)).get(&system)?;
                    // An emulator may cache the playlist or its first disc.
                    let entry = cache.get(&rom.path);
                    let disc = image.to_str().and_then(|path| cache.get(path));
                    match (entry, disc) {
                        (Some(a), Some(b)) if a != b => None,
                        _ => entry.or(disc)?.clone(),
                    }
                });
                if let Some(serial) = serial {
                    record(&mut index.titles, system, &serial.to_ascii_uppercase(), &meta.title);
                }
            }
        }
        index
    }

    pub fn title(&self, system: System, serial: &str) -> Option<&str> {
        self.titles.get(&system)?.get(serial)?.as_deref()
    }
}

fn game_caches(env: &HostEnv, emulators: &[UserEmulator], stop: &dyn Fn() -> bool) -> Matches {
    let mut index = Matches::default();
    for (system, root) in roots(env, emulators) {
        if stop() {
            return Matches::default();
        }
        let ini = settings(system, &root);
        let cache = resolve_configured_dir(ini.get("Folders", "Cache"), &root.to_string_lossy(), &env.home);
        let path = cache.map(Into::into).unwrap_or_else(|| root.join("cache")).join("gamelist.cache");
        if !path.metadata().is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024 * 1024) {
            continue;
        }
        let Ok(data) = std::fs::read(path) else { continue };
        for (path, serial) in cached_discs(&data) {
            record(&mut index, system, path, &serial.to_ascii_uppercase());
        }
    }
    index
}
