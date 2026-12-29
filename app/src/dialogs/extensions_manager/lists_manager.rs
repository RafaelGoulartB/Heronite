use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::lists::ListCopy;
use heronite_i18n::{tr, trn};

use super::ExtensionsManagerDialog;
use crate::dialogs::addon_parts as parts;
use crate::dialogs::extensions::words::read_ago;
use crate::ui::controls::{action_button, button, card, error_box, ButtonKind};

fn copy_state(copy: &ListCopy) -> String {
    let entries = copy.index.as_ref().map(|i| i.entries.len());
    match (copy.error.as_ref(), entries, copy.read_at) {
        (Some(err), None, _) => err.clone(),
        (_, Some(n), Some(at)) => format!("{} \u{b7} {}", trn!(n, "{n} extension", "{n} extensions"), read_ago(at, SystemTime::now())),
        (_, Some(n), None) => trn!(n, "{n} extension", "{n} extensions"),
        _ => tr!("Not read yet").into(),
    }
}

impl ExtensionsManagerDialog {
    pub(super) fn render_lists_face(&self, cx: &mut Context<Self>) -> Div {
        let (own_key, copies, locations, reading) = {
            let s = self.service.read(cx);
            let lists = s.lists();
            (lists.own_key(), lists.copies.clone(), lists.locations(), lists.reading)
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        for loc in &locations {
            let key = loc.key();
            let builtin = key == own_key;
            let copy = copies.iter().find(|c| c.key == key);
            let title = copy.and_then(|c| c.index.as_ref().and_then(|i| i.name.clone())).unwrap_or_else(|| {
                if builtin {
                    tr!("The Heronite list").into()
                } else {
                    key.clone()
                }
            });
            let status = match copy {
                Some(c) => copy_state(c),
                None if reading => tr!("Reading\u{2026}").into(),
                None => tr!("Not read yet").into(),
            };
            let remove = (!builtin).then(|| {
                let rm_key = key.clone();
                action_button(
                    SharedString::from(format!("ext-list-rm-{key}")),
                    ButtonKind::Ghost,
                    tr!("Remove"),
                    !self.list_busy,
                    cx.listener(move |this, _, _, cx| this.remove_list(rm_key.clone(), cx)),
                )
            });

            rows.push(parts::list_row(title, key, status, builtin, remove).into_any_element());
        }

        let add = action_button(
            "ext-list-add-btn",
            ButtonKind::Glass,
            tr!("Add"),
            !self.list_busy,
            cx.listener(|this, _, window, cx| this.add_list(window, cx)),
        );
        let add_row = parts::add_list_row(
            tr!("Add an extension list (https:// URL or local index.json path)"),
            &self.list_input,
            self.list_busy,
            add,
        );

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pb(px(6.))
            .child(card(rows))
            .child(add_row)
            .children(self.list_error.clone().map(error_box))
            .child(parts::warning_note(tr!(
                "Anyone can publish an extension list. Only add lists from people you trust. Removing a list keeps extensions already installed from it."
            )))
    }

    pub(super) fn render_lists_footer(&self, cx: &mut Context<Self>) -> Div {
        div().flex().flex_1().items_center().justify_end().gap(px(8.)).child(
            button("ext-lists-done", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, _, cx| {
                this.on_escape(cx);
            })),
        )
    }
}
