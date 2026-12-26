use std::collections::BTreeSet;
use std::rc::Rc;

use gpui_kit::*;

use super::focus::TitleAction;
use super::vm::{custom_row_key, DetailField};
use super::CollectionView;
use crate::dialogs::custom_fields::OfGame;
use crate::dialogs::detail_rows::DetailRowsDialog;

impl CollectionView {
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
