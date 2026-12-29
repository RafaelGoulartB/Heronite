use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_kit::*;

use super::focus::{TitleAction, TitleMenu};
use super::vm::{custom_row_key, DetailField};
use super::CollectionView;
use crate::dialogs::custom_fields::OfGame;
use crate::dialogs::detail_rows::DetailRowsDialog;
use crate::dialogs::edit_description::EditDescriptionDialog;

impl CollectionView {
    pub(super) fn sync_section_titles(&mut self, cx: &mut App) {
        let titles = self.facts.titles;
        if titles == Default::default() {
            return;
        }
        // Shortcuts can leave the page without a pointer event. A store lookup
        // can also remove the Achievements section when it returns no list.
        let visible = self.list_free() && (!self.ui.mode.uses_drawer() || self.drawer_open());
        if !visible
            || (titles.open == Some(TitleMenu::Achievements) && !self.selected.as_deref().is_some_and(|key| self.has_achievements(key, cx)))
        {
            self.facts.titles = Default::default();
        }
    }

    pub(super) fn on_title_action(&mut self, action: TitleAction, window: &mut Window, cx: &mut Context<Self>) {
        let titles = self.facts.titles;
        self.facts.titles = match action {
            TitleAction::Hovered(menu, on) => titles.hovered(menu, on),
            TitleAction::Toggle(menu) => {
                let mut t = titles;
                t.open = if titles.open == Some(menu) { None } else { Some(menu) };
                t
            }
            TitleAction::Close => {
                let mut t = titles;
                t.open = None;
                t
            }
            TitleAction::EditDescription => {
                self.open_edit_description(window, cx);
                titles
            }
            TitleAction::EditDetails => {
                self.open_detail_rows(cx);
                titles
            }
            TitleAction::CustomFields => {
                let game = self.focus.as_ref().map(|vm| OfGame { key: vm.key.clone(), title: vm.title.clone() });
                self.open_custom_fields(game, window, cx);
                titles
            }
        };
        if self.facts.titles != titles {
            cx.notify();
        }
    }

    fn open_edit_description(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(vm) = self.focus.clone() else { return };
        let Some(game) = self.lib.as_ref().and_then(|l| l.get(&vm.key)).cloned() else { return };
        // What was fetched or written, else what the page shows of the store's own.
        let own = game.metadata.as_ref().and_then(|m| m.editable_description()).filter(|d| !d.trim().is_empty());
        let shown = || match &vm.overview_html {
            Some(blocks) => heronite_data::rich_text::to_text(blocks),
            None => vm.overview.clone().unwrap_or_default().to_string(),
        };
        let text = own.unwrap_or_else(shown);
        let view = cx.new(|cx| EditDescriptionDialog::new(game, text, window, cx));
        self.open_dialog(view, cx);
    }

    fn open_detail_rows(&mut self, cx: &mut Context<Self>) {
        let own = self.lib.as_ref().map(|l| l.custom_fields.fields.as_slice()).unwrap_or_default();
        let mut rows: Vec<(SharedString, SharedString)> = DetailField::ALL.iter().map(|f| (f.key().into(), f.label().into())).collect();
        // Before Notes, as Details shows them.
        let at = rows.len() - 1;
        rows.splice(at..at, own.iter().map(|f| (custom_row_key(&f.id).into(), f.name.clone().into())));
        let weak = cx.entity().downgrade();
        let on_change: Rc<dyn Fn(BTreeSet<String>, &mut App)> = Rc::new(move |hidden, cx| {
            weak.update(cx, |this, cx| {
                this.ui.detail_rows_hidden = hidden;
                this.save_ui();
                cx.notify();
            })
            .ok();
        });
        let hidden = self.ui.detail_rows_hidden.clone();
        let view = cx.new(|_| DetailRowsDialog::new(rows, hidden, on_change));
        self.open_dialog(view, cx);
    }
}
