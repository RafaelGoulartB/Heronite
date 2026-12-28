use std::path::Path;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_emulation::memory_cards::{MemoryCard, System};
use heronite_i18n::tr;

use super::{error_text, export_label, lead, location, name, space, MemoryCardsDialog, FORMATS};
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{
    action_button, button_sm, caption, card as rows_card, card_box, error_box, help_text, icon_action_button, icon_button_sm, ButtonKind,
};
use crate::ui::dialog::{dialog_scrolled, dialog_scrolled_with_back, DialogProps};
use crate::ui::fields::meta_text;
use crate::ui::{heading, icon, tooltip};

fn lines(id: impl Into<ElementId>, label: String, detail: String) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(3.))
        .tooltip(tooltip(format!("{label}\n{detail}")))
        .child(div().text_size(px(14.)).font_weight(theme::W_500).truncate().child(label))
        .child(meta_text(detail).truncate())
}

fn usage(card: &MemoryCard, free: usize) -> Div {
    let track = || div().flex_1().h(px(5.)).rounded_full().bg(theme::ink_a(0.12));
    let bar = div().flex().gap(px(3.)).w_full();
    match card.system {
        System::Ps1 => {
            let used = (card.capacity - free) / 8192;
            bar.children((0..15).map(|i| track().when(i < used, |d| d.bg(theme::accent()))))
        }
        System::Ps2 => {
            let used = (card.capacity - free) as f32 / card.capacity as f32;
            bar.child(track().child(div().h_full().w(relative(used)).rounded_full().bg(theme::accent())))
        }
    }
}

impl MemoryCardsDialog {
    fn more_button(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .justify_center()
            .mt(px(10.))
            .child(button_sm("cards-more", ButtonKind::Glass, tr!("Show more")).on_click(cx.listener(|this, _, _, cx| this.show_more(cx))))
    }

    fn render_cards(&self, cx: &mut Context<Self>) -> Div {
        let body = div().flex().flex_col().gap(px(12.)).child(help_text(FORMATS));
        if self.scanning {
            return body.child(help_text(tr!("Loading…")));
        }
        if self.cards.is_empty() {
            return body.child(heading::empty_state(
                Icon::Save,
                tr!("No memory cards found"),
                tr!("Open a card file or check the memory card folder in DuckStation or PCSX2."),
            ));
        }
        let rows = self.cards.iter().take(self.card_limit).enumerate().map(|(i, item)| {
            let path = &item.path;
            let file = path.clone();
            let mark = item.system.map(|system| heading::Mark::Letters(system.label().into())).unwrap_or_else(|| Icon::Save.into());
            div()
                .id(("cards-open", i))
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(12.))
                .px(px(8.))
                .mx(px(-8.))
                .rounded(px(theme::r_item()))
                .cursor_pointer()
                .hover(|s| s.bg(theme::menu_item_hover()))
                .child(heading::mark_box(mark, theme::readable(theme::accent())))
                .child(lines(("cards-path", i), name(path), location(path)))
                .child(icon(Icon::ChevronRight, px(18.), theme::text_muted()))
                .on_click(cx.listener(move |this, _, _, cx| this.open(file.clone(), cx)))
                .into_any_element()
        });
        body.child(rows_card(rows)).when(self.cards.len() > self.card_limit, |d| d.child(self.more_button(cx)))
    }

    fn render_card(&self, path: &Path, cx: &mut Context<Self>) -> Div {
        let body = div().flex().flex_col();
        let card = match &self.card {
            Some(Ok(card)) => card,
            other => {
                let body = body.gap(px(12.)).child(help_text(location(path)).truncate());
                return match other {
                    Some(Err(err)) => body.child(error_box(error_text(err))).child(meta_text(FORMATS)),
                    _ => body.child(help_text(tr!("Loading…"))),
                };
            }
        };
        let mark = heading::Mark::Letters(card.system.label().into());
        let summary = card_box()
            .py(px(14.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(heading::mark_box(mark, theme::readable(theme::accent())))
                    .child(lines("cards-current", name(path), location(path)))
                    .child(help_text(space(card)).flex_none()),
            )
            .when_some(card.free, |d, free| d.child(usage(card, free)));
        let body = body.child(summary);
        let body = match &self.result {
            Some(Err(message)) => body.child(div().mt(px(10.)).child(error_box(message.clone()))),
            Some(Ok(path)) => {
                let message = tr!("Exported to {path}", path = location(path));
                body.child(
                    div()
                        .id("cards-success")
                        .flex()
                        .items_center()
                        .mt(px(12.))
                        .gap(px(8.))
                        .tooltip(tooltip(message.clone()))
                        .child(icon(Icon::Check, px(16.), theme::readable(theme::success())))
                        .child(help_text(message).flex_1().min_w_0().truncate().text_color(theme::text_primary())),
                )
            }
            None => body,
        };
        if card.saves().is_empty() {
            return body.child(heading::empty_state(Icon::Save, tr!("This memory card is empty."), ""));
        }
        let rows = card.saves().iter().take(self.save_limit).enumerate().map(|(i, save)| {
            let (label, detail) = self.save_text(card, save);
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .py(px(12.))
                .child(heading::mark_box(Icon::SportsEsports, theme::text_muted()))
                .child(lines(("cards-save", i), label, detail))
                .child(
                    icon_button_sm(
                        ("cards-export", i),
                        ButtonKind::Glass,
                        Icon::Download,
                        export_label(card),
                        save.can_export() && !self.exporting,
                        cx.listener(move |this, _, window, cx| this.pick_destination(i, window, cx)),
                    )
                    .flex_none(),
                )
                .into_any_element()
        });
        body.child(caption(tr!("Saves on this card")))
            .child(rows_card(rows))
            .when(card.saves().len() > self.save_limit, |d| d.child(self.more_button(cx)))
    }

    pub(super) fn render_desktop(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = self.selected.is_none();
        let loading = if list { self.scanning } else { self.card.is_none() };
        let props = DialogProps::new("memory-cards", Icon::Save, tr!("Memory cards"), 730.).lead(lead());
        let footer = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .w_full()
            .gap(px(8.))
            .child(icon_button_sm(
                "cards-refresh",
                ButtonKind::Glass,
                Icon::Refresh,
                tr!("Refresh"),
                !loading && !self.exporting,
                cx.listener(|this, _, _, cx| this.refresh(cx)),
            ))
            .child(div().flex_1())
            .when(self.exporting, |d| d.child(help_text(tr!("Exporting…"))))
            .child(action_button(
                "cards-done",
                if list { ButtonKind::Ghost } else { ButtonKind::Glass },
                tr!("Close"),
                true,
                cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close)),
            ))
            .when(list, |d| {
                d.child(icon_action_button(
                    "cards-pick",
                    ButtonKind::Primary,
                    Icon::FolderOpen,
                    tr!("Open memory card"),
                    cx.listener(|this, _, window, cx| this.pick_card(window, cx)),
                ))
            });
        let entity = cx.entity().downgrade();
        let close = move |_: &mut Window, cx: &mut App| {
            entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
        };
        let Some(path) = &self.selected else {
            return dialog_scrolled(props, &self.scroll, self.render_cards(cx).into_any_element(), Some(footer.into_any_element()), close);
        };
        let entity = cx.entity().downgrade();
        dialog_scrolled_with_back(
            props,
            &self.scroll,
            self.render_card(path, cx).into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |this, cx| this.back(cx)).ok();
            },
            close,
        )
    }
}
