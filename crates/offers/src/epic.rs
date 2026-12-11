//! Epic Games giveaways from the store's own public catalog endpoint — the
//! same `freeGamesPromotions` payload the Epic Games Store web page reads.
//! No key, no login.
//!
//! Ported from Irori (https://github.com/irori-app/irori), crate
//! `irori-extras`, module `discounts::free` — GPL-3.0-only, the same license
//! as this workspace. The original fetches with reqwest; here the fetch uses
//! this workspace's blocking ureq client (see [`crate::http`]).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::cache::{cache_read, cache_write};
use crate::http::{get_bytes, percent_encode};
use crate::model::{DealsRegion, FreeGame, FreeStore};
use crate::CACHE_TTL;

const EPIC_FREE_URL: &str = "https://store-site-backend-static.ak.epicgames.com/freeGamesPromotions";
/// The promotions payload for the whole catalog is tens of KB; the cap is
/// only a guard against a runaway response.
const MAX_EPIC_BYTES: usize = 16 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
struct EpicResponse {
    data: Option<EpicData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EpicData {
    catalog: Option<EpicCatalog>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicCatalog {
    search_store: Option<EpicSearchStore>,
}

#[derive(Deserialize)]
struct EpicSearchStore {
    #[serde(default)]
    elements: Vec<EpicElement>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicElement {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    product_slug: Option<String>,
    #[serde(default)]
    url_slug: Option<String>,
    #[serde(default)]
    key_images: Vec<EpicImage>,
    #[serde(default)]
    catalog_ns: Option<EpicCatalogNs>,
    #[serde(default)]
    price: Option<EpicPrice>,
    #[serde(default)]
    promotions: Option<EpicPromotions>,
}

#[derive(Deserialize)]
struct EpicCatalogNs {
    #[serde(default)]
    mappings: Vec<EpicMapping>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicMapping {
    page_slug: Option<String>,
}

#[derive(Deserialize)]
struct EpicImage {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicPrice {
    total_price: Option<EpicTotalPrice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicTotalPrice {
    #[serde(default)]
    discount_price: i64,
    #[serde(default)]
    original_price: i64,
    fmt_price: Option<EpicFmtPrice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicFmtPrice {
    original_price: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicPromotions {
    #[serde(default)]
    promotional_offers: Vec<EpicOfferGroup>,
    #[serde(default)]
    upcoming_promotional_offers: Vec<EpicOfferGroup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicOfferGroup {
    #[serde(default)]
    promotional_offers: Vec<EpicOffer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicOffer {
    start_date: Option<String>,
    end_date: Option<String>,
    discount_setting: Option<EpicDiscountSetting>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EpicDiscountSetting {
    discount_percentage: Option<i64>,
}

fn pick_epic_image(images: &[EpicImage]) -> Option<String> {
    for preferred in ["OfferImageWide", "DieselStoreFrontWide", "Thumbnail", "DieselGameBox", "DieselGameBoxTall"] {
        if let Some(img) = images.iter().find(|i| i.kind == preferred && !i.url.is_empty()) {
            return Some(img.url.clone());
        }
    }
    images.iter().find(|i| !i.url.is_empty()).map(|i| i.url.clone())
}

fn epic_claim_url(el: &EpicElement) -> String {
    let slug = el
        .catalog_ns
        .as_ref()
        .and_then(|ns| ns.mappings.iter().find_map(|m| m.page_slug.as_deref()))
        .or(el.product_slug.as_deref())
        .or(el.url_slug.as_deref())
        .map(|s| s.trim_matches('/'))
        .filter(|s| !s.is_empty());
    match slug {
        Some(slug) => format!("https://store.epicgames.com/en-US/p/{slug}"),
        None => "https://store.epicgames.com/en-US/free-games".to_string(),
    }
}

/// Parse Epic Games' `freeGamesPromotions` JSON payload into active and
/// upcoming freebies. A game counts as free when a promotional offer has
/// `discountPercentage == 0` (Epic's encoding of "final price 0"); an active
/// entry also needs `discountPrice == 0`, so partial discounts never land
/// on the shelf. The `originalPrice` is *not* required: a revealed
/// "Mystery Game" runs at 0/0 for the whole giveaway (Epic hides its price
/// along with its name), so the active promotional offer itself is the
/// guard — always-free games carry no promotional offer and stay out.
pub fn parse_epic_free_games(bytes: &[u8]) -> Result<Vec<FreeGame>> {
    let parsed: EpicResponse = serde_json::from_slice(bytes).context("parsing Epic freeGamesPromotions")?;
    let elements = parsed.data.and_then(|d| d.catalog).and_then(|c| c.search_store).map(|s| s.elements).unwrap_or_default();

    let mut out = Vec::new();
    for el in elements {
        let Some(promos) = &el.promotions else {
            continue;
        };
        let active_offer = promos
            .promotional_offers
            .iter()
            .find_map(|g| g.promotional_offers.iter().find(|o| o.discount_setting.as_ref().and_then(|d| d.discount_percentage) == Some(0)));
        let upcoming_offer = promos
            .upcoming_promotional_offers
            .iter()
            .find_map(|g| g.promotional_offers.iter().find(|o| o.discount_setting.as_ref().and_then(|d| d.discount_percentage) == Some(0)));

        let total = el.price.as_ref().and_then(|p| p.total_price.as_ref());
        // No `original_price > 0` requirement: revealed Mystery Games are
        // listed at 0/0 while claimable (see the 2026-12-10 fixture).
        let is_free_now = active_offer.is_some() && total.is_some_and(|p| p.discount_price == 0);
        let (upcoming, date) = if is_free_now {
            (false, active_offer.and_then(|o| o.end_date.clone()))
        } else if let Some(up) = upcoming_offer {
            (true, up.start_date.clone().or_else(|| up.end_date.clone()))
        } else {
            continue;
        };
        if el.title.trim().is_empty() {
            continue;
        }
        let original_price = total
            .filter(|p| p.original_price > 0)
            .and_then(|p| p.fmt_price.as_ref())
            .and_then(|f| f.original_price.clone())
            .filter(|s| !s.trim().is_empty());

        out.push(FreeGame {
            id: format!("epic-free-{}", el.id),
            title: el.title.clone(),
            store: FreeStore::Epic,
            image_url: pick_epic_image(&el.key_images),
            claim_url: epic_claim_url(&el),
            original_price,
            ends_at: date,
            upcoming,
            steam_app_id: None,
            from_gamerpower: false,
        });
    }
    Ok(out)
}

/// Epic's current and upcoming free games for `region`, from the disk cache
/// in `cache_dir` while it is younger than an hour.
pub fn epic_free_games(cache_dir: &Path, region: &DealsRegion) -> Result<Vec<FreeGame>> {
    let cache = cache_dir.join(format!("epic-free-{}.json", region.code));
    if let Some(hit) = cache_read::<Vec<FreeGame>>(&cache, CACHE_TTL) {
        return Ok(hit);
    }
    let url = format!(
        "{EPIC_FREE_URL}?locale={}&country={}&allowCountries={}",
        percent_encode(region.locale),
        percent_encode(region.store_country),
        percent_encode(region.store_country),
    );
    let bytes = get_bytes(&url, FETCH_TIMEOUT, MAX_EPIC_BYTES)?;
    let games = parse_epic_free_games(&bytes)?;
    if let Err(e) = cache_write(&cache, &games) {
        log::debug!("caching Epic free games: {e}");
    }
    Ok(games)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The payload shape Irori's own parser tests use (from
    /// `crates/extras/src/discounts/tests.rs` in the Irori repo).
    #[test]
    fn parses_active_and_upcoming() {
        let epic = r#"{"data":{"Catalog":{"searchStore":{"elements":[
            {"id":"e1","title":"Free Now","keyImages":[{"type":"OfferImageWide","url":"https://e/1.jpg"}],
             "catalogNs":{"mappings":[{"pageSlug":"free-now"}]},
             "price":{"totalPrice":{"discountPrice":0,"originalPrice":1999,"fmtPrice":{"originalPrice":"$19.99"}}},
             "promotions":{"promotionalOffers":[{"promotionalOffers":[{"endDate":"2026-12-03T16:00:00Z","discountSetting":{"discountPercentage":0}}]}]}},
            {"id":"e2","title":"Next Week","keyImages":[],
             "productSlug":"next-week",
             "price":{"totalPrice":{"discountPrice":1999,"originalPrice":1999,"fmtPrice":{"originalPrice":"$19.99"}}},
             "promotions":{"upcomingPromotionalOffers":[{"promotionalOffers":[{"startDate":"2026-12-03T16:00:00Z","discountSetting":{"discountPercentage":0}}]}]}}
        ]}}}}"#;
        let list = parse_epic_free_games(epic.as_bytes()).unwrap();
        assert_eq!(list.len(), 2);
        assert!(!list[0].upcoming);
        assert_eq!(list[0].claim_url, "https://store.epicgames.com/en-US/p/free-now");
        assert_eq!(list[0].original_price.as_deref(), Some("$19.99"));
        assert_eq!(list[0].ends_at.as_deref(), Some("2026-12-03T16:00:00Z"));
        assert!(list[1].upcoming);
        assert_eq!(list[1].claim_url, "https://store.epicgames.com/en-US/p/next-week");
    }

    /// A real `freeGamesPromotions` response (US, captured 2026-12-09):
    /// twelve catalog elements of which exactly one is free now and one is
    /// an upcoming mystery game; a partial discount (TerraScape) and the
    /// full-price rest must not land on the shelf.
    #[test]
    fn parses_real_fixture() {
        let bytes = include_bytes!("../fixtures/epic-free-games.json");
        let games = parse_epic_free_games(bytes).unwrap();
        assert_eq!(games.len(), 2);

        let active = &games[0];
        assert_eq!(active.title, "Strange Antiquities");
        assert_eq!(active.store, FreeStore::Epic);
        assert!(!active.upcoming);
        assert_eq!(active.claim_url, "https://store.epicgames.com/en-US/p/strange-antiquities-e37660");
        assert_eq!(active.original_price.as_deref(), Some("$17.99"));
        assert_eq!(active.ends_at.as_deref(), Some("2026-12-10T16:00:00.000Z"));
        assert!(active.image_url.as_deref().unwrap_or_default().contains("strange-antiquities"));

        let next = &games[1];
        assert_eq!(next.title, "Mystery Game 1 - Holiday Sale 2026");
        assert!(next.upcoming);
        assert_eq!(next.ends_at.as_deref(), Some("2026-12-10T16:00:00.000Z"));
    }

    /// A real `freeGamesPromotions` response (US, captured 2026-12-10,
    /// during the Holiday Sale): the revealed Mystery Game 1, "Skull and
    /// Bones Deluxe Edition", is claimable even though Epic lists it at
    /// `originalPrice: 0, discountPrice: 0` — its active promotional offer
    /// (100 % off until 2026-12-17) is what counts. Mystery Game 2 is the
    /// upcoming one; the partial discounts and full-price rest stay out.
    #[test]
    fn parses_real_fixture_with_revealed_mystery_game() {
        let bytes = include_bytes!("../fixtures/epic-free-games-2026-12-10.json");
        let games = parse_epic_free_games(bytes).unwrap();
        assert_eq!(games.len(), 2);

        let active = games.iter().find(|g| g.title == "Skull and Bones Deluxe Edition").expect("revealed mystery game is on the shelf");
        assert_eq!(active.store, FreeStore::Epic);
        assert!(!active.upcoming);
        // No `pageSlug` mapping: the URL is built from `productSlug`.
        assert_eq!(active.claim_url, "https://store.epicgames.com/en-US/p/skull-and-bones--deluxe-edition");
        // Priced 0/0 by Epic: no original price to strike through.
        assert_eq!(active.original_price, None);
        assert_eq!(active.ends_at.as_deref(), Some("2026-12-17T16:00:00.000Z"));
        assert!(active.image_url.as_deref().unwrap_or_default().contains("cdn1.epicgames.com/offer/0c05e0889c3e42a4be1d81077d6e653a"));

        let next = games.iter().find(|g| g.title.starts_with("Mystery Game 2")).expect("next mystery game is on the shelf");
        assert!(next.upcoming);
        assert_eq!(next.ends_at.as_deref(), Some("2026-12-17T16:00:00.000Z"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_epic_free_games(b"not json").is_err());
        assert_eq!(parse_epic_free_games(b"{}").unwrap().len(), 0);
    }
}
