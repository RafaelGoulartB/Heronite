use std::fs::{self, File, OpenOptions, TryLockError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use heronite_data::{proc::Cancel, DataPaths};
use heronite_i18n::tr;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;

use crate::butler::{Butler, Daemon};
use crate::db::{self, Account};
use crate::library;

/// Where the user makes an API key.
pub const KEYS_URL: &str = "https://itch.io/user/settings/api-keys";

/// Heronite's OAuth application on itch.io. The ID is public: the sign-in uses PKCE and no client secret.
const OAUTH_CLIENT_ID: &str = "a8d12b6b60c9cc3f2cca90ccd516ccfc";
/// The address registered for that application.
const OAUTH_REDIRECT_URI: &str = "heronite://itch-auth";
const OAUTH_REQUEST_LIFETIME: Duration = Duration::from_secs(15 * 60);
/// Read-only scopes for account, owned games, collections and downloads.
/// Existing tokens must be reauthorized to obtain newly requested scopes.
const OAUTH_SCOPES: &str = "profile:me profile:owned profile:collections collection:view game:view:uploads";

pub struct OAuthLoginRequest {
    pub url: String,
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
    pub fn expired(&self) -> bool {
        self.started.elapsed() >= OAUTH_REQUEST_LIFETIME
    }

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

/// Whether the browser can hand `heronite://itch-auth` to the running app. Not in a Flatpak: a second instance does not see the first
/// one's socket there.
pub fn oauth_available() -> bool {
    cfg!(target_os = "linux") && !heronite_platform::flatpak::active()
}

/// Creates itch.io's official OAuth 2.0 Authorization Code + PKCE request.
pub fn begin_oauth() -> Result<OAuthLoginRequest> {
    let mut verifier_bytes = [0u8; 32];
    let mut state_bytes = [0u8; 32];
    getrandom::fill(&mut verifier_bytes).map_err(|e| anyhow::anyhow!("creating itch.io PKCE verifier: {e}"))?;
    getrandom::fill(&mut state_bytes).map_err(|e| anyhow::anyhow!("creating itch.io OAuth state: {e}"))?;
    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let state = URL_SAFE_NO_PAD.encode(state_bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse("https://itch.io/user/oauth")?;
    url.query_pairs_mut()
        .append_pair("client_id", OAUTH_CLIENT_ID)
        .append_pair("scope", OAUTH_SCOPES)
        .append_pair("redirect_uri", OAUTH_REDIRECT_URI)
        .append_pair("response_type", "code")
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(OAuthLoginRequest { url: url.to_string(), verifier, state, started: Instant::now() })
}

/// Completes a browser callback only for the in-flight request that issued its
/// state value. Butler owns the resulting OAuth credentials.
pub fn complete_oauth(paths: &DataPaths, butler: &Butler, request: &OAuthLoginRequest, callback: &OAuthCallback) -> Result<Account> {
    let code = callback_code(request, callback)?;
    let _profile = profile_lock(paths)?;
    let mut daemon = butler.start(paths)?;
    let params = json!({
        "code": code,
        "codeVerifier": request.verifier,
        "redirectUri": OAUTH_REDIRECT_URI,
        "clientId": OAUTH_CLIENT_ID,
    });
    let profile = daemon.call("Profile.LoginWithOAuthCode", params).map_err(|e| e.context(tr!("itch.io did not complete the sign-in")))?;
    finish_login(paths, daemon, &profile)?.context(tr!("itch.io did not complete the sign-in"))
}

fn callback_code<'a>(request: &OAuthLoginRequest, callback: &'a OAuthCallback) -> Result<&'a str> {
    anyhow::ensure!(request.matches_state(callback), "itch.io sign-in callback did not match the pending login request");
    anyhow::ensure!(!request.expired(), tr!("This itch.io sign-in has expired: log in again"));
    // Declined in the browser: there is an error instead of a code.
    callback.code.as_deref().context(tr!("itch.io did not complete the sign-in"))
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

/// Serializes Butler calls that write or select a profile, even across Heronite instances.
pub(crate) fn profile_lock(paths: &DataPaths) -> Result<File> {
    let file = profile_lock_file(paths)?;
    file.lock()?;
    Ok(file)
}

pub(crate) fn profile_lock_until(paths: &DataPaths, deadline: Instant, cancel: &Cancel) -> Result<File> {
    lock_until(profile_lock_file(paths)?, deadline, cancel)
}

pub(crate) fn lock_until(file: File, deadline: Instant, cancel: &Cancel) -> Result<File> {
    loop {
        anyhow::ensure!(!cancel.is_requested(), "the installation was canceled");
        anyhow::ensure!(Instant::now() < deadline, "another itch.io operation is still running");
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            Err(TryLockError::Error(err)) => return Err(err.into()),
        }
    }
}

fn profile_lock_file(paths: &DataPaths) -> Result<File> {
    let path = paths.itch_db().with_file_name("profile.lock");
    fs::create_dir_all(path.parent().context("missing itch.io data directory")?)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

/// Signs in with `key` (the only account: an earlier one is signed out).
pub fn login(paths: &DataPaths, butler: &Butler, key: &str) -> Result<Account> {
    let key = clean_key(key);
    anyhow::ensure!(!key.is_empty(), tr!("Paste your itch.io API key"));
    let _profile = profile_lock(paths)?;
    let mut daemon = butler.start(paths)?;
    let profile = daemon
        .call("Profile.LoginWithAPIKey", json!({ "apiKey": key }))
        .map_err(|e| e.context(tr!("itch.io did not accept the API key")))?;
    finish_login(paths, daemon, &profile)?.context(tr!("itch.io did not accept the API key"))
}

/// Forgets the other accounts of butler; the one signed in, when butler saved it.
fn finish_login(paths: &DataPaths, mut daemon: Daemon, profile: &Value) -> Result<Option<Account>> {
    let id = profile.pointer("/profile/id").and_then(Value::as_i64).context("butler gave no profile")?;
    for other in profiles(&mut daemon)?.into_iter().filter(|p| *p != id) {
        daemon.call("Profile.Forget", json!({ "profileId": other }))?;
    }
    // butler keeps the files of a game for a while whoever asked: another account can have other ones.
    if let Err(err) = daemon.call("Fetch.ExpireAll", json!({})) {
        log::warn!("itch: clearing what butler keeps of the last account: {err:#}");
    }
    drop(daemon);
    // Without the last account's games and updates, should the refresh that follows fail.
    crate::ops::forget_updates(paths);
    library::forget_collections(paths, Some(id));
    if heronite_data::store_libraries::Source::Itch.enabled(paths) {
        if let Err(err) = library::write_library(paths) {
            log::warn!("itch: rebuilding the library: {err:#}");
        }
    }
    Ok(db::account(paths).filter(|account| account.profile_id == id))
}

pub(crate) fn profiles(daemon: &mut Daemon) -> Result<Vec<i64>> {
    profile_ids(daemon.call("Profile.List", json!({}))?)
}

pub(crate) fn profile_ids(list: Value) -> Result<Vec<i64>> {
    let Some(profiles) = list.get("profiles") else { anyhow::bail!("Butler omitted the profile list") };
    if profiles.is_null() {
        return Ok(Vec::new());
    }
    profiles
        .as_array()
        .context("Butler returned an invalid profile list")?
        .iter()
        .map(|profile| profile.get("id").and_then(Value::as_i64).context("Butler returned an invalid profile ID"))
        .collect()
}

/// Signs out: butler forgets the key, and the library keeps only the installed games (their files stay), with no updates.
pub fn logout(paths: &DataPaths) -> Result<()> {
    let _profile = profile_lock(paths)?;
    if db::account(paths).is_some() {
        let butler = Butler::locate_or_install(paths)?;
        let mut daemon = butler.start(paths)?;
        for id in profiles(&mut daemon)? {
            daemon.call("Profile.Forget", json!({ "profileId": id }))?;
        }
    }
    crate::ops::forget_updates(paths);
    library::forget_collections(paths, None);
    library::signed_out(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn account_change_lock_excludes_another_helper_caller() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let locked = profile_lock(&paths).unwrap();
        let contender = OpenOptions::new().read(true).write(true).open(paths.itch_db().with_file_name("profile.lock")).unwrap();
        assert!(contender.try_lock().is_err());
        drop(locked);
        contender.try_lock().unwrap();
    }

    #[test]
    fn a_pasted_key_is_cleaned() {
        assert_eq!(clean_key("  abc123 \n"), "abc123");
        assert_eq!(clean_key("\"abc123\""), "abc123");
        assert_eq!(clean_key("Bearer abc123"), "abc123");
        assert_eq!(clean_key(" "), "");
    }
    #[test]
    fn browser_login_uses_pkce_s256_and_a_custom_callback() {
        let request = begin_oauth().unwrap();
        let url = Url::parse(&request.url).unwrap();
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(request.verifier.as_bytes()));
        assert_eq!(url.path(), "/user/oauth");
        assert_eq!(query["client_id"], OAUTH_CLIENT_ID);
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
        let request = begin_oauth().unwrap();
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

        let mut request = begin_oauth().unwrap();
        let callback = OAuthCallback::from_parts(Some(&request.state), Some("private-code-fixture"), None).unwrap();
        assert!(!format!("{callback:?}").contains("private-code-fixture"));
        assert!(!format!("{callback:?}").contains(&request.state));
        request.started -= OAUTH_REQUEST_LIFETIME;
        assert!(callback_code(&request, &callback).unwrap_err().to_string().contains("expired"));
    }
}
