//! A store extension's `download` install plan, carried out by Heronite (not
//! by the extension's script, whose answers are capped): one file from the
//! extension's own server, through its network brokers, into the ROM's place
//! in a folder the user granted it read-write. The token the plan names is
//! read from the keyring here, sent only to the plan's origin, and never
//! written anywhere.
//!
//! A game's [`StoreCover`] is fetched the same way ([`fetch_cover`]), into the
//! extension's data folder.
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use heronite_data::proc::Cancel;
use heronite_package::net::{scrub, shown};
use sha2::{Digest, Sha256};

use crate::broker::ExtRuntimeContext;
use crate::fs_broker::{parse_relative_components, ConfinedFsBroker};
use crate::manifest::{FileAccess, InstallMethod, Manifest, PickKind};
use crate::net_broker::{HttpStream, LocalHttpBroker, LocalHttpError, OriginHeader, PublicHttpBroker, RATE_LIMITED};
use crate::permissions::{origin_of, GrantStore, HandleId};
use crate::storage::ExtSettingsStore;
use crate::store_sync::{check_cover_fields, check_download_fields, DownloadAuth, InstallPlan, StoreCover};

const REPORT_EVERY: Duration = Duration::from_millis(250);
const CHUNK: usize = 256 * 1024;
// Abort stalled connections so a silent peer cannot block the single download worker forever.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
const CANCEL_POLL: Duration = Duration::from_millis(250);
const READ_AHEAD: usize = 4;

pub struct DownloadTarget<'a> {
    pub manifest: &'a Manifest,
    pub grants: &'a GrantStore,
    pub fs: &'a ConfinedFsBroker,
    pub public: &'a PublicHttpBroker,
    pub local: &'a LocalHttpBroker,
    pub settings: &'a ExtSettingsStore,
}

impl<'a> DownloadTarget<'a> {
    pub fn of(ctx: &'a ExtRuntimeContext) -> Self {
        Self {
            manifest: &ctx.manifest,
            grants: &ctx.grants,
            fs: &ctx.fs,
            public: &ctx.public_http,
            local: &ctx.local_http,
            settings: &ctx.settings,
        }
    }
}

/// Download failure reasons (never contain secret values; URLs are scrubbed via [`shown`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    Cancelled,
    Plan(String),
    SecretMissing(String),
    SecretUnusable(String),
    NotAllowed(String),
    ReadOnly,
    Place(String),
    Status(u16),
    Network(String),
    RateLimited,
    NoSpace { needed: u64, free: u64 },
    Incomplete { got: u64, expected: u64 },
    Stalled { secs: u64 },
    Checksum,
    Disk(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DownloadProgress {
    pub done: u64,
    pub total: Option<u64>,
    pub elapsed: Duration,
}

/// Downloads a ROM into `(handle_id, rom_path)` via a `.part` file, verifies optional SHA-256, and renames atomically.
pub fn download_rom(
    t: &DownloadTarget<'_>,
    plan: &InstallPlan,
    handle_id: &str,
    rom_path: &str,
    cancel: &Cancel,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<PathBuf, DownloadError> {
    let InstallPlan::Download { url, sha256, size, auth } = plan else {
        return Err(DownloadError::Plan(format!("a \"{}\" plan is not a download", plan.kind())));
    };
    let listed = t.manifest.library.as_ref().is_some_and(|l| l.install.contains(&InstallMethod::Download));
    if !listed {
        return Err(DownloadError::Plan("the manifest's [library] install does not list \"download\"".into()));
    }
    check_download_fields(url, sha256.as_deref(), auth.as_ref()).map_err(DownloadError::Plan)?;
    let handle = HandleId(handle_id.to_owned());
    let dest = writable_place(t, &handle, rom_path)?;

    // The token, read now (never kept), and only for the plan's origin.
    let header = auth_header(t, auth.as_ref())?;
    let origin_header = header.as_ref().map(|(name, value)| OriginHeader { name, value });
    if cancel.is_requested() {
        return Err(DownloadError::Cancelled);
    }
    let stream = open(t, url, origin_header, None)?;
    drop(header);
    if !(200..300).contains(&stream.status) {
        return Err(DownloadError::Status(stream.status));
    }
    let total = stream.length.or(*size);
    if let (Some(needed), Ok(space)) = (total, t.fs.space(&handle)) {
        if needed > space.free {
            return Err(DownloadError::NoSpace { needed, free: space.free });
        }
    }
    make_parent(t, &handle, rom_path, &dest)?;
    write_file(stream, &dest, total, sha256.as_deref(), cancel, STALL_TIMEOUT, progress)?;
    Ok(dest)
}

/// Removes a downloaded ROM and any leftover `.part` file without following symlinks; returns `false` if absent.
pub fn remove_rom(t: &DownloadTarget<'_>, handle_id: &str, rom_path: &str) -> Result<bool, DownloadError> {
    let dest = writable_place(t, &HandleId(handle_id.to_owned()), rom_path)?;
    let _ = remove_part(&part_of(&dest));
    match fs::symlink_metadata(&dest) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(DownloadError::Disk(e.to_string())),
        Ok(meta) if !meta.is_file() => Err(DownloadError::Place("it is not a file".into())),
        Ok(_) => fs::remove_file(&dest).map(|()| true).map_err(|e| DownloadError::Disk(e.to_string())),
    }
}

fn writable_place(t: &DownloadTarget<'_>, handle: &HandleId, rom_path: &str) -> Result<PathBuf, DownloadError> {
    if parse_relative_components(rom_path).map_err(|e| DownloadError::Place(e.to_string()))?.is_empty() {
        return Err(DownloadError::Place("rom_path names no file in the folder".into()));
    }
    let (grant, dest) = t.fs.resolve_confined_path(handle, rom_path, false).map_err(|e| DownloadError::Place(e.to_string()))?;
    if grant.kind != PickKind::Folder || grant.access != FileAccess::ReadWrite {
        return Err(DownloadError::ReadOnly);
    }
    if dest.is_dir() {
        return Err(DownloadError::Place("a folder is in the ROM's place".into()));
    }
    Ok(dest)
}

fn auth_header(t: &DownloadTarget<'_>, auth: Option<&DownloadAuth>) -> Result<Option<(String, String)>, DownloadError> {
    let Some(auth) = auth else { return Ok(None) };
    let value = match t.settings.get_secret(&auth.secret) {
        Ok(Some(value)) => value,
        Ok(None) => return Err(DownloadError::SecretMissing(auth.secret.clone())),
        Err(_) => return Err(DownloadError::SecretUnusable(auth.secret.clone())),
    };
    if value.is_empty() || !value.bytes().all(|b| b == b'\t' || (b' '..=b'~').contains(&b) || b >= 0x80) {
        return Err(DownloadError::SecretUnusable(auth.secret.clone()));
    }
    Ok(Some((auth.header_name().to_owned(), auth.header_value(&value))))
}

fn open(t: &DownloadTarget<'_>, url: &str, auth: Option<OriginHeader<'_>>, whole: Option<Duration>) -> Result<HttpStream, DownloadError> {
    let local = origin_of(url).ok().is_some_and(|o| t.grants.local_origin(&o).is_some());
    if local {
        return t.local.open_stream(url, auth, whole).map_err(|e| match e {
            LocalHttpError::NotPermitted(_) | LocalHttpError::OriginNotGranted(_) => DownloadError::NotAllowed(shown(url)),
            LocalHttpError::RateLimited(_) => DownloadError::RateLimited,
            other => DownloadError::Network(scrub(&other.to_string())),
        });
    }
    if t.public.check_url(url).is_err() {
        return Err(DownloadError::NotAllowed(shown(url)));
    }
    t.public.open_stream(url, auth, whole).map_err(|e| {
        if e == RATE_LIMITED {
            DownloadError::RateLimited
        } else {
            DownloadError::Network(scrub(&e))
        }
    })
}

pub const MAX_COVER_BYTES: u64 = 4 * 1024 * 1024;
pub const COVERS_DIR: &str = "covers";
const COVER_TIMEOUT: Duration = Duration::from_secs(30);
const COVER_TYPES: [&str; 4] = ["png", "jpg", "webp", "gif"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverError {
    Fetch(DownloadError),
    TooLarge,
    NotAnImage,
}

impl From<DownloadError> for CoverError {
    fn from(e: DownloadError) -> Self {
        Self::Fetch(e)
    }
}

impl std::fmt::Display for CoverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fetch(DownloadError::Plan(why)) => write!(f, "the cover is not valid: {why}"),
            Self::Fetch(DownloadError::SecretMissing(name)) => write!(f, "no secret \"{name}\" is saved"),
            Self::Fetch(DownloadError::SecretUnusable(name)) => write!(f, "the secret \"{name}\" could not be read or cannot be sent"),
            Self::Fetch(DownloadError::NotAllowed(address)) => {
                write!(f, "{address} is neither a granted local server nor a host the extension may reach: nothing was sent")
            }
            Self::Fetch(DownloadError::Status(status)) => write!(f, "the server answered HTTP {status}"),
            Self::Fetch(DownloadError::Network(why)) => write!(f, "the server could not be reached: {why}"),
            Self::Fetch(DownloadError::RateLimited) => write!(f, "{RATE_LIMITED}"),
            Self::Fetch(DownloadError::Incomplete { got, expected }) => write!(f, "the server stopped after {got} of {expected} bytes"),
            Self::Fetch(DownloadError::Disk(why)) => write!(f, "the file could not be written: {why}"),
            Self::Fetch(other) => write!(f, "{other:?}"),
            Self::TooLarge => write!(f, "the picture is larger than {} MiB", MAX_COVER_BYTES / (1024 * 1024)),
            Self::NotAnImage => write!(f, "the answer is not a PNG, JPEG, WebP or GIF picture"),
        }
    }
}

pub fn cover_stem(app_name: &str, url: &str) -> String {
    let digest = Sha256::digest(url.trim().as_bytes());
    let short: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("{app_name}-{short}")
}

pub fn existing_cover(dir: &Path, stem: &str) -> Option<PathBuf> {
    COVER_TYPES.iter().map(|ext| dir.join(format!("{stem}.{ext}"))).find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
}

pub(crate) fn picture_type(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if head.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if head.len() >= 12 && head.starts_with(b"RIFF") && &head[8..12] == b"WEBP" {
        Some("webp")
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some("gif")
    } else {
        None
    }
}

/// Fetches `cover` (PNG/JPEG/WebP/GIF, max [`MAX_COVER_BYTES`]) into `dir` as `<stem>.<ext>`.
pub fn fetch_cover(t: &DownloadTarget<'_>, cover: &StoreCover, dir: &Path, stem: &str) -> Result<PathBuf, CoverError> {
    check_cover_fields(cover).map_err(DownloadError::Plan)?;
    let header = auth_header(t, cover.auth.as_ref())?;
    let origin_header = header.as_ref().map(|(name, value)| OriginHeader { name, value });
    let mut stream = open(t, &cover.url, origin_header, Some(COVER_TIMEOUT))?;
    drop(header);
    if !(200..300).contains(&stream.status) {
        return Err(DownloadError::Status(stream.status).into());
    }
    if stream.length.is_some_and(|len| len > MAX_COVER_BYTES) {
        return Err(CoverError::TooLarge);
    }
    let mut bytes = Vec::new();
    if let Err(e) = (&mut stream.body).take(MAX_COVER_BYTES + 1).read_to_end(&mut bytes) {
        return Err(match stream.length {
            Some(expected) if e.kind() == io::ErrorKind::UnexpectedEof => DownloadError::Incomplete { got: bytes.len() as u64, expected },
            _ => DownloadError::Network(scrub(&format!("{}: {e}", stream.url))),
        }
        .into());
    }
    if bytes.len() as u64 > MAX_COVER_BYTES {
        return Err(CoverError::TooLarge);
    }
    if let Some(expected) = stream.length.filter(|len| (bytes.len() as u64) < *len) {
        return Err(DownloadError::Incomplete { got: bytes.len() as u64, expected }.into());
    }
    let kind = picture_type(&bytes).ok_or(CoverError::NotAnImage)?;
    let disk = |e: io::Error| CoverError::Fetch(DownloadError::Disk(e.to_string()));
    fs::create_dir_all(dir).map_err(disk)?;
    let dest = dir.join(format!("{stem}.{kind}"));
    let part = part_of(&dest);
    remove_part(&part).map_err(disk)?;
    let mut file = create_part(&part).map_err(disk)?;
    let mut guard = PartGuard(Some(part.clone()));
    file.write_all(&bytes).map_err(disk)?;
    file.sync_all().map_err(disk)?;
    drop(file);
    fs::rename(&part, &dest).map_err(disk)?;
    guard.0 = None;
    Ok(dest)
}

fn make_parent(t: &DownloadTarget<'_>, handle: &HandleId, rom_path: &str, dest: &Path) -> Result<(), DownloadError> {
    if dest.parent().is_some_and(Path::is_dir) {
        return Ok(());
    }
    let parts = parse_relative_components(rom_path).map_err(|e| DownloadError::Place(e.to_string()))?;
    let parent = parts[..parts.len().saturating_sub(1)].join("/");
    t.fs.mkdir(handle, &parent).map_err(|e| DownloadError::Place(e.to_string()))
}

fn part_of(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    dest.with_file_name(name)
}

/// Removes `part` (a link itself, never what it leads to); a folder there is left.
fn remove_part(part: &Path) -> io::Result<()> {
    match fs::symlink_metadata(part) {
        Ok(meta) if meta.is_dir() => Err(io::Error::other(format!("a folder named {} is in the way", part.display()))),
        Ok(_) => fs::remove_file(part),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

struct PartGuard(Option<PathBuf>);

impl Drop for PartGuard {
    fn drop(&mut self) {
        if let Some(part) = self.0.take() {
            if let Err(e) = remove_part(&part) {
                log::warn!("removing the partial download {}: {e}", part.display());
            }
        }
    }
}

fn create_part(part: &Path) -> io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(crate::fs_broker::o_nofollow()).mode(0o644);
    }
    opts.open(part)
}

// Reads `body` on a background thread so `write_file` can poll cancellation and stall timeouts
// (ureq has no per-read timeout on streaming bodies).
fn read_ahead(mut body: Box<dyn Read + Send>) -> io::Result<Receiver<io::Result<Vec<u8>>>> {
    let (tx, rx) = sync_channel(READ_AHEAD);
    std::thread::Builder::new().name("ext-rom-download".into()).spawn(move || loop {
        let mut buf = vec![0u8; CHUNK];
        let chunk = match body.read(&mut buf) {
            Ok(n) => {
                buf.truncate(n);
                Ok(buf)
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => Err(e),
        };
        let last = !chunk.as_ref().is_ok_and(|c| !c.is_empty());
        if tx.send(chunk).is_err() || last {
            return;
        }
    })?;
    Ok(rx)
}

fn write_file(
    stream: HttpStream,
    dest: &Path,
    total: Option<u64>,
    sha256: Option<&str>,
    cancel: &Cancel,
    stall: Duration,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), DownloadError> {
    let disk = |e: io::Error| DownloadError::Disk(e.to_string());
    let part = part_of(dest);
    // A stale one of an earlier failure is replaced.
    remove_part(&part).map_err(disk)?;
    let mut file = create_part(&part).map_err(disk)?;
    let mut guard = PartGuard(Some(part.clone()));
    let mut hasher = sha256.map(|_| Sha256::new());
    let HttpStream { length, url, body, .. } = stream;
    let chunks = read_ahead(body).map_err(disk)?;
    let started = Instant::now();
    let mut last = started;
    let mut heard = started;
    let mut done = 0u64;
    progress(DownloadProgress { done, total, elapsed: Duration::ZERO });
    loop {
        if cancel.is_requested() {
            return Err(DownloadError::Cancelled);
        }
        let chunk = match chunks.recv_timeout(CANCEL_POLL) {
            Ok(Ok(chunk)) => chunk,
            Ok(Err(e)) => {
                return Err(match length {
                    Some(expected) if e.kind() == io::ErrorKind::UnexpectedEof => DownloadError::Incomplete { got: done, expected },
                    _ => DownloadError::Network(scrub(&format!("{url}: {e}"))),
                });
            }
            Err(RecvTimeoutError::Timeout) if heard.elapsed() >= stall => {
                return Err(DownloadError::Stalled { secs: stall.as_secs() });
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(DownloadError::Network(format!("{url}: the download stopped"))),
        };
        if chunk.is_empty() {
            break;
        }
        heard = Instant::now();
        file.write_all(&chunk).map_err(disk)?;
        if let Some(h) = hasher.as_mut() {
            h.update(&chunk);
        }
        done += chunk.len() as u64;
        if last.elapsed() >= REPORT_EVERY {
            last = Instant::now();
            progress(DownloadProgress { done, total: total.map(|t| t.max(done)), elapsed: started.elapsed() });
        }
    }
    if let Some(expected) = length.filter(|len| done < *len) {
        return Err(DownloadError::Incomplete { got: done, expected });
    }
    if let (Some(h), Some(want)) = (hasher, sha256) {
        let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !got.eq_ignore_ascii_case(want) {
            return Err(DownloadError::Checksum);
        }
    }
    file.sync_all().map_err(disk)?;
    drop(file);
    if cancel.is_requested() {
        return Err(DownloadError::Cancelled);
    }
    fs::rename(&part, dest).map_err(disk)?;
    guard.0 = None;
    progress(DownloadProgress { done, total: Some(done), elapsed: started.elapsed() });
    Ok(())
}

#[cfg(test)]
#[path = "store_download_tests.rs"]
mod tests;
