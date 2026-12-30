//! The DLC of the account's Steam games: kept from the client, read again for the game on screen.

use std::time::Duration;

use gpui_kit::*;
use heronite_data::steam_dlc::{self, SteamDlc, SteamDlcFile};
use heronite_data::steam_owned::SteamOwnedFile;
use heronite_data::DataPaths;
use heronite_launch::steam::installed_dlc_ids;
use heronite_steam::LibraryAccess;

use super::{steam, SteamLibrary, SteamLibraryEvent};

/// Right after it starts, the client knows the library but no game's details: asked again this often, this many times.
const RETRY: Duration = Duration::from_secs(15);
const TRIES: usize = 5;

/// The DLC of the game `app_id` as last read, in the order they show. Blocking.
pub fn cached(paths: &DataPaths, app_id: &str, title: &str, game_installed: bool) -> Vec<SteamDlc> {
    let mut dlc = SteamDlcFile::read(paths).games.remove(app_id).unwrap_or_default();
    if dlc.is_empty() {
        return dlc;
    }
    if game_installed {
        let locator = crate::services::game_folders::steam_locator(paths);
        if let Some(on_disk) = installed_dlc_ids(&locator, app_id) {
            steam_dlc::match_installed(&mut dlc, &on_disk);
        }
    }
    steam_dlc::sort(&mut dlc, title, game_installed);
    dlc
}

/// Reads the DLC of `app_ids` from the client; whether any changed. Blocking.
fn read(paths: &DataPaths, app_ids: &[String]) -> anyhow::Result<bool> {
    let games = heronite_steam::dlc::read(&steam(paths).client, app_ids)?;
    steam_dlc::save(paths, games)
}

impl SteamLibrary {
    /// Reads the DLC of every game of the library, quietly.
    pub(super) fn read_all_dlc(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.dlc_reading, true) {
            return;
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let mut result = Ok(false);
            for attempt in 0..TRIES {
                if attempt > 0 {
                    cx.background_executor().timer(RETRY).await;
                }
                if !this.update(cx, |this, _| this.client_enabled()).unwrap_or(false) {
                    break;
                }
                let paths = paths.clone();
                result = cx
                    .background_spawn(async move {
                        let owned = SteamOwnedFile::read(&paths);
                        let ids: Vec<String> = owned.games.into_iter().chain(owned.family).map(|g| g.app_id).collect();
                        read(&paths, &ids)
                    })
                    .await;
                if result.is_ok() {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.dlc_reading = false;
                match result {
                    Ok(changed) => {
                        this.dlc_read = true;
                        if changed {
                            cx.emit(SteamLibraryEvent::Dlc);
                        }
                    }
                    Err(e) => log::info!("Steam DLC: {e:#}"),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the DLC of one game again, when the client can be read.
    pub fn refresh_dlc(&mut self, app_id: &str, cx: &mut Context<Self>) {
        if !self.client_enabled() || self.access != Some(LibraryAccess::Ready) {
            return;
        }
        let (paths, ids) = (self.paths.clone(), vec![app_id.to_string()]);
        cx.spawn(async move |this, cx| {
            let changed = cx.background_spawn(async move { read(&paths, &ids) }).await;
            if let Ok(true) = changed {
                this.update(cx, |_, cx| cx.emit(SteamLibraryEvent::Dlc)).ok();
            }
        })
        .detach();
    }
}
