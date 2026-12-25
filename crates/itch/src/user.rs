use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;

use crate::butler::{Butler, Daemon};
use crate::db::{self, Account};
use crate::library;

/// Where the user makes an API key.
pub const KEYS_URL: &str = "https://itch.io/user/settings/api-keys";

pub const OAUTH_REDIRECT_URI: &str = "heronite://itch-auth";
const OAUTH_REQUEST_LIFETIME: Duration = Duration::from_secs(15 * 60);
/// Read-only scopes for account, owned games, collections and downloads.
/// Existing tokens must be reauthorized to obtain newly requested scopes.
pub const OAUTH_SCOPES: &str = "profile:me profile:owned profile:collections collection:view game:view:uploads";

pub struct OAuthLoginRequest {
    pub url: String,
    client_id: String,
    verifier: String,
    state: String,
    started: Instant,
}

#[derive(Clone, PartialEq, Eq)]
pub struct OAuthCallback {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

impl OAuthCallback {
    /// The browser redirect and the single-instance message use the same limits.
    pub fn from_parts(state: Option<&str>, code: Option<&str>, error: Option<&str>) -> Option<Self> {
        fn checked(value: &str, limit: usize) -> Option<String> {
            (!value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)).then(|| value.to_owned())
        }

        let state = Some(checked(state?, 256)?);
        match (code, error) {
            (Some(code), None) => Some(Self { state, code: Some(checked(code, 2048)?), error: None }),
            (None, Some(error)) => Some(Self { state, code: None, error: Some(checked(error, 160)?) }),
            _ => None,
        }
    }
}

impl OAuthLoginRequest {
    pub fn matches_state(&self, callback: &OAuthCallback) -> bool {
        callback.state.as_deref() == Some(self.state.as_str())
    }
}

impl std::fmt::Debug for OAuthCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthCallback")
            .field("code", &self.code.as_ref().map(|_| "[redacted]"))
            .field("state", &self.state.as_ref().map(|_| "[redacted]"))
            .field("error", &self.error.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

pub fn oauth_client_id() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let configured = |id: &str| (!id.trim().is_empty()).then(|| id.trim().to_owned());
    std::env::var("HERONITE_ITCH_CLIENT_ID")
        .ok()
        .as_deref()
        .and_then(configured)
        .or_else(|| option_env!("HERONITE_ITCH_CLIENT_ID").and_then(configured))
}

/// Creates itch.io's official OAuth 2.0 Authorization Code + PKCE request.
pub fn begin_oauth(client_id: &str) -> Result<OAuthLoginRequest> {
    anyhow::ensure!(!client_id.trim().is_empty(), "itch.io browser sign-in is not configured (missing OAuth client ID)");
    let mut verifier_bytes = [0u8; 32];
    let mut state_bytes = [0u8; 32];
    getrandom::fill(&mut verifier_bytes).map_err(|e| anyhow::anyhow!("creating itch.io PKCE verifier: {e}"))?;
    getrandom::fill(&mut state_bytes).map_err(|e| anyhow::anyhow!("creating itch.io OAuth state: {e}"))?;
    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let state = URL_SAFE_NO_PAD.encode(state_bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse("https://itch.io/user/oauth")?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("scope", OAUTH_SCOPES)
        .append_pair("redirect_uri", OAUTH_REDIRECT_URI)
        .append_pair("response_type", "code")
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(OAuthLoginRequest { url: url.to_string(), client_id: client_id.to_string(), verifier, state, started: Instant::now() })
}

/// Completes a browser callback only for the in-flight request that issued its
/// state value. Butler owns the resulting OAuth credentials.
pub fn complete_oauth(paths: &DataPaths, butler: &Butler, request: &OAuthLoginRequest, callback: &OAuthCallback) -> Result<Account> {
    let code = callback_code(request, callback)?;
    let mut daemon = butler.start(paths)?;
    let profile = daemon.call(
        "Profile.LoginWithOAuthCode",
        json!({
            "code": code,
            "codeVerifier": request.verifier,
            "redirectUri": OAUTH_REDIRECT_URI,
            "clientId": request.client_id,
        }),
    )?;
    let account = finish_login(paths, daemon, &profile)?;
    library::write_library(paths)?;
    Ok(account)
}

fn callback_code<'a>(request: &OAuthLoginRequest, callback: &'a OAuthCallback) -> Result<&'a str> {
    anyhow::ensure!(request.matches_state(callback), "itch.io sign-in callback did not match the pending login request");
    anyhow::ensure!(request.started.elapsed() < OAUTH_REQUEST_LIFETIME, "The itch.io sign-in request expired. Open it again to continue.");
    anyhow::ensure!(callback.error.is_none(), "itch.io sign-in was declined or could not be completed");
    callback.code.as_deref().filter(|s| !s.is_empty()).context("itch.io sign-in callback did not include an authorization code")
}

/// Whether an account is signed in. Reads the database, runs nothing.
pub fn is_logged_in(paths: &DataPaths) -> bool {
    db::account(paths).is_some()
}

/// The signed-in account.
pub fn account(paths: &DataPaths) -> Option<Account> {
    db::account(paths)
}

/// The key as pasted: trimmed, without the quotes or `Bearer ` a copy can carry.
fn clean_key(text: &str) -> String {
    let key = text.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    key.strip_prefix("Bearer ").unwrap_or(key).trim().to_string()
}

/// Signs in with `key` (the only account: an earlier one is signed out).
pub fn login(paths: &DataPaths, butler: &Butler, key: &str) -> Result<Account> {
    let key = clean_key(key);
    anyhow::ensure!(!key.is_empty(), tr!("Paste your itch.io API key"));
    let mut daemon = butler.start(paths)?;
    let profile = daemon
        .call("Profile.LoginWithAPIKey", json!({ "apiKey": key }))
        .map_err(|e| e.context(tr!("itch.io did not accept the API key")))?;
    finish_login(paths, daemon, &profile)
}

fn finish_login(paths: &DataPaths, mut daemon: Daemon, profile: &Value) -> Result<Account> {
    let id = profile.pointer("/profile/id").and_then(Value::as_i64).context("butler gave no profile")?;
    for other in profiles(&mut daemon)?.into_iter().filter(|p| *p != id) {
        daemon.call("Profile.Forget", json!({ "profileId": other }))?;
    }
    drop(daemon);
    db::account(paths).filter(|account| account.profile_id == id).context("Butler did not save the authenticated itch.io profile")
}

pub(crate) fn profiles(daemon: &mut Daemon) -> Result<Vec<i64>> {
    let list = daemon.call("Profile.List", json!({}))?;
    Ok(list.get("profiles").and_then(Value::as_array).into_iter().flatten().filter_map(|p| p.get("id").and_then(Value::as_i64)).collect())
}

/// Signs out: butler forgets the key, and the library keeps only the installed games (their files stay), with no updates.
pub fn logout(paths: &DataPaths) -> Result<()> {
    if db::account(paths).is_some() {
        let butler = Butler::locate_or_install(paths)?;
        let mut daemon = butler.start(paths)?;
        for id in profiles(&mut daemon)? {
            daemon.call("Profile.Forget", json!({ "profileId": id }))?;
        }
    }
    crate::ops::forget_updates(paths);
    library::write_library(paths)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_key_is_cleaned() {
        assert_eq!(clean_key("  abc123 \n"), "abc123");
        assert_eq!(clean_key("\"abc123\""), "abc123");
        assert_eq!(clean_key("Bearer abc123"), "abc123");
        assert_eq!(clean_key(" "), "");
    }
    #[test]
    fn browser_login_uses_pkce_s256_and_a_custom_callback() {
        let request = begin_oauth("public-client-123").unwrap();
        let url = Url::parse(&request.url).unwrap();
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(request.verifier.as_bytes()));
        assert_eq!(url.path(), "/user/oauth");
        assert_eq!(query["client_id"], "public-client-123");
        assert_eq!(query["scope"], OAUTH_SCOPES);
        assert!(query["scope"].split_whitespace().any(|scope| scope == "collection:view"));
        assert!(!query["scope"].split_whitespace().any(|scope| scope == "collection:edit"));
        assert_eq!(query["redirect_uri"], OAUTH_REDIRECT_URI);
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["code_challenge"], challenge);
        assert_eq!(query["state"], request.state);
        assert_ne!(request.verifier, request.state);
    }

    #[test]
    fn callback_state_is_bound_to_the_login_request() {
        let request = begin_oauth("public-client-123").unwrap();
        let good = OAuthCallback { code: Some("not-a-real-code".into()), state: Some(request.state.clone()), error: None };
        assert_eq!(callback_code(&request, &good).unwrap(), "not-a-real-code");
        let wrong = OAuthCallback { state: Some("another-login".into()), ..good };
        assert!(callback_code(&request, &wrong).unwrap_err().to_string().contains("did not match"));
    }
    #[test]
    fn oauth_callbacks_reject_ambiguous_results_and_redact_their_codes() {
        assert!(OAuthCallback::from_parts(Some("state"), Some(""), None).is_none());
        assert!(OAuthCallback::from_parts(Some("state"), Some("code"), Some("error")).is_none());
        assert!(OAuthCallback::from_parts(Some("bad\nstate"), None, Some("error")).is_none());

        let mut request = begin_oauth("public-client-123").unwrap();
        let callback = OAuthCallback::from_parts(Some(&request.state), Some("private-code-fixture"), None).unwrap();
        assert!(!format!("{callback:?}").contains("private-code-fixture"));
        assert!(!format!("{callback:?}").contains(&request.state));
        request.started -= OAUTH_REQUEST_LIFETIME;
        assert!(callback_code(&request, &callback).unwrap_err().to_string().contains("expired"));
    }
}
