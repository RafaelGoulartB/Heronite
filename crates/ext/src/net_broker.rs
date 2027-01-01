//! Network brokers for general extensions.
//!
//! - [`PublicHttpBroker`]: manifest/granted hosts only, public-only DNS/IP, every
//!   redirect re-checked, byte and request budgets, scrubbed errors.
//! - [`LocalHttpBroker`]: granted local origins only, strict inverse IP check
//!   (loopback, RFC 1918, Tailscale's 100.64.0.0/10, ULA), same-origin redirects,
//!   `pin-first-use` TLS: a certificate the usual roots accept for the name, else the pinned one.
//! - [`CookieJarStore`]: sealed per-session cookies, attached only to the session's
//!   domain and subdomains, never exposed to guest JS.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use heronite_images::public::{agent as public_agent, not_public};
use heronite_package::id::{https_url, sha256_hex};
use heronite_package::net::{check as check_host_rules, scrub, shown, HostRule, RateLimiter};
use parking_lot::Mutex;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme, StreamOwned};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use serde::{Deserialize, Serialize};
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout, TcpConnector, Transport, TransportAdapter,
};
use ureq::Agent;
use url::Url;

use crate::lists::ListFetcher;
use crate::manifest::{Manifest, TlsPolicy};
use crate::permissions::{origin_of, GrantStore};
use crate::ExtError;

/// Maximum bytes accepted in a single HTTP response (2 MiB).
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum cumulative response bytes accepted across one host invocation (6 MiB).
pub const MAX_CALL_BYTES: usize = 6 * 1024 * 1024;
/// Default maximum HTTP requests allowed within one invocation budget.
pub const DEFAULT_MAX_REQUESTS_PER_CALL: u32 = 32;
/// Maximum HTTP redirects followed per request.
pub const MAX_REDIRECTS: u32 = 5;
/// Maximum request body size sent by an extension (2 MiB).
pub const MAX_REQUEST_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Default request timeout.
pub const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// Maximum wait allowed for a rate-limit slot before rejecting the call.
pub const MAX_RATE_WAIT: Duration = Duration::from_secs(15);
/// The error of a request that found no rate-limit slot in [`MAX_RATE_WAIT`].
pub const RATE_LIMITED: &str = "rate limit exceeded for this extension";

/// Secret-store service name for sealed extension cookie jars.
pub const COOKIE_SECRET_SERVICE: &str = "heronite-ext-cookies";

/// Concrete [`ListFetcher`] backed by [`heronite_images::public::agent`],
/// enforcing HTTPS-only URLs, public IPs only (no proxies, no private ranges),
/// redirect re-checks, and strict byte caps.
#[derive(Debug, Clone)]
pub struct UreqListFetcher {
    timeout: Duration,
}

impl Default for UreqListFetcher {
    fn default() -> Self {
        Self { timeout: Duration::from_secs(30) }
    }
}

impl UreqListFetcher {
    pub fn new(timeout: Duration) -> Self {
        Self { timeout }
    }

    fn shared_agent() -> &'static Agent {
        static AGENT: OnceLock<Agent> = OnceLock::new();
        AGENT.get_or_init(|| {
            public_agent(
                Agent::config_builder()
                    .http_status_as_error(false)
                    .max_redirects(0)
                    .max_redirects_will_error(false)
                    .user_agent("heronite-ext/1"),
            )
        })
    }
}

impl ListFetcher for UreqListFetcher {
    fn fetch(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        let mut current = Url::parse(url).map_err(|_| "not an address".to_owned())?;
        let agent = Self::shared_agent();
        for _ in 0..=MAX_REDIRECTS {
            current.set_fragment(None);
            if !https_url(current.as_str()) {
                return Err(format!("{}: only https addresses without credentials are allowed", shown(current.as_str())));
            }
            let req = agent.get(current.as_str()).config().timeout_global(Some(self.timeout)).build();
            let mut resp = req.call().map_err(|e| match not_public(&e) {
                Some(n) => n.to_string(),
                None => scrub(&format!("{}: {e}", shown(current.as_str()))),
            })?;
            let status = resp.status().as_u16();
            if (300..400).contains(&status) {
                let loc = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| format!("{}: HTTP {status}", shown(current.as_str())))?;
                current = current.join(loc).map_err(|_| format!("{}: invalid redirect target", shown(current.as_str())))?;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(format!("{}: HTTP {status}", shown(current.as_str())));
            }
            let mut bytes = Vec::new();
            resp.body_mut()
                .as_reader()
                .take(max_bytes.saturating_add(1))
                .read_to_end(&mut bytes)
                .map_err(|e| scrub(&format!("{}: {e}", shown(current.as_str()))))?;
            if bytes.len() as u64 > max_bytes {
                return Err(format!("{}: larger than {max_bytes} bytes", shown(current.as_str())));
            }
            return Ok(bytes);
        }
        Err(format!("{}: more than {MAX_REDIRECTS} redirects", shown(current.as_str())))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
}

impl HttpMethod {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_uppercase().as_str() {
            "GET" => Ok(Self::Get),
            "POST" => Ok(Self::Post),
            "PUT" => Ok(Self::Put),
            "PATCH" => Ok(Self::Patch),
            "DELETE" => Ok(Self::Delete),
            "HEAD" => Ok(Self::Head),
            other => Err(format!("unsupported HTTP method \"{}\"", crate::manifest::shown(other))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
        }
    }

    fn has_body(self) -> bool {
        matches!(self, Self::Post | Self::Put | Self::Patch | Self::Delete)
    }
}

/// What a request does with a redirect answer (`redirect` of the http host
/// calls and the `http` effect).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RedirectMode {
    /// Follows up to [`MAX_REDIRECTS`], each target checked like the first address.
    #[default]
    Follow,
    /// Answers the first response as it is, a 3xx with its `location` included;
    /// nothing is sent to the target.
    Manual,
}

impl RedirectMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "follow" => Ok(Self::Follow),
            "manual" => Ok(Self::Manual),
            other => Err(format!("redirect \"{}\" is not \"follow\" or \"manual\"", crate::manifest::shown(other))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub session_id: Option<String>,
    pub timeout: Option<Duration>,
    pub redirect: RedirectMode,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            url: url.into(),
            headers: BTreeMap::new(),
            body: None,
            session_id: None,
            timeout: None,
            redirect: RedirectMode::Follow,
        }
    }

    pub fn post(url: impl Into<String>, body: Vec<u8>) -> Self {
        Self { method: HttpMethod::Post, body: Some(body), ..Self::get(url) }
    }
}

/// Safe HTTP response returned to guest JS (never contains `Cookie` or `Set-Cookie`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub url: String,
}

impl HttpResponse {
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Tracks cumulative bytes and request count across a single invocation/job.
#[derive(Debug)]
pub struct CallBudget {
    max_requests: u32,
    max_response_bytes: usize,
    max_total_bytes: usize,
    requests_used: AtomicU32,
    bytes_used: AtomicUsize,
}

impl Default for CallBudget {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_REQUESTS_PER_CALL, MAX_RESPONSE_BYTES, MAX_CALL_BYTES)
    }
}

impl CallBudget {
    pub fn new(max_requests: u32, max_response_bytes: usize, max_total_bytes: usize) -> Self {
        Self { max_requests, max_response_bytes, max_total_bytes, requests_used: AtomicU32::new(0), bytes_used: AtomicUsize::new(0) }
    }

    pub fn take_request(&self) -> Result<(), String> {
        let prev = self.requests_used.fetch_add(1, Ordering::SeqCst);
        if prev >= self.max_requests {
            self.requests_used.fetch_sub(1, Ordering::SeqCst);
            return Err(format!("request budget exceeded (max {} requests per call)", self.max_requests));
        }
        Ok(())
    }

    pub fn remaining_bytes_for_response(&self) -> Result<usize, String> {
        let used = self.bytes_used.load(Ordering::SeqCst);
        if used >= self.max_total_bytes {
            return Err(format!("response byte budget exceeded (max {} bytes per call)", self.max_total_bytes));
        }
        Ok((self.max_total_bytes - used).min(self.max_response_bytes))
    }

    pub fn record_bytes(&self, n: usize) -> Result<(), String> {
        let prev = self.bytes_used.fetch_add(n, Ordering::SeqCst);
        if prev.saturating_add(n) > self.max_total_bytes {
            return Err(format!("response byte budget exceeded (max {} bytes per call)", self.max_total_bytes));
        }
        Ok(())
    }

    pub fn requests_used(&self) -> u32 {
        self.requests_used.load(Ordering::SeqCst)
    }

    pub fn bytes_used(&self) -> usize {
        self.bytes_used.load(Ordering::SeqCst)
    }
}

/// A response whose body the caller reads as it comes, with no size cap (a
/// download Heronite runs for an extension, never one its script reads).
pub struct HttpStream {
    pub status: u16,
    /// `Content-Length`, when the server sent one.
    pub length: Option<u64>,
    /// The address that answered, without its query ([`shown`]).
    pub url: String,
    pub body: Box<dyn Read + Send>,
}

impl fmt::Debug for HttpStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpStream").field("status", &self.status).field("length", &self.length).field("url", &self.url).finish()
    }
}

/// A header sent only to the origin (scheme, host and port) of the address
/// first asked for, never to a redirect's other origin: a download's token.
#[derive(Clone, Copy)]
pub struct OriginHeader<'a> {
    pub name: &'a str,
    pub value: &'a str,
}

/// How long a request may take.
#[derive(Debug, Clone, Copy)]
enum Timing {
    /// The whole exchange, body included (`send`).
    Whole(Duration),
    /// The connection and the response's head; the body as long as it keeps coming (a download).
    Stream,
}

impl Timing {
    fn of(whole: Option<Duration>) -> Self {
        whole.map_or(Self::Stream, Self::Whole)
    }
}

/// Time for a download's server to answer once the request is sent.
const STREAM_RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);

fn content_length(resp: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok())
}

fn into_stream(resp: ureq::http::Response<ureq::Body>, current: &Url) -> HttpStream {
    let status = resp.status().as_u16();
    let length = content_length(&resp);
    let body = resp.into_body().into_with_config().limit(u64::MAX).reader();
    HttpStream { status, length, url: shown(current.as_str()), body: Box::new(body) }
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.origin() == b.origin()
}

pub(crate) fn is_forbidden_request_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "host" | "cookie" | "content-length" | "transfer-encoding" | "connection" | "proxy-authorization" | "proxy-connection"
    )
}

fn is_hidden_response_header(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "set-cookie" | "set-cookie2" | "cookie")
}

/// Keyed secret persistence backend (OS keyring in production, in-memory/file in tests).
pub trait SecretBackend: Send + Sync {
    fn store(&self, service: &str, key: &str, value: &[u8]) -> io::Result<()>;
    fn load(&self, service: &str, key: &str) -> io::Result<Option<Vec<u8>>>;
    fn delete(&self, service: &str, key: &str) -> io::Result<()>;
}

/// Default backend delegating to [`heronite_platform::secret`].
#[derive(Debug, Default)]
pub struct OsSecretBackend;

impl SecretBackend for OsSecretBackend {
    fn store(&self, service: &str, key: &str, value: &[u8]) -> io::Result<()> {
        heronite_platform::secret::store_secret(service, key, value)
    }

    fn load(&self, service: &str, key: &str) -> io::Result<Option<Vec<u8>>> {
        heronite_platform::secret::load_secret(service, key)
    }

    fn delete(&self, service: &str, key: &str) -> io::Result<()> {
        heronite_platform::secret::delete_secret(service, key)
    }
}

/// In-memory secret backend for tests and headless environments without a system keyring.
#[derive(Debug, Default)]
pub struct MemorySecretBackend {
    entries: Mutex<HashMap<(String, String), Vec<u8>>>,
}

impl MemorySecretBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretBackend for MemorySecretBackend {
    fn store(&self, service: &str, key: &str, value: &[u8]) -> io::Result<()> {
        if service.is_empty() || key.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty service or key"));
        }
        self.entries.lock().insert((service.to_owned(), key.to_owned()), value.to_vec());
        Ok(())
    }

    fn load(&self, service: &str, key: &str) -> io::Result<Option<Vec<u8>>> {
        if service.is_empty() || key.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty service or key"));
        }
        Ok(self.entries.lock().get(&(service.to_owned(), key.to_owned())).cloned())
    }

    fn delete(&self, service: &str, key: &str) -> io::Result<()> {
        if service.is_empty() || key.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty service or key"));
        }
        self.entries.lock().remove(&(service.to_owned(), key.to_owned()));
        Ok(())
    }
}

/// One cookie kept sealed inside [`CookieJarStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default = "default_cookie_path")]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
}

fn default_cookie_path() -> String {
    "/".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedCookieJar {
    session_for: String,
    cookies: Vec<StoredCookie>,
}

/// Whether `host` equals `domain` or is a strict subdomain of `domain`
/// (case-insensitive, never suffix-matching `evilbackloggd.com` against `backloggd.com`).
pub fn host_matches_domain(host: &str, domain: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let domain = domain.trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || domain.is_empty() {
        return false;
    }
    host == domain || host.strip_suffix(&domain).is_some_and(|head| head.ends_with('.'))
}

fn now_unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Sealed per-`(ext_id, session_id)` cookie store.
pub struct CookieJarStore {
    backend: Arc<dyn SecretBackend>,
    lock: Mutex<()>,
}

impl CookieJarStore {
    pub fn new(backend: Arc<dyn SecretBackend>) -> Self {
        Self { backend, lock: Mutex::new(()) }
    }

    fn key(ext_id: &str, session_id: &str) -> String {
        format!("{ext_id}:{session_id}")
    }

    /// Replaces the sealed cookie jar for `(ext_id, session_id)` bound to `session_for`.
    pub fn save_session(&self, ext_id: &str, session_id: &str, session_for: &str, cookies: Vec<StoredCookie>) -> Result<(), ExtError> {
        let _g = self.lock.lock();
        let jar = SealedCookieJar { session_for: session_for.to_ascii_lowercase(), cookies };
        let bytes = serde_json::to_vec(&jar).map_err(|e| ExtError::Io(e.to_string()))?;
        self.backend.store(COOKIE_SECRET_SERVICE, &Self::key(ext_id, session_id), &bytes)?;
        Ok(())
    }

    /// Removes the sealed cookie jar for `(ext_id, session_id)`.
    pub fn clear_session(&self, ext_id: &str, session_id: &str) -> Result<(), ExtError> {
        let _g = self.lock.lock();
        self.backend.delete(COOKIE_SECRET_SERVICE, &Self::key(ext_id, session_id))?;
        Ok(())
    }

    fn load_jar(&self, ext_id: &str, session_id: &str) -> Option<SealedCookieJar> {
        let bytes = self.backend.load(COOKIE_SECRET_SERVICE, &Self::key(ext_id, session_id)).ok()??;
        serde_json::from_slice(&bytes).ok()
    }

    /// Builds the `Cookie` request header for `target_url`, ONLY if `target_url`'s
    /// host matches `session_for` (exact or subdomain).
    pub fn cookie_header_for(&self, ext_id: &str, session_id: &str, target_url: &Url) -> Option<String> {
        let _g = self.lock.lock();
        let jar = self.load_jar(ext_id, session_id)?;
        let host = target_url.host_str()?;
        if !host_matches_domain(host, &jar.session_for) {
            return None;
        }
        let is_https = target_url.scheme() == "https";
        let path = target_url.path();
        let now = now_unix_secs();
        let mut pairs = Vec::new();
        for c in &jar.cookies {
            if c.secure && !is_https {
                continue;
            }
            if c.expires_at.is_some_and(|exp| exp <= now) {
                continue;
            }
            if let Some(d) = &c.domain {
                if !host_matches_domain(host, d) {
                    continue;
                }
            }
            if !path.starts_with(&c.path) {
                continue;
            }
            pairs.push(format!("{}={}", c.name, c.value));
        }
        if pairs.is_empty() {
            None
        } else {
            Some(pairs.join("; "))
        }
    }

    /// Parses and merges `Set-Cookie` headers received from `target_url` into the
    /// sealed jar when `target_url` is within `session_for`.
    pub fn capture_set_cookies(&self, ext_id: &str, session_id: &str, session_for: &str, target_url: &Url, set_cookies: &[String]) {
        let Some(host) = target_url.host_str() else { return };
        if !host_matches_domain(host, session_for) || set_cookies.is_empty() {
            return;
        }
        let _g = self.lock.lock();
        let mut jar = self
            .load_jar(ext_id, session_id)
            .unwrap_or_else(|| SealedCookieJar { session_for: session_for.to_ascii_lowercase(), cookies: Vec::new() });
        let now = now_unix_secs();
        let mut changed = false;
        for raw in set_cookies {
            if let Some(parsed) = parse_set_cookie(raw, host, session_for, now) {
                jar.cookies.retain(|c| !(c.name == parsed.name && c.domain == parsed.domain && c.path == parsed.path));
                if !parsed.expires_at.is_some_and(|exp| exp <= now) {
                    jar.cookies.push(parsed);
                }
                changed = true;
            }
        }
        if changed {
            if let Ok(bytes) = serde_json::to_vec(&jar) {
                let _ = self.backend.store(COOKIE_SECRET_SERVICE, &Self::key(ext_id, session_id), &bytes);
            }
        }
    }
}

fn parse_set_cookie(raw: &str, request_host: &str, session_for: &str, now: u64) -> Option<StoredCookie> {
    let mut parts = raw.split(';');
    let first = parts.next()?.trim();
    let (name, value) = first.split_once('=')?;
    let name = name.trim();
    let value = value.trim();
    if name.is_empty() || name.chars().any(|c| c.is_control() || c.is_whitespace()) || value.chars().any(char::is_control) {
        return None;
    }
    let mut domain: Option<String> = None;
    let mut path = "/".to_owned();
    let mut secure = false;
    let mut http_only = false;
    let mut expires_at = None;
    for attr in parts {
        let attr = attr.trim();
        if attr.eq_ignore_ascii_case("secure") {
            secure = true;
        } else if attr.eq_ignore_ascii_case("httponly") {
            http_only = true;
        } else if let Some((k, v)) = attr.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("domain") {
                let d = v.trim_start_matches('.').to_ascii_lowercase();
                if host_matches_domain(request_host, &d) && host_matches_domain(&d, session_for) {
                    domain = Some(d);
                } else {
                    return None;
                }
            } else if k.eq_ignore_ascii_case("path") && v.starts_with('/') {
                path = v.to_owned();
            } else if k.eq_ignore_ascii_case("max-age") {
                if let Ok(secs) = v.parse::<i64>() {
                    expires_at = Some(if secs <= 0 { 0 } else { now.saturating_add(secs as u64) });
                }
            }
        }
    }
    Some(StoredCookie { name: name.to_owned(), value: value.to_owned(), domain, path, secure, http_only, expires_at })
}

/// Public-internet HTTP broker for one extension.
pub struct PublicHttpBroker {
    ext_id: String,
    host_rules: Vec<HostRule>,
    web_login_domains: HashMap<String, String>,
    allow_cookies: bool,
    /// `[permissions] optional`: hosts and cookies in it are used only once
    /// the user approved them ([`GrantStore::approve_optional`]).
    optional: Vec<String>,
    rate: RateLimiter,
    grants: Arc<GrantStore>,
    cookies: Arc<CookieJarStore>,
    on_request: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    /// Set by tests only ([`Self::with_test_agent`]).
    test_agent: Option<Agent>,
}

impl PublicHttpBroker {
    pub fn from_manifest(
        manifest: &Manifest,
        grants: Arc<GrantStore>,
        cookies: Arc<CookieJarStore>,
        on_request: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    ) -> Self {
        let web_login_domains =
            manifest.permissions.auth.web_login.iter().map(|w| (w.id.clone(), w.session_for.to_ascii_lowercase())).collect();
        Self {
            ext_id: manifest.id.clone(),
            host_rules: manifest.permissions.network.hosts.clone(),
            web_login_domains,
            allow_cookies: manifest.permissions.network.cookies,
            optional: manifest.permissions.optional.clone(),
            rate: RateLimiter::new(manifest.permissions.network.rate.interval()),
            grants,
            cookies,
            on_request,
            test_agent: None,
        }
    }

    fn unapproved_key(&self, rule: &HostRule) -> Option<String> {
        let key = format!("network.hosts.{}", rule.text());
        let covered = self.optional.iter().any(|o| *o == key || o == "network.hosts");
        (covered && !self.grants.is_optional_approved(&key) && !self.grants.is_optional_approved("network.hosts")).then_some(key)
    }

    /// The permission key to ask the user for before sending to `url`: the
    /// first optional host of the manifest that would allow it and is not
    /// approved yet (`None` when `url` is allowed already, or by no host).
    pub fn optional_key_for(&self, url: &str) -> Option<String> {
        if check_host_rules(url, &self.effective_rules()).is_ok() {
            return None;
        }
        self.host_rules
            .iter()
            .find(|r| self.unapproved_key(r).is_some() && check_host_rules(url, std::slice::from_ref(r)).is_ok())
            .and_then(|r| self.unapproved_key(r))
    }

    /// Whether the manifest keeps cookies but makes it optional and the user
    /// has not approved it: requests go without a jar until they do.
    pub fn cookies_pending(&self) -> bool {
        self.allow_cookies && self.optional.iter().any(|o| o == "network.cookies") && !self.grants.is_optional_approved("network.cookies")
    }

    fn cookies_on(&self) -> bool {
        self.allow_cookies && !self.cookies_pending()
    }

    fn approved_manifest_rules(&self) -> Vec<HostRule> {
        self.host_rules.iter().filter(|r| self.unapproved_key(r).is_none()).cloned().collect()
    }

    fn effective_rules(&self) -> Vec<HostRule> {
        let mut rules = self.approved_manifest_rules();
        for host in self.grants.snapshot().hosts.keys() {
            if let Ok(r) = HostRule::parse(host) {
                if !rules.contains(&r) {
                    rules.push(r);
                }
            }
        }
        rules
    }

    /// Validates `url` against manifest + granted host rules without issuing a request.
    pub fn check_url(&self, url: &str) -> Result<Url, String> {
        let rules = self.effective_rules();
        check_host_rules(url, &rules).map_err(|d| scrub(&d.to_string()))
    }

    /// Store links and packages must use the approved hosts in the manifest.
    /// A host granted for an unrelated URL setting does not qualify.
    pub(crate) fn store_host_allowed(&self, url: &str) -> bool {
        check_host_rules(url, &self.approved_manifest_rules()).is_ok_and(|u| u.scheme() == "https")
    }

    fn shared_agent() -> &'static Agent {
        static AGENT: OnceLock<Agent> = OnceLock::new();
        AGENT.get_or_init(|| {
            public_agent(
                Agent::config_builder()
                    .http_status_as_error(false)
                    .max_redirects(0)
                    .max_redirects_will_error(false)
                    .user_agent("heronite-ext/1"),
            )
        })
    }

    fn session_domain(&self, req: &HttpRequest, url: &Url) -> Option<(String, String)> {
        if let Some(sid) = &req.session_id {
            if let Some(domain) = self.web_login_domains.get(sid) {
                return Some((sid.clone(), domain.clone()));
            }
            if self.cookies_on() {
                let host = url.host_str()?.to_ascii_lowercase();
                return Some((sid.clone(), host));
            }
            return None;
        }
        if self.cookies_on() {
            let host = url.host_str()?.to_ascii_lowercase();
            return Some(("default".to_owned(), host));
        }
        None
    }

    /// Executes a public HTTP request with host checks, rate limiting, public-IP
    /// enforcement, redirect re-checks, byte/count budgets, and sealed cookies.
    pub fn send(&self, req: &HttpRequest, budget: &CallBudget) -> Result<HttpResponse, String> {
        self.send_with(self.agent(), req, budget)
    }

    fn agent(&self) -> &Agent {
        match &self.test_agent {
            Some(agent) => agent,
            None => Self::shared_agent(),
        }
    }

    /// A test's agent, whose resolver may lead to this computer.
    #[cfg(test)]
    pub(crate) fn with_test_agent(mut self, agent: Agent) -> Self {
        self.test_agent = Some(agent);
        self
    }

    /// GETs `url` with every rule of [`Self::send`] (allowed hosts, public
    /// addresses only, each redirect checked, the rate, sealed cookies) but no
    /// byte or request budget, and answers the response with its body still to
    /// read: a download Heronite runs for the extension. `auth` goes only to the
    /// origin of `url`, never to another a redirect leads to. A 3xx without a
    /// `Location` is the answer. `whole`: the most the request and its body
    /// may take (a small file); none for a download that may take long.
    pub fn open_stream(&self, url: &str, auth: Option<OriginHeader<'_>>, whole: Option<Duration>) -> Result<HttpStream, String> {
        let req = HttpRequest::get(url);
        let (resp, current, _) = self.open(self.agent(), &req, None, Timing::of(whole), auth, None)?;
        Ok(into_stream(resp, &current))
    }

    /// Like `open_stream`, with a fresh grant check at every hop and an
    /// optional byte range. The path can itself be a secret. Only the origin
    /// leaves this broker, even when the server redirects.
    pub(crate) fn open_package(
        &self,
        url: &str,
        offset: u64,
        active: &dyn Fn() -> bool,
    ) -> Result<(HttpStream, Option<String>), &'static str> {
        let mut req = HttpRequest::get(url);
        req.headers.insert("Accept-Encoding".into(), "identity".into());
        if offset > 0 {
            req.headers.insert("Range".into(), format!("bytes={offset}-"));
        }
        let allowed = |address: &Url| active() && self.store_host_allowed(address.as_str());
        let (resp, current, _) = self
            .open(self.agent(), &req, None, Timing::Stream, None, Some(&allowed))
            .map_err(|_| "The store download could not be reached or was not allowed.")?;
        if resp.headers().get_all("content-encoding").iter().any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity")) {
            return Err("The store sent an unsupported content encoding.");
        }
        let mut ranges = resp.headers().get_all("content-range").iter();
        let range = ranges.next().map(|v| v.to_str().map(str::to_owned)).transpose().map_err(|_| "Invalid download range.")?;
        if ranges.next().is_some() {
            return Err("Invalid download range.");
        }
        let mut stream = into_stream(resp, &current);
        stream.url = current.origin().ascii_serialization();
        Ok((stream, range))
    }

    /// [`Self::send`] through `agent` (a test's, whose resolver may lead to this computer).
    fn send_with(&self, agent: &Agent, req: &HttpRequest, budget: &CallBudget) -> Result<HttpResponse, String> {
        let timeout = req.timeout.unwrap_or(DEFAULT_HTTP_TIMEOUT).min(Duration::from_secs(60));
        let (mut resp, current, method) = self.open(agent, req, Some(budget), Timing::Whole(timeout), None, None)?;
        let status = resp.status().as_u16();
        let headers = safe_response_headers(&resp);
        let max_resp = budget.remaining_bytes_for_response()?;
        let body = if method == HttpMethod::Head { Vec::new() } else { read_capped_body(&mut resp, max_resp, current.as_str())? };
        budget.record_bytes(body.len())?;
        Ok(HttpResponse { status, headers, body, url: shown(current.as_str()) })
    }

    /// Sends `req` and follows its redirects (each target checked): the last
    /// response, its body unread, the address that gave it and the method it
    /// was asked with. `budget` counts each request when there is one.
    fn open(
        &self,
        agent: &Agent,
        req: &HttpRequest,
        budget: Option<&CallBudget>,
        timing: Timing,
        auth: Option<OriginHeader<'_>>,
        allowed: Option<&dyn Fn(&Url) -> bool>,
    ) -> Result<(ureq::http::Response<ureq::Body>, Url, HttpMethod), String> {
        if let Some(body) = &req.body {
            if body.len() > MAX_REQUEST_BODY_BYTES {
                return Err(format!("request body exceeds {MAX_REQUEST_BODY_BYTES} bytes"));
            }
        }
        let rules = self.effective_rules();
        let mut current = check_host_rules(&req.url, &rules).map_err(|d| scrub(&d.to_string()))?;
        let initial = current.clone();
        let initial_host = current.host_str().unwrap_or("").to_ascii_lowercase();

        for hop in 0..=MAX_REDIRECTS {
            if let Some(budget) = budget {
                budget.take_request()?;
                budget.remaining_bytes_for_response()?;
            }

            let deadline = Instant::now() + MAX_RATE_WAIT;
            let Some(slot) = self.rate.slot(deadline) else {
                return Err(RATE_LIMITED.to_owned());
            };
            if let Some(wait) = slot.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }

            if allowed.is_some_and(|check| !check(&current)) {
                return Err("The store may no longer download from this address.".into());
            }
            if let (Some(cb), Some(host)) = (&self.on_request, current.host_str()) {
                cb(host);
            }

            let method = if hop == 0 { req.method } else { HttpMethod::Get };
            let same_host = current.host_str().is_some_and(|h| h.eq_ignore_ascii_case(&initial_host));
            let session = self.session_domain(req, &current);
            let cookie_header = session.as_ref().and_then(|(sid, _)| self.cookies.cookie_header_for(&self.ext_id, sid, &current));

            let resp = execute_ureq(
                agent,
                method,
                current.as_str(),
                &req.headers,
                same_host,
                auth.filter(|_| same_origin(&current, &initial)),
                cookie_header.as_deref(),
                if hop == 0 && method.has_body() { req.body.as_deref() } else { None },
                timing,
            )
            .map_err(|e| match not_public(&e) {
                Some(n) => n.to_string(),
                None => scrub(&format!("{}: {e}", shown(current.as_str()))),
            })?;

            // Capture sealed cookies before stripping them from the response.
            if let Some((sid, domain)) = &session {
                let set_cookies: Vec<String> =
                    resp.headers().get_all("set-cookie").iter().filter_map(|v| v.to_str().ok().map(str::to_owned)).collect();
                if !set_cookies.is_empty() {
                    self.cookies.capture_set_cookies(&self.ext_id, sid, domain, &current, &set_cookies);
                }
            }

            let status = resp.status().as_u16();
            if req.redirect == RedirectMode::Follow && (300..400).contains(&status) {
                if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
                    let next = current.join(loc).map_err(|_| format!("{}: invalid redirect address", shown(current.as_str())))?;
                    current = check_host_rules(next.as_str(), &rules).map_err(|d| scrub(&format!("redirect refused: {d}")))?;
                    continue;
                }
            }
            return Ok((resp, current, method));
        }

        Err(format!("{}: more than {MAX_REDIRECTS} redirects", shown(current.as_str())))
    }
}

/// Blocked local/system ports that local-network extensions may never target.
const BLOCKED_LOCAL_PORTS: &[u16] = &[
    21,    // FTP
    22,    // SSH
    23,    // Telnet
    25,    // SMTP
    53,    // DNS
    110,   // POP3
    111,   // SunRPC
    135,   // MSRPC
    137,   // NetBIOS
    138,   // NetBIOS
    139,   // NetBIOS
    143,   // IMAP
    389,   // LDAP
    445,   // SMB
    465,   // SMTPS
    587,   // Submission
    636,   // LDAPS
    993,   // IMAPS
    995,   // POP3S
    1433,  // MSSQL
    1521,  // Oracle
    2049,  // NFS
    2375,  // Docker unencrypted API
    2376,  // Docker TLS API
    3306,  // MySQL
    3389,  // RDP
    5432,  // PostgreSQL
    5900,  // VNC
    5985,  // WinRM
    5986,  // WinRM TLS
    6379,  // Redis
    9222,  // Chrome/Electron DevTools
    9229,  // Node Inspector
    11211, // Memcached
    27017, // MongoDB
];

/// Strict **inverse** IP check for [`LocalHttpBroker`].
pub fn is_allowed_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => is_allowed_local_v4(a),
        IpAddr::V6(a) => is_allowed_local_v6(a),
    }
}

fn is_allowed_local_v4(a: Ipv4Addr) -> bool {
    let [o0, o1, _, _] = a.octets();
    o0 == 127 // 127.0.0.0/8 loopback
        || o0 == 10 // 10.0.0.0/8 RFC 1918
        || (o0 == 172 && (o1 & 0xf0) == 16) // 172.16.0.0/12 RFC 1918
        || (o0 == 192 && o1 == 168) // 192.168.0.0/16 RFC 1918
        || (o0 == 100 && (o1 & 0xc0) == 64) // 100.64.0.0/10, where Tailscale puts its machines
}

fn is_allowed_local_v6(a: Ipv6Addr) -> bool {
    if let Some(v4) = a.to_ipv4_mapped() {
        return is_allowed_local_v4(v4);
    }
    if a.is_loopback() {
        return true;
    }
    let s0 = a.segments()[0];
    // fc00::/7 Unique Local Addresses (fc00..=fdff)
    (s0 & 0xfe00) == 0xfc00
}

/// Whether `port` is on the local-network blocklist.
pub fn is_blocked_local_port(port: u16) -> bool {
    port == 0 || BLOCKED_LOCAL_PORTS.contains(&port)
}

/// Structured error returned by [`LocalHttpBroker`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalHttpError {
    NotPermitted(String),
    OriginNotGranted(String),
    AddressNotLocal(String),
    PortBlocked(u16),
    CrossOriginRedirect { from: String, to: String },
    TlsPinRequired { origin: String, fingerprint: String, pinned: Option<String> },
    BudgetExceeded(String),
    RateLimited(String),
    RequestFailed(String),
}

impl fmt::Display for LocalHttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPermitted(m) => write!(f, "local network not permitted: {m}"),
            Self::OriginNotGranted(o) => write!(f, "local origin {o} is not granted"),
            Self::AddressNotLocal(m) => write!(f, "address is not on this computer or a private local network: {m}"),
            Self::PortBlocked(p) => write!(f, "local port {p} is blocked"),
            Self::CrossOriginRedirect { from, to } => write!(f, "redirect from {from} to {to} leaves the granted local origin"),
            Self::TlsPinRequired { origin, fingerprint, pinned: None } => {
                write!(f, "TLS_PIN_REQUIRED:{origin}:{fingerprint} (unseen certificate for {origin})")
            }
            Self::TlsPinRequired { origin, fingerprint, pinned: Some(old) } => {
                write!(f, "TLS_PIN_REQUIRED:{origin}:{fingerprint} (certificate for {origin} changed from {old})")
            }
            Self::BudgetExceeded(m) => write!(f, "{m}"),
            Self::RateLimited(m) => write!(f, "{m}"),
            Self::RequestFailed(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for LocalHttpError {}

#[derive(Debug, Clone)]
struct NotLocalError(String);

impl fmt::Display for NotLocalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} does not resolve to a local/private address", self.0)
    }
}

impl std::error::Error for NotLocalError {}

#[derive(Debug, Default)]
struct LocalResolver;

impl Resolver for LocalResolver {
    fn resolve(&self, uri: &Uri, config: &ureq::config::Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addrs = DefaultResolver::default().resolve(uri, config, timeout)?;
        if addrs.is_empty() || addrs.iter().any(|a| !is_allowed_local_ip(a.ip())) {
            let host = uri.host().unwrap_or("").to_owned();
            return Err(ureq::Error::Io(io::Error::new(io::ErrorKind::PermissionDenied, NotLocalError(host))));
        }
        Ok(addrs)
    }
}

/// The check of a local origin's certificate under `pin-first-use`: one that
/// `trusted` accepts for the name (the roots the public broker trusts, so a
/// Let's Encrypt certificate of `nas.example.ts.net`) is accepted as it is;
/// the pin is only asked of another one (self-signed, another name).
#[derive(Debug)]
struct PinningCertVerifier {
    trusted: Arc<dyn ServerCertVerifier>,
    expected_sha256: Option<String>,
    observed_sha256: Arc<Mutex<Option<String>>>,
}

// Rustls deprecated ring because it lacks post-quantum key exchange.
#[expect(deprecated, reason = "Keep ureq's TLS provider and native build requirements on Linux and Windows")]
fn tls_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The usual check: Mozilla's roots, as bundled for ureq's own TLS.
fn web_roots_verifier() -> Result<Arc<dyn ServerCertVerifier>, LocalHttpError> {
    static VERIFIER: OnceLock<Result<Arc<WebPkiServerVerifier>, String>> = OnceLock::new();
    let made = VERIFIER.get_or_init(|| {
        let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), tls_provider()).build().map_err(|e| e.to_string())
    });
    match made {
        Ok(v) => Ok(v.clone()),
        Err(e) => Err(LocalHttpError::RequestFailed(e.clone())),
    }
}

impl ServerCertVerifier for PinningCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.trusted.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now).is_ok() {
            return Ok(ServerCertVerified::assertion());
        }
        // Noted only here: a failure after a trusted handshake is not a pin to ask for.
        let fp = sha256_hex(end_entity.as_ref());
        *self.observed_sha256.lock() = Some(fp.clone());
        match &self.expected_sha256 {
            Some(expected) if *expected == fp => Ok(ServerCertVerified::assertion()),
            _ => Err(rustls::Error::General("local TLS certificate pin required".into())),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.trusted.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.trusted.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.trusted.supported_verify_schemes()
    }
}

struct PinningTlsTransport {
    buffers: LazyBuffers,
    stream: StreamOwned<ClientConnection, TransportAdapter>,
}

impl fmt::Debug for PinningTlsTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinningTlsTransport").finish()
    }
}

impl Transport for PinningTlsTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.stream.get_mut().set_timeout(timeout);
        let output = &self.buffers.output()[..amount];
        self.stream.write_all(output)?;
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.stream.get_mut().set_timeout(timeout);
        let input = self.buffers.input_append_buf();
        let amount = self.stream.read(input)?;
        self.buffers.input_appended(amount);
        Ok(amount > 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.get_mut().get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}

#[derive(Debug)]
struct PinningTlsConnector {
    config: Arc<ClientConfig>,
}

impl PinningTlsConnector {
    fn new(expected_sha256: Option<String>, observed_sha256: Arc<Mutex<Option<String>>>) -> Result<Self, LocalHttpError> {
        let verifier = Arc::new(PinningCertVerifier { trusted: web_roots_verifier()?, expected_sha256, observed_sha256 });
        let config = ClientConfig::builder_with_provider(tls_provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| LocalHttpError::RequestFailed(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        Ok(Self { config: Arc::new(config) })
    }
}

impl<In: Transport> Connector<In> for PinningTlsConnector {
    type Out = Either<In, PinningTlsTransport>;

    fn connect(&self, details: &ConnectionDetails, chained: Option<In>) -> Result<Option<Self::Out>, ureq::Error> {
        let Some(transport) = chained else {
            return Err(ureq::Error::ConnectionFailed);
        };
        if !details.needs_tls() || transport.is_tls() {
            return Ok(Some(Either::A(transport)));
        }
        let host = details.uri.host().ok_or(ureq::Error::BadUri("missing host".into()))?;
        let bare = host.trim_matches(['[', ']']);
        let server_name: ServerName<'_> = bare.try_into().map_err(|_| ureq::Error::Tls("invalid TLS server name"))?;
        let mut conn = ClientConnection::new(self.config.clone(), server_name.to_owned())?;
        let mut sock = TransportAdapter::new(transport.boxed());
        sock.set_timeout(details.timeout);
        conn.complete_io(&mut sock)?;
        let stream = StreamOwned { conn, sock };
        let buffers = LazyBuffers::new(details.config.input_buffer_size(), details.config.output_buffer_size());
        Ok(Some(Either::B(PinningTlsTransport { buffers, stream })))
    }
}

/// Local-network HTTP broker for one extension (`[permissions.network] local`).
pub struct LocalHttpBroker {
    ext_id: String,
    tls_policy: Option<TlsPolicy>,
    allow_cookies: bool,
    cookies_optional: bool,
    rate: RateLimiter,
    grants: Arc<GrantStore>,
    cookies: Arc<CookieJarStore>,
    on_request: Option<Arc<dyn Fn(&str) + Send + Sync>>,
}

impl LocalHttpBroker {
    pub fn from_manifest(
        manifest: &Manifest,
        grants: Arc<GrantStore>,
        cookies: Arc<CookieJarStore>,
        on_request: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    ) -> Self {
        Self {
            ext_id: manifest.id.clone(),
            tls_policy: manifest.permissions.network.local.as_ref().map(|l| l.tls),
            allow_cookies: manifest.permissions.network.cookies,
            cookies_optional: manifest.permissions.optional.iter().any(|o| o == "network.cookies"),
            rate: RateLimiter::new(manifest.permissions.network.rate.interval()),
            grants,
            cookies,
            on_request,
        }
    }

    /// Whether the manifest keeps cookies but makes it optional and the
    /// user has not approved it: requests go without a jar until they do.
    pub fn cookies_pending(&self) -> bool {
        self.allow_cookies && !self.cookies_on()
    }

    fn cookies_on(&self) -> bool {
        self.allow_cookies && (!self.cookies_optional || self.grants.is_optional_approved("network.cookies"))
    }

    /// Validates `url` against local-network permissions, granted origins, port
    /// blocklist, and literal IP checks (DNS-resolved IPs are also checked by
    /// `LocalResolver` at connect time).
    pub fn validate_url(&self, raw_url: &str) -> Result<(Url, String), LocalHttpError> {
        if self.tls_policy.is_none() {
            return Err(LocalHttpError::NotPermitted("manifest does not declare [permissions.network] local".into()));
        }
        let url = Url::parse(raw_url).map_err(|_| LocalHttpError::RequestFailed("not a valid URL".into()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(LocalHttpError::RequestFailed("only http and https addresses are allowed".into()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(LocalHttpError::RequestFailed("addresses with embedded credentials are not allowed".into()));
        }
        let port = url.port_or_known_default().unwrap_or(0);
        if is_blocked_local_port(port) {
            return Err(LocalHttpError::PortBlocked(port));
        }
        let origin = origin_of(url.as_str()).map_err(|e| LocalHttpError::RequestFailed(e.to_string()))?;
        if self.grants.local_origin(&origin).is_none() {
            return Err(LocalHttpError::OriginNotGranted(origin));
        }
        match url.host() {
            Some(url::Host::Ipv4(ip)) => {
                if !is_allowed_local_ip(IpAddr::V4(ip)) {
                    return Err(LocalHttpError::AddressNotLocal(ip.to_string()));
                }
            }
            Some(url::Host::Ipv6(ip)) => {
                if !is_allowed_local_ip(IpAddr::V6(ip)) {
                    return Err(LocalHttpError::AddressNotLocal(ip.to_string()));
                }
            }
            Some(url::Host::Domain(_)) => {}
            None => return Err(LocalHttpError::RequestFailed("missing host".into())),
        }
        Ok((url, origin))
    }

    /// Checks a presented certificate SHA-256 fingerprint for `origin` under
    /// `pin-first-use`.
    pub fn check_tls_pin(&self, origin: &str, presented_sha256: &str) -> Result<(), LocalHttpError> {
        let origin = origin_of(origin).map_err(|e| LocalHttpError::RequestFailed(e.to_string()))?;
        let grant = self.grants.local_origin(&origin).ok_or_else(|| LocalHttpError::OriginNotGranted(origin.clone()))?;
        let normalized = presented_sha256.trim().to_ascii_lowercase().replace(':', "");
        match grant.tls_sha256 {
            Some(ref pinned) if *pinned == normalized => Ok(()),
            pinned => Err(LocalHttpError::TlsPinRequired { origin, fingerprint: normalized, pinned }),
        }
    }

    /// Executes a local-network HTTP request with origin grant verification, inverse
    /// IP enforcement, same-origin redirects, and `pin-first-use` TLS verification.
    pub fn send(&self, req: &HttpRequest, budget: &CallBudget) -> Result<HttpResponse, LocalHttpError> {
        let timeout = req.timeout.unwrap_or(DEFAULT_HTTP_TIMEOUT).min(Duration::from_secs(60));
        let (mut resp, current, method) = self.open(req, Some(budget), Timing::Whole(timeout), None)?;
        let status = resp.status().as_u16();
        let headers = safe_response_headers(&resp);
        let max_resp = budget.remaining_bytes_for_response().map_err(LocalHttpError::BudgetExceeded)?;
        let body = if method == HttpMethod::Head {
            Vec::new()
        } else {
            read_capped_body(&mut resp, max_resp, current.as_str()).map_err(LocalHttpError::BudgetExceeded)?
        };
        budget.record_bytes(body.len()).map_err(LocalHttpError::BudgetExceeded)?;
        Ok(HttpResponse { status, headers, body, url: shown(current.as_str()) })
    }

    /// GETs `url` with every rule of [`Self::send`] (a granted origin, local
    /// addresses only, no blocked port, redirects on the same origin, the pinned
    /// certificate, the rate, sealed cookies) but no byte or request budget, and
    /// answers the response with its body still to read: a download Heronite
    /// runs for the extension. `auth` goes with each request; a redirect to
    /// another origin is an error, as for `send`. `whole` as for
    /// [`PublicHttpBroker::open_stream`].
    pub fn open_stream(&self, url: &str, auth: Option<OriginHeader<'_>>, whole: Option<Duration>) -> Result<HttpStream, LocalHttpError> {
        let req = HttpRequest::get(url);
        let (resp, current, _) = self.open(&req, None, Timing::of(whole), auth)?;
        Ok(into_stream(resp, &current))
    }

    /// Sends `req` and follows its redirects on the granted origin: the last
    /// response, its body unread, the address that gave it and the method it
    /// was asked with. `budget` counts each request when there is one.
    fn open(
        &self,
        req: &HttpRequest,
        budget: Option<&CallBudget>,
        timing: Timing,
        auth: Option<OriginHeader<'_>>,
    ) -> Result<(ureq::http::Response<ureq::Body>, Url, HttpMethod), LocalHttpError> {
        if let Some(body) = &req.body {
            if body.len() > MAX_REQUEST_BODY_BYTES {
                return Err(LocalHttpError::BudgetExceeded(format!("request body exceeds {MAX_REQUEST_BODY_BYTES} bytes")));
            }
        }
        let tls_policy =
            self.tls_policy.ok_or_else(|| LocalHttpError::NotPermitted("manifest does not declare [permissions.network] local".into()))?;
        let (mut current, granted_origin) = self.validate_url(&req.url)?;

        let grant = self.grants.local_origin(&granted_origin).ok_or_else(|| LocalHttpError::OriginNotGranted(granted_origin.clone()))?;

        let observed_fp = Arc::new(Mutex::new(None::<String>));
        let agent = match (current.scheme(), tls_policy) {
            ("https", TlsPolicy::PinFirstUse) => {
                let pin_connector = PinningTlsConnector::new(grant.tls_sha256.clone(), observed_fp.clone())?;
                let connector = TcpConnector::default().chain(pin_connector);
                Agent::with_parts(
                    Agent::config_builder()
                        .proxy(None)
                        .http_status_as_error(false)
                        .max_redirects(0)
                        .max_redirects_will_error(false)
                        .user_agent("heronite-ext/1")
                        .build(),
                    connector,
                    LocalResolver,
                )
            }
            _ => Agent::with_parts(
                Agent::config_builder()
                    .proxy(None)
                    .http_status_as_error(false)
                    .max_redirects(0)
                    .max_redirects_will_error(false)
                    .user_agent("heronite-ext/1")
                    .build(),
                ureq::unversioned::transport::DefaultConnector::default(),
                LocalResolver,
            ),
        };

        for hop in 0..=MAX_REDIRECTS {
            if let Some(budget) = budget {
                budget.take_request().map_err(LocalHttpError::BudgetExceeded)?;
                budget.remaining_bytes_for_response().map_err(LocalHttpError::BudgetExceeded)?;
            }

            let deadline = Instant::now() + MAX_RATE_WAIT;
            let Some(slot) = self.rate.slot(deadline) else {
                return Err(LocalHttpError::RateLimited(RATE_LIMITED.into()));
            };
            if let Some(wait) = slot.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }

            if let (Some(cb), Some(host)) = (&self.on_request, current.host_str()) {
                cb(host);
            }

            let method = if hop == 0 { req.method } else { HttpMethod::Get };
            let pending = self.allow_cookies && !self.cookies_on();
            let session_id = req.session_id.as_deref().filter(|_| !pending).or(if self.cookies_on() { Some("local") } else { None });
            let cookie_header = session_id.and_then(|sid| self.cookies.cookie_header_for(&self.ext_id, sid, &current));

            let resp = execute_ureq(
                &agent,
                method,
                current.as_str(),
                &req.headers,
                true,
                // Every hop is on the granted origin (another one is an error below).
                auth,
                cookie_header.as_deref(),
                if hop == 0 && method.has_body() { req.body.as_deref() } else { None },
                timing,
            )
            .map_err(|e| {
                if let Some(fp) = observed_fp.lock().clone() {
                    if grant.tls_sha256.as_deref() != Some(fp.as_str()) {
                        return LocalHttpError::TlsPinRequired {
                            origin: granted_origin.clone(),
                            fingerprint: fp,
                            pinned: grant.tls_sha256.clone(),
                        };
                    }
                }
                if let ureq::Error::Io(ref io_err) = e {
                    if let Some(nl) = io_err.get_ref().and_then(|i| i.downcast_ref::<NotLocalError>()) {
                        return LocalHttpError::AddressNotLocal(nl.0.clone());
                    }
                }
                LocalHttpError::RequestFailed(scrub(&format!("{}: {e}", shown(current.as_str()))))
            })?;

            if let (Some(sid), Some(host)) = (session_id, current.host_str()) {
                let set_cookies: Vec<String> =
                    resp.headers().get_all("set-cookie").iter().filter_map(|v| v.to_str().ok().map(str::to_owned)).collect();
                if !set_cookies.is_empty() {
                    self.cookies.capture_set_cookies(&self.ext_id, sid, host, &current, &set_cookies);
                }
            }

            let status = resp.status().as_u16();
            if req.redirect == RedirectMode::Follow && (300..400).contains(&status) {
                if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
                    let next = current
                        .join(loc)
                        .map_err(|_| LocalHttpError::RequestFailed(format!("{}: invalid redirect address", shown(current.as_str()))))?;
                    let next_origin = origin_of(next.as_str()).map_err(|e| LocalHttpError::RequestFailed(e.to_string()))?;
                    if next_origin != granted_origin {
                        return Err(LocalHttpError::CrossOriginRedirect { from: granted_origin, to: next_origin });
                    }
                    current = next;
                    continue;
                }
            }
            return Ok((resp, current, method));
        }

        Err(LocalHttpError::RequestFailed(format!("{}: more than {MAX_REDIRECTS} redirects", shown(current.as_str()))))
    }
}

fn execute_ureq(
    agent: &Agent,
    method: HttpMethod,
    url: &str,
    headers: &BTreeMap<String, String>,
    allow_auth: bool,
    origin_header: Option<OriginHeader<'_>>,
    cookie_header: Option<&str>,
    body: Option<&[u8]>,
    timing: Timing,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    macro_rules! apply_headers {
        ($req:expr) => {{
            let mut r = $req;
            for (k, v) in headers {
                if is_forbidden_request_header(k) {
                    continue;
                }
                if !allow_auth && k.eq_ignore_ascii_case("authorization") {
                    continue;
                }
                r = r.header(k.as_str(), v.as_str());
            }
            if let Some(h) = origin_header {
                r = r.header(h.name, h.value);
            }
            if let Some(cookie) = cookie_header {
                r = r.header("Cookie", cookie);
            }
            match timing {
                Timing::Whole(timeout) => r.config().timeout_global(Some(timeout)).build(),
                Timing::Stream => r
                    .config()
                    .timeout_global(None)
                    .timeout_connect(Some(DEFAULT_HTTP_TIMEOUT))
                    .timeout_recv_response(Some(STREAM_RESPONSE_TIMEOUT))
                    .build(),
            }
        }};
    }

    match method {
        HttpMethod::Get => apply_headers!(agent.get(url)).call(),
        HttpMethod::Head => apply_headers!(agent.head(url)).call(),
        HttpMethod::Delete => apply_headers!(agent.delete(url)).call(),
        HttpMethod::Post => apply_headers!(agent.post(url)).send(body.unwrap_or(&[])),
        HttpMethod::Put => apply_headers!(agent.put(url)).send(body.unwrap_or(&[])),
        HttpMethod::Patch => apply_headers!(agent.patch(url)).send(body.unwrap_or(&[])),
    }
}

fn safe_response_headers(resp: &ureq::http::Response<ureq::Body>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in resp.headers() {
        let name = k.as_str();
        if is_hidden_response_header(name) {
            continue;
        }
        if let Ok(val) = v.to_str() {
            out.insert(name.to_ascii_lowercase(), val.to_owned());
        }
    }
    out
}

fn read_capped_body(resp: &mut ureq::http::Response<ureq::Body>, max_bytes: usize, url: &str) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let cap = max_bytes as u64;
    resp.body_mut().as_reader().take(cap.saturating_add(1)).read_to_end(&mut buf).map_err(|e| scrub(&format!("{}: {e}", shown(url))))?;
    if buf.len() > max_bytes {
        return Err(format!("{}: response exceeds {max_bytes} bytes", shown(url)));
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;
    use crate::fixtures::{APOLLO_SYNC, BACKLOGGD_STATUS};
    use crate::manifest::parse;

    #[test]
    fn inverse_ip_check_allows_only_loopback_rfc1918_tailscale_and_ula() {
        for ok in [
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "10.255.255.255",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "192.168.1.10",
            "::1",
            "fc00::1",
            "fd12:3456:789a::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.5",
            "100.64.0.0", // 100.64.0.0/10 (Tailscale)
            "100.101.102.103",
            "100.127.255.255",
            "::ffff:100.64.0.1",
            "::ffff:100.127.255.255",
        ] {
            assert!(is_allowed_local_ip(ok.parse().unwrap()), "expected local IP allowed: {ok}");
        }

        for bad in [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "169.254.169.254", // cloud metadata / link-local
            "169.254.0.1",
            "0.0.0.0",
            "100.63.255.255", // just below 100.64.0.0/10
            "100.128.0.0",    // just above it
            "::ffff:100.63.255.255",
            "::ffff:100.128.0.0",
            "172.15.0.1",
            "172.32.0.1",
            "224.0.0.1", // multicast
            "255.255.255.255",
            "fe80::1", // IPv6 link-local
            "ff02::1", // IPv6 multicast
            "2001:4860:4860::8888",
            "::",
            "::ffff:8.8.8.8",
            "::ffff:169.254.169.254",
        ] {
            assert!(!is_allowed_local_ip(bad.parse().unwrap()), "expected IP refused: {bad}");
        }
    }

    #[test]
    fn local_broker_rejects_public_link_local_ungranted_and_blocked_ports() {
        let dir = tempfile::tempdir().unwrap();
        let grants = Arc::new(GrantStore::open(dir.path()));
        let cookies = Arc::new(CookieJarStore::new(Arc::new(MemorySecretBackend::new())));
        let m = parse(APOLLO_SYNC).unwrap();
        let broker = LocalHttpBroker::from_manifest(&m, grants.clone(), cookies, None);

        assert!(matches!(broker.validate_url("http://127.0.0.1:47990/api"), Err(LocalHttpError::OriginNotGranted(_))));

        grants.grant_local_origin("http://8.8.8.8:8080", "apolloUrl").unwrap();
        grants.grant_local_origin("http://169.254.169.254", "apolloUrl").unwrap();
        grants.grant_local_origin("http://127.0.0.1:22", "apolloUrl").unwrap();
        grants.grant_local_origin("http://192.168.1.10:8123", "apolloUrl").unwrap();
        grants.grant_local_origin("https://127.0.0.1:47990", "apolloUrl").unwrap();

        assert!(matches!(broker.validate_url("http://8.8.8.8:8080/x"), Err(LocalHttpError::AddressNotLocal(_))));
        assert!(matches!(broker.validate_url("http://169.254.169.254/latest/meta-data/"), Err(LocalHttpError::AddressNotLocal(_))));
        assert!(matches!(broker.validate_url("http://127.0.0.1:22/"), Err(LocalHttpError::PortBlocked(22))));
        assert!(broker.validate_url("http://192.168.1.10:8123/api/states").is_ok());
        assert!(broker.validate_url("https://127.0.0.1:47990/api/apps").is_ok());

        let fp_a = "aa".repeat(32);
        let fp_b = "bb".repeat(32);
        assert_eq!(
            broker.check_tls_pin("https://127.0.0.1:47990", &fp_a),
            Err(LocalHttpError::TlsPinRequired { origin: "https://127.0.0.1:47990".into(), fingerprint: fp_a.clone(), pinned: None })
        );
        grants.approve_certificate("https://127.0.0.1:47990", &fp_a).unwrap();
        assert!(broker.check_tls_pin("https://127.0.0.1:47990", &fp_a).is_ok());
        assert_eq!(
            broker.check_tls_pin("https://127.0.0.1:47990", &fp_b),
            Err(LocalHttpError::TlsPinRequired { origin: "https://127.0.0.1:47990".into(), fingerprint: fp_b, pinned: Some(fp_a) })
        );
    }

    #[test]
    fn a_server_on_tailscale_is_a_local_one_and_never_a_public_one() {
        let dir = tempfile::tempdir().unwrap();
        let grants = Arc::new(GrantStore::open(dir.path()));
        let cookies = Arc::new(CookieJarStore::new(Arc::new(MemorySecretBackend::new())));
        let m = parse(APOLLO_SYNC).unwrap();
        let local = LocalHttpBroker::from_manifest(&m, grants.clone(), cookies.clone(), None);
        // What the user types in the server's setting is granted as it is.
        for typed in ["http://100.101.102.103:8080", "http://machine.tailnet.ts.net:8080", "http://100.128.0.1:8080"] {
            grants.grant_local_origin(typed, "apolloUrl").unwrap();
        }
        assert!(local.validate_url("http://100.101.102.103:8080/api/roms").is_ok());
        // A name is checked by what it resolves to, when it connects (`LocalResolver`, the same rule).
        assert!(local.validate_url("http://machine.tailnet.ts.net:8080/api/roms").is_ok());
        assert_eq!(local.validate_url("http://100.128.0.1:8080/x"), Err(LocalHttpError::AddressNotLocal("100.128.0.1".into())));

        // Never through the public broker, even for a host it may reach.
        let public = PublicHttpBroker::from_manifest(&parse(BACKLOGGD_STATUS).unwrap(), grants.clone(), cookies, None);
        grants.grant_host("https://machine.tailnet.ts.net/", "rssUrl").unwrap();
        assert!(public.check_url("https://100.101.102.103/").is_err());
        for ip in ["100.64.0.0", "100.101.102.103", "100.127.255.255", "::ffff:100.101.102.103"] {
            assert!(!heronite_images::public::is_public(ip.parse().unwrap()), "{ip} must stay refused by the public broker");
        }
    }

    /// A `pin-first-use` verifier over `roots` (the test CA), with `pin`.
    fn pinning(roots: &[&[u8]], pin: Option<String>) -> PinningCertVerifier {
        let mut store = RootCertStore::empty();
        for der in roots {
            store.add(CertificateDer::from(der.to_vec())).unwrap();
        }
        let trusted = WebPkiServerVerifier::builder_with_provider(Arc::new(store), tls_provider()).build().unwrap();
        PinningCertVerifier { trusted, expected_sha256: pin, observed_sha256: Arc::new(Mutex::new(None)) }
    }

    #[test]
    fn a_local_certificate_the_roots_accept_needs_no_pin_and_another_one_does() {
        const CA: &[u8] = include_bytes!("testdata/tls/ca.der");
        const LEAF: &[u8] = include_bytes!("testdata/tls/leaf.der");
        const SELF_SIGNED: &[u8] = include_bytes!("testdata/tls/self.der");
        // 2030: the test certificates are valid from 2026 to 2126.
        let now = UnixTime::since_unix_epoch(Duration::from_secs(1_900_000_000));
        let name = ServerName::try_from("nas.home.test").unwrap();
        let check = |v: &PinningCertVerifier, cert: &[u8], name: &ServerName<'_>| {
            v.verify_server_cert(&CertificateDer::from(cert.to_vec()), &[], name, &[], now).is_ok()
        };

        // Signed by a root the verifier trusts, for this name: accepted, no pin asked.
        let v = pinning(&[CA], None);
        assert!(check(&v, LEAF, &name));
        assert_eq!(*v.observed_sha256.lock(), None);
        // For another name it is any certificate: the pin decides.
        assert!(!check(&v, LEAF, &ServerName::try_from("other.home.test").unwrap()));
        assert_eq!(v.observed_sha256.lock().clone(), Some(sha256_hex(LEAF)));
        // Self-signed: refused until its pin is the approved one, and then accepted.
        assert!(!check(&v, SELF_SIGNED, &name));
        assert!(check(&pinning(&[CA], Some(sha256_hex(SELF_SIGNED))), SELF_SIGNED, &name));
        assert!(!check(&pinning(&[CA], Some(sha256_hex(LEAF))), SELF_SIGNED, &name), "another certificate's pin");

        // The real roots know neither the test CA nor a self-signed certificate.
        let real =
            PinningCertVerifier { trusted: web_roots_verifier().unwrap(), expected_sha256: None, observed_sha256: Default::default() };
        assert!(!check(&real, LEAF, &name));
        assert!(!check(&real, SELF_SIGNED, &name));
    }

    #[test]
    fn local_broker_succeeds_on_loopback_and_blocks_cross_origin_redirect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let origin = format!("http://127.0.0.1:{port}");
        let srv = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("GET /ok ") {
                    let body = b"{\"ok\":true}";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: sid=secret123; HttpOnly\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                    stream.write_all(body).unwrap();
                } else if req.starts_with("GET /redirect ") {
                    let resp =
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/escape\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let grants = Arc::new(GrantStore::open(dir.path()));
        grants.grant_local_origin(&origin, "apolloUrl").unwrap();
        let cookies = Arc::new(CookieJarStore::new(Arc::new(MemorySecretBackend::new())));
        let m = parse(APOLLO_SYNC).unwrap();
        let broker = LocalHttpBroker::from_manifest(&m, grants, cookies, None);
        let budget = CallBudget::default();

        let resp = broker.send(&HttpRequest::get(format!("{origin}/ok")), &budget).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body_text(), "{\"ok\":true}");
        assert!(!resp.headers.contains_key("set-cookie"), "Set-Cookie must never be exposed to JS");

        let err = broker.send(&HttpRequest::get(format!("{origin}/redirect")), &budget).unwrap_err();
        assert!(matches!(err, LocalHttpError::CrossOriginRedirect { .. }), "{err:?}");
        // Not followed, the redirect is the answer.
        let manual = HttpRequest { redirect: RedirectMode::Manual, ..HttpRequest::get(format!("{origin}/redirect")) };
        let resp = broker.send(&manual, &budget).unwrap();
        assert_eq!((resp.status, resp.headers.get("location").map(String::as_str)), (302, Some("http://127.0.0.1:1/escape")));
        srv.join().unwrap();
    }

    #[test]
    fn sealed_cookie_jar_attaches_only_to_session_domain_and_subdomains() {
        let store = CookieJarStore::new(Arc::new(MemorySecretBackend::new()));
        store
            .save_session(
                "backloggd-status",
                "backloggd",
                "backloggd.com",
                vec![StoredCookie {
                    name: "_session".into(),
                    value: "tok123".into(),
                    domain: None,
                    path: "/".into(),
                    secure: true,
                    http_only: true,
                    expires_at: None,
                }],
            )
            .unwrap();

        let exact = Url::parse("https://backloggd.com/u/me").unwrap();
        let sub = Url::parse("https://www.backloggd.com/u/me").unwrap();
        let plain = Url::parse("http://backloggd.com/u/me").unwrap();
        let evil = Url::parse("https://evilbackloggd.com/u/me").unwrap();
        let other = Url::parse("https://example.org/").unwrap();

        assert_eq!(store.cookie_header_for("backloggd-status", "backloggd", &exact).as_deref(), Some("_session=tok123"));
        assert_eq!(store.cookie_header_for("backloggd-status", "backloggd", &sub).as_deref(), Some("_session=tok123"));
        assert_eq!(store.cookie_header_for("backloggd-status", "backloggd", &plain), None, "secure cookie not sent over http");
        assert_eq!(store.cookie_header_for("backloggd-status", "backloggd", &evil), None);
        assert_eq!(store.cookie_header_for("backloggd-status", "backloggd", &other), None);
    }

    /// Resolves every name to `0` (a server on this computer), so a test reaches it as a public host.
    #[derive(Debug)]
    struct EveryNameTo(std::net::SocketAddr);

    impl Resolver for EveryNameTo {
        fn resolve(&self, _: &Uri, _: &ureq::config::Config, _: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
            let mut out = self.empty();
            out.push(self.0);
            Ok(out)
        }
    }

    /// A server that answers `routes` (`(path, head lines, body)`) and notes the request line
    /// and `Cookie` header of each request it gets.
    fn serve(routes: Vec<(&'static str, String, &'static str)>) -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let cookie = req.lines().find_map(|l| l.strip_prefix("cookie: ").or_else(|| l.strip_prefix("Cookie: "))).unwrap_or("");
                log.lock().push(format!("{path} [{cookie}]"));
                let Some((_, head, body)) = routes.iter().find(|r| r.0 == path) else { continue };
                let resp = format!("{head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (addr, seen)
    }

    #[test]
    fn a_manual_redirect_answers_the_3xx_itself_and_keeps_every_other_rule() {
        let (addr, seen) = serve(vec![
            (
                "/authorize?client=app",
                "HTTP/1.1 302 Found\r\nLocation: com.example.app://redirect/?code=v3.ABC\r\nSet-Cookie: npsso=sealed; Path=/".into(),
                "moved",
            ),
            ("/to-page", "HTTP/1.1 302 Found\r\nLocation: /page".into(), ""),
            ("/page", "HTTP/1.1 200 OK".into(), "page"),
        ]);
        let manifest = r#"
api = 1
id = "store-login"
name = "Store login"
version = "1.0.0"
author = "Tests"
main = "main.js"

[permissions.network]
hosts = ["http://store.test"]
cookies = true
rate = "10/s"
"#;
        let dir = tempfile::tempdir().unwrap();
        let grants = Arc::new(GrantStore::open(dir.path()));
        let cookies = Arc::new(CookieJarStore::new(Arc::new(MemorySecretBackend::new())));
        let broker = PublicHttpBroker::from_manifest(&parse(manifest).unwrap(), grants, cookies, None);
        let agent = Agent::with_parts(
            Agent::config_builder().http_status_as_error(false).max_redirects(0).max_redirects_will_error(false).proxy(None).build(),
            ureq::unversioned::transport::DefaultConnector::default(),
            EveryNameTo(addr),
        );
        let manual = |url: &str| HttpRequest { redirect: RedirectMode::Manual, ..HttpRequest::get(url) };

        let budget = CallBudget::default();
        let resp = broker.send_with(&agent, &manual("http://store.test/authorize?client=app"), &budget).unwrap();
        assert_eq!(resp.status, 302);
        assert_eq!(resp.headers.get("location").map(String::as_str), Some("com.example.app://redirect/?code=v3.ABC"));
        assert!(!resp.headers.contains_key("set-cookie"), "Set-Cookie must never be exposed to JS");
        assert_eq!(resp.body_text(), "moved");
        assert_eq!(resp.url, "http://store.test/authorize");
        assert_eq!((budget.requests_used(), budget.bytes_used()), (1, 5));
        assert_eq!(*seen.lock(), ["/authorize?client=app []"], "nothing is sent to the target");

        // The 3xx's cookie went to the sealed jar: the next request carries it.
        let resp = broker.send_with(&agent, &manual("http://store.test/to-page"), &budget).unwrap();
        assert_eq!((resp.status, resp.headers.get("location").map(String::as_str)), (302, Some("/page")));
        assert_eq!(seen.lock().last().map(String::as_str), Some("/to-page [npsso=sealed]"));

        // Following stays the default, each target checked as before.
        let resp = broker.send_with(&agent, &HttpRequest::get("http://store.test/to-page"), &budget).unwrap();
        assert_eq!((resp.status, resp.body_text().as_str()), (200, "page"));
        let err = broker.send_with(&agent, &HttpRequest::get("http://store.test/authorize?client=app"), &budget).unwrap_err();
        assert!(err.contains("redirect refused"), "{err}");

        // The address asked for still has to be allowed.
        let before = seen.lock().len();
        assert!(broker.send_with(&agent, &manual("http://other.test/authorize"), &budget).is_err());
        assert_eq!(seen.lock().len(), before);

        assert_eq!(RedirectMode::parse("never").unwrap_err(), "redirect \"never\" is not \"follow\" or \"manual\"");
    }

    #[test]
    fn a_package_refuses_plain_http_and_rechecks_access_after_a_redirect() {
        let (addr, seen) =
            serve(vec![("/start", "HTTP/1.1 302 Found\r\nLocation: /file".into(), ""), ("/file", "HTTP/1.1 200 OK".into(), "game")]);
        let mut manifest = parse(BACKLOGGD_STATUS).unwrap();
        manifest.permissions.network.hosts = vec![HostRule::parse("http://store.test").unwrap()];
        manifest.permissions.network.rate = crate::manifest::Rate::parse("10/s").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let grants = Arc::new(GrantStore::open(dir.path()));
        let cookies = Arc::new(CookieJarStore::new(Arc::new(MemorySecretBackend::new())));
        let agent = Agent::with_parts(
            Agent::config_builder().http_status_as_error(false).max_redirects(0).max_redirects_will_error(false).proxy(None).build(),
            ureq::unversioned::transport::DefaultConnector::default(),
            EveryNameTo(addr),
        );
        let broker = PublicHttpBroker::from_manifest(&manifest, grants, cookies, None).with_test_agent(agent);
        let why = broker.open_package("http://store.test/secret-path?key=secret", 0, &|| true).unwrap_err();
        assert!(!why.contains("secret"));
        assert!(seen.lock().is_empty());
        // Permit the initial local test request only. The manifest by itself
        // would also allow /file, but the per-hop guard must still run.
        let req = HttpRequest::get("http://store.test/start");
        let guard = |url: &Url| url.path() == "/start";
        assert!(broker.open(broker.agent(), &req, None, Timing::Stream, None, Some(&guard)).is_err());
        assert_eq!(*seen.lock(), ["/start []"]);
    }

    #[test]
    fn public_broker_enforces_manifest_hosts_and_granted_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let grants = Arc::new(GrantStore::open(dir.path()));
        let cookies = Arc::new(CookieJarStore::new(Arc::new(MemorySecretBackend::new())));
        let m = parse(BACKLOGGD_STATUS).unwrap();
        let broker = PublicHttpBroker::from_manifest(&m, grants.clone(), cookies, None);

        assert!(broker.check_url("https://backloggd.com/games/hades").is_ok());
        assert!(broker.check_url("https://www.backloggd.com/").is_ok());
        assert!(broker.check_url("https://evil.example.org/").is_err());
        assert!(broker.check_url("http://backloggd.com/").is_err());
        assert!(broker.check_url("https://127.0.0.1/").is_err());

        grants.grant_host("https://feed.example.org/rss", "rssUrl").unwrap();
        assert!(broker.check_url("https://feed.example.org/rss").is_ok());
    }
}
