//! Store integration ratings, keyed by stable provider metric ids.
//!
//! Each adapter returns zero or more generic results; adding another store
//! does not change the persisted metadata schema or the metadata merge.

use std::path::Path;

use anyhow::Result;
use heronite_data::json_store;
use heronite_data::models::GameInfo;
use heronite_data::num::JsNum;
use heronite_data::paths::DataPaths;
use heronite_data::reviews::{IntegrationRating, EPIC_REVIEWS_ALL_TIME, GOG_REVIEWS_ALL_TIME};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::Http;
use crate::types::Lookup;
use crate::util::now_ms;

const REVIEW_CACHE_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewCache {
    fetched_at: i64,
    #[serde(default)]
    ratings: IndexMap<String, IntegrationRating>,
}

fn cached(
    paths: &DataPaths,
    provider: &str,
    id: &str,
    force_refresh: bool,
    fetch: impl FnOnce() -> Result<IndexMap<String, IntegrationRating>>,
) -> Lookup<(IndexMap<String, IntegrationRating>, bool)> {
    let path = paths.integration_reviews(provider, id);
    let old = read_cache(&path);
    if !force_refresh {
        if let Some(entry) = old.as_ref().filter(|entry| (0..REVIEW_CACHE_MS).contains(&(now_ms() - entry.fetched_at))) {
            return if entry.ratings.is_empty() { Lookup::NotFound } else { Lookup::Found((entry.ratings.clone(), true)) };
        }
    }
    match fetch() {
        Ok(ratings) => {
            let entry = ReviewCache { fetched_at: now_ms(), ratings: ratings.clone() };
            if let Err(e) = json_store::write(&path, &entry) {
                log::warn!("could not cache {provider} ratings for {id}: {e}");
            }
            if ratings.is_empty() {
                Lookup::NotFound
            } else {
                Lookup::Found((ratings, true))
            }
        }
        Err(e) => {
            log::warn!("{provider} review lookup failed for {id}: {e}");
            if let Some(entry) = old.filter(|entry| !entry.ratings.is_empty()) {
                Lookup::Found((entry.ratings, false))
            } else {
                // A failed request cannot confirm that a rating disappeared.
                Lookup::Unreachable
            }
        }
    }
}

fn read_cache(path: &Path) -> Option<ReviewCache> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Resolve the storefront slug by product ID. GOG's library catalogue can
/// have a different slug, which redirects the storefront to its game list.
pub fn gog_review_url(http: &Http, product_id: &str) -> Result<String> {
    anyhow::ensure!(!product_id.is_empty() && product_id.bytes().all(|b| b.is_ascii_digit()), "Invalid GOG product ID");
    let url = format!("{}/products/{product_id}", http.endpoints.gog_api.trim_end_matches('/'));
    let product = http.get(url).header("User-Agent", crate::http::APP_UA).send_ok()?.json::<Value>()?;
    let slug = product
        .get("slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|slug| !slug.is_empty() && slug.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
        .ok_or_else(|| anyhow::anyhow!("GOG did not return a product slug"))?;
    Ok(format!("https://www.gog.com/en/game/{slug}#reviews"))
}

/// Resolve the storefront product page for an Epic sandbox. A sandbox
/// namespace is not itself a storefront slug.
fn epic_review_url(http: &Http, sandbox_id: &str) -> Result<String> {
    anyhow::ensure!(valid_linked_id("epic", sandbox_id), "Invalid Epic sandbox ID");
    let query = "query productSlugForSandbox($sandboxId: String!) { Product { sandbox(sandboxId: $sandboxId) { product { slug } } } }";
    let url = format!("{}/graphql", http.endpoints.epic_store_graphql.trim_end_matches('/'));
    let body = http
        .post(url)
        .header("Content-Type", "application/json")
        .body(serde_json::json!({"query": query, "variables": {"sandboxId": sandbox_id}}).to_string())
        .timeout_secs(20)
        .send_ok()?
        .json::<Value>()?;
    let slug = body
        .pointer("/data/Product/sandbox/product/slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|slug| {
            !slug.is_empty()
                && slug
                    .split('/')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        })
        .ok_or_else(|| anyhow::anyhow!("Epic did not return a product slug"))?;
    Ok(format!("https://store.epicgames.com/en-US/p/{slug}"))
}

fn fallback_review_url(game: &GameInfo) -> Option<String> {
    game.extra
        .as_ref()
        .and_then(|extra| extra.get("storeUrl"))
        .or_else(|| game.rest.get("store_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| url.starts_with("https://"))
        .map(str::to_owned)
}

/// Adapter contract for store integrations that expose public rating data.
/// A provider may contribute any number of metric ids in the common result
/// map. A new integration adds an adapter and registers it below.
pub trait ReviewProvider: Sync {
    fn id(&self) -> &'static str;
    fn metric_id(&self) -> &'static str;
    fn external_id(&self, paths: &DataPaths, game: &GameInfo) -> Option<String>;
    fn fetch(&self, http: &Http, external_id: &str) -> Result<IndexMap<String, IntegrationRating>>;
    fn review_url(&self, http: &Http, external_id: &str, native_game: Option<&GameInfo>) -> Result<String>;
}

struct GogReviews;

impl ReviewProvider for GogReviews {
    fn id(&self) -> &'static str {
        "gog"
    }

    fn metric_id(&self) -> &'static str {
        GOG_REVIEWS_ALL_TIME
    }

    fn external_id(&self, _paths: &DataPaths, game: &GameInfo) -> Option<String> {
        (game.runner == "gog" && valid_linked_id("gog", &game.app_name)).then(|| game.app_name.clone())
    }

    fn fetch(&self, http: &Http, external_id: &str) -> Result<IndexMap<String, IntegrationRating>> {
        fetch_gog(http, external_id)
    }

    fn review_url(&self, http: &Http, external_id: &str, _: Option<&GameInfo>) -> Result<String> {
        gog_review_url(http, external_id)
    }
}

struct EpicReviews;

impl ReviewProvider for EpicReviews {
    fn id(&self) -> &'static str {
        "epic"
    }

    fn metric_id(&self) -> &'static str {
        EPIC_REVIEWS_ALL_TIME
    }

    fn external_id(&self, paths: &DataPaths, game: &GameInfo) -> Option<String> {
        if game.runner != "legendary" {
            return None;
        }
        // Legendary keeps the sandbox namespace in its per-game metadata,
        // rather than in the library entry.
        let from_entry = game.rest.get("namespace").and_then(Value::as_str).filter(|id| valid_linked_id("epic", id)).map(str::to_owned);
        from_entry.or_else(|| {
            // An app name is a filename, never a path.
            if game.app_name.is_empty() || game.app_name.contains(['/', '\\']) || matches!(game.app_name.as_str(), "." | "..") {
                return None;
            }
            let file = paths.legendary_config_dir().join("metadata").join(format!("{}.json", game.app_name));
            let doc = json_store::read_value(&file).ok()?;
            doc.pointer("/metadata/namespace").and_then(Value::as_str).filter(|id| valid_linked_id("epic", id)).map(str::to_owned)
        })
    }

    fn fetch(&self, http: &Http, external_id: &str) -> Result<IndexMap<String, IntegrationRating>> {
        fetch_epic(http, external_id)
    }

    fn review_url(&self, http: &Http, external_id: &str, native_game: Option<&GameInfo>) -> Result<String> {
        match native_game.and_then(fallback_review_url) {
            Some(url) => Ok(url),
            None => epic_review_url(http, external_id),
        }
    }
}

static GOG_REVIEWS: GogReviews = GogReviews;
static EPIC_REVIEWS: EpicReviews = EpicReviews;
static REVIEW_PROVIDERS: &[&dyn ReviewProvider] = &[&GOG_REVIEWS, &EPIC_REVIEWS];

/// Ratings made available by the registered store integration providers.
pub fn for_game(
    paths: &DataPaths,
    http: &Http,
    game: &GameInfo,
    linked_store_ids: &std::collections::BTreeMap<String, String>,
    enabled: &dyn Fn(&str) -> bool,
    force_refresh: bool,
) -> Lookup<IndexMap<String, IntegrationRating>> {
    for_game_checked(paths, http, game, linked_store_ids, enabled, force_refresh).and_then(|(ratings, _)| {
        if ratings.is_empty() {
            Lookup::NotFound
        } else {
            Lookup::Found(ratings)
        }
    })
}

/// Keep track of successful empty responses as well as scores. A failed
/// lookup must not remove a previously saved rating for that store.
pub fn for_game_checked(
    paths: &DataPaths,
    http: &Http,
    game: &GameInfo,
    linked_store_ids: &std::collections::BTreeMap<String, String>,
    enabled: &dyn Fn(&str) -> bool,
    force_refresh: bool,
) -> Lookup<(IndexMap<String, IntegrationRating>, Vec<String>)> {
    let mut ratings = IndexMap::new();
    let mut checked = Vec::new();
    let mut applicable = false;
    let mut unreachable = false;
    for provider in REVIEW_PROVIDERS {
        if !enabled(provider.id()) {
            continue;
        }
        let native_id = provider.external_id(paths, game);
        let linked_id = linked_store_ids.get(provider.id()).map(String::as_str).filter(|id| valid_linked_id(provider.id(), id));
        // A pinned product replaces the native product for this provider.
        // Never show the native game's rating when the pin cannot be fetched.
        let Some(external_id) = linked_id.or(native_id.as_deref()) else { continue };
        applicable = true;
        let native = Some(external_id) == native_id.as_deref();
        match cached(paths, provider.id(), external_id, force_refresh, || provider.fetch(http, external_id)) {
            Lookup::Found((mut provider_ratings, confirmed)) => {
                if confirmed {
                    checked.push(provider.metric_id().to_owned());
                }
                // Retry a failed URL lookup on the next refresh without
                // discarding or re-fetching the cached rating itself.
                if provider_ratings.values().any(|rating| rating.review_url.is_none()) {
                    match provider.review_url(http, external_id, native.then_some(game)) {
                        Ok(url) => {
                            for rating in provider_ratings.values_mut() {
                                rating.review_url.get_or_insert_with(|| url.clone());
                            }
                            let path = paths.integration_reviews(provider.id(), external_id);
                            if let Err(err) = json_store::update_if_changed::<ReviewCache, _>(&path, |cache| {
                                for rating in cache.ratings.values_mut() {
                                    rating.review_url.get_or_insert_with(|| url.clone());
                                }
                                Ok(())
                            }) {
                                log::warn!("Could not cache {} review URL: {err:#}", provider.id());
                            }
                        }
                        Err(err) => log::warn!("Could not resolve {} product {external_id}: {err:#}", provider.id()),
                    }
                }
                ratings.extend(provider_ratings);
            }
            Lookup::Unreachable => unreachable = true,
            Lookup::NotFound => checked.push(provider.metric_id().to_owned()),
            Lookup::Skipped => {}
        }
    }
    if !ratings.is_empty() || !checked.is_empty() {
        Lookup::Found((ratings, checked))
    } else if unreachable {
        Lookup::Unreachable
    } else if applicable {
        Lookup::NotFound
    } else {
        Lookup::Skipped
    }
}

/// Parse an explicit store identifier from the metadata link dialog. GOG's
/// product API address is also accepted. Epic uses its sandbox namespace.
pub(crate) fn parse_linked_id<'a>(provider: &str, input: &'a str) -> Option<&'a str> {
    let input = input.trim();
    let id = if provider == "gog" {
        input.strip_prefix("https://api.gog.com/products/").unwrap_or(input).split(['?', '#', '/']).next()?
    } else {
        input
    };
    valid_linked_id(provider, id).then_some(id)
}

fn valid_linked_id(provider: &str, id: &str) -> bool {
    match provider {
        "gog" => !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
        // Epic's public rating endpoint identifies products by namespace ID.
        "epic" => !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        _ => false,
    }
}

fn fetch_gog(http: &Http, product_id: &str) -> Result<IndexMap<String, IntegrationRating>> {
    let url = format!("{}/v1/products/{product_id}/reviews", http.endpoints.gog_reviews.trim_end_matches('/'));
    let body = http.get(url).query(&[("language", "en-US"), ("limit", "1")]).timeout_secs(20).send_ok().and_then(|r| r.json::<Value>())?;
    let data = body.get("data").unwrap_or(&body);
    let Some(average) = data.get("overallAvgRating").and_then(Value::as_f64).filter(|n| n.is_finite() && *n > 0.0) else {
        return Ok(IndexMap::new());
    };
    let score = normalize_five_star(average);
    let count = data.get("ratingCount").and_then(Value::as_u64).or_else(|| data.get("reviewCount").and_then(Value::as_u64));
    let mut out = IndexMap::new();
    let mut rating = IntegrationRating::average_rating(score, count, "Player rating");
    rating.score_scale = Some(5.0);
    out.insert(GOG_REVIEWS_ALL_TIME.into(), rating);
    Ok(out)
}

fn fetch_epic(http: &Http, sandbox_id: &str) -> Result<IndexMap<String, IntegrationRating>> {
    let query = "query getProductResult($sandboxId: String!, $locale: String!) { RatingsPolls { getProductResult(sandboxId: $sandboxId, locale: $locale) { averageRating } } }";
    let variables = serde_json::json!({"sandboxId": sandbox_id, "locale": "en-US"});
    let url = format!("{}/graphql", http.endpoints.epic_graphql.trim_end_matches('/'));
    let body = http
        .post(url)
        .header("Content-Type", "application/json")
        .body(serde_json::json!({"query": query, "variables": variables}).to_string())
        .timeout_secs(20)
        .send_ok()
        .and_then(|r| r.json::<Value>())?;
    if body.get("errors").and_then(Value::as_array).is_some_and(|errors| !errors.is_empty()) {
        anyhow::bail!("Epic ratings GraphQL request failed");
    }
    let Some(average) =
        body.pointer("/data/RatingsPolls/getProductResult/averageRating").and_then(Value::as_f64).filter(|n| n.is_finite() && *n > 0.0)
    else {
        return Ok(IndexMap::new());
    };
    let mut out = IndexMap::new();
    let mut rating = IntegrationRating::average_rating(normalize_five_star(average), None, "Player rating");
    rating.score_scale = Some(5.0);
    out.insert(EPIC_REVIEWS_ALL_TIME.into(), rating);
    Ok(out)
}

fn normalize_five_star(value: f64) -> f64 {
    // The reviews site uses 0–5, while other GOG product responses have used
    // integer 0–50 and 0–500 scales. Normalize all three for sorting.
    let score = if value <= 5.0 {
        value * 20.0
    } else if value <= 50.0 {
        value * 2.0
    } else {
        value / 5.0
    };
    JsNum(score.clamp(0.0, 100.0)).get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_results_are_reused_until_expiry_or_explicit_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let calls = std::cell::Cell::new(0);
        let fetch = || {
            calls.set(calls.get() + 1);
            Ok(IndexMap::from([(GOG_REVIEWS_ALL_TIME.to_owned(), IntegrationRating::score(80.0))]))
        };
        assert!(matches!(cached(&paths, "gog", "123", false, fetch), Lookup::Found(_)));
        assert!(matches!(cached(&paths, "gog", "123", false, fetch), Lookup::Found(_)));
        assert_eq!(calls.get(), 1);
        assert!(matches!(cached(&paths, "gog", "123", true, fetch), Lookup::Found(_)));
        assert_eq!(calls.get(), 2);
        let path = paths.integration_reviews("gog", "123");
        let mut entry = read_cache(&path).unwrap();
        entry.fetched_at = now_ms() - REVIEW_CACHE_MS;
        json_store::write(&path, &entry).unwrap();
        assert!(matches!(cached(&paths, "gog", "123", false, fetch), Lookup::Found(_)));
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn disabled_native_store_is_not_queried() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let http = Http::new(Default::default());
        let game = GameInfo { runner: "gog".into(), app_name: "123".into(), ..Default::default() };
        let linked = std::collections::BTreeMap::from([("epic".into(), "sandbox".into())]);
        assert!(matches!(for_game(&paths, &http, &game, &linked, &|_| false, true), Lookup::Skipped));
    }

    #[test]
    fn linked_ids_are_validated_and_gog_api_urls_are_accepted() {
        assert_eq!(parse_linked_id("gog", " 1207658924 "), Some("1207658924"));
        assert_eq!(parse_linked_id("gog", "https://api.gog.com/products/1207658924?expand=1"), Some("1207658924"));
        assert_eq!(parse_linked_id("gog", "https://www.gog.com/en/game/diablo"), None);
        assert_eq!(parse_linked_id("epic", "sandbox_123"), Some("sandbox_123"));
        assert_eq!(parse_linked_id("epic", "../sandbox"), None);
    }

    #[test]
    fn epic_review_url_uses_the_library_store_url() {
        let game = GameInfo { extra: Some(serde_json::json!({"storeUrl": "https://store.epicgames.com/p/example"})), ..Default::default() };
        assert_eq!(fallback_review_url(&game).as_deref(), Some("https://store.epicgames.com/p/example"));
    }

    #[test]
    fn epic_native_id_uses_legendary_game_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let metadata = paths.legendary_config_dir().join("metadata");
        std::fs::create_dir_all(&metadata).unwrap();
        std::fs::write(metadata.join("Fall.json"), r#"{"metadata":{"namespace":"sandbox_123"}}"#).unwrap();
        let game = GameInfo { runner: "legendary".into(), app_name: "Fall".into(), ..Default::default() };
        assert_eq!(EpicReviews.external_id(&paths, &game).as_deref(), Some("sandbox_123"));
        let unsafe_game = GameInfo { app_name: "../Fall".into(), ..game };
        assert_eq!(EpicReviews.external_id(&paths, &unsafe_game), None);
    }
}
