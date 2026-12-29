use std::time::SystemTime;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_themes::ThemeListCopy;

use super::{words, ThemesDialog};
use crate::dialogs::addon_parts as parts;
use crate::dialogs::extensions::words::read_ago;
use crate::services::themes::ThemeSnapshot;
use crate::theme;
use crate::ui::controls::{action_button, button, error_box, ButtonKind};
use crate::ui::fields::meta_text;

fn state_of(copy: &ThemeListCopy, now: SystemTime) -> String {
    let entries = copy.index.as_ref().map(|i| i.entries.len());
    match (copy.error.as_ref(), entries, copy.read_at) {
        (Some(e), None, _) => words::list_error(e),
        (_, Some(n), Some(at)) => format!("{} \u{b7} {}", trn!(n, "{n} theme", "{n} themes"), read_ago(at, now)),
        (_, Some(n), None) => trn!(n, "{n} theme", "{n} themes"),
        _ => tr!("Not read yet").into(),
    }
}

impl ThemesDialog {
    fn list_row(&self, copy: &ThemeListCopy, cx: &mut Context<Self>) -> Div {
        let (url, builtin) = (copy.url.as_str(), copy.builtin);
        let name = words::list_name(url, builtin, self.service.read(cx).is_checkout(url));
        let remove = (!builtin).then(|| {
            let url = url.to_string();
            action_button(
                SharedString::from(format!("theme-list-remove-{url}")),
                ButtonKind::Ghost,
                tr!("Remove"),
                true,
                cx.listener(move |this, _, _, cx| this.remove_list(url.clone(), cx)),
            )
        });
        parts::list_row(name, url.to_string(), state_of(copy, SystemTime::now()), builtin, remove)
    }

    pub(super) fn render_lists(&self, snapshot: &ThemeSnapshot, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut rows = div().flex().flex_col();
        if snapshot.copies.is_empty() {
            rows = rows.child(meta_text(tr!("Reading the lists\u{2026}")).py(px(10.)));
        }
        for (i, copy) in snapshot.copies.iter().enumerate() {
            if i > 0 {
                rows = rows.child(div().h(px(1.)).w_full().bg(theme::row_separator()));
            }
            rows = rows.child(self.list_row(copy, cx));
        }
        let add =
            button("theme-list-add", ButtonKind::Glass, tr!("Add")).on_click(cx.listener(|this, _, window, cx| this.add_list(window, cx)));
        let add = parts::add_list_row(tr!("Add a list by its address"), &self.list_input, false, add);
        let error = self.list_error.clone().map(error_box);
        let back = button("theme-lists-back", ButtonKind::Ghost, tr!("Back to the themes")).on_click(cx.listener(|this, _, _, cx| {
            this.lists_open = false;
            cx.notify();
        }));
        let note = parts::warning_note(tr!(
            "Anyone can publish a list. Heronite checks that a theme's package is the one its list names, and nothing in a theme runs: add only lists from people you trust. Removing a list keeps the themes installed from it."
        ));
        parts::lists_page("theme-lists", back, [Some(rows), Some(add), error, Some(note)].into_iter().flatten())
    }
}
