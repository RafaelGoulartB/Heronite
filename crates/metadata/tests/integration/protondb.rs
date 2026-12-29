use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::time::Duration;

use super::common::{Resp, Server};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_data::protondb::{ProtonDbFile, ProtonDbTier};
use heronite_metadata::protondb::{
    cached_tier, refresh_library, refresh_library_all, tier, LibraryRefresh, ProtonDbProgress, LIBRARY_BATCH_SAVE, LIBRARY_WORKERS,
    MAX_AGE_SECS,
};
use heronite_metadata::Http;
use serde_json::{json, Value};

const PATH: &str = "/protondb/api/v1/reports/summaries/1245620.json";

fn server() -> Server {
    Server::start(|req| match req.path() {
        PATH => Resp::json(json!({"tier":"Gold","trendingTier":"platinum","confidence":"strong","score":0.71,"total":12})),
        "/protondb/api/v1/reports/summaries/500.json" => Resp::status(500),
        _ => Resp::status(404),
    })
}

fn hits(s: &Server) -> usize {
    s.count(|r| r.path().starts_with("/protondb/"))
}

fn backdate(dir: &Path, id: &str, days: i64) {
    let file = dir.join(format!("{id}.json"));
    let mut v: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let old = chrono::Utc::now() - chrono::Duration::days(days);
    v["fetchedAt"] = json!(old.to_rfc3339());
    fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
}

#[test]
fn fetches_once_then_serves_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let s = server();
    let http = Http::new(s.endpoints());
    assert_eq!(tier(dir.path(), &http, "1245620").as_deref(), Some("gold"));
    assert_eq!(tier(dir.path(), &http, "1245620").as_deref(), Some("gold"));
    assert_eq!(hits(&s), 1);
    assert_eq!(cached_tier(dir.path(), "1245620"), Some(("gold".into(), true)));
}

#[test]
fn stale_cache_is_refreshed_and_kept_when_the_server_fails() {
    let dir = tempfile::tempdir().unwrap();
    let s = server();
    let http = Http::new(s.endpoints());
    tier(dir.path(), &http, "1245620");
    backdate(dir.path(), "1245620", 8);
    assert_eq!(cached_tier(dir.path(), "1245620"), Some(("gold".into(), false)));
    assert_eq!(tier(dir.path(), &http, "1245620").as_deref(), Some("gold"));
    assert_eq!(hits(&s), 2);
    assert_eq!(cached_tier(dir.path(), "1245620").map(|c| c.1), Some(true));

    fs::write(
        dir.path().join("500.json"),
        json!({"tier":"silver","fetchedAt":(chrono::Utc::now() - chrono::Duration::days(9)).to_rfc3339()}).to_string(),
    )
    .unwrap();
    assert_eq!(tier(dir.path(), &http, "500").as_deref(), Some("silver"));
    let mut dead = s.endpoints();
    dead.protondb = "http://127.0.0.1:1".into();
    backdate(dir.path(), "1245620", 8);
    assert_eq!(tier(dir.path(), &Http::new(dead), "1245620").as_deref(), Some("gold"));
    assert_eq!(cached_tier(dir.path(), "1245620").map(|c| c.1), Some(false));
}

#[test]
fn library_prioritizes_in_order_and_caches_hits_and_misses_for_a_week() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let s = server();
    let http = Http::new(s.endpoints());
    let ids = ["1245620", " 10", "1245620 ", "10", "bad"].map(str::to_owned);
    let progress = Cell::new(ProtonDbProgress::default());
    let run = || refresh_library(&paths, &http, &ids, Duration::ZERO, 1, &|| false, &|p| progress.set(p), &|| {}).unwrap();

    let first = run();
    assert!(first.changed());
    assert_eq!((first.fetched, first.saved), (2, 2));
    assert_eq!(hits(&s), 2);
    assert_eq!(s.log.lock()[0].path(), PATH);
    assert_eq!(s.count(|r| r.header("User-Agent") == Some(heronite_metadata::steam_tags::USER_AGENT)), 2);
    let mut file = ProtonDbFile::load(&paths);
    assert_eq!(file.apps["1245620"].tier, Some(ProtonDbTier::Gold));
    assert_eq!(file.apps["10"].tier, None);
    assert_eq!(run(), LibraryRefresh::default());
    assert_eq!(progress.get(), ProtonDbProgress { cached: 2, ..Default::default() });
    assert_eq!(hits(&s), 2);

    file.apps["10"].fetched_at -= MAX_AGE_SECS as i64;
    json_store::write(&paths.protondb(), &file).unwrap();
    assert_eq!(run().saved, 1);
    assert_eq!(hits(&s), 3);
    assert_eq!(s.log.lock()[2].path(), "/protondb/api/v1/reports/summaries/10.json");
    assert_eq!(progress.get().cached, 2);
    let forced = refresh_library_all(&paths, &http, &ids, Duration::ZERO, 1, &|| false, &|_| {}, &|| {}).unwrap();
    assert_eq!(forced.saved, 2);
    assert_eq!(hits(&s), 5);
}

#[test]
fn throttling_stops_waiting_workers_and_keeps_the_partial_batch() {
    for status in [429, 503] {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let s = Server::start(move |req| match req.path() {
            PATH => Resp::json(json!({"tier":"silver"})),
            _ => Resp::status(status),
        });
        let http = Http::new(s.endpoints());
        let ids = ["1245620", "2", "3", "4"].map(str::to_owned);
        let progress = Cell::new(ProtonDbProgress::default());
        let result =
            refresh_library(&paths, &http, &ids, Duration::from_millis(120), LIBRARY_WORKERS, &|| false, &|p| progress.set(p), &|| {})
                .unwrap();
        assert!(result.rate_limited && result.stopped);
        assert_eq!(hits(&s), 2);
        assert_eq!(result.saved, 1);
        let file = ProtonDbFile::load(&paths);
        assert_eq!(file.apps.len(), 1);
        assert_eq!(file.apps["1245620"].tier, Some(ProtonDbTier::Silver));
        assert_eq!(progress.get(), ProtonDbProgress { done: 2, total: 4, cached: 1, rate_limited: true, ..Default::default() });
    }
}

#[test]
fn cancellation_flushes_completed_lookups() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let s = server();
    let http = Http::new(s.endpoints());
    let ids = ["1245620", "2", "3"].map(str::to_owned);
    let done = Cell::new(0);
    let batches = Cell::new(0);
    let result = refresh_library(&paths, &http, &ids, Duration::ZERO, 1, &|| done.get() == 1, &|p| done.set(p.done), &|| {
        batches.set(batches.get() + 1)
    })
    .unwrap();
    assert!(result.stopped && result.changed());
    assert_eq!((hits(&s), batches.get()), (1, 1));
    assert_eq!(ProtonDbFile::load(&paths).apps["1245620"].tier, Some(ProtonDbTier::Gold));
}

#[test]
fn unreachable_server_ends_the_pass_without_caching_a_miss() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let mut endpoints = server().endpoints();
    endpoints.protondb = "http://127.0.0.1:1".into();
    let http = Http::new(endpoints);
    let ids = ["1", "2"].map(str::to_owned);
    let result = refresh_library(&paths, &http, &ids, Duration::ZERO, 1, &|| false, &|_| {}, &|| {}).unwrap();
    assert!(result.unreachable && result.stopped && !result.changed());
    assert_eq!(result.fetched, 1);
    assert!(!paths.protondb().exists());
}

#[test]
fn repeated_errors_stop_the_pass_without_caching_invalid_summaries() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let s = Server::start(|req| match req.path() {
        PATH => Resp::json(json!({"tier":" "})),
        _ => Resp::status(500),
    });
    let http = Http::new(s.endpoints());
    let ids = ["1", "2", "3", "4", "1245620", "6"].map(str::to_owned);
    let result = refresh_library(&paths, &http, &ids, Duration::ZERO, 1, &|| false, &|_| {}, &|| {}).unwrap();
    assert!(result.stopped && !result.unreachable && !result.rate_limited);
    assert_eq!(hits(&s), 5);
    assert!(!paths.protondb().exists());
}

#[test]
fn parallel_workers_save_full_batches_and_a_remainder() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let s = server();
    let http = Http::new(s.endpoints());
    let ids: Vec<_> = (0..2 * LIBRARY_BATCH_SAVE + 7).map(|i| i.to_string()).collect();
    let batches = RefCell::new(Vec::new());
    let done = Cell::new(0);
    let result = refresh_library(
        &paths,
        &http,
        &ids,
        Duration::ZERO,
        LIBRARY_WORKERS + 1,
        &|| false,
        &|p| {
            assert_eq!(p.total, ids.len());
            if p.running && p.done > 0 {
                assert_eq!(p.done, done.get() + 1);
                done.set(p.done);
            }
        },
        &|| batches.borrow_mut().push(ProtonDbFile::load(&paths).apps.len()),
    )
    .unwrap();
    assert_eq!(done.get(), ids.len());
    assert_eq!(result.saved, ids.len());
    assert_eq!(hits(&s), ids.len());
    let batches = batches.into_inner();
    assert_eq!(batches.len(), 3);
    assert!(batches[0] >= LIBRARY_BATCH_SAVE);
    assert_eq!(batches[2], ids.len());
}

#[cfg(target_os = "linux")]
#[test]
fn service_opt_in_prioritizes_installed_pc_games_and_skips_consoles() {
    use heronite_data::source_prefs::{ids::PROTONDB, PROTONDB_LIBRARY_OPT};
    use heronite_metadata::sources::OptionValue;
    use heronite_metadata::MetadataService;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let s = server();
    let service = MetadataService::with_endpoints(paths.clone(), s.endpoints());
    json_store::write(
        &paths.sideload_library(),
        &json!({"games":[
            {"runner":"sideload","app_name":"one","title":"One","install":{}},
            {"runner":"sideload","app_name":"two","title":"Two","is_installed":true,"install":{}},
            {"runner":"sideload","app_name":"rom","title":"ROM","install":{}},
            {"runner":"sideload","app_name":"console","title":"Console","install":{}}
        ]}),
    )
    .unwrap();
    json_store::write(
        &paths.local_meta(),
        &json!({"games":{
            "one":{"appName":"one","runner":"sideload","steamAppId":"1","source":"ext:store","platformId":"other"},
            "two":{"appName":"two","runner":"sideload","steamAppId":"1245620"},
            "rom":{"appName":"rom","runner":"sideload","steamAppId":"3","launchKind":"emulator"},
            "console":{"appName":"console","runner":"sideload","steamAppId":"4","source":"ext:store","platformId":"snes"}
        }}),
    )
    .unwrap();
    service.set_source_option(PROTONDB, PROTONDB_LIBRARY_OPT, OptionValue::Switch(true)).unwrap();
    let result = service.refresh_protondb_while(false, &|| false, &|| assert!(!service.is_busy())).unwrap();
    assert_eq!(result.saved, 2);
    assert_eq!(s.log.lock()[0].path(), PATH);
    assert_eq!(s.log.lock()[1].path(), "/protondb/api/v1/reports/summaries/1.json");
    assert_eq!(service.protondb_cache_stats().rated, 1);
    assert_eq!(service.protondb_progress(), ProtonDbProgress { done: 2, total: 2, cached: 2, ..Default::default() });

    // Clear during a forced pass, after the first request has been dispatched.
    let started = Cell::new(false);
    let result = service
        .refresh_protondb_while(
            true,
            &|| {
                if started.replace(true) {
                    service.clear_protondb_cache().unwrap();
                }
                false
            },
            &|| panic!("a cleared batch should not be published"),
        )
        .unwrap();
    assert!(result.stopped);
    assert_eq!(result.fetched, 1);
    assert!(!paths.protondb().exists());
    service.clear_protondb_cache().unwrap();
    assert_eq!(service.protondb_progress(), ProtonDbProgress::default());
    assert!(!paths.protondb().exists());
}
