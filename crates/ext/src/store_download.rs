//! A store extension's `download` install plan, carried out by Heronite (not
//! by the extension's script, whose answers are capped): one file from the
//! extension's own server, through its network brokers, into the ROM's place
//! in a folder the user granted it read-write. The token the plan names is
//! read from the keyring here, sent only to the plan's origin, and never
//! written anywhere.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use heronite_data::proc::Cancel;
use heronite_package::net::{scrub, shown};
use sha2::{Digest, Sha256};

use crate::broker::ExtRuntimeContext;
use crate::fs_broker::{parse_relative_components, ConfinedFsBroker};
use crate::manifest::{FileAccess, InstallMethod, Manifest, PickKind};
use crate::net_broker::{HttpStream, LocalHttpBroker, LocalHttpError, OriginHeader, PublicHttpBroker};
use crate::permissions::{origin_of, GrantStore, HandleId};
use crate::storage::ExtSettingsStore;
use crate::store_sync::{check_download_fields, InstallPlan};

/// How often the progress is reported, at most.
const REPORT_EVERY: Duration = Duration::from_millis(250);
const CHUNK: usize = 256 * 1024;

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
    /// Cancelled (or paused): the partial file is gone.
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
    /// The file is larger than the room left on the folder's disk.
    NoSpace { needed: u64, free: u64 },
    /// The server closed the connection before the length it announced.
    Incomplete { got: u64, expected: u64 },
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
    let header = match auth {
        Some(auth) => {
            let value = match t.settings.get_secret(&auth.secret) {
                Ok(Some(value)) => value,
                Ok(None) => return Err(DownloadError::SecretMissing(auth.secret.clone())),
                Err(_) => return Err(DownloadError::SecretUnusable(auth.secret.clone())),
            };
            if value.is_empty() || !value.bytes().all(|b| b == b'\t' || (b' '..=b'~').contains(&b) || b >= 0x80) {
                return Err(DownloadError::SecretUnusable(auth.secret.clone()));
            }
            Some((auth.header_name().to_owned(), auth.header_value(&value)))
        }
        None => None,
    };
    let origin_header = header.as_ref().map(|(name, value)| OriginHeader { name, value });
    if cancel.is_requested() {
        return Err(DownloadError::Cancelled);
    }
    let stream = open(t, url, origin_header)?;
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
    write_file(stream, &dest, total, sha256.as_deref(), cancel, progress)?;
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

/// Sends the request through the extension's local broker when `url` is on
/// one of its granted local origins, else through its public one when the
/// address is a host it may reach; else nothing is sent.
fn open(t: &DownloadTarget<'_>, url: &str, auth: Option<OriginHeader<'_>>) -> Result<HttpStream, DownloadError> {
    let local = origin_of(url).ok().is_some_and(|o| t.grants.local_origin(&o).is_some());
    if local {
        return t.local.open_stream(url, auth).map_err(|e| match e {
            LocalHttpError::NotPermitted(_) | LocalHttpError::OriginNotGranted(_) => DownloadError::NotAllowed(shown(url)),
            other => DownloadError::Network(scrub(&other.to_string())),
        });
    }
    if t.public.check_url(url).is_err() {
        return Err(DownloadError::NotAllowed(shown(url)));
    }
    t.public.open_stream(url, auth).map_err(|e| DownloadError::Network(scrub(&e)))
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

fn write_file(
    mut stream: HttpStream,
    dest: &Path,
    total: Option<u64>,
    sha256: Option<&str>,
    cancel: &Cancel,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), DownloadError> {
    let disk = |e: io::Error| DownloadError::Disk(e.to_string());
    let part = part_of(dest);
    // A stale one of an earlier failure is replaced.
    remove_part(&part).map_err(disk)?;
    let mut file = create_part(&part).map_err(disk)?;
    let mut guard = PartGuard(Some(part.clone()));
    let mut hasher = sha256.map(|_| Sha256::new());
    let mut buf = vec![0u8; CHUNK];
    let started = Instant::now();
    let mut last = started;
    let mut done = 0u64;
    progress(DownloadProgress { done, total, elapsed: Duration::ZERO });
    loop {
        if cancel.is_requested() {
            return Err(DownloadError::Cancelled);
        }
        let n = match stream.body.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(match stream.length {
                    Some(expected) if e.kind() == io::ErrorKind::UnexpectedEof => DownloadError::Incomplete { got: done, expected },
                    _ => DownloadError::Network(scrub(&format!("{}: {e}", stream.url))),
                });
            }
        };
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(disk)?;
        if let Some(h) = hasher.as_mut() {
            h.update(&buf[..n]);
        }
        done += n as u64;
        if last.elapsed() >= REPORT_EVERY {
            last = Instant::now();
            progress(DownloadProgress { done, total: total.map(|t| t.max(done)), elapsed: started.elapsed() });
        }
    }
    if let Some(expected) = stream.length.filter(|len| done < *len) {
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
