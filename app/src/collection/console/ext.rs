//! What extensions add to the console shell: their menu entries, the
//! extensions screen, the rows of a game's page (`game_menu` actions and
//! console widgets) and the surface a shelf offers.

use gpui_kit::prelude::*;
use heronite_data::CollectionGame;
use heronite_ext::manifest::WidgetTarget;
use heronite_i18n::tr;
use serde_json::json;

use super::super::CollectionView;
use crate::console::ext_settings::ExtensionsConsole;
use crate::console::ext_surface::{ExtMenuEntry, ExtSurfaceView, ExtTarget};
use crate::console::list::Row;
use crate::icons::Icon;
use crate::services::extensions::{extensions_started, theme_data};
use crate::ui::hui::slots::widget_slots;
use crate::ui::hui::widgets::widget_props;
use crate::ui::hui::{cached_manifests, contribution_slot, eval_ext_when, ext_icon, Contribution, ExtWhenGame};

/// The game row of a contributed `game_menu` item and what it runs.
pub(super) struct ExtGameRow {
    pub row: Row,
    pub ext_id: String,
    pub command: String,
}

/// The id prefix of a game row that opens an extension's widget.
const WIDGET_ROW: &str = "wgt:";

impl CollectionView {
    /// ☰ → Extensions: their commands, pages and settings.
    pub(crate) fn open_console_extensions(&mut self, cx: &mut Context<Self>) {
        let view = cx.new(ExtensionsConsole::new);
        self.open_dialog(view, cx);
    }

    /// A menu entry an extension contributes: its command runs, its page opens.
    pub(super) fn run_ext_menu_entry(&mut self, entry: ExtMenuEntry, cx: &mut Context<Self>) {
        match entry.target {
            ExtTarget::Command(command) => self.invoke_ext_command(entry.ext_id, command, json!({}), cx),
            ExtTarget::Surface(surface) => self.open_ext_surface_by_name(&entry.ext_id, &surface, json!({}), cx),
        }
    }

    /// Opens the surface `surface` of `ext_id`; its first frame shows it
    /// (`ExtAppAction::OpenSurface`).
    pub(super) fn open_ext_surface_by_name(&mut self, ext_id: &str, surface: &str, props: serde_json::Value, cx: &mut Context<Self>) {
        let Some(svc) = extensions_started(cx) else { return };
        if let Err(err) = svc.update(cx, |s, cx| s.open_surface(ext_id, surface, props, cx)) {
            self.show_toast(err, true, cx);
        }
    }

    /// The rows the extensions put in the page of `g`: the items of the game
    /// menu (a group for one with sub-items, a switch for one that is checked)
    /// and the console widgets, hidden ones left out.
    pub(super) fn console_ext_game_rows(&self, g: &CollectionGame, playing: bool) -> Vec<ExtGameRow> {
        let manifests = cached_manifests();
        if manifests.is_empty() {
            return Vec::new();
        }
        let data = theme_data(Some(&g.key));
        let state = ExtWhenGame { selected: true, installed: g.installed, playing, favourite: g.favourite };
        let shown = |when: &Option<String>, ext_id: &str| when.as_deref().is_none_or(|e| eval_ext_when(e, ext_id, data.as_deref(), state));
        let mut candidates = Vec::new();
        for m in &manifests {
            for item in m.contributes.game_menu.iter().filter(|i| shown(&i.when, &m.id)) {
                candidates.push((contribution_slot(Contribution::GameMenu, &m.id, &item.id).1, (m.id.clone(), item.clone())));
            }
        }
        let mut out = Vec::new();
        for (_, (ext_id, item)) in self.ext_slot_filter_and_order(contribution_slot(Contribution::GameMenu, "", "").0, candidates) {
            let ic = item.icon.as_deref().map_or(Icon::Extension, ext_icon);
            let row_id = format!("ext:{ext_id}:{}", item.id);
            let checked = |when: &Option<String>| when.as_deref().is_some_and(|e| eval_ext_when(e, &ext_id, data.as_deref(), state));
            let leaf = |id: String, label: &str, ic: Icon, when: &Option<String>| match when {
                Some(_) => Row::toggle(id, label.to_owned(), checked(when)).icon(ic),
                None => Row::action(id, label.to_owned()).icon(ic),
            };
            let subs: Vec<_> = item.items.iter().filter(|s| s.command.is_some() && shown(&s.when, &ext_id)).collect();
            if !item.items.is_empty() {
                if subs.is_empty() {
                    continue;
                }
                out.push(ExtGameRow {
                    row: Row::group(row_id.clone(), item.label.clone()).icon(ic),
                    ext_id: ext_id.clone(),
                    command: String::new(),
                });
                for sub in subs {
                    let sub_ic = sub.icon.as_deref().map_or(ic, ext_icon);
                    let row = leaf(format!("{row_id}:{}", sub.id), &sub.label, sub_ic, &sub.checked).child_of(row_id.clone());
                    out.push(ExtGameRow { row, ext_id: ext_id.clone(), command: sub.command.clone().unwrap_or_default() });
                }
            } else if let Some(command) = item.command.clone() {
                out.push(ExtGameRow { row: leaf(row_id, &item.label, ic, &item.checked), ext_id: ext_id.clone(), command });
            }
        }
        out
    }

    /// The rows that open the console widgets of the extensions.
    pub(super) fn console_widget_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for m in cached_manifests() {
            for w in m.contributes.widgets.iter().filter(|w| w.targets.contains(&WidgetTarget::Console) && w.surface.is_some()) {
                let hidden = widget_slots(&m.id, &w.id, &[WidgetTarget::Console])
                    .iter()
                    .any(|(slot, key)| self.ui.ext_slots.get(*slot).is_some_and(|p| p.hidden.contains(key)));
                if hidden {
                    continue;
                }
                let label = w.label.clone().unwrap_or_else(|| m.name.clone());
                rows.push(Row::action(format!("{WIDGET_ROW}{}:{}", m.id, w.id), label).icon(Icon::Extension).desc(m.name.clone()));
            }
        }
        rows
    }

    /// Runs what the extension row `id` of `g`'s page does.
    pub(super) fn run_ext_game_row(&mut self, g: &CollectionGame, id: &str, cx: &mut Context<Self>) {
        if let Some(rest) = id.strip_prefix(WIDGET_ROW) {
            if let Some((ext_id, widget_id)) = rest.split_once(':') {
                self.open_console_widget(ext_id, widget_id, &g.key, cx);
            }
            return;
        }
        let playing = self.playing.contains_key(&g.app_name);
        if let Some(entry) = self.console_ext_game_rows(g, playing).into_iter().find(|e| e.row.id.as_ref() == id) {
            // A group only opens (the list does it).
            if !entry.command.is_empty() {
                self.invoke_ext_command(entry.ext_id, entry.command, json!({ "gameKey": g.key }), cx);
            }
        }
    }

    /// Opens the surface of a console widget for the game `game_key`, over
    /// the page: it takes the controller until B.
    fn open_console_widget(&mut self, ext_id: &str, widget_id: &str, game_key: &str, cx: &mut Context<Self>) {
        let Some(svc) = extensions_started(cx) else { return };
        let surface = cached_manifests()
            .iter()
            .find(|m| m.id == ext_id)
            .and_then(|m| m.contributes.widgets.iter().find(|w| w.id == widget_id))
            .and_then(|w| w.surface.clone());
        let Some(surface) = surface else { return };
        let props = widget_props(WidgetTarget::Console, Some(game_key));
        match svc.update(cx, |s, cx| s.open_surface(ext_id, &surface, props, cx)) {
            // A widget's frame is not opened as a dialog by the Collection (it is inline on the desktop).
            Ok(id) => {
                let view = cx.new(|cx| ExtSurfaceView::new(id, cx));
                self.open_dialog(view, cx);
            }
            Err(err) => self.show_toast(tr!("{name}: {err}", name = crate::ui::hui::ext_display_name(ext_id), err = err), true, cx),
        }
    }
}
