//! Inotify watch on the folders a running game writes saves into: the paths
//! changed while it runs are extra evidence for the learned locations after
//! the session ends (P4, optional via `saves.realtimeLearning`).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use notify::{EventKind, RecursiveMode, Watcher};

use super::backup::SavesGame;
use super::roots::{self, GameRoots};
use super::SavesEnv;

/// Stops before joining the watcher thread.
const POLL: Duration = Duration::from_millis(150);

/// A running inotify watch; [`Self::stop`] returns every changed file path.
pub struct SessionWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<Vec<PathBuf>>>,
}

fn watch_dirs(roots: &GameRoots) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(prefix) = roots.prefix.as_deref().map(Path::new) {
        if let Some(user) = roots::wine_user(prefix, None) {
            let user_dir = prefix.join("drive_c").join("users").join(&user);
            for cand in super::scan::PREFIX_USER_DIRS {
                let dir = user_dir.join(cand);
                if dir.is_dir() {
                    dirs.push(dir);
                }
            }
            let standard = user_dir.clone();
            for (_, dir) in super::wine::known_folders(prefix, &user) {
                if dir.is_dir() && !dir.starts_with(&standard) {
                    dirs.push(dir);
                }
            }
        }
        // Shared prefix folders are watched during the session too: a write
        // there while this game runs is attributed to it.
        for (_, dir) in roots::prefix_shared_dirs(prefix) {
            dirs.push(dir);
        }
    }
    if let Some(install) = roots.install.as_deref().map(Path::new) {
        if install.is_dir() {
            dirs.push(install.to_path_buf());
        }
    }
    if let (Some(userdata), Some(id)) = (roots.userdata.as_deref(), roots.steam_app_id.as_deref()) {
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(accounts) = fs::read_dir(userdata) {
                for account in accounts.filter_map(Result::ok) {
                    let dir = account.path().join(id);
                    if dir.is_dir() {
                        dirs.push(dir);
                    }
                }
            }
        }
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

impl SessionWatcher {
    /// Starts watching the game's folders on a background thread. `None`
    /// when there is nothing to watch or inotify refuses every folder.
    pub fn start(env: &SavesEnv, game: &SavesGame) -> Option<Self> {
        let roots = roots::game_roots(env, game);
        Self::start_for_roots(&roots)
    }

    /// Watches the folders of already-resolved roots.
    pub fn start_for_roots(roots: &GameRoots) -> Option<Self> {
        let dirs = watch_dirs(roots);
        if dirs.is_empty() {
            return None;
        }
        let (tx, rx) = mpsc::channel::<notify::Result<notify::Event>>();
        let mut watcher = notify::recommended_watcher(move |ev| {
            let _ = tx.send(ev);
        })
        .ok()?;
        let mut watched = 0usize;
        for dir in &dirs {
            match watcher.watch(dir, RecursiveMode::Recursive) {
                Ok(()) => watched += 1,
                Err(e) => log::debug!("saves watch: not watching {}: {e}", dir.display()),
            }
        }
        if watched == 0 {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let handle = std::thread::Builder::new().name("saves-watch".into()).spawn(move || {
            // Keep the watcher alive for the whole loop; dropping it ends inotify.
            let _watcher = watcher;
            let mut changed: HashSet<PathBuf> = HashSet::new();
            while !stop_thread.load(Ordering::Relaxed) {
                match rx.recv_timeout(POLL) {
                    Ok(Ok(ev)) => {
                        if matches!(ev.kind, EventKind::Access(_)) {
                            continue;
                        }
                        for path in ev.paths {
                            if !path.is_dir() {
                                changed.insert(path);
                            }
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            changed.into_iter().collect()
        });
        match handle {
            Ok(handle) => Some(Self { stop, handle: Some(handle) }),
            Err(e) => {
                log::warn!("saves watch: cannot start thread: {e}");
                None
            }
        }
    }

    /// Stops the watch and returns the files changed while it ran.
    pub fn stop(mut self) -> Vec<PathBuf> {
        self.stop.store(true, Ordering::Relaxed);
        self.handle.take().and_then(|h| h.join().ok()).unwrap_or_default()
    }
}

impl Drop for SessionWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_a_file_changed_while_watching() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("prefix/drive_c/users/steamuser/Documents/Game");
        fs::create_dir_all(&save).unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let _ = (&paths, SavesEnv::new(&paths, &heronite_launch::SystemProbe));
        let roots = GameRoots {
            prefix: Some(dir.path().join("prefix").to_string_lossy().into_owned()),
            install: None,
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: true,
            windows_game: true,
        };
        let Some(watcher) = SessionWatcher::start_for_roots(&roots) else {
            // No inotify available in this environment.
            return;
        };
        std::thread::sleep(Duration::from_millis(100));
        let file = save.join("slot1.sav");
        fs::write(&file, b"save").unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let changed = watcher.stop();
        assert!(changed.iter().any(|p| p.ends_with("slot1.sav")), "expected the new save file to be reported, got {changed:?}");
    }

    #[test]
    fn watch_dirs_covers_prefix_user_folders_install_and_numeric_steam_userdata() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let user = prefix.join("drive_c/users/steamuser");
        fs::create_dir_all(user.join("Documents/Game")).unwrap();
        fs::create_dir_all(user.join("AppData/Roaming")).unwrap();
        fs::create_dir_all(user.join("Saved Games")).unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(&install).unwrap();
        let userdata = dir.path().join("userdata");
        fs::create_dir_all(userdata.join("111/123/remote")).unwrap();
        fs::create_dir_all(userdata.join("222/123")).unwrap();
        fs::create_dir_all(userdata.join("111/999")).unwrap();

        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: Some(userdata.to_string_lossy().into_owned()),
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: Some("123".into()),
            dedicated_prefix: true,
            windows_game: true,
        };
        let dirs = watch_dirs(&roots);
        let has = |p: PathBuf| dirs.iter().any(|d| d == &p);
        assert!(has(user.join("Documents")));
        assert!(has(user.join("AppData/Roaming")));
        assert!(has(user.join("Saved Games")));
        assert!(has(install.clone()));
        assert!(has(userdata.join("111/123")));
        assert!(has(userdata.join("222/123")));
        assert!(!has(userdata.join("111/999")));
        assert!(!has(user.join("AppData/Local")), "missing folders are not watched");
        let mut sorted = dirs.clone();
        sorted.sort();
        assert_eq!(dirs, sorted, "watch_dirs output must be sorted");
        assert_eq!(dirs.len(), 6, "found folders are deduplicated: {dirs:?}");
    }

    #[test]
    fn watch_dirs_ignores_non_numeric_app_ids_and_start_needs_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let userdata = dir.path().join("userdata");
        fs::create_dir_all(userdata.join("111/abc")).unwrap();
        let roots =
            GameRoots { userdata: Some(userdata.to_string_lossy().into_owned()), steam_app_id: Some("abc".into()), ..Default::default() };
        assert!(watch_dirs(&roots).is_empty());
        let empty = GameRoots { home: dir.path().join("home").to_string_lossy().into_owned(), ..Default::default() };
        assert!(SessionWatcher::start_for_roots(&empty).is_none());
        let userdata_str = userdata.to_string_lossy().into_owned();
        assert!(watch_dirs(&GameRoots { userdata: Some(userdata_str.clone()), steam_app_id: Some(String::new()), ..Default::default() })
            .is_empty());
        assert!(watch_dirs(&GameRoots { userdata: Some(userdata_str), steam_app_id: None, ..Default::default() }).is_empty());
    }

    #[test]
    fn watcher_returns_empty_without_changes_and_ignores_directories() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(&install).unwrap();
        let roots = GameRoots { install: Some(install.to_string_lossy().into_owned()), ..Default::default() };
        let Some(watcher) = SessionWatcher::start_for_roots(&roots) else {
            // No inotify available in this environment.
            return;
        };
        std::thread::sleep(Duration::from_millis(100));
        fs::create_dir_all(install.join("subdir")).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        let changed = watcher.stop();
        assert!(changed.is_empty(), "directories must not be reported, got {changed:?}");
    }

    #[test]
    fn watch_dirs_include_public_and_programdata_when_present() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let public = prefix.join("drive_c/users/Public/Documents");
        let program_data = prefix.join("drive_c/ProgramData");
        fs::create_dir_all(&public).unwrap();
        fs::create_dir_all(&program_data).unwrap();
        let roots = GameRoots { prefix: Some(prefix.to_string_lossy().into_owned()), ..Default::default() };
        let dirs = watch_dirs(&roots);
        assert!(dirs.iter().any(|d| d == &prefix.join("drive_c/users/Public")));
        assert!(dirs.iter().any(|d| d == &program_data));
    }

    #[test]
    fn watcher_reports_files_changed_in_the_install_folder() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(&install).unwrap();
        let roots = GameRoots { install: Some(install.to_string_lossy().into_owned()), ..Default::default() };
        let Some(watcher) = SessionWatcher::start_for_roots(&roots) else {
            // No inotify available in this environment.
            return;
        };
        std::thread::sleep(Duration::from_millis(100));
        fs::write(install.join("save.dat"), b"data").unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let changed = watcher.stop();
        assert!(changed.iter().any(|p| p.ends_with("save.dat")), "expected save.dat, got {changed:?}");
    }
}
