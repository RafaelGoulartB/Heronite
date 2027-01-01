use std::path::Path;

use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_data::{game_config, store_folders};
use heronite_i18n::{tr, trn};
use heronite_launch::itch_launcher;
use heronite_launch::store_launcher::{Stamp, StoreLauncher};

use super::{Downloads, DownloadsEvent, Store};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scan {
    Manual,
    Automatic,
    RefreshLinks,
    /// The games the app itself lists, when it is chosen in place of butler.
    App,
}

/// What was last read of the itch app's list of installed games.
#[derive(Clone, Default)]
pub(super) struct Seen {
    stamp: Option<Stamp>,
    /// A game of it was not on any drive here.
    waiting: bool,
}

/// How many games were found; `None`: nothing changed.
fn look(paths: &DataPaths, scan: Scan, seen: &mut Seen) -> anyhow::Result<Option<usize>> {
    use heronite_itch::itch_app;

    match scan {
        Scan::RefreshLinks => itch_app::refresh(paths).map(|changed| changed.then_some(0)),
        Scan::App => {
            StoreLauncher::Itch.available();
            let db = itch_launcher::database();
            let stamp = Some(db.as_deref().map(Stamp::of).unwrap_or_default());
            let same = seen.stamp == stamp;
            let Some(db) = db.filter(|_| !same || seen.waiting) else {
                let changed = itch_app::refresh(paths)?;
                if !same {
                    heronite_itch::library::write_library(paths)?;
                }
                *seen = Seen { stamp, waiting: false };
                return Ok((changed || !same).then_some(0));
            };
            let done = itch_app::follow_app(paths, &db, !same)?;
            *seen = Seen { stamp, waiting: done.waiting };
            Ok((!same || done.changed || done.added > 0).then_some(done.added))
        }
        Scan::Manual | Scan::Automatic => {
            let home = crate::env::home().unwrap_or_default();
            let settings = game_config::load_global(paths, &home);
            let folder = store_folders::install_dir(&settings, store_folders::ITCH, &home);
            let root = Path::new(&folder);
            if scan == Scan::Automatic {
                itch_app::scan_if_available(paths, root).map(Some)
            } else {
                itch_app::scan(paths, root).map(Some)
            }
        }
    }
}

impl Downloads {
    pub fn itch_scanning(&self) -> bool {
        self.itch_scanning
    }

    pub fn itch_scan_folder(&mut self, automatic: bool, cx: &mut Context<Self>) {
        self.itch_scan(if automatic { Scan::Automatic } else { Scan::Manual }, cx);
    }

    pub(super) fn itch_refresh_links(&mut self, cx: &mut Context<Self>) {
        let chosen = self.uses_launcher(StoreLauncher::Itch);
        self.itch_scan(if chosen { Scan::App } else { Scan::RefreshLinks }, cx);
    }

    /// Back from the chosen itch app: what it installed, updated or removed meanwhile.
    pub(super) fn recheck_itch_app(&mut self, cx: &mut Context<Self>) {
        self.itch_scan(Scan::App, cx);
    }

    /// A folder change during a scan schedules one more pass, with the latest settings.
    fn itch_scan(&mut self, scan: Scan, cx: &mut Context<Self>) {
        if !Store::Itch.available() || !crate::services::store_libraries::enabled(Store::Itch.source(), cx) {
            return;
        }
        if self.itch_scanning {
            if scan != Scan::RefreshLinks && (scan != Scan::App || self.itch_rescan.is_none()) {
                self.itch_rescan = Some(scan);
            }
            return;
        }
        self.itch_scanning = true;
        cx.notify();
        let paths = self.data_paths.clone();
        let mut seen = self.itch_app_seen.clone();
        cx.spawn(async move |this, cx| {
            let (result, seen) = cx
                .background_spawn(async move {
                    let result = look(&paths, scan, &mut seen);
                    (result, seen)
                })
                .await;
            this.update(cx, |this, cx| {
                if scan == Scan::App {
                    this.itch_app_seen = seen;
                }
                this.itch_scanning = false;
                match result {
                    Ok(None) => {}
                    Ok(Some(n)) => {
                        this.store_reload_local(Store::Itch, cx);
                        this.emit(cx, DownloadsEvent::LibraryChanged);
                        if scan == Scan::Manual || n > 0 {
                            let message = if n == 0 {
                                tr!("No playable itch games found in this folder.").to_string()
                            } else {
                                trn!(n, "Found {n} game installed by the itch app", "Found {n} games installed by the itch app")
                            };
                            this.toast(cx, message, false);
                        }
                    }
                    Err(err) if scan != Scan::Manual => log::warn!("itch: scanning the install folder: {err:#}"),
                    Err(err) => this.toast(cx, tr!("Could not scan the itch.io folder ({error})", error = format!("{err:#}")), true),
                }
                if let Some(next) = this.itch_rescan.take() {
                    this.itch_scan(next, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
