//! Opt-in detection by installed program, independent of the launcher that started it.
//! One pass over the user's processes per look, with the Collection indexed between changes.

mod command;
mod index;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use heronite_data::DataPaths;

use self::index::{Hit, Index};
use crate::steam::SteamLocator;
use crate::{AdoptedGame, KEY_OUTSIDE_GAMES};

/// Checking running programs is a separate opt-in, including for existing Steam users.
pub const KEY_OUTSIDE_PROGRAMS: &str = "heroniteCountOutsidePrograms";

#[derive(Default)]
pub struct ProgramWatch {
    stamp: Vec<Option<(SystemTime, u64)>>,
    index: Index,
    next_refresh: Option<Instant>,
    /// A force-cleared session must stay cleared until a new process starts.
    seen: HashMap<(u32, u64), String>,
}

pub(crate) struct Detected {
    pub(crate) game: AdoptedGame,
    pub(crate) rom: Option<String>,
    pub(crate) pids: Vec<(u32, u64)>,
    pub(crate) previous: Vec<(u32, u64)>,
    pub(crate) only_first: bool,
}

/// The installs and detection rules. Play time checkpoints, covers and history don't change them.
fn sources(paths: &DataPaths) -> Vec<PathBuf> {
    vec![
        paths.sideload_library(),
        paths.local_meta(),
        paths.legendary_library(),
        paths.gog_library(),
        paths.gog_installed(),
        paths.nile_library(),
        paths.itch_library(),
        paths.zoom_library(),
        paths.zoom_installed(),
        paths.steam_owned(),
        paths.metadata(),
        paths.game_overrides(),
        paths.store_config(),
        paths.game_actions(),
        paths.emulators(),
        // Game settings are replaced by atomic rename, which changes the directory's mtime.
        paths.games_config_dir(),
        paths.global_config(),
    ]
}

impl ProgramWatch {
    /// The game's tracking settings changed. Do not disturb any other force-cleared game.
    pub fn reconsider(&mut self, app: &str) {
        self.stamp.clear();
        self.seen.retain(|_, name| name != app);
    }

    pub(crate) fn retry(&mut self, pids: &[(u32, u64)]) {
        for id in pids {
            self.seen.remove(id);
        }
    }

    pub(crate) fn look(&mut self, paths: &DataPaths, steam: &SteamLocator) -> Vec<Detected> {
        let stamp: Vec<_> = sources(paths)
            .into_iter()
            .map(|f| {
                let m = std::fs::metadata(f).ok()?;
                Some((m.modified().ok()?, m.len()))
            })
            .collect();
        // A drive may have mounted or an alias changed without the Collection being edited.
        if self.stamp != stamp || self.next_refresh.is_some_and(|at| at <= Instant::now()) {
            // Suspend discovery on a read error. Retry next time without forgetting
            // force-cleared games or treating a temporary error as a settings change.
            let Ok(settings) = crate::settings::GlobalSettings::try_load(paths) else { return Vec::new() };
            if !settings.flag(KEY_OUTSIDE_GAMES) || !settings.flag(KEY_OUTSIDE_PROGRAMS) {
                *self = Self { stamp, ..Default::default() };
                return Vec::new();
            }
            self.stamp = stamp;
            match Index::load(paths, steam) {
                Ok(index) => {
                    self.index = index;
                    self.next_refresh = Some(Instant::now() + Duration::from_secs(300));
                }
                Err(e) => {
                    // Keep following the last good index. Losing it would forget which
                    // processes were already seen (including games the user force-cleared).
                    log::warn!("reading games for play time tracking: {e:#}");
                    self.next_refresh = Some(Instant::now() + Duration::from_secs(60));
                }
            }
        }
        if self.index.is_empty() {
            self.seen.clear();
            return Vec::new();
        }
        #[cfg(target_os = "linux")]
        use linux::scan;
        #[cfg(windows)]
        use windows::scan;

        let mut found = BTreeMap::new();
        let mut seen = HashMap::new();
        scan(&self.index, |id, hit: Hit| {
            let target = &self.index.targets[hit.slot];
            let app = &target.game.app_name;
            if seen.insert(id, app.clone()).is_some() {
                return;
            }
            let game = found.entry(hit.slot).or_insert_with(|| Detected {
                game: target.game.clone(),
                rom: hit.rom,
                pids: Vec::new(),
                previous: Vec::new(),
                only_first: target.only_first,
            });
            if self.seen.get(&id) == Some(app) {
                game.previous.push(id);
            } else {
                game.pids.push(id);
            }
        });
        self.seen = seen;
        found.into_values().filter(|g| !g.pids.is_empty()).collect()
    }
}

#[cfg(test)]
mod tests;
