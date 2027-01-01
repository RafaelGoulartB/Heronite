use std::ops::Not;

use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_launch::store_launcher::StoreLauncher;

use super::{login_helper, StoreKind, StorePage};
use crate::icons::Icon;
use crate::pages::commands::{close_dialog, CommandCtx, PageCommand, PaletteCommands};
use crate::services::downloads::Store;

/// Extra search words (English and Portuguese).
fn keywords(store: Store) -> &'static str {
    match store {
        Store::Gog => "gog galaxy gogdl account login library conta entrar biblioteca",
        Store::Amazon => "amazon prime gaming nile account login library conta entrar biblioteca",
        Store::Itch => "itch itchio butler indie api key account login library conta entrar biblioteca chave",
    }
}

impl<K: StoreKind> PaletteCommands for StorePage<K> {
    fn palette_commands(_page: Option<&Self>, _ctx: &CommandCtx, cx: &App) -> Vec<PageCommand> {
        let store = K::STORE;
        let name = store.name();
        let Some(svc) = crate::services::downloads_started(cx) else { return Vec::new() };
        let s = svc.read(cx);
        let state = s.store(store);
        let logged_in = state.account.logged_in;
        let first = || logged_in.not().then(|| tr!("Log in to {store} first", store = name));
        let updates = s.store_updates_count(store);
        let name_of = state.account.name.clone();
        let mut commands = vec![
            PageCommand::new(
                "login",
                tr!("Log in to {store}", store = name),
                match store {
                    Store::Itch if heronite_itch::user::oauth_available() => {
                        tr!("Opens itch.io in your browser, where you approve Heronite.")
                    }
                    Store::Itch => tr!("Opens itch.io's API keys page"),
                    _ => tr!("Opens the login window"),
                },
                Icon::AccountCircle,
            )
            .keywords(keywords(store))
            .disabled(if logged_in { Some(tr!("Already logged in")) } else { state.logging_in.then(|| tr!("Logging in...")) }),
            PageCommand::new(
                "refresh",
                tr!("Refresh the {store} library", store = name),
                tr!("Look for new games and updates"),
                Icon::Refresh,
            )
            .keywords(keywords(store))
            .disabled(
                crate::pages::store_reading::disabled_reason(store.source(), cx)
                    .or_else(first)
                    .or_else(|| state.refreshing.then(|| tr!("Refreshing...").to_string())),
            )
            .stay(),
            PageCommand::new(
                "update-all",
                tr!("Update all {store} games", store = name),
                trn!(updates, "{n} update available", "{n} updates available"),
                Icon::Update,
            )
            .keywords(keywords(store))
            .disabled(first().or_else(|| (updates == 0).then(|| tr!("No updates available").to_string())))
            .stay(),
            PageCommand::new("import", tr!("Import a {store} game", store = name), tr!("Use a copy already on this PC"), Icon::FolderOpen)
                .keywords(keywords(store))
                .disabled(first()),
            PageCommand::new(
                "logout",
                tr!("Log out of {store}\u{2026}", store = name),
                if logged_in { tr!("Signed in as {name}", name = name_of) } else { tr!("Not logged in").to_string() },
                Icon::Logout,
            )
            .keywords(keywords(store))
            .disabled(logged_in.not().then(|| tr!("Not logged in"))),
        ];
        if store == Store::Itch {
            commands.retain(|c| c.id != "import");
        }
        if store == Store::Itch && !s.uses_launcher(StoreLauncher::Itch) {
            commands.push(
                PageCommand::new(
                    "itch-scan",
                    tr!("Scan the itch.io install folder"),
                    tr!("Games installed by the itch app"),
                    Icon::FolderOpen,
                )
                .keywords(keywords(store))
                .disabled(
                    crate::pages::store_reading::disabled_reason(store.source(), cx)
                        .or_else(|| s.itch_scanning().then(|| tr!("Scanning…").to_string())),
                )
                .stay(),
            );
        }
        commands
    }

    fn run_palette_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store();
        match id {
            "login" if store == Store::Itch || login_helper().is_some() => self.start_window_login(cx),
            "logout" => self.confirm_logout = true,
            "refresh" => self.svc.update(cx, |s, cx| s.store_refresh(store, false, false, cx)),
            "update-all" => self.svc.update(cx, |s, cx| s.store_update_all(store, cx)),
            "import" => self.open_import(window, cx),
            "itch-scan" => self.svc.update(cx, |s, cx| s.itch_scan_folder(false, cx)),
            _ => {}
        }
        cx.notify();
    }

    fn page_modal(&self) -> bool {
        self.reading.is_open() || self.dialog.is_some()
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let closed = self.reading.back(window, cx) || close_dialog(&mut self.dialog, &mut self.dialog_sub, window, cx);
        cx.notify();
        closed
    }
}
