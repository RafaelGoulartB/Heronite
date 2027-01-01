mod console;
mod dialogs;
mod focus;

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::install_health::{InstallPresence, MissingReason};
use heronite_data::CollectionGame;
use heronite_epic::queue::ElementKind;
use serde_json::Value;

use super::CollectionView;
use crate::dialogs::epic_confirm::{Confirm, EpicConfirmDialog};
use crate::icons::Icon;
use crate::pages::Page;
use crate::services::downloads::{Downloads, DownloadsEvent, QueueState};
use crate::services::launch_blocker::{launch_blocker, Blocker};
use crate::services::widgets::{fmt_percent, progress_bar};
use crate::theme;
use crate::ui::icon;
use heronite_i18n::tr;
use heronite_launch::store_launcher::StoreLauncher;

/// Something a click asked for that needs a `Window` (handled from `render`).
pub enum Request {
    Install {
        key: String,
        import: bool,
    },
    /// The install dialog of an itch.io game, on one of its files.
    InstallFile {
        key: String,
        file: i64,
    },
    /// The files of an installed itch.io game.
    Files(String),
    Uninstall(String),
    Move(String),
    Verify(String),
    UpdatePrompt(String),
    Message {
        title: String,
        text: String,
    },
    OpenDownloads,
    Modify(String),
    EosInstall(String),
    /// Enable / disable the EOS Overlay for the game's prefix.
    EosToggle(String),
    /// Point the install at the folder the game was moved to.
    Relocate(String),
    /// Take the game off the installed games, keeping its files.
    Forget(String),
    /// Play was pressed but the game's folder is gone.
    FolderMissing(String),
    /// Play was pressed while the game's storage drive/mount is disconnected.
    StorageUnavailable(String),
    /// Play was pressed when the folder exists but the game's files are missing.
    FilesIncomplete(String),
    SignedOut(String),
    /// The Epic Games page, where the user logs in.
    OpenEpic,
}

/// The Epic items of a game's actions (context menu and palette).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EpicAction {
    ManageInLauncher,
    ShowInDownloads,
    Import,
    Update,
    Verify,
    Move,
    /// The files of an itch.io game.
    Files,
    Modify,
    Eos,
    Sync,
    /// The folder was moved by hand: tell the store where it is.
    Relocate,
    /// The folder is gone: off the installed games.
    Forget,
    Uninstall,
}

#[derive(Default)]
pub(super) struct EpicState {
    service: Option<Entity<Downloads>>,
    subs: Vec<Subscription>,
    pub(super) pending: Option<Request>,
}

/// Non-healthy install state shown as a pill on a card or row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HealthBadge {
    Offline,
    Missing,
    Incomplete,
}

/// What a card shows on top of its cover.
pub(super) struct CardEpic {
    pub label: SharedString,
    pub percent: Option<f32>,
    pub update: bool,
    pub health: Option<HealthBadge>,
}

/// Extra footer content of the focus panel.
pub(super) struct FocusEpic {
    pub element: AnyElement,
    /// The Play/Install button is replaced by `element`.
    pub replaces_play: bool,
}

/// What a queued game is doing: "Installing", "Updating" or "Paused".
fn queue_verb(kind: Option<ElementKind>, paused: bool) -> &'static str {
    if paused {
        tr!("Paused")
    } else if kind == Some(ElementKind::Update) {
        tr!("Updating")
    } else {
        tr!("Installing")
    }
}

/// The app name of a store game's key (`<runner>_<appName>`).
fn app_of(key: &str) -> Option<&str> {
    ["legendary_", "gog_", "nile_", "itch_"].iter().find_map(|prefix| key.strip_prefix(prefix))
}

/// Games of a store that installs through the download queue.
pub(super) fn is_store_runner(runner: &str) -> bool {
    matches!(runner, "legendary" | "gog" | "nile" | "itch")
}

/// Top-right cover pill for an unhealthy or offline install.
fn cover_health_pill(badge: HealthBadge) -> Div {
    let base = div()
        .absolute()
        .top(px(6.))
        .right(px(6.))
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(6.))
        .py(px(1.5))
        .rounded_full()
        .text_size(px(10.))
        .font_weight(theme::W_BOLD);
    match badge {
        HealthBadge::Offline => base
            .bg(theme::black_a(0.76))
            .border_1()
            .border_color(theme::white_a(0.22))
            .text_color(white())
            .child(icon(Icon::FaHardDrive, px(10.), white()))
            .child(tr!("OFFLINE")),
        HealthBadge::Missing => base
            .bg(theme::brand_gold())
            .text_color(theme::brand_gold_text())
            .child(icon(Icon::Warning, px(10.5), theme::brand_gold_text()))
            .child(tr!("MISSING")),
        HealthBadge::Incomplete => base
            .bg(theme::brand_gold())
            .text_color(theme::brand_gold_text())
            .child(icon(Icon::Warning, px(10.5), theme::brand_gold_text()))
            .child(tr!("INCOMPLETE")),
    }
}

/// Card overlay: bottom strip with label + bar, "Update" or health pill at top.
pub(super) fn card_overlay(e: &CardEpic, radius: f32) -> Div {
    let mut layer = div().absolute().inset_0().rounded(px(radius)).overflow_hidden();
    if !e.label.is_empty() {
        layer = layer.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(6.))
                .pt(px(14.))
                .pb(px(6.))
                .rounded_b(px(radius))
                .bg(linear_gradient(180., linear_color_stop(theme::black_a(0.), 0.), linear_color_stop(theme::black_a(0.78), 1.)))
                .child(div().text_size(px(11.5)).font_weight(theme::W_BOLD).text_color(white()).child(e.label.clone()))
                .child(progress_bar(e.percent, 3., theme::accent())),
        );
    }
    if let Some(badge) = e.health {
        layer = layer.child(cover_health_pill(badge));
    } else if e.update {
        layer = layer.child(
            div()
                .absolute()
                .top(px(6.))
                .right(px(6.))
                .px(px(6.))
                .py(px(1.5))
                .rounded_full()
                .bg(theme::accent())
                .text_color(theme::on_accent())
                .text_size(px(10.5))
                .font_weight(theme::W_BOLD)
                .child(tr!("UPDATE")),
        );
    }
    layer
}

pub(super) fn row_status(e: &CardEpic) -> Div {
    if e.label.is_empty() {
        if let Some(badge) = e.health {
            let base = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(6.))
                .py(px(1.5))
                .rounded_full()
                .text_size(px(10.))
                .font_weight(theme::W_BOLD);
            return match badge {
                HealthBadge::Offline => base
                    .bg(theme::ink_a(0.12))
                    .text_color(theme::text_primary())
                    .child(icon(Icon::FaHardDrive, px(10.), theme::text_muted()))
                    .child(tr!("OFFLINE")),
                HealthBadge::Missing | HealthBadge::Incomplete => {
                    let fg = theme::readable(theme::warning());
                    let label = if badge == HealthBadge::Missing { tr!("MISSING") } else { tr!("INCOMPLETE") };
                    base.bg(Rgba { a: 0.16, ..theme::warning() }).text_color(fg).child(icon(Icon::Warning, px(10.5), fg)).child(label)
                }
            };
        }
        return div()
            .flex_none()
            .px(px(6.))
            .py(px(1.5))
            .rounded_full()
            .bg(theme::accent())
            .text_color(theme::on_accent())
            .text_size(px(10.5))
            .font_weight(theme::W_BOLD)
            .child(tr!("UPDATE"));
    }
    div()
        .flex_none()
        .w(px(92.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().truncate().text_size(px(11.5)).font_weight(theme::W_BOLD).text_color(theme::text_bright()).child(e.label.clone()))
        .child(progress_bar(e.percent, 3., theme::accent()))
}

pub(super) fn has_cloud_saves(game: &CollectionGame) -> bool {
    match game.runner.as_str() {
        "gog" => game.store_installed() && game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("windows")),
        "legendary" => game.game.rest.get("cloud_save_enabled").and_then(Value::as_bool).unwrap_or(false),
        _ => false,
    }
}

impl CollectionView {
    /// Cloud saves sync of a store game (Epic or GOG), from a menu.
    pub(super) fn epic_sync_saves(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        let (app, title) = (game.app_name.clone(), game.title.clone());
        let gog = game.runner == "gog";
        self.epic_service(cx).update(cx, |s, cx| {
            if gog {
                s.gog_sync_saves(&app, &title, heronite_gog::saves::SyncMode::Both, cx);
            } else {
                s.sync_saves(&app, &title, cx);
            }
        });
    }

    pub(super) fn recheck_launcher_installs(&self, cx: &mut Context<Self>) {
        if let Some(svc) = &self.epic.service {
            svc.update(cx, |s, cx| s.recheck_launchers(cx));
        }
    }

    /// The service, created and observed on first use.
    pub(super) fn epic_service(&mut self, cx: &mut Context<Self>) -> Entity<Downloads> {
        if let Some(s) = &self.epic.service {
            return s.clone();
        }
        let svc = crate::services::downloads(cx);
        self.epic.subs.push(cx.observe(&svc, |this, svc, cx| {
            this.sync_update_apps(&svc, cx);
            cx.notify();
        }));
        self.epic.subs.push(cx.subscribe(&svc, |this, _, ev: &DownloadsEvent, cx| {
            match ev {
                DownloadsEvent::LibraryChanged => this.reload(cx),
                DownloadsEvent::Toast(text, error) => this.show_toast(text.clone(), *error, cx),
                DownloadsEvent::Message { title, text } => {
                    this.epic.pending = Some(Request::Message { title: title.clone(), text: text.clone() });
                }
                DownloadsEvent::EosNotInstalled { app_name } => {
                    this.epic.pending = Some(Request::EosInstall(app_name.clone()));
                }
            }
            cx.notify();
        }));
        self.epic.service = Some(svc.clone());
        svc
    }

    /// Opens what clicks asked for (needs a `Window`, so it runs from `render`).
    pub(super) fn drive_epic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.epic_service(cx);
        let Some(req) = self.epic.pending.take() else { return };
        if self.redirect_to_launcher(&req, cx) {
            return;
        }
        match req {
            // The game's progress, and the Epic sign-in, are on Heronite's own pages.
            Request::OpenDownloads => self.navigate_own(Page::Downloads, window, cx),
            Request::OpenEpic => self.navigate_own(Page::Epic, window, cx),
            Request::SignedOut(key) => self.epic_open_signed_out(&key, window, cx),
            Request::Install { key, import } => self.epic_open_install(&key, import, None, window, cx),
            Request::InstallFile { key, file } => self.epic_open_install(&key, false, Some(file), window, cx),
            Request::Files(key) => self.itch_open_files(&key, cx),
            Request::Uninstall(key) => self.epic_open_uninstall(&key, window, cx),
            Request::Move(key) => self.epic_open_move(&key, window, cx),
            Request::Verify(key) => self.epic_open_verify(&key, window, cx),
            Request::UpdatePrompt(key) => self.epic_open_update_prompt(&key, window, cx),
            Request::Modify(key) => self.epic_open_modify(&key, cx),
            Request::Relocate(key) => self.epic_open_relocate(&key, false, window, cx),
            // butler keeps its installs where it put them: an itch.io game can only be removed.
            Request::FolderMissing(key) if self.epic_game(&key).is_some_and(|g| g.runner == "itch") => {
                self.epic_open_forget(&key, window, cx)
            }
            Request::FolderMissing(key) => self.epic_open_relocate(&key, true, window, cx),
            Request::StorageUnavailable(key) => self.epic_open_storage_unavailable(&key, window, cx),
            Request::FilesIncomplete(key) => self.epic_open_incomplete(&key, window, cx),
            Request::Forget(key) => self.epic_open_forget(&key, window, cx),
            Request::EosInstall(app) => self.epic_open_eos_install(&app, window, cx),
            Request::EosToggle(key) => {
                if let Some(game) = self.epic_game(&key) {
                    let app = game.app_name.clone();
                    self.epic_service(cx).update(cx, |s, cx| s.eos_toggle_game(&app, cx));
                }
            }
            Request::Message { title, text } => {
                let mut spec = Confirm::new("epic-message", title, "");
                spec.text = Some(text);
                spec.width = 620.;
                let view = cx.new(|cx| EpicConfirmDialog::new(spec, |_, _| {}, window, cx));
                self.open_dialog(view, cx);
            }
        }
    }

    fn epic_game(&self, key: &str) -> Option<Arc<CollectionGame>> {
        self.lib.as_ref()?.get(key).cloned()
    }

    fn epic_game_info(game: &CollectionGame) -> Value {
        serde_json::to_value(&*game.game).unwrap_or(Value::Null)
    }

    pub(super) fn epic_can_import(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> bool {
        // butler cannot import a copy already on disk.
        if !is_store_runner(&game.runner) || game.runner == "itch" || game.store_installed() {
            return false;
        }
        let svc = self.epic_service(cx);
        let third_party = svc.read(cx).game_flags(&game.app_name).third_party;
        !third_party
    }

    /// All entry points, including file-health warnings and launch failures,
    /// converge here before opening any dialog of Heronite's own tools.
    fn redirect_to_launcher(&mut self, req: &Request, cx: &mut Context<Self>) -> bool {
        let key = match req {
            Request::Install { key, import: false }
            | Request::InstallFile { key, .. }
            | Request::Verify(key)
            | Request::FilesIncomplete(key)
            | Request::Move(key)
            | Request::Modify(key)
            | Request::Forget(key)
            | Request::Relocate(key)
            | Request::FolderMissing(key) => key,
            _ => return false,
        };
        let Some(game) = self.epic_game(key) else { return false };
        let Some(launcher) = StoreLauncher::of(&game.runner) else { return false };
        let svc = self.epic_service(cx);
        let (installs, file) = match req {
            Request::InstallFile { file, .. } => (true, Some(*file)),
            _ => (matches!(req, Request::Install { .. }) && !game.store_installed(), None),
        };
        if installs && svc.read(cx).uses_launcher(launcher) {
            svc.update(cx, |s, cx| s.open_launcher(launcher, launcher.install_uri(&game.game, file), cx));
            return true;
        }
        if svc.read(cx).launcher_of(&game.runner, &game.app_name).is_none() {
            return false;
        }
        let uri = match req {
            Request::Verify(_) | Request::FilesIncomplete(_) => launcher.verify_uri(&game.game),
            _ => launcher.manage_uri(&game.game),
        };
        svc.update(cx, |s, cx| s.open_launcher_for(launcher, &game.game, uri, cx));
        true
    }

    fn manage_in_launcher(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        if let Some(launcher) = StoreLauncher::of(&game.runner) {
            self.epic_service(cx).update(cx, |s, cx| s.open_launcher(launcher, launcher.manage_uri(&game.game), cx));
        }
    }

    /// Play/Install button of a store game.
    pub(super) fn epic_primary(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> bool {
        if !is_store_runner(&game.runner) {
            return false;
        }
        // Starts the service, which the blocker reads.
        self.epic_service(cx);
        self.epic.pending = Some(match launch_blocker(cx, game) {
            Some(b) if b.is_busy() => Request::OpenDownloads,
            None if !game.installed => Request::Install { key: game.key.clone(), import: false },
            Some(Blocker::StorageUnavailable(_)) => Request::StorageUnavailable(game.key.clone()),
            Some(Blocker::FolderMissing) => Request::FolderMissing(game.key.clone()),
            Some(Blocker::FilesIncomplete) => Request::FilesIncomplete(game.key.clone()),
            // Before the update prompt: neither updating nor "Play anyway"
            // works without the sign-in.
            _ if self.runtime.needs_epic_sign_in(game) => Request::SignedOut(game.key.clone()),
            Some(_) => Request::UpdatePrompt(game.key.clone()),
            None => return false,
        });
        cx.notify();
        true
    }

    pub(super) fn epic_card(&self, key: &str, cx: &App) -> Option<CardEpic> {
        // A store extension's game Heronite downloads shows its place in the queue too.
        let store_app = app_of(key).or_else(|| key.strip_prefix("sideload_").filter(|app| app.starts_with("ext-")));
        let svc = store_app.and(self.epic.service.as_ref()).map(|s| s.read(cx));
        if let (Some(app), Some(svc)) = (store_app, svc) {
            if let Some(b) = svc.busy_of(app) {
                let label = match b.percent {
                    Some(p) => format!("{} {}", b.label, fmt_percent(p as f64)),
                    None => format!("{}...", b.label),
                };
                return Some(CardEpic { label: label.into(), percent: b.percent, update: false, health: None });
            }
            if let Some(state) = svc.queue_state(app) {
                let kind = svc.queued(app).map(|(_, e)| e.kind);
                let verb = queue_verb(kind, false);
                let p = svc.progress_of(app).map(|p| p.percent as f32);
                let label = match (state, p) {
                    (QueueState::Downloading, Some(p)) => format!("{verb} {}", fmt_percent(p as f64)),
                    (QueueState::Downloading, None) => format!("{verb}..."),
                    (QueueState::Paused, Some(p)) => format!("{} {}", queue_verb(kind, true), fmt_percent(p as f64)),
                    (QueueState::Paused, None) => queue_verb(kind, true).into(),
                    // Its place among the waiting ones (0 runs).
                    (QueueState::Waiting, _) => match svc.queued(app) {
                        Some((i, _)) => tr!("Queued \u{b7} #{n}", n = i),
                        None => tr!("Queued").into(),
                    },
                };
                return Some(CardEpic { label: label.into(), percent: p, update: false, health: None });
            }
        }
        let health = crate::services::install_health_started(cx).and_then(|svc| match svc.read(cx).presence(key) {
            InstallPresence::Present => None,
            InstallPresence::StorageUnavailable { .. } => Some(HealthBadge::Offline),
            InstallPresence::Missing(MissingReason::Incomplete) => Some(HealthBadge::Incomplete),
            InstallPresence::Missing(_) => Some(HealthBadge::Missing),
        });
        if health.is_some() {
            return Some(CardEpic { label: SharedString::default(), percent: None, update: false, health });
        }
        if let (Some(app), Some(svc)) = (store_app, svc) {
            return svc.has_update(app).then(|| CardEpic { label: SharedString::default(), percent: None, update: true, health: None });
        }
        None
    }

    fn epic_update(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(game) = self.epic_game(key) else { return };
        let info = Self::epic_game_info(&game);
        let svc = self.epic_service(cx);
        svc.update(cx, |s, cx| s.queue_update(info, cx));
    }
}
