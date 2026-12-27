//! ProtonDB tier of a Steam game (`platinum`, `gold`, `silver`, `bronze`, `borked`, `pending`),
//! cached on disk for a week.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_data::protondb::{ProtonDbApp, ProtonDbFile, ProtonDbTier};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::covers::steam_app_id_exact;
use crate::http::Http;
use crate::util::normalize_title;

/// A cached tier older than this is fetched again.
pub const MAX_AGE_SECS: u64 = 7 * 24 * 3600;

const UNKNOWN: &str = "unknown";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CacheEntry {
    tier: String,
    fetched_at: String,
}

#[derive(Deserialize)]
struct Summary {
    #[serde(default)]
    tier: String,
}

fn valid_app_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

fn cache_file(cache_dir: &Path, steam_app_id: &str) -> PathBuf {
    cache_dir.join(format!("{steam_app_id}.json"))
}

fn read_entry(cache_dir: &Path, steam_app_id: &str, now: DateTime<Utc>) -> Option<(String, bool)> {
    if !valid_app_id(steam_app_id) {
        return None;
    }
    let entry: CacheEntry = json_store::read(&cache_file(cache_dir, steam_app_id)).ok()?;
    let tier = entry.tier.trim().to_lowercase();
    if tier.is_empty() {
        return None;
    }
    let fetched = DateTime::parse_from_rfc3339(&entry.fetched_at).ok()?;
    let age = now.signed_duration_since(fetched).num_seconds();
    Some((tier, (0..MAX_AGE_SECS as i64).contains(&age)))
}

fn write_entry(cache_dir: &Path, steam_app_id: &str, tier: &str, now: DateTime<Utc>) {
    let entry = CacheEntry { tier: tier.to_owned(), fetched_at: now.to_rfc3339() };
    if let Err(e) = json_store::write(&cache_file(cache_dir, steam_app_id), &entry) {
        log::warn!("ProtonDB cache write failed for {steam_app_id}: {e:#}");
    }
}

fn known(tier: String) -> Option<String> {
    (tier != UNKNOWN).then_some(tier)
}

/// Cached tier (lowercase, e.g. `gold`) and whether it is still fresh. No
/// network. `None` when nothing is cached or the game is unknown to ProtonDB.
pub fn cached_tier(cache_dir: &Path, steam_app_id: &str) -> Option<(String, bool)> {
    let (tier, fresh) = read_entry(cache_dir, steam_app_id, Utc::now())?;
    known(tier).map(|tier| (tier, fresh))
}

fn fetch(http: &Http, steam_app_id: &str) -> anyhow::Result<Option<String>> {
    let url = format!("{}/api/v1/reports/summaries/{steam_app_id}.json", http.endpoints.protondb);
    let resp = http.get(url).header("User-Agent", crate::steam_tags::USER_AGENT).timeout_secs(10).max_bytes(256 * 1024).send()?;
    if resp.status == 404 {
        return Ok(None);
    }
    if !resp.ok() {
        return Err(resp.error());
    }
    let summary: Summary = resp.json()?;
    let tier = summary.tier.trim().to_lowercase();
    anyhow::ensure!(!tier.is_empty(), "ProtonDB summary without a tier");
    Ok(Some(tier))
}

/// The tier of a game: the cache when fresh, else fetched and cached. A
/// network error falls back to a stale cache. `None` for unknown games and
/// for ids that are not numeric.
pub fn tier(cache_dir: &Path, http: &Http, steam_app_id: &str) -> Option<String> {
    if !valid_app_id(steam_app_id) {
        return None;
    }
    let cached = read_entry(cache_dir, steam_app_id, Utc::now());
    if let Some((tier, true)) = cached {
        return known(tier);
    }
    match fetch(http, steam_app_id) {
        Ok(found) => {
            write_entry(cache_dir, steam_app_id, found.as_deref().unwrap_or(UNKNOWN), Utc::now());
            found
        }
        Err(e) => {
            log::warn!("ProtonDB lookup failed for {steam_app_id}: {e:#}");
            cached.and_then(|(tier, _)| known(tier))
        }
    }
}

pub const LIBRARY_WORKERS: usize = 4;
pub const LIBRARY_GAP: Duration = Duration::from_millis(120);
pub const LIBRARY_BATCH_SAVE: usize = 25;
const MAX_CONSECUTIVE_ERRORS: usize = 5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProtonDbProgress {
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub cached: usize,
    pub rate_limited: bool,
    pub unreachable: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProtonDbStats {
    pub checked: usize,
    pub rated: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LibraryRefresh {
    /// Requests made, including failures.
    pub fetched: usize,
    /// Entries written, including cached 404s.
    pub saved: usize,
    pub rate_limited: bool,
    pub unreachable: bool,
    pub stopped: bool,
}

impl LibraryRefresh {
    pub fn changed(&self) -> bool {
        self.saved > 0
    }
}

pub fn cache_stats(paths: &DataPaths) -> ProtonDbStats {
    let file = ProtonDbFile::load(paths);
    ProtonDbStats { checked: file.apps.len(), rated: file.apps.values().filter(|a| a.tier.is_some()).count() }
}

/// Cached library entry for `steam_app_id`: `(tier, fresh)` where `tier` is
/// `None` for a cached 404/unknown game. No network.
pub fn cached_library_entry(paths: &DataPaths, steam_app_id: &str) -> Option<(Option<ProtonDbTier>, bool)> {
    if !valid_app_id(steam_app_id) {
        return None;
    }
    let file = ProtonDbFile::load(paths);
    let app = file.apps.get(steam_app_id)?;
    let fresh = (0..MAX_AGE_SECS as i64).contains(&(Utc::now().timestamp() - app.fetched_at));
    Some((app.tier, fresh))
}

/// Merge a single lookup without replacing the rest of the library cache.
pub fn record_tier(paths: &DataPaths, steam_app_id: &str, tier: Option<ProtonDbTier>) {
    if !valid_app_id(steam_app_id) {
        return;
    }
    let app = ProtonDbApp { tier, fetched_at: Utc::now().timestamp() };
    if let Err(e) = json_store::update::<ProtonDbFile, _>(&paths.protondb(), |file| {
        file.apps.insert(steam_app_id.to_owned(), app);
        Ok(())
    }) {
        log::warn!("ProtonDB library cache write failed for {steam_app_id}: {e:#}");
    }
}

/// Keep the caller's priority order. A recent miss is as fresh as a rating.
pub fn stale_library_ids(file: &ProtonDbFile, ids: &[String], now_secs: i64) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.iter()
        .map(|id| id.trim())
        .filter(|&id| valid_app_id(id) && seen.insert(id))
        .filter(|&id| !file.apps.get(id).is_some_and(|app| (0..MAX_AGE_SECS as i64).contains(&now_secs.saturating_sub(app.fetched_at))))
        .map(str::to_owned)
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn refresh_library(
    paths: &DataPaths,
    http: &Http,
    ids: &[String],
    gap: Duration,
    workers: usize,
    should_stop: &dyn Fn() -> bool,
    on_progress: &dyn Fn(ProtonDbProgress),
    on_batch_saved: &dyn Fn(),
) -> Result<LibraryRefresh> {
    refresh(paths, http, ids, gap, workers, false, should_stop, on_progress, on_batch_saved)
}

/// Like [`refresh_library`], including entries younger than a week.
#[allow(clippy::too_many_arguments)]
pub fn refresh_library_all(
    paths: &DataPaths,
    http: &Http,
    ids: &[String],
    gap: Duration,
    workers: usize,
    should_stop: &dyn Fn() -> bool,
    on_progress: &dyn Fn(ProtonDbProgress),
    on_batch_saved: &dyn Fn(),
) -> Result<LibraryRefresh> {
    refresh(paths, http, ids, gap, workers, true, should_stop, on_progress, on_batch_saved)
}

// Callbacks need not be Sync. Keep them on the calling thread and ask it
// for permission at the point each worker is ready to start a request.
enum Event {
    Check(mpsc::Sender<bool>),
    Completed,
    Saved,
    WriteFailed(anyhow::Error),
}

#[derive(Default)]
struct Pass {
    next_idx: AtomicUsize,
    limiter: Mutex<Option<Instant>>,
    stop_flag: AtomicBool,
    rate_limited: AtomicBool,
    unreachable: AtomicBool,
    consecutive_errors: AtomicUsize,
    fetched: AtomicUsize,
    done: AtomicUsize,
    saved: AtomicUsize,
    cached: AtomicUsize,
    pending: Mutex<Vec<(String, ProtonDbApp)>>,
    write_lock: Mutex<()>,
}

impl Pass {
    fn next<'a>(&self, todo: &'a [String], gap: Duration, events: &mpsc::Sender<Event>) -> Option<&'a str> {
        // Claim the id inside the limiter to preserve priority even when
        // several workers are waiting. Never hold the lock during HTTP.
        let mut last = self.limiter.lock();
        if self.next_idx.load(Relaxed) >= todo.len() {
            return None;
        }
        loop {
            if self.stop_flag.load(Relaxed) {
                return None;
            }
            let (reply, answer) = mpsc::channel();
            events.send(Event::Check(reply)).ok()?;
            if answer.recv().ok()? || self.stop_flag.load(Relaxed) {
                self.stop_flag.store(true, Relaxed);
                return None;
            }
            let wait = last.map_or(Duration::ZERO, |t| gap.saturating_sub(t.elapsed()));
            if wait.is_zero() {
                break;
            }
            std::thread::sleep(wait.min(Duration::from_millis(50)));
        }
        *last = Some(Instant::now());
        Some(&todo[self.next_idx.fetch_add(1, Relaxed)])
    }

    fn save(&self, paths: &DataPaths, batch: Vec<(String, ProtonDbApp)>) -> Result<()> {
        let _writing = self.write_lock.lock();
        let count = batch.len();
        let cached = json_store::update::<ProtonDbFile, _>(&paths.protondb(), |file| {
            file.apps.extend(batch);
            Ok(file.apps.len())
        })?;
        self.cached.store(cached, Relaxed);
        self.saved.fetch_add(count, Relaxed);
        Ok(())
    }

    fn worker(&self, paths: &DataPaths, http: &Http, todo: &[String], gap: Duration, events: mpsc::Sender<Event>) {
        while let Some(id) = self.next(todo, gap, &events) {
            self.fetched.fetch_add(1, Relaxed);
            match fetch(http, id) {
                Ok(found) => {
                    self.consecutive_errors.store(0, Relaxed);
                    let app = ProtonDbApp { tier: found.as_deref().and_then(ProtonDbTier::parse), fetched_at: Utc::now().timestamp() };
                    let batch = {
                        let mut pending = self.pending.lock();
                        pending.push((id.to_owned(), app));
                        (pending.len() >= LIBRARY_BATCH_SAVE).then(|| std::mem::take(&mut *pending))
                    };
                    if let Some(batch) = batch {
                        let event = match self.save(paths, batch) {
                            Ok(()) => Event::Saved,
                            Err(e) => {
                                self.stop_flag.store(true, Relaxed);
                                Event::WriteFailed(e)
                            }
                        };
                        let _ = events.send(event);
                    }
                }
                Err(e) => {
                    if e.downcast_ref::<crate::http::Refused>().is_some_and(|r| matches!(r.status, 429 | 503)) {
                        self.rate_limited.store(true, Relaxed);
                        self.stop_flag.store(true, Relaxed);
                    } else if crate::http::is_unreachable(&e) {
                        self.unreachable.store(true, Relaxed);
                        self.stop_flag.store(true, Relaxed);
                    } else if self.consecutive_errors.fetch_add(1, Relaxed) + 1 >= MAX_CONSECUTIVE_ERRORS {
                        self.stop_flag.store(true, Relaxed);
                    }
                    log::warn!("ProtonDB library lookup failed for {id}: {e:#}");
                }
            }
            if events.send(Event::Completed).is_err() {
                break;
            }
        }
    }

    fn progress(&self, total: usize, running: bool) -> ProtonDbProgress {
        ProtonDbProgress {
            running,
            done: self.done.load(Relaxed),
            total,
            cached: self.cached.load(Relaxed),
            rate_limited: self.rate_limited.load(Relaxed),
            unreachable: self.unreachable.load(Relaxed),
        }
    }
}

fn refresh(
    paths: &DataPaths,
    http: &Http,
    ids: &[String],
    gap: Duration,
    workers: usize,
    all: bool,
    should_stop: &dyn Fn() -> bool,
    on_progress: &dyn Fn(ProtonDbProgress),
    on_batch_saved: &dyn Fn(),
) -> Result<LibraryRefresh> {
    let file = ProtonDbFile::load(paths);
    let empty = ProtonDbFile::default();
    let todo = stale_library_ids(if all { &empty } else { &file }, ids, Utc::now().timestamp());
    let total = todo.len();
    let pass = Pass { cached: AtomicUsize::new(file.apps.len()), ..Default::default() };
    drop(file);
    on_progress(pass.progress(total, total > 0));
    if total == 0 {
        return Ok(LibraryRefresh::default());
    }
    let mut result = Ok(());
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        for _ in 0..workers.clamp(1, LIBRARY_WORKERS).min(total) {
            let (pass, todo, events) = (&pass, &todo, tx.clone());
            scope.spawn(move || pass.worker(paths, http, todo, gap, events));
        }
        drop(tx);
        for event in rx {
            match event {
                Event::Check(reply) => {
                    let _ = reply.send(should_stop());
                }
                Event::Completed => {
                    pass.done.fetch_add(1, Relaxed);
                    on_progress(pass.progress(total, true));
                }
                Event::Saved => on_batch_saved(),
                Event::WriteFailed(e) => result = Err(e),
            }
        }
    });
    let remaining = std::mem::take(&mut *pass.pending.lock());
    if result.is_ok() && !remaining.is_empty() {
        result = pass.save(paths, remaining);
        if result.is_ok() {
            on_batch_saved();
        }
    }
    on_progress(pass.progress(total, false));
    result?;
    Ok(LibraryRefresh {
        fetched: pass.fetched.load(Relaxed),
        saved: pass.saved.load(Relaxed),
        rate_limited: pass.rate_limited.load(Relaxed),
        unreachable: pass.unreachable.load(Relaxed),
        stopped: pass.stop_flag.load(Relaxed),
    })
}

/// A Steam id found by title is searched again after this long.
pub const TITLE_MAX_AGE_SECS: u64 = 30 * 24 * 3600;
/// "Not on Steam" is kept a shorter time (it may have been a network failure).
pub const TITLE_MISS_MAX_AGE_SECS: u64 = 3 * 24 * 3600;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct TitleEntry {
    id: Option<String>,
    fetched_at: String,
}

fn titles_file(cache_dir: &Path) -> PathBuf {
    cache_dir.join("titles.json")
}

fn read_title(cache_dir: &Path, title: &str, now: DateTime<Utc>) -> Option<Option<String>> {
    let key = normalize_title(title);
    let titles: BTreeMap<String, TitleEntry> = json_store::read(&titles_file(cache_dir)).ok()?;
    let entry = titles.get(&key)?;
    let age = now.signed_duration_since(DateTime::parse_from_rfc3339(&entry.fetched_at).ok()?).num_seconds();
    let max = if entry.id.is_some() { TITLE_MAX_AGE_SECS } else { TITLE_MISS_MAX_AGE_SECS };
    (0..max as i64).contains(&age).then(|| entry.id.clone().filter(|id| valid_app_id(id)))
}

fn write_title(cache_dir: &Path, title: &str, id: Option<&str>, now: DateTime<Utc>) {
    let entry = TitleEntry { id: id.map(str::to_owned), fetched_at: now.to_rfc3339() };
    let res = json_store::update::<BTreeMap<String, TitleEntry>, _>(&titles_file(cache_dir), |titles| {
        titles.insert(normalize_title(title), entry);
        Ok(())
    });
    if let Err(e) = res {
        log::warn!("ProtonDB title cache write failed for {title}: {e:#}");
    }
}

/// The cached Steam id of a game from another store: `Some(Some(id))` found,
/// `Some(None)` searched and not on Steam, `None` not cached (or stale). No network.
pub fn cached_steam_id_for_title(cache_dir: &Path, title: &str) -> Option<Option<String>> {
    read_title(cache_dir, title, Utc::now())
}

/// The Steam id of a game from another store, by its title (only the same
/// game, see [`steam_app_id_exact`]); cached.
pub fn steam_id_for_title(cache_dir: &Path, http: &Http, title: &str) -> Option<String> {
    if normalize_title(title).is_empty() {
        return None;
    }
    if let Some(cached) = cached_steam_id_for_title(cache_dir, title) {
        return cached;
    }
    let found = steam_app_id_exact(http, title).filter(|id| valid_app_id(id));
    write_title(cache_dir, title, found.as_deref(), Utc::now());
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn put(dir: &Path, id: &str, tier: &str, age_secs: i64) {
        write_entry(dir, id, tier, Utc::now() - Duration::seconds(age_secs));
    }

    #[test]
    fn stale_ids_keep_priority_and_expire_misses_like_ratings() {
        let mut file = ProtonDbFile::default();
        let week = MAX_AGE_SECS as i64;
        let now = 10 * week;
        for (id, age, tier) in [("1", week - 1, Some(ProtonDbTier::Gold)), ("2", 0, None), ("3", week, None), ("4", -1, None)] {
            file.apps.insert(id.into(), ProtonDbApp { tier, fetched_at: now - age });
        }
        let ids = [" 9 ", "1", "", "2", " 3", "abc", "9", "4", "3 ", "5", "5x"].map(str::to_owned);
        assert_eq!(stale_library_ids(&file, &ids, now), ["9", "3", "4", "5"]);
    }

    #[test]
    fn cached_library_entry_distinguishes_ratings_misses_and_absent_ids() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let mut file = ProtonDbFile::default();
        let now = Utc::now().timestamp();
        for (id, tier, fetched_at) in [
            ("1", Some(ProtonDbTier::Gold), now),
            ("2", None, now),
            ("3", Some(ProtonDbTier::Silver), now - MAX_AGE_SECS as i64),
            ("bad", Some(ProtonDbTier::Gold), now),
        ] {
            file.apps.insert(id.into(), ProtonDbApp { tier, fetched_at });
        }
        json_store::write(&paths.protondb(), &file).unwrap();
        assert_eq!(cached_library_entry(&paths, "1"), Some((Some(ProtonDbTier::Gold), true)));
        assert_eq!(cached_library_entry(&paths, "2"), Some((None, true)));
        assert_eq!(cached_library_entry(&paths, "3"), Some((Some(ProtonDbTier::Silver), false)));
        assert_eq!(cached_library_entry(&paths, "4"), None);
        assert_eq!(cached_library_entry(&paths, "bad"), None);
    }

    #[test]
    fn individual_ratings_merge_and_stats_distinguish_misses() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        record_tier(&paths, "../1", None);
        assert!(!paths.protondb().exists());
        record_tier(&paths, "1", Some(ProtonDbTier::Silver));
        record_tier(&paths, "2", None);
        record_tier(&paths, "1", Some(ProtonDbTier::Gold));
        assert_eq!(cache_stats(&paths), ProtonDbStats { checked: 2, rated: 1 });
        let file = ProtonDbFile::load(&paths);
        assert_eq!(file.apps["1"].tier, Some(ProtonDbTier::Gold));
        assert!(stale_library_ids(&file, &["1".into(), "2".into()], Utc::now().timestamp()).is_empty());
    }

    #[test]
    fn cache_round_trip_and_freshness() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(cached_tier(dir.path(), "1245620"), None);
        put(dir.path(), "1245620", "gold", 60);
        assert_eq!(cached_tier(dir.path(), "1245620"), Some(("gold".into(), true)));
        put(dir.path(), "1245620", "Platinum", MAX_AGE_SECS as i64 + 60);
        assert_eq!(cached_tier(dir.path(), "1245620"), Some(("platinum".into(), false)));
        put(dir.path(), "5", "gold", -3600);
        assert_eq!(cached_tier(dir.path(), "5"), Some(("gold".into(), false)));
    }

    #[test]
    fn broken_entries_and_bad_ids_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1.json"), "garbage").unwrap();
        std::fs::write(dir.path().join("2.json"), r#"{"tier":"gold","fetchedAt":"yesterday"}"#).unwrap();
        assert_eq!(cached_tier(dir.path(), "1"), None);
        assert_eq!(cached_tier(dir.path(), "2"), None);
        put(dir.path(), "3", "gold", 0);
        assert_eq!(cached_tier(dir.path(), "../3"), None);
        assert_eq!(cached_tier(dir.path(), ""), None);
        assert_eq!(tier(dir.path(), &Http::default(), "abc"), None);
    }
}
