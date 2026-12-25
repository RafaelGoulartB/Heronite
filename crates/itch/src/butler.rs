use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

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
/// The JSON-RPC error code of a cancelled operation.
pub const CANCELLED: i64 = 499;
/// The one of a request that did not reach itch.io.
const OFFLINE: i64 = 9000;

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
fn asset_for(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    match (os, arch) {
        ("linux", "x86_64") => Some(("linux-amd64", "2335971394ef6596f95ded0833e85ee28755e13761716ef4c91d6b11f69162f5")),
        // Windows 11 on ARM can run the x64 butler and its bundled 7-Zip libraries.
        ("windows", "x86_64" | "aarch64") => Some(("windows-amd64", "5902c488b86bb3518ca00bf4e706d7687f229e3f0f28653cd943348ea9ec8878")),
        _ => None,
    }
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
        let Some((channel, sha)) = asset_for(std::env::consts::OS, std::env::consts::ARCH) else {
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
        self.configure_with(folder, os, heronite_data::proc::Run::new())
    }

    pub(crate) fn configure_zip(&self, folder: &Path, windows: bool, cancel: &Cancel) -> Result<Value> {
        let os = if windows { "windows" } else { "linux" };
        let run = heronite_data::proc::Run::new().cancel(cancel).timeout(Duration::from_secs(30));
        self.configure_with(folder, os, run)
    }

    fn configure_with(&self, folder: &Path, os: &str, run: heronite_data::proc::Run<'_>) -> Result<Value> {
        let mut cmd = Command::new(&self.bin);
        cmd.arg("configure").arg("--json").arg("--os-filter").arg(os).arg("--arch-filter").arg("amd64").arg(folder);
        let out = run.run(&mut cmd).with_context(|| format!("running {}", self.bin.display()))?;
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
        self.start_with(paths, None)
    }

    pub(crate) fn start_bounded(&self, paths: &DataPaths, deadline: Instant) -> Result<Daemon> {
        self.start_with(paths, Some(deadline))
    }

    fn start_with(&self, paths: &DataPaths, deadline: Option<Instant>) -> Result<Daemon> {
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
        let start_timeout =
            deadline.map_or(Duration::from_secs(30), |at| at.saturating_duration_since(Instant::now()).min(Duration::from_secs(30)));
        let (address, secret) = match rx.recv_timeout(start_timeout) {
            Ok(listen) => listen,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                bail!(tr!("butler did not start"));
            }
        };
        let connected = match deadline {
            Some(at) => address
                .parse::<std::net::SocketAddr>()
                .map_err(std::io::Error::other)
                .and_then(|address| TcpStream::connect_timeout(&address, at.saturating_duration_since(Instant::now()))),
            None => TcpStream::connect(&address),
        }
        .and_then(|s| Ok((s.try_clone()?, s)));
        let (reader, writer) = match connected {
            Ok(both) => both,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err).with_context(|| format!("connecting to butler at {address}"));
            }
        };
        let mut daemon = Daemon { child, reader: BufReader::new(reader), writer, next_id: 0, line: Vec::new() };
        let params = json!({ "secret": secret });
        match deadline {
            Some(at) => daemon.call_bounded("Meta.Authenticate", params, at)?,
            None => daemon.call("Meta.Authenticate", params)?,
        };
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

/// Whether `err` is butler saying itch.io cannot be reached.
pub(crate) fn is_offline(err: &anyhow::Error) -> bool {
    err.downcast_ref::<RpcError>().is_some_and(|e| e.code == OFFLINE)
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

    /// Calls `method`, telling `listener` what butler sends meanwhile.
    pub fn call_with(&mut self, method: &str, params: Value, listener: &mut dyn Listener, cancel: Option<(&str, Value)>) -> Result<Value> {
        self.request(method, params, listener, cancel, None)
    }

    pub(crate) fn call_bounded(&mut self, method: &str, params: Value, deadline: Instant) -> Result<Value> {
        self.writer.set_write_timeout(Some(Duration::from_millis(250)))?;
        self.request(method, params, &mut Quiet, None, Some(deadline))
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        listener: &mut dyn Listener,
        cancel: Option<(&str, Value)>,
        deadline: Option<Instant>,
    ) -> Result<Value> {
        anyhow::ensure!(deadline.is_none_or(|at| Instant::now() < at), "Butler did not finish {method} within the time limit");
        let id = self.send(method, params)?;
        let mut cancel = cancel;
        self.reader.get_ref().set_read_timeout(Some(Duration::from_millis(250)))?;
        loop {
            anyhow::ensure!(deadline.is_none_or(|at| Instant::now() < at), "Butler did not finish {method} within the time limit");
            if listener.cancelled() {
                if let Some((m, p)) = cancel.take() {
                    self.send(m, p)?;
                }
            }
            let Some(msg) = self.read()? else { continue };
            let has_id = msg.get("id").is_some_and(|i| !i.is_null());
            match (msg.get("method").and_then(Value::as_str), has_id) {
                // butler asks something (a license, what to do when a
                // prerequisite failed): refused, the operation fails.
                (Some(asked), true) => {
                    let message = format!("{asked} is not supported");
                    self.write(&json!({ "jsonrpc": "2.0", "id": msg["id"], "error": { "code": -32601, "message": message } }))?;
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
        let buffer = match self.reader.fill_buf() {
            Ok([]) => bail!(tr!("butler stopped")),
            Ok(buffer) => buffer,
            Err(err) if matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(None),
            Err(err) => return Err(err).context("reading from butler"),
        };
        let end = buffer.iter().position(|&byte| byte == b'\n');
        let used = end.map_or(buffer.len(), |position| position + 1);
        self.line.extend_from_slice(&buffer[..used]);
        self.reader.consume(used);
        if end.is_some() {
            let line = std::mem::take(&mut self.line);
            Ok(Some(serde_json::from_slice(&line).context("butler sent something that is not JSON")?))
        } else {
            Ok(None)
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.writer.set_write_timeout(Some(Duration::from_millis(250)));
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
    fn windows_on_arm_uses_the_pinned_x64_butler() {
        let windows = asset_for("windows", "x86_64").unwrap();
        assert_eq!(windows.0, "windows-amd64");
        assert_eq!(asset_for("windows", "aarch64"), Some(windows));
        assert_eq!(asset_for("linux", "aarch64"), None);
    }

    #[test]
    fn a_cancelled_call_is_told_apart() {
        let err: anyhow::Error = RpcError { code: CANCELLED, message: "The operation was cancelled.".into() }.into();
        assert!(is_cancelled(&err));
        assert!(!is_cancelled(&RpcError { code: -32603, message: "stat: no such file".into() }.into()));
        assert_eq!(err.to_string(), "The operation was cancelled.");
    }
}
