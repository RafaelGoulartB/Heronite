//! Play time sync with GOG (`gameplay.gog.com`):
//!
//! * **Import** (`GET`): pulls `time_sum` (minutes) for GOG games never played
//!   here ([`import_store_playtime`](heronite_data::playtime::import_store_playtime)).
//! * **Upload** (`POST`): posts finished play sessions (`session_date`, `time`)
//!   so GOG's profile playtime and activity feed stay up to date, queuing
//!   sessions offline in `store_cache/gog_playtime_sync_queue.json` (Heroic's
//!   format) when the upload cannot reach GOG.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use anyhow::Result;
use heronite_data::playtime::{import_store_playtime, promote_played_of, unplayed_games, StorePlaytime};
use heronite_data::{game_config, json_store, DataPaths};
use heronite_epic::cache_store::CacheStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::api::{self, parallel_map};
use crate::cmd::Gogdl;
use crate::user::{self, Credentials};

pub const GAMEPLAY_BASE: &str = "https://gameplay.gog.com";

/// Global setting key in `config.json` -> `defaultSettings` (Heroic's key).
/// Absent or `false` means playtime sync is enabled.
pub const DISABLE_SYNC_KEY: &str = "disablePlaytimeSync";

/// One request per game never played here, so they are asked once a day.
const CHECK_EVERY_MINUTES: u64 = 24 * 60;
const CACHE: &str = "gog_playtime_import";
const QUEUE_CACHE: &str = "gog_playtime_sync_queue";
const WORKERS: usize = 4;
const AUTH_TIMEOUT: Duration = Duration::from_secs(15);

/// The data folders an import runs for (refreshes may overlap).
static RUNNING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// The data folders a queue flush currently runs for.
static SYNCING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn running() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

fn syncing() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    SYNCING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Marks an import as running for its data folder until dropped.
struct Running(PathBuf);

impl Drop for Running {
    fn drop(&mut self) {
        running().remove(&self.0);
    }
}

/// Marks a queue flush as running for its data folder until dropped.
struct Syncing(PathBuf);

impl Drop for Syncing {
    fn drop(&mut self) {
        syncing().remove(&self.0);
    }
}

/// One play session queued for upload to `gameplay.gog.com` (matches Heroic's
/// `GOGSessionSyncQueueItem` JSON layout).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaytimeSession {
    #[serde(rename = "appName")]
    pub app_name: String,
    /// Unix timestamp in seconds when the session started.
    pub session_date: i64,
    /// Whole minutes played (`>= 1`).
    pub time: u64,
}

/// Whether syncing playtime with GOG is enabled (`defaultSettings.disablePlaytimeSync != true`).
pub fn sync_enabled(paths: &DataPaths) -> bool {
    json_store::read_value(&paths.global_config()).ok().and_then(|doc| doc.get("defaultSettings")?.get(DISABLE_SYNC_KEY)?.as_bool())
        != Some(true)
}

/// Enables or disables GOG playtime sync in `config.json` -> `defaultSettings`.
pub fn set_sync_enabled(paths: &DataPaths, home: &str, enabled: bool) -> Result<()> {
    game_config::set_global_setting(paths, home, DISABLE_SYNC_KEY, Value::Bool(!enabled))
}

fn sessions_url(base: &str, app_name: &str, user_id: &str) -> String {
    format!("{base}/games/{app_name}/users/{user_id}/sessions")
}

/// `{"time_sum": <minutes>}`.
pub fn parse(doc: &Value) -> Option<u64> {
    doc.get("time_sum")?.as_f64().filter(|m| m.is_finite() && *m >= 1.0).map(|m| m as u64)
}

#[derive(Debug, PartialEq, Eq)]
enum PostOutcome {
    /// Accepted by GOG (`2xx`, normally `201 Created`).
    Sent,
    /// Permanently rejected (`4xx` other than `401`, `408`, `429`): drop from the queue.
    Rejected(u16),
    /// Token rejected (`401`): keep in queue until signed in again.
    Unauthorized,
    /// Transient HTTP error (`408`, `429`, `5xx`, other): retry later.
    RetryableHttp(u16),
    /// Network / transport failure: retry later and stop this flush pass.
    TransportError(String),
}

fn post_session(base: &str, creds: &Credentials, session: &PlaytimeSession) -> PostOutcome {
    let url = sessions_url(base, &session.app_name, &creds.user_id);
    let body = json!({
        "session_date": session.session_date,
        "time": session.time,
    });
    match api::post_json(&url, &creds.access_token, &body) {
        Ok(resp) if resp.status / 100 == 2 => PostOutcome::Sent,
        Ok(resp) if resp.status == 401 => PostOutcome::Unauthorized,
        Ok(resp) if matches!(resp.status, 408 | 429) => PostOutcome::RetryableHttp(resp.status),
        Ok(resp) if (400..500).contains(&resp.status) => PostOutcome::Rejected(resp.status),
        Ok(resp) => PostOutcome::RetryableHttp(resp.status),
        Err(err) => PostOutcome::TransportError(format!("{err:#}")),
    }
}

fn queue_path(paths: &DataPaths) -> PathBuf {
    CacheStore::new(paths, QUEUE_CACHE, None).path()
}

fn parse_queue_entries(val: Option<&Value>) -> Vec<PlaytimeSession> {
    val.and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| serde_json::from_value::<PlaytimeSession>(v.clone()).ok())
                .filter(|s| !s.app_name.is_empty() && s.time >= 1)
                .collect()
        })
        .unwrap_or_default()
}

fn read_queue(paths: &DataPaths, user_id: &str) -> Vec<PlaytimeSession> {
    let path = queue_path(paths);
    if !path.exists() {
        return Vec::new();
    }
    json_store::read_value(&path).ok().map(|doc| parse_queue_entries(doc.get(user_id))).unwrap_or_default()
}

/// Fast local check (no network, no subprocess) for whether any GOG play
/// sessions are waiting to be uploaded for `user_id`.
pub fn has_queued(paths: &DataPaths, user_id: &str) -> bool {
    !read_queue(paths, user_id).is_empty()
}

/// Appends `session` to `store_cache/gog_playtime_sync_queue.json` under
/// `user_id`, deduplicating by `(appName, session_date)`.
fn enqueue(paths: &DataPaths, user_id: &str, session: PlaytimeSession) -> Result<()> {
    let path = queue_path(paths);
    json_store::update_value(&path, |doc| {
        if !doc.is_object() {
            *doc = Value::Object(Map::new());
        }
        let obj = doc.as_object_mut().expect("object");
        let mut items = parse_queue_entries(obj.get(user_id));
        if !items.iter().any(|s| s.app_name == session.app_name && s.session_date == session.session_date) {
            items.push(session);
        }
        obj.insert(user_id.to_string(), serde_json::to_value(items)?);
        Ok(())
    })
}

/// Removes only the sessions in `done` from `user_id`'s queue (so sessions
/// enqueued concurrently while HTTP requests ran are preserved).
fn remove_from_queue(paths: &DataPaths, user_id: &str, done: &HashSet<(String, i64)>) -> Result<()> {
    let path = queue_path(paths);
    if done.is_empty() || !path.exists() {
        return Ok(());
    }
    json_store::update_value(&path, |doc| {
        let Some(obj) = doc.as_object_mut() else { return Ok(()) };
        let remaining: Vec<PlaytimeSession> =
            parse_queue_entries(obj.get(user_id)).into_iter().filter(|s| !done.contains(&(s.app_name.clone(), s.session_date))).collect();
        obj.insert(user_id.to_string(), serde_json::to_value(remaining)?);
        Ok(())
    })
}

/// Uploads a finished GOG play session to `gameplay.gog.com` (and flushes any
/// previously queued sessions on success). If offline or the request fails
/// transiently, queues the session in `store_cache/gog_playtime_sync_queue.json`
/// for retry later. Blocking, network.
pub fn sync_session(paths: &DataPaths, app_name: &str, started_at_unix: i64, elapsed: Duration) {
    let minutes = elapsed.as_secs() / 60;
    sync_session_to(paths, app_name, started_at_unix, minutes, GAMEPLAY_BASE, |p| {
        let gogdl = Gogdl::locate(p)?;
        user::credentials_within(p, &gogdl, AUTH_TIMEOUT)
    });
}

fn sync_session_to(
    paths: &DataPaths,
    app_name: &str,
    started_at_unix: i64,
    minutes: u64,
    base: &str,
    get_creds: impl FnOnce(&DataPaths) -> Result<Credentials>,
) {
    if app_name.is_empty() || minutes < 1 || !sync_enabled(paths) || !user::is_logged_in(paths) {
        return;
    }
    let session = PlaytimeSession { app_name: app_name.to_string(), session_date: started_at_unix, time: minutes };
    let creds = match get_creds(paths) {
        Ok(c) => c,
        Err(err) => {
            log::warn!("gog: could not get credentials to sync playtime for {app_name}, queuing session: {err:#}");
            if let Some(account) = user::account(paths) {
                if let Err(qerr) = enqueue(paths, &account.user_id, session) {
                    log::warn!("gog: could not queue playtime session for {app_name}: {qerr:#}");
                }
            }
            return;
        }
    };
    match post_session(base, &creds, &session) {
        PostOutcome::Sent => {
            log::info!("gog: synced {minutes} min of playtime for {app_name}");
            let flushed = flush_queue_from(paths, &creds, base);
            if flushed > 0 {
                log::info!("gog: synced {flushed} queued play session(s)");
            }
        }
        PostOutcome::Rejected(status) => {
            log::warn!("gog: server rejected playtime session for {app_name} (HTTP {status}); not retrying");
        }
        PostOutcome::Unauthorized => {
            log::warn!("gog: session token rejected (HTTP 401) while syncing playtime for {app_name}; queuing for later");
            if let Err(err) = enqueue(paths, &creds.user_id, session) {
                log::warn!("gog: could not queue playtime session for {app_name}: {err:#}");
            }
        }
        PostOutcome::RetryableHttp(status) => {
            log::warn!("gog: failed to sync playtime for {app_name} (HTTP {status}); queuing for later");
            if let Err(qerr) = enqueue(paths, &creds.user_id, session) {
                log::warn!("gog: could not queue playtime session for {app_name}: {qerr:#}");
            }
        }
        PostOutcome::TransportError(err) => {
            log::warn!("gog: failed to sync playtime for {app_name} ({err}); queuing for later");
            if let Err(qerr) = enqueue(paths, &creds.user_id, session) {
                log::warn!("gog: could not queue playtime session for {app_name}: {qerr:#}");
            }
        }
    }
}

/// Uploads queued play sessions for `creds.user_id`. Returns how many sessions
/// were accepted by GOG. Blocking, network.
pub fn flush_queue_with_creds(paths: &DataPaths, creds: &Credentials) -> usize {
    flush_queue_from(paths, creds, GAMEPLAY_BASE)
}

fn flush_queue_from(paths: &DataPaths, creds: &Credentials, base: &str) -> usize {
    if !sync_enabled(paths) {
        return 0;
    }
    let key = queue_path(paths);
    if !syncing().insert(key.clone()) {
        return 0;
    }
    let _syncing = Syncing(key);
    let queued = read_queue(paths, &creds.user_id);
    if queued.is_empty() {
        return 0;
    }
    let mut done: HashSet<(String, i64)> = HashSet::new();
    let mut sent = 0usize;
    for session in &queued {
        match post_session(base, creds, session) {
            PostOutcome::Sent => {
                done.insert((session.app_name.clone(), session.session_date));
                sent += 1;
            }
            PostOutcome::Rejected(status) => {
                log::warn!("gog: dropping queued playtime session for {} (HTTP {status})", session.app_name);
                done.insert((session.app_name.clone(), session.session_date));
            }
            PostOutcome::Unauthorized => {
                log::warn!("gog: token rejected (HTTP 401) while flushing queued playtime; keeping remaining sessions");
                break;
            }
            PostOutcome::RetryableHttp(429) => {
                log::warn!("gog: rate limited (HTTP 429) while flushing queued playtime; retrying later");
                break;
            }
            PostOutcome::RetryableHttp(status) => {
                log::warn!("gog: could not flush queued playtime for {} (HTTP {status}); retrying later", session.app_name);
            }
            PostOutcome::TransportError(err) => {
                log::warn!("gog: could not flush queued playtime for {} ({err}); retrying later", session.app_name);
                break;
            }
        }
    }
    if let Err(err) = remove_from_queue(paths, &creds.user_id, &done) {
        log::warn!("gog: updating playtime sync queue: {err:#}");
    }
    sent
}

/// Flushes queued GOG play sessions on a background thread when sync is
/// enabled, a GOG account is signed in, and the queue is non-empty. Does
/// nothing (no subprocess, no network) when the queue is empty.
pub fn flush_queue_in_background(paths: &DataPaths) {
    if !sync_enabled(paths) || !user::is_logged_in(paths) {
        return;
    }
    let Some(account) = user::account(paths) else { return };
    if !has_queued(paths, &account.user_id) {
        return;
    }
    let paths = paths.clone();
    let spawned = std::thread::Builder::new().name("gog-playtime-sync".into()).spawn(move || {
        let creds = match Gogdl::locate(&paths).and_then(|g| user::credentials_within(&paths, &g, AUTH_TIMEOUT)) {
            Ok(c) => c,
            Err(err) => {
                log::warn!("gog: could not get credentials to flush playtime queue: {err:#}");
                return;
            }
        };
        let sent = flush_queue_with_creds(&paths, &creds);
        if sent > 0 {
            log::info!("gog: synced {sent} queued play session(s)");
        }
    });
    if let Err(err) = spawned {
        log::warn!("gog: could not start playtime queue flush: {err}");
    }
}

/// [`import`] (and flushing any queued sessions first) on its own thread, so a
/// big library does not hold the refresh up. The Collection notices the new
/// times by itself.
pub fn import_in_background(paths: &DataPaths, creds: &Credentials) {
    let (paths, creds) = (paths.clone(), creds.clone());
    let spawned = std::thread::Builder::new().name("gog-playtime".into()).spawn(move || {
        let flushed = flush_queue_with_creds(&paths, &creds);
        if flushed > 0 {
            log::info!("gog: synced {flushed} queued play session(s)");
        }
        match import(&paths, &creds) {
            Ok(0) => {}
            Ok(n) => log::info!("GOG play time taken in for {n} game(s) never played here"),
            Err(err) => log::warn!("gog: reading the play time GOG counted: {err:#}"),
        }
    });
    if let Err(err) = spawned {
        log::warn!("gog: could not start the play time import: {err}");
    }
}

/// Gives the GOG games never played here the time GOG counted for them, at
/// most once a day. Blocking, network. Returns how many games got a time.
pub fn import(paths: &DataPaths, creds: &Credentials) -> Result<usize> {
    import_from(paths, creds, GAMEPLAY_BASE)
}

fn import_from(paths: &DataPaths, creds: &Credentials, base: &str) -> Result<usize> {
    let key = paths.timestamps();
    if !running().insert(key.clone()) {
        return Ok(0);
    }
    let _running = Running(key);
    let filled = import_once(paths, creds, base);
    // Whether asked today or not: the games with play time leave "Not played".
    promote_played_of(paths, "gog");
    filled
}

fn import_once(paths: &DataPaths, creds: &Credentials, base: &str) -> Result<usize> {
    if !sync_enabled(paths) {
        return Ok(0);
    }
    let checked = CacheStore::new(paths, CACHE, Some(CHECK_EVERY_MINUTES));
    if checked.get("checkedAt").is_some() {
        return Ok(0);
    }
    let mut wanted: Vec<String> = unplayed_games(paths, "gog")?.into_iter().collect();
    wanted.sort();
    let answers = parallel_map(&wanted, WORKERS, |app| {
        api::get_json(&sessions_url(base, app, &creds.user_id), &creds.access_token).map(|doc| parse(&doc))
    });
    let failed = answers.iter().filter(|a| a.is_err()).count();
    if failed > 0 {
        let first = answers.iter().find_map(|a| a.as_ref().err()).map(|e| format!("{e:#}")).unwrap_or_default();
        // Offline or signed out: asked again at the next refresh.
        if failed == wanted.len() {
            anyhow::bail!("{failed} game(s) could not be read: {first}");
        }
        log::warn!("gog: the play time of {failed} game(s) could not be read: {first}");
    }
    let items: Vec<StorePlaytime> = wanted
        .iter()
        .zip(&answers)
        .filter_map(|(app, answer)| Some(StorePlaytime { app_name: app.clone(), minutes: (*answer.as_ref().ok()?)? }))
        .collect();
    let filled = import_store_playtime(paths, &items)?.len();
    checked.set("checkedAt", Value::Bool(true))?;
    Ok(filled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::json_store;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A local `gameplay.gog.com`: `time_sum` per game, 401 without the
    /// token, 404 for others. Returns the base and the paths asked.
    fn server(times: &[(&str, u64)]) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let times: Vec<(String, u64)> = times.iter().map(|(a, m)| (a.to_string(), *m)).collect();
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut req = [0u8; 4096];
                let n = s.read(&mut req).unwrap_or(0);
                let text = String::from_utf8_lossy(&req[..n]).into_owned();
                let path = text.split_whitespace().nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(path.clone());
                let found = times.iter().find(|(app, _)| path == format!("/games/{app}/users/42/sessions"));
                let (status, body) = if !text.contains("Bearer tok") {
                    ("401 Unauthorized", String::new())
                } else if let Some((_, m)) = found {
                    ("200 OK", format!("{{\"time_sum\": {m}}}"))
                } else {
                    ("404 Not Found", String::new())
                };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (format!("http://{addr}"), asked)
    }

    fn write(path: std::path::PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn creds(token: &str) -> Credentials {
        Credentials { access_token: token.into(), user_id: "42".into(), refresh_token: String::new() }
    }

    /// Owns `fresh`, `zero` (never played anywhere) and `played` (played here).
    fn setup() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write(
            paths.gog_library(),
            r#"{"games": [
              {"runner": "gog", "app_name": "fresh", "title": "Fresh", "install": {}},
              {"runner": "gog", "app_name": "zero", "title": "Zero", "install": {}},
              {"runner": "gog", "app_name": "played", "title": "Played", "install": {}}
            ], "__timestamp": {"games": "x"}}"#,
        );
        write(paths.timestamps(), r#"{"played": {"firstPlayed": "2026-01-01T00:00:00.000Z", "lastPlayed": "", "totalPlayed": 3}}"#);
        (dir, paths)
    }

    #[test]
    fn parses_time_sum_minutes() {
        assert_eq!(parse(&serde_json::json!({"time_sum": 125})), Some(125));
        assert_eq!(parse(&serde_json::json!({"time_sum": 0})), None);
        assert_eq!(parse(&serde_json::json!({"time_sum": "5"})), None);
        assert_eq!(parse(&serde_json::json!({})), None);
    }

    #[test]
    fn fills_the_games_never_played_here_once_a_day() {
        let (_d, paths) = setup();
        let (base, asked) = server(&[("fresh", 125), ("zero", 0), ("played", 999)]);
        assert_eq!(import_from(&paths, &creds("tok"), &base).unwrap(), 1);
        let mut paths_asked = asked.lock().unwrap().clone();
        paths_asked.sort();
        // The game played here is not even asked.
        assert_eq!(paths_asked, ["/games/fresh/users/42/sessions", "/games/zero/users/42/sessions"]);
        let ts = json_store::read_value(&paths.timestamps()).unwrap();
        assert_eq!(ts["fresh"]["totalPlayed"], 125);
        assert_eq!(ts["played"]["totalPlayed"], 3);
        assert!(ts.get("zero").is_none());
        // The games with time leave "Not played", the one filled in now and the one played here.
        let metas = json_store::read_value(&paths.local_meta()).unwrap();
        assert_eq!(metas["games"]["fresh"]["completionStatusId"], "played");
        assert_eq!(metas["games"]["fresh"]["runner"], "gog");
        assert_eq!(metas["games"]["played"]["completionStatusId"], "played");
        assert_eq!(metas["games"].as_object().unwrap().len(), 2);

        // Checked today: no request until tomorrow, and nothing to promote again.
        assert_eq!(import_from(&paths, &creds("tok"), &base).unwrap(), 0);
        assert_eq!(asked.lock().unwrap().len(), 2);
        assert_eq!(heronite_data::playtime::promote_played_of(&paths, "gog"), 0);
    }

    #[test]
    fn when_every_request_fails_nothing_changes_and_it_is_asked_again() {
        let (_d, paths) = setup();
        let before = std::fs::read_to_string(paths.timestamps()).unwrap();
        let (base, asked) = server(&[("fresh", 125)]);
        let err = import_from(&paths, &creds("zz-old-token"), &base).unwrap_err();
        assert!(!format!("{err:#}").contains("zz-old-token"), "the token never shows in errors");
        assert_eq!(std::fs::read_to_string(paths.timestamps()).unwrap(), before);
        // Not marked as checked: the next refresh asks again.
        assert_eq!(import_from(&paths, &creds("tok"), &base).unwrap(), 1);
        assert_eq!(asked.lock().unwrap().len(), 4);
    }

    #[test]
    fn some_failures_keep_the_answers_that_came() {
        let (_d, paths) = setup();
        // `zero` is unknown to this server (404).
        let (base, _asked) = server(&[("fresh", 30)]);
        assert_eq!(import_from(&paths, &creds("tok"), &base).unwrap(), 1);
        assert_eq!(json_store::read_value(&paths.timestamps()).unwrap()["fresh"]["totalPlayed"], 30);
    }

    fn sign_in(paths: &DataPaths) {
        write(paths.gog_auth(), r#"{"46899977096215655":{"access_token":"tok","user_id":"42"}}"#);
        write(paths.gog_store("config"), r#"{"isLoggedIn":true,"userData":{"galaxyUserId":"42","username":"player"}}"#);
    }

    /// Local HTTP server for `POST /games/{app}/users/42/sessions`.
    /// `status_for` decides the HTTP status line for each `(path, body)` request.
    fn post_server(status_for: impl Fn(&str, &Value) -> &'static str + Send + 'static) -> (String, Arc<Mutex<Vec<(String, Value)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let header_end = loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                };
                let Some(body_start) = header_end else { continue };
                let headers = String::from_utf8_lossy(&raw[..body_start]).into_owned();
                let content_len = headers
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
                    })
                    .unwrap_or(0);
                while raw.len() < body_start + content_len {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                }
                let first = headers.lines().next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("").to_string();
                let body: Value =
                    serde_json::from_slice(&raw[body_start..body_start + content_len.min(raw.len() - body_start)]).unwrap_or(Value::Null);
                let status = if method != "POST" {
                    "405 Method Not Allowed"
                } else if !headers.contains("Bearer tok") {
                    "401 Unauthorized"
                } else {
                    log.lock().unwrap().push((path.clone(), body.clone()));
                    status_for(&path, &body)
                };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        (format!("http://{addr}"), seen)
    }

    #[test]
    fn sync_setting_defaults_on_and_disables_import_and_upload() {
        let (_d, paths) = setup();
        sign_in(&paths);
        assert!(sync_enabled(&paths));

        set_sync_enabled(&paths, "/home/u", false).unwrap();
        assert!(!sync_enabled(&paths));
        let cfg = json_store::read_value(&paths.global_config()).unwrap();
        assert_eq!(cfg["defaultSettings"][DISABLE_SYNC_KEY], Value::Bool(true));

        // Disabled: neither import nor upload touches the network or queue.
        let (base, asked) = server(&[("fresh", 125)]);
        assert_eq!(import_from(&paths, &creds("tok"), &base).unwrap(), 0);
        assert!(asked.lock().unwrap().is_empty());

        let (post_base, seen) = post_server(|_, _| "201 Created");
        sync_session_to(&paths, "123", 1_700_000_000, 15, &post_base, |_| Ok(creds("tok")));
        assert!(seen.lock().unwrap().is_empty());
        assert!(!has_queued(&paths, "42"));

        set_sync_enabled(&paths, "/home/u", true).unwrap();
        assert!(sync_enabled(&paths));
        let cfg = json_store::read_value(&paths.global_config()).unwrap();
        assert_eq!(cfg["defaultSettings"][DISABLE_SYNC_KEY], Value::Bool(false));
    }

    #[test]
    fn posts_session_to_gameplay_and_skips_short_or_logged_out() {
        let (_d, paths) = setup();
        let (base, seen) = post_server(|_, _| "201 Created");

        // Signed out: nothing sent or queued.
        sync_session_to(&paths, "1207658924", 1_700_000_000, 30, &base, |_| Ok(creds("tok")));
        assert!(seen.lock().unwrap().is_empty());

        sign_in(&paths);
        // Under 1 minute: nothing sent or queued.
        sync_session_to(&paths, "1207658924", 1_700_000_000, 0, &base, |_| Ok(creds("tok")));
        assert!(seen.lock().unwrap().is_empty());

        // Normal session: POSTs exact payload.
        sync_session_to(&paths, "1207658924", 1_700_000_000, 42, &base, |_| Ok(creds("tok")));
        let reqs = seen.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].0, "/games/1207658924/users/42/sessions");
        assert_eq!(reqs[0].1, json!({"session_date": 1_700_000_000, "time": 42}));
        assert!(!has_queued(&paths, "42"));
    }

    #[test]
    fn failed_or_offline_uploads_queue_and_flush_later_with_heroic_format() {
        let (_d, paths) = setup();
        sign_in(&paths);

        // Credential failure (e.g. offline gogdl auth) queues using saved user_id.
        sync_session_to(&paths, "100", 1_700_000_100, 12, "http://127.0.0.1:9", |_| anyhow::bail!("offline"));
        // Duplicate session_date for same app is deduplicated.
        sync_session_to(&paths, "100", 1_700_000_100, 12, "http://127.0.0.1:9", |_| anyhow::bail!("offline"));
        // 503 failure queues too.
        let (fail_base, _) = post_server(|_, _| "503 Service Unavailable");
        sync_session_to(&paths, "200", 1_700_000_200, 25, &fail_base, |_| Ok(creds("tok")));
        // 401 keeps in queue.
        sync_session_to(&paths, "300", 1_700_000_300, 7, &fail_base, |_| Ok(creds("wrong")));
        // 403 / 404 are permanent: not queued.
        let (forbidden_base, _) = post_server(|_, _| "403 Forbidden");
        sync_session_to(&paths, "403game", 1_700_000_403, 10, &forbidden_base, |_| Ok(creds("tok")));
        let (not_found_base, _) = post_server(|_, _| "404 Not Found");
        sync_session_to(&paths, "404game", 1_700_000_404, 10, &not_found_base, |_| Ok(creds("tok")));

        // Verify Heroic-compatible JSON on disk.
        let qpath = queue_path(&paths);
        let doc = json_store::read_value(&qpath).unwrap();
        assert_eq!(
            doc["42"],
            json!([
                {"appName": "100", "session_date": 1_700_000_100, "time": 12},
                {"appName": "200", "session_date": 1_700_000_200, "time": 25},
                {"appName": "300", "session_date": 1_700_000_300, "time": 7}
            ])
        );
        assert!(has_queued(&paths, "42"));

        // Flush: 100 gets transient 500 (kept, does NOT block later items),
        // 200 gets permanent 403 (dropped), 300 succeeds (sent & removed).
        let (partial_base, seen) = post_server(|path, _| {
            if path.contains("/100/") {
                "500 Internal Server Error"
            } else if path.contains("/200/") {
                "403 Forbidden"
            } else {
                "201 Created"
            }
        });
        assert_eq!(flush_queue_from(&paths, &creds("tok"), &partial_base), 1);
        assert_eq!(seen.lock().unwrap().len(), 3);
        assert_eq!(read_queue(&paths, "42"), vec![PlaytimeSession { app_name: "100".into(), session_date: 1_700_000_100, time: 12 }]);

        // Second flush succeeds for the remaining 100.
        let (ok_base, seen2) = post_server(|_, _| "201 Created");
        assert_eq!(flush_queue_from(&paths, &creds("tok"), &ok_base), 1);
        assert_eq!(seen2.lock().unwrap().len(), 1);
        assert!(!has_queued(&paths, "42"));
        let after = json_store::read_value(&qpath).unwrap();
        assert_eq!(after["42"], json!([]));
    }

    #[test]
    fn successful_session_also_flushes_older_queued_sessions() {
        let (_d, paths) = setup();
        sign_in(&paths);
        enqueue(&paths, "42", PlaytimeSession { app_name: "old".into(), session_date: 1_700_000_001, time: 10 }).unwrap();

        let (base, seen) = post_server(|_, _| "201 Created");
        sync_session_to(&paths, "new", 1_700_000_999, 5, &base, |_| Ok(creds("tok")));

        let reqs = seen.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].0, "/games/new/users/42/sessions");
        assert_eq!(reqs[1].0, "/games/old/users/42/sessions");
        assert!(!has_queued(&paths, "42"));
    }

    #[test]
    fn remove_from_queue_preserves_concurrently_added_sessions() {
        let (_d, paths) = setup();
        enqueue(&paths, "42", PlaytimeSession { app_name: "a".into(), session_date: 100, time: 5 }).unwrap();
        enqueue(&paths, "42", PlaytimeSession { app_name: "b".into(), session_date: 200, time: 8 }).unwrap();
        let done = HashSet::from([("a".to_string(), 100)]);
        remove_from_queue(&paths, "42", &done).unwrap();
        assert_eq!(read_queue(&paths, "42"), vec![PlaytimeSession { app_name: "b".into(), session_date: 200, time: 8 }]);
    }
}
