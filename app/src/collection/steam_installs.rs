//! The Collection follows Steam's installs and uninstalls as they happen
//! (`services::steam_watch`): when Steam's files change, and when the window
//! becomes active again (for a library the watch cannot follow; at most once
//! per [`RECHECK_COOLDOWN`]), the install states are read again, off the UI
//! thread, and the library reloads when they changed.

use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui_kit::*;

use super::emulation::refresh_install_states;
use super::CollectionView;
use crate::services::game_folders::steam_locator;
use crate::services::steam_watch::{steam_folders, SteamWatch, QUIET};

/// The window becoming active reads the install states at most this often.
/// It is only for a library the watch cannot follow, and the read goes
/// through every local game (Steam or not), while a desktop whose focus
/// follows the mouse makes the window active on every pass of the pointer.
const RECHECK_COOLDOWN: Duration = Duration::from_secs(30);

impl CollectionView {
    /// Starts the watch on Steam's libraries (one of the idle jobs). It ends
    /// with the Collection.
    pub(super) fn watch_steam_installs(&mut self, cx: &mut Context<Self>) {
        let paths = self.data_paths.clone();
        let (watch, mut changed) = SteamWatch::start(move || steam_folders(&steam_locator(&paths)), QUIET);
        self.steam_watch = Some(watch);
        cx.spawn(async move |this, cx| {
            while let Some(files) = changed.next().await {
                if this.update(cx, |this, cx| this.refresh_steam_installs(Some(files), cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The window is active again: the watch looks for Steam's libraries
    /// again (a drive plugged in), and the install states are read again
    /// unless the last time was less than [`RECHECK_COOLDOWN`] ago.
    pub(super) fn recheck_steam_installs(&mut self, cx: &mut Context<Self>) {
        let Some(watch) = &self.steam_watch else { return };
        log::debug!("Window active again: reading Steam's libraries again");
        watch.rescan();
        if self.steam_recheck.is_some_and(|at| at.elapsed() < RECHECK_COOLDOWN) {
            return;
        }
        self.steam_recheck = Some(Instant::now());
        self.refresh_steam_installs(None, cx);
    }

    /// Reads the install states again and reloads the library when they
    /// changed. `files`: the Steam files whose change asked for it.
    fn refresh_steam_installs(&mut self, files: Option<Vec<String>>, cx: &mut Context<Self>) {
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            if !cx.background_spawn(async move { refresh_install_states(&paths) }).await {
                return;
            }
            match files {
                Some(files) => log::info!("Steam's {} changed: install states updated", files.join(", ")),
                None => log::info!("Window active again: install states updated"),
            }
            this.update(cx, |this, cx| this.reload(cx)).ok();
        })
        .detach();
    }
}
