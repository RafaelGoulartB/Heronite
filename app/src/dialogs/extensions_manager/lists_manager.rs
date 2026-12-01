//! Face 3 of [`ExtensionsManagerDialog`]: Lists Manager.
//! Shows Heronite's official extension list plus user-added HTTPS or local
//! lists, with Add URL / Remove list controls.

use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_ext::lists::ListCopy;
use heronite_i18n::{tr, trn};

use super::ExtensionsManagerDialog;
use crate::dialogs::extensions::words::read_ago;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button, card, ButtonKind};
use crate::ui::fields::{field_label, input_box, meta_text};
use crate::ui::icon;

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

            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .py(px(10.))
                    .child(icon(if builtin { Icon::Check } else { Icon::Link }, px(16.), theme::text_muted()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(title))
                            .child(div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(key))
                            .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(status)),
                    )
                    .children(remove)
                    .into_any_element(),
            );
        }

        let add_row = div()
            .flex()
            .items_end()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(field_label(tr!("Add an extension list (https:// URL or local index.json path)")))
                    .child(input_box(&self.list_input, self.list_busy)),
            )
            .child(
                action_button(
                    "ext-list-add-btn",
                    ButtonKind::Glass,
                    tr!("Add"),
                    !self.list_busy,
                    cx.listener(|this, _, window, cx| this.add_list(window, cx)),
                )
                .mb(px(2.)),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pb(px(6.))
            .child(card(rows))
            .child(add_row)
            .children(self.list_error.as_ref().map(|e| div().text_size(px(12.5)).text_color(theme::danger_text()).child(e.clone())))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().pt(px(1.)).child(icon(Icon::Warning, px(14.), theme::readable(theme::warning()))))
                    .child(div().flex_1().min_w_0().child(meta_text(tr!(
                        "Anyone can publish an extension list. Only add lists from people you trust. Removing a list keeps extensions already installed from it."
                    )))),
            )
    }

    pub(super) fn render_lists_footer(&self, cx: &mut Context<Self>) -> Div {
        div().flex().flex_1().items_center().justify_end().gap(px(8.)).child(
            button("ext-lists-done", ButtonKind::Glass, tr!("Done")).on_click(cx.listener(|this, _, _, cx| {
                this.on_escape(cx);
            })),
        )
    }
}
