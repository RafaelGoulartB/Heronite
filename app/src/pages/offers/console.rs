//! The Offers shelf in console mode: one row per game (A opens its
//! store page in the browser), the reload and the owned filter as rows,
//! LB / RB moving along the Stores like on the other store pages.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::{date_label, OffersPage};
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::pages::{stores, Page, PageEvent};

impl OffersPage {
    fn console_rows(&self, _cx: &App) -> Vec<Row> {
        let mut rows = vec![
            Row::header(tr!("Free to claim")),
            Row::action("reload", if self.loading { tr!("Reading\u{2026}") } else { tr!("Reload") })
                .icon(Icon::Refresh)
                .enabled(!self.loading),
            Row::toggle("hide-owned", tr!("Hide games you already own"), self.hide_owned),
        ];
        if !self.failed.is_empty() {
            rows.push(Row::info("failed", tr!("Some sources could not be read"), self.failed.join(", ")));
        }
        let visible = self.visible();
        if visible.is_empty() {
            let text = if self.loaded { tr!("No free games to claim right now") } else { tr!("Reading the stores\u{2026}") };
            rows.push(Row::info("empty", text, ""));
        }
        for (i, game) in visible.iter().enumerate() {
            let mut parts = vec![game.store.display_name().to_string()];
            if let Some(date) = date_label(game) {
                parts.push(date);
            }
            if game.upcoming {
                parts.push(tr!("Coming soon").to_string());
            }
            rows.push(Row::action(format!("claim:{i}"), game.title.clone()).desc(parts.join("  \u{b7}  ")).icon(Icon::OpenInNew));
        }
        rows
    }

    fn console_activate(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            "reload" => self.load(true, cx),
            "hide-owned" => {
                self.hide_owned = !self.hide_owned;
                cx.notify();
            }
            _ => {
                if let Some(i) = id.strip_prefix("claim:").and_then(|s| s.parse::<usize>().ok()) {
                    let visible = self.visible();
                    if let Some(game) = visible.get(i) {
                        let game = (*game).clone();
                        self.open_claim(&game, cx);
                    }
                }
            }
        }
    }

    pub(super) fn render_console(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let list = self.console_list.render_cards("offers-console", &rows, true);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(u(76.))
                    .px(u(46.))
                    .gap(u(36.))
                    .child(kit::wordmark(&stores::title().to_uppercase()))
                    .child(stores::console_tabs(Page::Offers))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(16.)).child(list))
            .into_any_element()
    }
}

impl PadTarget for OffersPage {
    fn on_pad(&mut self, pad: Pad, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(next) = stores::switch(Page::Offers, pad) {
            cx.emit(PageEvent::Navigate(next));
            return true;
        }
        let rows = self.console_rows(cx);
        let used = match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => {
                self.console_activate(id.as_ref(), cx);
                true
            }
            Outcome::Ignored => false,
            _ => true,
        };
        cx.notify();
        used
    }

    fn hints(&self, _cx: &App) -> Vec<Hint> {
        vec![hint(Btn::A, tr!("Select"))]
    }
}
