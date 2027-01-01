//! A PC install resolves an ephemeral address for the selected platform when
//! the queue runs. Neither that address nor any other resolver data belongs
//! in the queue, the library, or an error.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use heronite_data::proc::Cancel;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::manifest::InstallMethod;
use crate::net_broker::HttpStream;
use crate::store_download::{hash_prefix, matches_digest, part_of, remove_part, write_from, DownloadError, PackageTransfer, STALL_TIMEOUT};
use crate::store_sync::{handoff_uri, pc_platform, safe_https};
use crate::{ExtManager, ExtRuntimeContext, InvokeOptions};

pub(crate) const RESOLVE_INSTALL: &str = "onResolveInstall";
// Match the largest input the PC installer can unpack.
const MAX_PACKAGE_BYTES: u64 = 128 << 30;
const INVALID: &str = "The store returned an invalid download.";
const DISABLED: &str = "The store is disabled or no longer has permission to install this game.";
const CANCELLED: &str = "cancelled";
const DISK: &str = "The game download could not be written to disk.";
const NO_SPACE: &str = "There is not enough free space for the game download.";
const RANGE: &str = "The server returned an invalid download range.";
const SIZE: &str = "The game download does not match the expected size.";

/// The only resolver fields passed on to the installer. The executable is a
/// relative suggestion. The installer must still check the extracted file.
#[derive(Debug, PartialEq, Eq)]
pub struct Package {
    pub format: String,
    pub executable: Option<String>,
}

// Deliberately neither Debug nor Serialize. An address may be signed in its
// path, in its query, or both.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolution {
    url: String,
    format: String,
    size: Option<u64>,
    sha256: Option<String>,
    executable: Option<String>,
}

fn resolution(value: Value) -> Result<Resolution, &'static str> {
    let fields = value.as_object().ok_or(INVALID)?;
    if fields.len() == 1 {
        return Err(match value.get("error").and_then(Value::as_str) {
            Some("unavailable") => "The store has no download for this game on the selected platform.",
            Some("expired") => "The store session expired. Sign in again to download the game.",
            Some("failed") => "The store could not resolve the game download.",
            _ => INVALID,
        });
    }
    if fields.values().any(Value::is_null) {
        return Err(INVALID);
    }
    let r: Resolution = serde_json::from_value(value).map_err(|_| INVALID)?;
    if r.url.len() > 16 * 1024
        || !safe_https(&r.url)
        || !matches!(r.format.as_str(), "zip" | "tar" | "installer")
        || r.size.is_some_and(|n| !(1..=MAX_PACKAGE_BYTES).contains(&n))
        || r.sha256.as_ref().is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(INVALID);
    }
    if let Some(path) = &r.executable {
        if path.len() > 1024
            || heronite_package::id::check_text("executable", path, 1024, false).is_err()
            || !crate::fs_broker::parse_relative_components(path)
                .is_ok_and(|parts| (1..=32).contains(&parts.len()) && parts.iter().all(|p| p.len() <= 255) && parts.join("/") == *path)
        {
            return Err(INVALID);
        }
    }
    Ok(r)
}

fn active_store(manager: &ExtManager, ext_id: &str, method: InstallMethod) -> Option<Arc<ExtRuntimeContext>> {
    let ctx = manager.broker().context(ext_id)?;
    let m = &ctx.manifest;
    (manager.supervisor().is_registered(ext_id)
        && !manager.supervisor().is_stopped(ext_id)
        && m.permissions.library.store
        && (!m.permissions.covers_optional("library.store") || ctx.grants.is_optional_approved("library.store"))
        && m.library.as_ref().is_some_and(|l| l.install.contains(&method)))
    .then_some(ctx)
}

/// Recheck a stored link at the time the user wants to open it.
pub fn handoff_allowed(manager: &ExtManager, ext_id: &str, uri: &str) -> bool {
    handoff_uri(uri) && active_store(manager, ext_id, InstallMethod::Handoff).is_some_and(|ctx| ctx.public_http.store_host_allowed(uri))
}

/// Whether the active store can still offer a PC download. The resolved
/// address is checked separately when the download starts.
pub fn download_allowed(manager: &ExtManager, ext_id: &str) -> bool {
    active_store(manager, ext_id, InstallMethod::PcDownload).is_some()
}

/// Resolves and downloads one PC package to an app-owned file in a private
/// staging directory. Reuse the directory and filename after a pause. Only
/// checksummed downloads can reuse a prefix or a complete package. The caller owns cleanup of
/// the directory when the job is discarded.
pub fn download(
    manager: &ExtManager,
    ext_id: &str,
    store_game_id: &str,
    platform: &str,
    file: &Path,
    cancel: &Cancel,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<Package, String> {
    if cancel.is_requested() {
        return Err(CANCELLED.into());
    }
    if !pc_platform(platform) || store_game_id.trim().is_empty() {
        return Err("Invalid game or download platform.".into());
    }
    let ctx = active_store(manager, ext_id, InstallMethod::PcDownload).ok_or_else(|| discard_disabled(file))?;
    let args = json!({ "storeGameId": store_game_id, "platform": platform });
    let answer = manager.supervisor().invoke_cancellable(ext_id, RESOLVE_INSTALL, args, InvokeOptions::job(), cancel);
    if cancel.is_requested() {
        return Err(CANCELLED.into());
    }
    let resolved = resolution(answer.map_err(|_| "The store could not resolve the game download.")?)?;
    // An update, disable or grant revocation during resolution invalidates
    // this job, even if another extension instance now has the same ID.
    let active = || {
        active_store(manager, ext_id, InstallMethod::PcDownload).is_some_and(|live| Arc::ptr_eq(&ctx, &live))
            && ctx.public_http.store_host_allowed(&resolved.url)
    };
    if !active() {
        return Err(discard_disabled(file).into());
    }
    transfer(
        &resolved,
        file,
        cancel,
        progress,
        |offset| ctx.public_http.open_package(&resolved.url, offset, &|| !cancel.is_requested() && active()),
        &|origin| active() && ctx.public_http.store_host_allowed(origin),
    )
    .map_err(|e| if cancel.is_requested() { CANCELLED } else { e })?;
    Ok(Package { format: resolved.format, executable: resolved.executable })
}

fn discard_disabled(file: &Path) -> &'static str {
    let _ = remove_part(file);
    let _ = remove_part(&part_of(file));
    DISABLED
}

/// A partial response must cover exactly the rest of this representation.
/// A server that ignores Range may send a normal 200 to start over.
fn response_size(stream: &HttpStream, range: Option<&str>, requested: u64, size: Option<u64>) -> Result<(u64, Option<u64>), &'static str> {
    let (offset, total) = match stream.status {
        200 if range.is_none() => (0, stream.length.or(size)),
        206 if requested > 0 => {
            let (span, total) = range.and_then(|r| r.strip_prefix("bytes ")).and_then(|r| r.split_once('/')).ok_or(RANGE)?;
            let (start, end) = span.split_once('-').ok_or(RANGE)?;
            let number = |s: &str| {
                if !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(RANGE);
                }
                s.parse::<u64>().map_err(|_| RANGE)
            };
            let (start, end, total) = (number(start)?, number(end)?, number(total)?);
            if start != requested || start > end || end.checked_add(1) != Some(total) || stream.length.is_some_and(|n| n != total - start) {
                return Err(RANGE);
            }
            (start, Some(total))
        }
        200 | 206 => return Err(RANGE),
        401 | 403 => return Err("The download was denied or expired. Sign in to the store and try again."),
        _ => return Err("The server did not provide the game download."),
    };
    if total.is_some_and(|n| !(1..=MAX_PACKAGE_BYTES).contains(&n) || size.is_some_and(|s| s != n)) {
        return Err(SIZE);
    }
    Ok((offset, total))
}

fn transfer_error(error: DownloadError) -> &'static str {
    match error {
        DownloadError::Cancelled => CANCELLED,
        DownloadError::NotAllowed(_) => DISABLED,
        DownloadError::Checksum => "The game download failed its SHA-256 check.",
        DownloadError::Incomplete { .. } => SIZE,
        DownloadError::Stalled { .. } => "The download server stopped responding.",
        DownloadError::NoSpace { .. } => NO_SPACE,
        DownloadError::Disk(_) => DISK,
        _ => "The game download was interrupted.",
    }
}

/// A completed package can survive a pause during extraction. Only the new
/// resolver's digest can authenticate it, even when its length is unchanged.
fn reuse(
    resolved: &Resolution,
    file: &Path,
    cancel: &Cancel,
    progress: &mut dyn FnMut(u64, Option<u64>),
    allowed: &dyn Fn() -> bool,
) -> Result<bool, &'static str> {
    let part = part_of(file);
    for path in [file, part.as_path()] {
        let Ok(meta) = fs::symlink_metadata(path) else { continue };
        let len = meta.len();
        let limit = resolved.size.unwrap_or(MAX_PACKAGE_BYTES);
        if let Some(digest) = resolved.sha256.as_deref().filter(|_| meta.is_file() && (1..=limit).contains(&len)) {
            if path == part && len < limit {
                // A prefix will be hashed on its open handle before appending.
                continue;
            }
            if resolved.size.is_none_or(|size| size == len) {
                let (_, hash) = hash_prefix(path, len, false, cancel, allowed).map_err(transfer_error)?;
                if matches_digest(hash, digest) {
                    if cancel.is_requested() {
                        return Err(CANCELLED);
                    }
                    if !allowed() {
                        return Err(DISABLED);
                    }
                    if path == part {
                        fs::rename(&part, file).map_err(|_| DISK)?;
                    } else {
                        remove_part(&part).map_err(|_| DISK)?;
                    }
                    progress(len, Some(len));
                    return Ok(true);
                }
            }
        }
        remove_part(path).map_err(|_| DISK)?;
    }
    Ok(false)
}

fn transfer(
    resolved: &Resolution,
    file: &Path,
    cancel: &Cancel,
    progress: &mut dyn FnMut(u64, Option<u64>),
    mut open: impl FnMut(u64) -> Result<(HttpStream, Option<String>), &'static str>,
    allowed: &dyn Fn(&str) -> bool,
) -> Result<(), &'static str> {
    let part = part_of(file);
    let active = || allowed(&resolved.url);
    if !active() {
        return Err(discard_disabled(file));
    }
    if reuse(resolved, file, cancel, progress, &active).map_err(|e| if e == DISABLED { discard_disabled(file) } else { e })? {
        return Ok(());
    }
    let mut requested = fs::symlink_metadata(&part)
        .ok()
        .filter(|m| m.is_file() && resolved.sha256.is_some() && m.len() < resolved.size.unwrap_or(MAX_PACKAGE_BYTES))
        .map_or(0, |m| m.len());
    if requested == 0 {
        remove_part(&part).map_err(|_| DISK)?;
    }
    let (mut stream, mut range) = open(requested).map_err(|e| if active() { e } else { discard_disabled(file) })?;
    if requested > 0 && stream.status == 416 {
        drop(stream);
        remove_part(&part).map_err(|_| DISK)?;
        requested = 0;
        (stream, range) = open(0)?;
    }
    if cancel.is_requested() {
        return Err(CANCELLED);
    }
    let (offset, total) = response_size(&stream, range.as_deref(), requested, resolved.size).inspect_err(|_| {
        if !matches!(stream.status, 408 | 429 | 500..=599) || !allowed(&stream.url) {
            let _ = remove_part(&part);
        }
    })?;
    if offset == 0 && requested > 0 {
        remove_part(&part).map_err(|_| DISK)?;
    }
    let free = file.parent().and_then(heronite_platform::fs::disk_space).map(|(_, free)| free);
    if total.zip(free).is_some_and(|(size, free)| size - offset > free) {
        return Err(NO_SPACE);
    }
    let origin = stream.url.clone();
    let package = PackageTransfer { offset, max_bytes: MAX_PACKAGE_BYTES, free, allowed: &|| allowed(&origin) };
    write_from(stream, file, total, resolved.sha256.as_deref(), cancel, STALL_TIMEOUT, &mut |p| progress(p.done, p.total), Some(package))
        .map_err(transfer_error)
}

#[cfg(test)]
#[path = "store_pc_tests.rs"]
mod tests;
