//! Store login window.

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

/// Exit status when the user closes the window before a code arrived (GTK itself exits with 1 when it loses the display).
const CLOSED: i32 = 4;

const EPIC_LOGIN_URL: &str = "https://www.epicgames.com/id/login?responseType=code";
const EPIC_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) EpicGamesLauncher";
/// EA's account page, which sends a window that is not signed in to EA's sign-in.
macro_rules! ea_login_url {
    () => {
        "https://myaccount.ea.com/"
    };
}
const EA_LOGIN_URL: &str = ea_login_url!();
const EA_TOKEN_URL: &str =
    "https://accounts.ea.com/connect/auth?client_id=ORIGIN_JS_SDK&response_type=token&redirect_uri=nucleus:rest&prompt=none";
/// The address whose cookies are the session (the app sends them there).
const EA_COOKIES_URL: &str = "https://accounts.ea.com/connect/auth";
/// What the EA sign-in hands over in place of a code: the cookies follow.
const EA_DONE: &str = "ea-signed-in";
/// What the generic extension sign-in hands over in place of a code: cookies follow.
const EXT_DONE: &str = "ext-signed-in";
const EA_MAX_RETURNS: u32 = 5;
const GOG_LOGIN_URL: &str = "https://auth.gog.com/auth?client_id=46899977096215655&redirect_uri=https%3A%2F%2Fembed.gog.com%2Fon_login_success%3Forigin%3Dclient&response_type=code&layout=galaxy";
/// A desktop browser: the Amazon pages refuse unknown web views.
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
    /// Another page of EA's site (not its sign-in): the window goes to [`EA_TOKEN_URL`], which answers at once for a signed-in session.
    Elsewhere,
    /// EA's sign-in, or a page of another site.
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
        _ => EaPage::Elsewhere,
    }
}

/// Reads the text of `connect/auth` (in a `<pre>` of its own when a JSON viewer formats it), for [`ea_token_in`].
const EA_READ_SCRIPT: &str = concat!(
    "(function(){var p=document.querySelector('pre');",
    "var t=p?p.innerText:(document.body?document.body.innerText:'');",
    "try{var d=JSON.parse(t.slice(t.indexOf('{'),t.lastIndexOf('}')+1));",
    "if((d.error==='login_required'||d.error_code==='login_required')&&!d.access_token&&!window.__heroniteBack)",
    "{window.__heroniteBack=1;location.replace('",
    ea_login_url!(),
    "');}}catch(e){}",
    "return t;})()"
);

/// The text of `connect/auth` holds a token (JSON with `access_token`; `eval` hands it back JSON-encoded, and a JSON viewer may add text).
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
    use webkit2gtk::WebViewExt as _;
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
                // Not while it loads: the account page the window starts on
                // is only a redirect to the sign-in until the user is in.
                EaPage::Elsewhere
                    if *ea_left_from.borrow() != url && ea_returns.get() < EA_MAX_RETURNS && !page_check.webview().is_loading() =>
                {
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
    fn the_ea_sign_in_is_left_alone_and_the_page_it_ends_on_asks_for_the_token() {
        assert_eq!(ea_page("https://signin.ea.com/p/juno/login?fid=abc"), EaPage::Other);
        let account_client = "https://accounts.ea.com/connect/auth?client_id=AM_SERVER_WEB_APP&response_type=code";
        assert_eq!(ea_page(account_client), EaPage::Other, "the account page's own client");
        assert_eq!(ea_page(EA_LOGIN_URL), EaPage::Elsewhere);
        assert_eq!(ea_page("https://myaccount.ea.com/am/ui/account-information"), EaPage::Elsewhere, "where the sign-in ends");
        assert_eq!(ea_page(EA_TOKEN_URL), EaPage::Token);
        assert!(EA_READ_SCRIPT.contains(&format!("location.replace('{EA_LOGIN_URL}')")), "back to the sign-in");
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
    fn ext_mode_rejects_insecure_urls_and_missing_required_flags() {
        assert!(parse_args(&args(&["--store", "ext"])).is_err());
        assert!(parse_args(&args(&["--store", "ext", "--url", "https://example.com/login", "--profile", "/tmp/p"])).is_err());
        assert!(parse_args(&args(&["--store", "ext", "--url", "https://example.com/login", "--cookies-for", "example.com"])).is_err());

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

        assert!(parse_args(&args(&["--store", "ea", "--profile", "/tmp/p"])).is_err());
    }
}
