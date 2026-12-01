//! `--ext-dev <folder>` (repeatable): extensions worked on from their
//! folders, the way `--theme-dev` does for a theme. Each folder is read and
//! registered as it is (no install, no digest), after the installed ones
//! and in place of an installed copy of the same id; its process starts
//! like an installed one's. When a file under it changes (once things
//! settle) it is read again, the old process is stopped and the new one
//! hears `library.loaded` / `startup` again; a folder that no longer reads
//! keeps the running version and says why.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::*;
use heronite_ext::ExtManager;

use super::{lifecycle, ExtensionsEvent, ExtensionsService};

/// The folders asked for on the command line, set before the service starts.
static FOLDERS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Remembers the `--ext-dev` folders; the service registers them once the
/// installed extensions are read.
pub fn set_dev_folders(dirs: Vec<PathBuf>) {
    *FOLDERS.lock().unwrap_or_else(|e| e.into_inner()) = dirs;
}

/// The `--ext-dev` folders.
pub fn dev_folders() -> Vec<PathBuf> {
    folders()
}

pub(super) fn folders() -> Vec<PathBuf> {
    FOLDERS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Registers each folder (blocking: the loader's worker thread). Gives the
/// ids that registered and, for the others, why not.
pub(super) fn register_all(manager: &ExtManager, dirs: &[PathBuf]) -> (Vec<(String, PathBuf)>, Vec<String>) {
    let (mut ok, mut problems) = (Vec::new(), Vec::new());
    for dir in dirs {
        match manager.register_dev(dir) {
            Ok(m) => {
                log::info!("working on the extension folder {}: {} {}", dir.display(), m.id, m.version);
                ok.push((m.id, dir.clone()));
            }
            Err(e) => {
                log::warn!("extension folder {}: {e}", dir.display());
                problems.push(format!("The extension folder {} does not read: {e}", dir.display()));
            }
        }
    }
    (ok, problems)
}

/// Stops a folder's watcher when dropped.
pub(super) struct DevWatch {
    stop: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for DevWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl ExtensionsService {
    /// Watches the folder of development extension `id`.
    pub(super) fn watch_dev(&mut self, id: String, dir: PathBuf, cx: &mut Context<Self>) {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = unbounded::<()>();
        let thread_stop = stop.clone();
        let watched = dir.clone();
        let spawned = std::thread::Builder::new()
            .name("ext-dev-watch".into())
            .spawn(move || crate::services::themes::watch_folder(&watched, &tx, &thread_stop));
        if let Err(e) = spawned {
            log::warn!("watching the extension folder {}: {e}", dir.display());
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                if this.update(cx, |s, cx| s.reload_dev(&id, cx)).is_err() {
                    break;
                }
            }
        });
        self.dev_watches.push(DevWatch { stop, _task: task });
    }

    /// Reads development extension `id`'s folder again and restarts it.
    pub fn reload_dev(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(manager) = self.manager.clone() else { return };
        let (library_seen, startup_sent) = (self.library_seen, self.startup_sent);
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let m = manager.reload_dev(&id).map_err(|e| format!("{id}: {e}"))?;
                    lifecycle::catch_up(&manager, &m, library_seen, startup_sent);
                    Ok::<_, String>(m.name)
                })
                .await;
            this.update(cx, |s, cx| {
                match outcome {
                    Ok(name) => {
                        log::info!("extension folder reloaded: {name}");
                        cx.emit(ExtensionsEvent::Notice(format!("{name} was reloaded from its folder")));
                    }
                    Err(e) => {
                        log::warn!("extension folder: {e}");
                        cx.emit(ExtensionsEvent::Notice(format!("The extension folder does not read: {e}")));
                    }
                }
                s.refresh_installed(cx);
            })
            .ok();
        })
        .detach();
    }
}
