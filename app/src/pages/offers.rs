//! The Offers page of the Stores: the free-to-claim shelf — Epic Games'
//! giveaways and the Steam / GOG / itch.io freebies GamerPower lists —
//! read by `heronite-offers` from the stores' public feeds (keyless, no
//! login, one-hour disk cache). Nothing is claimed from inside Heronite:
//! a card's button opens the game's page in the browser, where the
//! user's store session already lives.
//!
//! The shelf is modelled on Irori's (https://github.com/irori-app/irori),
//! with one improvement: "Hide games you already own" applies here too
//! (Irori only filters its deals grid), using the merged library
//! (`heronite_data::Library`).

mod console;
mod palette;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chrono::Datelike;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_offers::{FreeGame, FreeStore};

use super::{empty_row, status_pill, stores, tag_pill, Page, PageCtx, PageEvent};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{caption, card, icon_action_button, icon_button_sm, toggle_row, ButtonKind};
use crate::ui::icon;

pub struct OffersPage {
    ctx: PageCtx,
    /// The shelf as last read (active giveaways first, then upcoming).
    games: Vec<FreeGame>,
    /// The sources that failed on the last read (`"Epic Games"`,
    /// `"GamerPower"`): the rest of the shelf still shows.
    failed: Vec<&'static str>,
    /// `sort_key`s of the Collection's titles, for the owned filter.
    owned: HashSet<String>,
    /// Downloaded art by game id (the feed's image, cached on disk).
    art: HashMap<String, PathBuf>,
    loaded: bool,
    loading: bool,
    /// The shelf hides the games the Collection already has (on, as in
    /// Irori's deals grid).
    hide_owned: bool,
    console_list: crate::console::list::ListNav,
}

impl EventEmitter<PageEvent> for OffersPage {}

/// Epic's page listing every free game: where a giveaway without a page
/// of its own (a Mystery Game) can be claimed.
const EPIC_FREE_GAMES_PAGE: &str = "https://store.epicgames.com/en-US/free-games";

/// Where a card's Claim / View button sends the user.
///
/// Normally the URL the feed built. Epic entries whose catalog slug is
/// unusable — the `"[]"` of an upcoming Mystery Game, or no slug at all,
/// which the data layer already answered with the free-games page — have
/// no page of their own: a real title still opens through the app's own
/// store-URL builder (`heronite_epic::util::epic_store_url`, the one the
/// Epic page uses), and a Mystery Game only has the free-games page.
/// Never a broken URL.
fn claim_target(game: &FreeGame) -> String {
    if game.store != FreeStore::Epic {
        return game.claim_url.clone();
    }
    let url = game.claim_url.trim();
    if !url.is_empty() && !url.contains("[]") && url != EPIC_FREE_GAMES_PAGE {
        return url.to_string();
    }
    if game.title.trim().eq_ignore_ascii_case("Mystery Game") {
        return EPIC_FREE_GAMES_PAGE.to_string();
    }
    heronite_epic::util::epic_store_url(&game.title)
}

/// "Dec 10" for a feed date: Epic's RFC 3339 (`2026-12-10T16:00:00Z`) or
/// GamerPower's naive `2026-12-11 23:59:00`.
fn day_label(ends_at: &str) -> Option<String> {
    let at = ends_at.trim();
    let day = if let Ok(d) = chrono::DateTime::parse_from_rfc3339(at) {
        d.with_timezone(&chrono::Local).date_naive()
    } else if let Ok(d) = chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M:%S") {
        d.date()
    } else {
        let head = at.get(..10)?;
        chrono::NaiveDate::parse_from_str(head, "%Y-%m-%d").ok()?
    };
    Some(tr!("{month} {d}", month = heronite_i18n::month_short(day.month()), d = day.day()))
}

/// "Until Dec 10" on an active giveaway, "From Dec 10" on an upcoming one.
fn date_label(game: &FreeGame) -> Option<String> {
    let day = day_label(game.ends_at.as_deref()?)?;
    Some(if game.upcoming { tr!("From {date}", date = day) } else { tr!("Until {date}", date = day) })
}

/// The cached art's file name for a game: its (already filesystem-safe
/// shaped) id, sanitized anyway, with the image URL's extension.
fn art_file_name(game: &FreeGame, url: &str) -> String {
    let ext = url.split(['?', '#']).next().unwrap_or(url).rsplit('.').next().unwrap_or("jpg").to_ascii_lowercase();
    let ext = if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") { ext } else { "jpg".to_string() };
    let safe: String = game.id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    format!("{safe}.{ext}")
}

impl OffersPage {
    pub fn new(ctx: PageCtx, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        stores::watch(cx);
        let mut this = Self {
            ctx,
            games: Vec::new(),
            failed: Vec::new(),
            owned: HashSet::new(),
            art: HashMap::new(),
            loaded: false,
            loading: false,
            hide_owned: true,
            console_list: Default::default(),
        };
        this.load(false, cx);
        this
    }

    /// The page was shown again: read the shelf again (the crate's
    /// one-hour disk cache makes this cheap while it is fresh).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(false, cx);
    }

    /// Reads the shelf on a background thread (feeds, library and art are
    /// all disk/network work). `force` forgets the cached feeds first, so
    /// Reload really reads the stores again.
    fn load(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let cache_dir = self.ctx.data_paths.offers_cache_dir();
        let paths = self.ctx.data_paths.clone();
        let region = heronite_offers::resolve_region("", Some(heronite_i18n::current().code()));
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_spawn(async move {
                    if force {
                        heronite_offers::clear_cache(&cache_dir);
                    }
                    let (games, failed) = heronite_offers::free_games(&cache_dir, region);
                    let owned = heronite_data::Library::load(&paths)
                        .map(|lib| lib.games.iter().map(|g| heronite_offers::sort_key(&g.title)).collect::<HashSet<_>>())
                        .unwrap_or_default();
                    let art_dir = cache_dir.join("art");
                    let mut art = HashMap::new();
                    for game in &games {
                        let Some(url) = game.image_url.as_deref() else { continue };
                        let file = art_dir.join(art_file_name(game, url));
                        if !file.exists() {
                            if let Some(bytes) = heronite_offers::fetch_art(url) {
                                let _ = std::fs::create_dir_all(&art_dir);
                                let _ = std::fs::write(&file, &bytes);
                            }
                        }
                        if file.exists() {
                            art.insert(game.id.clone(), file);
                        }
                    }
                    (games, failed, owned, art)
                })
                .await;
            this.update(cx, |this, cx| {
                let (games, failed, owned, art) = out;
                this.games = games;
                this.failed = failed;
                this.owned = owned;
                this.art = art;
                this.loading = false;
                this.loaded = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The shelf with the owned filter applied, in the crate's order
    /// (active first, then upcoming).
    fn visible(&self) -> Vec<&FreeGame> {
        self.games.iter().filter(|g| !self.hide_owned || !self.owned.contains(&heronite_offers::sort_key(&g.title))).collect()
    }

    fn open_claim(&mut self, game: &FreeGame, cx: &mut Context<Self>) {
        cx.open_url(&claim_target(game));
    }

    fn summary_line(&self, active: usize) -> String {
        if !self.loaded {
            return tr!("Reading the stores\u{2026}").to_string();
        }
        if active == 0 {
            return String::new();
        }
        trn!(active, "{n} game to claim", "{n} games to claim")
    }

    fn game_card(&self, game: &FreeGame, cx: &mut Context<Self>) -> AnyElement {
        let art: AnyElement = match self.art.get(&game.id) {
            Some(path) => div()
                .flex_none()
                .w(px(120.))
                .h(px(68.))
                .rounded(px(8.))
                .overflow_hidden()
                .bg(theme::ink_a(0.06))
                .child(img(path.clone()).size_full().object_fit(ObjectFit::Cover))
                .into_any_element(),
            None => div()
                .flex_none()
                .w(px(120.))
                .h(px(68.))
                .rounded(px(8.))
                .bg(theme::ink_a(0.06))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::SportsEsports, px(28.), theme::text_dim()))
                .into_any_element(),
        };
        let shown = game.clone();
        let claim = icon_action_button(
            SharedString::from(format!("offers-claim-{}", game.id)),
            if game.upcoming { ButtonKind::Glass } else { ButtonKind::Primary },
            Icon::OpenInNew,
            if game.upcoming { tr!("View") } else { tr!("Claim") },
            cx.listener(move |this, _, _, cx| this.open_claim(&shown, cx)),
        );
        let price = game.original_price.clone();
        let date = date_label(game);
        div()
            .w(px(308.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(theme::r_card()))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .when(game.upcoming, |d| d.opacity(0.82))
            .child(
                div().flex().gap(px(12.)).child(art).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(status_pill(tr!("Free"), theme::success()))
                                .child(tag_pill(game.store.display_name())),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .text_color(theme::text_primary())
                                .line_clamp(2)
                                .child(game.title.clone()),
                        ),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(
                                price.map(|p| {
                                    div().text_size(px(12.)).text_color(theme::text_dim()).line_through().child(p).into_any_element()
                                }),
                            )
                            .children(date.map(|d| div().text_size(px(12.)).text_color(theme::text_muted()).child(d).into_any_element())),
                    )
                    .child(claim),
            )
            .into_any_element()
    }

    fn shelf(&self, games: &[&FreeGame], cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_wrap().gap(px(14.));
        for game in games {
            row = row.child(self.game_card(game, cx));
        }
        row
    }

    fn render_body(&mut self, cx: &mut Context<Self>) -> Div {
        let visible = self.visible();
        let active: Vec<&FreeGame> = visible.iter().copied().filter(|g| !g.upcoming).collect();
        let upcoming: Vec<&FreeGame> = visible.iter().copied().filter(|g| g.upcoming).collect();
        let reload = icon_button_sm(
            "offers-reload",
            ButtonKind::Glass,
            Icon::Refresh,
            if self.loading { tr!("Reading\u{2026}") } else { tr!("Reload") },
            !self.loading,
            cx.listener(|this, _, _, cx| this.load(true, cx)),
        );
        let mut body = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div().flex_1().min_w_0().text_size(px(13.)).text_color(theme::text_muted()).child(self.summary_line(active.len())),
                    )
                    .child(reload),
            )
            .child(div().mt(px(14.)).child(card(vec![toggle_row(
                    "offers-hide-owned",
                    tr!("Hide games you already own"),
                    Some(tr!("Games in your Collection are not shown on the shelf")),
                    self.hide_owned,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.hide_owned = !this.hide_owned;
                    cx.notify();
                }))
                .into_any_element()])));
        if !self.failed.is_empty() && !self.games.is_empty() {
            body = body.child(
                div()
                    .mt(px(12.))
                    .text_size(px(13.))
                    .text_color(theme::warning())
                    .child(tr!("{sources} could not be read: showing the rest.", sources = self.failed.join(", "))),
            );
        }
        if !self.loaded {
            body = body.child(div().mt(px(14.)).child(card(vec![empty_row(tr!("Reading the stores\u{2026}")).into_any_element()])));
        } else if self.games.is_empty() {
            let text = if self.failed.is_empty() {
                tr!("No free games to claim right now. New giveaways appear here as the stores announce them.")
            } else {
                tr!("Could not read the stores. Check your connection and reload.")
            };
            body = body.child(div().mt(px(14.)).child(card(vec![empty_row(text).into_any_element()])));
        } else if visible.is_empty() {
            body = body.child(div().mt(px(14.)).child(card(vec![empty_row(tr!(
                    "Every game on the shelf is already in your Collection. Turn the switch off to see them all."
                ))
                .into_any_element()])));
        }
        if !active.is_empty() {
            body = body.child(caption(tr!("Free to claim"))).child(self.shelf(&active, cx));
        }
        if !upcoming.is_empty() {
            body = body.child(caption(tr!("Coming soon"))).child(self.shelf(&upcoming, cx));
        }
        body
    }
}

impl Render for OffersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(cx);
        }
        let body = self.render_body(cx);
        div()
            .size_full()
            .relative()
            .child(stores::sheet(
                "offers-page",
                Page::Offers,
                tr!("Free games to claim on Epic Games, Steam, GOG and itch.io. Claiming opens the store in your browser, where you are signed in."),
                cx,
                body,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::claim_target;
    use heronite_offers::{FreeGame, FreeStore};

    fn game(store: FreeStore, title: &str, claim_url: &str) -> FreeGame {
        FreeGame {
            id: "test".into(),
            title: title.into(),
            store,
            image_url: None,
            claim_url: claim_url.into(),
            original_price: None,
            ends_at: None,
            upcoming: false,
            steam_app_id: None,
            from_gamerpower: false,
        }
    }

    #[test]
    fn an_epic_mystery_game_opens_the_free_games_page() {
        // Epic's upcoming Mystery Games carry the slug "[]": no page of
        // their own exists yet.
        let g = game(FreeStore::Epic, "Mystery Game", "https://store.epicgames.com/en-US/p/[]");
        assert_eq!(claim_target(&g), "https://store.epicgames.com/en-US/free-games");
    }

    #[test]
    fn an_epic_game_keeps_its_feed_url() {
        let g = game(FreeStore::Epic, "Strange Antiquities", "https://store.epicgames.com/en-US/p/strange-antiquities");
        assert_eq!(claim_target(&g), "https://store.epicgames.com/en-US/p/strange-antiquities");
    }

    #[test]
    fn an_epic_game_without_a_slug_uses_the_store_url_builder() {
        // The data layer's own fallback for a missing slug is the
        // free-games page; a titled game opens its page instead.
        let g = game(FreeStore::Epic, "Some Game", "https://store.epicgames.com/en-US/free-games");
        assert_eq!(claim_target(&g), heronite_epic::util::epic_store_url("Some Game"));
    }

    #[test]
    fn other_stores_keep_their_feed_url() {
        let g = game(FreeStore::Steam, "Some Game", "https://store.steampowered.com/app/123");
        assert_eq!(claim_target(&g), "https://store.steampowered.com/app/123");
    }
}
