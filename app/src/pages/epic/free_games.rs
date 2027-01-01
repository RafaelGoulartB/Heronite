//! Free games card on the Epic Games page: this week's offers, upcoming
//! offers, manual claim buttons and the automatic-claim switch.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::freegames::{Availability, FreeGame};
use heronite_i18n::{month_short, tr};
use heronite_images::ImageRef;

use super::EpicPage;
use crate::icons::Icon;
use crate::pages::shelf::{cover_tile, games_card};
use crate::pages::{empty_row, status_pill};
use crate::theme;
use crate::ui;
use crate::ui::controls::{action_button, error_box_with, icon_button_sm, toggle_row, ButtonKind};
use crate::ui::fields::meta_text;

const COVER_W: f32 = 56.;

fn short_date(raw: &str) -> Option<String> {
    let date = chrono::DateTime::parse_from_rfc3339(raw).ok()?;
    let date = date.with_timezone(&chrono::Local);
    use chrono::Datelike;
    Some(format!("{} {}", month_short(date.month()), date.day()))
}

fn game_meta(game: &FreeGame, upcoming: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    let price = game.price_text();
    if !price.is_empty() {
        parts.push(price);
    }
    if !game.seller.trim().is_empty() {
        parts.push(game.seller.clone());
    }
    let raw = if upcoming { game.start_date.as_deref() } else { game.end_date.as_deref() };
    if let Some(date) = raw.and_then(short_date) {
        if upcoming {
            parts.push(tr!("Starts {date}", date = date));
        } else {
            parts.push(tr!("Free until {date}", date = date));
        }
    }
    parts.join("  \u{b7}  ")
}

impl EpicPage {
    fn free_cover(&mut self, game: &FreeGame, window: &Window, cx: &mut Context<Self>) -> Option<ImageSource> {
        let url = game.image.as_deref().or(game.wide_image.as_deref())?;
        let key = format!("epic-free:{}", game.id);
        let chain = [ImageRef::Url(url.to_string())];
        let scale = window.scale_factor();
        self.free_art.update(cx, |art, cx| art.cover(&key, &chain, COVER_W, scale, cx))
    }

    fn free_row(
        &mut self,
        game: &FreeGame,
        availability: Option<&Availability>,
        busy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let cover = self.free_cover(game, window, cx);
        let meta = game_meta(game, availability.is_none());
        let mut content = div().flex().flex_col().flex_1().min_w_0().gap(px(3.)).child(
            div()
                .truncate()
                .font_family(theme::font_heading())
                .font_weight(theme::W_BOLD)
                .text_size(px(14.))
                .text_color(theme::text_primary())
                .child(game.title.clone()),
        );
        if !meta.is_empty() {
            content = content.child(div().truncate().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_muted()).child(meta));
        }

        let trailing: AnyElement = match availability {
            None => div().flex_none().child(status_pill(tr!("Upcoming"), theme::accent())).into_any_element(),
            Some(Availability::Owned) => div().flex_none().child(status_pill(tr!("In library"), theme::success())).into_any_element(),
            Some(Availability::Claimable) => {
                let svc = self.svc.clone();
                let id = game.id.clone();
                let button = action_button(
                    SharedString::from(format!("epic-free-claim-{id}")),
                    ButtonKind::Primary,
                    tr!("Claim"),
                    !busy,
                    move |_, _, cx| {
                        let id = id.clone();
                        svc.update(cx, |s, cx| s.free_games_claim(id, cx));
                    },
                );
                div().flex_none().child(button).into_any_element()
            }
            Some(Availability::NotFree { detail }) => div()
                .id(SharedString::from(format!("epic-free-status-{}", game.id)))
                .flex_none()
                .tooltip(ui::tooltip(detail.clone()))
                .child(status_pill(tr!("Not free"), theme::warning()))
                .into_any_element(),
            Some(Availability::Unavailable { detail }) => div()
                .id(SharedString::from(format!("epic-free-status-{}", game.id)))
                .flex_none()
                .tooltip(ui::tooltip(detail.clone()))
                .child(status_pill(tr!("Unavailable"), theme::warning()))
                .into_any_element(),
        };

        let url = game.url.clone();
        let open = icon_button_sm(
            SharedString::from(format!("epic-free-open-{}", game.id)),
            ButtonKind::Ghost,
            Icon::OpenInNew,
            tr!("Open in browser"),
            !url.trim().is_empty(),
            move |_, _, _| ui::open_external(&url),
        );

        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .py(px(12.))
            .child(cover_tile(cover, None, COVER_W))
            .child(content)
            .child(div().flex().flex_none().items_center().gap(px(8.)).child(open).child(trailing))
    }

    pub(super) fn free_games_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let state = self.svc.read(cx).free_games().clone();
        let logged_in = self.svc.read(cx).account().logged_in;
        let claimable = state.claimable();
        let busy = state.busy;
        let line = if busy {
            tr!("Checking the Epic Games Store...").to_string()
        } else if state.error.is_some() {
            tr!("Could not check Epic's free games.").to_string()
        } else if state.loaded && state.active.is_empty() && state.upcoming.is_empty() {
            tr!("No free games right now.").to_string()
        } else {
            tr!("Free weekly games from the Epic Games Store.").to_string()
        };

        let svc = self.svc.clone();
        let refresh =
            icon_button_sm("epic-free-refresh", ButtonKind::Glass, Icon::Refresh, tr!("Refresh"), !busy && logged_in, move |_, _, cx| {
                svc.update(cx, |s, cx| s.free_games_refresh(cx))
            });
        let svc = self.svc.clone();
        let claim_all = action_button(
            "epic-free-claim-all",
            ButtonKind::Primary,
            tr!("Claim all"),
            claimable > 0 && !busy && logged_in,
            move |_, _, cx| svc.update(cx, |s, cx| s.free_games_claim_all(true, cx)),
        );
        let actions = div().flex().items_center().gap(px(8.)).child(refresh).child(claim_all);

        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(detail) = state.error.clone() {
            rows.push(div().py(px(12.)).child(error_box_with(tr!("Could not check Epic's free games."), Some(detail))).into_any_element());
        }
        if !state.loaded && state.error.is_none() {
            rows.push(empty_row(tr!("Checking the Epic Games Store...")).into_any_element());
        }
        for entry in &state.active {
            rows.push(self.free_row(&entry.game, Some(&entry.availability), busy, window, cx).into_any_element());
        }
        if !state.upcoming.is_empty() {
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .pt(px(12.))
                    .pb(px(2.))
                    .font_family(theme::font_heading())
                    .font_weight(theme::W_BOLD)
                    .text_size(px(13.))
                    .text_color(theme::text_muted())
                    .child(tr!("Upcoming"))
                    .into_any_element(),
            );
            for game in &state.upcoming {
                rows.push(self.free_row(game, None, busy, window, cx).into_any_element());
            }
        }

        let enabled = state.enabled;
        let svc = self.svc.clone();
        let toggle = toggle_row(
            SharedString::from("epic-free-auto"),
            tr!("Claim free games automatically"),
            Some(tr!(
                "When on, Heronite checks Epic Games Store free games at startup and periodically, and claims the ones you do not own yet. Some offers may still ask you to finish in the store."
            )),
            enabled,
        )
        .on_click(move |_, _, cx| {
            svc.update(cx, |s, cx| s.free_games_set_enabled(!enabled, cx));
        });
        rows.push(toggle.into_any_element());

        self.free_art.update(cx, |art, _| art.trim(window));

        let card = games_card(tr!("Free games"), line, actions, None, None, rows);
        let mut column = div().flex().flex_col();
        if !state.errors.is_empty() {
            column = column.child(card).child(div().mt(px(6.)).mx(px(6.)).child(meta_text(state.errors.join("  \u{b7}  "))));
        } else {
            column = column.child(card);
        }
        column
    }
}
