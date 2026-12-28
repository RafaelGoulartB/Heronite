use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{error_text, export_label, lead, location, name, space, MemoryCardsDialog, FORMATS};
use crate::console::kit::{self, u};
use crate::console::layers::HasLayer;
use crate::console::list::{Outcome, Row, RowStyle};
use crate::console::{hint, Btn, Hint, Layer, Pad, PadTarget};
use crate::icons::Icon;
use crate::theme;

impl HasLayer for MemoryCardsDialog {
    fn layer_mut(&mut self) -> &mut Layer {
        &mut self.layer
    }
}

impl MemoryCardsDialog {
    pub(super) fn console_rows(&self) -> Vec<Row> {
        let mut rows = vec![];
        if self.selected.is_none() {
            rows.push(Row::action("open", tr!("Open memory card")).icon(Icon::FolderOpen));
            for (i, item) in self.cards.iter().take(self.card_limit).enumerate() {
                let label = match item.system {
                    Some(system) => format!("{}  ·  {}", system.label(), name(&item.path)),
                    None => name(&item.path),
                };
                rows.push(Row::action(format!("card-{i}"), label).desc(location(&item.path)).icon(Icon::Save));
            }
            if self.cards.len() > self.card_limit {
                rows.push(Row::action("more", tr!("Show more")).icon(Icon::ExpandMore));
            }
        } else if let Some(Ok(card)) = &self.card {
            for (i, save) in card.saves().iter().take(self.save_limit).enumerate() {
                let (label, detail) = self.save_text(card, save);
                rows.push(
                    Row::action(format!("save-{i}"), label)
                        .desc(detail)
                        .verb(export_label(card))
                        .icon(Icon::SportsEsports)
                        .enabled(save.can_export() && !self.exporting),
                );
            }
            if card.saves().len() > self.save_limit {
                rows.push(Row::action("more", tr!("Show more")).icon(Icon::ExpandMore));
            }
        }
        rows
    }

    pub(super) fn render_console(&mut self) -> AnyElement {
        let rows = self.console_rows();
        let mut body = div().flex().flex_col().flex_1().min_h_0().gap(u(8.));
        if let Some(path) = &self.selected {
            body = body.child(kit::body_text(location(path)).truncate());
            match &self.card {
                None => body = body.child(kit::body_text(tr!("Loading…"))),
                Some(Err(err)) => {
                    body = body.child(kit::body_text(error_text(err)).text_color(theme::danger_text())).child(kit::body_text(FORMATS))
                }
                Some(Ok(card)) => {
                    body = body.child(kit::body_text(format!("{}  ·  {}", card.system.label(), space(card))));
                    if card.saves().is_empty() {
                        body = body.child(kit::body_text(tr!("This memory card is empty.")));
                    }
                }
            }
        } else {
            body = body.child(kit::body_text(lead())).child(kit::body_text(FORMATS));
            if self.scanning {
                body = body.child(kit::body_text(tr!("Loading…")));
            } else if self.cards.is_empty() {
                body = body.child(kit::body_text(tr!("No memory cards found")));
            }
        }
        if self.exporting {
            body = body.child(kit::body_text(tr!("Exporting…")));
        }
        match &self.result {
            Some(Ok(path)) => body = body.child(kit::body_text(tr!("Exported to {path}", path = location(path)))),
            Some(Err(message)) => body = body.child(kit::body_text(message.clone()).text_color(theme::danger_text())),
            None => {}
        }
        if !rows.is_empty() {
            self.console_list.set_style(RowStyle::Card);
            body = body.child(self.console_list.render("console-memory-cards", &rows, !self.layer.is_open()).flex_1().min_h_0());
        }
        div().absolute().inset_0().child(kit::modal(tr!("Memory cards"), 900., body)).children(self.layer.view()).into_any_element()
    }
}

impl PadTarget for MemoryCardsDialog {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        if pad == Pad::B {
            return self.back(cx);
        }
        if pad == Pad::Y {
            self.refresh(cx);
            return true;
        }
        let rows = self.console_rows();
        if let Outcome::Activate(id) = self.console_list.on_pad(pad, &rows) {
            match id.as_ref() {
                "open" => self.pick_card(window, cx),
                "more" => self.show_more(cx),
                _ => {
                    if let Some(i) = id.strip_prefix("card-").and_then(|i| i.parse::<usize>().ok()) {
                        self.open(self.cards[i].path.clone(), cx);
                    } else if let Some(i) = id.strip_prefix("save-").and_then(|i| i.parse().ok()) {
                        self.pick_destination(i, window, cx);
                    }
                }
            }
        }
        cx.notify();
        true
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        if let Some(hints) = self.layer.hints(cx) {
            return hints;
        }
        let mut hints = vec![];
        if let Some(row) = self.console_list.focused(&self.console_rows()).filter(|row| row.enabled) {
            hints.push(hint(Btn::A, row.verb.clone().unwrap_or_else(|| tr!("Select").into())));
        }
        let loading = if self.selected.is_none() { self.scanning } else { self.card.is_none() };
        if !loading && !self.exporting {
            hints.push(hint(Btn::Y, tr!("Refresh")));
        }
        hints.push(hint(Btn::B, if self.selected.is_some() { tr!("Back") } else { tr!("Close") }));
        hints
    }
}
