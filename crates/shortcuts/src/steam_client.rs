use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use heronite_data::steam_roots::{self, SteamKind};
use heronite_i18n::tr;
use serde_json::{json, Value};

/// Created in the Steam folder so the next Steam start exposes the interface.
pub const FLAG_FILE: &str = ".cef-enable-remote-debugging";
/// Where older Steam clients serve the debugger.
pub const DEFAULT_ADDR: &str = "127.0.0.1:8080";

/// Address of the running Steam's debugger, and what told it (for the log):
/// the `steamwebhelper` processes ([`debugger_port`]) when they are seen;
/// inside Heronite's Flatpak sandbox (where host processes are hidden), the
/// newest `DevToolsActivePort` in the Steam folders `installs` and the usual
/// ones under `home`; else [`DEFAULT_ADDR`].
pub fn debugger_addr_for(installs: &[PathBuf], home: &Path) -> (String, String) {
    let helpers = running_webhelpers();
    let pids: Vec<u32> = helpers.iter().map(|h| h.pid).collect();
    let listening = if pids.is_empty() { Vec::new() } else { heronite_platform::net::listen_addrs_of(&pids) };
    debugger_addr_from(&helpers, &listening, installs, home, heronite_platform::flatpak::active())
}

fn debugger_addr_from(
    helpers: &[Helper],
    listening: &[SocketAddr],
    installs: &[PathBuf],
    home: &Path,
    allow_disk_fallback: bool,
) -> (String, String) {
    let addr = |port: u16| format!("127.0.0.1:{port}");
    let fallback = || (DEFAULT_ADDR.to_string(), format!("default {DEFAULT_ADDR}"));
    if helpers.is_empty() {
        if !allow_disk_fallback {
            return fallback();
        }
        // A file can be left by an earlier start: the newest is the likeliest
        // of the client that runs now.
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = steam_roots::htmlcache_port_files(installs, home)
            .into_iter()
            .filter_map(|file| Some((std::fs::metadata(&file).ok()?.modified().ok()?, file)))
            .collect();
        files.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
        let found = files.into_iter().find_map(|(_, file)| Some((read_active_port(&file)?, file)));
        return found.map(|(port, file)| (addr(port), format!("DevToolsActivePort {}", file.display()))).unwrap_or_else(fallback);
    }
    let asked = port_of(helpers);
    let file = helpers.iter().find_map(|h| active_port_file(h, home));
    let active = file.as_deref().and_then(read_active_port);
    let Some(port) = debugger_port(asked, active, listening) else { return fallback() };
    let reason = match file {
        _ if asked == Some(port) => format!("webhelper port {port}"),
        Some(file) if active == Some(port) => format!("DevToolsActivePort {}", file.display()),
        _ => "webhelper listening socket".to_string(),
    };
    // If both families listen, retain the previous IPv4 preference. When
    // only IPv6 listens, SocketAddr formats the bracketed address for us.
    let endpoint = listening.iter().filter(|a| a.port() == port).min_by_key(|a| (a.is_ipv6(), **a));
    (endpoint.map(SocketAddr::to_string).unwrap_or_else(|| addr(port)), reason)
}

fn debugger_port(asked: Option<u16>, active: Option<u16>, listening: &[SocketAddr]) -> Option<u16> {
    let heard = |p: &u16| listening.iter().any(|addr| addr.port() == *p);
    asked.filter(heard).or(active.filter(heard)).or(asked).or_else(|| listening.iter().map(SocketAddr::port).min()).or(active)
}

fn first_existing(paths: Vec<PathBuf>) -> Option<PathBuf> {
    paths.iter().find(|p| p.exists()).or(paths.first()).cloned()
}

fn active_port_file(helper: &Helper, home: &Path) -> Option<PathBuf> {
    let dir = helper
        .args
        .iter()
        .find_map(|a| a.strip_prefix("--user-data-dir=").or_else(|| a.strip_prefix("-cachedir=")))
        .map(|d| d.trim_matches('"'))
        .filter(|d| !d.is_empty())?;
    let dirs = steam_roots::translate_sandbox_paths(Path::new(dir), helper.kind(), home);
    first_existing(dirs.into_iter().map(|d| d.join("DevToolsActivePort")).collect())
}

fn read_active_port(file: &Path) -> Option<u16> {
    std::fs::read_to_string(file).ok()?.lines().next()?.trim().parse().ok().filter(|p| *p != 0)
}

/// A program other than Steam that holds the debugger's port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortOwner {
    pub port: u16,
    /// `None`: the process is not visible from here (another user's, or
    /// outside this sandbox); only its answer told it is not Steam.
    pub pid: Option<u32>,
    /// Its program (`qbittorrent.exe`), when known.
    pub name: Option<String>,
}

/// What answered on the debugger's address is not a Chromium debugger, so
/// not Steam (a Chromium one has `/json/version`).
#[derive(Debug, Clone)]
pub struct NotSteam {
    /// Its `Server` header, when it sent one.
    pub server: Option<String>,
}

impl std::fmt::Display for NotSteam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.server {
            Some(server) => write!(f, "another program answers there, not Steam (server: {server})"),
            None => write!(f, "another program answers there, not Steam"),
        }
    }
}

impl std::error::Error for NotSteam {}

/// Whether `err` (from [`SteamClient::probe`] or [`SteamClient::eval`])
/// says another program answers on the debugger's address.
pub fn is_not_steam(err: &anyhow::Error) -> bool {
    err.downcast_ref::<NotSteam>().is_some()
}

/// The program holding the port of `addr` (`127.0.0.1:8080`), when it is
/// the port the `steamwebhelper` asked for and another program has it.
/// `not_steam`: what answered there is known not to be Steam
/// ([`is_not_steam`]), so an owner this user cannot see is another program
/// too.
pub fn port_taken(addr: &str, helper: &Webhelper, not_steam: bool) -> Option<PortOwner> {
    use heronite_platform::net::port_use;
    let port = addr.rsplit_once(':')?.1.parse().ok()?;
    // Another port (a fallback while Chromium's own is not known yet) is
    // not one Steam waits for.
    if helper.asked_port != Some(port) {
        return None;
    }
    taken_from(port, port_use(port, &helper.pids), helper, not_steam)
}

fn taken_from(port: u16, used: heronite_platform::net::PortUse, helper: &Webhelper, not_steam: bool) -> Option<PortOwner> {
    use heronite_platform::net::PortUse;
    match used {
        PortUse::Owned { pid, .. } if helper.pids.contains(&pid) => None,
        PortUse::Owned { name: Some(name), .. } if name.to_ascii_lowercase().starts_with("steamwebhelper") => None,
        PortUse::Owned { pid, name } => Some(PortOwner { port, pid: Some(pid), name }),
        // Something answered that is not Steam, though the table does not
        // show it (another user's process, outside this sandbox).
        PortUse::Unknown | PortUse::Free if not_steam => Some(PortOwner { port, pid: None, name: None }),
        PortUse::Unknown | PortUse::Free => None,
    }
}

const SHARED_CONTEXT_TITLES: [&str; 2] = ["SharedJSContext", "Steam Shared Context presented by Valve\u{2122}"];

fn shared_context_path(targets: &Value) -> Result<String> {
    let list = targets.as_array().ok_or_else(|| anyhow!("the target list is not a list"))?;
    let title = |t: &Value| t.get("title").and_then(Value::as_str).unwrap_or_default().to_string();
    let url = SHARED_CONTEXT_TITLES
        .iter()
        .find_map(|want| list.iter().find(|t| title(t) == *want))
        .and_then(|t| t.get("webSocketDebuggerUrl"))
        .and_then(Value::as_str);
    let Some(url) = url else {
        let mut titles: Vec<String> = list.iter().map(|t| format!("{:?}", title(t))).collect();
        titles.truncate(12);
        bail!("Steam has no SharedJSContext target (targets: {})", if titles.is_empty() { "none".into() } else { titles.join(", ") });
    };
    let rest = url.strip_prefix("ws://").ok_or_else(|| anyhow!("unexpected debugger url {url}"))?;
    Ok(rest.find('/').map(|i| rest[i..].to_string()).unwrap_or_else(|| "/".into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Helper {
    pid: u32,
    args: Vec<String>,
    cgroup: String,
}

impl Helper {
    fn kind(&self) -> SteamKind {
        steam_roots::kind_of_cgroup(&self.cgroup)
    }
}

fn running_webhelpers() -> Vec<Helper> {
    #[cfg(windows)]
    {
        use heronite_platform::process::{command_line, snapshot};
        snapshot()
            .into_iter()
            .filter(|p| p.name.to_ascii_lowercase().starts_with("steamwebhelper"))
            .filter_map(|p| Some(Helper { pid: p.pid, args: command_line(p.pid)?, cgroup: String::new() }))
            .collect()
    }
    #[cfg(not(windows))]
    {
        webhelpers_in(Path::new("/proc")).collect()
    }
}

/// The running `steamwebhelper` (Steam's interface process), as its command
/// line tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Webhelper {
    /// Started with the debugging interface (`--remote-debugging-port`):
    /// Steam read [`FLAG_FILE`] when it started, so the client answers once
    /// it finishes starting (and the user signs in, if asked).
    pub debugging: bool,
    /// The Steam folder it runs from (`-steampath=<folder>/ubuntu12_32/steam`),
    /// as the host sees it.
    pub steam_root: Option<PathBuf>,
    /// The port it was asked to open (`Some(0)`: Chromium picks one).
    pub asked_port: Option<u16>,
    /// Its processes (the main one, renderers, GPU...).
    pub pids: Vec<u32>,
}

/// The `steamwebhelper` of the running Steam, if it started already.
pub fn webhelper() -> Option<Webhelper> {
    webhelper_of(running_webhelpers(), &heronite_platform::dirs::home().unwrap_or_default())
}

#[cfg(any(test, not(windows)))]
fn webhelpers_in(proc: &Path) -> impl Iterator<Item = Helper> {
    std::fs::read_dir(proc).into_iter().flatten().flatten().filter_map(|entry| {
        let pid = entry.file_name().to_str()?.parse().ok()?;
        let cmdline = std::fs::read(entry.path().join("cmdline")).ok()?;
        let args: Vec<String> = cmdline.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        if !args.first()?.rsplit('/').next()?.starts_with("steamwebhelper") {
            return None;
        }
        let cgroup = std::fs::read_to_string(entry.path().join("cgroup")).unwrap_or_default();
        Some(Helper { pid, args, cgroup })
    })
}

fn webhelper_of(all: Vec<Helper>, home: &Path) -> Option<Webhelper> {
    // Its renderer and GPU children share the name; the main process is the
    // one with `-steampath`, but any of them tells whether debugging is on.
    if all.is_empty() {
        return None;
    }
    let args = || all.iter().flat_map(|h| &h.args);
    let asked_port = args().find_map(|a| a.strip_prefix("--remote-debugging-port=")?.parse().ok());
    let debugging = args().any(|a| a.starts_with("--remote-debugging-port="));
    let steam_root = all.iter().find_map(|h| {
        let root = h.args.iter().find_map(|a| steam_root_of(Path::new(a.strip_prefix("-steampath=")?)))?;
        first_existing(steam_roots::translate_sandbox_paths(&root, h.kind(), home))
    });
    Some(Webhelper { debugging, steam_root, asked_port, pids: all.iter().map(|h| h.pid).collect() })
}

fn steam_root_of(bin: &Path) -> Option<PathBuf> {
    let exe = bin.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let dir = bin.parent()?;
    Some(if exe { dir } else { dir.parent()? }.to_path_buf())
}

#[cfg(test)]
fn asked_port_in(proc: &Path) -> Option<u16> {
    port_of(&webhelpers_in(proc).collect::<Vec<_>>())
}

fn port_of(all: &[Helper]) -> Option<u16> {
    all.iter().find_map(|h| {
        h.args.iter().find_map(|a| a.strip_prefix("--remote-debugging-port=").and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0))
    })
}

const HTTP_TIMEOUT: Duration = Duration::from_secs(3);
const EVAL_TIMEOUT: Duration = Duration::from_secs(10);

/// `SteamClient.Apps.SetCustomArtworkForApp` asset types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Artwork {
    Grid = 0,
    Hero = 1,
    Logo = 2,
    WideGrid = 3,
}

/// A non-Steam shortcut as the running client reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientShortcut {
    pub appid: u32,
    pub app_name: String,
    pub exe: String,
    pub launch_options: String,
}

/// What [`SteamClient::add_shortcut`] creates. `exe` and `start_dir` keep the
/// quotes Steam stores (`"/path/heronite-rs"`).
#[derive(Debug, Clone)]
pub struct NewShortcut<'a> {
    pub name: &'a str,
    pub exe: &'a str,
    pub start_dir: &'a str,
    pub launch_options: &'a str,
    pub icon: Option<&'a str>,
}

/// The debugger of one Steam client.
#[derive(Debug, Clone)]
pub struct SteamClient {
    addr: String,
}

impl SteamClient {
    /// `addr` is `host:port`; the WebSocket always goes to the same address,
    /// whatever host the target list names.
    pub fn new(addr: impl Into<String>) -> Self {
        Self { addr: addr.into() }
    }

    /// `host:port`.
    pub fn addr(&self) -> &str {
        &self.addr
    }

    fn socket_path(&self) -> Result<String> {
        self.targets().and_then(|targets| shared_context_path(&targets)).with_context(|| self.addr.clone())
    }

    fn targets(&self) -> Result<Value> {
        let reply = http_request(&self.addr, "/json")?;
        if reply.status == 200 {
            if let Some(list) = serde_json::from_str::<Value>(&reply.body).ok().filter(Value::is_array) {
                return Ok(list);
            }
        }
        let what = if reply.status == 200 { "GET /json: not a target list".to_string() } else { format!("GET /json: {}", reply.line) };
        if self.is_debugger() {
            bail!("{what}");
        }
        Err(anyhow::Error::new(NotSteam { server: reply.server }).context(what))
    }

    fn is_debugger(&self) -> bool {
        http_request(&self.addr, "/json/version")
            .ok()
            .filter(|r| r.status == 200)
            .and_then(|r| serde_json::from_str::<Value>(&r.body).ok())
            .is_some_and(|v| v.get("Browser").is_some() || v.get("webSocketDebuggerUrl").is_some())
    }

    /// Why the client does not answer, or `Ok` when it does.
    pub fn probe(&self) -> Result<()> {
        self.socket_path().map(|_| ())
    }

    /// `isSteamClientApiAvailable`.
    pub fn is_available(&self) -> bool {
        match self.probe() {
            Ok(()) => true,
            Err(e) => {
                log::debug!("The Steam client debugging interface is not reachable: {e:#}");
                false
            }
        }
    }

    /// `evalInSteamClient`: `Runtime.evaluate` awaiting the promise and
    /// returning the value.
    pub fn eval(&self, expression: &str) -> Result<Value> {
        let path = self.socket_path().context(tr!("The Steam client debugging interface is not available"))?;
        let mut ws = WebSocket::connect(&self.addr, &path, EVAL_TIMEOUT).context(tr!("Connection to the Steam client failed"))?;
        let request = json!({
            "id": 1,
            "method": "Runtime.evaluate",
            "params": { "expression": expression, "awaitPromise": true, "returnByValue": true },
        });
        ws.send_text(&request.to_string())?;
        loop {
            let text =
                ws.read_message().map_err(|e| if is_timeout(&e) { anyhow!(tr!("Timed out waiting for the Steam client")) } else { e })?;
            let response: Value = serde_json::from_str(&text).context("the Steam client sent invalid JSON")?;
            if response.get("id").and_then(Value::as_i64) != Some(1) {
                continue;
            }
            ws.close();
            if let Some(err) = response.get("error") {
                bail!("{}", err.get("message").and_then(Value::as_str).unwrap_or("SteamClient call failed"));
            }
            let result = response.get("result").cloned().unwrap_or(Value::Null);
            if let Some(ex) = result.get("exceptionDetails") {
                let description = ex
                    .pointer("/exception/description")
                    .and_then(Value::as_str)
                    .or_else(|| ex.get("text").and_then(Value::as_str))
                    .unwrap_or("SteamClient call failed");
                bail!("{description}");
            }
            return Ok(result.pointer("/result/value").cloned().unwrap_or(Value::Null));
        }
    }

    /// `getSteamClientShortcuts`.
    pub fn shortcuts(&self) -> Result<Vec<ClientShortcut>> {
        let value = self.eval(
            r#"(async () => {
      const apps = appStore.allApps.filter((app) => app.BIsShortcut())
      const shortcuts = []
      for (const app of apps) {
        let details = appDetailsStore.GetAppDetails(app.appid)
        if (!details) {
          appDetailsStore.RequestAppDetails(app.appid)
          for (let i = 0; i < 10 && !details; i++) {
            await new Promise((resolve) => setTimeout(resolve, 100))
            details = appDetailsStore.GetAppDetails(app.appid)
          }
        }
        shortcuts.push({
          appid: app.appid,
          appName: details?.strDisplayName ?? app.display_name ?? '',
          exe: details?.strShortcutExe ?? '',
          launchOptions: details?.strShortcutLaunchOptions ?? ''
        })
      }
      return shortcuts
    })()"#,
        )?;
        let list = value.as_array().ok_or_else(|| anyhow!(tr!("Could not get the shortcut list from the Steam client")))?;
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        Ok(list
            .iter()
            .filter_map(|s| {
                Some(ClientShortcut {
                    appid: appid_of(s.get("appid")?)?,
                    app_name: text(s, "appName"),
                    exe: text(s, "exe"),
                    launch_options: text(s, "launchOptions"),
                })
            })
            .collect())
    }

    /// `addShortcutViaSteamClient`: the app id Steam gave the shortcut.
    pub fn add_shortcut(&self, s: &NewShortcut) -> Result<u32> {
        let js = |v: &str| Value::String(v.to_string()).to_string();
        let (name, exe, start_dir, options) = (js(s.name), js(s.exe), js(s.start_dir), js(s.launch_options));
        let icon = s.icon.map(|i| format!("SteamClient.Apps.SetShortcutIcon(appId, {})", js(i))).unwrap_or_default();
        let value = self.eval(&format!(
            r#"(async () => {{
      const appId = await SteamClient.Apps.AddShortcut({name}, {exe}, '', '')
      if (typeof appId !== 'number' || appId <= 0) {{
        throw new Error('AddShortcut did not return an app id')
      }}
      SteamClient.Apps.SetShortcutName(appId, {name})
      SteamClient.Apps.SetShortcutExe(appId, {exe})
      SteamClient.Apps.SetShortcutStartDir(appId, {start_dir})
      SteamClient.Apps.SetShortcutLaunchOptions(appId, {options})
      {icon}
      return appId
    }})()"#
        ))?;
        appid_of(&value).ok_or_else(|| anyhow!("AddShortcut did not return an app id"))
    }

    /// `removeShortcutViaSteamClient`.
    pub fn remove_shortcut(&self, appid: u32) -> Result<()> {
        self.eval(&format!("(async () => {{ SteamClient.Apps.RemoveShortcut({appid}); return true }})()"))?;
        Ok(())
    }

    /// `setShortcutArtworkViaSteamClient` with the image bytes (`ext` without
    /// the dot).
    pub fn set_artwork(&self, appid: u32, data: &[u8], ext: &str, kind: Artwork) -> Result<()> {
        let data = Value::String(base64(data)).to_string();
        let ext = Value::String(ext.to_string()).to_string();
        self.eval(&format!(
            "(async () => {{ await SteamClient.Apps.SetCustomArtworkForApp({appid}, {data}, {ext}, {}); return true }})()",
            kind as u8
        ))?;
        Ok(())
    }

    /// [`set_artwork`](Self::set_artwork) from a file; the extension comes from
    /// the content (Heroic's transparent logo is a PNG named `.jpg`).
    pub fn set_artwork_file(&self, appid: u32, file: &Path, kind: Artwork) -> Result<()> {
        let data = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
        let ext = if data.starts_with(b"\x89PNG") { "png" } else { "jpg" };
        self.set_artwork(appid, &data, ext, kind)
    }
}

fn appid_of(v: &Value) -> Option<u32> {
    let n = v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))?;
    (n != 0).then_some(n as u32)
}

fn is_timeout(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

fn connect(addr: &str, timeout: Duration) -> Result<TcpStream> {
    let sock = addr.to_socket_addrs()?.next().ok_or_else(|| anyhow!("bad address {addr}"))?;
    let stream = TcpStream::connect_timeout(&sock, timeout.min(HTTP_TIMEOUT))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

struct Head {
    status: String,
    length: Option<usize>,
    server: Option<String>,
}

fn read_head(reader: &mut impl BufRead) -> Result<Head> {
    let mut status = String::new();
    reader.read_line(&mut status)?;
    let (mut length, mut server) = (None, None);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().ok();
            } else if k.trim().eq_ignore_ascii_case("server") {
                server = Some(v.trim().chars().take(80).collect()).filter(|s: &String| !s.is_empty());
            }
        }
    }
    Ok(Head { status: status.trim().to_string(), length, server })
}

struct Reply {
    status: u16,
    line: String,
    server: Option<String>,
    body: String,
}

const MAX_BODY: usize = 4 << 20;

fn http_request(addr: &str, path: &str) -> Result<Reply> {
    let mut stream = connect(addr, HTTP_TIMEOUT)?;
    // Current clients drop HTTP/1.0 requests without an answer.
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?;
    let mut reader = BufReader::new(stream);
    let head = read_head(&mut reader)?;
    let status = head.status.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut body = Vec::new();
    match head.length {
        Some(n) if n <= MAX_BODY => {
            body.resize(n, 0);
            reader.read_exact(&mut body)?;
        }
        _ => {
            (&mut reader).take(MAX_BODY as u64).read_to_end(&mut body)?;
        }
    }
    Ok(Reply { status, line: head.status, server: head.server, body: String::from_utf8_lossy(&body).into_owned() })
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    let state = std::collections::hash_map::RandomState::new();
    for (i, chunk) in out.chunks_mut(8).enumerate() {
        let mut h = state.build_hasher();
        h.write_usize(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        let bytes = h.finish().to_le_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
    out
}

/// Standard base64 with padding.
pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

struct WebSocket {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl WebSocket {
    fn connect(addr: &str, path: &str, timeout: Duration) -> Result<Self> {
        let mut writer = connect(addr, timeout)?;
        let key = base64(&random_bytes::<16>());
        write!(
            writer,
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut reader = BufReader::new(writer.try_clone()?);
        let status = read_head(&mut reader)?.status;
        if status.split_whitespace().nth(1) != Some("101") {
            bail!("WebSocket handshake refused: {status}");
        }
        Ok(Self { reader, writer })
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<()> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | opcode);
        match payload.len() {
            n if n < 126 => frame.push(0x80 | n as u8),
            n if n <= u16::MAX as usize => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        let mask = random_bytes::<4>();
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.writer.write_all(&frame)?;
        Ok(())
    }

    fn send_text(&mut self, text: &str) -> Result<()> {
        self.send_frame(0x1, text.as_bytes())
    }

    fn read_message(&mut self) -> Result<String> {
        let mut message = Vec::new();
        loop {
            let mut head = [0u8; 2];
            self.reader.read_exact(&mut head)?;
            let (fin, opcode, masked) = (head[0] & 0x80 != 0, head[0] & 0x0f, head[1] & 0x80 != 0);
            let len = match head[1] & 0x7f {
                126 => {
                    let mut b = [0u8; 2];
                    self.reader.read_exact(&mut b)?;
                    u16::from_be_bytes(b) as u64
                }
                127 => {
                    let mut b = [0u8; 8];
                    self.reader.read_exact(&mut b)?;
                    u64::from_be_bytes(b)
                }
                n => n as u64,
            };
            if len > 256 * 1024 * 1024 {
                bail!("WebSocket frame too large ({len} bytes)");
            }
            let mut mask = [0u8; 4];
            if masked {
                self.reader.read_exact(&mut mask)?;
            }
            let mut payload = vec![0u8; len as usize];
            self.reader.read_exact(&mut payload)?;
            if masked {
                payload.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
            }
            match opcode {
                0x8 => bail!(tr!("The Steam client closed the connection")),
                0x9 => self.send_frame(0xA, &payload)?,
                0xA => {}
                _ => {
                    message.extend_from_slice(&payload);
                    if fin {
                        return Ok(String::from_utf8_lossy(&message).into_owned());
                    }
                }
            }
        }
    }

    fn close(&mut self) {
        let _ = self.send_frame(0x8, &[]);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod testing {

    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    pub type Reply = Box<dyn Fn(&str) -> Value + Send + Sync>;

    pub struct FakeSteam {
        pub addr: String,
        pub expressions: Arc<Mutex<Vec<String>>>,
    }

    fn server_frame(payload: &[u8]) -> Vec<u8> {
        let mut f = vec![0x81];
        match payload.len() {
            n if n < 126 => f.push(n as u8),
            n if n <= u16::MAX as usize => {
                f.push(126);
                f.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                f.push(127);
                f.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        f.extend_from_slice(payload);
        f
    }

    pub fn start(reply: Reply) -> FakeSteam {
        start_on(TcpListener::bind("127.0.0.1:0").unwrap(), reply)
    }

    pub(super) fn start_on(listener: TcpListener, reply: Reply) -> FakeSteam {
        let addr = listener.local_addr().unwrap().to_string();
        let expressions = Arc::new(Mutex::new(Vec::new()));
        let seen = expressions.clone();
        let reply = Arc::new(reply);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (seen, reply) = (seen.clone(), reply.clone());
                std::thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut request = String::new();
                    reader.read_line(&mut request).unwrap();
                    let mut key_seen = false;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        key_seen |= line.starts_with("Sec-WebSocket-Key");
                        if line.trim().is_empty() {
                            break;
                        }
                    }
                    if request.starts_with("GET /json ") {
                        let body = json!([
                            {"title": "Steam Big Picture Mode", "webSocketDebuggerUrl": "ws://10.9.9.9:8080/devtools/page/X"},
                            {"title": "SharedJSContext", "webSocketDebuggerUrl": "ws://10.9.9.9:8080/devtools/page/SJS"},
                        ])
                        .to_string();
                        write!(writer, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                        return;
                    }
                    assert!(request.starts_with("GET /devtools/page/SJS "), "{request}");
                    assert!(key_seen);
                    writer.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n").unwrap();
                    let mut ws = WebSocket { reader, writer: writer.try_clone().unwrap() };
                    let Ok(text) = ws.read_message() else { return };
                    let req: Value = serde_json::from_str(&text).unwrap();
                    let expr = req.pointer("/params/expression").and_then(Value::as_str).unwrap().to_string();
                    assert_eq!(req.pointer("/params/awaitPromise"), Some(&json!(true)));
                    seen.lock().unwrap().push(expr.clone());
                    let value = reply(&expr);
                    writer.write_all(&server_frame(br#"{"method":"Runtime.consoleAPICalled"}"#)).unwrap();
                    let response = match value.get("throw").and_then(Value::as_str) {
                        Some(msg) => {
                            json!({"id": 1, "result": {"result": {}, "exceptionDetails": {"text": "Uncaught", "exception": {"description": msg}}}})
                        }
                        None => json!({"id": 1, "result": {"result": {"type": "object", "value": value}}}),
                    };
                    writer.write_all(&server_frame(response.to_string().as_bytes())).unwrap();
                });
            }
        });
        FakeSteam { addr, expressions }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::start;
    use super::*;

    #[test]
    fn the_port_comes_from_steamwebhelpers_command_line() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path();
        let add = |pid: &str, args: &[&str]| {
            std::fs::create_dir_all(proc.join(pid)).unwrap();
            std::fs::write(proc.join(pid).join("cmdline"), args.join("\0")).unwrap();
        };
        add("self", &["x"]);
        add("10", &["/usr/bin/bash", "--remote-debugging-port=1"]);
        add("11", &["/s/ubuntu12_64/steamwebhelper", "--type=zygote"]);
        assert_eq!(asked_port_in(proc), None);
        add("12", &["./steamwebhelper", "-nocrashdialog", "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=39445"]);
        assert_eq!(asked_port_in(proc), Some(39445));
    }

    fn helper(args: Vec<String>) -> Helper {
        Helper { pid: std::process::id(), args, cgroup: String::new() }
    }

    #[test]
    fn debugger_keeps_listener_address_and_existing_port_priority() {
        let dir = tempfile::tempdir().unwrap();
        let helpers = [helper(vec!["--remote-debugging-port=8080".into()])];
        let address = |listening: &[&str]| {
            let listening: Vec<SocketAddr> = listening.iter().map(|a| a.parse().unwrap()).collect();
            debugger_addr_from(&helpers, &listening, &[], dir.path(), false).0
        };
        assert_eq!(address(&["[::1]:8080"]), "[::1]:8080");
        assert_eq!(address(&["127.0.0.2:8080"]), "127.0.0.2:8080");
        assert_eq!(address(&["[::1]:8080", "127.0.0.1:8080"]), "127.0.0.1:8080");
        // An explicitly requested port that has not appeared yet is still used.
        assert_eq!(address(&["[::1]:9999"]), DEFAULT_ADDR);
        assert_eq!(address(&[]), DEFAULT_ADDR);
        let active_file = dir.path().join("DevToolsActivePort");
        std::fs::write(&active_file, "9999\n").unwrap();
        let helpers = [helper(vec!["--remote-debugging-port=8080".into(), format!("-cachedir={}", dir.path().display())])];
        let addr = debugger_addr_from(&helpers, &["[::1]:9999".parse().unwrap()], &[], dir.path(), false).0;
        assert_eq!(addr, "[::1]:9999");
    }

    #[test]
    #[cfg(any(target_os = "linux", windows))]
    fn debugger_reaches_an_ipv6_only_listener() {
        // Some hosts disable IPv6. The selection test above still runs there.
        let Ok(listener) = std::net::TcpListener::bind("[::1]:0") else {
            eprintln!("IPv6 loopback is unavailable; skipping the live fixture");
            return;
        };
        let endpoint = listener.local_addr().unwrap();
        let helpers = [helper(vec![format!("--remote-debugging-port={}", endpoint.port())])];
        let addrs = heronite_platform::net::listen_addrs_of(&[std::process::id()]);
        assert!(addrs.contains(&endpoint));
        let fake = testing::start_on(listener, Box::new(|_| json!(42)));
        let (addr, _) = debugger_addr_from(&helpers, &addrs, &[], Path::new("."), false);
        assert_eq!(addr, fake.addr);
        let client = SteamClient::new(addr);
        assert!(client.is_available());
        assert_eq!(client.eval("42").unwrap(), json!(42));
    }

    #[test]
    fn debugger_rejects_an_unrelated_http_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let serve = std::thread::spawn(move || {
            for _ in 0..2 {
                let mut reader = BufReader::new(listener.accept().unwrap().0);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                reader
                    .get_mut()
                    .write_all(b"HTTP/1.1 404 Not Found\r\nServer: unrelated\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .unwrap();
            }
        });
        let client = SteamClient::new(endpoint.to_string());
        assert!(is_not_steam(&client.probe().unwrap_err()));
        serve.join().unwrap();
    }

    #[test]
    fn nothing_listening_means_unavailable() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let client = SteamClient::new(format!("127.0.0.1:{port}"));
        assert!(!client.is_available());
        assert!(client.eval("1").is_err());
    }

    #[test]
    fn lists_adds_removes_and_sets_artwork() {
        let fake = start(Box::new(|expr| {
            if expr.contains("appStore.allApps") {
                json!([{"appid": -1_294_967_295i64, "appName": "Control", "exe": "\"/bin/heronite-rs\"", "launchOptions": "--no-gui \"heronite://launch?appName=Calluna&runner=legendary\""}])
            } else if expr.contains("AddShortcut") {
                json!(3_123_456_789u64)
            } else {
                json!(true)
            }
        }));
        let client = SteamClient::new(&fake.addr);
        assert!(client.is_available());

        let list = client.shortcuts().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].appid, 3_000_000_001);
        assert_eq!(list[0].app_name, "Control");

        let id = client
            .add_shortcut(&NewShortcut {
                name: "Ctrl \"Q\"",
                exe: "\"/bin/heronite-rs\"",
                start_dir: "\"/bin\"",
                launch_options: "--no-gui \"heronite://launch?appName=A&runner=sideload\"",
                icon: Some("/icons/A.png"),
            })
            .unwrap();
        assert_eq!(id, 3_123_456_789);
        client.remove_shortcut(id).unwrap();
        client.set_artwork(id, b"\x89PNGdata", "png", Artwork::Logo).unwrap();

        let seen = fake.expressions.lock().unwrap().clone();
        assert_eq!(seen.len(), 4);
        assert!(seen[1].contains(r#"SteamClient.Apps.AddShortcut("Ctrl \"Q\"", "\"/bin/heronite-rs\"", '', '')"#), "{}", seen[1]);
        assert!(seen[1].contains(r#"SetShortcutIcon(appId, "/icons/A.png")"#));
        assert!(seen[2].contains("RemoveShortcut(3123456789)"));
        assert!(seen[3].contains(&format!("SetCustomArtworkForApp(3123456789, \"{}\", \"png\", 2)", base64(b"\x89PNGdata"))));
    }
}
