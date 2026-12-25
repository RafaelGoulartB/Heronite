use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use heronite_data::{json_store, DataPaths};
use serde::{Deserialize, Serialize};

use crate::github::{self, ApiError, ApiReply, Budget};
use crate::repos::Source;
use crate::store;
use crate::types::WineVersionInfo;

/// A source shown again within this time is not checked again by itself.
pub const AUTO_EVERY: Duration = Duration::from_secs(6 * 3600);
/// The refresh button does nothing within this time of the last check.
pub const MANUAL_COOLDOWN: Duration = Duration::from_secs(60);
/// API calls automatic checks leave for the rest of the app.
pub const AUTO_RESERVE: u32 = 10;
const RELEASES_PER_FETCH: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckMode {
    Auto,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    Updated,
    UpToDate,
    RateLimited { until: u64 },
    Failed(String),
}

/// What a check reaches over the network; tests use a fake.
pub trait Remote: Send + Sync {
    fn feed(&self, source: &Source) -> Result<String>;
    fn releases(&self, source: &Source, count: usize, now: u64) -> ApiReply;
}

/// The real GitHub.
pub struct GitHub;

impl Remote for GitHub {
    fn feed(&self, source: &Source) -> Result<String> {
        github::feed(source)
    }
    fn releases(&self, source: &Source, count: usize, now: u64) -> ApiReply {
        github::api_releases(source, count, now)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceCheck {
    #[serde(default)]
    checked_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    feed: Option<String>,
    /// Why the last check failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remaining: Option<u32>,
    #[serde(default)]
    reset_at: u64,
    #[serde(default)]
    blocked_until: u64,
}

impl ApiState {
    fn wait_until(&self, mode: CheckMode, now: u64) -> Option<u64> {
        if self.blocked_until > now {
            return Some(self.blocked_until);
        }
        let floor = if mode == CheckMode::Auto { AUTO_RESERVE } else { 0 };
        match self.remaining {
            Some(left) if left <= floor && self.reset_at > now => Some(self.reset_at),
            _ => None,
        }
    }

    fn record(&mut self, budget: Option<Budget>) {
        if let Some(b) = budget {
            self.remaining = Some(b.remaining);
            self.reset_at = b.reset_at;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckState {
    #[serde(default)]
    sources: BTreeMap<String, SourceCheck>,
    #[serde(default)]
    api: ApiState,
}

impl CheckState {
    fn load(path: &Path) -> Self {
        json_store::read_value(path).ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }

    fn save(&self, path: &Path) {
        let value = match serde_json::to_value(self) {
            Ok(v) => v,
            Err(e) => return log::warn!("wine manager: {e}"),
        };
        if let Err(e) = json_store::update_value(path, |doc| {
            *doc = value;
            Ok(())
        }) {
            log::warn!("wine manager: saving {}: {e:#}", path.display());
        }
    }
}

fn waiting_for_files(fetched: &[WineVersionInfo]) -> bool {
    fetched.iter().find(|r| !r.version.ends_with("-latest")).is_some_and(|r| !r.downloadable())
}

fn failed(state: &mut CheckState, kind: &str, now: u64, message: String) -> CheckOutcome {
    let source = state.sources.entry(kind.to_owned()).or_default();
    source.checked_at = now;
    source.error = Some(message.clone());
    CheckOutcome::Failed(message)
}

pub(crate) fn forget_source(data_paths: &DataPaths, kind: &str) {
    let path = data_paths.wine_release_checks();
    let mut state = CheckState::load(&path);
    if state.sources.remove(kind).is_some() {
        state.save(&path);
    }
}

pub(crate) fn fetch_releases_for_probe(
    data_paths: &DataPaths,
    remote: &dyn Remote,
    source: &Source,
    count: usize,
    now: u64,
) -> std::result::Result<String, ApiError> {
    let path = data_paths.wine_release_checks();
    let mut state = CheckState::load(&path);
    if let Some(until) = state.api.wait_until(CheckMode::Manual, now) {
        return Err(ApiError::RateLimited { until });
    }
    let reply = remote.releases(source, count, now);
    state.api.record(reply.budget);
    if let Err(ApiError::RateLimited { until }) = reply.result {
        state.api.blocked_until = until;
    }
    state.save(&path);
    reply.result
}

/// Brings the cached releases of `source` up to date if needed. Blocking
/// (network). `now`: Unix seconds.
pub fn check_source(data_paths: &DataPaths, remote: &dyn Remote, source: &Source, mode: CheckMode, now: u64) -> CheckOutcome {
    let path = data_paths.wine_release_checks();
    let mut state = CheckState::load(&path);
    let kind = source.kind();
    let src_state = state.sources.get(kind).cloned().unwrap_or_default();
    let cached = store::read_releases(data_paths).iter().any(|r| r.kind == kind && r.downloadable());

    let since = now.saturating_sub(src_state.checked_at);
    let recent = since < MANUAL_COOLDOWN.as_secs() || (mode == CheckMode::Auto && cached && since < AUTO_EVERY.as_secs());
    if recent {
        // Asked again too soon after a failure: nothing is known to be up to date.
        return match src_state.error {
            Some(error) if mode == CheckMode::Manual => CheckOutcome::Failed(error),
            _ => CheckOutcome::UpToDate,
        };
    }

    // A feed that cannot be read only costs the API call it would have saved.
    let fingerprint = match remote.feed(source) {
        Ok(xml) => github::feed_fingerprint(&xml),
        Err(e) => {
            log::info!("wine manager: {kind} feed: {e:#}");
            None
        }
    };
    if cached && fingerprint.is_some() && fingerprint == src_state.feed {
        state.sources.insert(kind.to_owned(), SourceCheck { checked_at: now, feed: fingerprint, error: None });
        state.save(&path);
        return CheckOutcome::UpToDate;
    }

    if let Some(until) = state.api.wait_until(mode, now) {
        return CheckOutcome::RateLimited { until };
    }
    let reply = remote.releases(source, RELEASES_PER_FETCH, now);
    state.api.record(reply.budget);
    let outcome = match reply.result {
        Ok(body) => {
            if source.is_custom() && Source::from_kind(data_paths, kind).is_none() {
                // Removed while the check was in flight; do not write stale rows back.
                CheckOutcome::UpToDate
            } else {
                match source.parse_releases(&body).and_then(|fetched| {
                    let waiting = waiting_for_files(&fetched);
                    store::apply_fetched(data_paths, fetched).map(|_| waiting)
                }) {
                    Ok(waiting) => {
                        let feed = if waiting { None } else { fingerprint };
                        state.sources.insert(kind.to_owned(), SourceCheck { checked_at: now, feed, error: None });
                        CheckOutcome::Updated
                    }
                    Err(e) => failed(&mut state, kind, now, format!("{e:#}")),
                }
            }
        }
        Err(ApiError::RateLimited { until }) => {
            state.api.blocked_until = until;
            CheckOutcome::RateLimited { until }
        }
        Err(ApiError::Other(e)) => failed(&mut state, kind, now, e),
    };
    state.save(&path);
    outcome
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::repos::Repository;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    const DW: &str = include_str!("../tests/fixtures/dw-releases.json");

    fn feed(entry: &str) -> String {
        format!("<feed><entry><id>{entry}</id><updated>2026-09-30T13:14:54Z</updated></entry></feed>")
    }

    pub(crate) struct Fake {
        pub(crate) feed: Mutex<Result<String, String>>,
        reply: Mutex<Vec<(Result<String, ApiError>, Option<Budget>)>>,
        feed_calls: AtomicUsize,
        api_calls: AtomicUsize,
        pub(crate) asked: Mutex<Vec<Source>>,
    }

    impl Fake {
        pub(crate) fn new(feed: &str) -> Self {
            Self {
                feed: Mutex::new(Ok(feed.into())),
                reply: Mutex::new(Vec::new()),
                feed_calls: AtomicUsize::new(0),
                api_calls: AtomicUsize::new(0),
                asked: Mutex::new(Vec::new()),
            }
        }
        pub(crate) fn answer(&self, result: Result<String, ApiError>, remaining: u32) {
            self.reply.lock().unwrap().push((result, Some(Budget { remaining, reset_at: 5000 })));
        }
        fn feed_calls(&self) -> usize {
            self.feed_calls.load(Ordering::SeqCst)
        }
        fn api_calls(&self) -> usize {
            self.api_calls.load(Ordering::SeqCst)
        }
    }

    impl Remote for Fake {
        fn feed(&self, _source: &Source) -> Result<String> {
            self.feed_calls.fetch_add(1, Ordering::SeqCst);
            self.feed.lock().unwrap().clone().map_err(|e| anyhow::anyhow!(e))
        }
        fn releases(&self, source: &Source, _count: usize, _now: u64) -> ApiReply {
            self.api_calls.fetch_add(1, Ordering::SeqCst);
            self.asked.lock().unwrap().push(source.clone());
            let mut replies = self.reply.lock().unwrap();
            let (result, budget) = if replies.is_empty() { (Ok("[]".into()), None) } else { replies.remove(0) };
            ApiReply { result, budget }
        }
    }

    fn setup() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        (dir, paths)
    }

    fn dw_source() -> Source {
        Source::Builtin(Repository::DwProton)
    }

    #[test]
    fn an_unchanged_feed_costs_no_api_call() {
        let (_d, paths) = setup();
        let dw = dw_source();
        let gh = Fake::new(&feed("dwproton-11.0-14"));
        gh.answer(Ok(DW.into()), 50);
        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Auto, 1000), CheckOutcome::Updated);
        assert!(store::read_releases(&paths).iter().any(|r| r.version == "dwproton-11.0-14" && r.downloadable()));
        assert_eq!(gh.api_calls(), 1);

        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Auto, 2000), CheckOutcome::UpToDate);
        assert_eq!(gh.feed_calls(), 1);
        let later = 1000 + AUTO_EVERY.as_secs() + 1;
        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Auto, later), CheckOutcome::UpToDate);
        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Manual, later + 120), CheckOutcome::UpToDate);
        assert_eq!((gh.feed_calls(), gh.api_calls()), (3, 1));
        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Manual, later + 130), CheckOutcome::UpToDate);
        assert_eq!(gh.feed_calls(), 3);

        *gh.feed.lock().unwrap() = Ok(feed("dwproton-11.0-15"));
        gh.answer(Ok(DW.into()), 49);
        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Manual, later + 400), CheckOutcome::Updated);
        assert_eq!(gh.api_calls(), 2);
    }

    #[test]
    fn asked_again_at_once_a_failed_check_is_still_failed() {
        let (_dir, paths) = setup();
        let remote = Fake::new(&feed("a"));
        remote.answer(Err(ApiError::Other("no route".into())), 50);
        let failed = CheckOutcome::Failed("no route".into());
        assert_eq!(check_source(&paths, &remote, &dw_source(), CheckMode::Manual, 1000), failed);
        assert_eq!(check_source(&paths, &remote, &dw_source(), CheckMode::Manual, 1010), failed);
        assert_eq!(remote.api_calls(), 1, "GitHub is not asked twice");
        remote.answer(Ok(DW.into()), 49);
        assert_eq!(check_source(&paths, &remote, &dw_source(), CheckMode::Manual, 1100), CheckOutcome::Updated);
        assert_eq!(check_source(&paths, &remote, &dw_source(), CheckMode::Manual, 1110), CheckOutcome::UpToDate);
    }

    #[test]
    fn a_spent_budget_blocks_every_call_until_the_reset() {
        let (_d, paths) = setup();
        let dw = dw_source();
        let gh = Fake::new(&feed("a"));
        gh.answer(Err(ApiError::RateLimited { until: 5000 }), 0);
        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Manual, 1000), CheckOutcome::RateLimited { until: 5000 });
        let state = CheckState::load(&paths.wine_release_checks());
        assert_eq!(state.api.blocked_until, 5000);
        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Manual, 1100), CheckOutcome::RateLimited { until: 5000 });
        assert_eq!(gh.api_calls(), 1);
        gh.answer(Ok(DW.into()), 59);
        assert_eq!(check_source(&paths, &gh, &dw, CheckMode::Manual, 5001), CheckOutcome::Updated);
    }
}
