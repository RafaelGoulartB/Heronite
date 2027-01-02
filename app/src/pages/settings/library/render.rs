use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::ratings;
use heronite_i18n::{tr, trn};

use super::{removed_summary, List, SettingsPage, Snapshot};
use crate::icons::Icon;
use crate::pages::settings::Topic;
use crate::pages::PageEvent;
use crate::theme;
use crate::ui::controls::{action_button, button_sm, caption, card, icon_badge, row, row_lead, tabs, toggle_row, ButtonKind};
use crate::ui::fields::select_field;
use crate::ui::icon;

impl SettingsPage {
    pub(in super::super) fn library_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let snap = self.library.snap.clone();
        let body = match self.topic {
            Some(Topic::Favourites) => self.render_covers(List::Favourites, window, cx).pt(px(12.)),
            Some(Topic::Hidden) => self.render_hidden(&snap, window, cx).pt(px(12.)),
            _ => div()
                .flex()
                .flex_col()
                .when(cfg!(target_os = "linux"), |d| d.child(caption(tr!("Systems"))).child(self.render_systems(&snap, cx)))
                .child(caption(tr!("Recent games")))
                .child(self.render_recent(&snap, window, cx))
                .child(caption(tr!("Ratings")))
                .child(self.render_ratings(cx))
                .child(caption(tr!("Custom fields")))
                .child(self.render_custom_fields(cx))
                .child(caption(tr!("Removed games")))
                .child(self.render_removed(&snap, cx)),
        };
        div().flex().flex_col().children(self.library_notice(cx)).child(body)
    }

    /// What the last write did, above the lists, and for one just emptied
    /// the button that fills it again.
    fn library_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (text, error) = self.library.notice.clone()?;
        let undo = (!error && self.library.undo.is_some())
            .then(|| button_sm("lib-undo", ButtonKind::Glass, tr!("Undo")).on_click(cx.listener(|this, _, _, cx| this.library_undo(cx))));
        Some(div().flex().items_center().gap(px(14.)).pt(px(14.)).child(notice_line(text, error).mt_0()).children(undo))
    }

    /// "Show hidden games", the PIN switch and, with a PIN, "Change the PIN".
    fn render_show_hidden(&self, snap: &Snapshot, cx: &mut Context<Self>) -> Div {
        let pin = toggle_row(
            "lib-hidden-pin",
            tr!("Ask for a PIN to show hidden games"),
            Some(tr!("Hidden games stay out of sight until the PIN is typed, and again once the switch is off or Heronite restarts. This keeps them private in Heronite; their files are not encrypted.")),
            snap.pin,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_hidden_pin(cx)))
        .into_any_element();
        let change = snap.pin.then(|| {
            row(
                tr!("Change the PIN"),
                None,
                action_button("lib-hidden-pin-change", ButtonKind::Glass, tr!("Change"), true, {
                    let weak = cx.entity().downgrade();
                    move |_, _, cx| {
                        weak.update(cx, |this, cx| this.change_hidden_pin(cx)).ok();
                    }
                }),
            )
            .into_any_element()
        });
        let show = toggle_row(
            "lib-show-hidden",
            tr!("Show hidden games"),
            Some(tr!("Hidden games appear in the Collection, greyed with a \"Hidden\" tag, and can be unhidden from their menu. The same switch is in the filter menu of the header.")),
            snap.show_hidden,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            let on = !this.library.snap.show_hidden;
            this.set_show_hidden(on, cx);
        }))
        .into_any_element();
        card([Some(show), Some(pin), change].into_iter().flatten())
    }

    fn render_systems(&self, snap: &Snapshot, cx: &mut Context<Self>) -> Div {
        let combine =
            toggle_row("lib-combine-pc-linux", tr!("Combine PC and Linux games"), Some(super::combine_help()), snap.combine_pc_linux)
                .on_click(cx.listener(|this, _, _, cx| this.set_combine_pc_linux(!this.library.snap.combine_pc_linux, cx)));
        card([combine.into_any_element()])
    }

    /// The scale the user rates in.
    fn render_ratings(&self, cx: &mut Context<Self>) -> Div {
        let scale = tabs("lib-rating-scale", &super::scale_names(), ratings::scale(), {
            let weak = cx.entity().downgrade();
            move |scale, _, cx| {
                weak.update(cx, |this, cx| this.set_rating_scale(scale, cx)).ok();
            }
        });
        card([row(tr!("Your rating"), Some(super::scale_help()), scale).into_any_element()])
    }

    fn render_custom_fields(&self, cx: &mut Context<Self>) -> Div {
        let open = action_button(
            "lib-custom-fields",
            ButtonKind::Glass,
            tr!("Manage\u{2026}"),
            true,
            cx.listener(|_, _, _, cx| cx.emit(PageEvent::CustomFields)),
        );
        let what = tr!("Fields you add to every game, like its engine or what you paid. Fill them in from each game's settings.");
        card([row(tr!("Your own fields"), Some(what), open).into_any_element()])
    }

    /// The switches of the hidden games over their covers; behind a PIN not
    /// typed yet, a line saying how to see them.
    fn render_hidden(&mut self, snap: &Snapshot, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let list = if snap.locked {
            card([row_lead(
                icon_badge(Icon::Lock),
                tr!("Locked by the PIN"),
                Some(tr!("Turn on \"Show hidden games\" and enter the PIN to see them here.")),
                div(),
            )
            .into_any_element()])
        } else {
            self.render_covers(List::Hidden, window, cx)
        };
        div().flex().flex_col().gap(px(18.)).child(self.render_show_hidden(snap, cx)).child(list)
    }

    /// Card with the "Recent games to show" select and "Clear recent".
    fn render_recent(&self, snap: &Snapshot, window: &Window, cx: &mut Context<Self>) -> Div {
        let options: Vec<(SharedString, bool)> = (1..=10).map(|n| (SharedString::from(n.to_string()), n == snap.max_recent)).collect();
        let select = select_field(
            "lib-max-recent",
            None,
            snap.max_recent.to_string(),
            false,
            self.library.open_select,
            options,
            cx,
            |this: &mut Self, _, cx| {
                this.library.open_select = !this.library.open_select;
                cx.notify();
            },
            |this: &mut Self, i, _, cx| {
                this.library.open_select = false;
                this.set_max_recent(i as i64 + 1, cx);
            },
        );
        let many = row(
            tr!("Recent games to show"),
            Some(tr!("How many recently played games the tray menu lists.")),
            div().w(px(120.)).child(select),
        );
        let strip = self.recent_strip(window, cx).map(|d| d.into_any_element());
        card([Some(many.into_any_element()), strip, Some(self.recent_clear_row(snap, cx))].into_iter().flatten())
    }

    /// The row that opens "Removed games", with how many there are.
    fn render_removed(&self, snap: &Snapshot, cx: &mut Context<Self>) -> Div {
        let open = action_button(
            "lib-restore-removed",
            ButtonKind::Glass,
            tr!("Restore\u{2026}"),
            snap.removed > 0,
            cx.listener(|this, _, _, cx| this.open_restore_removed(cx)),
        );
        card([row(tr!("Games removed from the Collection"), Some(&removed_summary(snap.removed)), open).into_any_element()])
    }

    /// "Clear recent games" with its count, or the question that replaces it.
    fn recent_clear_row(&self, snap: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
        let n = snap.recent.len();
        if self.library.confirm == Some(List::Recent) && n > 0 {
            let text = trn!(
                n,
                "Clear {n} game from the recent list? It stays in the Collection.",
                "Clear {n} games from the recent list? They stay in the Collection."
            );
            return confirm_row("lib-recent", text, tr!("Clear recent"), List::Recent, self.library.busy, cx);
        }
        row(
            tr!("Clear recent games"),
            Some(&trn!(n, "{n} game in the recent list", "{n} games in the recent list")),
            self.clear_button(List::Recent, "lib-recent-clear", tr!("Clear recent"), !self.library.busy && n > 0, cx),
        )
        .into_any_element()
    }

    /// The button that opens the question for `which`.
    fn clear_button(&self, which: List, id: &'static str, label: &'static str, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        action_button(
            id,
            ButtonKind::Glass,
            label,
            enabled,
            cx.listener(move |this, _, _, cx| {
                this.library.confirm = Some(which);
                cx.notify();
            }),
        )
        .into_any_element()
    }

    /// A card with the question for `which` under a list's caption.
    pub(super) fn confirm_card(
        &self,
        id: &'static str,
        text: String,
        yes: &'static str,
        which: List,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        card([confirm_row(id, text, yes, which, self.library.busy, cx)]).mb(px(8.)).into_any_element()
    }
}

/// The inline question before emptying a list: what will happen, Cancel and
/// the danger button that does it.
fn confirm_row(id: &'static str, text: String, yes: &'static str, which: List, busy: bool, cx: &mut Context<SettingsPage>) -> AnyElement {
    let buttons = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(action_button(
            SharedString::from(format!("{id}-no")),
            ButtonKind::Ghost,
            tr!("Cancel"),
            true,
            cx.listener(|this, _, _, cx| {
                this.library.confirm = None;
                cx.notify();
            }),
        ))
        .child(action_button(
            SharedString::from(format!("{id}-yes")),
            ButtonKind::Danger,
            yes,
            !busy,
            // It opens under the button that asked: a double click there is not an answer.
            cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if ev.click_count() < 2 {
                    this.library_clear(which.key(), cx);
                }
            }),
        ));
    row(text, None, buttons).into_any_element()
}

/// What a write did, or why it failed: a line above or under the cards.
pub(in super::super) fn notice_line(text: SharedString, error: bool) -> Div {
    let color = if error { theme::danger() } else { theme::success() };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .mt(px(14.))
        .mx(px(6.))
        .text_size(px(13.))
        .text_color(color)
        .child(icon(if error { Icon::Warning } else { Icon::Check }, px(16.), color))
        .child(text)
}
