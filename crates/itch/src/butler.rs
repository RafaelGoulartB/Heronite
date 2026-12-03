//! butler: its download (a zip from itch's own server, `broth.itch.zone`,
//! pinned to one version and checked against its hash) and `butler daemon`,
//! which answers JSON-RPC 2.0 over a local TCP connection, one JSON object
//! per line. The daemon prints where it listens and a secret on stdout
//! (`butlerd/listen-notification`); the first call is `Meta.Authenticate`
//! with that secret. While a call runs, butler sends notifications
//! (`Progress`, `Log`, ...) and may ask the client things (`PickUpload`).
//! Its database is this app's own (`--dbpath`), never the itch app's.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use heronite_data::proc::Cancel;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::net::{Net, SystemNet};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The butler version downloaded (the one itch 26.22 ships).
pub const VERSION: &str = "15.32.0";
/// A butler to use instead of the downloaded one.
const ENV_BIN: &str = "HERONITE_BUTLER";
/// `(os, the archive's channel, its SHA-256)`.
const ASSETS: [(&str, &str, &str); 2] = [
    ("linux", "linux-amd64", "2335971394ef6596f95ded0833e85ee28755e13761716ef4c91d6b11f69162f5"),
    ("windows", "windows-amd64", "5902c488b86bb3518ca00bf4e706d7687f229e3f0f28653cd943348ea9ec8878"),
];
/// The JSON-RPC error code of a cancelled operation.
pub const CANCELLED: i64 = 499;

/// A butler binary.
#[derive(Debug, Clone)]
pub struct Butler {
    pub bin: PathBuf,
}

/// Where the downloaded butler lives, with the 7-Zip libraries next to it.
fn own_dir(paths: &DataPaths) -> PathBuf {
    paths.tools_dir().join("butler").join(VERSION)
}

fn own_bin(paths: &DataPaths) -> PathBuf {
    own_dir(paths).join(format!("butler{}", std::env::consts::EXE_SUFFIX))
}

/// The archive's channel and hash for this system.
fn asset() -> Option<(&'static str, &'static str)> {
    if std::env::consts::ARCH != "x86_64" {
        return None;
    }
    ASSETS.iter().find(|(os, _, _)| *os == std::env::consts::OS).map(|(_, channel, sha)| (*channel, *sha))
}

impl Butler {
    /// `HERONITE_BUTLER`, else the downloaded one. Runs nothing.
    pub fn locate(paths: &DataPaths) -> Option<Self> {
        if let Some(bin) = std::env::var_os(ENV_BIN).filter(|p| !p.is_empty()) {
            return Some(Self { bin: PathBuf::from(bin) });
        }
        let bin = own_bin(paths);
        bin.is_file().then_some(Self { bin })
    }

    /// [`locate`](Self::locate), else a download (blocking, network).
    pub fn locate_or_install(paths: &DataPaths) -> Result<Self> {
        static BUSY: Mutex<()> = Mutex::new(());
        let _one = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = Self::locate(paths) {
            return Ok(found);
        }
        let Some((channel, sha)) = asset() else {
            bail!(tr!("itch.io games cannot be downloaded on this system"));
        };
        let dir = own_dir(paths);
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let zip = dir.join("butler.zip.partial");
        let url = format!("https://broth.itch.zone/butler/{channel}/{VERSION}/archive/default");
        let result = (|| -> Result<()> {
            SystemNet.download(&url, &zip, &|| false).map_err(|e| anyhow!(e))?;
            if sha256_of(&zip)? != sha {
                bail!("the butler download is damaged");
            }
            unpack(&zip, &dir)
        })();
        let _ = fs::remove_file(&zip);
        result.context(tr!("Could not download butler, the tool that installs itch.io games"))?;
        log::info!("butler {VERSION} downloaded to {}", dir.display());
        Ok(Self { bin: own_bin(paths) })
    }

    /// What butler finds to start in `folder` for `os` (`windows`, `linux`):
    /// its verdict, as in a cave's (`butler configure`, local, no network).
    pub fn configure(&self, folder: &Path, os: &str) -> Result<Value> {
        let mut cmd = Command::new(&self.bin);
        cmd.arg("configure").arg("--json").arg("--os-filter").arg(os).arg("--arch-filter").arg("amd64").arg(folder);
        heronite_data::proc::guard(&mut cmd);
        let out = heronite_data::proc::output(&mut cmd).with_context(|| format!("running {}", self.bin.display()))?;
        let stdout = out.stdout_text();
        let result = stdout
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
            .find(|m| m.get("type").and_then(Value::as_str) == Some("result"));
        match result.and_then(|m| m.get("value").cloned()) {
            Some(verdict) => Ok(verdict),
            None => bail!("butler configure gave no result ({})", out.stderr_text().lines().last().unwrap_or_default()),
        }
    }

    /// Starts `butler daemon` on `paths`' database and signs in to it.
    pub fn start(&self, paths: &DataPaths) -> Result<Daemon> {
        let db = paths.itch_db();
        if let Some(dir) = db.parent() {
            fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let mut cmd = Command::new(&self.bin);
        cmd.arg("daemon")
            .arg("--json")
            .arg("--dbpath")
            .arg(&db)
            // butler quits when this app does, whatever happens to it.
            .arg("--destiny-pid")
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        heronite_data::proc::guard(&mut cmd);
        let mut child = heronite_data::proc::spawn(&mut cmd).with_context(|| format!("starting {}", self.bin.display()))?;
        let stdout = child.stdout.take().context("butler has no output")?;
        let (tx, rx) = mpsc::channel();
        // Reads butler's output to its end: a full pipe would stop it.
        std::thread::spawn(move || {
            let mut sent = false;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if !sent {
                    if let Some(listen) = listen_notification(&line) {
                        sent = tx.send(listen).is_ok();
                    }
                }
            }
        });
        let (address, secret) = match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(listen) => listen,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                bail!(tr!("butler did not start"));
            }
        };
        let stream = TcpStream::connect(&address).with_context(|| format!("connecting to butler at {address}"))?;
        let mut daemon = Daemon { child, reader: BufReader::new(stream.try_clone()?), writer: stream, next_id: 0, line: Vec::new() };
        daemon.call("Meta.Authenticate", json!({ "secret": secret }))?;
        Ok(daemon)
    }
}

/// `(address, secret)` of butler's `butlerd/listen-notification` line.
fn listen_notification(line: &str) -> Option<(String, String)> {
    let doc: Value = serde_json::from_str(line.trim()).ok()?;
    if doc.get("type").and_then(Value::as_str) != Some("butlerd/listen-notification") {
        return None;
    }
    let address = doc.pointer("/tcp/address").and_then(Value::as_str)?;
    let secret = doc.get("secret").and_then(Value::as_str)?;
    Some((address.to_string(), secret.to_string()))
}

fn sha256_of(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Every file of the zip (butler and the 7-Zip libraries it loads) into `dir`.
fn unpack(zip: &Path, dir: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(fs::File::open(zip)?)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(name) = entry.enclosed_name().and_then(|n| n.file_name().map(|f| f.to_owned())) else { continue };
        if entry.is_dir() {
            continue;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        heronite_data::temps::write_atomic(&dir.join(&name), &bytes, Some(0o755))?;
    }
    if !dir.join(format!("butler{}", std::env::consts::EXE_SUFFIX)).is_file() {
        bail!("the butler download has no butler in it");
    }
    Ok(())
}

/// An error butler answered a call with.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message.lines().next().unwrap_or("butler failed"))
    }
}

impl std::error::Error for RpcError {}

/// Whether `err` is butler saying the operation was cancelled.
pub fn is_cancelled(err: &anyhow::Error) -> bool {
    err.downcast_ref::<RpcError>().is_some_and(|e| e.code == CANCELLED)
}

/// What a running call gets from butler besides its answer.
pub trait Listener {
    /// A notification (`Progress`, `Log`, `TaskStarted`, ...).
    fn notified(&mut self, _method: &str, _params: &Value) {}
    /// Whether to ask butler to stop the call (checked a few times a second).
    fn cancelled(&self) -> bool {
        false
    }
}

struct Quiet;
impl Listener for Quiet {}

/// A running `butler daemon`, signed in. Dropping it stops butler.
pub struct Daemon {
    child: Child,
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    next_id: u64,
    /// A line read in part when a read timed out.
    line: Vec<u8>,
}

impl Daemon {
    /// Calls `method` and waits for its answer.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.call_with(method, params, &mut Quiet, None)
    }

    /// Calls `method`, telling `listener` what butler sends meanwhile. When
    /// the listener cancels, `cancel` (a method and its params, such as
    /// `Install.Cancel`) is sent once; the call then ends with butler's
    /// answer, an [`RpcError`] with [`CANCELLED`].
    pub fn call_with(&mut self, method: &str, params: Value, listener: &mut dyn Listener, cancel: Option<(&str, Value)>) -> Result<Value> {
        let id = self.send(method, params)?;
        let mut cancel = cancel;
        self.reader.get_ref().set_read_timeout(Some(Duration::from_millis(250)))?;
        loop {
            if listener.cancelled() {
                if let Some((m, p)) = cancel.take() {
                    self.send(m, p)?;
                }
            }
            let Some(msg) = self.read()? else { continue };
            let has_id = msg.get("id").is_some_and(|i| !i.is_null());
            match (msg.get("method").and_then(Value::as_str), has_id) {
                // butler asks something.
                (Some(asked), true) => {
                    let answer = answer(asked);
                    let reply = match answer {
                        Ok(result) => json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result }),
                        Err(message) => json!({ "jsonrpc": "2.0", "id": msg["id"], "error": { "code": -32601, "message": message } }),
                    };
                    self.write(&reply)?;
                }
                (Some(note), false) => listener.notified(note, msg.get("params").unwrap_or(&Value::Null)),
                (None, true) if msg["id"] == json!(id) => {
                    if let Some(err) = msg.get("error") {
                        let code = err.get("code").and_then(Value::as_i64).unwrap_or(0);
                        let message = err.get("message").and_then(Value::as_str).unwrap_or("butler failed").to_string();
                        return Err(RpcError { code, message }.into());
                    }
                    return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
                }
                // The answer to the cancel request.
                _ => {}
            }
        }
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        Ok(id)
    }

    fn write(&mut self, msg: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(msg)?;
        line.push(b'\n');
        self.writer.write_all(&line).context("writing to butler")?;
        Ok(())
    }

    /// The next message, `None` when none came in time.
    fn read(&mut self) -> Result<Option<Value>> {
        match self.reader.read_until(b'\n', &mut self.line) {
            Ok(0) => bail!(tr!("butler stopped")),
            Ok(_) if self.line.ends_with(b"\n") => {
                let line = std::mem::take(&mut self.line);
                Ok(Some(serde_json::from_slice(&line).context("butler sent something that is not JSON")?))
            }
            Ok(_) => Ok(None),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(e).context("reading from butler"),
        }
    }
}

/// The answer to what butler asks: the first upload when several fit
/// (butler lists the best first); anything else (a license to accept, a
/// prerequisite that failed) is refused, which fails the operation.
fn answer(method: &str) -> std::result::Result<Value, String> {
    match method {
        "PickUpload" => Ok(json!({ "index": 0 })),
        other => Err(format!("{other} is not supported")),
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.send("Meta.Shutdown", json!({}));
        for _ in 0..20 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A [`Listener`] on a download queue's [`Cancel`].
pub struct OnCancel<'a, F: FnMut(&str, &Value)> {
    pub cancel: &'a Cancel,
    pub on_note: F,
}

impl<F: FnMut(&str, &Value)> Listener for OnCancel<'_, F> {
    fn notified(&mut self, method: &str, params: &Value) {
        (self.on_note)(method, params);
    }
    fn cancelled(&self) -> bool {
        self.cancel.is_requested()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_where_the_daemon_listens() {
        let line = r#"{"secret":"s3cr3t","tcp":{"address":"127.0.0.1:34741"},"time":1796273676,"type":"butlerd/listen-notification"}"#;
        assert_eq!(listen_notification(line), Some(("127.0.0.1:34741".into(), "s3cr3t".into())));
        assert_eq!(listen_notification(r#"{"level":"info","message":"butlerd: creating new DB","type":"log"}"#), None);
        assert_eq!(listen_notification("not json"), None);
    }

    #[test]
    fn only_an_upload_pick_is_answered() {
        assert_eq!(answer("PickUpload"), Ok(json!({ "index": 0 })));
        assert!(answer("AcceptLicense").is_err());
    }

    #[test]
    fn a_cancelled_call_is_told_apart() {
        let err: anyhow::Error = RpcError { code: CANCELLED, message: "The operation was cancelled.".into() }.into();
        assert!(is_cancelled(&err));
        assert!(!is_cancelled(&RpcError { code: -32603, message: "stat: no such file".into() }.into()));
        assert_eq!(err.to_string(), "The operation was cancelled.");
    }

    #[test]
    fn this_system_has_a_download() {
        assert_eq!(asset().is_some(), cfg!(all(target_arch = "x86_64", any(target_os = "linux", target_os = "windows"))));
    }
}
