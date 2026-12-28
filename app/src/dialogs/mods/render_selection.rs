use std::collections::BTreeSet;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::reorder::OrderList;
use super::{Confirm, ModsPanel, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{button, button_sm, ButtonKind};
use crate::ui::dialog::{dialog_scrolled, DialogProps};
use crate::ui::scroll_of;

pub(super) fn selection_hint() -> Div {
    div().text_size(px(12.)).text_color(theme::text_dim()).child(tr!("Ctrl-click to select several rows. Shift-click to select a range."))
}

impl ModsPanel {
    pub(super) fn delete_button(&self, packages: BTreeSet<String>, cx: &mut Context<Self>) -> Stateful<Div> {
        button_sm("mods-bulk-delete", ButtonKind::Danger, tr!("Delete")).on_click(cx.listener(move |this, _, _, cx| {
            this.close_conflicts();
            this.ask(Confirm::DeletePackages(packages.clone()), cx);
        }))
    }

    pub(super) fn delete_dialog(&self, v: &View, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Confirm::DeletePackages(packages)) = &self.confirm else { return None };
        // A package can contribute to several menus or disjoint runs in Load Order.
        // List every package once and remove only those shown in this prompt.
        let mut ids = Vec::new();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_sm().child(tr!("Deleting these packages removes all their layers, including unselected layers.")));
        for id in packages {
            let Some(package) = v.g.list.get(id) else { continue };
            ids.push(id.clone());
            let name = package.download_name();
            let label = match package.archive.as_deref() {
                Some(archive) if archive != name => format!("{name} · {archive}"),
                _ => name.to_owned(),
            };
            body = body.child(div().text_sm().text_color(theme::text_muted()).child(label));
        }
        let cancel = button("mods-delete-cancel", ButtonKind::Glass, tr!("Cancel")).on_click(cx.listener(|this, _, _, cx| {
            this.confirm = None;
            cx.notify();
        }));
        let delete = button("mods-delete-confirm", ButtonKind::Danger, tr!("Delete")).on_click(cx.listener(move |this, _, _, cx| {
            this.confirm = None;
            this.reorder.clear_selection(OrderList::Basic);
            this.reorder.clear_selection(OrderList::Advanced);
            this.service.update(cx, |service, cx| service.remove_downloads(&this.key, ids.clone(), cx));
            cx.notify();
        }));
        let entity = cx.entity().downgrade();
        Some(dialog_scrolled(
            DialogProps::new("mods-delete-packages", Icon::DeleteOutline, tr!("Delete packages?"), 540.).priority(55),
            &scroll_of("mods-delete-packages", cx),
            body.into_any_element(),
            Some(div().flex().gap(px(8.)).child(cancel).child(delete).into_any_element()),
            move |_, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.confirm = None;
                        cx.notify();
                    })
                    .ok();
            },
        ))
    }
}
