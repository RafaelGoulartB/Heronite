mod console;
mod palette;

use heronite_i18n::{tr, trc, trn};
use std::process::{Command, Stdio};

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::eos_overlay;
use heronite_epic::user::BROWSER_LOGIN_URL;

use super::store_folder::{Owner, StoreFolder};
use super::{columns, status_pill, stores, Page, PageCtx, PageEvent};
use crate::dialogs::epic_import::EpicImportPicker;
use crate::dialogs::epic_install::{EpicInstallDialog, Mode};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::widgets::{fmt_percent, progress_bar};
use crate::services::{self, Downloads};
use crate::theme;
use crate::ui::controls::{action_button, button, caption, card, row, ButtonKind};
use crate::ui::fields::{meta_text, new_input};
use crate::ui::icon;

pub struct EpicPage {
    ctx: PageCtx,
    svc: Entity<Downloads>,
    code: Entity<InputState>,
    confirm_logout: bool,
    confirm_eos_remove: bool,
    browser_login: bool,
    window_open: bool,
    launcher: bool,
    notice: Option<(SharedString, bool)>,
    dialog: Option<AnyView>,
    dialog_sub: Option<Subscription>,
    folder: Entity<StoreFolder>,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
}

impl EventEmitter<PageEvent> for EpicPage {}

impl EpicPage {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc = services::downloads(cx);
        cx.observe(&svc, |_, _, cx| cx.notify()).detach();
        stores::watch(cx);
        let code = new_input(window, cx, "", tr!("Authorization code or the page's JSON"));
        // Installed version and the latest one (Heroic asks when the settings open).
        svc.update(cx, |s, cx| s.eos_reload(true, cx));
        let debug = crate::env::value("HERONITE_DEBUG_EPIC_PAGE");
        let paths = ctx.data_paths.clone();
        let folder = cx.new(|cx| StoreFolder::new(paths, Owner::Store(heronite_data::store_folders::EPIC, "Epic Games"), cx));
        cx.observe(&folder, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            ctx,
            svc,
            code,
            confirm_logout: false,
            confirm_eos_remove: debug.as_deref() == Some("eos-remove"),
            browser_login: false,
            window_open: false,
            launcher: heronite_epic::egl::manifests_dir().is_some(),
            notice: None,
            dialog: None,
            dialog_sub: None,
            folder,
            console_list: Default::default(),
            layer: Default::default(),
        };
        // Screenshots: `HERONITE_DEBUG_EPIC_PAGE=import|logout|eos-remove`.
        match debug.as_deref() {
            Some("import") => {
                let data_paths = this.ctx.data_paths.clone();
                let picker = cx.new(|cx| EpicImportPicker::new(data_paths, window, cx));
                this.open_dialog(picker, window, cx);
            }
            Some("logout") => this.confirm_logout = true,
            _ => {}
        }
        this
    }

    /// The page came on screen: the default install folder may have changed.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.folder.update(cx, |f, cx| f.reload(cx));
    }

    fn open_dialog<V>(&mut self, view: Entity<V>, window: &mut Window, cx: &mut Context<Self>)
    where
        V: Render + EventEmitter<DialogEvent>,
    {
        self.dialog_sub = Some(cx.subscribe_in(&view, window, |this, view, ev: &DialogEvent, window, cx| {
            if matches!(ev, DialogEvent::Close | DialogEvent::ChangedAndClose) {
                this.dialog = None;
                this.dialog_sub = None;
                if let Ok(picker) = view.clone().into_any().downcast::<EpicImportPicker>() {
                    if let Some(game) = picker.update(cx, |p, _| p.picked.take()) {
                        let (data_paths, app) = (this.ctx.data_paths.clone(), this.ctx.app.clone());
                        let dlg = cx.new(|cx| EpicInstallDialog::new(data_paths, app, game, Mode::Import, window, cx));
                        this.open_dialog(dlg, window, cx);
                    }
                }
            }
            cx.notify();
        }));
        self.dialog = Some(view.into());
        cx.notify();
    }

    /// The EOS Overlay: install / update / uninstall (the per-game switch is in
    /// the game's context menu, like Heroic's game menu).
    fn eos_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let (eos, busy) = {
            let s = self.svc.read(cx);
            (s.eos().clone(), s.busy_of(eos_overlay::APP_NAME).cloned())
        };
        let working = busy.is_some();
        let desc = (eos.installed && !working)
            .then(|| tr!("Current version {version}  \u{b7}  Latest {latest}", version = eos.version, latest = eos.latest));
        let mut actions = div().flex().flex_wrap().items_center().justify_end().gap(px(8.));
        if let Some(b) = &busy {
            if let Some(cancel) = b.cancel.clone() {
                actions = actions.child(button("eos-cancel", ButtonKind::Glass, tr!("Cancel")).on_click(move |_, _, _| cancel.request()));
            }
        } else if eos.installed {
            let outdated = !eos.latest.is_empty() && eos.latest != eos.version && !eos.checking;
            if outdated {
                actions =
                    actions.child(button("eos-update", ButtonKind::Primary, tr!("Update")).on_click(cx.listener(|this, _, _, cx| {
                        this.svc.update(cx, |s, cx| s.eos_install(cx));
                    })));
            } else {
                actions = actions.child(action_button(
                    "eos-check",
                    ButtonKind::Glass,
                    if eos.checking { tr!("Checking for updates...") } else { tr!("Check for updates") },
                    !eos.checking,
                    cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.eos_check_updates(cx))),
                ));
            }
            actions = actions.child(button("eos-remove", ButtonKind::Danger, tr!("Uninstall")).on_click(cx.listener(|this, _, _, cx| {
                this.confirm_eos_remove = !this.confirm_eos_remove;
                cx.notify();
            })));
        } else {
            actions = actions.child(button("eos-install", ButtonKind::Primary, tr!("Install")).on_click(cx.listener(|this, _, _, cx| {
                this.svc.update(cx, |s, cx| s.eos_install(cx));
            })));
        }
        let mut rows = vec![row(eos_main_text(eos.installed, working), desc.as_deref(), actions).into_any_element()];
        if let Some(on) = eos.enabled.filter(|_| services::downloads::eos_global()) {
            let switch = crate::ui::controls::toggle("eos-global", on, working).on_click(cx.listener(move |this, _, _, cx| {
                this.svc.update(cx, |s, cx| s.eos_set_global(!on, cx));
            }));
            rows.push(
                row(tr!("Use the overlay in games"), Some(tr!("On Windows the overlay is on or off for every game at once.")), switch)
                    .into_any_element(),
            );
        }
        if let Some(b) = &busy {
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .py(px(12.))
                    .child(div().text_size(px(13.)).text_color(theme::text_primary()).child(match b.percent {
                        Some(p) => format!("{} {}", b.label, fmt_percent(p as f64)),
                        None => format!("{}...", b.label),
                    }))
                    .child(progress_bar(b.percent, 6., theme::accent()))
                    .into_any_element(),
            );
        }
        if self.confirm_eos_remove && eos.installed && !working {
            rows.push(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .py(px(12.))
                    .child(
                        div().flex_1().min_w(px(240.)).text_size(px(13.)).child(tr!("Are you sure you want to uninstall the EOS Overlay?")),
                    )
                    .child(button("eos-remove-no", ButtonKind::Ghost, tr!("No")).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_eos_remove = false;
                        cx.notify();
                    })))
                    .child(button("eos-remove-yes", ButtonKind::Danger, tr!("Yes, uninstall")).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_eos_remove = false;
                        this.svc.update(cx, |s, cx| s.eos_remove(cx));
                        cx.notify();
                    })))
                    .into_any_element(),
            );
        }
        let hint = if services::downloads::eos_global() {
            tr!("Games that use Epic Online Services show it with Shift+F3.")
        } else {
            tr!("Enable or disable the overlay for a game from the game's menu (right-click).")
        };
        div().flex().flex_col().child(card(rows)).child(div().mt(px(8.)).mx(px(6.)).child(meta_text(hint)))
    }

    fn start_window_login(&mut self, cx: &mut Context<Self>) {
        let Some(helper) = crate::pages::store::login_helper() else {
            self.browser_login = true;
            self.notice = Some((
                tr!("The login window (heronite-epic-login) was not found next to the app. Use the browser method below.").into(),
                true,
            ));
            cx.notify();
            return;
        };
        self.window_open = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_spawn(async move {
                    // Guarded helper: closes with the app instead of being orphaned.
                    let mut cmd = Command::new(helper);
                    cmd.stdin(Stdio::null());
                    heronite_data::proc::guard(&mut cmd).output()
                })
                .await;
            this.update(cx, |this, cx| {
                this.window_open = false;
                // A missing or failed webview leaves the browser as the way in.
                if !matches!(&out, Ok(o) if o.status.success() || o.status.code() == Some(4)) {
                    this.browser_login = true;
                }
                match out {
                    Ok(o) if o.status.success() => {
                        let code = String::from_utf8_lossy(&o.stdout).trim().to_string();
                        if code.is_empty() {
                            this.notice = Some((tr!("The login window closed without a code.").into(), true));
                        } else {
                            this.svc.update(cx, |s, cx| s.login(code, cx));
                        }
                    }
                    // 127: the loader could not start it (WebKitGTK 4.1 is missing).
                    Ok(o) if !cfg!(windows) && o.status.code() == Some(127) => {
                        this.notice = Some((
                            tr!("The login window needs WebKitGTK 4.1, which is not installed. Use the browser method below.").into(),
                            true,
                        ))
                    }
                    Ok(o) if cfg!(windows) && o.status.code() == Some(super::store::LOGIN_NO_WEBVIEW) => {
                        this.notice = Some((super::store::no_webview_notice(), true));
                    }
                    Ok(o) if o.status.code() == Some(4) => {}
                    Ok(o) => {
                        log::warn!("the login window stopped ({}): {}", o.status, String::from_utf8_lossy(&o.stderr).trim());
                        this.notice = Some((tr!("The login window stopped unexpectedly. Use the browser method below.").into(), true));
                    }
                    Err(err) => this.notice = Some((tr!("Could not open the login window: {err}", err).into(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_browser(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = heronite_platform::shell::open(BROWSER_LOGIN_URL) {
            self.notice = Some((tr!("Could not open the browser: {err}", err).into(), true));
            cx.notify();
        }
    }

    fn submit_code(&mut self, cx: &mut Context<Self>) {
        let text = self.code.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.notice = None;
        self.svc.update(cx, |s, cx| s.login(text, cx));
    }
}

/// "1 installed" / "3 installed" (Portuguese inflects it).
fn installed_count(n: usize) -> String {
    if n == 1 {
        trc!("one", "{n} installed", n)
    } else {
        trc!("other", "{n} installed", n)
    }
}

/// Text under "EOS Overlay" (`getMainEosText`).
fn eos_main_text(installed: bool, working: bool) -> &'static str {
    match (installed, working) {
        (true, true) => tr!("The EOS Overlay is being updated..."),
        (true, false) => tr!("The EOS Overlay is installed"),
        (false, true) => tr!("The EOS Overlay is being installed..."),
        (false, false) => tr!("The EOS Overlay is not installed"),
    }
}

impl Render for EpicPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        let (account, stats, updates, refreshing, logging_in, last_error) = {
            let s = self.svc.read(cx);
            (s.account().clone(), s.stats().clone(), s.epic_updates_count(), s.refreshing, s.logging_in, s.last_error.clone())
        };

        let mut column = div().flex().flex_col().w_full();
        if account.logged_in {
            let mut rows: Vec<AnyElement> = Vec::new();
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .py(px(14.))
                    .child(icon(Icon::AccountCircle, px(44.), theme::accent()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .font_family(theme::font_heading())
                                    .text_size(px(20.))
                                    .font_weight(theme::W_BOLD)
                                    .text_color(theme::text_primary())
                                    .child(account.name.clone()),
                            )
                            .child(div().flex().child(status_pill(tr!("Logged in to Epic Games"), theme::success()))),
                    )
                    .child(button("epic-logout", ButtonKind::Glass, tr!("Log out")).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_logout = !this.confirm_logout;
                        cx.notify();
                    })))
                    .into_any_element(),
            );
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
                                .child(tr!("Log out of Epic Games? Your installed games stay on disk.")),
                        )
                        .child(button("epic-logout-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_logout = false;
                            cx.notify();
                        })))
                        .child(button("epic-logout-yes", ButtonKind::Danger, tr!("Log out")).on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_logout = false;
                            this.svc.update(cx, |s, cx| s.logout(cx));
                            cx.notify();
                        })))
                        .into_any_element(),
                );
            }
            column = column.child(caption(tr!("Account"))).child(card(rows));
            let mut rows: Vec<AnyElement> = Vec::new();
            let line = format!(
                "{}  \u{b7}  {}  \u{b7}  {}",
                trn!(stats.owned, "{n} game in your library", "{n} games in your library"),
                installed_count(stats.installed),
                trn!(updates, "{n} update available", "{n} updates available"),
            );
            let mut lib_actions = div().flex().items_center().gap(px(8.));
            if updates > 0 {
                lib_actions = lib_actions.child(
                    button("epic-update-all", ButtonKind::Glass, tr!("Update all ({updates})", updates))
                        .on_click(cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.update_all_epic(cx)))),
                );
            }
            lib_actions = lib_actions.child(action_button(
                "epic-refresh",
                ButtonKind::Primary,
                if refreshing { tr!("Refreshing...") } else { tr!("Refresh library") },
                !refreshing,
                cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.refresh_library(cx))),
            ));
            rows.push(row(tr!("Your games"), Some(&line), lib_actions).into_any_element());
            rows.push(
                row(
                    tr!("Import an installed game"),
                    Some(tr!("Add a game that is already on this PC without downloading it again.")),
                    button("epic-import", ButtonKind::Glass, tr!("Import game")).on_click(cx.listener(|this, _, window, cx| {
                        let data_paths = this.ctx.data_paths.clone();
                        let picker = cx.new(|cx| EpicImportPicker::new(data_paths, window, cx));
                        this.open_dialog(picker, window, cx);
                    })),
                )
                .into_any_element(),
            );
            if self.launcher {
                let importing = self.svc.read(cx).busy_of(services::downloads::LAUNCHER_IMPORT).is_some();
                rows.push(
                    row(
                        tr!("Epic Games Launcher"),
                        Some(tr!("Add the games the Epic Games Launcher installed on this PC, without downloading them again. Its files are not moved or deleted.")),
                        action_button(
                            "epic-launcher-import",
                            ButtonKind::Glass,
                            if importing { tr!("Importing...") } else { tr!("Import its games") },
                            !importing,
                            cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.import_from_launcher(cx))),
                        ),
                    )
                    .into_any_element(),
                );
            }
            column = column.child(caption(tr!("Library"))).child(card(rows));
        } else {
            let login = row(
                tr!("Log in with Epic Games"),
                Some(tr!("Your login is handled by legendary.")),
                action_button(
                    "epic-login-window",
                    ButtonKind::Primary,
                    if self.window_open {
                        tr!("Waiting for the login window...")
                    } else if logging_in {
                        tr!("Logging in...")
                    } else if account.expired {
                        tr!("Log in again")
                    } else {
                        tr!("Log in")
                    },
                    !self.window_open && !logging_in,
                    cx.listener(|this, _, _, cx| this.start_window_login(cx)),
                ),
            );
            column = column.child(caption(tr!("Account"))).child(card([login.into_any_element()]));

            column = column.child(stores::browser_toggle(self.browser_login).on_click(cx.listener(|d, _, _, cx| {
                d.browser_login = !d.browser_login;
                cx.notify();
            })));
            if self.browser_login {
                let can_submit = !logging_in && !self.code.read(cx).value().trim().is_empty();
                let step1 = stores::browser_step(
                    tr!("1. Open the login page"),
                    tr!("Sign in to Epic Games and copy the authorization code it shows (the value of \"authorizationCode\", or select all and copy the whole page)."),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(button("epic-open-browser", ButtonKind::Glass, tr!("Open in browser")).on_click(cx.listener(|this, _, _, cx| this.open_browser(cx))))
                        .child(button("epic-copy-link", ButtonKind::Ghost, tr!("Copy link")).on_click(cx.listener(|_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(BROWSER_LOGIN_URL.to_string()));
                        }))),
                );
                let step2 =
                    div().flex().flex_col().gap(px(10.)).py(px(12.)).child(div().text_size(px(14.)).child(tr!("2. Paste the code"))).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(div().flex_1().min_w_0().child(crate::ui::fields::input_box(&self.code, false)))
                            .child(action_button(
                                "epic-login-code",
                                ButtonKind::Primary,
                                if logging_in { tr!("Logging in...") } else { tr!("Log in") },
                                can_submit,
                                cx.listener(|this, _, _, cx| this.submit_code(cx)),
                            )),
                    );
                column = column
                    .child(div().h(px(8.)))
                    .child(card([step1.into_any_element(), step2.into_any_element()]))
                    .child(stores::browser_url(BROWSER_LOGIN_URL));
            }
        }
        if let Some((text, error)) = self.notice.clone() {
            column = div()
                .child(
                    div()
                        .mt(px(14.))
                        .mx(px(6.))
                        .text_size(px(13.))
                        .text_color(if error { theme::danger_text() } else { theme::text_primary() })
                        .child(text),
                )
                .child(column);
        }
        if let Some(err) = last_error {
            column = column.child(
                div()
                    .mt(px(10.))
                    .mx(px(6.))
                    .text_size(px(12.))
                    .text_color(theme::danger_text())
                    .child(err.lines().next().unwrap_or("").to_string()),
            );
        }
        let about = card([div()
            .py(px(12.))
            .text_size(px(13.))
            .line_height(px(19.))
            .text_color(theme::text_muted())
            .child(tr!("Games are installed, updated and verified with legendary."))
            .into_any_element()]);
        let side = div()
            .child(self.folder.clone())
            .child(caption("EOS Overlay"))
            .child(self.eos_panel(cx))
            .child(caption(tr!("About")))
            .child(about);
        // Wide: the account and library on the left; where games go, the
        // EOS Overlay and how it works on the right.
        let wide = stores::content_width(window) >= 910.;
        let body = columns(wide, [column, side]);
        div()
            .size_full()
            .relative()
            .child(stores::sheet("page-epic", Page::Epic, tr!("Your account, library and the EOS Overlay."), window, cx, body))
            .children(self.dialog.clone())
            .into_any_element()
    }
}
