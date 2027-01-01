//! Selecting the Galaxy library in settings. The cache identifies users
//! by account number, even when Galaxy itself is closed.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::launchers::Launcher;
use heronite_i18n::{tr, trn};

use crate::console::list::Row;
use crate::services::launcher_imports::LauncherImports;
use crate::ui::controls::{button_sm, ButtonKind};

pub(super) fn status(s: &LauncherImports) -> (String, bool) {
    if s.found.is_none() {
        return (tr!("Looking\u{2026}").into(), false);
    }
    if s.galaxy_error.is_some() {
        return (tr!("Unavailable").into(), false);
    }
    let Some(found) = s.summary(Launcher::Galaxy) else { return (tr!("Not found on this PC").into(), false) };
    let Some(accounts) = found.galaxy.as_ref().filter(|a| !a.available.is_empty()) else {
        return (tr!("No games yet").into(), false);
    };
    let Some(id) = accounts.selected else { return (tr!("Choose a GOG Galaxy account").into(), false) };
    let mut line = trn!(found.games, "{n} game", "{n} games");
    if accounts.available.len() > 1 {
        line = format!("{line}  \u{b7}  {}", tr!("Account {id}", id));
    }
    (line, true)
}

pub(super) fn choices(s: &LauncherImports, on: bool) -> &[i64] {
    match s.galaxy_accounts() {
        Some(a) if a.selected.is_none() || (!on && a.available.len() > 1) => &a.available,
        _ => &[],
    }
}

pub(super) fn buttons(svc: &Entity<LauncherImports>, choices: &[i64], cx: &App) -> Div {
    let s = svc.read(cx);
    let busy = s.busy.contains(&Launcher::Galaxy);
    let mut buttons = div().mt(px(4.)).flex().flex_wrap().gap(px(8.));
    for &user in choices {
        let svc = svc.clone();
        let selected = s.prefs.galaxy_user == Some(user);
        let kind = if selected { ButtonKind::Primary } else { ButtonKind::Glass };
        buttons = buttons.child(
            button_sm(SharedString::from(format!("galaxy-user-{user}")), kind, tr!("Account {id}", id = user))
                .when(!busy && !selected, |b| b.on_click(move |_, _, cx| svc.update(cx, |s, cx| s.select_galaxy_user(user, cx)))),
        );
    }
    if s.galaxy_error.is_some() {
        let svc = svc.clone();
        buttons = buttons.child(
            button_sm("galaxy-retry", ButtonKind::Glass, tr!("Try again")).on_click(move |_, _, cx| svc.update(cx, |s, cx| s.look(cx))),
        );
    }
    buttons
}

pub(super) fn rows(s: &LauncherImports, on: bool, rows: &mut Vec<Row>) {
    for &user in choices(s, on) {
        rows.push(
            Row::action(SharedString::from(format!("galaxy-user-{user}")), tr!("Account {id}", id = user))
                .enabled(!s.busy.contains(&Launcher::Galaxy) && s.prefs.galaxy_user != Some(user)),
        );
    }
    if let Some(message) = &s.galaxy_error {
        rows.push(Row::action("galaxy-retry", tr!("Try again")).desc(message.clone()));
    }
}
