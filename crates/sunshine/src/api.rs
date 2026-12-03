//! The web API of Sunshine and of its fork Apollo (`src/confighttp.cpp` of
//! Sunshine; Apollo kept the routes and changed the dialect):
//!
//! * `GET /api/apps`: the whole `apps.json`, `{"env": {..}, "apps": [..]}`.
//! * Sunshine: `POST /api/apps` with an application plus `"index"` (`-1`
//!   appends it, another index replaces that application; the list is then
//!   sorted by name, so indexes move after every save) and
//!   `DELETE /api/apps/<index>` to remove one.
//! * Apollo: applications carry a `uuid`. `POST /api/apps` saves the
//!   application of that `uuid` (no `uuid`: a new one), and
//!   `POST /api/apps/delete` with `{"uuid": ..}` removes one.
//!
//! The sign-in differs too: every Sunshine request carries basic auth,
//! while Apollo signs in once with `POST /api/login` (a JSON body) and
//! answers with a session cookie — named `auth` in Apollo 0.4.6, while
//! some builds use `sunshine_session` — which later requests carry.
//! Which of the two answers is found out on the first request ([`Client`]):
//! basic auth first; a 401 there and a working login means Apollo.
//!
//! Apollo keeps a single session for the whole server: a login ends the
//! one before it. Each sync signs in anew (the app makes a [`Client`] per
//! sync), so it signs out a browser that was on Apollo's web UI; a browser
//! signing in ends the client's session in turn, which [`Client`] renews
//! once before giving up. Syncs are rare (Heronite's start, a change in
//! the picked games), so this is left as it is.
//!
//! A 401 is a wrong user name or password; a redirect (to `/welcome`)
//! means the host has no account yet; a 403 means the address does not
//! accept this computer (`origin_web_ui_allowed`). POST and DELETE check a
//! CSRF token only when the request has an `Origin` or `Referer` header,
//! which this client never sends.
//!
//! Only a host on this computer is talked to ([`is_this_computer`]): the
//! entries hold this computer's paths (Heronite's executable, the covers),
//! which mean nothing to a host elsewhere. That is also why its
//! self-signed certificate is not verified: what answers on the loopback
//! address is already on this machine.

use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};

/// What went wrong talking to Sunshine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The address is not an `http(s)://host[:port]` address.
    BadAddress,
    /// The address is another computer's; only this computer's Sunshine
    /// can run the entries.
    NotThisComputer,
    /// Nothing answers there (refused, unknown host, timed out). The text is
    /// for the log.
    Unreachable(String),
    /// Wrong user name or password.
    Unauthorized,
    /// Sunshine runs but has no web UI account yet.
    NotSetUp,
    /// Sunshine refuses this computer (its "origin" setting).
    Forbidden,
    /// Anything else Sunshine (or the connection) answered.
    Api(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadAddress => write!(f, "not a Sunshine address"),
            Error::NotThisComputer => write!(f, "not an address on this computer"),
            Error::Unreachable(e) => write!(f, "Sunshine does not answer: {e}"),
            Error::Unauthorized => write!(f, "Sunshine refused the user name or password"),
            Error::NotSetUp => write!(f, "Sunshine has no web UI account yet"),
            Error::Forbidden => write!(f, "Sunshine does not accept requests from this computer"),
            Error::Api(e) => write!(f, "Sunshine: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// The default address of Sunshine's web UI.
pub const DEFAULT_ADDRESS: &str = "https://localhost:47990";

/// `localhost:47990` → `https://localhost:47990`, trailing slashes off.
/// `None` when it cannot be an address.
pub fn normalize_address(address: &str) -> Option<String> {
    let a = address.trim();
    let (scheme, rest) = a.split_once("://").unwrap_or(("https", a));
    let rest = rest.trim_end_matches('/');
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.contains(char::is_whitespace) || rest.contains('?') || rest.contains('#') {
        return None;
    }
    Some(format!("{scheme}://{rest}"))
}

/// The host of `https://host:port/path` (IPv6 without its brackets).
fn host_of(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    if let Some(v6) = authority.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

/// Whether `address` is this computer: `localhost`, `127.x.x.x` or `::1`.
pub fn is_this_computer(address: &str) -> bool {
    let host = host_of(address);
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Which host answers at the address: upstream Sunshine, or Apollo.
/// Found out on the client's first request ([`Client::dialect`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Sunshine,
    Apollo,
}

impl Dialect {
    /// The host's name, as its users know it (not translated).
    pub fn name(self) -> &'static str {
        match self {
            Dialect::Sunshine => "Sunshine",
            Dialect::Apollo => "Apollo",
        }
    }
}

/// How requests sign in, which is also which dialect the host speaks.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Auth {
    /// Sunshine: the `Authorization` header's value (`Basic ..`).
    Basic(String),
    /// Apollo: the `Cookie` header's value (`auth=..`), from its login.
    Session(String),
}

impl Auth {
    fn header(&self) -> (&'static str, &str) {
        match self {
            Auth::Basic(value) => ("Authorization", value),
            Auth::Session(value) => ("Cookie", value),
        }
    }

    fn dialect(&self) -> Dialect {
        match self {
            Auth::Basic(_) => Dialect::Sunshine,
            Auth::Session(_) => Dialect::Apollo,
        }
    }
}

/// One application in the host's list, addressed the way the host does:
/// by its place in the list on Sunshine, by its `uuid` on Apollo. Build
/// one with [`Place::of`] for an application [`Client::apps`] read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    index: usize,
    uuid: Option<String>,
}

impl Place {
    pub fn of(index: usize, app: &Value) -> Self {
        Self { index, uuid: app.get("uuid").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) }
    }

    /// Its place in the list as last read (what Sunshine's indexes mean).
    pub fn index(&self) -> usize {
        self.index
    }

    /// Its `uuid`, on Apollo.
    pub fn uuid(&self) -> Option<&str> {
        self.uuid.as_deref()
    }
}

/// A signed-in connection to one Sunshine or Apollo.
pub struct Client {
    base: String,
    username: String,
    password: String,
    basic: String,
    /// The sign-in the host turned out to use; `None` until the first
    /// request finds out.
    auth: Mutex<Option<Auth>>,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(address: &str, username: &str, password: &str) -> Result<Self, Error> {
        let base = normalize_address(address).ok_or(Error::BadAddress)?;
        if !is_this_computer(&base) {
            return Err(Error::NotThisComputer);
        }
        let basic = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}")));
        let tls = ureq::tls::TlsConfig::builder().disable_verification(true).build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("Heronite")
            .build()
            .into();
        Ok(Self { base, username: username.into(), password: password.into(), basic, auth: Mutex::new(None), agent })
    }

    /// The address requests go to (normalized).
    pub fn address(&self) -> &str {
        &self.base
    }

    /// Which host this is, once a request has found out.
    pub fn dialect(&self) -> Option<Dialect> {
        self.auth.lock().unwrap().as_ref().map(Auth::dialect)
    }

    /// The applications, in the host's order (the order indexes refer to).
    pub fn apps(&self) -> Result<Vec<Value>, Error> {
        let doc = self.execute(|auth| {
            let (name, value) = auth.header();
            let url = format!("{}/api/apps", self.base);
            self.agent.get(&url).header(name, value).call()
        })?;
        match doc.get("apps") {
            Some(Value::Array(apps)) => Ok(apps.clone()),
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(_) => Err(Error::Api("the application list is not a list".into())),
        }
    }

    /// Saves `app` where `at` says (`None`: as a new application): by its
    /// index on Sunshine, by its `uuid` on Apollo. The application is sent
    /// as it is otherwise, so an update passes the stored application with
    /// the changes applied to it, keeping the keys the user added.
    pub fn save(&self, app: &Value, at: Option<&Place>) -> Result<(), Error> {
        if !app.is_object() {
            return Err(Error::Api("an application must be an object".into()));
        }
        if self.dialect() == Some(Dialect::Apollo) && at.is_some_and(|p| p.uuid().is_none()) {
            return Err(Error::Api("the application has no uuid to save by".into()));
        }
        self.execute(|auth| {
            let mut body = app.clone();
            let obj = body.as_object_mut().expect("checked above");
            match auth {
                // Sunshine replaces by index (`-1` appends).
                Auth::Basic(_) => {
                    obj.insert("index".into(), at.map_or(json!(-1), |p| json!(p.index())));
                }
                // Apollo replaces the application of that `uuid`; without
                // one it adds a new application (and gives it a `uuid`).
                Auth::Session(_) => {
                    obj.remove("index");
                    match at.and_then(Place::uuid) {
                        Some(uuid) => obj.insert("uuid".into(), json!(uuid)),
                        None => obj.remove("uuid"),
                    };
                }
            }
            let (name, value) = auth.header();
            let url = format!("{}/api/apps", self.base);
            self.agent.post(&url).header(name, value).header("Content-Type", "application/json").send(body.to_string())
        })
        .map(drop)
    }

    /// Deletes the application at `at`.
    pub fn delete(&self, at: &Place) -> Result<(), Error> {
        if self.dialect() == Some(Dialect::Apollo) && at.uuid().is_none() {
            return Err(Error::Api("the application has no uuid to delete by".into()));
        }
        self.execute(|auth| {
            let (name, value) = auth.header();
            match auth {
                Auth::Basic(_) => {
                    let url = format!("{}/api/apps/{}", self.base, at.index());
                    self.agent.delete(&url).header(name, value).call()
                }
                Auth::Session(_) => {
                    let url = format!("{}/api/apps/delete", self.base);
                    let body = json!({ "uuid": at.uuid() });
                    self.agent.post(&url).header(name, value).header("Content-Type", "application/json").send(body.to_string())
                }
            }
        })
        .map(drop)
    }

    /// Runs one request with the sign-in the host uses, finding out which
    /// one on the first call: the request is made with basic auth, and
    /// only a 401 there leads to Apollo's login and a retry with its
    /// session cookie — so a Sunshine costs no extra request. An Apollo
    /// session that stops working (Apollo restarted, say) is signed in
    /// once more before the request is retried.
    fn execute(&self, make: impl Fn(&Auth) -> Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, Error> {
        let known = self.auth.lock().unwrap().clone();
        match known {
            Some(auth @ Auth::Basic(_)) => answer(make(&auth)),
            Some(auth @ Auth::Session(_)) => {
                let resp = make(&auth);
                if status(&resp) != Some(401) {
                    return answer(resp);
                }
                let auth = self.login()?;
                answer(make(&auth))
            }
            None => {
                let basic = Auth::Basic(self.basic.clone());
                let resp = make(&basic);
                match status(&resp) {
                    Some(401) => {}
                    // Basic auth went through: Sunshine.
                    Some(200..=299) => {
                        *self.auth.lock().unwrap() = Some(basic);
                        return answer(resp);
                    }
                    // Nothing answered, or an answer both give before
                    // looking at the sign-in (a 403 for the address, the
                    // redirect to `/welcome`): still unknown.
                    _ => return answer(resp),
                }
                // Not Sunshine's answer to basic auth: maybe Apollo. A
                // login that fails in a way only a non-Apollo explains
                // (an HTTP error page, no session cookie) means the 401
                // was the real answer after all.
                match self.login() {
                    Ok(auth) => answer(make(&auth)),
                    Err(Error::Api(_)) => Err(Error::Unauthorized),
                    Err(e) => Err(e),
                }
            }
        }
    }

    /// Signs in the Apollo way (`POST /api/login`) and keeps the session
    /// cookie as this client's sign-in. Apollo answers its login with an
    /// empty body — the cookie is the whole answer — so, unlike the app
    /// routes, nothing here is read as JSON.
    fn login(&self) -> Result<Auth, Error> {
        let url = format!("{}/api/login", self.base);
        let body = json!({ "username": self.username, "password": self.password }).to_string();
        let resp = self.agent.post(&url).header("Content-Type", "application/json").send(body);
        let resp = resp.map_err(transport)?;
        let status = resp.status().as_u16();
        let cookie = resp.headers().get_all("set-cookie").iter().filter_map(|v| v.to_str().ok()).find_map(session_cookie);
        match status {
            200..=299 => {}
            401 => return Err(Error::Unauthorized),
            403 => return Err(Error::Forbidden),
            300..=399 => return Err(Error::NotSetUp),
            _ => return Err(Error::Api(format!("HTTP {status}"))),
        }
        let cookie = cookie.ok_or_else(|| Error::Api("Apollo's login set no session cookie".into()))?;
        let auth = Auth::Session(cookie);
        *self.auth.lock().unwrap() = Some(auth.clone());
        Ok(auth)
    }
}

/// The session pair of a `Set-Cookie` value, attributes off:
/// `auth=abc; Path=/; HttpOnly` → `auth=abc`. Apollo 0.4.6 names its
/// session cookie `auth`; other builds have used `sunshine_session`.
fn session_cookie(set_cookie: &str) -> Option<String> {
    let pair = set_cookie.split(';').next()?.trim();
    (pair.starts_with("auth=") || pair.starts_with("sunshine_session=")).then(|| pair.to_string())
}

/// The HTTP status of a finished request, when there is one.
fn status(resp: &Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Option<u16> {
    resp.as_ref().ok().map(|r| r.status().as_u16())
}

/// Turns a response into its JSON body, or the error it stands for.
fn answer(resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, Error> {
    let mut resp = resp.map_err(transport)?;
    let status = resp.status().as_u16();
    // Small answers only; the app list of a big library stays well under this.
    let body = resp.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string().unwrap_or_default();
    match status {
        200..=299 => {
            let doc: Value = serde_json::from_str(&body).map_err(|e| Error::Api(format!("unreadable answer: {e}")))?;
            if doc.get("status").and_then(Value::as_bool) == Some(false) {
                return Err(Error::Api(message(&doc).unwrap_or_else(|| "refused".into())));
            }
            Ok(doc)
        }
        300..=399 => Err(Error::NotSetUp),
        401 => Err(Error::Unauthorized),
        403 => Err(Error::Forbidden),
        _ => {
            let detail = serde_json::from_str::<Value>(&body).ok().and_then(|d| message(&d)).unwrap_or_else(|| short(&body));
            Err(Error::Api(if detail.is_empty() { format!("HTTP {status}") } else { format!("HTTP {status}: {detail}") }))
        }
    }
}

fn message(doc: &Value) -> Option<String> {
    doc.get("error").and_then(Value::as_str).map(str::to_string)
}

fn short(body: &str) -> String {
    body.trim().chars().take(200).collect()
}

fn transport(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed | ureq::Error::HostNotFound | ureq::Error::Timeout(_) => {
            Error::Unreachable(e.to_string())
        }
        other => Error::Api(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_this_computer, normalize_address, session_cookie, Client, Error, Place};
    use serde_json::json;

    #[test]
    fn addresses_get_a_scheme_and_lose_trailing_slashes() {
        assert_eq!(normalize_address("localhost:47990").as_deref(), Some("https://localhost:47990"));
        assert_eq!(normalize_address(" https://localhost:47990/ ").as_deref(), Some("https://localhost:47990"));
        assert_eq!(normalize_address("HTTP://127.0.0.1:47990").as_deref(), Some("http://127.0.0.1:47990"));
        assert_eq!(normalize_address("https://pc.lan:47990/sub").as_deref(), Some("https://pc.lan:47990/sub"));
        assert_eq!(normalize_address(""), None);
        assert_eq!(normalize_address("ftp://x"), None);
        assert_eq!(normalize_address("https://"), None);
        assert_eq!(normalize_address("https://a b"), None);
        assert_eq!(normalize_address("https://x/?q=1"), None);
    }

    #[test]
    fn only_this_computer_is_accepted() {
        for a in ["https://localhost:47990", "https://LOCALHOST", "http://127.0.0.1:47990", "https://127.1.2.3", "https://[::1]:47990/x"] {
            assert!(is_this_computer(a), "{a}");
        }
        for a in [
            "https://pc.lan:47990",
            "https://192.168.1.20:47990",
            "https://[::2]:47990",
            "https://localhost.evil.com",
            "https://localhost@evil.com",
        ] {
            assert!(!is_this_computer(a), "{a}");
        }
        assert!(matches!(Client::new("https://192.168.1.20:47990", "u", "p"), Err(Error::NotThisComputer)));
        assert!(matches!(Client::new("ftp://localhost", "u", "p"), Err(Error::BadAddress)));
        assert!(Client::new("localhost:47990", "u", "p").is_ok());
    }

    #[test]
    fn the_session_cookie_is_read_out_of_set_cookie() {
        assert_eq!(session_cookie("sunshine_session=abc123; Path=/; HttpOnly").as_deref(), Some("sunshine_session=abc123"));
        assert_eq!(session_cookie("sunshine_session=abc123").as_deref(), Some("sunshine_session=abc123"));
        assert_eq!(session_cookie(" sunshine_session=a=b=c ; Secure").as_deref(), Some("sunshine_session=a=b=c"));
        assert_eq!(session_cookie("other=1; Path=/"), None);
        assert_eq!(session_cookie("sunshine_sessionx=abc"), None);
        assert_eq!(session_cookie("auth=abc123; Path=/; HttpOnly").as_deref(), Some("auth=abc123"));
        assert_eq!(session_cookie("auth=a=b=c").as_deref(), Some("auth=a=b=c"));
        assert_eq!(session_cookie("auth2=abc"), None);
        assert_eq!(session_cookie(""), None);
    }

    #[test]
    fn a_place_keeps_the_index_and_reads_the_uuid() {
        let app = json!({ "name": "Desktop", "uuid": "43269E78-52ED-6F2F-0E97-E47EA126B919" });
        let place = Place::of(3, &app);
        assert_eq!(place.index(), 3);
        assert_eq!(place.uuid(), Some("43269E78-52ED-6F2F-0E97-E47EA126B919"));
        // Sunshine's applications have no `uuid`; an empty one is none.
        assert_eq!(Place::of(0, &json!({ "name": "Desktop" })).uuid(), None);
        assert_eq!(Place::of(0, &json!({ "uuid": "" })).uuid(), None);
        assert_eq!(Place::of(0, &json!({ "uuid": 7 })).uuid(), None);
    }
}
