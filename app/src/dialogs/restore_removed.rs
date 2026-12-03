//! "Removed games" (Settings → Library): the games of a store or launcher
//! the user took out of the Collection, each with "Restore" to bring it back
//! (`heronite_data::removed_games`). A launcher's, store client's or the Xbox
//! app's game comes back with its source's sync, started at once; a Steam
//! game's entry is written again (`heronite_steam::library::restore`).

use std::collections::BTreeSet;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::removed_games::{self, Origin, RemovedGame};
use heronite_data::DataPaths;
use heronite_i18n::tr;

use super::DialogEvent;
use crate::theme;
use crate::ui::controls::{action_button, button, row, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{meta_text, paragraph};

pub struct RestoreRemovedDialog {
    paths: DataPaths,
    /// `None` while the list is read.
    games: Option<Vec<RemovedGame>>,
    /// App names being restored now.
    restoring: BTreeSet<String>,
    /// What the last restore did (`true`: it failed).
    notice: Option<(SharedString, bool)>,
    console_list: crate::console::list::ListNav,
}

impl EventEmitter<DialogEvent> for RestoreRemovedDialog {}

pub fn title() -> &'static str {
    tr!("Removed games")
}

/// What the list shows for `game`: its title, else its app name.
fn shown_title(game: &RemovedGame) -> &str {
    game.title.as_deref().unwrap_or(&game.app_name)
}

/// The list, with the titles of games taken out before they were kept
/// looked up in their launcher or store client. Blocking: small files.
fn load(paths: &DataPaths) -> Vec<RemovedGame> {
    let mut games = removed_games::list(paths);
    let untitled = |g: &RemovedGame| g.title.is_none();
    if games.iter().any(|g| untitled(g) && matches!(g.origin, Origin::Launcher(_))) {
        let home = heronite_platform::dirs::home().unwrap_or_default();
        for found in heronite_import::detect(&home, paths) {
            let mut titles: Vec<(String, String)> =
                found.games.iter().map(|g| (heronite_import::collection::app_name(found.launcher, &g.id), g.title.clone())).collect();
            if let Some(heroic) = &found.heroic {
                titles.extend(
                    heroic
                        .sideload
                        .iter()
                        .filter_map(|g| Some((g.get("app_name")?.as_str()?.to_string(), g.get("title")?.as_str()?.to_string()))),
                );
            }
            fill(&mut games, &Origin::Launcher(found.launcher), &titles);
        }
    }
    for client in heronite_data::clients::Client::ALL {
        if games.iter().any(|g| untitled(g) && g.origin == Origin::Client(client)) {
            let home = crate::env::home().unwrap_or_else(|| "/".into());
            let status = heronite_clients::status(paths, client, &home);
            let titles: Vec<(String, String)> =
                status.games.iter().map(|g| (heronite_clients::collection::app_name(client, &g.id), g.title.clone())).collect();
            fill(&mut games, &Origin::Client(client), &titles);
        }
    }
    games.sort_by_cached_key(|g| (g.title.is_none(), shown_title(g).to_lowercase()));
    games
}

/// Gives the untitled games of `origin` their title from `titles` (app
/// name, title).
fn fill(games: &mut [RemovedGame], origin: &Origin, titles: &[(String, String)]) {
    for g in games.iter_mut().filter(|g| g.title.is_none() && &g.origin == origin) {
        g.title = titles.iter().find(|(app, t)| *app == g.app_name && !t.trim().is_empty()).map(|(_, t)| t.trim().to_string());
    }
}

/// Lets `game` back in. Blocking.
fn restore_blocking(paths: &DataPaths, game: &RemovedGame) -> anyhow::Result<()> {
    if let Origin::Steam(app_id) = &game.origin {
        // The `steam` command the library import gives its entries.
        let bin = heronite_launch::steam::find_steam_binary(&heronite_launch::SystemProbe);
        heronite_steam::library::restore(paths, app_id, shown_title(game), bin.as_deref())?;
    }
    removed_games::release(paths, game)
}

impl RestoreRemovedDialog {
    pub fn new(paths: DataPaths, cx: &mut Context<Self>) -> Self {
        let read = paths.clone();
        cx.spawn(async move |this, cx| {
            let games = cx.background_spawn(async move { load(&read) }).await;
            this.update(cx, |this, cx| {
                this.games = Some(games);
                // Debug: `HERONITE_DEBUG_RESTORE=<app name>` restores that game
                // once the list is read, as its button would (data copy only).
                if let Some(app) = crate::env::value("HERONITE_DEBUG_RESTORE") {
                    this.restore(&app, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self { paths, games: None, restoring: BTreeSet::new(), notice: None, console_list: Default::default() }
    }

    fn restore(&mut self, app_name: &str, cx: &mut Context<Self>) {
        let Some(game) = self.games.as_ref().and_then(|l| l.iter().find(|g| g.app_name == app_name)).cloned() else { return };
        if !self.restoring.insert(game.app_name.clone()) {
            return;
        }
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = {
                let game = game.clone();
                cx.background_spawn(async move { restore_blocking(&paths, &game) }).await
            };
            this.update(cx, |this, cx| {
                this.restoring.remove(&game.app_name);
                let name = shown_title(&game).to_string();
                match res {
                    Ok(()) => {
                        if let Some(list) = this.games.as_mut() {
                            list.retain(|g| g.app_name != game.app_name);
                        }
                        bring_back(&game, cx);
                        this.notice = Some((tr!("Restored {title}.", title = name).into(), false));
                        cx.emit(DialogEvent::Changed);
                    }
                    Err(e) => {
                        let error = format!("{e:#}");
                        this.notice = Some((tr!("Could not restore {title}: {error}", title = name, error).into(), true));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn message(&self) -> String {
        match &self.games {
            None => tr!("Loading\u{2026}").to_string(),
            Some(list) if list.is_empty() => tr!("No removed games. Games of a store or launcher you remove from the Collection show here.").to_string(),
            Some(_) => tr!("Games of a store or launcher you removed from the Collection. A restored game comes back from its store; its status and Collection images start over.").to_string(),
        }
    }
}

/// Tells the game's source it may bring the game in again, now.
fn bring_back(game: &RemovedGame, cx: &mut App) {
    match game.origin {
        Origin::Launcher(launcher) => {
            let svc = crate::services::launcher_imports(cx);
            svc.update(cx, |s, cx| s.restore(launcher, &game.app_name, cx));
        }
        Origin::Client(client) => {
            let svc = crate::services::clients(cx);
            svc.update(cx, |s, cx| s.restored(client, &game.app_name, cx));
        }
        Origin::Xbox => {
            let svc = crate::services::xbox_library(cx);
            svc.update(cx, |s, cx| s.restored(cx));
        }
        Origin::Steam(_) => {}
    }
}

impl Render for RestoreRemovedDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            let rows = self.console_rows();
            let message = self.message();
            let error = self.notice.as_ref().filter(|(_, e)| *e).map(|(t, _)| t.clone());
            return crate::console::list::simple_dialog(&mut self.console_list, "console-restore-removed", title(), &message, error, &rows);
        }
        let games = self.games.clone().unwrap_or_default();
        let list = div().id("restore-removed-list").flex().flex_col().max_h(px(360.)).overflow_y_scroll().children(
            games.iter().enumerate().map(|(i, g)| {
                let busy = self.restoring.contains(&g.app_name);
                let app = g.app_name.clone();
                let label = if busy { tr!("Restoring\u{2026}") } else { tr!("Restore") };
                let weak = cx.entity().downgrade();
                let separator = (i > 0).then(|| div().h(px(1.)).w_full().bg(theme::row_separator()));
                div().flex().flex_col().children(separator).child(row(
                    shown_title(g).to_string(),
                    Some(g.origin.name()),
                    action_button(SharedString::from(format!("restore-removed-{i}")), ButtonKind::Glass, label, !busy, move |_, _, cx| {
                        weak.update(cx, |this, cx| this.restore(&app, cx)).ok();
                    }),
                ))
            }),
        );
        let body =
            div().flex().flex_col().gap(px(12.)).child(paragraph(self.message())).when(!games.is_empty(), |d| d.child(list)).children(
                self.notice.clone().map(|(text, error)| {
                    let color = if error { theme::danger_text() } else { theme::text_dim() };
                    meta_text(text).text_color(color)
                }),
            );
        let footer = button("restore-removed-close", ButtonKind::Primary, tr!("Close"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close)))
            .into_any_element();
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps { id: "restore-removed".into(), title: title().into(), width: 560., height: None },
            body.into_any_element(),
            Some(footer),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
        .into_any_element()
    }
}

impl RestoreRemovedDialog {
    fn console_rows(&self) -> Vec<crate::console::list::Row> {
        use crate::console::list::Row;
        let mut rows: Vec<Row> = self
            .games
            .iter()
            .flatten()
            .map(|g| {
                Row::action(SharedString::from(format!("g:{}", g.app_name)), shown_title(g).to_string())
                    .desc(g.origin.name())
                    .enabled(!self.restoring.contains(&g.app_name))
            })
            .collect();
        if let Some((text, false)) = &self.notice {
            rows.push(Row::info("notice", text.clone(), ""));
        }
        rows.push(Row::action("close", tr!("Close")));
        rows
    }
}

impl crate::console::PadTarget for RestoreRemovedDialog {
    fn on_pad(&mut self, pad: crate::console::Pad, _: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::console::list::Outcome;
        let rows = self.console_rows();
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => match id.strip_prefix("g:") {
                Some(app) => self.restore(app, cx),
                None if id.as_ref() == "close" => cx.emit(DialogEvent::Close),
                None => {}
            },
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<crate::console::Hint> {
        use crate::console::{hint, Btn};
        vec![hint(Btn::A, tr!("Restore")), hint(Btn::B, tr!("Close"))]
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the gpui prelude's `test` would take `#[test]`'s place.
    use super::{fill, shown_title, Origin, RemovedGame};

    #[test]
    fn fills_only_the_untitled_games_of_the_source() {
        let mut games = vec![
            RemovedGame { app_name: "lutris_1".into(), title: None, origin: Origin::Launcher(heronite_data::launchers::Launcher::Lutris) },
            RemovedGame {
                app_name: "lutris_2".into(),
                title: Some("Kept".into()),
                origin: Origin::Launcher(heronite_data::launchers::Launcher::Lutris),
            },
            RemovedGame { app_name: "lutris_3".into(), title: None, origin: Origin::Launcher(heronite_data::launchers::Launcher::Bottles) },
        ];
        let titles = [("lutris_1".to_string(), "Hades".to_string()), ("lutris_2".to_string(), "Other".to_string())];
        fill(&mut games, &Origin::Launcher(heronite_data::launchers::Launcher::Lutris), &titles);
        let shown: Vec<&str> = games.iter().map(shown_title).collect();
        assert_eq!(shown, ["Hades", "Kept", "lutris_3"]);
    }
}
