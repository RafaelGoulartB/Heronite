use std::path::Path;

use gpui_kit::*;
use heronite_data::{game_config, store_folders};
use heronite_i18n::{tr, trn};

use super::{Downloads, DownloadsEvent, Store};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scan {
    Manual,
    Automatic,
    RefreshLinks,
}

impl Downloads {
    pub fn itch_scanning(&self) -> bool {
        self.itch_scanning
    }

    pub fn itch_scan_folder(&mut self, automatic: bool, cx: &mut Context<Self>) {
        self.itch_scan(if automatic { Scan::Automatic } else { Scan::Manual }, cx);
    }

    pub(super) fn itch_refresh_links(&mut self, cx: &mut Context<Self>) {
        self.itch_scan(Scan::RefreshLinks, cx);
    }

    /// A folder change during a scan schedules one more pass, with the latest settings.
    fn itch_scan(&mut self, scan: Scan, cx: &mut Context<Self>) {
        if !Store::Itch.available() || !crate::services::store_libraries::enabled(Store::Itch.source(), cx) {
            return;
        }
        if self.itch_scanning {
            if scan != Scan::RefreshLinks {
                self.itch_rescan = Some(scan);
            }
            return;
        }
        self.itch_scanning = true;
        cx.notify();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if scan == Scan::RefreshLinks {
                        return heronite_itch::itch_app::refresh(&paths).map(|changed| changed.then_some(0));
                    }
                    let home = crate::env::home().unwrap_or_default();
                    let settings = game_config::load_global(&paths, &home);
                    let folder = store_folders::install_dir(&settings, store_folders::ITCH, &home);
                    let root = Path::new(&folder);
                    if scan == Scan::Automatic {
                        heronite_itch::itch_app::scan_if_available(&paths, root).map(Some)
                    } else {
                        heronite_itch::itch_app::scan(&paths, root).map(Some)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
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
