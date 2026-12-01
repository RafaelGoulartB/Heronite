//! Store login window. Opens a store's login page in an embedded web view
//! (WebKitGTK on Linux, WebView2 on Windows), waits for the authorization
//! code the store hands back and prints it to stdout, then exits with status
//! 0. Exits with [`CLOSED`] when the window is closed first (on Windows also
//! when the program that started it exits), and on Windows with 5 when the
//! WebView2 runtime is not installed; any other status means it failed (the
//! app tells the user then).
//!
//! * no arguments (or `--store epic`): Epic Games;
//! * `--store gog`: GOG (the code comes back in the `on_login_success` page URL);
//! * `--store amazon --url <sign-in URL>`: Amazon Games (the URL is made by
//!   nile for this login; the code comes back in the return URL).
//! * `--store xbox --url <sign-in URL>`: a Microsoft account, for Xbox (the
//!   URL is made by the app for this sign-in). What it prints is the whole
//!   address the sign-in ends on (`login.live.com/oauth20_desktop.srf?code=…&state=…`,
//!   or `?error=…` when the user said no): the app checks it is its sign-in.
//! * `--store ea`: the EA account. The user signs in on EA's site
//!   ([`EA_LOGIN_URL`]), which then shows another of its pages: the window
//!   asks EA there for a token of its web client ([`EA_TOKEN_URL`]), which
//!   EA answers as JSON. Once it did, what is printed is
//!   the window's cookies for `accounts.ea.com` (`{"cookies":[{"name":…,
//!   "value":…}]}`), the web session the app asks for tokens with; the
//!   token itself is left behind.
//! * `--store ext --url <https-url> --cookies-for <domain> --profile <dir>`:
//!   generic isolated extension sign-in. Optional `--done-prefix <https-prefix>`,
//!   `--done-cookie <name>`, and `--title <text>` (the window title always
//!   shows the current page URL). Prints captured cookies for `<domain>` as
//!   JSON on stdout.
//!
//! The main app spawns this helper and reads stdout; it lives in its own
//! binary so the GPUI app does not carry a web engine.
//!
//! `--smoke` loads a local page instead (never touches the network): prints
//! `SMOKE-READY` once it is loaded and stays open for a few seconds, for
//! checking that the window opens where expected.

// A window program on Windows: no console opens with it (the app reads its
// redirected stdout all the same).
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
// The window is WebKitGTK's (Linux) or WebView2's (Windows); elsewhere only
// the tests use the parsing below.
#![cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]

#[cfg(windows)]
mod windows;

use std::path::PathBuf;

use url::Url;

/// Exit status when the user closes the window before a code arrived (GTK
/// itself exits with 1 when it loses the display).
const CLOSED: i32 = 4;

/// Epic's login with no client named: for the launcher's user agent
/// ([`EPIC_USER_AGENT`]) Epic picks legendary's client
/// (`34a02cf8f4414e29b15921876da36f9a`) and, once signed in, sends the page to
/// that client's own redirect, `https://localhost/launcher/authorized?code=...`,
/// where the code is taken. A code for any other client is refused by
/// `legendary auth`.
///
/// Not legendary's `redirectUrl=https://www.epicgames.com/id/api/redirect?...`
/// (what `legendary.gl/epiclogin` opens): Epic no longer knows that redirect
/// for the client and the page stops on "Invalid Client - Redirect URL is not
/// known to the client" after signing in. Not `clientId=` either: the page then
/// takes the window for the launcher and waits for its JS bridge.
const EPIC_LOGIN_URL: &str = "https://www.epicgames.com/id/login?responseType=code";
const EPIC_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) EpicGamesLauncher";
/// The sign-in of EA's own site. Not [`EA_TOKEN_URL`]'s client: EA no longer
/// signs anyone in for it ("Your request cannot be completed. Service
/// limitations apply." after the password), though it still gives its token
/// to a session signed in here.
const EA_LOGIN_URL: &str = "https://www.ea.com/login";
/// EA's token for the client of its web pages, answered as JSON
/// (`nucleus:rest`), without a page (`prompt=none`): `login_required` with
/// no session. The clients of Lutris and Playnite ask the same.
const EA_TOKEN_URL: &str =
    "https://accounts.ea.com/connect/auth?client_id=ORIGIN_JS_SDK&response_type=token&redirect_uri=nucleus:rest&prompt=none";
/// The address whose cookies are the session (the app sends them there).
const EA_COOKIES_URL: &str = "https://accounts.ea.com/connect/auth";
/// What the EA sign-in hands over in place of a code: the cookies follow.
const EA_DONE: &str = "ea-signed-in";
/// What the generic extension sign-in hands over in place of a code: cookies follow.
const EXT_DONE: &str = "ext-signed-in";
/// How many times the window goes to [`EA_TOKEN_URL`] from another page of
/// EA's site (each return to [`EA_LOGIN_URL`] from a `login_required`
/// follows one).
const EA_MAX_RETURNS: u32 = 5;
const GOG_LOGIN_URL: &str = "https://auth.gog.com/auth?client_id=46899977096215655&redirect_uri=https%3A%2F%2Fembed.gog.com%2Fon_login_success%3Forigin%3Dclient&response_type=code&layout=galaxy";
/// A desktop browser: the Amazon pages refuse unknown web views.
/// (WebView2's own user agent is one already: Microsoft Edge's.)
#[cfg(target_os = "linux")]
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Store {
    Epic,
    Gog,
    Amazon,
    Xbox,
    Ea,
    Ext,
}

impl Store {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "epic" => Some(Self::Epic),
            "gog" => Some(Self::Gog),
            "amazon" => Some(Self::Amazon),
            "xbox" => Some(Self::Xbox),
            "ea" => Some(Self::Ea),
            "ext" => Some(Self::Ext),
            _ => None,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Epic => "Epic Games login",
            Self::Gog => "GOG login",
            Self::Amazon => "Amazon Games login",
            Self::Xbox => "Xbox sign-in",
            Self::Ea => "EA sign-in",
            Self::Ext => "Extension — Sign in",
        }
    }

    /// The user agent of the store's pages; `None` keeps WebKitGTK's own.
    #[cfg(target_os = "linux")]
    fn user_agent(self) -> Option<&'static str> {
        match self {
            Self::Epic => Some(EPIC_USER_AGENT),
            // GOG's login is behind Cloudflare's check (Turnstile), which
            // never lets a WebKit through that says it is Chrome: it asks
            // "Verify you are human" and the box fails every time.
            Self::Gog => None,
            Self::Amazon | Self::Xbox | Self::Ea | Self::Ext => Some(BROWSER_USER_AGENT),
        }
    }

    /// The authorization code in a URL the store navigates to.
    fn code_from_url(self, url: &str) -> Option<String> {
        let address = url;
        let url = Url::parse(url).ok()?;
        // Microsoft's desktop redirect: the whole address, for the app to check.
        if self == Self::Xbox {
            let done = url.host_str() == Some("login.live.com")
                && url.path() == "/oauth20_desktop.srf"
                && url.query_pairs().any(|(k, v)| (k == "code" || k == "error") && !v.is_empty());
            return done.then(|| address.to_string());
        }
        // The token is sent to `nucleus:rest` when EA redirects instead of
        // answering on its own address. An error sent there ends the window
        // too (the page could not open the address): the app finds out
        // from the session it is handed.
        if self == Self::Ea {
            return (url.scheme() == "nucleus").then(|| EA_DONE.to_string());
        }
        let (host_ok, param) = match self {
            // Epic redirects to https://localhost/launcher/authorized?code=...
            Self::Epic => (url.host_str() == Some("localhost"), "code"),
            Self::Gog => (url.host_str() == Some("embed.gog.com") && url.path().starts_with("/on_login_success"), "code"),
            // Any amazon.com page that carries the code (the sign-in's return URL).
            Self::Amazon => {
                (url.host_str().is_some_and(|h| h == "amazon.com" || h.ends_with(".amazon.com")), "openid.oa2.authorization_code")
            }
            Self::Xbox | Self::Ea | Self::Ext => return None,
        };
        if !host_ok {
            return None;
        }
        url.query_pairs().find(|(k, _)| k == param).map(|(_, v)| v.into_owned()).filter(|c| !c.is_empty())
    }
}

/// Configuration for `--store ext` (isolated extension sign-in).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtConfig {
    done_prefix: Option<String>,
    done_cookie: Option<String>,
    cookies_for: String,
    profile: PathBuf,
    title: Option<String>,
}

impl ExtConfig {
    fn cookies_url(&self) -> String {
        format!("https://{}/", self.cookies_for)
    }

    fn matches_done_prefix(&self, url: &str) -> bool {
        self.done_prefix.as_deref().is_some_and(|prefix| url.starts_with(prefix))
    }
}

/// Parsed command-line arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LaunchConfig {
    store: Store,
    url: String,
    ext: Option<ExtConfig>,
}

impl LaunchConfig {
    fn initial_title(&self) -> String {
        match &self.ext {
            Some(ext) => ext_window_title(ext.title.as_deref(), &self.url),
            None => self.store.title().to_string(),
        }
    }
}

fn validate_https_url(flag: &str, raw: &str) -> Result<String, String> {
    let parsed = Url::parse(raw).map_err(|e| format!("{flag} must be a valid https URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err(format!("{flag} must use https://"));
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(format!("{flag} must include a host"));
    }
    Ok(raw.to_string())
}

fn validate_cookie_domain(raw: &str) -> Result<String, String> {
    let trimmed = raw.strip_prefix('.').unwrap_or(raw);
    if trimmed.is_empty()
        || trimmed.ends_with('.')
        || trimmed.contains("..")
        || !trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err(format!("--cookies-for must be a valid domain name, got {raw:?}"));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Window title for `--store ext`, combining the caller's label with the real
/// current URL (without query/fragment parameters) so the user can always
/// verify which host they are signing into.
fn ext_window_title(base: Option<&str>, current_url: &str) -> String {
    let label = base.unwrap_or("Extension — Sign in");
    let shown = display_url(current_url);
    if shown.is_empty() {
        label.to_string()
    } else {
        format!("{label} — {shown}")
    }
}

fn display_url(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(mut parsed) => {
            parsed.set_query(None);
            parsed.set_fragment(None);
            parsed.into()
        }
        Err(_) => raw.chars().take(120).collect(),
    }
}

/// What the command line asks for: the store, start page, and optional `--store ext` config.
fn parse_args(args: &[String]) -> Result<LaunchConfig, String> {
    let mut store = Store::Epic;
    let mut url = None;
    let mut done_prefix = None;
    let mut done_cookie = None;
    let mut cookies_for = None;
    let mut profile = None;
    let mut title = None;

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--store" => {
                let name = it.next().ok_or("--store needs a value")?;
                store = Store::parse(name).ok_or_else(|| format!("unknown store {name}"))?;
            }
            "--url" => url = Some(it.next().ok_or("--url needs a value")?.clone()),
            "--done-prefix" => done_prefix = Some(it.next().ok_or("--done-prefix needs a value")?.clone()),
            "--done-cookie" => done_cookie = Some(it.next().ok_or("--done-cookie needs a value")?.clone()),
            "--cookies-for" => cookies_for = Some(it.next().ok_or("--cookies-for needs a value")?.clone()),
            "--profile" => profile = Some(it.next().ok_or("--profile needs a value")?.clone()),
            "--title" => title = Some(it.next().ok_or("--title needs a value")?.clone()),
            "--smoke" => {}
            other => return Err(format!("unknown argument {other}")),
        }
    }

    if store != Store::Ext
        && (done_prefix.is_some() || done_cookie.is_some() || cookies_for.is_some() || profile.is_some() || title.is_some())
    {
        return Err("--done-prefix, --done-cookie, --cookies-for, --profile and --title require --store ext".into());
    }

    if store == Store::Ext {
        let raw_url = url.ok_or("--store ext needs --url")?;
        let valid_url = validate_https_url("--url", &raw_url)?;
        let valid_prefix = match done_prefix {
            Some(p) => Some(validate_https_url("--done-prefix", &p)?),
            None => None,
        };
        let valid_cookie = match done_cookie {
            Some(c) if c.is_empty() || c.bytes().any(|b| b <= 0x20 || b == b'=' || b == b';') => {
                return Err("--done-cookie must be a non-empty cookie name".into());
            }
            other => other,
        };
        let raw_domain = cookies_for.ok_or("--store ext needs --cookies-for")?;
        let valid_domain = validate_cookie_domain(&raw_domain)?;
        let raw_profile = profile.ok_or("--store ext needs --profile")?;
        if raw_profile.is_empty() {
            return Err("--profile must not be empty".into());
        }
        let valid_title = match title {
            Some(t) if t.trim().is_empty() => return Err("--title must not be empty".into()),
            other => other,
        };
        return Ok(LaunchConfig {
            store,
            url: valid_url,
            ext: Some(ExtConfig {
                done_prefix: valid_prefix,
                done_cookie: valid_cookie,
                cookies_for: valid_domain,
                profile: PathBuf::from(raw_profile),
                title: valid_title,
            }),
        });
    }

    let url = match (store, url) {
        (_, Some(u)) => u,
        (Store::Epic, None) => EPIC_LOGIN_URL.to_string(),
        (Store::Gog, None) => GOG_LOGIN_URL.to_string(),
        (Store::Amazon, None) => return Err("--store amazon needs --url".into()),
        (Store::Xbox, None) => return Err("--store xbox needs --url".into()),
        (Store::Ea, None) => EA_LOGIN_URL.to_string(),
        (Store::Ext, None) => unreachable!(),
    };
    Ok(LaunchConfig { store, url, ext: None })
}

/// The code in the JSON page of `epicgames.com/id/api/redirect`
/// (`{"redirectUrl": ..., "sid": null, "authorizationCode": "..."}`), given
/// the text the page shows. `eval` results arrive JSON-encoded as a string.
fn code_from_page_text(text: &str) -> Option<String> {
    let text = match serde_json::from_str::<String>(text) {
        Ok(inner) => inner,
        Err(_) => text.to_string(),
    };
    let doc: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    doc.get("authorizationCode")
        .and_then(|c| c.as_str())
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .or_else(|| doc.get("redirectUrl").and_then(|u| u.as_str()).and_then(|u| Store::Epic.code_from_url(u)))
}

/// Where the EA sign-in is, by the address of the page shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EaPage {
    /// `connect/auth` itself: its text may be the token.
    Token,
    /// Another page of EA's site (not its sign-in): the window goes to
    /// [`EA_TOKEN_URL`], which answers at once for a signed-in session.
    Elsewhere,
    /// The sign-in (EA's, and the pages of `www.ea.com` it passes through),
    /// or a page of another site.
    Other,
}

fn ea_page(url: &str) -> EaPage {
    let Ok(url) = Url::parse(url) else { return EaPage::Other };
    let host = url.host_str().unwrap_or("");
    if url.scheme() != "https" || !(host == "ea.com" || host.ends_with(".ea.com")) {
        return EaPage::Other;
    }
    match host {
        // Not the client EA's site signs in with on the way.
        "accounts.ea.com" if url.path() == "/connect/auth" => match url.query_pairs().find(|(k, _)| k == "client_id") {
            Some((_, id)) if id != "ORIGIN_JS_SDK" => EaPage::Other,
            _ => EaPage::Token,
        },
        "accounts.ea.com" | "signin.ea.com" => EaPage::Other,
        // `/login`, then `/login_check` once EA signed the user in.
        "www.ea.com" | "ea.com" if url.path_segments().is_some_and(|mut s| s.any(|s| s == "login" || s == "login_check")) => EaPage::Other,
        _ => EaPage::Elsewhere,
    }
}

/// Reads the text of `connect/auth` (in a `<pre>` of its own when a JSON
/// viewer formats it), for [`ea_token_in`]. A window not signed in
/// (`login_required`) goes on to [`EA_LOGIN_URL`] from the page itself, once
/// (the page is read again while the next one loads): the callback that
/// gets the text cannot reach the view.
const EA_READ_SCRIPT: &str = concat!(
    "(function(){var p=document.querySelector('pre');",
    "var t=p?p.innerText:(document.body?document.body.innerText:'');",
    "try{var d=JSON.parse(t.slice(t.indexOf('{'),t.lastIndexOf('}')+1));",
    "if((d.error==='login_required'||d.error_code==='login_required')&&!d.access_token&&!window.__heroniteBack)",
    "{window.__heroniteBack=1;location.replace('https://www.ea.com/login');}}catch(e){}",
    "return t;})()"
);

/// The text of `connect/auth` holds a token (JSON with `access_token`;
/// `eval` hands it back JSON-encoded, and a JSON viewer may add text).
fn ea_token_in(text: &str) -> bool {
    let text = serde_json::from_str::<String>(text).unwrap_or_else(|_| text.to_string());
    let json = match (text.find('{'), text.rfind('}')) {
        (Some(a), Some(b)) if a < b => &text[a..=b],
        _ => return false,
    };
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|d| d.get("access_token").and_then(|t| t.as_str()).map(|t| !t.is_empty()))
        .unwrap_or(false)
}

/// What the EA sign-in prints: the cookies, as JSON.
fn ea_cookies_json<'a>(cookies: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let list: Vec<serde_json::Value> = cookies.into_iter().map(|(name, value)| serde_json::json!({"name": name, "value": value})).collect();
    serde_json::json!({ "cookies": list }).to_string()
}

/// One cookie captured for `--store ext` (never credentials or page content).
#[derive(Debug, Clone, PartialEq, Eq)]
struct CapturedCookie {
    name: String,
    value: String,
    domain: Option<String>,
    path: Option<String>,
    secure: Option<bool>,
    http_only: Option<bool>,
}

/// What `--store ext` prints: cookies captured for `--cookies-for`, as JSON.
fn ext_cookies_json(cookies: &[CapturedCookie]) -> String {
    let list: Vec<serde_json::Value> = cookies
        .iter()
        .map(|c| {
            let mut obj = serde_json::Map::new();
            obj.insert("name".into(), serde_json::Value::String(c.name.clone()));
            obj.insert("value".into(), serde_json::Value::String(c.value.clone()));
            if let Some(ref d) = c.domain {
                obj.insert("domain".into(), serde_json::Value::String(d.clone()));
            }
            if let Some(ref p) = c.path {
                obj.insert("path".into(), serde_json::Value::String(p.clone()));
            }
            if let Some(s) = c.secure {
                obj.insert("secure".into(), serde_json::Value::Bool(s));
            }
            if let Some(h) = c.http_only {
                obj.insert("http_only".into(), serde_json::Value::Bool(h));
            }
            serde_json::Value::Object(obj)
        })
        .collect();
    serde_json::json!({ "cookies": list }).to_string()
}

#[cfg(target_os = "linux")]
fn main() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::time::Duration;

    use gtk::glib;
    use gtk::prelude::*;
    use wry::{PageLoadEvent, WebContext, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let smoke = args.iter().any(|a| a == "--smoke");
    let config = match parse_args(&args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let store = config.store;
    let start_url = config.url.clone();
    let ext = config.ext.clone();
    let initial_title = config.initial_title();

    if let Some(ref ext) = ext {
        if let Err(e) = std::fs::create_dir_all(&ext.profile) {
            eprintln!("could not create profile directory {}: {e}", ext.profile.display());
            std::process::exit(2);
        }
    }

    // WebKitGTK's DMA-BUF renderer gets the window killed with a Wayland
    // protocol error (71) as soon as it is drawn on some drivers (NVIDIA); a
    // login page renders fine without it. Set before GTK starts any thread.
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    glib::set_prgname(Some("heronite-epic-login"));
    glib::set_application_name(&initial_title);
    if gtk::init().is_err() {
        eprintln!("could not initialise GTK (no display?)");
        std::process::exit(2);
    }

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(&initial_title);
    window.set_default_size(520, 720);
    window.connect_delete_event(|_, _| {
        // Closed before a code arrived.
        std::process::exit(CLOSED);
    });

    let (tx, rx) = mpsc::channel::<String>();
    let (tx_nav, tx_load, tx_popup) = (tx.clone(), tx.clone(), tx.clone());
    // The popups and their views live as long as the login window.
    let popups: Rc<RefCell<Vec<(gtk::Window, wry::WebView)>>> = Default::default();
    let (popup_parent, popup_list) = (window.clone(), popups.clone());
    let ext_prefix_hit = Rc::new(Cell::new(false));

    // `--store ext` uses a dedicated WebKit WebsiteDataManager rooted at
    // `--profile` (no incognito override, which would ignore the context) so
    // it never shares storage or cookies with built-in stores.
    let mut ext_context = ext.as_ref().map(|e| WebContext::new(Some(e.profile.clone())));
    let mut builder = match ext_context.as_mut() {
        Some(ctx) => WebViewBuilder::new_with_web_context(ctx),
        None => WebViewBuilder::new().with_incognito(true),
    };
    if let Some(agent) = store.user_agent() {
        builder = builder.with_user_agent(agent);
    }
    let ext_nav = ext.clone();
    let win_nav = window.clone();
    let hit_nav = ext_prefix_hit.clone();
    let ext_popup = ext.clone();
    let hit_popup = ext_prefix_hit.clone();
    builder = builder
        // The page that carries the code is not loaded: take the code and stop there.
        .with_navigation_handler(move |url| {
            if let Some(ref ext) = ext_nav {
                win_nav.set_title(&ext_window_title(ext.title.as_deref(), &url));
                if ext.matches_done_prefix(&url) {
                    hit_nav.set(true);
                }
                return true;
            }
            match store.code_from_url(&url) {
                Some(code) => {
                    let _ = tx_nav.send(code);
                    false
                }
                None => true,
            }
        })
        // "Sign in with Google" and the like may open a popup, which
        // WebKitGTK drops unless it is given a view.
        .with_new_window_req_handler(move |_, features| {
            match open_popup(store, ext_popup.clone(), hit_popup.clone(), &popup_parent, features.opener.webview, tx_popup.clone()) {
                Some((popup, view)) => {
                    let webview = view.webview();
                    popup_list.borrow_mut().push((popup, view));
                    wry::NewWindowResponse::Create { webview }
                }
                None => wry::NewWindowResponse::Deny,
            }
        });
    builder = if smoke {
        builder.with_html("<html><body style='font-family:sans-serif;background:#222;color:#eee'><h2>Login helper</h2><p>Smoke test page.</p></body></html>")
    } else {
        builder.with_url(&start_url)
    };
    let ext_load = ext.clone();
    let win_load = window.clone();
    let hit_load = ext_prefix_hit.clone();
    let webview = Rc::new(
        builder
            .with_on_page_load_handler(move |event, url| {
                if !matches!(event, PageLoadEvent::Finished) {
                    return;
                }
                if smoke {
                    println!("SMOKE-READY");
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                    return;
                }
                if let Some(ref ext) = ext_load {
                    win_load.set_title(&ext_window_title(ext.title.as_deref(), &url));
                    if (ext.matches_done_prefix(&url) || hit_load.get()) && ext.done_cookie.is_none() {
                        let _ = tx_load.send(EXT_DONE.to_string());
                    }
                    return;
                }
                if let Some(code) = store.code_from_url(&url) {
                    let _ = tx_load.send(code);
                }
            })
            .build_gtk(&window)
            .expect("creating the web view"),
    );

    // Epic's JSON page of /id/api/redirect shows the code as text, EA's
    // connect/auth shows its token, and `--store ext` polls for `--done-cookie`
    // (or a matched `--done-prefix` that never emitted a finished load).
    let page_check = webview.clone();
    let tx_page = tx.clone();
    let ea_returns = Cell::new(0u32);
    let ea_left_from = RefCell::new(String::new());
    let ext_poll = ext.clone();
    let hit_poll = ext_prefix_hit.clone();
    glib::timeout_add_local(Duration::from_millis(700), move || {
        if smoke || !matches!(store, Store::Epic | Store::Ea | Store::Ext) {
            return glib::ControlFlow::Break;
        }
        if let Some(ref ext) = ext_poll {
            if let Some(ref cookie_name) = ext.done_cookie {
                if let Ok(cookies) = page_check.cookies_for_url(&ext.cookies_url()) {
                    if cookies.iter().any(|c| c.name() == cookie_name && !c.value().is_empty()) {
                        let _ = tx_page.send(EXT_DONE.to_string());
                        return glib::ControlFlow::Break;
                    }
                }
            } else if hit_poll.get() {
                let _ = tx_page.send(EXT_DONE.to_string());
                return glib::ControlFlow::Break;
            }
            return glib::ControlFlow::Continue;
        }
        if store == Store::Ea {
            let Ok(url) = page_check.url() else { return glib::ControlFlow::Continue };
            // Left once while it shows: the window may come back to it
            // later (signed in by then).
            if *ea_left_from.borrow() != url {
                ea_left_from.borrow_mut().clear();
            }
            match ea_page(&url) {
                EaPage::Token => {
                    let tx = tx_page.clone();
                    let _ = page_check.evaluate_script_with_callback(EA_READ_SCRIPT, move |text| {
                        if ea_token_in(&text) {
                            let _ = tx.send(EA_DONE.to_string());
                        }
                    });
                }
                EaPage::Elsewhere if *ea_left_from.borrow() != url && ea_returns.get() < EA_MAX_RETURNS => {
                    ea_returns.set(ea_returns.get() + 1);
                    *ea_left_from.borrow_mut() = url;
                    let _ = page_check.load_url(EA_TOKEN_URL);
                }
                _ => {}
            }
            return glib::ControlFlow::Continue;
        }
        if page_check.url().is_ok_and(|url| url.contains("/id/api/redirect")) {
            let tx = tx_page.clone();
            let _ = page_check.evaluate_script_with_callback("document.body ? document.body.innerText : ''", move |text| {
                if let Some(code) = code_from_page_text(&text) {
                    let _ = tx.send(code);
                }
            });
        }
        glib::ControlFlow::Continue
    });

    // Hand the code over on the main thread and finish.
    let started = std::time::Instant::now();
    let session_view = webview.clone();
    let ext_done = ext.clone();
    glib::timeout_add_local(Duration::from_millis(100), move || {
        if let Ok(code) = rx.try_recv() {
            if let Some(ref ext) = ext_done {
                let cookies = match session_view.cookies_for_url(&ext.cookies_url()) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("could not read cookies for {}: {e}", ext.cookies_for);
                        std::process::exit(1);
                    }
                };
                let captured: Vec<CapturedCookie> = cookies
                    .iter()
                    .map(|c| CapturedCookie {
                        name: c.name().to_string(),
                        value: c.value().to_string(),
                        domain: c.domain().map(str::to_string),
                        path: c.path().map(str::to_string),
                        secure: c.secure(),
                        http_only: c.http_only(),
                    })
                    .collect();
                println!("{}", ext_cookies_json(&captured));
                use std::io::Write;
                let _ = std::io::stdout().flush();
                gtk::main_quit();
                return glib::ControlFlow::Break;
            }
            if store == Store::Ea {
                // EA's token came: the session is the window's cookies.
                let cookies = match session_view.cookies_for_url(EA_COOKIES_URL) {
                    Ok(c) if !c.is_empty() => c,
                    other => {
                        eprintln!("no EA cookies after the sign-in ({:?})", other.err());
                        std::process::exit(1);
                    }
                };
                println!("{}", ea_cookies_json(cookies.iter().map(|c| (c.name(), c.value()))));
                use std::io::Write;
                let _ = std::io::stdout().flush();
                gtk::main_quit();
                return glib::ControlFlow::Break;
            }
            println!("{code}");
            use std::io::Write;
            let _ = std::io::stdout().flush();
            gtk::main_quit();
            return glib::ControlFlow::Break;
        }
        if smoke && started.elapsed() > Duration::from_secs(15) {
            gtk::main_quit();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });

    window.show_all();
    gtk::main();
    drop(popups);
    drop(ext_context);
}

/// Opens the popup a page asked for in a window over the login window, with
/// a view related to the page's (same session, and `window.opener` works).
/// It closes when its page closes itself; a code it navigates to counts too.
#[cfg(target_os = "linux")]
fn open_popup(
    store: Store,
    ext: Option<ExtConfig>,
    ext_prefix_hit: std::rc::Rc<std::cell::Cell<bool>>,
    parent: &gtk::Window,
    opener: webkit2gtk::WebView,
    tx: std::sync::mpsc::Sender<String>,
) -> Option<(gtk::Window, wry::WebView)> {
    use gtk::prelude::*;
    use webkit2gtk::WebViewExt as _;
    use wry::{WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

    let popup = gtk::Window::new(gtk::WindowType::Toplevel);
    popup.set_title(ext.as_ref().and_then(|e| e.title.as_deref()).unwrap_or(store.title()));
    popup.set_transient_for(Some(parent));
    popup.set_default_size(480, 640);
    let mut builder = WebViewBuilder::new().with_related_view(opener);
    if let Some(agent) = store.user_agent() {
        builder = builder.with_user_agent(agent);
    }
    let popup_win = popup.clone();
    let built = builder
        .with_navigation_handler(move |url| {
            if let Some(ref ext) = ext {
                popup_win.set_title(&ext_window_title(ext.title.as_deref(), &url));
                if ext.matches_done_prefix(&url) {
                    ext_prefix_hit.set(true);
                }
                return true;
            }
            match store.code_from_url(&url) {
                Some(code) => {
                    let _ = tx.send(code);
                    false
                }
                None => true,
            }
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .build_gtk(&popup);
    let view = match built {
        Ok(view) => view,
        Err(e) => {
            eprintln!("could not open a popup window: {e}");
            return None;
        }
    };
    let closing = popup.clone();
    view.webview().connect_close(move |_| closing.close());
    popup.show_all();
    Some((popup, view))
}

#[cfg(windows)]
fn main() {
    windows::main()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn main() {
    eprintln!("The login window is only available on Linux and Windows for now; use the browser login.");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// GOG's login never passes Cloudflare's check for a WebKit that says
    /// it is Chrome.
    #[cfg(target_os = "linux")]
    #[test]
    fn gog_keeps_the_web_views_own_user_agent() {
        assert_eq!(Store::Gog.user_agent(), None);
        assert_eq!(Store::Epic.user_agent(), Some(EPIC_USER_AGENT));
        assert_eq!(Store::Amazon.user_agent(), Some(BROWSER_USER_AGENT));
        assert_eq!(Store::Ext.user_agent(), Some(BROWSER_USER_AGENT));
    }

    #[test]
    fn epic_codes_are_found_in_redirects() {
        let epic = Store::Epic;
        assert_eq!(epic.code_from_url("https://localhost/launcher/authorized?code=abc123").as_deref(), Some("abc123"));
        assert_eq!(epic.code_from_url("http://localhost:3000/?state=x&code=zzz").as_deref(), Some("zzz"));
        assert_eq!(epic.code_from_url("https://www.epicgames.com/id/login?code=nope"), None);
        assert_eq!(epic.code_from_url("https://localhost/launcher/authorized"), None);
        assert_eq!(epic.code_from_url("not a url"), None);
    }

    #[test]
    fn gog_and_amazon_codes_are_found_in_their_return_urls() {
        let gog = Store::Gog;
        assert_eq!(gog.code_from_url("https://embed.gog.com/on_login_success?origin=client&code=G0G").as_deref(), Some("G0G"));
        assert_eq!(gog.code_from_url("https://auth.gog.com/auth?code=nope"), None);
        assert_eq!(gog.code_from_url("https://embed.gog.com/on_login_success?origin=client"), None);
        let amazon = Store::Amazon;
        let back =
            "https://www.amazon.com/?openid.assoc_handle=amzn_sonic_games_launcher&openid.oa2.authorization_code=ANxyz&openid.mode=id_res";
        assert_eq!(amazon.code_from_url(back).as_deref(), Some("ANxyz"));
        assert_eq!(amazon.code_from_url("https://www.amazon.com/ap/signin?openid.mode=checkid_setup"), None);
        assert_eq!(amazon.code_from_url("https://evil.example/?openid.oa2.authorization_code=x"), None);
    }

    #[test]
    fn the_xbox_sign_in_hands_back_its_whole_end_address() {
        let xbox = Store::Xbox;
        let end = "https://login.live.com/oauth20_desktop.srf?code=M.C5_BAY.2.abc&state=st";
        assert_eq!(xbox.code_from_url(end).as_deref(), Some(end));
        let denied = "https://login.live.com/oauth20_desktop.srf?error=access_denied&state=st";
        assert_eq!(xbox.code_from_url(denied).as_deref(), Some(denied));
        assert_eq!(xbox.code_from_url("https://login.live.com/oauth20_desktop.srf?lc=1033"), None, "the blank page before");
        assert_eq!(xbox.code_from_url("https://login.live.com/oauth20_authorize.srf?code=x"), None);
        assert_eq!(xbox.code_from_url("https://evil.example/oauth20_desktop.srf?code=x"), None);
    }

    #[test]
    fn arguments_pick_the_store_and_page() {
        let epic = parse_args(&[]).unwrap();
        assert_eq!((epic.store, epic.url.as_str(), epic.ext), (Store::Epic, EPIC_LOGIN_URL, None));
        assert_eq!(parse_args(&args(&["--smoke"])).unwrap().store, Store::Epic);
        let gog = parse_args(&args(&["--store", "gog"])).unwrap();
        assert_eq!((gog.store, gog.url.as_str()), (Store::Gog, GOG_LOGIN_URL));
        assert_eq!(parse_args(&args(&["--store", "amazon", "--url", "https://amazon.com/ap/signin?x"])).unwrap().store, Store::Amazon);
        assert!(parse_args(&args(&["--store", "amazon"])).is_err());
        assert!(parse_args(&args(&["--store", "xbox"])).is_err());
        assert_eq!(
            parse_args(&args(&["--store", "xbox", "--url", "https://login.live.com/oauth20_authorize.srf?x"])).unwrap().store,
            Store::Xbox
        );
        let ea = parse_args(&args(&["--store", "ea"])).unwrap();
        assert_eq!((ea.store, ea.url.as_str()), (Store::Ea, EA_LOGIN_URL));
        assert!(parse_args(&args(&["--store", "steam"])).is_err());
        assert!(parse_args(&args(&["--bogus"])).is_err());
    }

    #[test]
    fn ext_mode_parses_valid_arguments_and_formats_title_with_real_url() {
        let cfg = parse_args(&args(&[
            "--store",
            "ext",
            "--url",
            "https://auth.example.com/login?next=%2Fhome",
            "--done-prefix",
            "https://example.com/library",
            "--done-cookie",
            "session_id",
            "--cookies-for",
            ".Example.COM",
            "--profile",
            "/tmp/heronite-ext-profile",
            "--title",
            "Example Store — Sign in",
        ]))
        .unwrap();

        assert_eq!(cfg.store, Store::Ext);
        assert_eq!(cfg.url, "https://auth.example.com/login?next=%2Fhome");
        let ext = cfg.ext.as_ref().unwrap();
        assert_eq!(ext.done_prefix.as_deref(), Some("https://example.com/library"));
        assert_eq!(ext.done_cookie.as_deref(), Some("session_id"));
        assert_eq!(ext.cookies_for, "example.com");
        assert_eq!(ext.cookies_url(), "https://example.com/");
        assert_eq!(ext.profile, PathBuf::from("/tmp/heronite-ext-profile"));
        assert_eq!(ext.title.as_deref(), Some("Example Store — Sign in"));
        assert!(ext.matches_done_prefix("https://example.com/library/games"));
        assert!(!ext.matches_done_prefix("https://example.com/login"));
        // Initial title strips sensitive query params while displaying real host + path.
        assert_eq!(cfg.initial_title(), "Example Store — Sign in — https://auth.example.com/login");
    }

    #[test]
    fn ext_mode_rejects_insecure_urls_and_missing_required_flags() {
        // Missing --url, --cookies-for, or --profile.
        assert!(parse_args(&args(&["--store", "ext"])).is_err());
        assert!(parse_args(&args(&["--store", "ext", "--url", "https://example.com/login", "--profile", "/tmp/p"])).is_err());
        assert!(parse_args(&args(&["--store", "ext", "--url", "https://example.com/login", "--cookies-for", "example.com"])).is_err());

        // Non-https start URL or done-prefix must be rejected.
        assert!(parse_args(&args(&[
            "--store",
            "ext",
            "--url",
            "http://example.com/login",
            "--cookies-for",
            "example.com",
            "--profile",
            "/tmp/p",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--store",
            "ext",
            "--url",
            "javascript:alert(1)",
            "--cookies-for",
            "example.com",
            "--profile",
            "/tmp/p",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--store",
            "ext",
            "--url",
            "https://example.com/login",
            "--done-prefix",
            "http://example.com/done",
            "--cookies-for",
            "example.com",
            "--profile",
            "/tmp/p",
        ]))
        .is_err());

        // Invalid domain, cookie name, or empty profile.
        assert!(parse_args(&args(&[
            "--store",
            "ext",
            "--url",
            "https://example.com/login",
            "--cookies-for",
            "https://example.com/path",
            "--profile",
            "/tmp/p",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--store",
            "ext",
            "--url",
            "https://example.com/login",
            "--cookies-for",
            "example.com",
            "--profile",
            "",
        ]))
        .is_err());
        assert!(parse_args(&args(&[
            "--store",
            "ext",
            "--url",
            "https://example.com/login",
            "--done-cookie",
            "bad=cookie",
            "--cookies-for",
            "example.com",
            "--profile",
            "/tmp/p",
        ]))
        .is_err());

        // Ext-only flags rejected on built-in stores.
        assert!(parse_args(&args(&["--store", "ea", "--profile", "/tmp/p"])).is_err());
    }

    #[test]
    fn ext_cookies_json_serializes_captured_cookies() {
        let json = ext_cookies_json(&[CapturedCookie {
            name: "sid".into(),
            value: "tok123".into(),
            domain: Some("example.com".into()),
            path: Some("/".into()),
            secure: Some(true),
            http_only: Some(true),
        }]);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["cookies"][0]["name"], "sid");
        assert_eq!(parsed["cookies"][0]["value"], "tok123");
        assert_eq!(parsed["cookies"][0]["domain"], "example.com");
        assert_eq!(parsed["cookies"][0]["secure"], true);
        assert_eq!(parsed["cookies"][0]["http_only"], true);
    }

    #[test]
    fn codes_are_found_in_the_json_page() {
        let page = r#"{"redirectUrl":"https://localhost/launcher/authorized?code=fromurl","sid":null,"authorizationCode":"thecode"}"#;
        assert_eq!(code_from_page_text(page).as_deref(), Some("thecode"));
        // `eval` hands text back JSON-encoded.
        let encoded = serde_json::to_string(page).unwrap();
        assert_eq!(code_from_page_text(&encoded).as_deref(), Some("thecode"));
        let no_code = r#"{"redirectUrl":"https://localhost/launcher/authorized?code=fromurl","authorizationCode":null}"#;
        assert_eq!(code_from_page_text(no_code).as_deref(), Some("fromurl"));
        assert_eq!(code_from_page_text("\"<html>\""), None);
    }

    #[test]
    fn the_ea_sign_in_ends_on_the_token_of_its_own_address() {
        assert_eq!(ea_page(EA_TOKEN_URL), EaPage::Token);
        assert_eq!(ea_page("https://accounts.ea.com/connect/auth?fid=abc"), EaPage::Token);
        assert_eq!(ea_page("https://signin.ea.com/p/juno/login?fid=abc"), EaPage::Other);
        // EA's site signs the user in (#417): its sign-in pages are left alone.
        assert_eq!(ea_page(EA_LOGIN_URL), EaPage::Other);
        assert_eq!(ea_page("https://www.ea.com/login_check?code=abc&state=x"), EaPage::Other);
        assert_eq!(ea_page("https://www.ea.com/pt-br/login"), EaPage::Other);
        assert_eq!(ea_page("https://ea.com/login_check?code=abc"), EaPage::Other);
        let site_client = "https://accounts.ea.com/connect/auth?client_id=EADOTCOM-WEB-SERVER&response_type=code";
        assert_eq!(ea_page(site_client), EaPage::Other, "the site's own client");
        assert_eq!(ea_page("https://www.ea.com/news/login-rewards"), EaPage::Elsewhere);
        assert_eq!(ea_page("https://www.ea.com/"), EaPage::Elsewhere, "where EA's sign-in ends");
        assert_eq!(ea_page("https://accounts.ea.com/connect/logout"), EaPage::Other);
        assert_eq!(ea_page("https://www.ea.com/pt-br"), EaPage::Elsewhere);
        assert_eq!(ea_page("https://myaccount.ea.com/cp-ui/aboutme/index"), EaPage::Elsewhere);
        assert_eq!(ea_page("https://evilea.com/connect/auth"), EaPage::Other);
        assert_eq!(ea_page("http://accounts.ea.com/connect/auth"), EaPage::Other);
        assert_eq!(ea_page("https://accounts.google.com/o/oauth2"), EaPage::Other);

        let token = r#"{"access_token":"QVQx","token_type":"Bearer","expires_in":"3599"}"#;
        assert!(ea_token_in(token));
        assert!(ea_token_in(&serde_json::to_string(token).unwrap()), "as eval hands it back");
        assert!(ea_token_in(&format!("Pretty-print\n{token}\n")), "inside a JSON viewer's text");
        assert!(!ea_token_in(r#"{"error_code":"login_required","error":"login_required"}"#));
        assert!(!ea_token_in(r#"{"access_token":""}"#));
        assert!(!ea_token_in("<html>Sign in</html>"));
        assert!(EA_TOKEN_URL.contains("client_id=ORIGIN_JS_SDK") && EA_TOKEN_URL.ends_with("&prompt=none"), "no sign-in page of its own");
        assert!(EA_READ_SCRIPT.contains(&format!("location.replace('{EA_LOGIN_URL}')")), "signed out: back to EA's sign-in");

        assert_eq!(Store::Ea.code_from_url("nucleus:rest#access_token=QVQx&expires_in=3599").as_deref(), Some(EA_DONE));
        let error = Store::Ea.code_from_url("nucleus:rest#error=login_required");
        assert_eq!(error.as_deref(), Some(EA_DONE), "ends the window: the app tells a signed-out session");
        assert_eq!(Store::Ea.code_from_url("https://www.ea.com/?code=x"), None);
        assert_eq!(
            ea_cookies_json([("sid", "S1"), ("remid", "R\"1")]),
            r#"{"cookies":[{"name":"sid","value":"S1"},{"name":"remid","value":"R\"1"}]}"#
        );
    }
}
