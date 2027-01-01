//! The library shelf and its settings, shared by stores and store clients.
//! Steam has its own importer and opt-out, but uses the same controls.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::FocusTrapElement;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::store_libraries::Source;
use heronite_i18n::{tr, trn};

use super::methods::{self, Tone};
use super::shelf::games_card;
use crate::console::layers::HasLayer;
use crate::console::list::{Row, Value};
use crate::console::sheet::{Sheet, SheetEvent};
use crate::console::Layer;
use crate::icons::Icon;
use crate::services::downloads::Store;
use crate::services::steam_library::SteamLibrary;
use crate::services::store_libraries::{self, Libraries, State};
use crate::theme;
use crate::ui::controls::{action_button, button, card, panel_button, row, toggle_row, ButtonKind};
use crate::ui::dialog::{dialog, title_of, DialogProps};

#[derive(Clone)]
enum Library {
    Store(Source, Entity<Libraries>),
    Steam(Entity<SteamLibrary>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Closed,
    Settings,
    Confirm,
}

#[derive(Clone)]
pub(super) struct StoreReading {
    library: Library,
    step: Rc<Cell<Step>>,
    gear: FocusHandle,
    first: FocusHandle,
    trap: FocusHandle,
}

const SETTINGS: &str = "store-library-settings";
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
        let library = Library::Store(source, store_libraries::get(cx));
        Self::with_library(library, crate::env::value("HERONITE_DEBUG_STORE_REMOVE"), cx)
    }

    pub fn steam(service: Entity<SteamLibrary>, cx: &mut App) -> Self {
        Self::with_library(Library::Steam(service), crate::env::value("HERONITE_DEBUG_STEAM_REMOVE"), cx)
    }

    fn with_library(library: Library, debug: Option<String>, cx: &App) -> Self {
        let step = match debug.as_deref() {
            Some("busy") => Step::Settings,
            Some(value) if !value.is_empty() && value != "0" => Step::Confirm,
            _ => Step::Closed,
        };
        Self {
            library,
            step: Rc::new(Cell::new(step)),
            gear: cx.focus_handle().tab_stop(true),
            first: cx.focus_handle().tab_stop(true),
            trap: cx.focus_handle(),
        }
    }

    fn name(&self) -> &'static str {
        match self.library {
            Library::Steam(_) => "Steam",
            Library::Store(source, _) => source.name(),
        }
    }

    pub fn enabled(&self, cx: &App) -> bool {
        match &self.library {
            Library::Steam(s) => s.read(cx).enabled(),
            Library::Store(source, _) => store_libraries::enabled(*source, cx),
        }
    }

    fn set_enabled(&self, on: bool, cx: &mut App) {
        match &self.library {
            Library::Steam(s) => s.update(cx, |s, cx| s.set_enabled(on, cx)),
            Library::Store(source, service) => service.update(cx, |s, cx| s.set_enabled(*source, on, cx)),
        }
    }

    fn remove_games(&self, n: usize, cx: &mut App) {
        match &self.library {
            Library::Steam(s) => s.update(cx, |s, cx| s.remove_games(cx)),
            Library::Store(source, service) => service.update(cx, |s, cx| s.remove_games(*source, n, cx)),
        }
    }

    fn count(&self, cx: &App) -> usize {
        let source = match &self.library {
            Library::Steam(s) => return s.read(cx).removable,
            Library::Store(source, _) => *source,
        };
        match source {
            Source::Client(c) => crate::services::clients_started(cx).map_or(0, |s| s.read(cx).state(c).in_collection),
            Source::Xbox => crate::services::xbox_library_started(cx).map_or(0, |s| s.read(cx).in_collection),
            source => crate::services::downloads_started(cx).map_or(0, |s| {
                let d = s.read(cx);
                Store::from_runner(source.runner()).map_or_else(|| d.stats().owned, |store| d.store(store).owned)
            }),
        }
    }

    fn removing(&self, cx: &App) -> bool {
        match &self.library {
            Library::Steam(s) => s.read(cx).removing,
            Library::Store(source, service) => service.read(cx).state(*source).removing,
        }
    }

    fn busy(&self, cx: &App) -> bool {
        self.removing(cx)
            || match &self.library {
                Library::Store(source, s) => s.read(cx).state(*source).saving,
                Library::Steam(s) => s.read(cx).changing_source,
            }
    }

    fn can_remove(&self, cx: &App) -> bool {
        !self.busy(cx)
            && self.count(cx) > 0
            && match &self.library {
                Library::Steam(s) => !s.read(cx).syncing,
                Library::Store(source, _) => !store_libraries::reading(*source, cx),
            }
    }

    fn result(&self, cx: &App) -> Option<(String, Tone)> {
        match &self.library {
            Library::Steam(s) => super::steam::removal_result(s.read(cx)),
            Library::Store(source, service) => result_line(service.read(cx).state(*source)),
        }
    }

    fn label(&self) -> String {
        if matches!(self.library, Library::Steam(_)) {
            return tr!("Read my Steam library").into();
        }
        tr!("Read my {store} library", store = self.name())
    }

    fn description(&self, cx: &App) -> String {
        if !self.enabled(cx) {
            return tr!("Heronite won’t look for games in {store}. You can still add games yourself.", store = self.name());
        }
        if matches!(self.library, Library::Steam(_)) {
            return tr!("Heronite adds your Steam games to the Collection. Turn it off to add only the games you choose yourself.").into();
        }
        tr!("Automatically add games from {store}. Turning this off won’t remove games from your Collection.", store = self.name())
    }

    fn remove_label(&self) -> String {
        if matches!(self.library, Library::Steam(_)) {
            return tr!("Remove Steam games").into();
        }
        tr!("Remove games imported from {store}", store = self.name())
    }

    fn message(&self, n: usize, cx: &App) -> String {
        if matches!(self.library, Library::Steam(_)) {
            return super::steam::remove_message(n, self.enabled(cx));
        }
        let mut lines = vec![
            trn!(
                n,
                "Remove {n} game from Collection? This does not uninstall it. Playtime, status, and Collection images for it are deleted.",
                "Remove {n} games from Collection? This does not uninstall them. Playtime, status, and Collection images for them are deleted."
            ),
            tr!("Games you added yourself and games from other stores stay.").to_string(),
        ];
        if self.enabled(cx) {
            lines.push(tr!("Reading your {store} library will turn off so these games won’t come back.", store = self.name()));
        }
        lines.join(" ")
    }

    /// The settings stay reachable before sign-in and before installing a client.
    pub fn inactive<V: 'static>(&self, status: &'static str, cx: &mut Context<V>) -> Div {
        let line = if self.enabled(cx) { status.to_string() } else { tr!("Reading your {store} library is off", store = self.name()) };
        self.card(line, div(), None, None, cx)
    }

    pub fn card<V: 'static>(
        &self,
        line: String,
        actions: impl IntoElement,
        covers: Option<Div>,
        rows: impl IntoIterator<Item = AnyElement>,
        cx: &mut Context<V>,
    ) -> Div {
        let reading = self.clone();
        let gear = panel_button(SETTINGS, Icon::Settings, 17.)
            .role(Role::Button)
            .aria_label(tr!("Library settings"))
            .tooltip(crate::ui::tooltip(tr!("Library settings")))
            .track_focus(&self.gear)
            .focus_visible(|s| s.bg(theme::accent_tint()).border_1().border_color(theme::accent()))
            .on_click(cx.listener(move |_, _, window, cx| {
                reading.show(Step::Settings, window, cx);
                cx.notify();
            }));
        games_card(tr!("Your library"), line, actions, Some(gear), covers, rows)
    }

    pub fn is_open(&self) -> bool {
        self.step.get() != Step::Closed
    }

    fn show(&self, step: Step, window: &mut Window, cx: &mut App) {
        self.step.set(step);
        window.focus(if step == Step::Closed { &self.gear } else { &self.first }, cx);
    }

    pub fn back(&self, window: &mut Window, cx: &mut App) -> bool {
        let step = match self.step.get() {
            Step::Closed => return false,
            Step::Settings => Step::Closed,
            Step::Confirm => Step::Settings,
        };
        self.show(step, window, cx);
        true
    }

    pub fn dialog<V: 'static>(&self, cx: &mut Context<V>) -> Option<AnyElement> {
        if !self.is_open() {
            return None;
        }
        let page = cx.entity().downgrade();
        let reading = self.clone();
        let close = move |window: &mut Window, cx: &mut App| {
            reading.show(Step::Closed, window, cx);
            page.update(cx, |_, cx| cx.notify()).ok();
        };
        let n = self.count(cx);
        let can_remove = self.can_remove(cx);
        if self.step.get() == Step::Confirm && n > 0 {
            let reading = self.clone();
            let cancel = button("store-remove-no", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(move |_, _, window, cx| {
                reading.show(Step::Settings, window, cx);
                cx.notify();
            }));
            let reading = self.clone();
            let remove = action_button(
                "store-remove-yes",
                ButtonKind::Danger,
                trn!(n, "Remove {n} game", "Remove {n} games"),
                can_remove,
                cx.listener(move |_, _, window, cx| {
                    reading.show(Step::Settings, window, cx);
                    reading.remove_games(n, cx);
                    cx.notify();
                }),
            );
            let footer = div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(10.))
                .child(cancel.track_focus(&self.first).focus_visible(|s| s.bg(theme::accent_tint())))
                .child(remove.when(can_remove, |b| b.tab_index(0).focus_visible(|s| s.border_1().border_color(theme::text_primary()))))
                .focus_trap("store-confirm-focus", &self.trap);
            let body = div().text_size(px(14.)).line_height(px(21.)).child(self.message(n, cx));
            return Some(dialog(
                DialogProps::new("store-remove-confirm", Icon::DeleteOutline, self.remove_label(), 620.),
                body.into_any_element(),
                Some(footer.into_any_element()),
                close,
            ));
        }
        let busy = self.busy(cx);
        let on = self.enabled(cx);
        let reading = self.clone();
        let toggle = toggle_row(TOGGLE, self.label(), Some(&self.description(cx)), on)
            .mx(px(-10.))
            .px(px(10.))
            .my(px(3.))
            .py(px(9.))
            .rounded(px(theme::r_item()))
            .track_focus(&self.first)
            .focus_visible(|s| s.bg(theme::accent_tint()))
            .role(Role::Switch)
            .aria_label(self.label())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .when(busy, |d| d.opacity(0.5).cursor_default())
            .when(!busy, |d| d.on_click(cx.listener(move |_, _, _, cx| reading.set_enabled(!on, cx))));
        let mut rows = vec![toggle.into_any_element()];
        if n > 0 || self.removing(cx) {
            let reading = self.clone();
            let remove = action_button(
                REMOVE,
                ButtonKind::Glass,
                if self.removing(cx) { tr!("Removing…") } else { tr!("Remove…") },
                can_remove,
                cx.listener(move |_, _, window, cx| {
                    reading.show(Step::Confirm, window, cx);
                    cx.notify();
                }),
            );
            let what = match self.library {
                Library::Steam(_) => tr!("Take them out of the Collection. Nothing is uninstalled and Steam is not touched."),
                Library::Store(..) => tr!("Take them out of your Collection. Nothing is uninstalled."),
            };
            rows.push(
                row(
                    self.remove_label(),
                    Some(what),
                    remove.when(can_remove, |b| b.tab_index(0).focus_visible(|s| s.border_1().border_color(theme::accent()))),
                )
                .into_any_element(),
            );
        }
        if let Some((text, tone)) = self.result(cx) {
            rows.push(div().py(px(12.)).child(methods::notice(text, tone)).into_any_element());
        }
        let title = title_of(tr!("Library settings"), self.name());
        Some(dialog(
            DialogProps::new("library-settings-dialog", Icon::Settings, title, 620.),
            card(rows).focus_trap("store-settings-focus", &self.trap).into_any_element(),
            None,
            close,
        ))
    }

    pub fn console_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = vec![
            Row::header(tr!("Your library")),
            Row::action(SETTINGS, tr!("Library settings")).action_icon(Icon::Settings).desc(format!(
                "{} · {}",
                self.label(),
                if self.enabled(cx) { tr!("On") } else { tr!("Off") }
            )),
        ];
        if let Some((text, _)) = self.result(cx) {
            rows.push(Row::info("store-reading-result", text, ""));
        }
        rows
    }

    pub fn console_activate<V: HasLayer + 'static>(&self, id: &str, layer: &mut Layer, cx: &mut Context<V>) -> bool {
        if id != SETTINGS {
            return false;
        }
        let on = self.enabled(cx);
        let mut rows =
            vec![Row::toggle(TOGGLE, self.label(), on).enabled(!self.busy(cx)), Row::action("save", tr!("Save")).enabled(!self.busy(cx))];
        if self.count(cx) > 0 || self.removing(cx) {
            let label = if self.removing(cx) { tr!("Removing…").to_string() } else { self.remove_label() };
            rows.push(Row::action(REMOVE, label).icon(Icon::FaTrash).danger().enabled(self.can_remove(cx)));
        }
        let description = self.description(cx);
        let sheet = cx.new(|_| Sheet::new(title_of(tr!("Library settings"), self.name()), Some(description), rows));
        let reading = self.clone();
        let sub = cx.subscribe(&sheet, move |this, sheet, ev: &SheetEvent, cx| {
            let SheetEvent::Activate(id) = ev;
            this.layer_mut().close();
            if id.as_ref() == REMOVE {
                reading.console_confirm(this.layer_mut(), cx);
            } else if let Some(&Value::Toggle(value)) = sheet.read(cx).value(TOGGLE) {
                if value != on {
                    reading.set_enabled(value, cx);
                }
            }
            cx.notify();
        });
        layer.open(&sheet, sub);
        true
    }

    pub fn console_confirm<V: HasLayer + 'static>(&self, layer: &mut Layer, cx: &mut Context<V>) {
        let n = self.count(cx);
        let rows = vec![Row::action("no", tr!("Cancel")), Row::action("yes", trn!(n, "Remove {n} game", "Remove {n} games")).danger()];
        let message = self.message(n, cx);
        let sheet = cx.new(|_| Sheet::new(self.remove_label(), Some(message), rows));
        let reading = self.clone();
        let sub = cx.subscribe(&sheet, move |this, _, ev: &SheetEvent, cx| {
            let SheetEvent::Activate(id) = ev;
            this.layer_mut().close();
            if id.as_ref() == "yes" && reading.can_remove(cx) {
                // A background refresh may have added games since the sheet opened.
                if reading.count(cx) > n {
                    reading.console_confirm(this.layer_mut(), cx);
                } else {
                    reading.remove_games(n, cx);
                }
            }
            cx.notify();
        });
        layer.open(&sheet, sub);
    }
}
