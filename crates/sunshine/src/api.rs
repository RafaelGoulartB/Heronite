use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};

/// What went wrong talking to Sunshine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    BadAddress,
    NotThisComputer,
    Unreachable(String),
    Unauthorized,
    NotSetUp,
    Forbidden,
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum Auth {
    Basic(String),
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

fn session_cookie(set_cookie: &str) -> Option<String> {
    let pair = set_cookie.split(';').next()?.trim();
    (pair.starts_with("auth=") || pair.starts_with("sunshine_session=")).then(|| pair.to_string())
}

fn status(resp: &Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Option<u16> {
    resp.as_ref().ok().map(|r| r.status().as_u16())
}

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
    use super::{is_this_computer, Client, Error};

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
}
