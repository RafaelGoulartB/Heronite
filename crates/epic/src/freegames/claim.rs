//! Ownership checks, price re-checks and the free-offer claim itself.
//!
//! Free weekly games are granted by the launcher's Purchase Service
//! `quickPurchase` endpoint (not the Order Processor endpoint, which only
//! grants engine/tool/UEFN offers). The purchase is only sent after Epic's
//! catalog confirms the offer is still free, and a successful purchase is
//! confirmed by polling the account's entitlements.

use std::collections::HashSet;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use heronite_data::DataPaths;
use serde_json::{json, Value};

use super::auth::{self, api_headers, Session};
use super::discovery::{self, graphql, parse_offer_price, PriceInfo, CATALOG_OFFER_QUERY, DEFAULT_LOCALE};
use super::http::{Http, Request};
use super::model::{AutoClaimReport, Availability, CheckReport, ClaimOptions, ClaimOutcome, FreeGame, FreeGameEntry, GameClaim};

const ENTITLEMENTS_URL: &str = "https://entitlement-public-service-prod08.ol.epicgames.com/entitlement/api/account";
const CATALOG_URL: &str = "https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace";
const QUICK_PURCHASE_URL: &str = "https://purchase-service-prod-public.cdce.live.use1a.on.epicgames.com/purchase/api/identities";
const ENTITLEMENT_PAGE: usize = 1000;
const MAX_ENTITLEMENT_PAGES: usize = 20;

struct Authed<'a> {
    data_paths: &'a DataPaths,
    http: &'a dyn Http,
    now: DateTime<Utc>,
}

impl Authed<'_> {
    /// Sends an authenticated request, refreshing (and rewriting) the session
    /// once when Epic answers 401.
    fn send(&self, session: &mut Session, make: impl Fn(&str) -> Request) -> Result<(u16, String)> {
        let (status, text) = self.http.send(make(&session.access_token))?;
        if status != 401 {
            return Ok((status, text));
        }
        *session = auth::refresh_session(self.data_paths, self.http, Some(&session.access_token), self.now)?;
        self.http.send(make(&session.access_token))
    }
}

fn json_headers(token: &str) -> Vec<(&'static str, String)> {
    let mut headers = api_headers(token);
    headers.push(("Content-Type", "application/json".to_string()));
    headers
}

fn session_country(session: &Session, data_paths: &DataPaths) -> String {
    session
        .country
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| auth::store_country(data_paths))
}

fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        text.chars().take(max_chars).collect::<String>() + "..."
    }
}

fn detail_of(err: &anyhow::Error) -> String {
    clip(&format!("{err:#}"), 240)
}

fn api_error_detail(status: u16, text: &str) -> String {
    let mut detail = String::new();
    if let Ok(doc) = serde_json::from_str::<Value>(text) {
        let code = doc.get("errorCode").and_then(Value::as_str).unwrap_or("").trim();
        let message =
            doc.get("errorMessage").and_then(Value::as_str).or_else(|| doc.get("message").and_then(Value::as_str)).unwrap_or("").trim();
        match (code.is_empty(), message.is_empty()) {
            (false, false) => detail = format!("{code}: {message}"),
            (false, true) => detail = code.to_string(),
            (true, false) => detail = message.to_string(),
            (true, true) => {}
        }
    }
    if detail.is_empty() {
        format!("HTTP {status}")
    } else {
        clip(&format!("HTTP {status}: {detail}"), 240)
    }
}

fn money(cents: i64, currency: &str) -> String {
    let amount = format!("{:.2}", cents as f64 / 100.0);
    if currency.trim().is_empty() {
        amount
    } else {
        format!("{amount} {}", currency.trim())
    }
}

/// `Ok(())` only when the current store price is a free promotion.
fn free_check(price: &PriceInfo) -> Result<(), String> {
    if price.code_only {
        return Err("This offer is code-redemption only".to_string());
    }
    let kind = price.offer_type.trim().to_ascii_uppercase();
    if kind.is_empty() || matches!(kind.as_str(), "OTHERS" | "DLC" | "ADD_ON") {
        return Err("This offer is not a base game".to_string());
    }
    if price.original_price <= 0 {
        return Err("This offer has no paid original price".to_string());
    }
    if price.discount_price != 0 {
        return Err(format!(
            "Not free right now ({} instead of {})",
            money(price.discount_price, &price.currency),
            money(price.original_price, &price.currency)
        ));
    }
    Ok(())
}

fn fetch_entitlements(authed: &Authed<'_>, session: &mut Session) -> Result<Vec<Value>> {
    let mut all = Vec::new();
    for _ in 0..MAX_ENTITLEMENT_PAGES {
        let start = all.len();
        let url = format!("{ENTITLEMENTS_URL}/{}/entitlements?start={start}&count={ENTITLEMENT_PAGE}", session.account_id);
        let (status, text) = authed.send(session, |token| Request::get(url.clone(), api_headers(token)))?;
        if status != 200 {
            bail!("Epic entitlements: {}", api_error_detail(status, &text));
        }
        let doc: Value = serde_json::from_str(&text).context("Epic entitlements: invalid JSON")?;
        let page = doc.as_array().ok_or_else(|| anyhow!("Epic entitlements: unexpected response"))?;
        let count = page.len();
        all.extend(page.iter().cloned());
        if count < ENTITLEMENT_PAGE {
            break;
        }
    }
    Ok(all)
}

fn owned_keys(entitlements: &[Value]) -> HashSet<(String, String)> {
    let mut owned = HashSet::new();
    for entry in entitlements {
        let status = entry.get("status").and_then(Value::as_str).unwrap_or("ACTIVE").trim().to_ascii_uppercase();
        if !status.is_empty() && status != "ACTIVE" {
            continue;
        }
        let namespace = entry.get("namespace").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
        let item = entry.get("catalogItemId").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
        if !namespace.is_empty() && !item.is_empty() {
            owned.insert((namespace, item));
        }
    }
    owned
}

fn owns(entitlements: &[Value], namespace: &str, offer_id: &str, item_ids: &[String]) -> bool {
    let owned = owned_keys(entitlements);
    let namespace = namespace.trim().to_ascii_lowercase();
    if namespace.is_empty() {
        return false;
    }
    let offer = offer_id.trim().to_ascii_lowercase();
    if owned.contains(&(namespace.clone(), offer)) {
        return true;
    }
    item_ids.iter().any(|id| owned.contains(&(namespace.clone(), id.trim().to_ascii_lowercase())))
}

fn fetch_catalog_item_ids(
    authed: &Authed<'_>,
    session: &mut Session,
    namespace: &str,
    offer_id: &str,
    country: &str,
) -> Result<Vec<String>> {
    let mut url = url::Url::parse(&format!("{CATALOG_URL}/"))?;
    {
        let mut segments = url.path_segments_mut().map_err(|_| anyhow!("Invalid catalog URL"))?;
        segments.pop_if_empty().push(namespace).push("bulk").push("offers");
    }
    url.query_pairs_mut().append_pair("id", offer_id).append_pair("country", country).append_pair("locale", DEFAULT_LOCALE);
    let (status, text) = authed.send(session, |token| Request::get(url.to_string(), api_headers(token)))?;
    if status != 200 {
        bail!("Epic catalog: {}", api_error_detail(status, &text));
    }
    let doc: Value = serde_json::from_str(&text).context("Epic catalog: invalid JSON")?;
    let offers = doc.as_object().ok_or_else(|| anyhow!("Epic catalog: unexpected response"))?;
    let wanted = offer_id.trim().to_ascii_lowercase();
    let offer = offers
        .iter()
        .find(|(key, value)| {
            key.eq_ignore_ascii_case(&wanted) || value.get("id").and_then(Value::as_str).is_some_and(|id| id.eq_ignore_ascii_case(&wanted))
        })
        .map(|(_, value)| value)
        .ok_or_else(|| anyhow!("Offer was not found in Epic's catalog"))?;
    let mut ids: Vec<String> = Vec::new();
    if let Some(items) = offer.get("items").and_then(Value::as_array) {
        for item in items {
            let id = item.get("id").and_then(Value::as_str).unwrap_or("").trim();
            if id.is_empty() {
                continue;
            }
            let namespace_ok =
                item.get("namespace").and_then(Value::as_str).is_none_or(|ns| ns.trim().eq_ignore_ascii_case(namespace.trim()));
            if namespace_ok && !ids.iter().any(|existing| existing.eq_ignore_ascii_case(id)) {
                ids.push(id.to_string());
            }
        }
    }
    Ok(ids)
}

fn fetch_price(http: &dyn Http, namespace: &str, offer_id: &str, country: &str) -> Result<PriceInfo> {
    let data =
        graphql(http, "catalogOfferQuery", CATALOG_OFFER_QUERY, json!({"namespace": namespace, "id": offer_id, "country": country}))?;
    parse_offer_price(&data)
}

fn check_entry(
    authed: &Authed<'_>,
    session: &mut Session,
    game: &FreeGame,
    country: &str,
    entitlements: &[Value],
) -> Result<(Availability, Vec<String>)> {
    let item_ids = match fetch_catalog_item_ids(authed, session, &game.namespace, &game.id, country) {
        Ok(ids) => ids,
        Err(err) if crate::session::is_expired(&err) => return Err(err),
        Err(err) => return Ok((Availability::Unavailable { detail: detail_of(&err) }, Vec::new())),
    };
    if owns(entitlements, &game.namespace, &game.id, &item_ids) {
        return Ok((Availability::Owned, item_ids));
    }
    match fetch_price(authed.http, &game.namespace, &game.id, country) {
        Ok(price) => match free_check(&price) {
            Ok(()) => Ok((Availability::Claimable, item_ids)),
            Err(detail) => Ok((Availability::NotFree { detail }, item_ids)),
        },
        Err(err) => Ok((Availability::Unavailable { detail: detail_of(&err) }, item_ids)),
    }
}

pub(super) fn check(data_paths: &DataPaths, http: &dyn Http, now: DateTime<Utc>) -> Result<CheckReport> {
    let authed = Authed { data_paths, http, now };
    let mut session = auth::refresh_session(data_paths, http, None, now)?;
    let country = session_country(&session, data_paths);
    let found = discovery::discover(http, &country, DEFAULT_LOCALE, now)?;
    let entitlements = fetch_entitlements(&authed, &mut session)?;
    let mut active = Vec::with_capacity(found.active.len());
    for game in found.active {
        let (availability, catalog_item_ids) = check_entry(&authed, &mut session, &game, &country, &entitlements)?;
        active.push(FreeGameEntry { game, availability, catalog_item_ids });
    }
    Ok(CheckReport { active, upcoming: found.upcoming, errors: found.errors })
}

fn sales_channel() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows-Store-EGSLauncherV2"
    } else {
        "Linux-Store-EGSLauncherV2"
    }
}

fn quick_purchase_request(account_id: &str, token: &str, game: &FreeGame) -> Request {
    let url = format!("{QUICK_PURCHASE_URL}/{account_id}/quickPurchase");
    let body = json!({
        "salesChannel": sales_channel(),
        "lineOffers": [{
            "offerId": game.id,
            "quantity": 1,
            "namespace": game.namespace,
        }],
    });
    Request::post_json(url, json_headers(token), body)
}

fn quick_purchase_outcome(doc: &Value, status: u16, text: &str, order_id: String) -> ClaimOutcome {
    if status != 200 {
        let detail = api_error_detail(status, text);
        return if (400..500).contains(&status) { ClaimOutcome::Rejected { order_id, detail } } else { ClaimOutcome::Failed { detail } };
    }
    let quick_status = doc.get("quickPurchaseStatus").and_then(Value::as_str).unwrap_or("").trim().to_ascii_uppercase();
    let reason = doc.get("reasonCode").and_then(Value::as_str).unwrap_or("").trim();
    match quick_status.as_str() {
        "SUCCESS" => {
            ClaimOutcome::Unconfirmed { order_id, detail: "Purchase accepted; waiting for the game to appear in the library".to_string() }
        }
        "REACHED_PURCHASE_LIMIT" => ClaimOutcome::Claimed { order_id },
        "CHECKOUT" => ClaimOutcome::Rejected { order_id, detail: "Epic requires checkout for this offer".to_string() },
        "REJECTED" => ClaimOutcome::Rejected {
            order_id,
            detail: if reason.is_empty() {
                "Epic rejected the claim".to_string()
            } else {
                clip(&format!("Epic rejected the claim: {reason}"), 240)
            },
        },
        "CAPTCHA_VERIFY_FAILED" => ClaimOutcome::Rejected { order_id, detail: "Epic asked for captcha verification".to_string() },
        other => {
            let safe = if other.is_empty() { "(empty)" } else { other };
            let detail = if reason.is_empty() {
                format!("Unexpected quick purchase status: {safe}")
            } else {
                format!("Unexpected quick purchase status: {safe} ({reason})")
            };
            ClaimOutcome::Rejected { order_id, detail: clip(&detail, 240) }
        }
    }
}

fn confirm_claim(
    authed: &Authed<'_>,
    session: &mut Session,
    game: &FreeGame,
    item_ids: &[String],
    order_id: &str,
    options: &ClaimOptions,
) -> Result<ClaimOutcome> {
    for attempt in 0..options.poll_attempts {
        match fetch_entitlements(authed, session) {
            Ok(entitlements) => {
                if owns(&entitlements, &game.namespace, &game.id, item_ids) {
                    return Ok(ClaimOutcome::Claimed { order_id: order_id.to_string() });
                }
            }
            Err(err) if crate::session::is_expired(&err) => return Err(err),
            Err(_) => { /* transient; poll again */ }
        }
        if attempt + 1 < options.poll_attempts && !options.poll_interval.is_zero() {
            std::thread::sleep(options.poll_interval);
        }
    }
    Ok(ClaimOutcome::Unconfirmed {
        order_id: order_id.to_string(),
        detail: format!("Purchase accepted, but {} did not appear in the library after {} checks", game.title, options.poll_attempts),
    })
}

pub(super) fn claim(
    data_paths: &DataPaths,
    http: &dyn Http,
    game: &FreeGame,
    options: &ClaimOptions,
    now: DateTime<Utc>,
) -> Result<ClaimOutcome> {
    let authed = Authed { data_paths, http, now };
    let mut session = auth::refresh_session(data_paths, http, None, now)?;
    let country = session_country(&session, data_paths);

    let item_ids = match fetch_catalog_item_ids(&authed, &mut session, &game.namespace, &game.id, &country) {
        Ok(ids) => ids,
        Err(err) if crate::session::is_expired(&err) => return Err(err),
        Err(err) => return Ok(ClaimOutcome::Failed { detail: detail_of(&err) }),
    };
    let existing = match fetch_entitlements(&authed, &mut session) {
        Ok(list) => list,
        Err(err) if crate::session::is_expired(&err) => return Err(err),
        Err(err) => return Ok(ClaimOutcome::Failed { detail: detail_of(&err) }),
    };
    if owns(&existing, &game.namespace, &game.id, &item_ids) {
        return Ok(ClaimOutcome::Claimed { order_id: String::new() });
    }

    let price = match fetch_price(http, &game.namespace, &game.id, &country) {
        Ok(price) => price,
        Err(err) => return Ok(ClaimOutcome::Failed { detail: detail_of(&err) }),
    };
    if let Err(detail) = free_check(&price) {
        return Ok(ClaimOutcome::NotFree { detail });
    }

    let account_id = session.account_id.clone();
    let (status, text) = match authed.send(&mut session, |token| quick_purchase_request(&account_id, token, game)) {
        Ok(answer) => answer,
        Err(err) if crate::session::is_expired(&err) => return Err(err),
        Err(err) => return Ok(ClaimOutcome::Failed { detail: detail_of(&err) }),
    };
    let doc: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => {
            return Ok(ClaimOutcome::Failed { detail: format!("Epic purchase service: HTTP {status}") });
        }
    };
    let order_id = doc.pointer("/purchaseResponse/orderId").and_then(Value::as_str).unwrap_or("").to_string();
    let outcome = quick_purchase_outcome(&doc, status, &text, order_id.clone());
    if let ClaimOutcome::Unconfirmed { .. } = outcome {
        return confirm_claim(&authed, &mut session, game, &item_ids, &order_id, options);
    }
    Ok(outcome)
}

pub(super) fn auto_claim(data_paths: &DataPaths, http: &dyn Http, options: &ClaimOptions, now: DateTime<Utc>) -> Result<AutoClaimReport> {
    let report = check(data_paths, http, now)?;
    let mut claims = Vec::new();
    for entry in &report.active {
        if entry.availability != Availability::Claimable {
            continue;
        }
        let outcome = claim(data_paths, http, &entry.game, options, now)?;
        let keep = entry.game.clone();
        claims.push(GameClaim { game: keep, outcome });
    }
    Ok(AutoClaimReport { report, claims })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freegames::auth::API_UA;
    use crate::freegames::http::{Body, Fake};
    use crate::session;
    use chrono::TimeZone;
    use heronite_data::json_store;
    use std::time::Duration;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap()
    }

    fn user_doc(expires: &str) -> Value {
        json!({
            "access_token": "test-access",
            "refresh_token": "test-refresh",
            "expires_at": expires,
            "refresh_expires_at": "2028-01-01T00:00:00.000Z",
            "account_id": "acct-1",
            "displayName": "Tester",
            "country": "US"
        })
    }

    fn paths_with_session() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let file = paths.legendary_config_dir().join("user.json");
        json_store::write(&file, &user_doc("2027-01-02T12:00:00.000Z")).unwrap();
        (dir, paths)
    }

    fn feed_offer(id: &str, title: &str, namespace: &str, slug: &str, start: &str, end: &str) -> Value {
        json!({
            "id": id,
            "namespace": namespace,
            "title": title,
            "offerType": "BASE_GAME",
            "isCodeRedemptionOnly": false,
            "seller": {"id": "seller-1", "name": "Studio"},
            "categories": [{"path": "games/edition/base"}, {"path": "games"}],
            "offerMappings": [{"pageType": "productHome", "pageSlug": slug}],
            "keyImages": [{"type": "OfferImageWide", "url": format!("https://cdn.test/{id}-wide.jpg")}],
            "promotions": {
                "promotionalOffers": [{
                    "promotionalOffers": [{
                        "startDate": start,
                        "endDate": end,
                        "discountSetting": {"discountType": "PERCENTAGE", "discountPercentage": 0}
                    }]
                }]
            }
        })
    }

    fn feed(elements: Vec<Value>) -> String {
        json!({"data": {"Catalog": {"searchStore": {"elements": elements}}}}).to_string()
    }

    fn empty_sales() -> String {
        json!({"data": {"Catalog": {"searchStore": {"elements": [], "paging": {"count": 0, "total": 0}}}}}).to_string()
    }

    fn catalog_body(offer_id: &str, namespace: &str, item_ids: &[&str]) -> String {
        let items: Vec<Value> = item_ids.iter().map(|id| json!({"id": id, "namespace": namespace})).collect();
        json!({offer_id: {"id": offer_id, "items": items}}).to_string()
    }

    fn price_body(id: &str, offer_type: &str, code_only: bool, original: i64, discount: i64) -> String {
        json!({"data": {"Catalog": {"catalogOffer": {
            "id": id,
            "title": "Test",
            "offerType": offer_type,
            "isCodeRedemptionOnly": code_only,
            "price": {"totalPrice": {"originalPrice": original, "discountPrice": discount, "currencyCode": "USD"}}
        }}}})
        .to_string()
    }

    fn entitlements_body(entries: &[(&str, &str, &str)]) -> String {
        let list: Vec<Value> = entries
            .iter()
            .map(|(namespace, item, status)| json!({"namespace": namespace, "catalogItemId": item, "status": status}))
            .collect();
        Value::Array(list).to_string()
    }

    fn game(id: &str, namespace: &str) -> FreeGame {
        FreeGame {
            id: id.to_string(),
            namespace: namespace.to_string(),
            title: "Test Game".to_string(),
            offer_type: "BASE_GAME".to_string(),
            seller: "Studio".to_string(),
            slug: "test-game".to_string(),
            url: "https://store.epicgames.com/en-US/p/test-game".to_string(),
            image: None,
            wide_image: None,
            original_price: 999,
            currency: "USD".to_string(),
            start_date: None,
            end_date: None,
        }
    }

    fn options() -> ClaimOptions {
        ClaimOptions { poll_attempts: 2, poll_interval: Duration::ZERO }
    }

    #[test]
    fn check_marks_owned_and_claimable_offers() {
        let (_dir, paths) = paths_with_session();
        let feed_body = feed(vec![
            feed_offer("o1", "Owned", "ns1", "owned", "2026-12-28T00:00:00.000Z", "2027-01-05T00:00:00.000Z"),
            feed_offer("o2", "Claimable", "ns2", "claimable", "2026-12-28T00:00:00.000Z", "2027-01-05T00:00:00.000Z"),
        ]);
        let sales = empty_sales();
        let ents = entitlements_body(&[("ns1", "item-o1", "ACTIVE"), ("ns1", "old", "REVOKED")]);
        let cat1 = catalog_body("o1", "ns1", &["item-o1"]);
        let cat2 = catalog_body("o2", "ns2", &["item-o2"]);
        let price = price_body("o2", "BASE_GAME", false, 999, 0);
        let fake = Fake::new(&[(200, &feed_body), (200, &sales), (200, &ents), (200, &cat1), (200, &cat2), (200, &price)]);
        let report = check(&paths, &fake, now()).unwrap();
        assert!(report.errors.is_empty());
        assert_eq!(report.active.len(), 2);
        assert_eq!(report.active[0].availability, Availability::Owned);
        assert_eq!(report.active[0].catalog_item_ids, vec!["item-o1"]);
        assert_eq!(report.active[1].availability, Availability::Claimable);
        assert_eq!(report.active[1].catalog_item_ids, vec!["item-o2"]);

        let sent = fake.sent();
        assert_eq!(sent.len(), 6);
        assert_eq!(sent[0].method, "GET");
        assert!(sent[0].headers.iter().all(|(k, _)| *k != "Authorization"));
        assert_eq!(sent[1].method, "POST");
        assert!(sent[1].headers.iter().all(|(k, _)| *k != "Authorization"));
        let auth = sent[2].headers.iter().find(|(k, _)| *k == "Authorization").unwrap();
        assert_eq!(auth.1, "Bearer test-access");
        let ua = sent[2].headers.iter().find(|(k, _)| *k == "User-Agent").unwrap();
        assert_eq!(ua.1, API_UA);
        assert!(sent[3].url.contains("/catalog/api/shared/namespace/ns1/bulk/offers"));
        assert!(sent[3].url.contains("id=o1"));
        assert!(sent[3].url.contains("country=US"));
        assert!(sent[3].url.contains("locale=en-US"));
        assert!(sent[4].url.contains("/namespace/ns2/"));
        assert_eq!(sent[5].url, "https://store.epicgames.com/graphql");
    }

    #[test]
    fn check_reports_not_free_and_unavailable_without_failing_the_rest() {
        let (_dir, paths) = paths_with_session();
        let feed_body = feed(vec![
            feed_offer("paid", "Paid", "ns1", "paid", "2026-12-28T00:00:00.000Z", "2027-01-05T00:00:00.000Z"),
            feed_offer("broken", "Broken", "ns2", "broken", "2026-12-28T00:00:00.000Z", "2027-01-05T00:00:00.000Z"),
        ]);
        let sales = empty_sales();
        let ents = entitlements_body(&[]);
        let cat1 = catalog_body("paid", "ns1", &["item-paid"]);
        let price = price_body("paid", "BASE_GAME", false, 999, 500);
        let fake = Fake::new(&[(200, &feed_body), (200, &sales), (200, &ents), (200, &cat1), (200, &price), (404, "{}")]);
        let report = check(&paths, &fake, now()).unwrap();
        assert_eq!(report.active.len(), 2);
        match &report.active[0].availability {
            Availability::NotFree { detail } => assert!(detail.contains("Not free right now"), "{detail}"),
            other => panic!("unexpected {other:?}"),
        }
        match &report.active[1].availability {
            Availability::Unavailable { detail } => assert!(detail.contains("HTTP 404"), "{detail}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn claim_posts_quick_purchase_and_confirms_entitlement() {
        let (_dir, paths) = paths_with_session();
        let game = game("offer-1", "ns-1");
        let cat = catalog_body("offer-1", "ns-1", &["item-1"]);
        let empty = entitlements_body(&[]);
        let price = price_body("offer-1", "BASE_GAME", false, 1999, 0);
        let bought = json!({
            "quickPurchaseStatus": "SUCCESS",
            "purchaseResponse": {"orderId": "order-1"}
        })
        .to_string();
        let owned = entitlements_body(&[("ns-1", "item-1", "ACTIVE")]);
        let fake = Fake::new(&[(200, &cat), (200, &empty), (200, &price), (200, &bought), (200, &owned)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        assert_eq!(outcome, ClaimOutcome::Claimed { order_id: "order-1".to_string() });
        assert!(outcome.may_have_claimed());

        let sent = fake.sent();
        assert_eq!(sent.len(), 5);
        let purchase = &sent[3];
        assert_eq!(purchase.method, "POST");
        assert_eq!(
            purchase.url,
            "https://purchase-service-prod-public.cdce.live.use1a.on.epicgames.com/purchase/api/identities/acct-1/quickPurchase"
        );
        let auth = purchase.headers.iter().find(|(k, _)| *k == "Authorization").unwrap();
        assert_eq!(auth.1, "Bearer test-access");
        let content_type = purchase.headers.iter().find(|(k, _)| *k == "Content-Type").unwrap();
        assert_eq!(content_type.1, "application/json");
        match &purchase.body {
            Body::Json(body) => {
                assert_eq!(body["salesChannel"], sales_channel());
                assert_eq!(body["lineOffers"][0]["offerId"], "offer-1");
                assert_eq!(body["lineOffers"][0]["quantity"], 1);
                assert_eq!(body["lineOffers"][0]["namespace"], "ns-1");
            }
            other => panic!("unexpected body {other:?}"),
        }
        assert_eq!(
            sent[4].url,
            "https://entitlement-public-service-prod08.ol.epicgames.com/entitlement/api/account/acct-1/entitlements?start=0&count=1000"
        );
        let debug = format!("{purchase:?}");
        assert!(!debug.contains("test-access"));
        assert!(!debug.contains("offer-1"));
    }

    #[test]
    fn claim_handles_checkout_and_unconfirmed_answers() {
        let (_dir, paths) = paths_with_session();
        let game = game("offer-1", "ns-1");
        let cat = catalog_body("offer-1", "ns-1", &["item-1"]);
        let empty = entitlements_body(&[]);
        let price = price_body("offer-1", "BASE_GAME", false, 1999, 0);
        let checkout = r#"{"quickPurchaseStatus":"CHECKOUT"}"#;
        let fake = Fake::new(&[(200, &cat), (200, &empty), (200, &price), (200, checkout)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        assert_eq!(
            outcome,
            ClaimOutcome::Rejected { order_id: String::new(), detail: "Epic requires checkout for this offer".to_string() }
        );

        let bought = json!({"quickPurchaseStatus":"SUCCESS","purchaseResponse":{"orderId":"order-2"}}).to_string();
        let fake = Fake::new(&[(200, &cat), (200, &empty), (200, &price), (200, &bought), (200, &empty), (200, &empty)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        assert!(outcome.may_have_claimed());
        match outcome {
            ClaimOutcome::Unconfirmed { order_id, detail } => {
                assert_eq!(order_id, "order-2");
                assert!(detail.contains("did not appear"), "{detail}");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn claim_refuses_when_not_free_or_already_owned() {
        let (_dir, paths) = paths_with_session();
        let game = game("offer-1", "ns-1");
        let cat = catalog_body("offer-1", "ns-1", &["item-1"]);
        let empty = entitlements_body(&[]);
        let paid = price_body("offer-1", "BASE_GAME", false, 1999, 999);
        let fake = Fake::new(&[(200, &cat), (200, &empty), (200, &paid)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        match outcome {
            ClaimOutcome::NotFree { detail } => assert!(detail.contains("Not free right now"), "{detail}"),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(fake.sent().len(), 3, "no purchase request when the offer is no longer free");

        let owned = entitlements_body(&[("ns-1", "item-1", "ACTIVE")]);
        let fake = Fake::new(&[(200, &cat), (200, &owned)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        assert_eq!(outcome, ClaimOutcome::Claimed { order_id: String::new() });
        assert_eq!(fake.sent().len(), 2, "no purchase request when already owned");
    }

    #[test]
    fn claim_reports_rate_limit_and_rejected_status() {
        let (_dir, paths) = paths_with_session();
        let game = game("offer-1", "ns-1");
        let cat = catalog_body("offer-1", "ns-1", &["item-1"]);
        let empty = entitlements_body(&[]);
        let price = price_body("offer-1", "BASE_GAME", false, 1999, 0);
        let fake = Fake::new(&[(200, &cat), (200, &empty), (200, &price), (200, r#"{"quickPurchaseStatus":"CAPTCHA_VERIFY_FAILED"}"#)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        assert!(matches!(outcome, ClaimOutcome::Rejected { detail, .. } if detail.contains("captcha")));

        let limit = r#"{"quickPurchaseStatus":"REACHED_PURCHASE_LIMIT","reasonCode":"errors.com.epicgames.ecommerce.orderprocessor.purchase_limit_error"}"#;
        let fake = Fake::new(&[(200, &cat), (200, &empty), (200, &price), (200, limit)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        assert_eq!(outcome, ClaimOutcome::Claimed { order_id: String::new() });

        let fake = Fake::new(&[(200, &cat), (200, &empty), (200, &price), (429, r#"{"errorCode":"rate_limit"}"#)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        match outcome {
            ClaimOutcome::Rejected { detail, .. } => assert!(detail.contains("rate_limit"), "{detail}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn claim_refreshes_once_when_the_access_token_is_rejected() {
        let (_dir, paths) = paths_with_session();
        let game = game("offer-1", "ns-1");
        let cat = catalog_body("offer-1", "ns-1", &["item-1"]);
        let empty = entitlements_body(&[]);
        let price = price_body("offer-1", "BASE_GAME", false, 1999, 0);
        let bought = json!({"quickPurchaseStatus":"SUCCESS","purchaseResponse":{"orderId":"order-3"}}).to_string();
        let owned = entitlements_body(&[("ns-1", "item-1", "ACTIVE")]);
        let refreshed = json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_at": "2027-01-02T12:00:00.000Z",
            "account_id": "acct-1",
            "displayName": "Tester",
            "country": "US"
        })
        .to_string();
        let fake = Fake::new(&[(401, "{}"), (200, &refreshed), (200, &cat), (200, &empty), (200, &price), (200, &bought), (200, &owned)]);
        let outcome = claim(&paths, &fake, &game, &options(), now()).unwrap();
        assert_eq!(outcome, ClaimOutcome::Claimed { order_id: "order-3".to_string() });
        let sent = fake.sent();
        assert_eq!(sent[1].url, auth::TOKEN_URL);
        let retried = sent.iter().filter(|r| r.url.contains("/bulk/offers")).nth(1).unwrap();
        assert_eq!(retried.headers.iter().find(|(k, _)| *k == "Authorization").unwrap().1, "Bearer new-access");
    }

    #[test]
    fn expired_session_is_an_error_and_sends_no_purchase() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let file = paths.legendary_config_dir().join("user.json");
        json_store::write(&file, &user_doc("2026-12-31T00:00:00.000Z")).unwrap();
        let fake = Fake::new(&[(400, r#"{"errorCode":"errors.com.epicgames.oauth.invalid_grant"}"#)]);
        let game = game("offer-1", "ns-1");
        let err = claim(&paths, &fake, &game, &options(), now()).unwrap_err();
        assert!(session::is_expired(&err));
        assert_eq!(fake.sent().len(), 1, "only the failed refresh ran");
        assert!(!format!("{err:#}").contains("test-refresh"));
    }

    #[test]
    fn auto_claim_claims_only_claimable_offers() {
        let (_dir, paths) = paths_with_session();
        let feed_body = feed(vec![
            feed_offer("o1", "Owned", "ns1", "owned", "2026-12-28T00:00:00.000Z", "2027-01-05T00:00:00.000Z"),
            feed_offer("o2", "Claimable", "ns2", "claimable", "2026-12-28T00:00:00.000Z", "2027-01-05T00:00:00.000Z"),
        ]);
        let sales = empty_sales();
        let ent1 = entitlements_body(&[("ns1", "item-o1", "ACTIVE")]);
        let cat1 = catalog_body("o1", "ns1", &["item-o1"]);
        let cat2 = catalog_body("o2", "ns2", &["item-o2"]);
        let price = price_body("o2", "BASE_GAME", false, 999, 0);
        let empty = entitlements_body(&[]);
        let bought = json!({"quickPurchaseStatus":"SUCCESS","purchaseResponse":{"orderId":"order-auto"}}).to_string();
        let ent2 = entitlements_body(&[("ns1", "item-o1", "ACTIVE"), ("ns2", "item-o2", "ACTIVE")]);
        let fake = Fake::new(&[
            (200, &feed_body),
            (200, &sales),
            (200, &ent1),
            (200, &cat1),
            (200, &cat2),
            (200, &price),
            (200, &cat2),
            (200, &empty),
            (200, &price),
            (200, &bought),
            (200, &ent2),
        ]);
        let report = auto_claim(&paths, &fake, &options(), now()).unwrap();
        assert_eq!(report.report.active.len(), 2);
        assert_eq!(report.claims.len(), 1);
        assert_eq!(report.claims[0].game.id, "o2");
        assert_eq!(report.claims[0].outcome, ClaimOutcome::Claimed { order_id: "order-auto".to_string() });
        assert_eq!(report.claimed_count(), 1);
        let purchases: Vec<Request> = fake.sent().into_iter().filter(|r| r.url.contains("quickPurchase")).collect();
        assert_eq!(purchases.len(), 1);
        assert_eq!(
            purchases[0].body,
            Body::Json(json!({
                "salesChannel": sales_channel(),
                "lineOffers": [{"offerId": "o2", "quantity": 1, "namespace": "ns2"}],
            }))
        );
    }
}
