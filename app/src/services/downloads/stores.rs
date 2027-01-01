use gpui_kit::*;
use heronite_amazon::cmd::Nile;
use heronite_data::DataPaths;
use heronite_epic::cmd::Cancel;
use heronite_epic::ops::{self as epic_ops, OpResult};
use heronite_gog::cmd::Gogdl;
use heronite_gog::installed::Installed;
use heronite_i18n::{tr, trn};
use heronite_itch::butler::Butler;
use heronite_launch::settings::GlobalSettings;
use heronite_launch::store_launcher::StoreLauncher;
use serde_json::Value;

use super::{Account, Downloads, DownloadsEvent, Store, StoreState};

/// A store's files as read in the background.
struct Local {
    account: Option<Account>,
    owned: usize,
    installed: usize,
    updates: Vec<String>,
    pinned: Vec<String>,
    from_launcher: Vec<String>,
}

fn read_local(paths: &DataPaths, store: Store) -> Local {
    let reading = store.source().enabled(paths);
    match store {
        Store::Gog => {
            let stats = heronite_gog::library::stats(paths);
            let installed = heronite_gog::installed::load(paths);
            let apps = |of: fn(&Installed) -> bool| installed.iter().filter(|g| of(g)).map(|g| g.app_name.clone()).collect();
            Local {
                account: heronite_gog::user::account(paths).filter(|_| heronite_gog::user::is_logged_in(paths)).map(|a| Account {
                    logged_in: true,
                    name: a.username,
                    expired: false,
                }),
                owned: stats.owned,
                installed: stats.installed,
                updates: if reading { heronite_gog::updates::cached_updates(paths) } else { Vec::new() },
                pinned: apps(|g| g.pinned_version),
                from_launcher: apps(Installed::from_galaxy),
            }
        }
        Store::Amazon => {
            let stats = heronite_amazon::library::stats(paths);
            Local {
                account: heronite_amazon::user::account(paths).filter(|_| heronite_amazon::user::is_logged_in(paths)).map(|a| Account {
                    logged_in: true,
                    name: a.name,
                    expired: false,
                }),
                owned: stats.owned,
                installed: stats.installed,
                updates: if reading { heronite_amazon::updates::cached_updates(paths) } else { Vec::new() },
                pinned: Vec::new(),
                from_launcher: heronite_amazon::amazon_app::from_app(paths),
            }
        }
        Store::Itch => {
            let stats = heronite_itch::library::stats(paths);
            Local {
                account: heronite_itch::user::account(paths).map(|a| Account {
                    logged_in: true,
                    name: a.name().to_string(),
                    expired: false,
                }),
                owned: stats.owned,
                installed: stats.installed,
                updates: if reading { heronite_itch::ops::cached_updates(paths) } else { Vec::new() },
                pinned: Vec::new(),
                from_launcher: heronite_itch::library::of_the_app(paths),
            }
        }
    }
}

/// Library refresh + update check, over the network.
fn refresh_blocking(paths: &DataPaths, store: Store) -> anyhow::Result<Local> {
    // Sign-in can finish after the user switched off reading.
    if !store.source().enabled(paths) {
        return Ok(read_local(paths, store));
    }
    match store {
        Store::Gog => {
            let gogdl = Gogdl::locate_or_install(paths)?;
            heronite_gog::library::refresh(paths, &gogdl)?;
            if !store.source().enabled(paths) {
                return Ok(read_local(paths, store));
            }
            // GOG Galaxy's games of the library show as installed (Windows).
            if cfg!(windows) {
                if let Err(err) = heronite_gog::galaxy::import(paths) {
                    log::warn!("gog: reading GOG Galaxy's games: {err:#}");
                }
            }
            if let Err(err) = heronite_gog::updates::check(paths, &gogdl) {
                log::warn!("gog: checking for updates: {err:#}");
            }
        }
        Store::Amazon => {
            let nile = Nile::locate_or_install(paths)?;
            heronite_amazon::library::refresh(paths, &nile)?;
            if !store.source().enabled(paths) {
                return Ok(read_local(paths, store));
            }
            if StoreLauncher::Amazon.selected(&GlobalSettings::load(paths)) {
                if let Some(db) = heronite_amazon::amazon_app::database() {
                    if let Err(err) = heronite_amazon::amazon_app::follow(paths, &db, || Ok(nile.clone())) {
                        log::warn!("amazon: reading the Amazon Games app's games: {err:#}");
                    }
                }
            }
            if let Err(err) = heronite_amazon::updates::check(paths, &nile) {
                log::warn!("amazon: checking for updates: {err:#}");
            }
        }
        Store::Itch => {
            let butler = Butler::locate_or_install(paths)?;
            heronite_itch::library::refresh(paths, &butler)?;
            if !store.source().enabled(paths) {
                return Ok(read_local(paths, store));
            }
            if let Err(err) = heronite_itch::ops::check_updates(paths, &butler) {
                log::warn!("itch: checking for updates: {err:#}");
            }
        }
    }
    Ok(read_local(paths, store))
}

pub(super) fn failed(err: anyhow::Error) -> OpResult {
    OpResult { ok: false, aborted: false, warning: false, message: format!("{err:#}") }
}

pub(super) fn done(message: &str) -> OpResult {
    OpResult { ok: true, aborted: false, warning: false, message: message.to_string() }
}

/// A finished operation that may have been cancelled.
fn ended(result: anyhow::Result<()>, cancel: &Cancel, message: &str) -> OpResult {
    match result {
        _ if cancel.is_requested() => OpResult { ok: false, aborted: true, warning: false, message: tr!("Cancelled").into() },
        Ok(()) => done(message),
        Err(err) => failed(err),
    }
}

/// The library entry of a game of any store (Epic, GOG, Amazon, itch.io).
pub fn any_library_entry(paths: &DataPaths, app_name: &str) -> Option<Value> {
    super::library_entry(paths, app_name)
        .or_else(|| heronite_gog::library::game_info(paths, app_name))
        .or_else(|| heronite_amazon::library::game_info(paths, app_name))
        .or_else(|| heronite_itch::library::game_info(paths, app_name))
}

impl Downloads {
    pub fn store(&self, store: Store) -> &StoreState {
        match store {
            Store::Gog => &self.gog,
            Store::Amazon => &self.amazon,
            Store::Itch => &self.itch,
        }
    }

    pub(super) fn store_mut(&mut self, store: Store) -> &mut StoreState {
        match store {
            Store::Gog => &mut self.gog,
            Store::Amazon => &mut self.amazon,
            Store::Itch => &mut self.itch,
        }
    }

    fn apply_local(&mut self, store: Store, local: Local) {
        let st = self.store_mut(store);
        // The tool's files still hold the refused sign-in: it stays expired until the next login.
        let expired = st.account.expired;
        st.account = local.account.unwrap_or_default();
        if expired {
            st.account.logged_in = false;
            st.account.expired = true;
        }
        st.owned = local.owned;
        st.installed = local.installed;
        st.updates = local.updates.into_iter().collect();
        st.pinned = local.pinned.into_iter().collect();
        st.from_launcher = local.from_launcher.into_iter().collect();
    }

    /// Account, counts and known updates of `store` from its files.
    pub(in crate::services) fn store_reload_local(&mut self, store: Store, cx: &mut Context<Self>) {
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let local = cx.background_spawn(async move { read_local(&paths, store) }).await;
            this.update(cx, |this, cx| {
                this.apply_local(store, local);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Rebuilds itch.io's library file, without the network: which games it has was changed.
    pub fn itch_rebuild_library(&mut self, cx: &mut Context<Self>) {
        if !crate::services::store_libraries::enabled(Store::Itch.source(), cx) {
            return;
        }
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (written, local) = cx
                .background_spawn(async move {
                    let written = heronite_itch::library::write_library(&paths);
                    (written, read_local(&paths, Store::Itch))
                })
                .await;
            this.update(cx, |this, cx| {
                if let Err(err) = written {
                    let store = Store::Itch.name();
                    this.toast(cx, tr!("Could not refresh the {store} library: {error}", store, error = format!("{err:#}")), true);
                }
                this.apply_local(Store::Itch, local);
                this.emit(cx, DownloadsEvent::LibraryChanged);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Amazon's sign-in starts with nile (downloaded first when missing): `then` gets the page to open, `None` when nile is already logged in.
    pub fn amazon_begin_login(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Option<String>, String>, &mut Context<Self>) + 'static,
    ) {
        let paths = self.data_paths.clone();
        self.amazon.last_error = None;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let nile = Nile::locate_or_install(&paths)?;
                    heronite_amazon::user::start_login(&nile)
                })
                .await;
            this.update(cx, |this, cx| {
                let res = match res {
                    Ok(Some(request)) => {
                        let url = request.url.clone();
                        this.amazon_login = Some(request);
                        Ok(Some(url))
                    }
                    Ok(None) => {
                        this.store_reload_local(Store::Amazon, cx);
                        Ok(None)
                    }
                    Err(err) => {
                        // Shown on the page; logged too, so a report has it.
                        log::warn!("amazon: {err:#}");
                        Err(format!("{err:#}"))
                    }
                };
                then(this, res, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Returns the browser URL and keeps the verifier in this process.
    pub fn itch_begin_oauth(&mut self) -> anyhow::Result<String> {
        let request = heronite_itch::user::begin_oauth()?;
        let url = request.url.clone();
        self.itch_oauth = Some(request);
        Ok(url)
    }

    /// Whether a sign-in opened in the browser has not come back yet.
    pub fn itch_oauth_pending(&self) -> bool {
        self.itch_oauth.as_ref().is_some_and(|r| !r.expired())
    }

    pub fn itch_oauth_callback(&mut self, callback: heronite_itch::user::OAuthCallback, cx: &mut Context<Self>) {
        if self.itch.logging_in {
            return;
        }
        let Some(request) = self.itch_oauth.take_if(|r| r.matches_state(&callback)) else {
            // Of a sign-in started before the app was, or replaced by a newer one.
            if !self.itch.account.logged_in {
                self.toast(cx, tr!("This itch.io sign-in has expired: log in again"), true);
            }
            return;
        };
        self.itch.logging_in = true;
        self.itch.last_error = None;
        let paths = self.data_paths.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let butler = Butler::locate_or_install(&paths)?;
                    let account = heronite_itch::user::complete_oauth(&paths, &butler, &request, &callback)?;
                    let (local, sync_error) = match refresh_blocking(&paths, Store::Itch) {
                        Ok(local) => (local, None),
                        Err(err) => (read_local(&paths, Store::Itch), Some(format!("{err:#}"))),
                    };
                    anyhow::Ok((account.name().to_owned(), local, sync_error))
                })
                .await;
            this.update(cx, |this, cx| {
                this.itch.logging_in = false;
                match result {
                    Ok((name, local, sync_error)) => {
                        this.itch.account.expired = false;
                        this.apply_local(Store::Itch, local);
                        this.itch.last_error = sync_error;
                        this.toast(cx, tr!("Logged in as {name}", name), false);
                        this.emit(cx, DownloadsEvent::LibraryChanged);
                    }
                    Err(err) => {
                        let msg = format!("{err:#}");
                        this.itch.last_error = Some(msg.clone());
                        this.toast(cx, msg, true);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Logs in with the code the login window returned or the user pasted (Amazon: after [`amazon_begin_login`](Self::amazon_begin_login)), then refreshes the library.
    pub fn store_login(&mut self, store: Store, input: String, cx: &mut Context<Self>) {
        if self.store(store).logging_in {
            return;
        }
        if store == Store::Itch {
            self.itch_oauth = None;
        }
        let request = match store {
            Store::Gog | Store::Itch => None,
            Store::Amazon => match self.amazon_login.clone() {
                Some(r) => Some(r),
                None => {
                    self.toast(cx, tr!("Open the Amazon sign-in page first"), true);
                    return;
                }
            },
        };
        let st = self.store_mut(store);
        st.logging_in = true;
        st.last_error = None;
        cx.notify();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    let name = match (store, request) {
                        (Store::Amazon, Some(request)) => {
                            let nile = Nile::locate_or_install(&paths)?;
                            heronite_amazon::user::register(&paths, &nile, &request, &input)?.name
                        }
                        (Store::Itch, _) => {
                            let butler = Butler::locate_or_install(&paths)?;
                            heronite_itch::user::login(&paths, &butler, &input)?.name().to_string()
                        }
                        _ => {
                            let gogdl = Gogdl::locate_or_install(&paths)?;
                            heronite_gog::user::login(&paths, &gogdl, &input)?.username
                        }
                    };
                    // The library right away, like after an Epic login.
                    let local = match refresh_blocking(&paths, store) {
                        Ok(local) => local,
                        Err(err) => {
                            log::warn!("{}: refreshing the library after the login: {err:#}", store.runner());
                            read_local(&paths, store)
                        }
                    };
                    anyhow::Ok((name, local))
                })
                .await;
            this.update(cx, |this, cx| {
                this.store_mut(store).logging_in = false;
                match res {
                    Ok((name, local)) => {
                        if store == Store::Amazon {
                            this.amazon_login = None;
                        }
                        this.store_mut(store).account.expired = false;
                        this.apply_local(store, local);
                        this.toast(cx, tr!("Logged in as {name}", name), false);
                        this.emit(cx, DownloadsEvent::LibraryChanged);
                        // The games the Amazon Games app already installed on this PC.
                        if store == Store::Amazon {
                            this.amazon_import_app_games(true, cx);
                        }
                    }
                    Err(err) => {
                        let msg = format!("{err:#}");
                        this.store_mut(store).last_error = Some(msg.clone());
                        this.toast(cx, msg, true);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn store_logout(&mut self, store: Store, cx: &mut Context<Self>) {
        if self.store(store).logging_in {
            return;
        }
        if store == Store::Itch {
            self.itch_oauth = None;
        }
        // Logout also rewrites the catalogue to keep just the installed games.
        self.store_mut(store).logging_in = true;
        cx.notify();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    match store {
                        Store::Gog => heronite_gog::user::logout(&paths),
                        Store::Amazon => {
                            let nile = Nile::locate(&paths)?;
                            heronite_amazon::user::logout(&paths, &nile)
                        }
                        Store::Itch => heronite_itch::user::logout(&paths),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.store_mut(store).logging_in = false;
                match res {
                    Ok(()) => {
                        *this.store_mut(store) = StoreState::default();
                        this.toast(cx, tr!("Logged out of {store}", store = store.name()), false);
                        this.emit(cx, DownloadsEvent::LibraryChanged);
                        this.store_reload_local(store, cx);
                    }
                    Err(err) => this.toast(cx, format!("{err:#}"), true),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn store_refresh(&mut self, store: Store, quiet: bool, auto_update: bool, cx: &mut Context<Self>) {
        if !crate::services::store_libraries::enabled(store.source(), cx) {
            return;
        }
        if store == Store::Itch && !quiet {
            self.itch_refresh_links(cx);
        }
        let st = self.store_mut(store);
        if st.refreshing || !st.account.logged_in || st.logging_in {
            return;
        }
        st.refreshing = true;
        st.last_error = None;
        cx.notify();
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let (res, online) = cx
                .background_spawn(async move {
                    let res = refresh_blocking(&paths, store);
                    // A token refresh that failed offline is not an expired sign-in.
                    let online = !res.as_ref().is_err_and(heronite_epic::session::is_expired)
                        || heronite_launch::net::Net::is_online(&heronite_launch::net::SystemNet);
                    (res, online)
                })
                .await;
            this.update(cx, |this, cx| {
                this.store_mut(store).refreshing = false;
                if !crate::services::store_libraries::enabled(store.source(), cx) {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(local) => {
                        this.apply_local(store, local);
                        let n = this.store_updates_count(store);
                        let msg = if n > 0 {
                            trn!(
                                n,
                                "{store} library refreshed: {n} update available",
                                "{store} library refreshed: {n} updates available",
                                store = store.name()
                            )
                        } else {
                            tr!("{store} library refreshed", store = store.name()).to_string()
                        };
                        if quiet {
                            log::info!("{}: {msg}", store.runner());
                        } else {
                            this.toast(cx, msg, false);
                        }
                        this.emit(cx, DownloadsEvent::LibraryChanged);
                        if auto_update {
                            this.queue_auto_updates(None, cx);
                        }
                    }
                    Err(err) if online && heronite_epic::session::is_expired(&err) => this.mark_expired(Some(store), cx),
                    Err(err) => {
                        let msg = format!("{err:#}");
                        this.store_mut(store).last_error = Some(msg.clone());
                        let first = msg.lines().next().unwrap_or("").to_string();
                        this.toast(cx, tr!("Could not refresh the {store} library: {error}", store = store.name(), error = first), true);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Queues an update for every game of `store` that has one.
    pub fn store_update_all(&mut self, store: Store, cx: &mut Context<Self>) {
        let apps: Vec<String> = self.healthy_store_updates(store).cloned().collect();
        self.queue_updates_of(apps, cx);
    }

    /// Queues updates for `apps` (any store) that are not queued yet.
    pub fn queue_updates_of(&mut self, apps: Vec<String>, cx: &mut Context<Self>) {
        let apps = self.updatable(apps, cx);
        if apps.is_empty() {
            return;
        }
        let paths = self.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let entries: Vec<Value> =
                cx.background_spawn(async move { apps.iter().filter_map(|a| any_library_entry(&paths, a)).collect() }).await;
            this.update(cx, |this, cx| {
                for info in entries {
                    this.queue_update(info, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn store_verify(&mut self, store: Store, app_name: &str, cx: &mut Context<Self>) {
        if self.files_in_use(app_name, cx) {
            return;
        }
        let app = app_name.to_string();
        self.run_task_then(
            app_name,
            tr!("Verifying"),
            true,
            cx,
            move |paths, cancel, report| {
                let mut on_percent = |p: f64| report(Some(p as f32));
                let res = match store {
                    Store::Gog => Gogdl::locate(paths).and_then(|g| heronite_gog::ops::repair(paths, &g, &app, cancel, &mut on_percent)),
                    Store::Amazon => {
                        Nile::locate(paths).and_then(|n| heronite_amazon::ops::verify(paths, &n, &app, cancel, &mut on_percent))
                    }
                    // butler has no check of an install's files (the menu does not offer it).
                    Store::Itch => Err(anyhow::anyhow!(tr!("itch.io games cannot be verified"))),
                };
                ended(res, cancel, tr!("Finished repairing"))
            },
            |_, _, _| {},
        );
    }

    /// Uninstall; optionally removes the Wine prefix and the game settings.
    pub fn store_uninstall(&mut self, store: Store, app_name: &str, remove_prefix: bool, remove_settings: bool, cx: &mut Context<Self>) {
        let app = app_name.to_string();
        self.run_task_then(
            app_name,
            tr!("Uninstalling"),
            false,
            cx,
            move |paths, _, _| {
                let res = match store {
                    Store::Gog => heronite_gog::ops::uninstall(paths, &app),
                    Store::Amazon => Nile::locate(paths).and_then(|n| heronite_amazon::ops::uninstall(paths, &n, &app)),
                    Store::Itch => heronite_itch::ops::uninstall(paths, &app, None).map(|()| None),
                };
                // What did not go as asked, for the toast.
                let mut problems: Vec<String> = match res {
                    Err(err) => return failed(err),
                    Ok(problem) => problem.into_iter().collect(),
                };
                // The prefix is looked up before the settings are deleted.
                if remove_prefix {
                    problems.extend(epic_ops::remove_prefix_note(paths, &app));
                }
                if remove_settings {
                    epic_ops::remove_settings_and_logs(paths, &app);
                }
                if problems.is_empty() {
                    done(tr!("Uninstalled"))
                } else {
                    OpResult::warn(format!("{}. {}", tr!("Uninstalled"), problems.join(" ")))
                }
            },
            |_, _, _| {},
        );
    }

    /// Uninstalls a file we manage, or unlinks a copy owned by the itch app.
    pub fn itch_remove_file(&mut self, app_name: &str, cave: &str, cx: &mut Context<Self>) {
        if self.files_in_use(app_name, cx) {
            return;
        }
        let (app, cave) = (app_name.to_string(), cave.to_string());
        let linked = heronite_itch::itch_app::linked(&cave);
        self.run_task_then(
            app_name,
            if linked { tr!("Unlinking file") } else { tr!("Uninstalling") },
            false,
            cx,
            move |paths, _, _| {
                if linked {
                    heronite_itch::itch_app::unlink(paths, &app, &cave).map_or_else(failed, |()| done(tr!("File unlinked")))
                } else {
                    heronite_itch::ops::uninstall(paths, &app, Some(&cave)).map_or_else(failed, |()| done(tr!("Uninstalled")))
                }
            },
            |_, _, _| {},
        );
    }

    /// Moves the install folder into `new_parent`.
    pub fn store_move(&mut self, store: Store, app_name: &str, new_parent: &str, cx: &mut Context<Self>) {
        if self.files_in_use(app_name, cx) {
            return;
        }
        let (app, to) = (app_name.to_string(), new_parent.to_string());
        self.run_task_then(
            app_name,
            tr!("Moving"),
            true,
            cx,
            move |paths, cancel, report| {
                let mut on_percent = |p: f64| report(Some(p as f32));
                let res = match store {
                    Store::Gog => heronite_gog::ops::move_install(paths, &app, &to, cancel, &mut on_percent),
                    Store::Amazon => heronite_amazon::ops::move_install(paths, &app, &to, cancel, &mut on_percent),
                    // The menu does not offer it: butler keeps its installs where it put them.
                    Store::Itch => Err(anyhow::anyhow!(tr!("itch.io games cannot be moved"))),
                };
                ended(res.map(|_| ()), cancel, tr!("Game moved"))
            },
            |_, _, _| {},
        );
    }

    /// Adds a copy that is already on disk.
    pub fn store_import(
        &mut self,
        store: Store,
        app_name: Option<String>,
        folder: &str,
        wine_prefix: Option<String>,
        wine_version: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let key = app_name.clone().unwrap_or_else(|| folder.to_string());
        let folder = folder.to_string();
        self.run_task_then(
            &key,
            tr!("Importing"),
            false,
            cx,
            move |paths, _, _| {
                let res = match (store, app_name) {
                    (Store::Gog, _) => Gogdl::locate_or_install(paths).and_then(|g| heronite_gog::ops::import(paths, &g, &folder)),
                    (Store::Amazon, Some(app)) => {
                        Nile::locate_or_install(paths).and_then(|n| heronite_amazon::ops::import(paths, &n, &app, &folder)).map(|_| app)
                    }
                    (Store::Amazon, None) => Err(anyhow::anyhow!(tr!("Choose the game to import"))),
                    (Store::Itch, _) => Err(anyhow::anyhow!(tr!("itch.io games cannot be imported"))),
                };
                let app = match res {
                    Ok(app) => app,
                    Err(err) => return failed(err),
                };
                if wine_prefix.is_some() || wine_version.is_some() {
                    if let Err(err) = epic_ops::write_wine_config(paths, &app, wine_prefix.as_deref().unwrap_or(""), wine_version.as_ref())
                    {
                        log::warn!("writing the Wine settings of {app}: {err:#}");
                    }
                }
                done(tr!("Game imported"))
            },
            |_, _, _| {},
        );
    }
}

/// Cloud saves of a GOG game around a launch: `flag` is `--skip-upload` (download before the game starts) or `--skip-download` (upload after it exits).
pub fn gog_sync_saves_flag(paths: &DataPaths, app_name: &str, flag: &str) -> Result<String, String> {
    let gogdl = Gogdl::locate_or_install(paths).map_err(|e| format!("{e:#}"))?;
    heronite_gog::saves::sync_flag(paths, &gogdl, app_name, flag).map_err(|e| format!("{e:#}"))
}

/// The GOG account Comet signs in with while a GOG game runs (see `heronite_launch::galaxy`): the signed-in one, with tokens gogdl refreshes, unless Comet is off in Settings → Achievements.
pub struct GogGalaxyAccount(pub DataPaths);

impl heronite_launch::galaxy::GalaxyAccount for GogGalaxyAccount {
    fn login(&self) -> Result<Option<heronite_launch::galaxy::GalaxyLogin>, String> {
        let app = heronite_data::AppPaths::for_data(&self.0);
        if !heronite_achievements::prefs::read(&app).gog_comet || !heronite_gog::user::is_logged_in(&self.0) {
            return Ok(None);
        }
        // Comet needs Heronite to stop it when the game exits.
        use crate::system::settings::{OnGameStart, SysSettings};
        if SysSettings::load(&self.0).on_game_start == OnGameStart::Close {
            return Ok(None);
        }
        let Some(account) = heronite_gog::user::account(&self.0) else { return Ok(None) };
        // Signed in, gogdl is there: never a download before a game starts.
        let gogdl = Gogdl::locate(&self.0).map_err(|e| format!("{e:#}"))?;
        let limit = heronite_launch::galaxy::LOGIN_LIMIT;
        let c = heronite_gog::user::credentials_within(&self.0, &gogdl, limit).map_err(|e| format!("{e:#}"))?;
        if c.refresh_token.is_empty() {
            return Err("gogdl has no refresh token for the GOG account: log in to GOG again".into());
        }
        Ok(Some(heronite_launch::galaxy::GalaxyLogin {
            access_token: c.access_token,
            refresh_token: c.refresh_token,
            user_id: c.user_id,
            username: account.username,
        }))
    }
}

/// The first launch of a GOG game in a prefix asks gogdl for the game's installers and redistributables (the launch crate cannot depend on the GOG crate).
pub struct StoreLaunchSetup(pub DataPaths);

impl heronite_launch::first_launch::StoreSetup for StoreLaunchSetup {
    fn steps(&self, runner: &str, app_name: &str, install_path: &str) -> Result<Vec<heronite_launch::plan::SetupStep>, String> {
        if runner != "gog" {
            return Ok(Vec::new());
        }
        let gogdl = Gogdl::locate_or_install(&self.0).map_err(|e| format!("{e:#}"))?;
        heronite_gog::setup::first_launch_steps(&self.0, &gogdl, app_name, install_path).map_err(|e| format!("{e:#}"))
    }
}
