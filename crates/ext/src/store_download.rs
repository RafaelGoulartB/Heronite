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

/// How often the progress is reported, at most.
const REPORT_EVERY: Duration = Duration::from_millis(250);
const CHUNK: usize = 256 * 1024;
/// A download whose server sends nothing for this long fails: a connection
/// that went quiet (a server asleep, a peer gone) may never end on its own,
/// and the queue's one worker would wait for it.
pub(crate) const STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// How often a download that waits for its server sees whether it was cancelled.
const CANCEL_POLL: Duration = Duration::from_millis(250);
/// Chunks read ahead of the writes.
const READ_AHEAD: usize = 4;

/// What a download of one extension uses of it: its manifest, grants, folders,
/// brokers and secrets ([`Self::of`] an extension that runs).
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

/// Why a download did not end with the file in place. None of them holds the
/// secret's value; addresses are [`shown`] (no query).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// Cancelled (or paused). PC packages with a digest can be resumed.
    Cancelled,
    /// The plan is not a `download` one, or no longer a valid one (the
    /// manifest's `[library] install`, a field): for the extension's developer.
    Plan(String),
    /// The secret the plan's `auth` names is not set.
    SecretMissing(String),
    /// The secret could not be read from the keyring, or cannot be sent in a header.
    SecretUnusable(String),
    /// The address is neither on a local origin the user granted nor on a host
    /// the extension may reach: nothing was sent.
    NotAllowed(String),
    /// The ROM's folder was granted read-only (or is not a folder).
    ReadOnly,
    /// The ROM's place is not inside the folder any more (the folder was
    /// revoked, a link is on the way, a folder is in its place).
    Place(String),
    /// The server answered this status.
    Status(u16),
    /// The connection failed or was refused by the broker's rules.
    Network(String),
    /// The extension's rate left no room for the request in time: try again later.
    RateLimited,
    /// The file is larger than the room left on the folder's disk.
    NoSpace { needed: u64, free: u64 },
    /// The server closed the connection before the length it announced.
    Incomplete { got: u64, expected: u64 },
    /// The server sent nothing for `secs` seconds.
    Stalled { secs: u64 },
    /// The file is not the one the plan's `sha256` names.
    Checksum,
    /// Writing the file failed.
    Disk(String),
}

/// A progress report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DownloadProgress {
    pub done: u64,
    /// The server's length, else the plan's `size`.
    pub total: Option<u64>,
    pub elapsed: Duration,
}

/// Downloads the file of the `download` plan `plan` to `rom_path` in the
/// granted folder `handle_id` (the entry's `emulator` launch): through
/// `<file>.part`, checked against the plan's `sha256` when it has one, then
/// put in place. On any failure or cancel the `.part` is removed and the file
/// that was there is untouched. Answers where the file is.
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

/// Removes the downloaded file `rom_path` of the granted folder `handle_id`
/// (and a `.part` left beside it), never through a link: what Uninstall does
/// for a store ROM Heronite can download again. `false` when it was not there.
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

/// Where `rom_path` of `handle` is, checked as `store.sync` checks it, in a
/// folder granted read-write; a folder in its place is refused.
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

/// The header `auth` names, its value read from the keyring now (the caller
/// drops it once the request is sent).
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

/// Sends the request through the extension's local broker when `url` is on
/// one of its granted local origins, else through its public one when the
/// address is a host it may reach; else nothing is sent. `whole` as for
/// [`PublicHttpBroker::open_stream`].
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

/// The largest cover Heronite keeps.
pub const MAX_COVER_BYTES: u64 = 4 * 1024 * 1024;
/// The folder of an extension's data folder its fetched covers are in.
pub const COVERS_DIR: &str = "covers";
/// The most a cover's request may take, its body included.
const COVER_TIMEOUT: Duration = Duration::from_secs(30);
/// The file types a cover may be, by their first bytes.
const COVER_TYPES: [&str; 5] = ["png", "jpg", "webp", "gif", "jxl"];

/// Why a cover was not fetched (for the log: addresses [`shown`], no secret).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverError {
    /// As for a download (never [`DownloadError::Cancelled`], `ReadOnly`, `Place`, `NoSpace` or `Checksum`).
    Fetch(DownloadError),
    /// Larger than [`MAX_COVER_BYTES`].
    TooLarge,
    /// Not a PNG, JPEG, WebP, GIF or JPEG XL picture.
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
            Self::NotAnImage => write!(f, "the answer is not a PNG, JPEG, WebP, GIF or JPEG XL picture"),
        }
    }
}

/// The name of the cover file of the game `app_name` from `url`, without its
/// extension: a changed address is another file, an unchanged one the same.
pub fn cover_stem(app_name: &str, url: &str) -> String {
    let digest = Sha256::digest(url.trim().as_bytes());
    let short: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("{app_name}-{short}")
}

/// The cover file `stem` ([`cover_stem`]) in `dir`, when it was fetched already.
pub fn existing_cover(dir: &Path, stem: &str) -> Option<PathBuf> {
    COVER_TYPES.iter().map(|ext| dir.join(format!("{stem}.{ext}"))).find(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
}

/// The file type of a picture by its first bytes, if it is one a cover may be.
pub(crate) fn picture_type(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if head.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if head.len() >= 12 && head.starts_with(b"RIFF") && &head[8..12] == b"WEBP" {
        Some("webp")
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some("gif")
    } else if heronite_images::is_jxl(head) {
        Some("jxl")
    } else {
        None
    }
}

/// Fetches `cover` into `dir` as `<stem>.<type>` (through `<file>.part`):
/// through the extension's brokers as [`download_rom`] does, the token its
/// `auth` names read now and sent only to the cover's origin. At most
/// [`MAX_COVER_BYTES`], and only a PNG, JPEG, WebP, GIF or JPEG XL picture. Answers
/// where the file is.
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
    if kind == "jxl" {
        heronite_images::validate_jxl(bytes.as_slice()).map_err(|_| CoverError::NotAnImage)?;
    }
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

/// Makes the folders of `rom_path` that are not there yet, inside the grant.
fn make_parent(t: &DownloadTarget<'_>, handle: &HandleId, rom_path: &str, dest: &Path) -> Result<(), DownloadError> {
    if dest.parent().is_some_and(Path::is_dir) {
        return Ok(());
    }
    let parts = parse_relative_components(rom_path).map_err(|e| DownloadError::Place(e.to_string()))?;
    let parent = parts[..parts.len().saturating_sub(1)].join("/");
    t.fs.mkdir(handle, &parent).map_err(|e| DownloadError::Place(e.to_string()))
}

pub(crate) fn part_of(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    dest.with_file_name(name)
}

/// Removes `part` (a link itself, never what it leads to); a folder there is left.
pub(crate) fn remove_part(part: &Path) -> io::Result<()> {
    match fs::symlink_metadata(part) {
        Ok(meta) if meta.is_dir() => Err(io::Error::other(format!("a folder named {} is in the way", part.display()))),
        Ok(_) => fs::remove_file(part),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Removes the `.part` when dropped, unless it became the file.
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

/// Reads `body` on a thread of its own, in chunks, into a channel that holds
/// [`READ_AHEAD`] of them; an empty chunk is the end. A read that blocks
/// (ureq has no timeout between two reads) then holds only that thread,
/// which never touches the file: the download sees its cancel and a server
/// that went quiet meanwhile. The thread ends at its next read once nobody
/// waits for it.
fn read_ahead(mut body: Box<dyn Read + Send>) -> io::Result<Receiver<io::Result<Vec<u8>>>> {
    let (tx, rx) = sync_channel(READ_AHEAD);
    std::thread::Builder::new().name("ext-store-download".into()).spawn(move || loop {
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
    write_from(stream, dest, total, sha256, cancel, stall, progress, None)
}

/// Additional checks for a PC package in the app's private staging folder.
/// A ROM in a user-granted folder always starts with a new file.
pub(crate) struct PackageTransfer<'a> {
    pub offset: u64,
    pub max_bytes: u64,
    pub free: Option<u64>,
    pub allowed: &'a dyn Fn() -> bool,
}

fn disk(e: io::Error) -> DownloadError {
    DownloadError::Disk(e.to_string())
}

/// Read exactly the bounded prefix from a regular staging file. When resuming,
/// writes continue on the same handle, at the first missing byte.
pub(crate) fn hash_prefix(
    path: &Path,
    len: u64,
    writable: bool,
    cancel: &Cancel,
    allowed: &dyn Fn() -> bool,
) -> Result<(fs::File, Sha256), DownloadError> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(writable);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(crate::fs_broker::o_nofollow());
    }
    let mut file = opts.open(path).map_err(disk)?;
    let meta = file.metadata().map_err(disk)?;
    if !meta.is_file() || meta.len() != len {
        return Err(DownloadError::Checksum);
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut remaining = len;
    let mut checked_at = Instant::now();
    while remaining > 0 {
        if cancel.is_requested() {
            return Err(DownloadError::Cancelled);
        }
        if remaining == len || checked_at.elapsed() >= CANCEL_POLL {
            if !allowed() {
                return Err(DownloadError::NotAllowed(String::new()));
            }
            checked_at = Instant::now();
        }
        let n = remaining.min(CHUNK as u64) as usize;
        file.read_exact(&mut buf[..n]).map_err(disk)?;
        hash.update(&buf[..n]);
        remaining -= n as u64;
    }
    if file.metadata().map_err(disk)?.len() != len {
        return Err(DownloadError::Checksum);
    }
    Ok((file, hash))
}

pub(crate) fn matches_digest(hash: Sha256, expected: &str) -> bool {
    format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected)
}

pub(crate) fn write_from(
    stream: HttpStream,
    dest: &Path,
    total: Option<u64>,
    sha256: Option<&str>,
    cancel: &Cancel,
    stall: Duration,
    progress: &mut dyn FnMut(DownloadProgress),
    package: Option<PackageTransfer<'_>>,
) -> Result<(), DownloadError> {
    let part = part_of(dest);
    let offset = package.as_ref().map_or(0, |p| p.offset);
    let mut guard = PartGuard(None);
    let (mut file, hasher) = if offset == 0 {
        remove_part(&part).map_err(disk)?;
        (create_part(&part).map_err(disk)?, sha256.map(|_| Sha256::new()))
    } else {
        let p = package.as_ref().ok_or(DownloadError::Checksum)?;
        if sha256.is_none() || offset > p.max_bytes || total.is_some_and(|len| offset >= len) {
            let _ = remove_part(&part);
            return Err(DownloadError::Checksum);
        }
        let (file, hash) = hash_prefix(&part, offset, true, cancel, p.allowed).inspect_err(|e| {
            if !matches!(e, DownloadError::Cancelled) || !(p.allowed)() {
                let _ = remove_part(&part);
            }
        })?;
        (file, Some(hash))
    };
    guard.0 = Some(part.clone());
    let result = receive_file(stream, &mut file, total, sha256, hasher, cancel, stall, progress, package.as_ref());
    drop(file);
    let report = result.inspect_err(|e| {
        // Only a fresh digest on the next attempt can authenticate these bytes.
        let interrupted = matches!(e, DownloadError::Cancelled | DownloadError::Network(_) | DownloadError::Stalled { .. })
            || matches!(e, DownloadError::Incomplete { got, expected } if got < expected);
        if interrupted && sha256.is_some() && package.is_some_and(|p| (p.allowed)()) {
            guard.0 = None;
        }
    })?;
    fs::rename(&part, dest).map_err(disk)?;
    guard.0 = None;
    progress(report);
    Ok(())
}

fn receive_file(
    stream: HttpStream,
    file: &mut fs::File,
    total: Option<u64>,
    sha256: Option<&str>,
    mut hasher: Option<Sha256>,
    cancel: &Cancel,
    stall: Duration,
    progress: &mut dyn FnMut(DownloadProgress),
    package: Option<&PackageTransfer<'_>>,
) -> Result<DownloadProgress, DownloadError> {
    let offset = package.map_or(0, |p| p.offset);
    let mut checked_at: Option<Instant> = None;
    let mut check = |committing: bool| {
        if cancel.is_requested() {
            return Err(DownloadError::Cancelled);
        }
        if let Some(p) = &package {
            // The live grant check takes locks and parses the hosts. Bound
            // its frequency, but always check before publishing the file.
            if committing || checked_at.is_none_or(|t| t.elapsed() >= CANCEL_POLL) {
                if !(p.allowed)() {
                    return Err(DownloadError::NotAllowed(String::new()));
                }
                checked_at = Some(Instant::now());
            }
        }
        Ok(())
    };
    let HttpStream { length, url, body, .. } = stream;
    let length = if package.is_some() { total } else { length };
    let chunks = read_ahead(body).map_err(disk)?;
    let started = Instant::now();
    let mut last = started;
    let mut heard = started;
    let mut done = offset;
    progress(DownloadProgress { done, total, elapsed: Duration::ZERO });
    loop {
        check(false)?;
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
        if let Some(p) = &package {
            let next = done.saturating_add(chunk.len() as u64);
            if next > p.max_bytes || total.is_some_and(|len| next > len) {
                return Err(DownloadError::Incomplete { got: next, expected: total.unwrap_or(p.max_bytes) });
            }
            if let Some(free) = p.free.filter(|free| next - offset > *free) {
                return Err(DownloadError::NoSpace { needed: next - offset, free });
            }
        }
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
    if package.is_some() && done == 0 {
        return Err(DownloadError::Incomplete { got: 0, expected: 1 });
    }
    if let Some(expected) = length.filter(|len| done < *len) {
        return Err(DownloadError::Incomplete { got: done, expected });
    }
    if let (Some(h), Some(want)) = (hasher, sha256) {
        if !matches_digest(h, want) {
            return Err(DownloadError::Checksum);
        }
    }
    if package.is_some() && file.metadata().map_err(disk)?.len() != done {
        return Err(DownloadError::Checksum);
    }
    file.sync_all().map_err(disk)?;
    check(true)?;
    Ok(DownloadProgress { done, total: Some(done), elapsed: started.elapsed() })
}

#[cfg(test)]
#[path = "store_download_tests.rs"]
mod tests;
