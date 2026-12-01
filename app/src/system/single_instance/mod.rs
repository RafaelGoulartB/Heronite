//! One running instance per data folder (`app.requestSingleInstanceLock()` in
//! Heroic): a unix socket in `$XDG_RUNTIME_DIR`, named after the data folder
//! so an instance on a fixture folder never talks to the user's. Windows has
//! a loopback connection instead, found through a file at the same path
//! (`transport`).
//!
//! A second process connects, sends one line of JSON ([`Message`]) and exits
//! when the first answers `ok` (only sent once the request was really handed
//! to the running instance). If nobody listens (no socket, or a stale file
//! from a crash) the process becomes the instance and binds the socket. If
//! somebody listens but does not answer in time, or answers an error, it is
//! [`Forward::Unresponsive`]: the caller must NOT start a second instance.
//! At quit the first instance calls [`close_active`] before anything slow, so
//! a late second process finds no socket instead of a dying listener.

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
    /// The second invocation's `XDG_ACTIVATION_TOKEN` (Wayland), which lets
    /// the quick launcher it opens take the focus (GNOME refuses it a window
    /// opened without one).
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
        Some(Message {
            launch: request("launch"),
            open_client,
            mod_link,
            stop: request("stop"),
            screenshot: flag("screenshot"),
            quick_launch: flag("quickLaunch"),
            ext_uri,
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
    /// The running instance took the message.
    Delivered,
    /// Nobody is listening (a stale socket file was removed).
    NoInstance,
    /// Somebody is listening but did not take the message: no answer in time,
    /// the connection broke, or it answered an error. The reason is for the
    /// user.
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
    // From here on somebody is there: failures are `Unresponsive`, never a
    // reason to start a second instance.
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

/// The listening side. Dropping it removes the socket file (unless
/// [`close_active`] already did).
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

/// Stops accepting requests and removes the socket file now (the quit has
/// started: a second invocation must find no socket, not a dying listener).
/// Safe to call without a server and more than once.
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

    /// Binds `socket` and calls `on_message` (from a worker thread) for every
    /// message received; it returns whether the message was delivered, which
    /// decides the answer (`ok` or `err`). Fails with `AddrInUse` when
    /// another live instance owns the socket.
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
        // An instance that does not know the key yet reads the rest.
        assert!(!Message::default().to_line().contains("screenshot"));
        assert!(!Message::default().to_line().contains("quickLaunch"));
        assert!(!Message::default().to_line().contains("activationToken"));
        assert_eq!(Message::from_line("garbage"), None);
        assert!(!msg().to_line().contains('\n'));
    }

    #[test]
    fn socket_name_depends_on_the_data_folder() {
        let rt = Path::new("/run/user/1000");
        let a = socket_path_in(rt, Path::new("/home/u/.local/share/heronite-rs"));
        let b = socket_path_in(rt, Path::new("/tmp/heronite-fixture-system"));
        assert_ne!(a, b);
        assert_eq!(a, socket_path_in(rt, Path::new("/home/u/.local/share/heronite-rs")));
        assert!(a.starts_with(rt) && a.file_name().unwrap().to_string_lossy().starts_with("heronite-rs-"), "{}", a.display());
    }

    #[test]
    fn forward_without_an_instance() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        assert_eq!(forward(&sock, &msg()).unwrap(), Forward::NoInstance);
    }

    #[test]
    fn server_receives_forwarded_messages_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let (tx, rx) = mpsc::channel();
        let server = Server::bind(&sock, move |m| tx.send(m).is_ok()).unwrap();
        // A second server on the same socket is refused while the first lives.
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
        // A socket file nobody listens on (a crashed instance).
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
    fn write_locked_socket_file(path: &Path, content: &str) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).share_mode(FILE_SHARE_READ).open(path).unwrap();
        file.write_all(content.as_bytes()).unwrap();
        file.flush().unwrap();
        file
    }

    #[cfg(windows)]
    fn tcp_listener_that_hangs_up() -> (std::net::TcpListener, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let acceptor = listener.try_clone().unwrap();
        let task = std::thread::spawn(move || {
            let (stream, _) = acceptor.accept().unwrap();
            drop(stream);
        });
        (listener, task)
    }

    #[cfg(windows)]
    #[test]
    fn file_of_a_dead_owner_is_stale_even_if_the_port_is_taken() {
        let mut child = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        let dead_pid = child.id();
        child.wait().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(&sock, format!("{port} dead-owner-key {dead_pid}\n")).unwrap();

        assert_eq!(forward_with(&sock, &msg(), quick()).unwrap(), Forward::NoInstance);
        assert!(!sock.exists(), "stale file removed");
        drop(listener);
    }

    #[cfg(windows)]
    #[test]
    fn locked_file_of_a_dead_owner_is_still_stale_by_pid() {
        let mut child = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        let dead_pid = child.id();
        child.wait().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let hold = write_locked_socket_file(&sock, &format!("{port} dead-owner-key {dead_pid}\n"));

        assert_eq!(forward_with(&sock, &msg(), quick()).unwrap(), Forward::NoInstance);
        drop(hold);
        drop(listener);
    }

    #[cfg(windows)]
    #[test]
    fn a_live_owner_that_hangs_up_is_still_unresponsive() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let (listener, task) = tcp_listener_that_hangs_up();
        let port = listener.local_addr().unwrap().port();
        let hold = write_locked_socket_file(&sock, &format!("{port} live-owner-key {}\n", std::process::id()));

        let got = forward_with(&sock, &msg(), quick()).unwrap();
        assert!(matches!(got, Forward::Unresponsive(_)), "{got:?}");
        assert!(sock.exists(), "a live owner's file must not be removed");
        task.join().unwrap();
        drop(hold);
        drop(listener);
    }

    #[cfg(windows)]
    #[test]
    fn locked_two_field_file_still_connects() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let (listener, task) = tcp_listener_that_hangs_up();
        let port = listener.local_addr().unwrap().port();
        let hold = write_locked_socket_file(&sock, &format!("{port} legacy-key\n"));

        let got = forward_with(&sock, &msg(), quick()).unwrap();
        assert!(matches!(got, Forward::Unresponsive(_)), "{got:?}");
        assert!(sock.exists(), "locked two-field file remains on the connect path");
        task.join().unwrap();
        drop(hold);
        drop(listener);
    }

    #[cfg(windows)]
    #[test]
    fn stale_socket_pointing_to_an_unrelated_listener_is_taken_over() {
        use std::net::{Ipv4Addr, TcpListener};

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");

        // Another program now listens on the ephemeral port a dead Heronite
        // left in its `.sock` file, and drops/resets unexpected connections
        // (the `os error 10054` failure reported after a forced restart).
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

        // Covers stale two-field `.sock` files left behind by older releases too.
        let stale = format!("{port} 0123456789abcdef0123456789abcdef\n");
        std::fs::write(&sock, &stale).unwrap();
        assert_eq!(forward_with(&sock, &msg(), quick()).unwrap(), Forward::NoInstance);
        assert!(!sock.exists(), "stale file removed without talking to the unrelated port");

        // `Server::bind` also takes over when a stale file points at a busy port.
        std::fs::write(&sock, &stale).unwrap();
        let (tx, rx) = mpsc::channel();
        let server = Server::bind(&sock, move |m| tx.send(m).is_ok()).unwrap();
        // While the live owner holds the file, another process cannot delete it.
        let remove_err = std::fs::remove_file(&sock).unwrap_err();
        assert_eq!(remove_err.raw_os_error(), Some(32));
        assert_eq!(forward(&sock, &msg()).unwrap(), Forward::Delivered);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), msg());
        drop(server);

        stop.store(true, Ordering::Relaxed);
        peer.join().unwrap();
        assert!(!accepted.load(Ordering::SeqCst), "must not connect to the unrelated listener");
    }

    #[cfg(windows)]
    #[test]
    fn stale_socket_pointing_to_a_silent_unrelated_listener_is_taken_over() {
        use std::net::{Ipv4Addr, TcpListener};

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");

        // An unrelated listener that accepts nothing (would time out as
        // `Unresponsive` if we tried to connect to the stale port).
        let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = silent.local_addr().unwrap().port();
        std::fs::write(&sock, format!("{port} 0123456789abcdef0123456789abcdef\n")).unwrap();

        let t = std::time::Instant::now();
        assert_eq!(forward(&sock, &msg()).unwrap(), Forward::NoInstance);
        assert!(t.elapsed() < Duration::from_secs(2), "stale file must not wait on the unrelated listener");
        assert!(!sock.exists());
        drop(silent);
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
        // The socket is the live instance's: it must not be removed.
        assert!(sock.exists());
        drop(listener);
    }

    #[test]
    fn a_listener_that_hangs_up_or_answers_an_error_is_unresponsive() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        let listener = transport::bind(&sock).unwrap();
        // Closes the connection without a word.
        let hangup = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            drop(stream);
            listener
        });
        let got = forward_with(&sock, &msg(), quick()).unwrap();
        assert!(matches!(got, Forward::Unresponsive(_)), "{got:?}");
        let listener = hangup.join().unwrap();

        // Answers something that is not `ok`.
        let angry = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            stream.write_all(b"nope\n").unwrap();
        });
        let got = forward_with(&sock, &msg(), quick()).unwrap();
        assert!(matches!(&got, Forward::Unresponsive(r) if r.contains("nope")), "{got:?}");
        angry.join().unwrap();
    }

    #[test]
    fn ok_is_only_answered_when_the_message_was_delivered() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("s.sock");
        // The receiving side is gone (the app is shutting down).
        let _server = Server::bind(&sock, |_| false).unwrap();
        let got = forward_with(&sock, &msg(), quick()).unwrap();
        assert!(matches!(&got, Forward::Unresponsive(r) if r.contains("err")), "{got:?}");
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
        // A newer instance took the path: dropping the old server leaves it alone.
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
        // Connected before the close, handled after it.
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
