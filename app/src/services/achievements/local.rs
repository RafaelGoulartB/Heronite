//! One writer per game. A folder change or a forget requested during a
//! refresh waits for that read, so it cannot be overwritten by its result.

use std::sync::Arc;

use gpui_kit::{AppContext, Context};
use heronite_achievements::sources::local::{Issue, Report};
use heronite_achievements::sources::Ctx;
use heronite_achievements::{store, sync, LocalPin, Source};

use super::{enabled, order_of, Achievements};

#[derive(Clone)]
pub enum LocalAction {
    Scan(LocalPin),
    Forget,
}

#[derive(Clone, Default)]
pub struct LocalStatus {
    pending: Option<LocalAction>,
    running: bool,
    pub forgotten: bool,
    pub report: Option<Arc<Report>>,
}

impl LocalStatus {
    pub fn busy(&self) -> bool {
        self.running || self.pending()
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn cancel_pending(&mut self) {
        self.pending = None;
    }

    pub(super) fn update(&mut self, report: Option<Report>) -> bool {
        let Some(report) = report else { return false };
        if self.report.as_deref() == Some(&report) {
            return false;
        }
        self.forgotten = false;
        self.report = Some(Arc::new(report));
        true
    }

    /// Returns whether this was a local-only read. A successful Forget is
    /// the only local action that returns no scan report.
    pub(super) fn finish(&mut self, report: Option<Report>) -> bool {
        let manual = std::mem::take(&mut self.running);
        if manual && report.is_none() {
            self.forgotten = true;
            self.report = None;
        }
        self.update(report);
        manual
    }
}

impl Achievements {
    pub fn local_action(&mut self, key: &str, action: LocalAction, cx: &mut Context<Self>) {
        let Some(entry) = self.games.get_mut(key) else { return };
        if !enabled() || !self.prefs.game_files || !entry.loaded || !entry.order.contains(&Source::Local) || entry.local.busy() {
            return;
        }
        entry.local.pending = Some(action);
        if !entry.busy() {
            self.run_local(key, cx);
        }
        cx.notify();
    }

    pub(super) fn run_local(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.games.get_mut(key) else { return };
        let Some(action) = entry.local.pending.take() else { return };
        let Some(known) = self.known.get(key).cloned() else { return };
        let targets = known.targets(self.prefs);
        entry.local.running = true;
        entry.refreshing = true;
        let (paths, accounts, http, key) = (self.data_paths.clone(), self.accounts.clone(), self.http.clone(), key.to_owned());
        let lang = heronite_i18n::current().code();
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_spawn(async move {
                    let runner = &known.runner;
                    let app = &known.app_name;
                    let out = match action {
                        LocalAction::Scan(pin) => {
                            let ctx = Ctx { paths: &paths, http: &http, accounts: &accounts, lang };
                            sync::scan_local(&ctx, runner, app, &targets, &pin)
                        }
                        LocalAction::Forget => match sync::forget_local(&paths, runner, app, &order_of(&targets)) {
                            Ok(game) => sync::Outcome { game, changed: true, ..Default::default() },
                            Err(e) => {
                                log::warn!("forgetting the game files of {runner}_{app}: {e:#}");
                                sync::Outcome {
                                    game: store::read(&paths, runner, app),
                                    local: Some(Report { issue: Some(Issue::SaveFailed), ..Report::default() }),
                                    ..Default::default()
                                }
                            }
                        },
                    };
                    (out, known.title)
                })
                .await;
            this.update(cx, |this, cx| this.refreshed(&key, out, None, None, cx)).ok();
        })
        .detach();
    }
}
