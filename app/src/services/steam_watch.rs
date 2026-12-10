//! Steam's installs and uninstalls as they happen. Steam keeps one
//! `appmanifest_<id>.acf` per game in the `steamapps` folder of the library
//! that holds it: written when an install starts, rewritten as it goes and
//! when it ends, deleted on uninstall. `libraryfolders.vdf`, there too, lists
//! the libraries. A thread watches those folders and says when such a file
//! changed, so the Collection reads the install states again, whether the
//! install was asked from Heronite (which only hands it to Steam) or done in
//! the Steam client.
//!
//! The thread sleeps until the system reports a change: nothing runs while
//! Steam's files stay as they are. Only each `steamapps` folder itself is
//! watched, not what is under it: `common`, `downloading`, `shadercache` and
//! `compatdata` hold whole games, and a watch there would follow every file a
//! download writes. A folder that cannot be watched is logged once and left
//! to the read the Collection does when its window becomes active again.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use heronite_launch::steam::SteamLocator;
use notify::{EventKind, RecursiveMode, Watcher};

/// Steam rewrites a manifest many times while it downloads: a change is told
/// once Steam's files stayed as they are for this long.
pub const QUIET: Duration = Duration::from_millis(1500);

/// A file of a `steamapps` folder that the watch follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SteamFile {
    /// `appmanifest_<id>.acf`: a game being installed, updated or uninstalled.
    Manifest,
    /// `libraryfolders.vdf`: a library added or removed.
    Libraries,
}

/// What `path` is to the watch, by its name (Steam's names, in any case).
fn steam_file(path: &Path) -> Option<SteamFile> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name == "libraryfolders.vdf" {
        return Some(SteamFile::Libraries);
    }
    let id = name.strip_prefix("appmanifest_")?.strip_suffix(".acf")?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(SteamFile::Manifest)
}

/// The Steam files an event is about, with their names. Reading a file does
/// not count: the Collection's refresh reads every manifest.
fn steam_files(ev: &notify::Event) -> Vec<(SteamFile, String)> {
    if matches!(ev.kind, EventKind::Access(_)) {
        return Vec::new();
    }
    ev.paths.iter().filter_map(|p| Some((steam_file(p)?, p.file_name()?.to_string_lossy().into_owned()))).collect()
}

/// The `steamapps` folders to watch: the one of each Steam install (where its
/// `libraryfolders.vdf` is) and of each library it lists, the ones that
/// exist (not a library on a drive that is not there), each once.
pub fn steam_folders(locator: &SteamLocator) -> Vec<PathBuf> {
    let installs = std::iter::once(locator.steam_path.clone()).chain(locator.installs());
    let mut seen = HashSet::new();
    installs
        .chain(locator.library_roots())
        .map(|root| root.join("steamapps"))
        .filter(|dir| dir.is_dir())
        .filter(|dir| seen.insert(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone())))
        .collect()
}

enum Msg {
    Event(notify::Result<notify::Event>),
    Rescan,
    Stop,
}

/// The watch on Steam's libraries; dropping it ends its thread.
pub struct SteamWatch {
    tx: mpsc::Sender<Msg>,
}

impl SteamWatch {
    /// Watches the folders `folders` gives ([`steam_folders`]), asked again
    /// when a `libraryfolders.vdf` changes and on [`Self::rescan`]. The
    /// receiver gets the names of the files that changed once Steam's files
    /// stayed as they are for `quiet`.
    pub fn start(folders: impl Fn() -> Vec<PathBuf> + Send + 'static, quiet: Duration) -> (Self, UnboundedReceiver<Vec<String>>) {
        let (tx, rx) = mpsc::channel();
        let (changed_tx, changed_rx) = unbounded();
        let events = tx.clone();
        let spawned = std::thread::Builder::new().name("steam-watch".into()).spawn(move || run(&rx, events, &folders, &changed_tx, quiet));
        if let Err(e) = spawned {
            log::warn!("watching Steam's libraries: {e}");
        }
        (Self { tx }, changed_rx)
    }

    /// Looks for Steam's libraries again: a drive plugged in, a watch that
    /// was refused or that went with its folder.
    pub fn rescan(&self) {
        let _ = self.tx.send(Msg::Rescan);
    }
}

impl Drop for SteamWatch {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
    }
}

/// The thread: watches, waits for a change to settle, tells it, until
/// [`Msg::Stop`] or nobody listens.
fn run(
    rx: &mpsc::Receiver<Msg>,
    events: mpsc::Sender<Msg>,
    folders: &dyn Fn() -> Vec<PathBuf>,
    changed: &UnboundedSender<Vec<String>>,
    quiet: Duration,
) {
    let mut watcher = match notify::recommended_watcher(move |ev| {
        let _ = events.send(Msg::Event(ev));
    }) {
        Ok(w) => w,
        Err(e) => {
            log::warn!("watching Steam's libraries: {e}");
            return;
        }
    };
    let mut watched = Watched::default();
    watched.set(&mut watcher, folders());
    // The files changed since the last report, and when the last one did.
    let mut names = BTreeSet::new();
    let mut libraries = false;
    let mut last: Option<Instant> = None;
    loop {
        let msg = match last {
            // Nothing pending: sleeps until the system reports something.
            None => rx.recv().ok(),
            Some(at) => match rx.recv_timeout((at + quiet).saturating_duration_since(Instant::now())) {
                Ok(msg) => Some(msg),
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    last = None;
                    // A library added in Steam is watched before the
                    // Collection reads the install states.
                    if std::mem::take(&mut libraries) {
                        watched.set(&mut watcher, folders());
                    }
                    let names: Vec<String> = std::mem::take(&mut names).into_iter().collect();
                    log::debug!("Steam's {} changed", names.join(", "));
                    if changed.unbounded_send(names).is_err() {
                        return;
                    }
                    continue;
                }
            },
        };
        match msg {
            None | Some(Msg::Stop) => return,
            Some(Msg::Rescan) => watched.set(&mut watcher, folders()),
            Some(Msg::Event(Ok(ev))) => {
                for (file, name) in steam_files(&ev) {
                    libraries |= file == SteamFile::Libraries;
                    names.insert(name);
                    last = Some(Instant::now());
                }
            }
            Some(Msg::Event(Err(e))) => log::debug!("watching Steam's libraries: {e}"),
        }
    }
}

/// The folders watched now, and those a watch was refused for (logged once).
#[derive(Default)]
struct Watched {
    folders: Vec<PathBuf>,
    refused: HashSet<PathBuf>,
}

impl Watched {
    /// Watches `wanted` instead. Each folder is watched anew: the watch of
    /// one that went away and came back (a drive unplugged and plugged in
    /// again) follows nothing any more.
    fn set(&mut self, watcher: &mut impl Watcher, wanted: Vec<PathBuf>) {
        let before = std::mem::take(&mut self.folders);
        for dir in &before {
            let _ = watcher.unwatch(dir);
        }
        for dir in wanted {
            match watcher.watch(&dir, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    self.refused.remove(&dir);
                    self.folders.push(dir);
                }
                Err(e) => {
                    if self.refused.insert(dir.clone()) {
                        log::info!("Cannot watch the Steam library {}: {e}; it is read again when the window is active", dir.display());
                    }
                }
            }
        }
        if self.folders != before {
            let list: Vec<String> = self.folders.iter().map(|d| d.display().to_string()).collect();
            log::info!("Watching Steam's libraries for installs and uninstalls: {}", list.join(", "));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use notify::event::{AccessKind, AccessMode, CreateKind, ModifyKind, RenameMode};
    use notify::Event;

    use super::*;

    const TEST_QUIET: Duration = Duration::from_millis(200);
    /// How long a change may take to be told: generous, for busy machines.
    const WAIT: Duration = Duration::from_secs(10);

    fn vdf_path(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"")
    }

    fn library_folders(libraries: &[&Path]) -> String {
        let mut text = String::from("\"libraryfolders\"\n{\n");
        for (i, lib) in libraries.iter().enumerate() {
            text.push_str(&format!("\t\"{i}\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n", vdf_path(lib)));
        }
        text.push_str("}\n");
        text
    }

    fn manifest(id: &str, flags: u32) -> String {
        format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"Game {id}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n}}\n")
    }

    /// A Steam install at `<dir>/Steam` whose `libraryfolders.vdf` lists
    /// `libraries` (itself first), and its locator.
    fn steam_install(dir: &Path, libraries: &[&Path]) -> SteamLocator {
        let steam = dir.join("Steam");
        fs::create_dir_all(steam.join("config")).unwrap();
        fs::create_dir_all(steam.join("steamapps")).unwrap();
        let mut all = vec![steam.as_path()];
        all.extend_from_slice(libraries);
        fs::write(steam.join("steamapps/libraryfolders.vdf"), library_folders(&all)).unwrap();
        SteamLocator { home: dir.to_path_buf(), steam_path: steam, system_roots: Vec::new(), platform_roots: Vec::new() }
    }

    /// The next report within `wait`.
    fn next(rx: &mut UnboundedReceiver<Vec<String>>, wait: Duration) -> Option<Vec<String>> {
        let until = Instant::now() + wait;
        loop {
            if let Ok(names) = rx.try_recv() {
                return Some(names);
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits until the thread watches: rewrites `libraryfolders.vdf` as it
    /// is until that is told. A slow machine may tell a write only after the
    /// next one was made, and then that one too: the reports are let through
    /// until none came for a while, so the test starts with none pending.
    fn wait_until_watching(rx: &mut UnboundedReceiver<Vec<String>>, steamapps: &Path) {
        let vdf = steamapps.join("libraryfolders.vdf");
        let text = fs::read_to_string(&vdf).unwrap();
        for _ in 0..20 {
            fs::write(&vdf, &text).unwrap();
            if next(rx, Duration::from_millis(500)).is_some() {
                while next(rx, TEST_QUIET * 5).is_some() {}
                return;
            }
        }
        panic!("the watch never started");
    }

    fn names(list: &[&str]) -> Option<Vec<String>> {
        Some(list.iter().map(|s| s.to_string()).collect())
    }

    /// Makes one change to a file and says whether it took less than
    /// `TEST_QUIET / 2`. The system may report one change as several events
    /// (on Windows, a write is a few): a runner that stalls between two of
    /// them for `TEST_QUIET` has the watch rightly tell the change twice.
    fn quick(change: impl FnOnce() -> std::io::Result<()>) -> bool {
        let at = Instant::now();
        change().unwrap();
        at.elapsed() < TEST_QUIET / 2
    }

    /// The next report is `expected`, and none follows it when the changes
    /// were made at pace (`paced`, see [`quick`]); when they were not, the
    /// same files told again are let through.
    fn told_once(rx: &mut UnboundedReceiver<Vec<String>>, expected: &[&str], paced: bool, what: &str) {
        assert_eq!(next(rx, WAIT), names(expected), "{what}");
        while let Some(again) = next(rx, TEST_QUIET * 3) {
            assert!(!paced, "{what}: told again, {again:?}");
            assert_eq!(Some(again), names(expected), "{what}: told again");
        }
    }

    #[test]
    fn manifests_and_the_library_list_count_other_files_do_not() {
        assert_eq!(steam_file(Path::new("/s/steamapps/appmanifest_620.acf")), Some(SteamFile::Manifest));
        assert_eq!(steam_file(Path::new("/s/steamapps/AppManifest_620.ACF")), Some(SteamFile::Manifest));
        assert_eq!(steam_file(Path::new("/s/steamapps/libraryfolders.vdf")), Some(SteamFile::Libraries));
        for other in ["appmanifest_620.acf.tmp", "appmanifest_.acf", "appmanifest_abc.acf", "common", "downloading", "notes.txt"] {
            assert_eq!(steam_file(&Path::new("/s/steamapps").join(other)), None, "{other}");
        }

        let file = PathBuf::from("/s/steamapps/appmanifest_620.acf");
        let event = |kind| Event::new(kind).add_path(file.clone());
        assert!(steam_files(&event(EventKind::Access(AccessKind::Open(AccessMode::Any)))).is_empty(), "a read");
        assert!(steam_files(&event(EventKind::Access(AccessKind::Close(AccessMode::Write)))).is_empty());
        assert_eq!(steam_files(&event(EventKind::Create(CreateKind::File))), [(SteamFile::Manifest, "appmanifest_620.acf".to_string())]);
        assert_eq!(steam_files(&event(EventKind::Remove(notify::event::RemoveKind::File))).len(), 1);
        // Written to a temporary file, then renamed over the manifest.
        let renamed = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(PathBuf::from("/s/steamapps/appmanifest_620.acf.tmp"))
            .add_path(file.clone());
        assert_eq!(steam_files(&renamed), [(SteamFile::Manifest, "appmanifest_620.acf".to_string())]);
    }

    #[test]
    fn every_library_that_exists_is_watched_once() {
        let dir = tempfile::tempdir().unwrap();
        let second = dir.path().join("SteamLibrary");
        fs::create_dir_all(second.join("steamapps")).unwrap();
        // A drive that is not there, and a library without its folder yet.
        let unplugged = dir.path().join("unplugged/SteamLibrary");
        let empty = dir.path().join("Empty");
        fs::create_dir_all(&empty).unwrap();
        let locator = steam_install(dir.path(), &[&second, &unplugged, &empty]);
        let folders = steam_folders(&locator);
        assert_eq!(folders, [locator.steam_path.join("steamapps"), second.join("steamapps")]);
    }

    #[test]
    fn manifests_written_rewritten_and_deleted_are_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let locator = steam_install(dir.path(), &[]);
        let steamapps = locator.steam_path.join("steamapps");
        // A library holds games already: their folders are not watched.
        let game = steamapps.join("common/Portal 2");
        let download = steamapps.join("downloading/620");
        for folder in [&game, &download] {
            fs::create_dir_all(folder).unwrap();
        }
        let (watch, mut rx) = SteamWatch::start(move || steam_folders(&locator), TEST_QUIET);
        wait_until_watching(&mut rx, &steamapps);

        let file = steamapps.join("appmanifest_620.acf");
        let paced = quick(|| fs::write(&file, manifest("620", 1026)));
        told_once(&mut rx, &["appmanifest_620.acf"], paced, "created");

        // A download rewrites it many times, for longer than TEST_QUIET in
        // all: told once it settles. At pace when each write ended within
        // TEST_QUIET / 2 of the start of the one before.
        let mut paced = true;
        let mut previous = Instant::now();
        for flags in [1026, 1026, 1026, 1026, 1026, 4] {
            let at = Instant::now();
            fs::write(&file, manifest("620", flags)).unwrap();
            paced &= previous.elapsed() < TEST_QUIET / 2;
            previous = at;
            std::thread::sleep(TEST_QUIET / 4);
        }
        told_once(&mut rx, &["appmanifest_620.acf"], paced, "rewritten");

        // What Steam writes under `steamapps` and other files do not count.
        fs::write(game.join("portal2.bin"), "x").unwrap();
        fs::write(game.join("appmanifest_1.acf"), manifest("1", 4)).unwrap();
        fs::write(download.join("chunk"), "x").unwrap();
        fs::create_dir_all(steamapps.join("shadercache/620")).unwrap();
        fs::write(steamapps.join("notes.txt"), "x").unwrap();
        fs::write(steamapps.join("appmanifest_620.acf.tmp"), "x").unwrap();
        assert_eq!(next(&mut rx, TEST_QUIET * 5), None, "other files");

        let paced = quick(|| fs::remove_file(&file));
        told_once(&mut rx, &["appmanifest_620.acf"], paced, "deleted, and nothing else pending");

        // Dropped: the thread ends, and with it the channel.
        drop(watch);
        let until = Instant::now() + WAIT;
        while !rx.try_recv().is_err_and(|e| e.is_closed()) {
            assert!(Instant::now() < until, "the thread did not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_library_added_in_steam_is_watched() {
        let dir = tempfile::tempdir().unwrap();
        let second = dir.path().join("SteamLibrary");
        fs::create_dir_all(second.join("steamapps")).unwrap();
        let locator = steam_install(dir.path(), &[]);
        let steam = locator.steam_path.clone();
        let steamapps = steam.join("steamapps");
        let (_watch, mut rx) = SteamWatch::start(move || steam_folders(&locator), TEST_QUIET);
        wait_until_watching(&mut rx, &steamapps);

        // Not a library of Steam's yet: not followed.
        let file = second.join("steamapps/appmanifest_570.acf");
        fs::write(&file, manifest("570", 4)).unwrap();
        let paced = quick(|| fs::write(steamapps.join("libraryfolders.vdf"), library_folders(&[&steam, &second])));
        told_once(&mut rx, &["libraryfolders.vdf"], paced, "the library list");

        fs::write(&file, manifest("570", 6)).unwrap();
        assert_eq!(next(&mut rx, WAIT), names(&["appmanifest_570.acf"]), "the new library is watched");
    }
}
