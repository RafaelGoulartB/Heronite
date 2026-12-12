//! The pictures before the games in the tray's menu (Windows): each game's
//! square cover, as a Square view of the Collection shows it (its own, else
//! its tall cover cropped), at the menu's icon size. Only what is on disk:
//! nothing is downloaded, so a cover the Collection never fetched leaves its
//! game without a picture. The small pictures are kept in the thumbnail
//! cache, which notices a picture that changed.
//!
//! Which files a game's picture comes from is in the library, read only for
//! the games the menu lists and dropped after: closed to the tray, the app
//! keeps nothing of it. The menu waits for a reading when it lists a game the
//! last one did not look for (just played, or just made a favourite);
//! otherwise, when the library changed on disk since (new art), it is read
//! again in the background for the next menu.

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
    /// A reading runs in the background.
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

    /// The picture of `app_name`, `size` px square; `None` when the game has
    /// none on disk, or was not in [`prepare`](Self::prepare)'s list.
    pub fn get(&self, app_name: &str, size: u32) -> Option<Icon> {
        let decoded = self.decoded(app_name, size)?;
        let mut rgba = decoded.bgra;
        heronite_images::fx::swap_rb(&mut rgba);
        Icon::from_rgba(decoded.width, decoded.height, rgba)
    }

    /// [`get`](Self::get)'s picture as GPUI draws it (BGRA), for the tray's
    /// own menu.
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

/// Where the pictures of `wanted` come from, and the library's stamp; `None`
/// when the library cannot be read.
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A library of one game, `a`, whose square cover is a red PNG.
    fn library() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let cover = dir.path().join("a.png");
        image::RgbaImage::from_pixel(64, 64, image::Rgba([200, 0, 0, 255])).save(&cover).unwrap();
        let games = json!({"games": [{"app_name": "a", "title": "A", "runner": "sideload", "art_square": cover.to_str().unwrap()}]});
        heronite_data::json_store::write(&paths.sideload_library(), &games).unwrap();
        (dir, paths)
    }

    #[test]
    fn a_game_gets_its_cover_at_the_menu_size() {
        let (_dir, paths) = library();
        let icons = GameIcons::new(paths);
        // Not looked for yet: nothing, and nothing read.
        assert!(icons.get("a", 16).is_none());
        icons.prepare(&["a", "gone"]);
        let icon = icons.get("a", 16).expect("a picture");
        let expected = Icon::from_rgba(16, 16, [200, 0, 0, 255].repeat(16 * 16)).unwrap();
        assert_eq!(icon, expected);
        assert!(icons.get("a", 32).is_some());
        // A game not in the library has none.
        assert!(icons.get("gone", 16).is_none());
    }

    #[test]
    fn a_new_game_is_read_at_once_and_a_known_one_only_when_the_library_changed() {
        let (dir, paths) = library();
        let icons = GameIcons::new(paths.clone());
        icons.prepare(&["a"]);
        let stamp = icons.state().stamp.clone().expect("read");
        // Nothing changed: no reading.
        icons.prepare(&["a"]);
        assert!(!icons.state().reading);
        // `b` was never looked for: read before the menu opens.
        let cover = dir.path().join("b.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 200, 255])).save(&cover).unwrap();
        let games = json!({"games": [
            {"app_name": "a", "title": "A", "runner": "sideload"},
            {"app_name": "b", "title": "B", "runner": "sideload", "art_square": cover.to_str().unwrap()}
        ]});
        heronite_data::json_store::write(&paths.sideload_library(), &games).unwrap();
        assert!(stamp.changed_on_disk());
        icons.prepare(&["a", "b"]);
        assert!(icons.get("b", 16).is_some());
        // Read again with it: `a` lost its cover.
        assert!(icons.get("a", 16).is_none());
        assert!(!icons.state().stamp.clone().expect("read").changed_on_disk());
    }
}
