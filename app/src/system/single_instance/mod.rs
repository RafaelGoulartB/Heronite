use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use heronite_data::clients::Client;

use super::cli::{ExtUri, LaunchRequest};

mod transport;

/// What a second invocation asks the running instance to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub launch: Option<LaunchRequest>,
    /// An `nxm://` / `ror2mm://` link (see [`super::cli::is_mod_link`]).
    pub mod_link: Option<String>,
    /// `--open-client` on the second invocation.
    pub open_client: Option<Client>,
    /// A game to close (`heronite://stop`).
    pub stop: Option<LaunchRequest>,
    /// Capture the running game (`heronite://screenshot`).
    pub screenshot: bool,
    /// Open or close the quick launcher (`heronite://quick-launch`).
    pub quick_launch: bool,
    /// An address for a general extension (`heronite://ext/...`).
    pub ext_uri: Option<ExtUri>,
    /// itch.io's short-lived OAuth callback code and anti-CSRF state.
    pub itch_oauth: Option<heronite_itch::user::OAuthCallback>,
    /// The second invocation's `XDG_ACTIVATION_TOKEN` (Wayland), which lets the quick launcher it opens take the focus (GNOME refuses it a window opened without one).
    pub activation_token: Option<String>,
    /// `--no-gui` on the second invocation.
    pub no_gui: bool,
    /// `--console` / `--fullscreen` on the second invocation.
    pub console: bool,
    pub fullscreen: bool,
}

impl Message {
    pub fn to_line(&self) -> String {
        let request = |r: &LaunchRequest| {
            json!({
                "runner": r.runner,
                "appName": r.app_name,
                "args": r.args,
                "altExe": r.alt_exe,
                "guiFalse": r.gui_false,
            })
        };
        let (launch, stop) = (self.launch.as_ref().map(request), self.stop.as_ref().map(request));
        let mut line = json!({
            "v": 1,
            "launch": launch,
            "openClient": self.open_client.map(Client::id),
            "noGui": self.no_gui,
            "console": self.console,
            "fullscreen": self.fullscreen,
        });
        // Only when set: an older instance reading this ignores the key.
        if stop.is_some() {
            line["stop"] = stop.into();
        }
        if let Some(link) = &self.mod_link {
            line["modLink"] = link.as_str().into();
        }
        if self.screenshot {
            line["screenshot"] = true.into();
        }
        if self.quick_launch {
            line["quickLaunch"] = true.into();
        }
        if let Some(uri) = &self.ext_uri {
            line["extUri"] = json!({ "id": uri.ext_id, "path": uri.path, "query": uri.query });
        }
        if let Some(callback) = &self.itch_oauth {
            line["itchOAuth"] = json!({ "code": callback.code, "state": callback.state, "error": callback.error });
        }
        if let Some(token) = &self.activation_token {
            line["activationToken"] = token.as_str().into();
        }
        line.to_string()
    }

    pub fn from_line(line: &str) -> Option<Message> {
        let v: Value = serde_json::from_str(line).ok()?;
        let request = |key: &str| match v.get(key) {
            Some(Value::Object(o)) => Some(LaunchRequest {
                runner: o.get("runner").and_then(Value::as_str).map(str::to_string),
                app_name: o.get("appName").and_then(Value::as_str)?.to_string(),
                args: o
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                    .unwrap_or_default(),
                alt_exe: o.get("altExe").and_then(Value::as_str).map(str::to_string),
                gui_false: o.get("guiFalse").and_then(Value::as_bool).unwrap_or(false),
            }),
            _ => None,
        };
        let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        let mod_link = v.get("modLink").and_then(Value::as_str).filter(|l| super::cli::is_mod_link(l)).map(str::to_string);
        let open_client = v.get("openClient").and_then(Value::as_str).and_then(Client::from_id);
        // Checked again as an address: the line comes from another process.
        let ext_uri = v.get("extUri").and_then(|u| {
            let id = u.get("id")?.as_str()?;
            let path = u.get("path").and_then(Value::as_str).unwrap_or("");
            let query: Vec<String> = u
                .get("query")
                .and_then(Value::as_object)
                .map(|q| q.iter().filter_map(|(k, v)| Some(format!("{}={}", encode(k), encode(v.as_str()?)))).collect())
                .unwrap_or_default();
            match super::cli::parse_url(&format!(
                "heronite://ext/{}/{}?{}",
                encode(id),
                path.split('/').map(encode).collect::<Vec<_>>().join("/"),
                query.join("&")
            )) {
                Some(super::cli::UrlAction::Ext(uri)) => Some(uri),
                _ => None,
            }
        });
        let itch_oauth = v.get("itchOAuth").and_then(|o| {
            heronite_itch::user::OAuthCallback::from_parts(
                o.get("state").and_then(Value::as_str),
                o.get("code").and_then(Value::as_str),
                o.get("error").and_then(Value::as_str),
            )
        });
        Some(Message {
            launch: request("launch"),
            open_client,
            mod_link,
            stop: request("stop"),
            screenshot: flag("screenshot"),
            quick_launch: flag("quickLaunch"),
            ext_uri,
            itch_oauth,
            activation_token: v.get("activationToken").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string),
            no_gui: flag("noGui"),
            console: flag("console"),
            fullscreen: flag("fullscreen"),
        })
    }
}

/// `s` with every byte but unreserved ones percent-encoded.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// FNV-1a 64 of the data folder path: short and stable across runs.
fn digest(root: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Socket path for a data folder. `runtime_dir` is `$XDG_RUNTIME_DIR`.
pub fn socket_path_in(runtime_dir: &Path, data_root: &Path) -> PathBuf {
    runtime_dir.join(format!("heronite-rs-{}.sock", digest(data_root)))
}

/// Socket path for the current user and data folder.
pub fn socket_path(data_root: &Path) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| heronite_platform::dirs::user_temp("heronite-rs"));
    let _ = std::fs::create_dir_all(&dir);
    socket_path_in(&dir, data_root)
}

/// Result of trying to reach a running instance.
#[derive(Debug, PartialEq, Eq)]
pub enum Forward {
    Delivered,
    /// Nobody is listening (a stale socket file was removed).
    NoInstance,
    /// Somebody is listening but did not take the message: no answer in time, the connection broke, or it answered an error.
    Unresponsive(String),
}

/// How long a second invocation waits for the running instance.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub write: Duration,
    pub answer: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self { write: Duration::from_secs(3), answer: Duration::from_secs(5) }
    }
}

/// Sends `msg` to the instance listening on `socket`.
pub fn forward(socket: &Path, msg: &Message) -> std::io::Result<Forward> {
    forward_with(socket, msg, Timeouts::default())
}

pub fn forward_with(socket: &Path, msg: &Message, timeouts: Timeouts) -> std::io::Result<Forward> {
    let mut stream = match transport::connect(socket) {
        Ok(s) => s,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound) => return Ok(Forward::NoInstance),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused) => {
            // Stale file of a crashed instance.
            let _ = std::fs::remove_file(socket);
            return Ok(Forward::NoInstance);
        }
        Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut) => {
            return Ok(Forward::Unresponsive("connecting: no answer in time".into()));
        }
        Err(e) => return Err(e),
    };
    // From here on somebody is there: failures are `Unresponsive`, never a reason to start a second instance.
    let unresponsive = |what: &str, e: std::io::Error| {
        let reason = match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => format!("{what}: no answer in time"),
            _ => format!("{what}: {e}"),
        };
        Ok(Forward::Unresponsive(reason))
    };
    if let Err(e) = stream.set_write_timeout(Some(timeouts.write)).and_then(|_| stream.set_read_timeout(Some(timeouts.answer))) {
        return unresponsive("configuring the connection", e);
    }
    if let Err(e) = stream.write_all(msg.to_line().as_bytes()).and_then(|_| stream.write_all(b"\n")) {
        return unresponsive("sending the request", e);
    }
    let mut ack = String::new();
    match BufReader::new(&stream).read_line(&mut ack) {
        Err(e) => unresponsive("waiting for the answer", e),
        Ok(0) => Ok(Forward::Unresponsive("the running instance closed the connection without answering".into())),
        Ok(_) if ack.trim() == "ok" => Ok(Forward::Delivered),
        Ok(_) => Ok(Forward::Unresponsive(format!("unexpected answer {:?}", ack.trim()))),
    }
}

pub struct Server {
    socket: Arc<ActiveSocket>,
}

struct ActiveSocket {
    path: PathBuf,
    closed: Arc<AtomicBool>,
    lock: transport::Lock,
}

impl ActiveSocket {
    fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.lock.release();
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// The socket this process listens on, for [`close_active`].
static ACTIVE: Mutex<Option<Arc<ActiveSocket>>> = Mutex::new(None);

/// Stops accepting requests and removes the socket file now (the quit has started: a second invocation must find no socket, not a dying listener).
pub fn close_active() {
    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(socket) = active {
        socket.close();
    }
}

impl Server {
    /// Same as [`close_active`] for this server.
    pub fn close(&self) {
        self.socket.close();
    }

    /// Binds `socket` and calls `on_message` (from a worker thread) for every message received; it returns whether the message was delivered, which decides the answer (`ok` or `err`).
    pub fn bind(socket: &Path, on_message: impl Fn(Message) -> bool + Send + 'static) -> std::io::Result<Server> {
        let listener = match transport::bind(socket) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                // Alive? Then it is not ours to take.
                match transport::connect(socket) {
                    Ok(_) => return Err(e),
                    Err(err) if matches!(err.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound) => {
                        transport::remove_stale(socket)?;
                        transport::bind(socket)?
                    }
                    Err(_) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        };
        let lock = transport::lock(&listener);
        let _ = heronite_platform::fs::set_mode(socket, 0o600);
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        std::thread::Builder::new().name("single-instance".into()).spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let answer = if flag.load(Ordering::SeqCst) {
                    "closing\n"
                } else {
                    match Message::from_line(line.trim()) {
                        Some(msg) => {
                            if on_message(msg) {
                                "ok\n"
                            } else {
                                "err\n"
                            }
                        }
                        None => "bad\n",
                    }
                };
                let mut stream = stream;
                let _ = stream.write_all(answer.as_bytes());
            }
        })?;
        let active = Arc::new(ActiveSocket { path: socket.to_path_buf(), closed, lock });
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(active.clone());
        Ok(Server { socket: active })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // After `close_active` the path may belong to a newer instance.
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn msg() -> Message {
        Message {
            launch: Some(LaunchRequest {
                runner: Some("legendary".into()),
                app_name: "Quail".into(),
                args: vec!["--x".into(), "a b".into()],
                alt_exe: Some("/g/x.exe".into()),
                gui_false: true,
            }),
            mod_link: Some("nxm://skyrimspecialedition/mods/1/files/2".into()),
            open_client: Some(Client::Ubisoft),
            stop: None,
            screenshot: false,
            quick_launch: false,
            ext_uri: Some(super::super::cli::ExtUri {
                ext_id: "backloggd".into(),
                path: "auth/callback".into(),
                query: [("code".to_owned(), "a b&c=d".to_owned())].into(),
            }),
            itch_oauth: Some(heronite_itch::user::OAuthCallback {
                code: Some("auth-code".into()),
                state: Some("csrf-state".into()),
                error: None,
            }),
            activation_token: Some("gnome-shell/Heronite/1234-0-host_TIME5678".into()),
            no_gui: true,
            console: true,
            fullscreen: true,
        }
    }

    #[test]
    fn message_round_trips_through_a_line() {
        let m = msg();
        assert_eq!(Message::from_line(&m.to_line()), Some(m));
        let plain = Message::default();
        assert_eq!(Message::from_line(&plain.to_line()), Some(plain));
        let shot = Message { screenshot: true, ..Default::default() };
        assert_eq!(Message::from_line(&shot.to_line()), Some(shot));
        let launcher = Message { quick_launch: true, ..Default::default() };
        assert_eq!(Message::from_line(&launcher.to_line()), Some(launcher));
        assert!(!Message::default().to_line().contains("screenshot"));
        assert!(!Message::default().to_line().contains("quickLaunch"));
        assert!(!Message::default().to_line().contains("activationToken"));
        assert_eq!(Message::from_line("garbage"), None);
        assert!(!msg().to_line().contains('\n'));
    }

    #[test]
    fn server_receives_forwarded_messages_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let (tx, rx) = mpsc::channel();
        let server = Server::bind(&sock, move |m| tx.send(m).is_ok()).unwrap();
        let err = Server::bind(&sock, |_| true).err().expect("in use");
        assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);

        assert_eq!(forward(&sock, &msg()).unwrap(), Forward::Delivered);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), msg());
        assert_eq!(forward(&sock, &Message::default()).unwrap(), Forward::Delivered);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Message::default());

        drop(server);
        assert!(!sock.exists());
    }

    #[test]
    fn stale_socket_file_is_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        drop(transport::bind(&sock).unwrap());
        assert!(sock.exists());
        assert_eq!(forward(&sock, &msg()).unwrap(), Forward::NoInstance);
        assert!(!sock.exists(), "stale file removed");

        drop(transport::bind(&sock).unwrap());
        let (tx, rx) = mpsc::channel();
        let _server = Server::bind(&sock, move |m| tx.send(m).is_ok()).unwrap();
        assert_eq!(forward(&sock, &msg()).unwrap(), Forward::Delivered);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), msg());
    }

    fn quick() -> Timeouts {
        Timeouts { write: Duration::from_millis(500), answer: Duration::from_millis(300) }
    }

    #[cfg(windows)]
    #[test]
    fn stale_socket_pointing_to_an_unrelated_listener_is_taken_over() {
        use std::net::{Ipv4Addr, TcpListener};

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");

        let unrelated = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = unrelated.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let accepted = Arc::new(AtomicBool::new(false));
        let (stop_flag, accepted_flag) = (stop.clone(), accepted.clone());
        let peer = std::thread::spawn(move || {
            let _ = unrelated.set_nonblocking(true);
            while !stop_flag.load(Ordering::Relaxed) {
                if let Ok((mut stream, _)) = unrelated.accept() {
                    accepted_flag.store(true, Ordering::SeqCst);
                    let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
                    drop(stream);
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });

        let stale = format!("{port} 0123456789abcdef0123456789abcdef\n");
        std::fs::write(&sock, &stale).unwrap();
        assert_eq!(forward_with(&sock, &msg(), quick()).unwrap(), Forward::NoInstance);
        assert!(!sock.exists(), "stale file removed without talking to the unrelated port");

        std::fs::write(&sock, &stale).unwrap();
        let (tx, rx) = mpsc::channel();
        let server = Server::bind(&sock, move |m| tx.send(m).is_ok()).unwrap();
        let remove_err = std::fs::remove_file(&sock).unwrap_err();
        assert_eq!(remove_err.raw_os_error(), Some(32));
        assert_eq!(forward(&sock, &msg()).unwrap(), Forward::Delivered);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), msg());
        drop(server);

        stop.store(true, Ordering::Relaxed);
        peer.join().unwrap();
        assert!(!accepted.load(Ordering::SeqCst), "must not connect to the unrelated listener");
    }

    #[test]
    fn a_listener_that_never_answers_is_unresponsive_not_absent() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let listener = transport::bind(&sock).unwrap();
        let t = std::time::Instant::now();
        let got = forward_with(&sock, &msg(), quick()).unwrap();
        assert!(matches!(&got, Forward::Unresponsive(r) if r.contains("no answer in time")), "{got:?}");
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(sock.exists());
        drop(listener);
    }

    #[test]
    fn a_closed_server_has_no_socket_and_never_removes_a_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let (tx, rx) = mpsc::channel();
        let server = Server::bind(&sock, move |m| tx.send(m).is_ok()).unwrap();
        server.close();
        assert!(!sock.exists());
        assert_eq!(forward_with(&sock, &msg(), quick()).unwrap(), Forward::NoInstance);
        assert!(rx.try_recv().is_err());
        let newer = transport::bind(&sock).unwrap();
        drop(server);
        assert!(sock.exists());
        drop(newer);
    }

    #[test]
    fn a_request_that_races_the_close_is_told_so() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let (tx, rx) = mpsc::channel();
        let server = Server::bind(&sock, move |m| tx.send(m).is_ok()).unwrap();
        let mut stream = transport::connect(&sock).unwrap();
        server.close();
        stream.write_all(msg().to_line().as_bytes()).unwrap();
        stream.write_all(b"\n").unwrap();
        let mut ack = String::new();
        BufReader::new(&stream).read_line(&mut ack).unwrap();
        assert_eq!(ack.trim(), "closing");
        assert!(rx.try_recv().is_err(), "nothing was delivered");
    }
}
