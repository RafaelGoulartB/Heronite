//! Confined filesystem broker for general extensions.
//!
//! Every operation operates ONLY on a [`HandleId`] previously granted by the user
//! in [`GrantStore`] — never on arbitrary paths. Every relative path is validated
//! component-by-component to prevent `..` traversal, absolute paths, NUL bytes,
//! Windows reserved names, and symlink escapes (including `O_NOFOLLOW` on Unix).
//!
//! Destructive or mutating operations (`move_dir`, `trash_path`, and overwriting
//! an existing file in `write_text`) additionally require an active, host-minted
//! [`UserGesture`] token via [`GestureGuard`], so background events, timers, and
//! URI handlers can never move, trash, or overwrite user files.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use heronite_package::id::is_windows_reserved;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::{FileAccess, PickKind};
use crate::permissions::{FileGrant, GrantStore, HandleId};
use crate::ExtError;

/// Maximum bytes read by `read_text` / `read_json` (4 MiB).
pub const MAX_READ_BYTES: usize = 4 * 1024 * 1024;
/// Maximum bytes written by `write_text` (16 MiB).
pub const MAX_WRITE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum traversal depth for `list`.
pub const MAX_LIST_DEPTH: usize = 6;
/// Maximum entries returned by `list`.
pub const MAX_LIST_ENTRIES: usize = 5000;
/// Traversal depth of `find_programs` when the script names none.
pub const DEFAULT_PROGRAM_DEPTH: usize = 4;
/// Maximum traversal depth for `find_programs`.
pub const MAX_PROGRAM_DEPTH: usize = 8;
/// Results of `find_programs` when the script names no `max`.
pub const DEFAULT_PROGRAM_RESULTS: usize = 256;
/// Maximum results of `find_programs`.
pub const MAX_PROGRAM_RESULTS: usize = 1000;
/// Default lifetime of a minted user gesture token.
pub const DEFAULT_GESTURE_TTL: Duration = Duration::from_secs(120);
/// How often a cross-device move reports while it copies (it also reports
/// each change of phase).
pub const MOVE_PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// What a cross-device move reads and writes at a time.
const MOVE_CHUNK_BYTES: usize = 1024 * 1024;
/// The error of a move whose cancel flag was raised.
pub const MOVE_CANCELLED: &str = "the move was cancelled";

// ---------------------------------------------------------------------------
// GestureGuard & UserGesture.

/// A host-minted token proving an action was initiated by an explicit user gesture
/// (clicking a menu item, button, or command — never a background event, timer, or URI).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UserGesture {
    id: u64,
    ext_id: String,
    /// The request it belongs to (`0`: the extension's, any request).
    invocation: u64,
    expires_at: Instant,
}

impl UserGesture {
    pub fn ext_id(&self) -> &str {
        &self.ext_id
    }

    /// The request the gesture was given to (`0`: none in particular).
    pub fn invocation(&self) -> u64 {
        self.invocation
    }

    pub fn is_valid_for(&self, ext_id: &str) -> bool {
        self.ext_id == ext_id && Instant::now() <= self.expires_at
    }
}

/// Tracks active user-gesture tokens. A token is given to one request
/// (an invocation, [`crate::supervisor::next_invocation`]) of one extension,
/// and only the host calls that request makes see it: another request of
/// the same extension, running at the same time or later, does not, and the
/// end of one request does not take another's gesture with it.
#[derive(Debug, Default)]
pub struct GestureGuard {
    next_id: AtomicU64,
    /// Tokens of the extension as a whole (older callers: [`Self::mint`]).
    active: Mutex<HashMap<String, UserGesture>>,
    /// Tokens of one request, by extension and invocation.
    per_invocation: Mutex<HashMap<(String, u64), UserGesture>>,
}

impl GestureGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mints and activates a user-gesture token for `ext_id`.
    pub fn mint(&self, ext_id: &str, ttl: Duration) -> UserGesture {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let token = UserGesture { id, ext_id: ext_id.to_owned(), invocation: 0, expires_at: Instant::now() + ttl };
        self.active.lock().insert(ext_id.to_owned(), token.clone());
        token
    }

    /// Mints a token for request `invocation` of `ext_id` only.
    pub fn mint_for(&self, ext_id: &str, invocation: u64, ttl: Duration) -> UserGesture {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let token = UserGesture { id, ext_id: ext_id.to_owned(), invocation, expires_at: Instant::now() + ttl };
        let mut map = self.per_invocation.lock();
        // Tokens nobody cleared (a request that never started) do not pile up.
        map.retain(|_, t| Instant::now() <= t.expires_at);
        map.insert((ext_id.to_owned(), invocation), token.clone());
        token
    }

    /// The unexpired token of request `invocation` of `ext_id`, if it has one.
    pub fn current_for(&self, ext_id: &str, invocation: u64) -> Option<UserGesture> {
        if invocation == 0 {
            return None;
        }
        let mut map = self.per_invocation.lock();
        let key = (ext_id.to_owned(), invocation);
        match map.get(&key) {
            Some(tok) if tok.is_valid_for(ext_id) => Some(tok.clone()),
            Some(_) => {
                map.remove(&key);
                None
            }
            None => None,
        }
    }

    /// Ends the token of request `invocation` of `ext_id`.
    pub fn clear_for(&self, ext_id: &str, invocation: u64) {
        self.per_invocation.lock().remove(&(ext_id.to_owned(), invocation));
    }

    /// Returns the currently active, unexpired gesture token for `ext_id`, if any.
    pub fn current(&self, ext_id: &str) -> Option<UserGesture> {
        let mut active = self.active.lock();
        match active.get(ext_id) {
            Some(tok) if tok.is_valid_for(ext_id) => Some(tok.clone()),
            Some(_) => {
                active.remove(ext_id);
                None
            }
            None => None,
        }
    }

    /// Revokes every gesture token of `ext_id`: its own and its requests'
    /// (when it is stopped or removed).
    pub fn clear(&self, ext_id: &str) {
        self.active.lock().remove(ext_id);
        self.per_invocation.lock().retain(|(id, _), _| id != ext_id);
    }

    /// Verifies that `gesture` is present and valid for `ext_id`.
    pub fn require<'a>(&self, ext_id: &str, gesture: Option<&'a UserGesture>, op: &str) -> Result<&'a UserGesture, ExtError> {
        match gesture {
            Some(g) if g.is_valid_for(ext_id) => Ok(g),
            _ => Err(ExtError::Permission(format!("{op} requires an active user gesture"))),
        }
    }
}

// ---------------------------------------------------------------------------
// Data types returned by filesystem operations.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListOptions {
    #[serde(default)]
    pub glob: Option<String>,
    #[serde(default = "default_list_depth")]
    pub depth: usize,
    #[serde(default = "default_list_max")]
    pub max: usize,
}

fn default_list_depth() -> usize {
    1
}

fn default_list_max() -> usize {
    500
}

impl Default for ListOptions {
    fn default() -> Self {
        Self { glob: None, depth: 1, max: 500 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsEntryKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsEntry {
    /// Forward-slash relative path inside the handle root.
    pub rel: String,
    pub name: String,
    pub kind: FsEntryKind,
    pub size: u64,
    pub modified_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsStat {
    pub rel: String,
    pub kind: FsEntryKind,
    pub size: u64,
    pub modified_at: Option<u64>,
}

/// Bytes of the disk a handle's root is on (`files.space`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsSpace {
    /// What this user may still write.
    pub free: u64,
    pub total: u64,
}

/// The step a directory move is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MovePhase {
    /// Counting what the source holds.
    Scanning,
    Copying,
    /// Checking the copy holds as many files and bytes as were copied.
    Verifying,
    /// Putting the copy in place and removing the source (no longer
    /// cancellable).
    Removing,
}

/// Where a cross-device directory move is. The totals are what the scan
/// found (`0` while scanning); `*_done` may pass them when the source grows
/// during the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveProgress {
    pub phase: MovePhase,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramCandidate {
    /// Relative path inside the handle root (forward slashes).
    pub rel: String,
    pub name: String,
    pub size: u64,
    pub depth: usize,
}

// ---------------------------------------------------------------------------
// ConfinedFsBroker.

/// Confined filesystem broker bound to one extension's [`GrantStore`].
pub struct ConfinedFsBroker {
    ext_id: String,
    grants: Arc<GrantStore>,
}

impl ConfinedFsBroker {
    pub fn new(ext_id: impl Into<String>, grants: Arc<GrantStore>) -> Self {
        Self { ext_id: ext_id.into(), grants }
    }

    /// Resolves `handle` and verifies it exists in [`GrantStore`].
    fn resolve_grant(&self, handle: &HandleId) -> Result<FileGrant, ExtError> {
        self.grants.handle(handle).ok_or_else(|| ExtError::Permission(format!("unknown or revoked file handle \"{handle}\"")))
    }

    /// Resolves `(handle, rel)` to a confined absolute path inside `handle`'s root.
    /// Rejects traversal, absolute paths, NUL bytes, Windows reserved names, and
    /// any symlink along the path (or escaping outside the canonicalized root).
    pub fn resolve_confined_path(&self, handle: &HandleId, rel: &str, must_exist: bool) -> Result<(FileGrant, PathBuf), ExtError> {
        let grant = self.resolve_grant(handle)?;
        let components = parse_relative_components(rel)?;
        if grant.kind == PickKind::File && !components.is_empty() {
            return Err(ExtError::Permission("cannot traverse inside a single-file handle".into()));
        }
        let root_canon = fs::canonicalize(&grant.path).map_err(|e| ExtError::Io(format!("handle root is not accessible: {e}")))?;

        let mut current = root_canon.clone();
        for (idx, comp) in components.iter().enumerate() {
            let next = current.join(comp);
            match fs::symlink_metadata(&next) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(ExtError::Permission(format!("symbolic links are refused: \"{comp}\"")));
                    }
                    let canon =
                        fs::canonicalize(&next).map_err(|e| ExtError::Io(format!("cannot resolve path component \"{comp}\": {e}")))?;
                    if !canon.starts_with(&root_canon) {
                        return Err(ExtError::Permission("path escapes granted folder".into()));
                    }
                    current = canon;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if must_exist {
                        return Err(ExtError::Io(format!("not found: {}", components.join("/"))));
                    }
                    // Remaining components do not exist yet; append them safely (already validated).
                    current = next;
                    for tail in &components[idx + 1..] {
                        current = current.join(tail);
                    }
                    return Ok((grant, current));
                }
                Err(e) => return Err(ExtError::Io(e.to_string())),
            }
        }

        if !current.starts_with(&root_canon) {
            return Err(ExtError::Permission("path escapes granted folder".into()));
        }
        Ok((grant, current))
    }

    /// Lists entries under `(handle, rel)` up to `opts.depth` (capped at [`MAX_LIST_DEPTH`])
    /// and `opts.max` (capped at [`MAX_LIST_ENTRIES`]), skipping symlinks.
    pub fn list(&self, handle: &HandleId, rel: &str, opts: ListOptions) -> Result<Vec<FsEntry>, ExtError> {
        let (grant, target) = self.resolve_confined_path(handle, rel, true)?;
        if grant.kind != PickKind::Folder || !target.is_dir() {
            return Err(ExtError::Permission("list requires a folder".into()));
        }
        let root_canon = fs::canonicalize(&grant.path)?;
        let max_depth = opts.depth.clamp(1, MAX_LIST_DEPTH);
        let max_entries = opts.max.clamp(1, MAX_LIST_ENTRIES);
        let matcher = opts.glob.as_deref().map(compile_glob).transpose()?;

        let mut out = Vec::new();
        walk_dir(&root_canon, &target, 1, max_depth, max_entries, matcher.as_ref(), &mut out)?;
        out.sort_by(|a, b| a.rel.cmp(&b.rel));
        Ok(out)
    }

    /// Returns metadata for `(handle, rel)`.
    pub fn stat(&self, handle: &HandleId, rel: &str) -> Result<FsStat, ExtError> {
        let (_grant, target) = self.resolve_confined_path(handle, rel, true)?;
        let meta = fs::symlink_metadata(&target)?;
        if meta.file_type().is_symlink() {
            return Err(ExtError::Permission("symbolic links are refused".into()));
        }
        let kind = if meta.is_dir() { FsEntryKind::Dir } else { FsEntryKind::File };
        Ok(FsStat {
            rel: normalize_rel_display(rel),
            kind,
            size: if kind == FsEntryKind::File { meta.len() } else { 0 },
            modified_at: modified_unix(&meta),
        })
    }

    /// Reads UTF-8 text from `(handle, rel)`, capped at [`MAX_READ_BYTES`] (4 MiB).
    pub fn read_text(&self, handle: &HandleId, rel: &str) -> Result<String, ExtError> {
        let (_grant, target) = self.resolve_confined_path(handle, rel, true)?;
        let meta = fs::symlink_metadata(&target)?;
        if meta.file_type().is_symlink() {
            return Err(ExtError::Permission("symbolic links are refused".into()));
        }
        if !meta.is_file() {
            return Err(ExtError::Io("target is not a regular file".into()));
        }
        if meta.len() as usize > MAX_READ_BYTES {
            return Err(ExtError::Quota(format!("file exceeds {MAX_READ_BYTES} byte read limit")));
        }
        let file = open_readonly_nofollow(&target)?;
        let mut buf = Vec::new();
        file.take(MAX_READ_BYTES as u64 + 1).read_to_end(&mut buf)?;
        if buf.len() > MAX_READ_BYTES {
            return Err(ExtError::Quota(format!("file exceeds {MAX_READ_BYTES} byte read limit")));
        }
        String::from_utf8(buf).map_err(|_| ExtError::Io("file is not valid UTF-8".into()))
    }

    /// Reads and parses JSON from `(handle, rel)`, capped at [`MAX_READ_BYTES`].
    pub fn read_json(&self, handle: &HandleId, rel: &str) -> Result<Value, ExtError> {
        let text = self.read_text(handle, rel)?;
        serde_json::from_str(&text).map_err(|e| ExtError::Io(format!("invalid JSON: {e}")))
    }

    /// Writes UTF-8 text to `(handle, rel)`.
    ///
    /// Requires `FileAccess::ReadWrite` and caps content at [`MAX_WRITE_BYTES`] (16 MiB).
    /// Create-only by default; overwriting an existing file requires `overwrite == true`
    /// AND an active [`UserGesture`] token.
    pub fn write_text(
        &self,
        handle: &HandleId,
        rel: &str,
        content: &str,
        overwrite: bool,
        gesture: Option<&UserGesture>,
    ) -> Result<usize, ExtError> {
        if content.len() > MAX_WRITE_BYTES {
            return Err(ExtError::Quota(format!("write exceeds {MAX_WRITE_BYTES} byte limit")));
        }
        let (grant, target) = self.resolve_confined_path(handle, rel, false)?;
        if grant.access != FileAccess::ReadWrite {
            return Err(ExtError::Permission("write_text requires read-write access on this handle".into()));
        }
        if target.exists() || fs::symlink_metadata(&target).is_ok() {
            let meta = fs::symlink_metadata(&target)?;
            if meta.file_type().is_symlink() {
                return Err(ExtError::Permission("refusing to write through a symbolic link".into()));
            }
            if !overwrite {
                return Err(ExtError::Permission("file already exists (overwrite not confirmed)".into()));
            }
            require_gesture(&self.ext_id, gesture, "overwriting an existing file")?;
        }
        if let Some(parent) = target.parent() {
            if !parent.is_dir() {
                return Err(ExtError::Io("parent folder does not exist".into()));
            }
        }
        let mut opts = OpenOptions::new();
        opts.write(true);
        if overwrite {
            opts.create(true).truncate(true);
        } else {
            opts.create_new(true);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc_o_nofollow());
        }
        let mut file = opts.open(&target)?;
        file.write_all(content.as_bytes())?;
        file.flush()?;
        Ok(content.len())
    }

    /// Creates a directory (and any missing confined parent segments) inside a `ReadWrite` handle.
    pub fn mkdir(&self, handle: &HandleId, rel: &str) -> Result<(), ExtError> {
        let (grant, target) = self.resolve_confined_path(handle, rel, false)?;
        if grant.kind != PickKind::Folder {
            return Err(ExtError::Permission("mkdir requires a folder handle".into()));
        }
        if grant.access != FileAccess::ReadWrite {
            return Err(ExtError::Permission("mkdir requires read-write access on this handle".into()));
        }
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() {
                return Err(ExtError::Permission("symbolic links are refused".into()));
            }
            if meta.is_dir() {
                return Ok(());
            }
            return Err(ExtError::Io("a file already exists at that path".into()));
        }
        fs::create_dir_all(&target)?;
        Ok(())
    }

    /// Free and total bytes of the disk `handle`'s root is on.
    pub fn space(&self, handle: &HandleId) -> Result<FsSpace, ExtError> {
        let grant = self.resolve_grant(handle)?;
        let root_canon = fs::canonicalize(&grant.path).map_err(|e| ExtError::Io(format!("handle root is not accessible: {e}")))?;
        // Windows asks the space of a folder, not of a file.
        let dir = if grant.kind == PickKind::File { root_canon.parent().unwrap_or(&root_canon) } else { &root_canon };
        let (total, free) =
            heronite_platform::fs::disk_space(dir).ok_or_else(|| ExtError::Io("the disk's free space could not be read".into()))?;
        Ok(FsSpace { free, total })
    }

    /// Scans a granted folder (`depth` clamped to `1..=`[`MAX_PROGRAM_DEPTH`])
    /// for candidate game executables (`.exe` on all platforms, plus executable
    /// Linux ELF binaries), filtering out common installers, uninstallers, crash
    /// handlers, and redistributables. Stops at `max` (clamped to
    /// `1..=`[`MAX_PROGRAM_RESULTS`]) found.
    pub fn find_programs(&self, handle: &HandleId, rel: &str, depth: usize, max: usize) -> Result<Vec<ProgramCandidate>, ExtError> {
        let (grant, target) = self.resolve_confined_path(handle, rel, true)?;
        if grant.kind != PickKind::Folder || !target.is_dir() {
            return Err(ExtError::Permission("find_programs requires a folder".into()));
        }
        let root_canon = fs::canonicalize(&grant.path)?;
        let max_depth = depth.clamp(1, MAX_PROGRAM_DEPTH);
        let max = max.clamp(1, MAX_PROGRAM_RESULTS);
        let mut out = Vec::new();
        walk_programs(&root_canon, &target, 1, max_depth, max, &mut out)?;
        out.sort_by(|a, b| a.depth.cmp(&b.depth).then_with(|| b.size.cmp(&a.size)).then_with(|| a.rel.cmp(&b.rel)));
        Ok(out)
    }

    /// Moves a directory from `(src_handle, src_rel)` into `(dest_handle, dest_name)`.
    ///
    /// Requires `ReadWrite` on `dest_handle`, `ReadWrite` or `ReadTrash` on `src_handle`,
    /// and an active [`UserGesture`] token. Uses atomic `fs::rename` on the same device
    /// and falls back to a journaled copy-verify-remove across devices.
    ///
    /// `src_rel` may name the handle's folder itself (`""` or `"."`) only
    /// for the folder a one-shot `grant = "parent"` pick granted
    /// ([`FileGrant::movable_root`]); see [`Self::move_dir_with_progress`].
    pub fn move_dir(
        &self,
        src_handle: &HandleId,
        src_rel: &str,
        dest_handle: &HandleId,
        dest_name: &str,
        gesture: Option<&UserGesture>,
    ) -> Result<String, ExtError> {
        self.move_dir_with_progress(src_handle, src_rel, dest_handle, dest_name, gesture, &AtomicBool::new(false), &mut |_| {})
    }

    /// [`Self::move_dir`] that reports a cross-device copy to `progress`
    /// (each phase, and every [`MOVE_PROGRESS_EVERY`] while copying) and
    /// stops when `cancel` is raised before the copy is put in place: the
    /// partial copy and its journal are removed, the source stays whole,
    /// and the error is [`MOVE_CANCELLED`]. A same-device move is one
    /// rename and reports nothing.
    ///
    /// Moving the handle's folder itself (a `grant = "parent"` handle,
    /// `src_rel` `""`): the folder is checked again (not a drive root, a
    /// mount point, the home folder, a standard folder such as Downloads or
    /// one holding those, nor a link), and the destination must be another
    /// handle and lie outside it. Every move is registered by canonical
    /// folder for its whole run ([`GrantStore::claim_move`]): no move goes
    /// into or out of a folder moved as a whole, through any handle, nor is
    /// one moved as a whole while something moves into or out of it, and no
    /// two moves share a destination. Once the folder
    /// is in its new place the source handle is revoked, also when only the
    /// removal of the source failed after the copy was put in place; when
    /// the move fails or is cancelled before that, the source is whole and
    /// the handle kept.
    #[allow(clippy::too_many_arguments)]
    pub fn move_dir_with_progress(
        &self,
        src_handle: &HandleId,
        src_rel: &str,
        dest_handle: &HandleId,
        dest_name: &str,
        gesture: Option<&UserGesture>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(MoveProgress),
    ) -> Result<String, ExtError> {
        require_gesture(&self.ext_id, gesture, "move_dir")?;
        let (src_grant, src_path) = self.resolve_confined_path(src_handle, src_rel, true)?;
        if src_grant.kind != PickKind::Folder || !src_path.is_dir() {
            return Err(ExtError::Permission("move_dir source must be a directory inside a folder handle".into()));
        }
        if src_grant.access == FileAccess::Read {
            return Err(ExtError::Permission("move_dir requires read-write or read+trash access on the source handle".into()));
        }
        let src_root = fs::canonicalize(&src_grant.path)?;
        let moving_root = src_path == src_root;
        // Only a one-shot `grant = "parent"` pick's folder may be moved as a
        // whole; a picked folder or a setting's stays where it is.
        if moving_root && !src_grant.movable_root {
            return Err(ExtError::Permission("cannot move the granted root folder itself".into()));
        }
        let dest_parts = parse_relative_components(dest_name)?;
        if dest_parts.is_empty() {
            return Err(ExtError::Permission("destination name must not be empty".into()));
        }
        let (dest_grant, dest_path) = self.resolve_confined_path(dest_handle, dest_name, false)?;
        if dest_grant.kind != PickKind::Folder {
            return Err(ExtError::Permission("move_dir destination must be a folder handle".into()));
        }
        if dest_grant.access != FileAccess::ReadWrite {
            return Err(ExtError::Permission("move_dir requires read-write access on the destination handle".into()));
        }
        if dest_path.starts_with(&src_path) {
            return Err(ExtError::Permission("cannot move a directory inside itself".into()));
        }
        // Registered by canonical folder (whatever handle reaches it) until
        // the move ends, and for a root move until its handle is revoked:
        // nothing is moved into or out of a folder moved as a whole, it is
        // not moved while something moves into or out of it, and no two
        // moves share a destination.
        let _claim = self.grants.claim_move(src_handle, &src_path, &dest_path, moving_root)?;
        // A move that finished while this one was starting may have revoked
        // or moved a handle.
        if self.grants.handle(src_handle).as_ref() != Some(&src_grant) {
            return Err(ExtError::Permission(format!("unknown or revoked file handle \"{src_handle}\"")));
        }
        if self.grants.handle(dest_handle).as_ref() != Some(&dest_grant) {
            return Err(ExtError::Permission(format!("unknown or revoked file handle \"{dest_handle}\"")));
        }
        if !src_path.is_dir() {
            return Err(ExtError::Io(format!("not found: {}", normalize_rel_display(src_rel))));
        }
        if moving_root {
            check_movable_root(&src_grant.path, &src_root)?;
            if src_handle == dest_handle {
                return Err(ExtError::Permission("cannot move a folder inside itself".into()));
            }
            // The destination handle must not live inside the folder that
            // goes away (its grant would point into the moved copy).
            let dest_root = fs::canonicalize(&dest_grant.path)?;
            if dest_root.starts_with(&src_root) {
                return Err(ExtError::Permission("cannot move a folder inside itself".into()));
            }
        }
        if dest_path.exists() || fs::symlink_metadata(&dest_path).is_ok() {
            return Err(ExtError::Permission("destination already exists".into()));
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(ExtError::Io(MOVE_CANCELLED.into()));
        }
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let res = move_dir_path(&src_path, &dest_path, cancel, progress);
        if moving_root && res.placed {
            // Its folder is gone: the handle points at nothing any more.
            self.grants.revoke_moved_root(src_handle);
        }
        res.result.map(|()| dest_parts.join("/"))
    }

    /// Sends `(handle, rel)` to the system trash via [`trash::delete`] — NEVER
    /// permanently deletes files. Requires `ReadTrash` or `ReadWrite` and an active
    /// [`UserGesture`] token.
    pub fn trash_path(&self, handle: &HandleId, rel: &str, gesture: Option<&UserGesture>) -> Result<(), ExtError> {
        require_gesture(&self.ext_id, gesture, "trash_path")?;
        let (grant, target) = self.resolve_confined_path(handle, rel, true)?;
        if !matches!(grant.access, FileAccess::ReadTrash | FileAccess::ReadWrite) {
            return Err(ExtError::Permission("trash_path requires read+trash or read-write access".into()));
        }
        if grant.kind == PickKind::Folder {
            let root_canon = fs::canonicalize(&grant.path)?;
            if target == root_canon {
                return Err(ExtError::Permission("cannot trash the granted root folder itself".into()));
            }
        }
        trash::delete(&target).map_err(|e| ExtError::Io(format!("could not move item to trash: {e}")))
    }
}

// ---------------------------------------------------------------------------
// Path confinement, globbing, program filtering, and cross-device move helpers.

/// Renames `src` to `dest`, or copies it across devices.
fn move_dir_path(src: &Path, dest: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(MoveProgress)) -> MoveOutcome {
    // Fast path: atomic rename on the same filesystem.
    #[cfg(test)]
    let try_rename = !tests::FORCE_COPY.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let try_rename = true;
    if try_rename {
        match fs::rename(src, dest) {
            Ok(()) => return MoveOutcome { result: Ok(()), placed: true },
            Err(e) if is_cross_device(&e) => {}
            Err(e) => return MoveOutcome { result: Err(ExtError::Io(format!("move failed: {e}"))), placed: false },
        }
    }
    // Cross-device fallback: journaled copy -> verify -> remove source.
    let mut placed = false;
    let result = cross_device_move_dir_tracked(src, dest, cancel, MOVE_PROGRESS_EVERY, progress, &mut placed);
    MoveOutcome { result, placed }
}

/// How a move ended: its result, and whether the source was put in place
/// at the destination (also when removing the source then failed).
struct MoveOutcome {
    result: Result<(), ExtError>,
    placed: bool,
}

/// Checks again, right before it moves, that the folder of a
/// `grant = "parent"` handle (`granted`, as kept; `root`, canonical) may be
/// moved as a whole: it is still the canonical folder that was granted, not
/// a link or reparse point, and none [`crate::permissions::check_parent_folder`]
/// refuses (a drive or filesystem root, a mount point, the home folder, a
/// standard folder such as Downloads, or one holding those).
fn check_movable_root(granted: &Path, root: &Path) -> Result<(), ExtError> {
    let meta = fs::symlink_metadata(granted)?;
    if meta.file_type().is_symlink() || is_reparse_point(&meta) {
        return Err(ExtError::Permission("symbolic links and junctions cannot be moved".into()));
    }
    if !meta.is_dir() {
        return Err(ExtError::Permission("the granted folder is no longer a folder".into()));
    }
    if granted != root {
        return Err(ExtError::Permission("the granted folder has changed since it was picked".into()));
    }
    crate::permissions::check_parent_folder(root)
}

#[cfg(windows)]
fn is_reparse_point(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_meta: &fs::Metadata) -> bool {
    false
}

fn require_gesture<'a>(ext_id: &str, gesture: Option<&'a UserGesture>, op: &str) -> Result<&'a UserGesture, ExtError> {
    match gesture {
        Some(g) if g.is_valid_for(ext_id) => Ok(g),
        _ => Err(ExtError::Permission(format!("{op} requires an active user gesture"))),
    }
}

/// Parses and validates a relative path inside a granted handle.
/// Empty string `""` or `"."` refers to the handle root itself.
pub fn parse_relative_components(rel: &str) -> Result<Vec<String>, ExtError> {
    if rel.contains('\0') {
        return Err(ExtError::Permission("path contains NUL byte".into()));
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err(ExtError::Permission("absolute paths are not allowed".into()));
    }
    // Reject Windows drive prefixes like `C:...` or UNC paths.
    let bytes = rel.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ExtError::Permission("drive-qualified paths are not allowed".into()));
    }
    if rel.contains('\\') {
        return Err(ExtError::Permission("backslashes are not allowed in relative paths; use '/'".into()));
    }
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(ExtError::Permission("parent traversal ('..') is not allowed".into()));
        }
        if is_windows_reserved(seg) {
            return Err(ExtError::Permission(format!("reserved or invalid path segment \"{}\"", crate::manifest::shown(seg))));
        }
        parts.push(seg.to_owned());
    }
    Ok(parts)
}

fn normalize_rel_display(rel: &str) -> String {
    parse_relative_components(rel).map(|p| p.join("/")).unwrap_or_default()
}

fn modified_unix(meta: &fs::Metadata) -> Option<u64> {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs())
}

fn compile_glob(pattern: &str) -> Result<regex::Regex, ExtError> {
    if pattern.len() > 200 {
        return Err(ExtError::Permission("glob pattern is too long".into()));
    }
    let mut re = String::from("^");
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if i + 1 < chars.len() && chars[i + 1] == '*' => {
                re.push_str(".*");
                i += 2;
            }
            '*' => {
                re.push_str("[^/]*");
                i += 1;
            }
            '?' => {
                re.push_str("[^/]");
                i += 1;
            }
            c => {
                re.push_str(&regex::escape(&c.to_string()));
                i += 1;
            }
        }
    }
    re.push('$');
    regex::RegexBuilder::new(&re)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| ExtError::Permission(format!("invalid glob: {e}")))
}

fn rel_from_root(root_canon: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root_canon).ok()?;
    let mut parts = Vec::new();
    for c in rel.components() {
        parts.push(c.as_os_str().to_str()?.to_owned());
    }
    Some(parts.join("/"))
}

fn walk_dir(
    root_canon: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_entries: usize,
    glob: Option<&regex::Regex>,
    out: &mut Vec<FsEntry>,
) -> Result<(), ExtError> {
    if out.len() >= max_entries {
        return Ok(());
    }
    let rd = fs::read_dir(dir)?;
    for entry in rd {
        if out.len() >= max_entries {
            break;
        }
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        let Ok(canon) = fs::canonicalize(&path) else { continue };
        if !canon.starts_with(root_canon) {
            continue;
        }
        let Some(rel) = rel_from_root(root_canon, &canon) else { continue };
        let Some(name) = canon.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
        let kind = if meta.is_dir() { FsEntryKind::Dir } else { FsEntryKind::File };
        let matches = glob.is_none_or(|re| re.is_match(&rel) || re.is_match(&name));
        if matches {
            out.push(FsEntry {
                rel,
                name,
                kind,
                size: if kind == FsEntryKind::File { meta.len() } else { 0 },
                modified_at: modified_unix(&meta),
            });
        }
        if kind == FsEntryKind::Dir && depth < max_depth && out.len() < max_entries {
            let _ = walk_dir(root_canon, &canon, depth + 1, max_depth, max_entries, glob, out);
        }
    }
    Ok(())
}

/// Returns `true` if `file_name` looks like a common installer, uninstaller,
/// redistributable, or crash handler rather than a game executable.
pub fn is_excluded_program_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").or_else(|| lower.strip_suffix(".bin")).unwrap_or(&lower);
    const PREFIXES: &[&str] = &[
        "unins",
        "uninstall",
        "vcredist",
        "vc_redist",
        "dxsetup",
        "dxwebsetup",
        "redist",
        "crashhandler",
        "unitycrashhandler",
        "crashreport",
        "ue4prereq",
        "ueprereq",
        "dotnetfx",
        "ndp4",
        "physx",
        "oalinst",
        "directx",
    ];
    if PREFIXES.iter().any(|p| stem.starts_with(p)) {
        return true;
    }
    const CONTAINS: &[&str] = &["vcredist", "vc_redist", "crashhandler", "crashreporter", "prereqsetup", "uninstaller"];
    CONTAINS.iter().any(|sub| stem.contains(sub))
}

fn is_program_binary(path: &Path, name: &str, meta: &fs::Metadata) -> bool {
    if is_excluded_program_name(name) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        return true;
    }
    // Skip obvious non-binary extensions even if executable bit is set (e.g. on FAT/NTFS mounts).
    if let Some(ext) = Path::new(&lower).extension().and_then(|e| e.to_str()) {
        if matches!(
            ext,
            "dll"
                | "so"
                | "dylib"
                | "txt"
                | "md"
                | "json"
                | "toml"
                | "ini"
                | "cfg"
                | "xml"
                | "html"
                | "js"
                | "css"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "svg"
                | "ogg"
                | "mp3"
                | "wav"
                | "pak"
                | "zip"
                | "7z"
                | "rar"
                | "dat"
                | "log"
                | "bat"
                | "cmd"
                | "ps1"
                | "pdf"
        ) {
            return false;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let is_exec = (meta.permissions().mode() & 0o111) != 0;
        if !is_exec {
            return false;
        }
        // Check ELF magic or `#!` script header so data files on chmod-777 mounts aren't false positives.
        if let Ok(mut f) = open_readonly_nofollow(path) {
            let mut magic = [0u8; 4];
            if f.read_exact(&mut magic).is_ok() {
                return magic == [0x7f, b'E', b'L', b'F'] || (magic[0] == b'#' && magic[1] == b'!');
            }
        }
        false
    }
    #[cfg(not(unix))]
    {
        let _ = (path, meta);
        false
    }
}

fn walk_programs(
    root_canon: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max: usize,
    out: &mut Vec<ProgramCandidate>,
) -> Result<(), ExtError> {
    if out.len() >= max {
        return Ok(());
    }
    let rd = fs::read_dir(dir)?;
    for entry in rd {
        if out.len() >= max {
            break;
        }
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        let Ok(canon) = fs::canonicalize(&path) else { continue };
        if !canon.starts_with(root_canon) {
            continue;
        }
        let Some(name) = canon.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
        if meta.is_dir() {
            let lower = name.to_ascii_lowercase();
            // Skip known redistributable directories.
            if matches!(lower.as_str(), "_commonredist" | "redist" | "directx" | "vcredist") {
                continue;
            }
            if depth < max_depth {
                let _ = walk_programs(root_canon, &canon, depth + 1, max_depth, max, out);
            }
        } else if meta.is_file() && is_program_binary(&canon, &name, &meta) {
            if let Some(rel) = rel_from_root(root_canon, &canon) {
                out.push(ProgramCandidate { rel, name, size: meta.len(), depth });
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn libc_o_nofollow() -> i32 {
    // O_NOFOLLOW across Linux (0x20000 on x86_64/aarch64; use target-checked constant).
    #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
    {
        0o100000
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
    {
        0o400000
    }
}

fn open_readonly_nofollow(path: &Path) -> io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc_o_nofollow());
    }
    opts.open(path)
}

fn is_cross_device(err: &io::Error) -> bool {
    #[cfg(unix)]
    {
        err.raw_os_error() == Some(18) // EXDEV
    }
    #[cfg(windows)]
    {
        err.raw_os_error() == Some(17) // ERROR_NOT_SAME_DEVICE
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = err;
        false
    }
}

/// [`cross_device_move_dir_tracked`], not telling whether the copy was put
/// in place.
#[cfg(test)]
fn cross_device_move_dir(
    src: &Path,
    dst: &Path,
    cancel: &AtomicBool,
    every: Duration,
    progress: &mut dyn FnMut(MoveProgress),
) -> Result<(), ExtError> {
    cross_device_move_dir_tracked(src, dst, cancel, every, progress, &mut false)
}

/// Journaled scan -> copy -> verify -> remove fallback when `fs::rename`
/// crosses devices. Reports to `progress` on each phase and at most every
/// `every` while copying; `cancel` is checked between chunks until the copy
/// is put in place. Sets `placed` once the copy is in place at `dst` (from
/// then on the source is being removed); a failure before that removes the
/// staging folder and journal and leaves the source whole.
fn cross_device_move_dir_tracked(
    src: &Path,
    dst: &Path,
    cancel: &AtomicBool,
    every: Duration,
    progress: &mut dyn FnMut(MoveProgress),
    placed: &mut bool,
) -> Result<(), ExtError> {
    let parent = dst.parent().ok_or_else(|| ExtError::Io("destination has no parent".into()))?;
    let (journal, staging) = move_temp_paths(parent, dst);
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    let journal_body = serde_json::json!({
        "src": src.to_string_lossy(),
        "dst": dst.to_string_lossy(),
        "stage": "copying",
    });
    fs::write(&journal, journal_body.to_string())?;

    let mut copier = Copier {
        cancel,
        every,
        progress,
        last_report: Instant::now(),
        state: MoveProgress { phase: MovePhase::Scanning, bytes_done: 0, bytes_total: 0, files_done: 0, files_total: 0 },
    };
    let copy_res = (|| -> Result<(), ExtError> {
        copier.enter(MovePhase::Scanning);
        let (mut files, mut bytes) = (0, 0);
        scan_move_source(src, cancel, &mut files, &mut bytes)?;
        copier.state.files_total = files;
        copier.state.bytes_total = bytes;
        copier.enter(MovePhase::Copying);
        copier.copy_dir(src, &staging)?;
        copier.enter(MovePhase::Verifying);
        let (mut dst_files, mut dst_bytes) = (0, 0);
        measure_dir_no_symlinks(&staging, &mut dst_files, &mut dst_bytes)?;
        if copier.state.files_done != dst_files || copier.state.bytes_done != dst_bytes {
            return Err(ExtError::Io("cross-device move verification mismatch".into()));
        }
        copier.check_cancel()
    })();

    if let Err(e) = copy_res {
        let _ = fs::remove_dir_all(&staging);
        let _ = fs::remove_file(&journal);
        return Err(e);
    }

    copier.enter(MovePhase::Removing);
    if let Err(e) = fs::rename(&staging, dst) {
        let _ = fs::remove_dir_all(&staging);
        let _ = fs::remove_file(&journal);
        return Err(e.into());
    }
    *placed = true;
    if let Err(e) = fs::remove_dir_all(src) {
        let _ = fs::remove_file(&journal);
        return Err(ExtError::Io(format!("copied to destination, but could not remove source: {e}")));
    }
    let _ = fs::remove_file(&journal);
    Ok(())
}

/// The journal and staging folder of one cross-device move to `dst` (in
/// its folder `parent`): `.heronite-move-<name>.<tag>.journal` and
/// `.heronite-move-<name>.<tag>.staging`, `<tag>` told apart by process,
/// move and time so two moves to the same name never share them.
fn move_temp_paths(parent: &Path, dst: &Path) -> (PathBuf, PathBuf) {
    static NEXT_MOVE: AtomicU64 = AtomicU64::new(0);
    let name = dst.file_name().and_then(|n| n.to_str()).unwrap_or("move");
    let seq = NEXT_MOVE.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let tag = format!("{:x}-{seq:x}-{nanos:x}", std::process::id());
    (parent.join(format!(".heronite-move-{name}.{tag}.journal")), parent.join(format!(".heronite-move-{name}.{tag}.staging")))
}

/// Counts the files and bytes under `src`, refusing symbolic links (a move
/// never follows one out of the granted folder).
fn scan_move_source(src: &Path, cancel: &AtomicBool, files: &mut u64, bytes: &mut u64) -> Result<(), ExtError> {
    for entry in fs::read_dir(src)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(ExtError::Io(MOVE_CANCELLED.into()));
        }
        let path = entry?.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(ExtError::Permission("refusing to move directory containing symbolic links".into()));
        }
        if meta.is_dir() {
            scan_move_source(&path, cancel, files, bytes)?;
        } else if meta.is_file() {
            *files += 1;
            *bytes += meta.len();
        }
    }
    Ok(())
}

/// The copy step of a cross-device move: chunked, cancellable, reporting.
struct Copier<'a> {
    cancel: &'a AtomicBool,
    every: Duration,
    progress: &'a mut dyn FnMut(MoveProgress),
    last_report: Instant,
    state: MoveProgress,
}

impl Copier<'_> {
    fn enter(&mut self, phase: MovePhase) {
        self.state.phase = phase;
        self.report();
    }

    fn report(&mut self) {
        self.last_report = Instant::now();
        (self.progress)(self.state);
    }

    fn check_cancel(&self) -> Result<(), ExtError> {
        match self.cancel.load(Ordering::Relaxed) {
            true => Err(ExtError::Io(MOVE_CANCELLED.into())),
            false => Ok(()),
        }
    }

    fn copy_dir(&mut self, src: &Path, dst: &Path) -> Result<(), ExtError> {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            self.check_cancel()?;
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                return Err(ExtError::Permission("refusing to move directory containing symbolic links".into()));
            }
            let target = dst.join(entry.file_name());
            if meta.is_dir() {
                self.copy_dir(&path, &target)?;
            } else if meta.is_file() {
                self.copy_file(&path, &target, &meta)?;
                self.state.files_done += 1;
            }
        }
        Ok(())
    }

    fn copy_file(&mut self, src: &Path, dst: &Path, meta: &fs::Metadata) -> Result<(), ExtError> {
        let mut from = open_readonly_nofollow(src)?;
        let mut to = OpenOptions::new().write(true).create_new(true).open(dst)?;
        let mut buf = vec![0u8; MOVE_CHUNK_BYTES];
        loop {
            self.check_cancel()?;
            let n = match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            to.write_all(&buf[..n])?;
            self.state.bytes_done += n as u64;
            if self.last_report.elapsed() >= self.every {
                self.report();
            }
        }
        to.flush()?;
        // Executables stay executable (what `fs::copy` would keep).
        fs::set_permissions(dst, meta.permissions())?;
        Ok(())
    }
}

fn measure_dir_no_symlinks(dir: &Path, files: &mut u64, bytes: &mut u64) -> Result<(), ExtError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            measure_dir_no_symlinks(&path, files, bytes)?;
        } else if meta.is_file() {
            *files += 1;
            *bytes += meta.len();
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fixtures::CUSTOM_IMPORTER;
    use crate::manifest::{parse, Manifest};

    thread_local! {
        /// Makes a move on this thread copy across "devices" instead of renaming.
        pub(crate) static FORCE_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn setup() -> (tempfile::TempDir, Arc<GrantStore>, ConfinedFsBroker, HandleId, HandleId) {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let downloads = dir.path().join("Downloads");
        let storage = dir.path().join("Games");
        fs::create_dir_all(&downloads).unwrap();
        fs::create_dir_all(&storage).unwrap();

        let grants = Arc::new(GrantStore::open(&data_dir));
        let m = parse(CUSTOM_IMPORTER).unwrap();
        let src_h = grants.grant_handle(&m, "source", &downloads, None, Some("source")).unwrap();
        let dst_h = grants.grant_handle(&m, "storage", &storage, None, None).unwrap();
        let broker = ConfinedFsBroker::new(&m.id, grants.clone());
        (dir, grants, broker, src_h, dst_h)
    }

    #[test]
    fn path_confinement_blocks_traversal_absolute_nul_and_windows_reserved() {
        let (_dir, _grants, broker, src_h, _) = setup();
        for bad in [
            "../etc/passwd",
            "sub/../../escape",
            "/etc/passwd",
            "\\windows\\system32",
            "C:/Windows",
            "foo\0bar",
            "CON",
            "sub/nul.txt",
            "COM1",
            "a\\b",
        ] {
            assert!(
                matches!(broker.resolve_confined_path(&src_h, bad, false), Err(ExtError::Permission(_))),
                "expected refusal for {bad:?}"
            );
        }
        assert!(broker.resolve_confined_path(&HandleId("bogus".into()), "", false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_refused() {
        let (dir, _grants, broker, src_h, _) = setup();
        let outside = dir.path().join("secret.txt");
        fs::write(&outside, "top secret").unwrap();
        let link = dir.path().join("Downloads/escape.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        assert!(matches!(broker.read_text(&src_h, "escape.txt"), Err(ExtError::Permission(_))));
        assert!(matches!(broker.stat(&src_h, "escape.txt"), Err(ExtError::Permission(_))));
        let listed = broker.list(&src_h, "", ListOptions::default()).unwrap();
        assert!(listed.is_empty(), "symlinks must not appear in list");
    }

    #[test]
    fn list_read_write_mkdir_and_gesture_enforcement() {
        let (dir, _grants, broker, src_h, dst_h) = setup();
        let guard = GestureGuard::new();

        // mkdir & write_text require ReadWrite; src_h is ReadTrash -> refused.
        assert!(matches!(broker.mkdir(&src_h, "sub"), Err(ExtError::Permission(_))));
        assert!(matches!(broker.write_text(&src_h, "a.txt", "hi", false, None), Err(ExtError::Permission(_))));

        // dst_h is ReadWrite -> succeeds for new file.
        broker.mkdir(&dst_h, "game-a/config").unwrap();
        assert_eq!(broker.write_text(&dst_h, "game-a/config/info.json", "{\"ok\":true}", false, None).unwrap(), 11);
        assert_eq!(broker.read_json(&dst_h, "game-a/config/info.json").unwrap(), serde_json::json!({"ok": true}));

        // Overwrite without gesture fails; with gesture succeeds.
        assert!(matches!(broker.write_text(&dst_h, "game-a/config/info.json", "{}", false, None), Err(ExtError::Permission(_))));
        assert!(matches!(broker.write_text(&dst_h, "game-a/config/info.json", "{}", true, None), Err(ExtError::Permission(_))));
        let gesture = guard.mint("custom-importer", DEFAULT_GESTURE_TTL);
        broker.write_text(&dst_h, "game-a/config/info.json", "{\"v\":2}", true, Some(&gesture)).unwrap();
        assert_eq!(broker.read_text(&dst_h, "game-a/config/info.json").unwrap(), "{\"v\":2}");

        // List with glob and depth.
        let entries = broker.list(&dst_h, "", ListOptions { glob: Some("*.json".into()), depth: 4, max: 100 }).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel, "game-a/config/info.json");

        // move_dir requires gesture, then moves directory cleanly.
        let src_game = dir.path().join("Downloads/MyGame");
        fs::create_dir_all(&src_game).unwrap();
        fs::write(src_game.join("MyGame.exe"), b"MZ").unwrap();
        assert!(matches!(broker.move_dir(&src_h, "MyGame", &dst_h, "MyGameMoved", None), Err(ExtError::Permission(_))));
        let moved_rel = broker.move_dir(&src_h, "MyGame", &dst_h, "MyGameMoved", Some(&gesture)).unwrap();
        assert_eq!(moved_rel, "MyGameMoved");
        assert!(!src_game.exists());
        assert!(dir.path().join("Games/MyGameMoved/MyGame.exe").is_file());

        // trash_path without gesture fails.
        fs::write(dir.path().join("Downloads/leftover.txt"), b"x").unwrap();
        assert!(matches!(broker.trash_path(&src_h, "leftover.txt", None), Err(ExtError::Permission(_))));
    }

    #[test]
    fn find_programs_filters_installers_and_redistributables() {
        let (dir, _grants, broker, src_h, _) = setup();
        let game = dir.path().join("Downloads/Hades");
        fs::create_dir_all(game.join("_CommonRedist")).unwrap();
        fs::create_dir_all(game.join("bin")).unwrap();
        fs::write(game.join("Hades.exe"), vec![0u8; 4096]).unwrap();
        fs::write(game.join("unins000.exe"), vec![0u8; 2048]).unwrap();
        fs::write(game.join("vcredist_x64.exe"), vec![0u8; 2048]).unwrap();
        fs::write(game.join("DXSETUP.exe"), vec![0u8; 1024]).unwrap();
        fs::write(game.join("UnityCrashHandler64.exe"), vec![0u8; 1024]).unwrap();
        fs::write(game.join("_CommonRedist/helper.exe"), vec![0u8; 1024]).unwrap();
        fs::write(game.join("readme.txt"), b"hello").unwrap();

        let progs = broker.find_programs(&src_h, "Hades", DEFAULT_PROGRAM_DEPTH, DEFAULT_PROGRAM_RESULTS).unwrap();
        assert_eq!(progs.len(), 1, "got: {progs:?}");
        assert_eq!(progs[0].name, "Hades.exe");
        assert_eq!(progs[0].rel, "Hades/Hades.exe");
    }

    #[test]
    fn find_programs_honours_depth_and_max() {
        let (dir, _grants, broker, src_h, _) = setup();
        let deep = dir.path().join("Downloads/Game/a/b/c/d/e/f");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("Deep.exe"), b"MZ").unwrap();
        for i in 0..3 {
            fs::write(dir.path().join(format!("Downloads/Game/Tool{i}.exe")), b"MZ").unwrap();
        }
        let shallow = broker.find_programs(&src_h, "Game", DEFAULT_PROGRAM_DEPTH, DEFAULT_PROGRAM_RESULTS).unwrap();
        assert!(shallow.iter().all(|p| p.name != "Deep.exe"), "depth 4 stops above it");
        let deeper = broker.find_programs(&src_h, "Game", 99, DEFAULT_PROGRAM_RESULTS).unwrap();
        assert!(deeper.iter().any(|p| p.name == "Deep.exe" && p.depth == 7), "depth is capped at 8, not refused: {deeper:?}");
        assert_eq!(broker.find_programs(&src_h, "Game", DEFAULT_PROGRAM_DEPTH, 2).unwrap().len(), 2);
        assert_eq!(broker.find_programs(&src_h, "Game", DEFAULT_PROGRAM_DEPTH, 0).unwrap().len(), 1, "max 0 reads as 1");
    }

    #[test]
    fn space_reports_the_disk_of_a_granted_handle() {
        let (_dir, _grants, broker, src_h, _) = setup();
        let space = broker.space(&src_h).unwrap();
        assert!(space.total > 0 && space.free <= space.total, "{space:?}");
        assert!(matches!(broker.space(&HandleId("nope".into())), Err(ExtError::Permission(_))));
    }

    #[test]
    fn cross_device_move_dir_copies_verifies_and_removes_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src_game");
        let dst = dir.path().join("dst_game");
        fs::create_dir_all(src.join("bin")).unwrap();
        fs::write(src.join("bin/game.exe"), b"hello-game").unwrap();
        fs::write(src.join("data.pak"), b"0123456789").unwrap();

        let mut seen = Vec::new();
        cross_device_move_dir(&src, &dst, &AtomicBool::new(false), MOVE_PROGRESS_EVERY, &mut |p| seen.push(p)).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(dst.join("bin/game.exe")).unwrap(), b"hello-game");
        assert_eq!(fs::read(dst.join("data.pak")).unwrap(), b"0123456789");
        let phases: Vec<MovePhase> = seen.iter().map(|p| p.phase).collect();
        assert_eq!(phases, [MovePhase::Scanning, MovePhase::Copying, MovePhase::Verifying, MovePhase::Removing]);
        let last = seen.last().unwrap();
        assert_eq!((last.files_done, last.files_total, last.bytes_done, last.bytes_total), (2, 2, 20, 20));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "no staging folder or journal left");
    }

    #[cfg(unix)]
    #[test]
    fn a_chunked_move_reports_its_bytes_and_keeps_executables_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        fs::create_dir_all(&src).unwrap();
        let big = vec![7u8; MOVE_CHUNK_BYTES * 2 + 10];
        fs::write(src.join("game.bin"), &big).unwrap();
        fs::set_permissions(src.join("game.bin"), fs::Permissions::from_mode(0o755)).unwrap();

        let mut copying = Vec::new();
        cross_device_move_dir(&src, &dst, &AtomicBool::new(false), Duration::ZERO, &mut |p| {
            if p.phase == MovePhase::Copying {
                copying.push(p.bytes_done);
            }
        })
        .unwrap();
        // The phase's start, then one report per chunk.
        assert_eq!(copying, [0, MOVE_CHUNK_BYTES as u64, MOVE_CHUNK_BYTES as u64 * 2, big.len() as u64]);
        assert_eq!(fs::read(dst.join("game.bin")).unwrap(), big);
        assert_eq!(fs::metadata(dst.join("game.bin")).unwrap().permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn a_cancelled_move_leaves_the_source_whole_and_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.pak"), vec![1u8; MOVE_CHUNK_BYTES * 3]).unwrap();
        fs::write(src.join("sub/b.pak"), b"bbbb").unwrap();

        let cancel = AtomicBool::new(false);
        let mut last = None;
        let res = cross_device_move_dir(&src, &dst, &cancel, Duration::ZERO, &mut |p| {
            last = Some(p.phase);
            if p.phase == MovePhase::Copying && p.bytes_done > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(res, Err(ExtError::Io(MOVE_CANCELLED.into())));
        assert_eq!(last, Some(MovePhase::Copying), "it never reached the removing phase");
        assert!(!dst.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "no staging folder or journal left");
        assert_eq!(fs::read(src.join("sub/b.pak")).unwrap(), b"bbbb");
        assert_eq!(fs::metadata(src.join("a.pak")).unwrap().len(), MOVE_CHUNK_BYTES as u64 * 3);

        // Raised before it starts: nothing is touched.
        let (tmp, _grants, broker, src_h, dst_h) = setup();
        let gesture = GestureGuard::new().mint("custom-importer", DEFAULT_GESTURE_TTL);
        fs::create_dir_all(tmp.path().join("Downloads/G")).unwrap();
        let raised = AtomicBool::new(true);
        let res = broker.move_dir_with_progress(&src_h, "G", &dst_h, "G", Some(&gesture), &raised, &mut |_| {});
        assert_eq!(res, Err(ExtError::Io(MOVE_CANCELLED.into())));
        assert!(tmp.path().join("Downloads/G").is_dir());
    }

    #[test]
    fn a_gesture_belongs_to_one_invocation_of_one_extension() {
        let guard = GestureGuard::new();
        let a = guard.mint_for("ext-a", 1, DEFAULT_GESTURE_TTL);
        assert_eq!((a.invocation(), a.ext_id()), (1, "ext-a"));
        assert!(guard.current_for("ext-a", 1).is_some());
        assert!(guard.current_for("ext-a", 2).is_none(), "another request of the same extension");
        assert!(guard.current_for("ext-b", 1).is_none(), "another extension");
        assert!(guard.current_for("ext-a", 0).is_none(), "no request, no gesture");
        guard.mint_for("ext-a", 2, DEFAULT_GESTURE_TTL);
        guard.clear_for("ext-a", 1);
        assert!(guard.current_for("ext-a", 1).is_none() && guard.current_for("ext-a", 2).is_some(), "one ending leaves the other");
        // The extension-wide token is a different one, and clear takes all of an extension's.
        guard.mint("ext-a", DEFAULT_GESTURE_TTL);
        assert!(guard.current("ext-a").is_some() && guard.current_for("ext-a", 3).is_none());
        guard.clear("ext-a");
        assert!(guard.current("ext-a").is_none() && guard.current_for("ext-a", 2).is_none());
        // Expired ones are not given.
        guard.mint_for("ext-a", 9, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(5));
        assert!(guard.current_for("ext-a", 9).is_none());
    }
    const PICK_STORAGE: &str =
        r#"{ id = "storage", kind = "folder", access = "read-write", purpose = "Move the game's folder to its storage location" },"#;

    /// [`CUSTOM_IMPORTER`] with a `grant = "parent"` file pick `exe`.
    fn with_parent_pick() -> Manifest {
        let exe = r#"{ id = "exe", kind = "file", access = "read-write", grant = "parent", purpose = "The game's executable" },"#;
        assert!(CUSTOM_IMPORTER.contains(PICK_STORAGE));
        parse(&CUSTOM_IMPORTER.replace(PICK_STORAGE, &format!("{PICK_STORAGE}\n  {exe}"))).unwrap()
    }

    /// `Downloads/Hades/Hades.exe` (+ data) picked with `grant = "parent"`,
    /// and a `Games` storage folder picked as such.
    struct ParentSetup {
        dir: tempfile::TempDir,
        grants: Arc<GrantStore>,
        broker: ConfinedFsBroker,
        m: Manifest,
        game: HandleId,
        storage: HandleId,
        gesture: UserGesture,
    }

    fn parent_setup() -> ParentSetup {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Downloads/Hades");
        fs::create_dir_all(game.join("Content")).unwrap();
        fs::write(game.join("Hades.exe"), b"MZ-hades").unwrap();
        fs::write(game.join("Content/data.pak"), vec![3u8; 4096]).unwrap();
        fs::create_dir_all(dir.path().join("Games")).unwrap();
        let grants = Arc::new(GrantStore::open(&dir.path().join("data")));
        let m = with_parent_pick();
        let picked = grants.grant_pick(&m, "exe", &game.join("Hades.exe"), None, None).unwrap();
        assert_eq!(picked.rel.as_deref(), Some("Hades.exe"));
        let storage = grants.grant_handle(&m, "storage", &dir.path().join("Games"), None, None).unwrap();
        let broker = ConfinedFsBroker::new(&m.id, grants.clone());
        let gesture = GestureGuard::new().mint(&m.id, DEFAULT_GESTURE_TTL);
        ParentSetup { dir, grants, broker, m, game: picked.handle, storage, gesture }
    }

    fn assert_root_moved(s: &ParentSetup, dest: &str) {
        let src = s.dir.path().join("Downloads/Hades");
        assert!(!src.exists(), "the source folder is gone");
        assert!(s.dir.path().join("Downloads").is_dir(), "its parent stays");
        let dst = s.dir.path().join("Games").join(dest);
        assert_eq!(fs::read(dst.join("Hades.exe")).unwrap(), b"MZ-hades");
        assert_eq!(fs::read(dst.join("Content/data.pak")).unwrap(), vec![3u8; 4096]);
        let names: Vec<_> = fs::read_dir(s.dir.path().join("Games")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [std::ffi::OsString::from(dest)], "no staging folder or journal left");
        assert!(s.grants.handle(&s.game).is_none(), "the source handle is revoked");
        assert!(matches!(s.broker.stat(&s.game, ""), Err(ExtError::Permission(m)) if m.contains("revoked")));
    }

    #[test]
    fn only_a_one_shot_parent_pick_grants_a_movable_root() {
        let s = parent_setup();
        assert!(s.grants.handle(&s.game).unwrap().movable_root);
        assert!(!s.grants.handle(&s.storage).unwrap().movable_root);
        let (_d, grants, _b, setting_h, pick_h) = setup();
        assert!(!grants.handle(&setting_h).unwrap().movable_root, "a setting's folder");
        assert!(!grants.handle(&pick_h).unwrap().movable_root, "a picked folder");
        // An older grants.json without the field reads as not movable.
        let mut json = serde_json::to_value(grants.handle(&pick_h).unwrap()).unwrap();
        assert!(json.get("movableRoot").is_none(), "false is not written");
        json.as_object_mut().unwrap().remove("movableRoot");
        assert!(!serde_json::from_value::<FileGrant>(json).unwrap().movable_root);
    }

    #[test]
    fn a_parent_grant_moves_its_whole_folder_by_rename_and_is_revoked() {
        let s = parent_setup();
        assert!(matches!(s.broker.move_dir(&s.game, "", &s.storage, "Hades", None), Err(ExtError::Permission(_))), "needs a gesture");
        assert_eq!(s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture)).unwrap(), "Hades");
        assert_root_moved(&s, "Hades");
        // A second move of the same handle finds it revoked.
        let again = s.broker.move_dir(&s.game, "", &s.storage, "Hades2", Some(&s.gesture));
        assert!(matches!(again, Err(ExtError::Permission(m)) if m.contains("revoked")));
    }

    #[test]
    fn a_parent_grant_moves_its_whole_folder_across_devices_with_progress() {
        let s = parent_setup();
        FORCE_COPY.with(|f| f.set(true));
        let mut phases = Vec::new();
        let res = s.broker.move_dir_with_progress(&s.game, ".", &s.storage, "Hades", Some(&s.gesture), &AtomicBool::new(false), &mut |p| {
            phases.push(p.phase)
        });
        FORCE_COPY.with(|f| f.set(false));
        assert_eq!(res.unwrap(), "Hades");
        assert_eq!(phases, [MovePhase::Scanning, MovePhase::Copying, MovePhase::Verifying, MovePhase::Removing]);
        assert_root_moved(&s, "Hades");
    }

    #[test]
    fn a_cancelled_root_move_keeps_the_folder_and_the_handle() {
        let s = parent_setup();
        FORCE_COPY.with(|f| f.set(true));
        let cancel = AtomicBool::new(false);
        let res = s.broker.move_dir_with_progress(&s.game, "", &s.storage, "Hades", Some(&s.gesture), &cancel, &mut |p| {
            if p.phase == MovePhase::Copying {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        FORCE_COPY.with(|f| f.set(false));
        assert_eq!(res, Err(ExtError::Io(MOVE_CANCELLED.into())));
        assert!(s.dir.path().join("Downloads/Hades/Content/data.pak").is_file());
        assert_eq!(fs::read_dir(s.dir.path().join("Games")).unwrap().count(), 0, "no staging folder or journal left");
        assert!(s.grants.handle(&s.game).is_some(), "the handle is kept");
        assert!(!s.grants.root_move_in_progress(&s.game), "the claim ended");
        // And it can be moved afterwards.
        s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture)).unwrap();
        assert_root_moved(&s, "Hades");
    }

    #[test]
    fn a_root_move_runs_once_at_a_time() {
        let s = parent_setup();
        let other_h = other_folder(&s);
        FORCE_COPY.with(|f| f.set(true));
        let mut during = Vec::new();
        let res = s.broker.move_dir_with_progress(&s.game, "", &s.storage, "Hades", Some(&s.gesture), &AtomicBool::new(false), &mut |p| {
            if p.phase == MovePhase::Copying && during.is_empty() {
                during.push(s.broker.move_dir(&s.game, "", &s.storage, "Other", Some(&s.gesture)));
                during.push(s.broker.move_dir(&s.game, "Content", &s.storage, "Content", Some(&s.gesture)));
                during.push(s.broker.move_dir(&other_h, "Sub", &s.game, "Sub", Some(&s.gesture)));
            }
        });
        FORCE_COPY.with(|f| f.set(false));
        assert_eq!(res.unwrap(), "Hades");
        let errs: Vec<String> = during.into_iter().map(|r| r.unwrap_err().to_string()).collect();
        assert!(errs[0].contains("already being moved"), "{errs:?}");
        assert!(errs[1].contains("is being moved"), "{errs:?}");
        assert!(errs[2].contains("destination folder is being moved"), "{errs:?}");
        assert_root_moved(&s, "Hades");

        // A claim held elsewhere (another thread's move) refuses it as well.
        let s = parent_setup();
        let other_h = other_folder(&s);
        let game = fs::canonicalize(s.dir.path().join("Downloads/Hades")).unwrap();
        let games = fs::canonicalize(s.dir.path().join("Games")).unwrap();
        let claim = s.grants.claim_move(&s.game, &game, &games.join("Elsewhere"), true).unwrap();
        assert!(s.grants.root_move_in_progress(&s.game));
        let again = s.grants.claim_move(&s.game, &game, &games.join("Other"), true);
        assert!(matches!(again, Err(ExtError::Permission(m)) if m.contains("already being moved")));
        let res = s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture));
        assert!(matches!(res, Err(ExtError::Permission(m)) if m.contains("already being moved")));
        let res = s.broker.move_dir(&other_h, "Sub", &s.game, "Sub", Some(&s.gesture));
        assert!(matches!(res, Err(ExtError::Permission(m)) if m.contains("destination folder is being moved")));
        drop(claim);
        s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture)).unwrap();
        assert_root_moved(&s, "Hades");
    }

    /// A `storage` folder handle granted on `rel` (under the temp folder).
    fn folder_handle(s: &ParentSetup, rel: &str) -> HandleId {
        s.grants.grant_handle(&s.m, "storage", &s.dir.path().join(rel), None, None).unwrap()
    }

    #[test]
    fn a_move_into_a_folder_blocks_moving_that_folder_whole() {
        let s = parent_setup();
        let other_h = other_folder(&s);
        fs::write(s.dir.path().join("Downloads/Other/Sub/save.dat"), b"save").unwrap();
        fs::create_dir_all(s.dir.path().join("Downloads/Other/Sub2")).unwrap();
        // Two more handles on the moving folder: the same folder, and one in it.
        let same_h = folder_handle(&s, "Downloads/Hades");
        let nested_h = folder_handle(&s, "Downloads/Hades/Content");
        assert_ne!(same_h, s.game);
        FORCE_COPY.with(|f| f.set(true));
        let mut during = Vec::new();
        let res = s.broker.move_dir_with_progress(&other_h, "Sub", &same_h, "Sub", Some(&s.gesture), &AtomicBool::new(false), &mut |p| {
            if p.phase == MovePhase::Copying && during.is_empty() {
                during.push(s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture)));
                // Another move into the destination being filled.
                during.push(s.broker.move_dir(&other_h, "Sub2", &same_h, "Sub/Deeper", Some(&s.gesture)));
            }
        });
        FORCE_COPY.with(|f| f.set(false));
        assert_eq!(res.unwrap(), "Sub");
        assert!(matches!(&during[0], Err(ExtError::Permission(m)) if m.contains("move into or out of this folder")), "{during:?}");
        assert!(matches!(&during[1], Err(ExtError::Permission(m)) if m.contains("move into or out of the destination")), "{during:?}");
        assert!(s.grants.handle(&s.game).is_some(), "the refused root move keeps the handle");
        assert_eq!(s.grants.moves_in_progress(), 0);

        // A move into a folder inside it, through a handle there, blocks it too.
        FORCE_COPY.with(|f| f.set(true));
        let mut nested_during = None;
        let res =
            s.broker.move_dir_with_progress(&other_h, "Sub2", &nested_h, "Sub2", Some(&s.gesture), &AtomicBool::new(false), &mut |p| {
                if p.phase == MovePhase::Copying && nested_during.is_none() {
                    nested_during = Some(s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture)));
                }
            });
        FORCE_COPY.with(|f| f.set(false));
        assert_eq!(res.unwrap(), "Sub2");
        assert!(
            matches!(&nested_during, Some(Err(ExtError::Permission(m))) if m.contains("move into or out of this folder")),
            "{nested_during:?}"
        );
        // Then, with nothing else under way, the folder moves whole.
        s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture)).unwrap();
        assert_eq!(fs::read(s.dir.path().join("Games/Hades/Sub/save.dat")).unwrap(), b"save", "the moved-in folder came along");
        assert!(s.dir.path().join("Games/Hades/Content/Sub2").is_dir());
        assert!(s.grants.handle(&s.game).is_none());
    }

    #[test]
    fn a_folder_moved_whole_takes_no_move_through_another_handle() {
        let s = parent_setup();
        let other_h = other_folder(&s);
        let same_h = folder_handle(&s, "Downloads/Hades");
        let nested_h = folder_handle(&s, "Downloads/Hades/Content");
        FORCE_COPY.with(|f| f.set(true));
        let mut during = Vec::new();
        let res = s.broker.move_dir_with_progress(&s.game, "", &s.storage, "Hades", Some(&s.gesture), &AtomicBool::new(false), &mut |p| {
            if p.phase == MovePhase::Copying && during.is_empty() {
                during.push(s.broker.move_dir(&other_h, "Sub", &same_h, "Sub", Some(&s.gesture)));
                during.push(s.broker.move_dir(&other_h, "Sub", &nested_h, "Sub", Some(&s.gesture)));
                during.push(s.broker.move_dir(&same_h, "Content", &other_h, "Content", Some(&s.gesture)));
                // The destination the root move copies into.
                during.push(s.broker.move_dir(&other_h, "Sub", &s.storage, "Hades/Sub", Some(&s.gesture)));
            }
        });
        FORCE_COPY.with(|f| f.set(false));
        assert_eq!(res.unwrap(), "Hades");
        let errs: Vec<String> = during.into_iter().map(|r| r.unwrap_err().to_string()).collect();
        assert!(errs[0].contains("destination folder is being moved"), "{errs:?}");
        assert!(errs[1].contains("destination folder is being moved"), "{errs:?}");
        assert!(errs[2].contains("this folder is being moved"), "{errs:?}");
        assert!(errs[3].contains("move into or out of the destination"), "{errs:?}");
        assert_root_moved(&s, "Hades");
        assert!(s.dir.path().join("Downloads/Other/Sub").is_dir(), "the refused moves left it");
        assert_eq!(s.grants.moves_in_progress(), 0);
    }

    #[test]
    fn each_cross_device_move_stages_under_a_name_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("Hades");
        let (j1, s1) = move_temp_paths(dir.path(), &dst);
        let (j2, s2) = move_temp_paths(dir.path(), &dst);
        assert!(j1 != j2 && s1 != s2);
        for (j, st) in [(&j1, &s1), (&j2, &s2)] {
            let (j, st) = (j.file_name().unwrap().to_str().unwrap(), st.file_name().unwrap().to_str().unwrap());
            assert!(j.starts_with(".heronite-move-Hades.") && j.ends_with(".journal"), "{j}");
            assert!(st.starts_with(".heronite-move-Hades.") && st.ends_with(".staging"), "{st}");
            assert_eq!(j.trim_end_matches(".journal"), st.trim_end_matches(".staging"), "one tag per move");
        }
        // Staged moves to the same name side by side leave only their results.
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::create_dir_all(a.join("x")).unwrap();
        fs::write(a.join("x/f"), b"1").unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join("g"), b"2").unwrap();
        let out = dir.path().join("out");
        fs::create_dir_all(&out).unwrap();
        cross_device_move_dir(&a, &out.join("A"), &AtomicBool::new(false), MOVE_PROGRESS_EVERY, &mut |_| {}).unwrap();
        cross_device_move_dir(&b, &out.join("B"), &AtomicBool::new(false), MOVE_PROGRESS_EVERY, &mut |_| {}).unwrap();
        let mut names: Vec<_> = fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["A", "B"]);
    }

    /// A picked `Downloads/Other` folder holding `Sub`.
    fn other_folder(s: &ParentSetup) -> HandleId {
        let other = s.dir.path().join("Downloads/Other");
        fs::create_dir_all(other.join("Sub")).unwrap();
        s.grants.grant_handle(&s.m, "storage", &other, None, None).unwrap()
    }

    #[test]
    fn concurrent_root_moves_of_one_handle_move_it_once() {
        let s = parent_setup();
        let barrier = std::sync::Barrier::new(2);
        let results: Vec<Result<String, ExtError>> = std::thread::scope(|scope| {
            let runs: Vec<_> = ["A", "B"]
                .into_iter()
                .map(|name| {
                    let (s, barrier) = (&s, &barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        s.broker.move_dir(&s.game, "", &s.storage, name, Some(&s.gesture))
                    })
                })
                .collect();
            runs.into_iter().map(|r| r.join().unwrap()).collect()
        });
        let ok: Vec<&String> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
        assert_eq!(ok.len(), 1, "{results:?}");
        assert_root_moved(&s, ok[0]);
    }

    #[test]
    fn a_root_move_never_goes_inside_itself() {
        let s = parent_setup();
        let same = s.broker.move_dir(&s.game, "", &s.game, "Inner", Some(&s.gesture));
        assert!(matches!(same, Err(ExtError::Permission(m)) if m.contains("inside itself")));
        // A destination handle granted inside the moving folder.
        let inner = s.dir.path().join("Downloads/Hades/Content");
        let inner_h = s.grants.grant_handle(&s.m, "storage", &inner, None, None).unwrap();
        let into = s.broker.move_dir(&s.game, "", &inner_h, "Hades", Some(&s.gesture));
        assert!(matches!(into, Err(ExtError::Permission(m)) if m.contains("inside itself")));
        assert!(s.dir.path().join("Downloads/Hades/Hades.exe").is_file());
        assert!(!inner.join("Hades").exists());
        assert!(s.grants.handle(&s.game).is_some(), "a refused move keeps the handle");
    }

    #[test]
    fn a_picked_or_setting_folder_never_moves_its_root() {
        let (dir, grants, broker, setting_h, pick_h) = setup();
        let gesture = GestureGuard::new().mint("custom-importer", DEFAULT_GESTURE_TTL);
        let m = parse(CUSTOM_IMPORTER).unwrap();
        let other = dir.path().join("Elsewhere");
        fs::create_dir_all(&other).unwrap();
        let other_h = grants.grant_handle(&m, "storage", &other, None, None).unwrap();
        for (src, rel) in [(&setting_h, ""), (&setting_h, "."), (&pick_h, ""), (&pick_h, "./")] {
            let res = broker.move_dir(src, rel, &other_h, "Moved", Some(&gesture));
            assert_eq!(res, Err(ExtError::Permission("cannot move the granted root folder itself".into())), "{src} {rel:?}");
            let res = broker.move_dir_with_progress(src, rel, &other_h, "Moved", Some(&gesture), &AtomicBool::new(false), &mut |_| {});
            assert_eq!(res, Err(ExtError::Permission("cannot move the granted root folder itself".into())));
        }
        assert!(dir.path().join("Downloads").is_dir() && dir.path().join("Games").is_dir());
        assert!(grants.handle(&setting_h).is_some() && grants.handle(&pick_h).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_root_move_refuses_a_folder_swapped_for_a_link() {
        let s = parent_setup();
        let game = s.dir.path().join("Downloads/Hades");
        let real = s.dir.path().join("Downloads/Real");
        fs::rename(&game, &real).unwrap();
        std::os::unix::fs::symlink(&real, &game).unwrap();
        let res = s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture));
        assert!(matches!(res, Err(ExtError::Permission(m)) if m.contains("symbolic links")));
        assert!(real.join("Hades.exe").is_file() && fs::symlink_metadata(&game).unwrap().file_type().is_symlink());
        assert!(s.grants.handle(&s.game).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_root_copied_into_place_revokes_the_handle_even_if_the_source_stays() {
        use std::os::unix::fs::PermissionsExt;
        let s = parent_setup();
        let downloads = s.dir.path().join("Downloads");
        // The source's own folder cannot lose it (root ignores this: skip).
        fs::set_permissions(&downloads, fs::Permissions::from_mode(0o555)).unwrap();
        if fs::write(downloads.join("probe"), b"").is_ok() {
            fs::set_permissions(&downloads, fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        FORCE_COPY.with(|f| f.set(true));
        let res = s.broker.move_dir(&s.game, "", &s.storage, "Hades", Some(&s.gesture));
        FORCE_COPY.with(|f| f.set(false));
        fs::set_permissions(&downloads, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(res, Err(ExtError::Io(m)) if m.contains("could not remove source")));
        assert_eq!(fs::read(s.dir.path().join("Games/Hades/Hades.exe")).unwrap(), b"MZ-hades");
        assert!(s.grants.handle(&s.game).is_none(), "the copy is in place: the handle is revoked");
        assert!(!s.grants.root_move_in_progress(&s.game));
    }

    #[test]
    fn a_movable_root_is_checked_again_before_it_moves() {
        let dir = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(dir.path()).unwrap();
        assert!(check_movable_root(&folder, &folder).is_ok());
        let other = folder.join("sub");
        fs::create_dir_all(&other).unwrap();
        assert!(
            matches!(
                check_movable_root(&other, &folder),
                Err(ExtError::Permission(m)) if m.contains("changed since it was picked")
            ),
            "changed since it was picked"
        );
        let top = folder.ancestors().last().unwrap();
        assert!(check_movable_root(top, top).is_err(), "a filesystem root");
        if let Some(home) = dirs::home_dir().and_then(|h| fs::canonicalize(h).ok()) {
            assert!(check_movable_root(&home, &home).is_err(), "the home folder");
            if let Some(above) = home.parent().filter(|p| p.parent().is_some()) {
                assert!(check_movable_root(above, above).is_err(), "a folder holding the home folder");
            }
        }
    }
}
