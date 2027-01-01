//! Desktop layout of the GOG / Amazon Games / itch.io pages.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{StoreKind, StorePage, Then};
use crate::icons::Icon;
use crate::pages::shelf::covers_width;
use crate::pages::{columns, stores};
use crate::services::downloads::{Store, StoreState};
use crate::ui::controls::{action_button, button, button_sm, caption, card, icon_button_sm, row, toggle_row, ButtonKind};
use crate::ui::fields::input_box;

impl<K: StoreKind> StorePage<K> {
    /// Id of an element, unique per store.
    pub(super) fn id(&self, name: &str) -> SharedString {
        SharedString::from(format!("{}-{name}", self.store().runner()))
    }

    fn render_account(&mut self, state: &StoreState, cx: &mut Context<Self>) -> Div {
        let store = self.store();
        let log_out = button(self.id("logout"), ButtonKind::Glass, tr!("Log out")).on_click(cx.listener(|this, _, _, cx| {
            this.confirm_logout = !this.confirm_logout;
            cx.notify();
        }));
        let status = tr!("Logged in to {store}", store = store.name());
        let mut rows: Vec<AnyElement> = vec![stores::account_row(state.account.name.clone(), status, log_out).into_any_element()];
        if self.confirm_logout {
            rows.push(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .py(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(240.))
                            .text_size(px(13.))
                            .child(tr!("Log out of {store}? Your installed games stay on disk.", store = store.name())),
                    )
                    .child(button(self.id("logout-no"), ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_logout = false;
                        cx.notify();
                    })))
                    .child(button(self.id("logout-yes"), ButtonKind::Danger, tr!("Log out")).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_logout = false;
                        let store = this.store();
                        this.svc.update(cx, |s, cx| s.store_logout(store, cx));
                        cx.notify();
                    })))
                    .into_any_element(),
            );
        }
        div().child(caption(tr!("Account"))).child(card(rows))
    }

    /// The store's library: its counts and covers, and the ways to bring in
    /// games already on this PC.
    fn render_library(&mut self, state: &StoreState, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let store = self.store();
        let mut rows: Vec<AnyElement> = Vec::new();
        if store != Store::Itch {
            rows.push(
                row(
                    tr!("Import an installed game"),
                    Some(tr!("Add a game that is already on this PC without downloading it again.")),
                    button(self.id("import"), ButtonKind::Glass, tr!("Import game"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
                )
                .into_any_element(),
            );
        }
        if self.amazon_app && self.reading.enabled(cx) {
            let busy = self.svc.read(cx).amazon_app_importing();
            rows.push(
                row(
                    tr!("Games of the Amazon Games app"),
                    Some(tr!("Add the games the Amazon Games app installed on this PC, without downloading them again.")),
                    action_button(
                        self.id("amazon-app"),
                        ButtonKind::Glass,
                        if busy { tr!("Adding...") } else { tr!("Add games") },
                        !busy,
                        cx.listener(|this, _, _, cx| this.import_app_games(cx)),
                    ),
                )
                .into_any_element(),
            );
        }
        if self.galaxy && self.reading.enabled(cx) {
            let busy = self.svc.read(cx).gog_galaxy_importing();
            rows.push(
                row(
                    tr!("Games of GOG Galaxy"),
                    Some(tr!("Show the games GOG Galaxy installed on this PC as installed, without downloading them again. GOG Galaxy keeps updating them.")),
                    action_button(
                        self.id("galaxy"),
                        ButtonKind::Glass,
                        if busy { tr!("Adding...") } else { tr!("Add games") },
                        !busy,
                        cx.listener(|this, _, _, cx| this.import_galaxy_games(cx)),
                    ),
                )
                .into_any_element(),
            );
            if !self.official(cx) {
                rows.push(
                    toggle_row(self.id("galaxy-launch"), tr!("Start with GOG Galaxy"), Some(tr!("The games GOG Galaxy installed start through GOG Galaxy, as with its own Play button: some games start only this way. Off, Heronite starts them itself.")), self.galaxy_launch)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_galaxy_launch(cx)))
                        .into_any_element(),
                );
            }
        }
        if store == Store::Itch && self.reading.enabled(cx) && !self.official(cx) {
            let busy = self.svc.read(cx).itch_scanning();
            rows.push(
                row(
                    tr!("Games installed by the itch app"),
                    Some(tr!("Choose your itch games folder below to add games automatically. The itch app handles updates.")),
                    action_button(
                        self.id("itch-scan"),
                        ButtonKind::Glass,
                        if busy { tr!("Scanning…") } else { tr!("Scan folder") },
                        !busy,
                        cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.itch_scan_folder(false, cx))),
                    ),
                )
                .into_any_element(),
            );
        }
        if store == Store::Itch && state.account.logged_in && self.reading.enabled(cx) {
            rows.push(
                toggle_row(
                    self.id("collection-games"),
                    tr!("Include games from your collections"),
                    Some(tr!("Also show the games in your itch.io collections that you have not bought or claimed. A paid game still has to be bought on itch.io before you can install it.")),
                    self.collection_games,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_collection_games(cx)))
                .into_any_element(),
            );
        }
        let updates = self.svc.read(cx).store_updates_count(store);
        let actions = div()
            .flex_wrap()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon_button_sm(
                self.id("refresh"),
                ButtonKind::Glass,
                Icon::Refresh,
                if state.refreshing { tr!("Refreshing...") } else { tr!("Refresh library") },
                !state.refreshing && self.reading.enabled(cx),
                cx.listener(|this, _, _, cx| {
                    let store = this.store();
                    this.svc.update(cx, |s, cx| s.store_refresh(store, false, false, cx));
                }),
            ))
            .when(updates > 0, |d| {
                d.child(button_sm(self.id("update-all"), ButtonKind::Primary, tr!("Update all ({updates})", updates)).on_click(
                    cx.listener(|this, _, _, cx| {
                        let store = this.store();
                        this.svc.update(cx, |s, cx| s.store_update_all(store, cx));
                    }),
                ))
            });
        let line = stores::library_line(state.owned, state.installed, self.shelf.count(cx), updates);
        let covers = self.shelf.render(covers_width(stores::content_width(window)), window, cx);
        self.reading.card(line, if state.account.logged_in { actions } else { div() }, covers, rows, cx)
    }

    fn render_login(&mut self, state: &StoreState, cx: &mut Context<Self>) -> Div {
        let store = self.store();
        let busy = self.window_open || self.fetching_url || state.logging_in;
        let itch_oauth = store == Store::Itch && heronite_itch::user::oauth_available();
        let hint = match store {
            Store::Itch => self.itch_browser_hint(cx).to_string(),
            _ => tr!("Opens a window where you sign in to {store}.", store = store.name()),
        };
        let login = row(
            tr!("Log in with {store}", store = store.name()),
            Some(&hint),
            action_button(
                self.id("login-window"),
                ButtonKind::Primary,
                if self.window_open {
                    tr!("Waiting for the login window...")
                } else if state.logging_in {
                    tr!("Logging in...")
                } else if state.account.expired {
                    tr!("Log in again")
                } else {
                    tr!("Log in")
                },
                !busy,
                cx.listener(|this, _, _, cx| this.start_window_login(cx)),
            ),
        );
        let mut column = div();
        if store != Store::Itch || itch_oauth {
            column = column.child(caption(tr!("Account"))).child(card([login.into_any_element()]));
        }
        if store != Store::Itch {
            column = column.child(stores::browser_toggle(self.browser_login).on_click(cx.listener(|d, _, _, cx| {
                d.browser_login = !d.browser_login;
                cx.notify();
            })));
            if !self.browser_login {
                return column;
            }
        }
        let hint = match store {
            Store::Gog => tr!("Sign in to GOG, then copy the address of the page you land on (it contains code=...)."),
            Store::Amazon => tr!("Sign in to Amazon, then copy the address of the amazon.com page you land on."),
            Store::Itch => tr!("On itch.io's API keys page, generate a new key (any name), then copy it."),
        };
        let itch = store == Store::Itch;
        let step1 = stores::browser_step(
            if itch { tr!("1. Make an API key") } else { tr!("1. Open the login page") },
            hint,
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(action_button(
                    self.id("open-browser"),
                    ButtonKind::Glass,
                    if self.fetching_url { tr!("Loading...") } else { tr!("Open in browser") },
                    !self.fetching_url,
                    cx.listener(|this, _, _, cx| this.with_login_url(Then::Browser, cx)),
                ))
                .child(
                    button(self.id("copy-link"), ButtonKind::Ghost, tr!("Copy link"))
                        .on_click(cx.listener(|this, _, _, cx| this.with_login_url(Then::CopyLink, cx))),
                ),
        );
        let can_submit = !state.logging_in && self.can_submit() && !self.code.read(cx).value().trim().is_empty();
        let step2_label = if itch { tr!("2. Paste the API key") } else { tr!("2. Paste the code") };
        let step2 = div().flex().flex_col().gap(px(10.)).py(px(12.)).child(div().text_size(px(14.)).child(step2_label)).child(
            div().flex().items_center().gap(px(10.)).child(div().flex_1().min_w_0().child(input_box(&self.code, false))).child(
                action_button(
                    self.id("login-code"),
                    ButtonKind::Primary,
                    if state.logging_in { tr!("Logging in...") } else { tr!("Log in") },
                    can_submit,
                    cx.listener(|this, _, _, cx| {
                        let text = this.code.read(cx).value().to_string();
                        this.submit_code(text, cx);
                    }),
                ),
            ),
        );
        let browser = if itch { caption(tr!("Log in with an API key")) } else { div().h(px(8.)) };
        column = column.child(browser).child(card([step1.into_any_element(), step2.into_any_element()]));
        let shown = match store {
            Store::Gog => Some(heronite_gog::user::LOGIN_URL.to_string()),
            Store::Amazon => self.login_url.clone(),
            Store::Itch => Some(heronite_itch::user::KEYS_URL.to_string()),
        };
        column.children(shown.map(stores::browser_url))
    }

    /// What logging in to itch.io with the browser does, or waits for.
    pub(super) fn itch_browser_hint(&self, cx: &App) -> &'static str {
        if self.svc.read(cx).itch_oauth_pending() {
            tr!("Waiting for you to sign in in the browser\u{2026}")
        } else {
            tr!("Opens itch.io in your browser, where you approve Heronite.")
        }
    }

    /// Under the title: before the login, how the store works here.
    fn lead(&self, logged_in: bool, cx: &App) -> &'static str {
        if logged_in || self.official(cx) || !self.reading.enabled(cx) {
            return tr!("Your account and library.");
        }
        match self.store() {
            Store::Gog => {
                tr!("Games are downloaded and verified with gogdl. After you log in, your whole GOG library shows in your Collection, and you install games from there.")
            }
            Store::Amazon => {
                tr!("Games are downloaded and verified with nile. After you log in, your whole Amazon Games library, including the Prime Gaming games you claimed, shows in your Collection, and you install games from there.")
            }
            Store::Itch => {
                tr!("Games are downloaded and installed with butler, itch.io's own tool. After you log in, the games your itch.io account bought or claimed show in your Collection, and you install them from there. Web games, which only play in the browser, are left out.")
            }
        }
    }

    /// GOG: the switch for Comet beside GOG games (the same as Settings →
    /// Achievements → GOG), on by default.
    fn render_comet(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.store() != Store::Gog {
            return None;
        }
        let on = crate::services::achievements::get(cx).read(cx).prefs().gog_comet;
        let switch = toggle_row(
            self.id("comet"),
            tr!("Unlock GOG achievements while you play"),
            Some(tr!(
                "Heronite runs Comet, an open-source stand-in for GOG Galaxy's service, beside each GOG game, signed in with your GOG account: what the game unlocks counts on GOG and shows here while you play. Off, games that need GOG Galaxy for their achievements unlock nothing."
            )),
            on,
        )
        .on_click(cx.listener(|_, _, _, cx| {
            let svc = crate::services::achievements::get(cx);
            let mut prefs = svc.read(cx).prefs();
            prefs.gog_comet = !prefs.gog_comet;
            svc.update(cx, |s, cx| s.set_prefs(prefs, cx));
            cx.notify();
        }));
        Some(div().child(caption(tr!("Achievements"))).child(card([switch.into_any_element()])))
    }

    /// GOG: the switch for syncing play sessions to the GOG account
    /// (`disablePlaytimeSync` in `config.json`), on by default.
    fn render_playtime_sync(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.store() != Store::Gog {
            return None;
        }
        let switch = toggle_row(
            self.id("playtime-sync"),
            tr!("Sync playtime with GOG"),
            Some(tr!(
                "Send your play sessions to your GOG account when a GOG game closes (updating your profile playtime and activity feed, queuing offline sessions for later) and import GOG playtime for games not played here yet."
            )),
            self.gog_playtime_sync,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_gog_playtime_sync(cx)));
        Some(div().child(caption(tr!("Playtime"))).child(card([switch.into_any_element()])))
    }
}

impl<K: StoreKind> Render for StorePage<K> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        let state = self.svc.read(cx).store(self.store()).clone();
        let logged_in = state.account.logged_in;
        let games = if logged_in || (self.store() == Store::Itch && self.reading.enabled(cx)) {
            self.render_library(&state, window, cx)
        } else {
            self.reading.inactive(tr!("Not logged in"), cx)
        };
        let column = if logged_in { self.render_account(&state, cx) } else { self.render_login(&state, cx) };
        // Wide: the account and where the games go beside what the store
        // does while they run, under the library.
        let wide = stores::content_width(window) >= 910.;
        let folder = (!self.official(cx)).then(|| self.folder.clone());
        let extras: Vec<Div> =
            if logged_in { self.render_comet(cx).into_iter().chain(self.render_playtime_sync(cx)).collect() } else { Vec::new() };
        let (column, side) =
            if extras.is_empty() { (column, div().children(folder)) } else { (column.children(folder), div().children(extras)) };
        let body = div()
            .flex()
            .flex_col()
            .children(stores::notes(self.notice.clone(), state.last_error.as_deref()))
            .child(games)
            .children(self.launcher.clone())
            .child(columns(wide, [column, side]));
        div()
            .size_full()
            .relative()
            .child(stores::sheet(self.id("page"), self.page(), self.lead(logged_in, cx), window, cx, body))
            .children(self.dialog.clone())
            .children(self.reading.dialog(cx))
            .into_any_element()
    }
}
