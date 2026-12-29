use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{words, ExtensionsDialog, Snapshot};
use crate::dialogs::addon_parts as parts;
use crate::theme;
use crate::ui::controls::{action_button, button, error_box, ButtonKind};

impl ExtensionsDialog {
    fn list_row(&self, url: &str, builtin: bool, snapshot: &Snapshot, cx: &mut Context<Self>) -> Div {
        let copy = snapshot.copies.iter().find(|c| c.url == url);
        let entries = copy.and_then(|c| c.index.as_ref()).map(|i| i.entries.len());
        let state = match (copy.and_then(|c| c.error.as_ref()), entries, copy.and_then(|c| c.read_at)) {
            (Some(e), None, _) => words::list_error(e),
            (_, Some(n), Some(at)) => {
                format!("{} \u{b7} {}", heronite_i18n::trn!(n, "{n} source", "{n} sources"), words::read_ago(at, SystemTime::now()))
            }
            _ => tr!("Not read yet").into(),
        };
        let name = words::list_name(url, builtin, self.hub.read(cx).extensions.is_checkout(url));
        let remove = (!builtin).then(|| {
            let url = url.to_string();
            action_button(
                SharedString::from(format!("ext-list-remove-{url}")),
                ButtonKind::Ghost,
                tr!("Remove"),
                true,
                cx.listener(move |this, _, _, cx| this.remove_list(url.clone(), cx)),
            )
        });
        parts::list_row(name, url.to_string(), state, builtin, remove)
    }

    pub(super) fn render_lists(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut rows = div().flex().flex_col();
        for (i, (url, builtin)) in snapshot.in_use.iter().enumerate() {
            if i > 0 {
                rows = rows.child(div().h(px(1.)).w_full().bg(theme::row_separator()));
            }
            rows = rows.child(self.list_row(url, *builtin, snapshot, cx));
        }
        let add =
            button("ext-list-add", ButtonKind::Glass, tr!("Add")).on_click(cx.listener(|this, _, window, cx| this.add_list(window, cx)));
        let add = parts::add_list_row(tr!("Add a list by its address"), &self.list_input, false, add);
        let error = self.list_error.clone().map(error_box);
        let back = button("ext-lists-back", ButtonKind::Ghost, tr!("Back to the sources")).on_click(cx.listener(|this, _, _, cx| {
            this.lists_open = false;
            cx.notify();
        }));
        let note = parts::warning_note(tr!(
            "Anyone can publish a list. Heronite checks that a source's files are the ones its list names, not what the source does: add only lists from people you trust. Removing a list keeps the sources installed from it."
        ));
        parts::lists_page("ext-lists", back, [Some(rows), Some(add), error, Some(note)].into_iter().flatten())
    }
}
