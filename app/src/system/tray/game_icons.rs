use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use heronite_data::cover_family::CoverFamily;
use heronite_data::{art, ArtContext, DataPaths, Library, LibraryStamp};
use heronite_images::ImageRef;
use heronite_platform::tray::Icon;

use crate::images::to_chain;

pub struct GameIcons {
    data_paths: DataPaths,
    opts: heronite_images::Opts,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The games the last reading looked for, found or not.
    looked_for: HashSet<String>,
    /// Where their pictures come from, for those in the library.
    chains: HashMap<String, Vec<ImageRef>>,
    /// The library's files at the last reading; `None` before one.
    stamp: Option<LibraryStamp>,
    reading: bool,
}

impl GameIcons {
    pub fn new(data_paths: DataPaths) -> Arc<Self> {
        let mut opts = crate::system::shortcuts::image_opts(&data_paths);
        opts.allow_network = false;
        Arc::new(Self { data_paths, opts, state: Mutex::default() })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gets ready for a menu that lists `games` (their `appName`s).
    pub fn prepare(self: &Arc<Self>, games: &[&str]) {
        let (unseen, stamp) = {
            let s = self.state();
            (games.iter().any(|g| !s.looked_for.contains(*g)), s.stamp.clone())
        };
        let wanted = games.iter().map(|g| g.to_string()).collect();
        if unseen {
            self.read(wanted);
        } else if stamp.is_some_and(|s| s.changed_on_disk()) {
            self.read_in_background(wanted);
        }
    }

    /// Whether `app_name` is in the library, as [`prepare`](Self::prepare) read it; `true` when it could not be read (no game is left out then).
    pub fn in_library(&self, app_name: &str) -> bool {
        let s = self.state();
        s.stamp.is_none() || s.chains.contains_key(app_name)
    }

    /// The picture of `app_name`, `size` px square; `None` when the game has none on disk, or was not in [`prepare`](Self::prepare)'s list.
    pub fn get(&self, app_name: &str, size: u32) -> Option<Icon> {
        let decoded = self.decoded(app_name, size)?;
        let mut rgba = decoded.bgra;
        heronite_images::fx::swap_rb(&mut rgba);
        Icon::from_rgba(decoded.width, decoded.height, rgba)
    }

    /// [`get`](Self::get)'s picture as GPUI draws it (BGRA), for the tray's own menu.
    pub fn decoded(&self, app_name: &str, size: u32) -> Option<heronite_images::Decoded> {
        let chain = self.state().chains.get(app_name).cloned().filter(|c| !c.is_empty())?;
        heronite_images::load_cover(&chain, size, size, &self.opts)
            .inspect_err(|e| log::debug!("tray: no picture for {app_name}: {e}"))
            .ok()
    }

    /// Reads where the pictures of `wanted` come from.
    fn read(&self, wanted: HashSet<String>) {
        let read = read_chains(&self.data_paths, &wanted);
        let mut s = self.state();
        s.looked_for = wanted;
        // A library that cannot be read is not read again until it changes.
        (s.chains, s.stamp) = read.map_or_else(|| (HashMap::new(), None), |(chains, stamp)| (chains, Some(stamp)));
    }

    /// [`read`](Self::read) on a thread of its own, unless one runs.
    fn read_in_background(self: &Arc<Self>, wanted: HashSet<String>) {
        if std::mem::replace(&mut self.state().reading, true) {
            return;
        }
        let this = self.clone();
        let spawned = std::thread::Builder::new().name("tray-icons".into()).spawn(move || {
            this.read(wanted);
            this.state().reading = false;
        });
        if let Err(e) = spawned {
            log::warn!("tray: reading the games' pictures: {e}");
            self.state().reading = false;
        }
    }
}

/// Where the pictures of `wanted` come from, and the library's stamp; `None` when the library cannot be read.
fn read_chains(data_paths: &DataPaths, wanted: &HashSet<String>) -> Option<(HashMap<String, Vec<ImageRef>>, LibraryStamp)> {
    let lib = Library::load(data_paths).inspect_err(|e| log::warn!("tray: reading the library for the games' pictures: {e:#}")).ok()?;
    let shots = (!lib.settings.screenshots.folder.is_empty()).then(|| PathBuf::from(&lib.settings.screenshots.folder));
    let ctx = ArtContext::new(data_paths, shots.as_deref());
    let mut chains = HashMap::new();
    for game in lib.games.iter().filter(|g| wanted.contains(&g.app_name)) {
        // The tray launches by `appName`: the first game of that name.
        chains.entry(game.app_name.clone()).or_insert_with(|| to_chain(&art::family_cover(&ctx, game, CoverFamily::Square).chain));
    }
    Some((chains, lib.stamp()))
}
