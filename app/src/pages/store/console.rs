use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::{installed_count, StoreKind, StorePage, Then};
use crate::console::kit::{self, u};
use crate::console::layers::HasLayer;
use crate::console::list::{Outcome, Row, Value};
use crate::console::osk::{Osk, OskEvent};
use crate::console::sheet::{Sheet, SheetEvent};
use crate::console::Layer;
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::pages::store_folder::StoreFolder;
use crate::pages::{launcher_choice, stores, PageEvent};
use crate::services::downloads::Store;

impl<K: StoreKind> HasLayer for StorePage<K> {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

impl<K: StoreKind> StorePage<K> {
    fn console_rows(&self, cx: &App) -> Vec<Row> {
        let store = self.store();
        let s = self.svc.read(cx);
        let state = s.store(store).clone();
        let updates = s.store_updates_count(store);
        let official = self.official(cx);
        let mut rows = self.reading.console_rows(cx);
        rows.extend(self.launcher.as_ref().map(|l| l.read(cx).console_row()));
        rows.push(Row::header(tr!("Account")));
        if state.account.logged_in {
            rows.push(Row::info("account", state.account.name.clone(), tr!("Signed in")).icon(Icon::AccountCircle));
            let line = format!(
                "{} \u{b7} {} \u{b7} {}",
                trn!(state.owned, "{n} game", "{n} games"),
                installed_count(state.installed),
                trn!(updates, "{n} update", "{n} updates"),
            );
            rows.push(
                Row::action("refresh", if state.refreshing { tr!("Refreshing the library\u{2026}") } else { tr!("Refresh the library") })
                    .desc(line)
                    .icon(Icon::Refresh)
                    .enabled(!state.refreshing && self.reading.enabled(cx)),
            );
            if updates > 0 {
                rows.push(Row::action("update-all", tr!("Update all ({updates})", updates)).icon(Icon::Update));
            }
            if store != Store::Itch {
                rows.push(
                    Row::action("import", tr!("Import an installed game"))
                        .desc(tr!("Add a game already on this PC without downloading it again"))
                        .icon(Icon::FolderOpen),
                );
            }
            if self.amazon_app && self.reading.enabled(cx) {
                let busy = self.svc.read(cx).amazon_app_importing();
                rows.push(
                    Row::action("amazon-app", tr!("Add the games of the Amazon Games app"))
                        .desc(tr!("Add the games the Amazon Games app installed on this PC, without downloading them again."))
                        .icon(Icon::FolderOpen)
                        .enabled(!busy),
                );
            }
            if self.galaxy && self.reading.enabled(cx) {
                let busy = self.svc.read(cx).gog_galaxy_importing();
                rows.push(
                    Row::action("galaxy", tr!("Add the games of GOG Galaxy"))
                        .desc(tr!("Show the games GOG Galaxy installed on this PC as installed, without downloading them again. GOG Galaxy keeps updating them."))
                        .icon(Icon::FolderOpen)
                        .enabled(!busy),
                );
                if !official {
                    rows.push(Row::toggle("galaxy-launch", tr!("Start with GOG Galaxy"), self.galaxy_launch).desc(tr!("The games GOG Galaxy installed start through GOG Galaxy, as with its own Play button: some games start only this way. Off, Heronite starts them itself.")));
                }
            }
            if store == Store::Itch && self.reading.enabled(cx) {
                rows.push(
                    Row::toggle("collection-games", tr!("Include games from your collections"), self.collection_games)
                        .desc(tr!("Also show the games in your itch.io collections that you have not bought or claimed. A paid game still has to be bought on itch.io before you can install it.")),
                );
            }
            rows.push(Row::action("logout", tr!("Log out\u{2026}")).icon(Icon::Logout).danger());
        } else if store == Store::Itch {
            if heronite_itch::user::oauth_available() {
                rows.push(
                    Row::action(
                        "login-window",
                        if state.logging_in {
                            tr!("Logging in\u{2026}").to_string()
                        } else {
                            tr!("Log in with {store}", store = store.name())
                        },
                    )
                    .desc(self.itch_browser_hint(cx))
                    .icon(Icon::AccountCircle)
                    .enabled(!state.logging_in),
                );
            }
            rows.push(Row::action("browser", tr!("Open itch.io's API keys page")).icon(Icon::OpenInNew));
            rows.push(
                Row::action("code", tr!("Enter the API key"))
                    .desc(tr!("Generate a key on itch.io's API keys page, then enter it here"))
                    .icon(Icon::Edit)
                    .enabled(!state.logging_in),
            );
        } else {
            let busy = self.window_open || self.fetching_url || state.logging_in;
            rows.push(
                Row::action(
                    "login-window",
                    if self.window_open {
                        tr!("Waiting for the login window\u{2026}").to_string()
                    } else if state.logging_in {
                        tr!("Logging in\u{2026}").to_string()
                    } else {
                        tr!("Log in with {store}", store = store.name())
                    },
                )
                .desc(tr!("Opens the {store} login window (typing the password needs a keyboard)", store = store.name()))
                .icon(Icon::AccountCircle)
                .enabled(!busy),
            );
            rows.push(Row::action("browser", tr!("Open the login page in the browser")).icon(Icon::OpenInNew).enabled(!self.fetching_url));
            rows.push(
                Row::action("code", tr!("Enter the code"))
                    .desc(tr!("The address of the page you land on after signing in, or its code"))
                    .icon(Icon::Edit)
                    .enabled(!state.logging_in),
            );
        }
        if let Some((text, _)) = &self.notice {
            rows.push(Row::info("notice", text.clone(), ""));
        }
        if store == Store::Gog {
            rows.push(Row::header(tr!("Playtime")));
            rows.push(
                Row::toggle("playtime-sync", tr!("Sync playtime with GOG"), self.gog_playtime_sync).desc(tr!(
                    "Send your play sessions to your GOG account when a GOG game closes (updating your profile playtime and activity feed, queuing offline sessions for later) and import GOG playtime for games not played here yet."
                )),
            );
        }
        if !official {
            rows.extend(self.folder.read(cx).console_rows());
        }
        if store == Store::Itch && self.reading.enabled(cx) && !official {
            let busy = self.svc.read(cx).itch_scanning();
            rows.push(
                Row::action("itch-scan", if busy { tr!("Scanning…") } else { tr!("Scan folder") })
                    .desc(tr!("Games installed by the itch app"))
                    .icon(Icon::FolderOpen)
                    .enabled(!busy),
            );
        }
        rows
    }

    fn confirm_logout_sheet(&mut self, cx: &mut Context<Self>) {
        let rows = vec![Row::action("no", tr!("Cancel")), Row::action("yes", tr!("Log out")).danger()];
        let title = tr!("Log out of {store}?", store = self.store().name());
        let sheet = cx.new(|_| Sheet::new(title, Some(tr!("Your installed games stay on disk.").to_string()), rows));
        let sub = cx.subscribe(&sheet, |this, _, ev: &SheetEvent, cx| {
            let SheetEvent::Activate(id) = ev;
            this.layer.close();
            if id.as_ref() == "yes" {
                let store = this.store();
                this.svc.update(cx, |s, cx| s.store_logout(store, cx));
            }
            cx.notify();
        });
        self.layer.open(&sheet, sub);
    }

    fn console_activate(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading.console_activate(id, &mut self.layer, cx) {
            return;
        }
        let store = self.store();
        match id {
            "refresh" => self.svc.update(cx, |s, cx| s.store_refresh(store, false, false, cx)),
            "update-all" => self.svc.update(cx, |s, cx| s.store_update_all(store, cx)),
            "import" => self.open_import(window, cx),
            "amazon-app" => self.import_app_games(cx),
            "itch-scan" => self.svc.update(cx, |s, cx| s.itch_scan_folder(false, cx)),
            "galaxy" => self.import_galaxy_games(cx),
            "galaxy-launch" => self.toggle_galaxy_launch(cx),
            "collection-games" => self.toggle_collection_games(cx),
            "playtime-sync" => self.toggle_gog_playtime_sync(cx),
            "logout" => self.confirm_logout_sheet(cx),
            "login-window" => self.start_window_login(cx),
            "browser" => self.with_login_url(Then::Browser, cx),
            "code" => {
                let title = if self.store() == Store::Itch { tr!("API key") } else { tr!("Code or page address") };
                let osk = cx.new(|_| Osk::new(title, ""));
                let sub = cx.subscribe(&osk, |this, _, ev: &OskEvent, cx| {
                    if let OskEvent::Done(text) = ev {
                        this.submit_code(text.trim().to_string(), cx);
                    }
                    this.layer.close();
                    cx.notify();
                });
                self.layer.open(&osk, sub);
            }
            _ => {
                let folder = self.folder.clone();
                StoreFolder::console_activate(&folder, id, &mut self.layer, window, cx);
            }
        }
    }

    pub(super) fn render_console(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let error = self.svc.read(cx).store(self.store()).last_error.clone().and_then(|e| e.lines().next().map(str::to_owned));
        let list = self.console_list.render_cards(self.id("console"), &rows, !self.layer.is_open() && self.dialog.is_none());
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(u(76.))
                    .px(u(46.))
                    .gap(u(36.))
                    .child(kit::wordmark(&stores::title().to_uppercase()))
                    .child(stores::console_tabs(self.page()))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(u(10.))
                    .px(u(46.))
                    .pb(u(16.))
                    .child(list)
                    .children(error.map(|e| kit::body_text(e).text_color(crate::theme::danger_text()))),
            )
            .children(self.layer.view())
            .children(self.dialog.clone())
            .into_any_element()
    }
}

impl<K: StoreKind> PadTarget for StorePage<K> {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        if let Some(view) = self.dialog.clone() {
            let used = crate::console::registry::hook_for(&view).is_some_and(|h| h.pad(pad, window, cx));
            if !used && pad == Pad::B {
                self.dialog = None;
                self.dialog_sub = None;
            }
            cx.notify();
            return true;
        }
        if let Some(next) = stores::switch(self.page(), pad) {
            cx.emit(PageEvent::Navigate(next));
            return true;
        }
        let rows = self.console_rows(cx);
        let used = match self.console_list.on_pad(pad, &rows) {
            Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == launcher_choice::ROW => {
                if let Some(launcher) = self.launcher.clone() {
                    launcher.update(cx, |l, cx| l.choose(index == 1, cx));
                }
                true
            }
            Outcome::Activate(id) | Outcome::Changed(id, _) => {
                self.console_activate(&id, window, cx);
                true
            }
            Outcome::Ignored => false,
            _ => true,
        };
        cx.notify();
        used
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(h) = self.layer.hints(cx) {
            return h;
        }
        if let Some(view) = &self.dialog {
            return crate::console::registry::hook_for(view).map(|h| h.hints(cx)).unwrap_or_else(|| vec![hint(Btn::B, tr!("Close"))]);
        }
        vec![hint(Btn::A, tr!("Select"))]
    }
}
