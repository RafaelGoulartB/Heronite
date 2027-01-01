//! Discovering the games Epic currently gives away: the static free-games
//! feed plus the store's own GraphQL listing (the feed alone misses some
//! offers), merged and filtered down to real, currently-free games.

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};

use super::http::{Http, Request};
use super::model::{Discovery, FreeGame};

pub(super) const STORE_UA: &str = "EpicGamesLauncher/2 (+https://store.epicgames.com)";
pub(super) const DEFAULT_LOCALE: &str = "en-US";

const FREE_GAMES_URL: &str = "https://store-site-backend-static-ipv4.ak.epicgames.com/freeGamesPromotions";
const STORE_GRAPHQL_URL: &str = "https://store.epicgames.com/graphql";
const SALES_PAGE_SIZE: usize = 40;
const MAX_SALES_PAGES: usize = 5;
const PLACEHOLDER_SELLER_ID: &str = "o-ufmrk5furrrxgsp5tdngefzt5rxdcn";
const PLACEHOLDER_SELLER_NAME: &str = "epic dev test account";
const MAX_EFFECTIVE_AHEAD_DAYS: i64 = 5 * 365;

/// Current lowest price of an offer, re-checked right before claiming.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriceInfo {
    pub id: String,
    pub title: String,
    pub offer_type: String,
    pub code_only: bool,
    pub original_price: i64,
    pub discount_price: i64,
    pub currency: String,
}

pub(super) const SEARCH_STORE_QUERY: &str = r#"query searchStoreQuery($start: Int!, $country: String!, $locale: String!, $allowCountries: String!) {
  Catalog {
    searchStore(onSale: true, priceRange: "[0, 0]", sortBy: "currentPrice", sortDir: "ASC", count: 40, start: $start, country: $country, locale: $locale, allowCountries: $allowCountries) {
      elements {
        id namespace title description offerType isCodeRedemptionOnly
        seller { id name }
        keyImages { type url }
        categories { path }
        catalogNs { mappings { pageSlug pageType } }
        offerMappings { pageSlug pageType }
        price(country: $country) {
          totalPrice { originalPrice discountPrice discount voucherDiscount currencyCode }
          lineOffers { appliedRules { startDate endDate discountSetting { discountType discountPercentage } } }
        }
      }
      paging { count total }
    }
  }
}"#;

pub(super) const CATALOG_OFFER_QUERY: &str = r#"query catalogOfferQuery($namespace: String!, $id: String!, $country: String!) {
  Catalog {
    catalogOffer(namespace: $namespace, id: $id) {
      id title offerType isCodeRedemptionOnly
      price(country: $country) { totalPrice { originalPrice discountPrice currencyCode } }
    }
  }
}"#;

/// Runs an unauthenticated store GraphQL query and returns its `data`.
pub(super) fn graphql(http: &dyn Http, operation: &str, query: &str, variables: Value) -> Result<Value> {
    let request = Request::post_json(
        STORE_GRAPHQL_URL,
        vec![("Accept", "application/json".to_string()), ("User-Agent", STORE_UA.to_string())],
        json!({"operationName": operation, "query": query, "variables": variables}),
    );
    let (status, text) = http.send(request)?;
    if status != 200 {
        bail!("Store GraphQL {operation}: HTTP {status}");
    }
    let doc: Value = serde_json::from_str(&text).with_context(|| format!("Store GraphQL {operation}: invalid JSON"))?;
    if let Some(errors) = doc.get("errors").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let detail = errors
            .iter()
            .filter_map(|e| e.get("message").and_then(Value::as_str))
            .filter(|m| !m.trim().is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        let detail = if detail.is_empty() { "unknown GraphQL error".to_string() } else { detail };
        bail!("Store GraphQL error: {detail}");
    }
    match doc.get("data") {
        Some(data) if !data.is_null() => Ok(data.clone()),
        _ => bail!("Store GraphQL response missing data ({operation})"),
    }
}

/// `parse_date` for Epic's ISO timestamps (`2027-01-09T01:28:00.000Z`).
fn parse_date(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let raw = first_string(value).trim();
    if raw.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(raw).ok().map(|d| d.with_timezone(&Utc))
}

fn first_string(value: Option<&Value>) -> &str {
    match value {
        Some(Value::String(s)) => s.as_str(),
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).find(|s| !s.trim().is_empty()).unwrap_or(""),
        _ => "",
    }
}

/// `/p/foo-bar/home/` -> `foo-bar` (the store page slug).
fn normalize_slug(value: &str) -> String {
    let mut s = value.trim();
    if s.is_empty() || matches!(s, "[]" | "null" | "undefined") {
        return String::new();
    }
    s = s.trim_end_matches('/');
    if let Some(stripped) = s.strip_suffix("/home") {
        s = stripped;
    }
    s = s.trim_matches('/');
    if s.len() >= 2 && s[..2].eq_ignore_ascii_case("p/") {
        s = &s[2..];
    }
    s.split('/').next().unwrap_or("").trim().to_string()
}

fn mapping_slug(mappings: Option<&Vec<Value>>, page_type: &str) -> String {
    let Some(mappings) = mappings else { return String::new() };
    for mapping in mappings {
        let kind = mapping.get("pageType").and_then(Value::as_str).unwrap_or("");
        if !kind.eq_ignore_ascii_case(page_type) {
            continue;
        }
        let slug = normalize_slug(first_string(mapping.get("pageSlug")));
        if !slug.is_empty() {
            return slug;
        }
    }
    String::new()
}

fn offer_slug(el: &Value) -> String {
    let offer = el.get("offerMappings").and_then(Value::as_array);
    let catalog = el.pointer("/catalogNs/mappings").and_then(Value::as_array);
    let candidates = [
        mapping_slug(offer, "producthome"),
        mapping_slug(catalog, "producthome"),
        mapping_slug(offer, "offer"),
        mapping_slug(catalog, "offer"),
        normalize_slug(first_string(el.get("productSlug"))),
        normalize_slug(first_string(el.get("urlSlug"))),
    ];
    candidates.into_iter().find(|s| !s.is_empty()).unwrap_or_default()
}

fn is_mobile_slug(slug: &str) -> bool {
    let slug = slug.to_ascii_lowercase();
    slug.contains("-android-") || slug.contains("-ios-")
}

fn is_vaulted(el: &Value) -> bool {
    el.get("categories")
        .and_then(Value::as_array)
        .is_some_and(|cats| cats.iter().any(|c| first_string(c.get("path")).trim().eq_ignore_ascii_case("freegames/vaulted")))
}

fn placeholder_seller(el: &Value) -> bool {
    let Some(seller) = el.get("seller") else { return false };
    let id = seller.get("id").and_then(Value::as_str).unwrap_or("");
    let name = seller.get("name").and_then(Value::as_str).unwrap_or("");
    id.eq_ignore_ascii_case(PLACEHOLDER_SELLER_ID) || name.to_ascii_lowercase().contains(PLACEHOLDER_SELLER_NAME)
}

fn effective_too_far(el: &Value, now: DateTime<Utc>) -> bool {
    parse_date(el.get("effectiveDate")).is_some_and(|d| d > now + Duration::days(MAX_EFFECTIVE_AHEAD_DAYS))
}

fn common_candidate(el: &Value, now: DateTime<Utc>) -> bool {
    if first_string(el.get("title")).trim().is_empty() {
        return false;
    }
    let offer_type = first_string(el.get("offerType")).to_ascii_uppercase();
    if offer_type.is_empty() || matches!(offer_type.as_str(), "OTHERS" | "DLC" | "ADD_ON") {
        return false;
    }
    if el.get("isCodeRedemptionOnly").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    let slug = offer_slug(el);
    if slug.is_empty() || is_mobile_slug(&slug) {
        return false;
    }
    if is_vaulted(el) || placeholder_seller(el) || effective_too_far(el, now) {
        return false;
    }
    true
}

fn is_free_rule(discount_setting: Option<&Value>) -> bool {
    let Some(setting) = discount_setting else { return true };
    let kind = setting.get("discountType").and_then(Value::as_str).unwrap_or("");
    if !(kind.is_empty() || kind.eq_ignore_ascii_case("PERCENTAGE")) {
        return false;
    }
    match setting.get("discountPercentage") {
        None | Some(Value::Null) => true,
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().map(|f| f == 0.0).unwrap_or(false),
        _ => false,
    }
}

/// The total-price object of an offer looks free right now.
fn price_is_free(el: &Value) -> bool {
    let Some(total) = el.pointer("/price/totalPrice").filter(|v| v.is_object()) else { return false };
    let Some(discount_price) = total.get("discountPrice").and_then(Value::as_i64) else { return false };
    let original = total.get("originalPrice").and_then(Value::as_i64).unwrap_or(0);
    if discount_price != 0 || original <= 0 {
        return false;
    }
    if let Some(discount) = total.get("discount") {
        if discount.as_i64() != Some(original) {
            return false;
        }
    }
    let voucher = match total.get("voucherDiscount") {
        None | Some(Value::Null) => 0,
        Some(v) => v.as_i64().unwrap_or(1),
    };
    voucher <= 0
}

fn promo_group_window(el: &Value, key: &str, now: DateTime<Utc>, upcoming: bool) -> Option<(Option<String>, Option<String>)> {
    let groups = el.get("promotions")?.get(key)?.as_array()?;
    let mut best: Option<(DateTime<Utc>, Option<String>, Option<String>)> = None;
    for group in groups {
        let Some(offers) = group.get("promotionalOffers").and_then(Value::as_array) else { continue };
        for offer in offers {
            if !is_free_rule(offer.get("discountSetting")) {
                continue;
            }
            let start_raw = first_string(offer.get("startDate")).trim();
            let end_raw = first_string(offer.get("endDate")).trim();
            let start = parse_date(offer.get("startDate"));
            let end = parse_date(offer.get("endDate"));
            let (key_date, start_out, end_out) = if upcoming {
                let start = start?;
                if start <= now {
                    continue;
                }
                // The soonest upcoming window.
                if best.as_ref().is_some_and(|(d, _, _)| *d <= start) {
                    continue;
                }
                (start, (!start_raw.is_empty()).then(|| start_raw.to_string()), (!end_raw.is_empty()).then(|| end_raw.to_string()))
            } else {
                if start.is_some_and(|s| s > now) {
                    continue;
                }
                let end = end?;
                if end <= now {
                    continue;
                }
                // The latest active window.
                if best.as_ref().is_some_and(|(d, _, _)| *d >= end) {
                    continue;
                }
                (end, (!start_raw.is_empty()).then(|| start_raw.to_string()), (!end_raw.is_empty()).then(|| end_raw.to_string()))
            };
            let _ = end;
            best = Some((key_date, start_out, end_out));
        }
    }
    best.map(|(_, start, end)| (start, end))
}

fn applied_rules(el: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    if let Some(lines) = el.pointer("/price/lineOffers").and_then(Value::as_array) {
        for line in lines {
            if let Some(rules) = line.get("appliedRules").and_then(Value::as_array) {
                out.extend(rules.iter());
            }
        }
    }
    out
}

fn sales_window(el: &Value, now: DateTime<Utc>) -> Option<Option<String>> {
    let rules = applied_rules(el);
    if rules.is_empty() {
        return Some(None);
    }
    let mut latest: Option<(DateTime<Utc>, String)> = None;
    for rule in rules {
        if !is_free_rule(rule.get("discountSetting")) {
            continue;
        }
        let Some(end) = parse_date(rule.get("endDate")) else { continue };
        if end <= now {
            continue;
        }
        let raw = first_string(rule.get("endDate")).trim().to_string();
        if latest.as_ref().is_none_or(|(d, _)| end > *d) {
            latest = Some((end, raw));
        }
    }
    latest.map(|(_, raw)| Some(raw))
}

fn pick_image(el: &Value, types: &[&str]) -> Option<String> {
    let images = el.get("keyImages")?.as_array()?;
    for wanted in types {
        for image in images {
            let kind = image.get("type").and_then(Value::as_str).unwrap_or("");
            if kind.eq_ignore_ascii_case(wanted) {
                let url = image.get("url").and_then(Value::as_str).unwrap_or("");
                if !url.trim().is_empty() {
                    return Some(url.to_string());
                }
            }
        }
    }
    None
}

fn game_from(el: &Value, slug: &str, start: Option<String>, end: Option<String>, locale: &str) -> FreeGame {
    let total = el.pointer("/price/totalPrice");
    let original_price = total.and_then(|t| t.get("originalPrice")).and_then(Value::as_i64).unwrap_or(0);
    let currency = total.map(|t| first_string(t.get("currencyCode")).to_string()).unwrap_or_default();
    let locale = if locale.is_empty() { DEFAULT_LOCALE } else { locale };
    FreeGame {
        id: first_string(el.get("id")).trim().to_string(),
        namespace: first_string(el.get("namespace")).trim().to_string(),
        title: first_string(el.get("title")).trim().to_string(),
        offer_type: first_string(el.get("offerType")).trim().to_ascii_uppercase(),
        seller: first_string(el.pointer("/seller/name")).trim().to_string(),
        slug: slug.to_string(),
        url: format!("https://store.epicgames.com/{locale}/p/{slug}"),
        image: pick_image(el, &["OfferImageTall", "DieselStoreFrontTall", "Thumbnail", "OfferImageWide", "DieselStoreFrontWide"]),
        wide_image: pick_image(el, &["OfferImageWide", "DieselStoreFrontWide", "OfferImageTall", "DieselStoreFrontTall", "Thumbnail"]),
        original_price,
        currency,
        start_date: start,
        end_date: end,
    }
}

fn parse_feed(payload: &Value, now: DateTime<Utc>, locale: &str) -> Result<(Vec<FreeGame>, Vec<FreeGame>)> {
    let elements = payload
        .pointer("/data/Catalog/searchStore/elements")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Unexpected free games feed response: missing elements array"))?;
    let mut active = Vec::new();
    let mut upcoming = Vec::new();
    for el in elements {
        if !common_candidate(el, now) {
            continue;
        }
        if let Some(total) = el.pointer("/price/totalPrice") {
            let original = total.get("originalPrice").and_then(Value::as_i64).unwrap_or(0);
            if original > 0 && !price_is_free(el) {
                continue;
            }
        }
        let slug = offer_slug(el);
        if let Some((start, end)) = promo_group_window(el, "promotionalOffers", now, false) {
            active.push(game_from(el, &slug, start, end, locale));
        } else if let Some((start, end)) = promo_group_window(el, "upcomingPromotionalOffers", now, true) {
            upcoming.push(game_from(el, &slug, start, end, locale));
        }
    }
    Ok((active, upcoming))
}

fn parse_sales(elements: &[Value], now: DateTime<Utc>, locale: &str) -> Vec<FreeGame> {
    let mut active = Vec::new();
    for el in elements {
        if !common_candidate(el, now) || !price_is_free(el) {
            continue;
        }
        let Some(end) = sales_window(el, now) else { continue };
        let slug = offer_slug(el);
        active.push(game_from(el, &slug, None, end, locale));
    }
    active
}

fn merge_missing(dst: &mut FreeGame, src: &FreeGame) {
    let fill_text = |dst: &mut String, src: &str| {
        if dst.is_empty() && !src.is_empty() {
            *dst = src.to_string();
        }
    };
    fill_text(&mut dst.title, &src.title);
    fill_text(&mut dst.offer_type, &src.offer_type);
    fill_text(&mut dst.seller, &src.seller);
    fill_text(&mut dst.slug, &src.slug);
    fill_text(&mut dst.url, &src.url);
    fill_text(&mut dst.currency, &src.currency);
    if dst.image.is_none() {
        dst.image = src.image.clone();
    }
    if dst.wide_image.is_none() {
        dst.wide_image = src.wide_image.clone();
    }
    if dst.original_price == 0 {
        dst.original_price = src.original_price;
    }
    if dst.start_date.is_none() {
        dst.start_date = src.start_date.clone();
    }
    if dst.end_date.is_none() {
        dst.end_date = src.end_date.clone();
    }
}

fn merge_games(feed_active: Vec<FreeGame>, feed_upcoming: Vec<FreeGame>, sales: Vec<FreeGame>) -> (Vec<FreeGame>, Vec<FreeGame>) {
    let mut active: Vec<FreeGame> = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for game in feed_active.into_iter().chain(sales) {
        let key = game.id.to_ascii_lowercase();
        if let Some(&index) = seen.get(&key) {
            merge_missing(&mut active[index], &game);
        } else {
            seen.insert(key, active.len());
            active.push(game);
        }
    }
    let mut upcoming: Vec<FreeGame> = Vec::new();
    let mut seen_upcoming: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for game in feed_upcoming {
        let key = game.id.to_ascii_lowercase();
        if seen.contains_key(&key) {
            continue;
        }
        if let Some(&index) = seen_upcoming.get(&key) {
            merge_missing(&mut upcoming[index], &game);
        } else {
            seen_upcoming.insert(key, upcoming.len());
            upcoming.push(game);
        }
    }
    (active, upcoming)
}

fn fetch_feed(http: &dyn Http, country: &str, locale: &str, now: DateTime<Utc>) -> Result<(Vec<FreeGame>, Vec<FreeGame>)> {
    let mut url = url::Url::parse(FREE_GAMES_URL)?;
    url.query_pairs_mut().append_pair("locale", locale).append_pair("country", country).append_pair("allowCountries", country);
    let request = Request::get(url.to_string(), vec![("Accept", "application/json".to_string()), ("User-Agent", STORE_UA.to_string())]);
    let (status, text) = http.send(request)?;
    if status != 200 {
        bail!("Free games feed: HTTP {status}");
    }
    let payload: Value = serde_json::from_str(&text).context("Free games feed: invalid JSON")?;
    parse_feed(&payload, now, locale)
}

fn fetch_sales(http: &dyn Http, country: &str, locale: &str, now: DateTime<Utc>) -> Result<Vec<FreeGame>> {
    let mut elements = Vec::new();
    for page in 0..MAX_SALES_PAGES {
        let start = page * SALES_PAGE_SIZE;
        let data = graphql(
            http,
            "searchStoreQuery",
            SEARCH_STORE_QUERY,
            json!({"start": start, "country": country, "locale": locale, "allowCountries": country}),
        )?;
        let search =
            data.pointer("/Catalog/searchStore").ok_or_else(|| anyhow!("Unexpected store response: missing Catalog.searchStore"))?;
        let page_elements = search
            .get("elements")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("Unexpected store response: missing Catalog.searchStore.elements array"))?;
        elements.extend(page_elements.iter().cloned());
        let total = search.pointer("/paging/total").and_then(Value::as_i64).unwrap_or(0);
        if page_elements.len() < SALES_PAGE_SIZE || (total > 0 && elements.len() as i64 >= total) {
            break;
        }
    }
    Ok(parse_sales(&elements, now, locale))
}

/// Runs both discovery sources; fails only when both fail.
pub(super) fn discover(http: &dyn Http, country: &str, locale: &str, now: DateTime<Utc>) -> Result<Discovery> {
    let feed = fetch_feed(http, country, locale, now);
    let sales = fetch_sales(http, country, locale, now);
    let mut errors = Vec::new();
    let (feed_active, feed_upcoming) = match feed {
        Ok(pair) => pair,
        Err(err) => {
            errors.push(format!("Free games feed failed: {err}"));
            (Vec::new(), Vec::new())
        }
    };
    let sales_games = match sales {
        Ok(games) => games,
        Err(err) => {
            errors.push(format!("Store sales query failed: {err}"));
            Vec::new()
        }
    };
    if errors.len() == 2 {
        bail!("Free games discovery failed: {}", errors.join("; "));
    }
    let (active, upcoming) = merge_games(feed_active, feed_upcoming, sales_games);
    Ok(Discovery { active, upcoming, errors })
}

/// Parses a `catalogOfferQuery` response (price re-check before claiming).
pub(super) fn parse_offer_price(data: &Value) -> Result<PriceInfo> {
    let offer =
        data.pointer("/Catalog/catalogOffer").filter(|v| v.is_object()).ok_or_else(|| anyhow!("Offer price query returned no offer"))?;
    let total =
        offer.pointer("/price/totalPrice").filter(|v| v.is_object()).ok_or_else(|| anyhow!("Offer price query returned no price"))?;
    Ok(PriceInfo {
        id: first_string(offer.get("id")).to_string(),
        title: first_string(offer.get("title")).to_string(),
        offer_type: first_string(offer.get("offerType")).to_string(),
        code_only: offer.get("isCodeRedemptionOnly").and_then(Value::as_bool).unwrap_or(false),
        original_price: total.get("originalPrice").and_then(Value::as_i64).unwrap_or(0),
        discount_price: total.get("discountPrice").and_then(Value::as_i64).unwrap_or(0),
        currency: first_string(total.get("currencyCode")).to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freegames::http::{Body, Fake};
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap()
    }

    fn offer(id: &str, title: &str, slug: &str) -> Value {
        json!({
            "id": id,
            "namespace": format!("ns-{id}"),
            "title": title,
            "offerType": "BASE_GAME",
            "isCodeRedemptionOnly": false,
            "seller": {"id": "seller-1", "name": "Studio"},
            "categories": [{"path": "games/edition/base"}, {"path": "games"}],
            "offerMappings": [{"pageType": "productHome", "pageSlug": slug}],
            "keyImages": [
                {"type": "OfferImageWide", "url": format!("https://cdn.test/{id}-wide.jpg")},
                {"type": "OfferImageTall", "url": format!("https://cdn.test/{id}-tall.jpg")},
            ],
            "price": {
                "totalPrice": {"originalPrice": 499, "discountPrice": 0, "discount": 499, "voucherDiscount": 0, "currencyCode": "USD"},
                "lineOffers": [{"appliedRules": [
                    {"startDate": "2026-12-20T00:00:00.000Z", "endDate": "2027-01-05T00:00:00.000Z",
                     "discountSetting": {"discountType": "PERCENTAGE", "discountPercentage": 0}}
                ]}]
            }
        })
    }

    fn feed_offer(id: &str, title: &str, slug: &str, promo_key: &str, start: &str, end: &str) -> Value {
        let mut v = offer(id, title, slug);
        v.as_object_mut().unwrap().remove("price");
        v["promotions"] = json!({
            promo_key: [{"promotionalOffers": [
                {"startDate": start, "endDate": end, "discountSetting": {"discountType": "PERCENTAGE", "discountPercentage": 0}}
            ]}]
        });
        v
    }

    fn gql(elements: Vec<Value>, total: usize) -> String {
        json!({"data": {"Catalog": {"searchStore": {"elements": elements, "paging": {"count": elements.len(), "total": total}}}}})
            .to_string()
    }

    fn feed(elements: Vec<Value>) -> String {
        json!({"data": {"Catalog": {"searchStore": {"elements": elements}}}}).to_string()
    }

    #[test]
    fn merges_feed_and_store_sales_and_drops_offers_that_are_not_free_games() {
        let mut feed_game =
            feed_offer("a", "Alpha", "/p/alpha/home/", "promotionalOffers", "2026-12-28T00:00:00.000Z", "2027-01-04T00:00:00.000Z");
        // Feed has no price: the store listing fills it in.
        feed_game["description"] = json!("desc");
        let upcoming =
            feed_offer("u", "Upcoming", "upcoming", "upcomingPromotionalOffers", "2027-01-08T00:00:00.000Z", "2027-01-15T00:00:00.000Z");

        let mut dlc = feed_offer("dlc", "DLC", "dlc-slug", "promotionalOffers", "2026-12-28T00:00:00.000Z", "2027-01-04T00:00:00.000Z");
        dlc["offerType"] = json!("DLC");
        let mut vaulted =
            feed_offer("vault", "Vaulted", "vaulted", "promotionalOffers", "2026-12-28T00:00:00.000Z", "2027-01-04T00:00:00.000Z");
        vaulted["categories"] = json!([{"path": "freegames/vaulted"}]);
        let mut placeholder = feed_offer("dev", "Dev", "dev", "promotionalOffers", "2026-12-28T00:00:00.000Z", "2027-01-04T00:00:00.000Z");
        placeholder["seller"] = json!({"id": "o-ufmrk5furrrxgsp5tdngefzt5rxdcn", "name": "Epic Dev Test Account"});
        let mut far = feed_offer("far", "Far", "far", "promotionalOffers", "2026-12-28T00:00:00.000Z", "2027-01-04T00:00:00.000Z");
        far["effectiveDate"] = json!("2035-01-01T00:00:00.000Z");
        let mut mobile =
            feed_offer("mob", "Mobile", "game-android-slug", "promotionalOffers", "2026-12-28T00:00:00.000Z", "2027-01-04T00:00:00.000Z");
        mobile["offerMappings"] = json!([{"pageType": "productHome", "pageSlug": "thing-ios-x"}]);
        let expired = feed_offer("old", "Old", "old", "promotionalOffers", "2026-12-01T00:00:00.000Z", "2026-12-20T00:00:00.000Z");

        let alpha_sale = offer("a", "Alpha Store", "/p/alpha/home/");
        let beta = offer("b", "Beta", "beta-slug");
        let mut gamma = offer("c", "Gamma", "gamma");
        gamma["offerMappings"] = json!([]);
        gamma["catalogNs"] = json!({"mappings": [{"pageType": "offer", "pageSlug": "p/gamma-page"}]});

        let mut paid = offer("paid", "Paid", "paid");
        paid["price"]["totalPrice"] =
            json!({"originalPrice": 999, "discountPrice": 499, "discount": 500, "voucherDiscount": 0, "currencyCode": "USD"});
        let mut voucher = offer("voucher", "Voucher", "voucher");
        voucher["price"]["totalPrice"]["voucherDiscount"] = json!(500);
        let mut addon = offer("addon", "Addon", "addon");
        addon["offerType"] = json!("ADD_ON");
        let mut others = offer("others", "Others", "others");
        others["offerType"] = json!("OTHERS");
        let mut code_only = offer("code", "Code", "code");
        code_only["isCodeRedemptionOnly"] = json!(true);
        let mut no_rule_end = offer("rule", "Rule", "rule");
        no_rule_end["price"]["lineOffers"] = json!([{"appliedRules": [
            {"endDate": "2027-01-05T00:00:00.000Z", "discountSetting": {"discountType": "PERCENTAGE", "discountPercentage": 25}}
        ]}]);
        let mut free_without_rules = offer("norule", "No Rule", "norule");
        free_without_rules["price"]["lineOffers"] = json!([]);
        let no_slug = {
            let mut v = offer("noslug", "No Slug", "x");
            v["offerMappings"] = json!([]);
            v.as_object_mut().unwrap().remove("productSlug");
            v
        };

        let fake = Fake::new(&[
            (200, &feed(vec![feed_game, upcoming, dlc, vaulted, placeholder, far, mobile, expired])),
            (
                200,
                &gql(vec![alpha_sale, beta, gamma, paid, voucher, addon, others, code_only, no_rule_end, free_without_rules, no_slug], 11),
            ),
        ]);
        let found = discover(&fake, "US", "en-US", now()).unwrap();
        assert!(found.errors.is_empty());
        let ids: Vec<&str> = found.active.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c", "norule"]);
        assert_eq!(found.upcoming.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), vec!["u"]);

        let alpha = &found.active[0];
        assert_eq!(alpha.title, "Alpha", "feed title wins over the store listing");
        assert_eq!(alpha.seller, "Studio");
        assert_eq!(alpha.slug, "alpha");
        assert_eq!(alpha.url, "https://store.epicgames.com/en-US/p/alpha");
        assert_eq!(alpha.original_price, 499, "price filled in from the store listing");
        assert_eq!(alpha.currency, "USD");
        assert_eq!(alpha.end_date.as_deref(), Some("2027-01-04T00:00:00.000Z"));
        assert_eq!(alpha.image.as_deref(), Some("https://cdn.test/a-tall.jpg"));
        assert_eq!(alpha.wide_image.as_deref(), Some("https://cdn.test/a-wide.jpg"));

        let gamma = &found.active[2];
        assert_eq!(gamma.slug, "gamma-page", "falls back to the catalog mapping and strips p/");
        let norule = &found.active[3];
        assert_eq!(norule.slug, "norule");
        assert_eq!(norule.start_date, None);

        let up = &found.upcoming[0];
        assert_eq!(up.slug, "upcoming");
        assert_eq!(up.start_date.as_deref(), Some("2027-01-08T00:00:00.000Z"));

        let sent = fake.sent();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].method, "GET");
        assert!(sent[0].url.starts_with("https://store-site-backend-static-ipv4.ak.epicgames.com/freeGamesPromotions?"));
        assert!(sent[0].url.contains("locale=en-US"));
        assert!(sent[0].url.contains("country=US"));
        assert!(sent[0].url.contains("allowCountries=US"));
        let ua = sent[0].headers.iter().find(|(k, _)| *k == "User-Agent").unwrap();
        assert_eq!(ua.1, STORE_UA);
        assert_eq!(sent[1].method, "POST");
        assert_eq!(sent[1].url, STORE_GRAPHQL_URL);
        match &sent[1].body {
            Body::Json(body) => {
                assert_eq!(body["operationName"], "searchStoreQuery");
                assert_eq!(body["variables"]["start"], 0);
                assert_eq!(body["variables"]["country"], "US");
                assert_eq!(body["variables"]["locale"], "en-US");
                assert_eq!(body["variables"]["allowCountries"], "US");
            }
            other => panic!("unexpected body {other:?}"),
        }
    }

    #[test]
    fn sales_pages_follow_start_offsets_until_total_is_reached() {
        let first: Vec<Value> = (0..40).map(|i| offer(&format!("g{i}"), &format!("Game {i}"), &format!("game-{i}"))).collect();
        let second = vec![offer("last", "Last", "last")];
        let fake = Fake::new(&[(200, &feed(vec![])), (200, &gql(first, 41)), (200, &gql(second, 41))]);
        let found = discover(&fake, "US", "en-US", now()).unwrap();
        assert_eq!(found.active.len(), 41);
        let sent = fake.sent();
        assert_eq!(sent.len(), 3);
        let starts: Vec<i64> = sent[1..]
            .iter()
            .map(|req| match &req.body {
                Body::Json(body) => body["variables"]["start"].as_i64().unwrap(),
                other => panic!("unexpected body {other:?}"),
            })
            .collect();
        assert_eq!(starts, vec![0, 40]);
    }

    #[test]
    fn a_full_page_matching_the_total_does_not_fetch_another() {
        let first: Vec<Value> = (0..40).map(|i| offer(&format!("g{i}"), &format!("Game {i}"), &format!("game-{i}"))).collect();
        let fake = Fake::new(&[(200, &feed(vec![])), (200, &gql(first, 40))]);
        let found = discover(&fake, "US", "en-US", now()).unwrap();
        assert_eq!(found.active.len(), 40);
        assert_eq!(fake.sent().len(), 2);
    }

    #[test]
    fn one_failing_source_still_returns_the_other_with_an_error_note() {
        let fake = Fake::new(&[(503, "down"), (200, &gql(vec![offer("b", "Beta", "beta")], 1))]);
        let found = discover(&fake, "US", "en-US", now()).unwrap();
        assert_eq!(found.active.len(), 1);
        assert_eq!(found.errors.len(), 1);
        assert!(found.errors[0].contains("Free games feed failed"));
        assert!(found.errors[0].contains("HTTP 503"));
    }

    #[test]
    fn both_sources_failing_is_an_error_naming_both() {
        let fake = Fake::new(&[(503, "down"), (403, "blocked")]);
        let err = discover(&fake, "US", "en-US", now()).unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("Free games discovery failed"));
        assert!(text.contains("Free games feed failed"));
        assert!(text.contains("Store sales query failed"));
        assert!(text.contains("HTTP 403"));
    }

    #[test]
    fn graphql_errors_and_missing_data_are_reported() {
        let fake = Fake::new(&[(200, r#"{"errors":[{"message":"first"},{"message":"second"}]}"#)]);
        let err = graphql(&fake, "searchStoreQuery", "query {}", json!({})).unwrap_err();
        assert!(format!("{err:#}").contains("Store GraphQL error: first; second"));

        let fake = Fake::new(&[(200, r#"{"errors":[{"message":"boom"}]}"#)]);
        let err = graphql(&fake, "searchStoreQuery", "query {}", json!({})).unwrap_err();
        assert!(format!("{err:#}").contains("boom"));

        let fake = Fake::new(&[(200, r#"{"data":null}"#)]);
        let err = graphql(&fake, "searchStoreQuery", "query {}", json!({})).unwrap_err();
        assert!(format!("{err:#}").contains("missing data (searchStoreQuery)"));
    }

    #[test]
    fn feed_failure_and_bad_sales_shape_are_reported_separately() {
        let fake = Fake::new(&[(200, "not json"), (200, r#"{"data":{"Catalog":{}}}"#)]);
        let err = discover(&fake, "US", "en-US", now()).unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("Free games feed: invalid JSON"));
        assert!(text.contains("missing Catalog.searchStore"));
    }

    #[test]
    fn slug_normalization_matches_the_store_urls() {
        assert_eq!(normalize_slug("pinlody-midnight-gold-0befd9"), "pinlody-midnight-gold-0befd9");
        assert_eq!(normalize_slug("/p/foo-bar/home/"), "foo-bar");
        assert_eq!(normalize_slug("p/foo/bar"), "foo");
        assert_eq!(normalize_slug("/home"), "");
        assert_eq!(normalize_slug("[]"), "");
        assert_eq!(normalize_slug("null"), "");
        assert_eq!(normalize_slug("undefined"), "");
        assert_eq!(normalize_slug("  /p/Leading/Home  "), "Leading");
        let el = json!({
            "offerMappings": [{"pageType": "productHome", "pageSlug": "/home"}, {"pageType": "offer", "pageSlug": "/p/offer-slug"}],
            "catalogNs": {"mappings": [{"pageType": "productHome", "pageSlug": "catalog-home"}]},
        });
        assert_eq!(offer_slug(&el), "catalog-home");
        let el = json!({"productSlug": "p/legacy-slug", "urlSlug": "ignored"});
        assert_eq!(offer_slug(&el), "legacy-slug");
        let el = json!({"urlSlug": "only-url-slug"});
        assert_eq!(offer_slug(&el), "only-url-slug");
        assert_eq!(offer_slug(&json!({})), "");
    }

    #[test]
    fn price_guard_requires_zero_discount_without_vouchers() {
        let base = offer("x", "X", "x");
        assert!(price_is_free(&base));
        let mut zero_original = base.clone();
        zero_original["price"]["totalPrice"]["originalPrice"] = json!(0);
        assert!(!price_is_free(&zero_original));
        let mut null_discount = base.clone();
        null_discount["price"]["totalPrice"]["discount"] = json!(null);
        assert!(!price_is_free(&null_discount));
        let mut no_discount_field = base.clone();
        no_discount_field["price"]["totalPrice"].as_object_mut().unwrap().remove("discount");
        assert!(price_is_free(&no_discount_field));
        let mut voucher = base.clone();
        voucher["price"]["totalPrice"]["voucherDiscount"] = json!(100);
        assert!(!price_is_free(&voucher));
        let mut no_voucher_field = base.clone();
        no_voucher_field["price"]["totalPrice"].as_object_mut().unwrap().remove("voucherDiscount");
        assert!(price_is_free(&no_voucher_field));
    }

    #[test]
    fn parse_offer_price_reads_the_recheck_response() {
        let data = json!({"Catalog": {"catalogOffer": {
            "id": "x", "title": "X", "offerType": "BASE_GAME", "isCodeRedemptionOnly": false,
            "price": {"totalPrice": {"originalPrice": 499, "discountPrice": 0, "currencyCode": "USD"}}
        }}});
        let price = parse_offer_price(&data).unwrap();
        assert_eq!(price.discount_price, 0);
        assert_eq!(price.original_price, 499);
        assert_eq!(price.currency, "USD");
        assert!(!price.code_only);
        let err = parse_offer_price(&json!({"Catalog": {}})).unwrap_err();
        assert!(format!("{err}").contains("no offer"));
        let err = parse_offer_price(&json!({"Catalog": {"catalogOffer": {"id": "x"}}})).unwrap_err();
        assert!(format!("{err}").contains("no price"));
    }
}
