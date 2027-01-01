//! The Epic session kept in legendary's `user.json`: read it, refresh the
//! legendary client's tokens when they are about to expire (rotating the
//! refresh token on every refresh and writing it back atomically), and redact
//! everything token-like from debug output and errors.

use std::fmt;
use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use heronite_data::{json_store, DataPaths};
use parking_lot::Mutex;
use serde_json::Value;

use super::http::{Http, Request};
use crate::session::SessionExpired;

pub(super) const TOKEN_URL: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/token";
#[cfg(target_os = "windows")]
pub(super) const API_UA: &str = "EpicGamesLauncherV2/0.137.0+gee72a20 (windows)";
#[cfg(not(target_os = "windows"))]
pub(super) const API_UA: &str = "EpicGamesLauncherV2/0.137.0+gee72a20 (linux)";
const CLIENT_ID: &str = "34a02cf8f4414e29b15921876da36f9a";
const CLIENT_SECRET: &str = "daafbccc737745039dffe53d94fc76cf";
/// Reuse a token only while more than this remains (legendary's ten minutes).
const REFRESH_MARGIN: Duration = Duration::minutes(10);

#[derive(Clone)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub account_id: String,
    pub display_name: String,
    pub country: Option<String>,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("account_id", &self.account_id)
            .field("display_name", &self.display_name)
            .field("country", &self.country)
            .finish()
    }
}

impl Session {
    /// Whether the access token is missing, unreadable or within the margin.
    pub fn needs_refresh(&self, now: DateTime<Utc>) -> bool {
        match self.expires_at {
            Some(exp) => exp <= now + REFRESH_MARGIN,
            None => true,
        }
    }
}

fn expired(reason: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(SessionExpired).context(reason.into())
}

pub(super) fn user_json(data_paths: &DataPaths) -> PathBuf {
    data_paths.legendary_config_dir().join("user.json")
}

fn parse_expiry(value: &Value) -> Option<DateTime<Utc>> {
    let text = value.as_str()?.trim();
    DateTime::parse_from_rfc3339(text).ok().map(|d| d.with_timezone(&Utc))
}

fn text_field(doc: &Value, key: &str) -> String {
    doc.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn session_from(doc: &Value, old: Option<&Session>) -> Result<Session> {
    if !doc.is_object() {
        return Err(expired("Epic account data is unreadable"));
    }
    let pick = |key: &str, fallback: Option<&str>| {
        let fresh = text_field(doc, key);
        if fresh.is_empty() {
            fallback.unwrap_or("").to_string()
        } else {
            fresh
        }
    };
    let access_token = text_field(doc, "access_token");
    if access_token.is_empty() {
        return Err(expired("Not signed in to Epic Games"));
    }
    let refresh_token = pick("refresh_token", old.map(|s| s.refresh_token.as_str()));
    let account_id = pick("account_id", old.map(|s| s.account_id.as_str()));
    if account_id.is_empty() {
        return Err(expired("Epic account id is missing"));
    }
    let expires_at = parse_expiry(doc.get("expires_at").unwrap_or(&Value::Null)).or_else(|| old.and_then(|s| s.expires_at));
    let display_name = pick("displayName", old.map(|s| s.display_name.as_str()));
    let country = {
        let fresh = text_field(doc, "country");
        if fresh.is_empty() {
            old.and_then(|s| s.country.clone())
        } else {
            Some(fresh)
        }
    };
    Ok(Session { access_token, refresh_token, expires_at, account_id, display_name, country })
}

/// Reads legendary's `user.json`. A missing or token-less file means the sign-in is gone.
pub fn load_session(data_paths: &DataPaths) -> Result<Session> {
    let path = user_json(data_paths);
    let doc = json_store::read_value(&path).map_err(|e| expired(format!("Epic account data is unreadable: {e}")))?;
    session_from(&doc, None)
}

/// The store country saved with the Epic account (fallback `US`).
pub fn store_country(data_paths: &DataPaths) -> String {
    let doc = json_store::read_value(&user_json(data_paths)).unwrap_or(Value::Null);
    let country = text_field(&doc, "country");
    if country.is_empty() {
        "US".to_string()
    } else {
        country
    }
}

fn refresh_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn basic_auth() -> String {
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}")))
}

/// A short, token-free description of an OAuth error body.
fn oauth_error(text: &str) -> String {
    let doc: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return String::new(),
    };
    let code = doc.get("errorCode").and_then(Value::as_str).unwrap_or("");
    let message = doc.get("errorMessage").and_then(Value::as_str).unwrap_or("");
    match (code.is_empty(), message.is_empty()) {
        (false, false) => format!("{code}: {message}"),
        (false, true) => code.to_string(),
        (true, false) => message.to_string(),
        (true, true) => String::new(),
    }
}

fn refresh_request(refresh_token: &str) -> Request {
    Request::post_form(
        TOKEN_URL,
        vec![("Accept", "application/json".to_string()), ("User-Agent", API_UA.to_string()), ("Authorization", basic_auth())],
        vec![("grant_type", "refresh_token"), ("refresh_token", refresh_token), ("token_type", "eg1")],
    )
}

fn write_refreshed(data_paths: &DataPaths, response: &Value) -> Result<()> {
    let Some(fields) = response.as_object() else {
        bail!("Epic token refresh returned an unexpected response");
    };
    json_store::update_value(&user_json(data_paths), |doc| {
        let Some(obj) = doc.as_object_mut() else {
            bail!("Epic account data is not an object");
        };
        for (key, value) in fields {
            obj.insert(key.clone(), value.clone());
        }
        Ok(())
    })
}

/// Returns a usable session, refreshing (and writing back the rotated tokens)
/// only when needed. `failed_access` is the token a request just got a 401 for:
/// if another refresh already replaced it on disk, that newer session is used.
pub fn refresh_session(data_paths: &DataPaths, http: &dyn Http, failed_access: Option<&str>, now: DateTime<Utc>) -> Result<Session> {
    let _guard = refresh_lock().lock();
    let current = load_session(data_paths)?;
    let stale = current.needs_refresh(now) || failed_access.is_some_and(|failed| failed == current.access_token);
    if !stale {
        return Ok(current);
    }
    if current.refresh_token.is_empty() {
        return Err(expired("Epic sign-in expired: log in again"));
    }
    let (status, text) = http.send(refresh_request(&current.refresh_token)).context("Epic token refresh failed")?;
    if status == 400 || status == 401 || status == 403 {
        let detail = oauth_error(&text);
        let reason = if detail.is_empty() {
            format!("Epic sign-in expired: log in again (HTTP {status})")
        } else {
            format!("Epic sign-in expired: log in again ({detail})")
        };
        return Err(expired(reason));
    }
    if status != 200 {
        bail!("Epic token refresh: HTTP {status}");
    }
    let response: Value = serde_json::from_str(&text).context("Epic token refresh returned invalid JSON")?;
    let has_access = response.get("access_token").and_then(Value::as_str).is_some_and(|token| !token.trim().is_empty());
    if !has_access {
        bail!("Epic token refresh response was incomplete");
    }
    let session = session_from(&response, Some(&current)).context("Epic token refresh response was incomplete")?;
    write_refreshed(data_paths, &response).context("Could not save the refreshed Epic session")?;
    Ok(session)
}

/// The token-bearing headers of the launcher API.
pub(super) fn api_headers(token: &str) -> Vec<(&'static str, String)> {
    vec![("Authorization", format!("Bearer {token}")), ("Accept", "application/json".to_string()), ("User-Agent", API_UA.to_string())]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freegames::http::{Body, Fake};
    use crate::session;
    use chrono::TimeZone;
    use heronite_data::DataPaths;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap()
    }

    fn write_user(paths: &DataPaths, doc: Value) {
        json_store::write(&user_json(paths), &doc).unwrap();
    }

    fn user_doc(expires: &str) -> Value {
        json!({
            "access_token": "old-access",
            "refresh_token": "old-refresh",
            "expires_at": expires,
            "refresh_expires_at": "2028-01-01T00:00:00.000Z",
            "account_id": "acct-1",
            "displayName": "Tester",
            "country": "DE",
            "user": "os-user"
        })
    }

    #[test]
    fn loads_legendary_session_and_redacts_it_in_debug() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, user_doc("2027-01-02T12:00:00.000Z"));
        let s = load_session(&paths).unwrap();
        assert_eq!(s.access_token, "old-access");
        assert_eq!(s.refresh_token, "old-refresh");
        assert_eq!(s.account_id, "acct-1");
        assert_eq!(s.display_name, "Tester");
        assert_eq!(s.country.as_deref(), Some("DE"));
        assert!(!s.needs_refresh(now()));
        let text = format!("{s:?}");
        assert!(!text.contains("old-access"));
        assert!(!text.contains("old-refresh"));
        assert_eq!(store_country(&paths), "DE");
    }

    #[test]
    fn missing_file_is_a_session_expired_error() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let err = load_session(&paths).unwrap_err();
        assert!(session::is_expired(&err));
        assert_eq!(store_country(&paths), "US");
    }

    #[test]
    fn fresh_session_is_returned_without_any_request() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, user_doc("2027-01-02T12:00:00.000Z"));
        let fake = Fake::new(&[]);
        let s = refresh_session(&paths, &fake, None, now()).unwrap();
        assert_eq!(s.access_token, "old-access");
        assert!(fake.sent().is_empty());
    }

    #[test]
    fn failing_token_is_replaced_when_another_writer_already_rotated_it() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, user_doc("2027-01-02T12:00:00.000Z"));
        let fake = Fake::new(&[]);
        let s = refresh_session(&paths, &fake, Some("older-access"), now()).unwrap();
        assert_eq!(s.access_token, "old-access");
        assert!(fake.sent().is_empty());
    }

    #[test]
    fn expired_session_refreshes_and_rotates_tokens_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, user_doc("2026-12-31T00:00:00.000Z"));
        let fresh = json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_at": "2027-01-03T12:00:00.000Z",
            "refresh_expires_at": "2028-01-03T12:00:00.000Z",
            "account_id": "acct-1",
            "displayName": "Tester",
            "country": "DE"
        });
        let fake = Fake::new(&[(200, &fresh.to_string())]);
        let s = refresh_session(&paths, &fake, None, now()).unwrap();
        assert_eq!(s.access_token, "new-access");
        assert_eq!(s.refresh_token, "new-refresh");
        assert_eq!(s.display_name, "Tester");
        let sent = fake.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].method, "POST");
        assert_eq!(sent[0].url, TOKEN_URL);
        let auth = sent[0].headers.iter().find(|(k, _)| *k == "Authorization").unwrap();
        let expected = base64::engine::general_purpose::STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}"));
        assert_eq!(auth.1, format!("Basic {expected}"));
        match &sent[0].body {
            Body::Form(fields) => {
                assert!(fields.contains(&("grant_type", "refresh_token".to_string())));
                assert!(fields.contains(&("token_type", "eg1".to_string())));
                assert!(fields.contains(&("refresh_token", "old-refresh".to_string())));
            }
            other => panic!("unexpected body {other:?}"),
        }
        let on_disk = json_store::read_value(&user_json(&paths)).unwrap();
        assert_eq!(on_disk["access_token"], "new-access");
        assert_eq!(on_disk["refresh_token"], "new-refresh");
        assert_eq!(on_disk["user"], "os-user", "unknown fields are preserved");
        assert_eq!(on_disk["refresh_expires_at"], "2028-01-03T12:00:00.000Z");
        let text = std::fs::read_to_string(user_json(&paths)).unwrap();
        assert!(!text.contains("old-refresh"));
        assert!(!format!("{s:?}").contains("new-access"));
    }

    #[test]
    fn rejected_refresh_is_session_expired_and_leaks_no_token() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, user_doc("2026-12-31T00:00:00.000Z"));
        let fake =
            Fake::new(&[(400, r#"{"errorCode":"errors.com.epicgames.oauth.invalid_grant","errorMessage":"Invalid refresh token"}"#)]);
        let err = refresh_session(&paths, &fake, None, now()).unwrap_err();
        assert!(session::is_expired(&err));
        let text = format!("{err:#}");
        assert!(!text.contains("old-refresh"));
        assert!(!text.contains("old-access"));
        assert!(text.contains("invalid_grant"));
        let on_disk = json_store::read_value(&user_json(&paths)).unwrap();
        assert_eq!(on_disk["refresh_token"], "old-refresh", "refused refresh leaves the file alone");
    }

    #[test]
    fn server_error_is_reported_without_marking_the_login_expired() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, user_doc("2026-12-31T00:00:00.000Z"));
        let fake = Fake::new(&[(503, "unavailable")]);
        let err = refresh_session(&paths, &fake, None, now()).unwrap_err();
        assert!(!session::is_expired(&err));
        assert!(format!("{err}").contains("HTTP 503"));
        assert!(!format!("{err:#}").contains("old-refresh"));
    }

    #[test]
    fn malformed_refresh_response_is_an_error_without_touching_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        write_user(&paths, user_doc("2026-12-31T00:00:00.000Z"));
        let fake = Fake::new(&[(200, r#"{"expires_at":"2027-01-03T12:00:00.000Z"}"#)]);
        let err = refresh_session(&paths, &fake, None, now()).unwrap_err();
        assert!(!session::is_expired(&err));
        let on_disk = json_store::read_value(&user_json(&paths)).unwrap();
        assert_eq!(on_disk["access_token"], "old-access");
    }
}
