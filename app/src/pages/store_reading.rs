//! Library controls shared by the account stores, store clients and Xbox.
//! Like Steam, turning reading off keeps the games. Removal is a separate,
//! confirmed action that also turns reading off.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::store_libraries::Source;
use heronite_i18n::{tr, trn};

use super::methods::{self, Tone};
use crate::console::layers::{open_sheet, HasLayer};
use crate::console::list::Row;
use crate::console::Layer;
use crate::icons::Icon;
use crate::services::downloads::Store;
use crate::services::store_libraries::{self, Libraries, State};
use crate::ui::controls::{action_button, button, caption, card, row, toggle_row, ButtonKind};

pub(super) struct StoreReading {
    source: Source,
    service: Entity<Libraries>,
    confirm: Rc<Cell<bool>>,
}

const TOGGLE: &str = "store-reading";
const REMOVE: &str = "store-remove";

pub(crate) fn disabled_reason(source: Source, cx: &App) -> Option<String> {
    (!store_libraries::enabled(source, cx)).then(|| tr!("Reading your {store} library is off", store = source.name()))
}

fn result_line(state: &State) -> Option<(String, Tone)> {
    let result = match state.result.as_ref()? {
        Err(e) => return Some((e.clone(), Tone::Warning)),
        Ok(result) => result,
    };
    let mut text = trn!(result.removed, "{n} game removed from Collection", "{n} games removed from Collection");
    if result.running > 0 {
        text.push_str(". ");
        text.push_str(tr!("Close running games and finish downloads before removing the rest."));
    }
    Some((text, if result.running == 0 { Tone::Good } else { Tone::Warning }))
}

impl StoreReading {
    pub fn new(source: Source, cx: &mut App) -> Self {
        let service = store_libraries::get(cx);
        let confirm = Rc::new(Cell::new(crate::env::flag("HERONITE_DEBUG_STORE_REMOVE")));
        Self { source, service, confirm }
    }

    pub fn enabled(&self, cx: &App) -> bool {
        store_libraries::enabled(self.source, cx)
    }

    fn count(&self, cx: &App) -> usize {
        match self.source {
            Source::Client(c) => crate::services::clients_started(cx).map_or(0, |s| s.read(cx).state(c).in_collection),
            Source::Xbox => crate::services::xbox_library_started(cx).map_or(0, |s| s.read(cx).in_collection),
            source => crate::services::downloads_started(cx).map_or(0, |s| {
                let d = s.read(cx);
                Store::from_runner(source.runner()).map_or_else(|| d.stats().owned, |store| d.store(store).owned)
            }),
        }
    }

    fn label(&self) -> String {
        tr!("Read my {store} library", store = self.source.name())
    }

    fn description(&self, cx: &App) -> String {
        if self.enabled(cx) {
            tr!(
                "Automatically add games from {store}. Turning this off won’t remove games from your Collection.",
                store = self.source.name()
            )
        } else {
            tr!("Heronite won’t look for games in {store}. You can still add games yourself.", store = self.source.name())
        }
    }

    fn remove_label(&self) -> String {
        tr!("Remove games imported from {store}", store = self.source.name())
    }

    fn message(&self, n: usize, cx: &App) -> String {
        let mut lines = vec![
            trn!(
                n,
                "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.",
                "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."
            ),
            tr!("Games you added yourself and games from other stores stay.").to_string(),
        ];
        if self.enabled(cx) {
            lines.push(tr!("Reading your {store} library will turn off so these games won’t come back.", store = self.source.name()));
        }
        lines.join(" ")
    }

    pub fn card<V: 'static>(&self, cx: &mut Context<V>) -> Div {
        let source = self.source;
        let state = self.service.read(cx).state(source);
        let n = self.count(cx);
        let on = self.enabled(cx);
        let busy = state.saving || state.removing;
        let can_remove = !busy && !store_libraries::reading(source, cx);
        let confirm = self.confirm.clone();
        let service = self.service.clone();
        let toggle = toggle_row(TOGGLE, self.label(), Some(&self.description(cx)), on)
            .when(busy, |d| d.opacity(0.5).cursor_default())
            .when(!busy, |d| {
                d.on_click(cx.listener(move |_, _, _, cx| {
                    confirm.set(false);
                    service.update(cx, |s, cx| s.set_enabled(source, !on, cx));
                }))
            });
        let mut rows = vec![toggle.into_any_element()];
        if n > 0 && can_remove && self.confirm.get() {
            let confirm = self.confirm.clone();
            let cancel = button("store-remove-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(move |_, _, _, cx| {
                confirm.set(false);
                cx.notify();
            }));
            let confirm = self.confirm.clone();
            let service = self.service.clone();
            let remove = button("store-remove-yes", ButtonKind::Danger, trn!(n, "Remove {n} game", "Remove {n} games")).on_click(
                cx.listener(move |_, _, _, cx| {
                    confirm.set(false);
                    service.update(cx, |s, cx| s.remove_games(source, n, cx));
                    cx.notify();
                }),
            );
            rows.push(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .py(px(12.))
                    .child(div().w_full().text_size(px(13.)).line_height(px(19.)).child(self.message(n, cx)))
                    .child(div().flex_1())
                    .child(cancel)
                    .child(remove)
                    .into_any_element(),
            );
        } else if n > 0 || state.removing {
            let confirm = self.confirm.clone();
            let remove = action_button(
                REMOVE,
                ButtonKind::Glass,
                if state.removing { tr!("Removing…") } else { tr!("Remove…") },
                can_remove,
                cx.listener(move |_, _, _, cx| {
                    confirm.set(true);
                    cx.notify();
                }),
            );
            rows.push(
                row(self.remove_label(), Some(tr!("Take them out of your Collection. Nothing is uninstalled.")), remove).into_any_element(),
            );
        }
        if let Some((text, tone)) = result_line(state) {
            rows.push(div().py(px(12.)).child(methods::notice(text, tone)).into_any_element());
        }
        div().child(caption(tr!("Your library"))).child(card(rows))
    }

    pub fn console_rows(&self, cx: &App) -> Vec<Row> {
        let state = self.service.read(cx).state(self.source);
        let busy = state.saving || state.removing;
        let mut rows = vec![
            Row::header(tr!("Your library")),
            Row::toggle(TOGGLE, self.label(), self.enabled(cx)).desc(self.description(cx)).enabled(!busy),
        ];
        if self.count(cx) > 0 || state.removing {
            let label = if state.removing { tr!("Removing…").to_string() } else { self.remove_label() };
            rows.push(Row::action(REMOVE, label).icon(Icon::FaTrash).danger().enabled(!busy && !store_libraries::reading(self.source, cx)));
        }
        if let Some((text, _)) = result_line(state) {
            rows.push(Row::info("store-reading-result", text, ""));
        }
        rows
    }

    pub fn console_activate<V: HasLayer + 'static>(&self, id: &str, layer: &mut Layer, window: &mut Window, cx: &mut Context<V>) -> bool {
        let source = self.source;
        match id {
            TOGGLE => {
                self.confirm.set(false);
                let on = !self.enabled(cx);
                self.service.update(cx, |s, cx| s.set_enabled(source, on, cx));
            }
            REMOVE => {
                let n = self.count(cx);
                let service = self.service.clone();
                let rows =
                    vec![Row::action("no", tr!("Cancel")), Row::action("yes", trn!(n, "Remove {n} game", "Remove {n} games")).danger()];
                open_sheet(layer, self.remove_label(), Some(self.message(n, cx)), rows, window, cx, move |_, id, _, cx| {
                    if id == "yes" {
                        service.update(cx, |s, cx| s.remove_games(source, n, cx));
                    }
                });
            }
            _ => return false,
        }
        true
    }
}
