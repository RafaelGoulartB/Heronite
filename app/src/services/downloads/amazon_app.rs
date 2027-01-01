use gpui_kit::*;
use heronite_amazon::amazon_app;
use heronite_amazon::cmd::Nile;
use heronite_i18n::{tr, trn};
use heronite_launch::store_launcher::{Stamp, StoreLauncher};

use super::{Downloads, DownloadsEvent, Store};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Manual,
    AfterLogin,
    /// Back from the chosen app: only says what it added.
    Recheck,
}

impl Downloads {
    /// Whether games of the Amazon Games app are being brought in.
    pub fn amazon_app_importing(&self) -> bool {
        self.amazon_app_importing
    }

    /// Brings in the games of the Amazon Games app that are in the library and not installed yet.
    pub fn amazon_import_app_games(&mut self, quiet: bool, cx: &mut Context<Self>) {
        self.amazon_look_in_app(if quiet { Look::AfterLogin } else { Look::Manual }, cx);
    }

    /// Back from the Amazon Games app: what it installed, moved or removed meanwhile.
    pub(super) fn recheck_amazon_app(&mut self, cx: &mut Context<Self>) {
        // nile writes its list of installed games too.
        if self.busy.is_empty() && self.snapshot.queue.is_empty() && !self.store(Store::Amazon).refreshing {
            self.amazon_look_in_app(Look::Recheck, cx);
        }
    }

    fn amazon_look_in_app(&mut self, look: Look, cx: &mut Context<Self>) {
        if !crate::services::store_libraries::enabled(Store::Amazon.source(), cx)
            || self.amazon_app_importing
            || !self.store(Store::Amazon).account.logged_in
        {
            return;
        }
        let Some(db) = amazon_app::database() else {
            if look == Look::Manual {
                self.toast(cx, tr!("The Amazon Games app was not found on this PC"), true);
            }
            return;
        };
        // With nile chosen its list only grows, as the user asks.
        let chosen = self.uses_launcher(StoreLauncher::Amazon);
        let stamp = chosen.then(|| Stamp::of(&db));
        if look == Look::Recheck && self.amazon_app_seen == stamp {
            return;
        }
        self.amazon_app_seen = stamp;
        self.amazon_app_importing = true;
        cx.notify();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    if chosen {
                        amazon_app::follow(&paths, &db, || Nile::locate_or_install(&paths))
                    } else {
                        amazon_app::import_all(&paths, &Nile::locate_or_install(&paths)?, &db, &|| false)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.amazon_app_importing = false;
                match res {
                    Ok(report) => {
                        let (n, failed) = (report.imported.len(), report.failed.len());
                        for (title, why) in &report.failed {
                            log::warn!("amazon: {title} could not be brought in from the Amazon Games app: {why}");
                        }
                        // The choice of the app changes whose its games are, also of those already here.
                        if n > 0 || report.changed > 0 || look == Look::Recheck {
                            this.store_reload_local(Store::Amazon, cx);
                        }
                        if n > 0 || report.changed > 0 {
                            this.emit(cx, DownloadsEvent::LibraryChanged);
                        }
                        if failed > 0 && look != Look::Recheck {
                            let (title, why) = &report.failed[0];
                            let first = why.lines().next().unwrap_or_default();
                            let text = trn!(
                                failed,
                                "{n} game of the Amazon Games app could not be added ({title}: {error})",
                                "{n} games of the Amazon Games app could not be added ({title}: {error})",
                                title = title,
                                error = first
                            );
                            this.toast(cx, text, true);
                        }
                        if n > 0 {
                            this.toast(
                                cx,
                                trn!(n, "Added {n} game from the Amazon Games app", "Added {n} games from the Amazon Games app"),
                                false,
                            );
                        } else if failed == 0 && look == Look::Manual {
                            this.toast(cx, tr!("The Amazon Games app has no other games to add"), false);
                        }
                    }
                    Err(err) => {
                        this.amazon_app_seen = None;
                        let msg = format!("{err:#}");
                        log::warn!("amazon: reading the Amazon Games app's games: {msg}");
                        if look == Look::Manual {
                            this.toast(cx, tr!("Could not add the games of the Amazon Games app: {error}", error = msg), true);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
