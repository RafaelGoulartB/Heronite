//! Store review lookup, links and caching against local HTTP responses.

use std::collections::BTreeMap;

use heronite_data::models::GameInfo;
use heronite_data::paths::DataPaths;
use heronite_data::reviews::{EPIC_REVIEWS_ALL_TIME, GOG_REVIEWS_ALL_TIME};
use heronite_metadata::store_reviews::for_game;
use heronite_metadata::{Http, Lookup};
use serde_json::{json, Value};

use crate::common::{Resp, Server};

#[test]
fn linked_epic_and_gog_use_their_own_product_pages_and_respect_the_cache() {
    let server = Server::start(|req| match req.path() {
        "/epic-graphql/graphql" => {
            let body: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(body["variables"]["sandboxId"], "sandbox_123");
            Resp::json(json!({"data":{"RatingsPolls":{"getProductResult":{"averageRating":4.3}}}}))
        }
        "/epic-store-graphql/graphql" => {
            let body: Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(body["variables"]["sandboxId"], "sandbox_123");
            Resp::json(json!({"data":{"Product":{"sandbox":{"product":{"slug":"example-game"}}}}}))
        }
        "/gog-reviews/v1/products/123/reviews" => Resp::json(json!({"data":{"overallAvgRating":4.5,"ratingCount":12}})),
        "/gog/products/123" => Resp::json(json!({"slug":"example_game"})),
        _ => Resp::status(404),
    });
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let http = Http::new(server.endpoints());
    let game = GameInfo { runner: "sideload".into(), app_name: "local".into(), ..Default::default() };
    let ids = BTreeMap::from([("epic".into(), "sandbox_123".into()), ("gog".into(), "123".into())]);
    let ratings = for_game(&paths, &http, &game, &ids, &|_| true, false).into_option().unwrap();
    assert_eq!(ratings[EPIC_REVIEWS_ALL_TIME].review_url.as_deref(), Some("https://store.epicgames.com/en-US/p/example-game"));
    assert_eq!(ratings[GOG_REVIEWS_ALL_TIME].review_url.as_deref(), Some("https://www.gog.com/en/game/example_game#reviews"));
    assert_eq!(server.log.lock().len(), 4);
    let cached = for_game(&paths, &http, &game, &ids, &|_| true, false).into_option().unwrap();
    assert_eq!(cached[EPIC_REVIEWS_ALL_TIME].review_url, ratings[EPIC_REVIEWS_ALL_TIME].review_url);
    assert_eq!(server.log.lock().len(), 4);
    assert!(matches!(for_game(&paths, &http, &game, &ids, &|_| false, true), Lookup::Skipped));
    assert_eq!(server.log.lock().len(), 4);
    assert!(matches!(for_game(&paths, &http, &game, &ids, &|_| true, true), Lookup::Found(_)));
    assert_eq!(server.log.lock().len(), 8);
}

#[test]
fn fetching_only_a_linked_store_also_fetches_its_reviews() {
    use heronite_metadata::{MetadataApplyArgs, MetadataService};
    use indexmap::IndexMap;

    let server = Server::start(|req| match req.path() {
        "/gog-reviews/v1/products/123/reviews" => Resp::json(json!({"data":{"overallAvgRating":4.5,"ratingCount":12}})),
        "/gog/products/123" => Resp::json(json!({"slug":"example_game"})),
        _ => Resp::status(404),
    });
    let dir = tempfile::tempdir().unwrap();
    let service = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    let args = MetadataApplyArgs {
        app_name: "local".into(),
        runner: "sideload".into(),
        title: "Example".into(),
        only_sources: Some(vec!["gog".into()]),
        only_fields: Some(vec!["communityRatings".into()]),
        pins: Some(IndexMap::from([("gog".into(), Some("123".into())), ("epic".into(), Some("sandbox_123".into()))])),
        download_images: Some(false),
        ..Default::default()
    };
    let preview = service.preview_game_metadata(&args).unwrap();
    assert!(!preview.sources.iter().any(|source| source.source == "storeReviews"));
    let saved = service.apply_preview(&preview, &args).unwrap();
    assert!(saved.community_ratings.contains_key(GOG_REVIEWS_ALL_TIME));
    assert!(!saved.community_ratings.contains_key(EPIC_REVIEWS_ALL_TIME));
    assert!(server.log.lock().iter().all(|r| r.path().starts_with("/gog")));
}

#[test]
fn a_missing_pinned_rating_does_not_fall_back_to_the_native_game() {
    let server = Server::start(|req| match req.path() {
        "/gog-reviews/v1/products/456/reviews" => Resp::json(json!({"data":{"overallAvgRating":null}})),
        "/gog-reviews/v1/products/123/reviews" => Resp::json(json!({"data":{"overallAvgRating":4.5,"ratingCount":12}})),
        _ => Resp::status(404),
    });
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let http = Http::new(server.endpoints());
    let game = GameInfo { runner: "gog".into(), app_name: "123".into(), ..Default::default() };
    let ids = BTreeMap::from([("gog".into(), "456".into())]);
    assert!(matches!(for_game(&paths, &http, &game, &ids, &|_| true, false), Lookup::NotFound));
    assert!(server.log.lock().iter().all(|r| r.path() == "/gog-reviews/v1/products/456/reviews"));
}

#[test]
fn refreshing_a_store_rating_that_was_removed_clears_it() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use heronite_metadata::{MetadataApplyArgs, MetadataService};
    use indexmap::IndexMap;

    let removed = Arc::new(AtomicBool::new(false));
    let state = removed.clone();
    let server = Server::start(move |req| match req.path() {
        "/gog-reviews/v1/products/123/reviews" => {
            let score = if state.load(Ordering::SeqCst) { Value::Null } else { json!(4.5) };
            Resp::json(json!({"data":{"overallAvgRating":score,"ratingCount":12}}))
        }
        "/gog/products/123" => Resp::json(json!({"slug":"example_game"})),
        _ => Resp::status(404),
    });
    let dir = tempfile::tempdir().unwrap();
    let service = MetadataService::with_endpoints(DataPaths::at(dir.path()), server.endpoints());
    let mut args = MetadataApplyArgs {
        app_name: "local".into(),
        runner: "sideload".into(),
        title: "Example".into(),
        only_sources: Some(vec!["gog".into()]),
        only_fields: Some(vec!["communityRatings".into()]),
        pins: Some(IndexMap::from([("gog".into(), Some("123".into()))])),
        download_images: Some(false),
        overwrite_existing: Some(true),
        ..Default::default()
    };
    let preview = service.preview_game_metadata(&args).unwrap();
    let saved = service.apply_preview(&preview, &args).unwrap();
    assert!(saved.community_ratings.contains_key(GOG_REVIEWS_ALL_TIME));
    removed.store(true, Ordering::SeqCst);
    args.pins = None;
    let refreshed = service.apply_game_metadata(&args).unwrap();
    assert!(!refreshed.community_ratings.contains_key(GOG_REVIEWS_ALL_TIME));
}

#[test]
fn a_failed_product_link_is_retried_without_refetching_the_rating() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let available = Arc::new(AtomicBool::new(false));
    let link_available = available.clone();
    let server = Server::start(move |req| match req.path() {
        "/gog-reviews/v1/products/123/reviews" => Resp::json(json!({"data":{"overallAvgRating":4.5,"ratingCount":12}})),
        "/gog/products/123" if link_available.load(Ordering::SeqCst) => Resp::json(json!({"slug":"example_game"})),
        _ => Resp::status(503),
    });
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let http = Http::new(server.endpoints());
    let game = GameInfo { runner: "gog".into(), app_name: "123".into(), ..Default::default() };
    let lookup = || for_game(&paths, &http, &game, &BTreeMap::new(), &|_| true, false).into_option().unwrap();
    assert!(lookup()[GOG_REVIEWS_ALL_TIME].review_url.is_none());
    available.store(true, Ordering::SeqCst);
    assert_eq!(lookup()[GOG_REVIEWS_ALL_TIME].review_url.as_deref(), Some("https://www.gog.com/en/game/example_game#reviews"));
    assert_eq!(server.count(|req| req.path() == "/gog-reviews/v1/products/123/reviews"), 1);
    assert_eq!(server.count(|req| req.path() == "/gog/products/123"), 2);
}
