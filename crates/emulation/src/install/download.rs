//! Downloading a project's own build into the `<catalog id>` folder of the downloads folder
//! (`prefs::downloads_dir`): streamed to a `.part` file, checked against GitHub's SHA-256,
//! unpacked into a temporary folder and only then swapped into place, so a cancelled or failed
//! update never breaks the install before it (see `files.rs`).
//!
//! The downloads folder is the user's to pick, so a build's folder is known by the record left in
//! it ([`RECORD`]) and nothing is replaced or deleted in a folder without one.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub use heronite_data::digest::sha256_of;
use heronite_i18n::tr;
use heronite_launch::net::Net;
use serde::{Deserialize, Serialize};

use super::files;
use super::release::Release;
use super::sources::{Download, Package};
pub use super::unpack::is_archive;
use super::unpack::{unpack, Scale};
use super::{InstallError, Progress};

pub(crate) const APP_DIR: &str = "app";
// Marks a directory as managed by Heronite; foreign directories without it are never overwritten.
pub(crate) const RECORD: &str = "install.json";
pub(super) const APP_NEW: &str = ".app-new";
pub(super) const APP_OLD: &str = ".app-old";
const MOST_BYTES: u64 = 16 << 30;
const INNER: &str = ".inner";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub repo: String,
    pub tag: String,
    pub asset: String,
    pub installed_at: String,
    /// Relative `/` paths installed by Heronite; `Some([])` = uninstalled (user data kept), `None` = pre-tracking build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
    /// Original SHA-256 (or `-> target` for symlinks) per file so user-modified files are preserved on removal.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sums: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// True when the build lives directly in the directory (adopted from another launcher) rather than [`APP_DIR`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flat: bool,
}

impl Record {
    pub(super) fn has_build(&self) -> bool {
        self.files.as_ref().is_none_or(|files| !files.is_empty())
    }

    pub(super) fn root(&self, dir: &Path) -> PathBuf {
        if self.flat {
            dir.to_path_buf()
        } else {
            dir.join(APP_DIR)
        }
    }
}

struct Leftover(Option<PathBuf>);

impl Leftover {
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Leftover {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        }
    }
}

fn failed(e: impl std::fmt::Display) -> InstallError {
    InstallError::Failed(e.to_string())
}

pub enum Placing<'a> {
    File(String),
    Archive(&'a dyn Fn(&Path) -> Result<PathBuf, String>),
}

pub fn fetch(
    net: &dyn Net,
    dir: &Path,
    download: &Download,
    release: &Release,
    name: &str,
    windows_binary: Option<&str>,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, InstallError> {
    match download.package {
        Package::File => {
            place(net, dir, release, &Placing::File(file_name(download, release, name, windows_binary)), None, cancel, progress)
        }
        Package::Archive { exe } => {
            let find = |root: &Path| {
                find_program(root, exe)
                    .ok_or_else(|| tr!("{file} does not have {program} inside.", file = release.asset, program = exe).to_string())
            };
            place(net, dir, release, &Placing::Archive(&find), None, cancel, progress)
        }
    }
}

/// Downloads and installs `release` into `dir`, preserving user files (and adopting `theirs` if provided).
pub fn place(
    net: &dyn Net,
    dir: &Path,
    release: &Release,
    placing: &Placing,
    theirs: Option<&Theirs>,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, InstallError> {
    let stop = || cancel.load(Ordering::Relaxed);
    if theirs.is_none() && is_foreign(dir) {
        return Err(failed(tr!(
            "{path} already has files Heronite did not put there. Choose another folder for downloads.",
            path = dir.display()
        )));
    }
    fs::create_dir_all(dir).map_err(|e| failed(tr!("Could not create {path}: {error}", path = dir.display(), error = e)))?;
    let part = dir.join(format!(".{}.part", release.asset));
    let _ = fs::remove_file(&part);
    let part_guard = Leftover(Some(part.clone()));
    let last = Mutex::new(None::<Instant>);
    let limit = if release.size > 0 { release.size } else { MOST_BYTES };
    let too_big = AtomicBool::new(false);
    let halt = || stop() || too_big.load(Ordering::Relaxed);
    let received = |got: u64, total: Option<u64>| {
        too_big.store(got > limit, Ordering::Relaxed);
        let total = total.or((release.size > 0).then_some(release.size));
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|at| at.elapsed() >= Duration::from_millis(100)) || Some(got) == total {
            *last = Some(Instant::now());
            progress(Progress::Downloading { received: got, total });
        }
    };
    progress(Progress::Downloading { received: 0, total: (release.size > 0).then_some(release.size) });
    let damaged = || failed(tr!("The download is damaged (its size or checksum is not the published one). Try again."));
    net.download_progress(&release.url, &part, &halt, &received).map_err(|e| {
        if stop() {
            InstallError::Cancelled
        } else if too_big.load(Ordering::Relaxed) {
            damaged()
        } else {
            failed(tr!("The download failed: {error}", error = e))
        }
    })?;
    if stop() {
        return Err(InstallError::Cancelled);
    }
    let size = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if size > limit || (release.size > 0 && size != release.size) {
        return Err(damaged());
    }
    if let Some(expected) = &release.sha256 {
        let actual = sha256_of(&part).map_err(failed)?;
        if &actual != expected {
            return Err(damaged());
        }
    }
    let mut record = Record {
        repo: release.repo.clone(),
        tag: release.tag.clone(),
        asset: release.asset.clone(),
        installed_at: chrono::Utc::now().to_rfc3339(),
        files: Some(Vec::new()),
        sums: BTreeMap::new(),
        program: None,
        flat: false,
    };
    // A program is never in the folder without its record: the folder would no longer be known
    // as Heronite's. (A build already there keeps its own record until the new one is in.)
    let previous = read_record(dir);
    record.flat = theirs.is_some() || previous.as_ref().is_some_and(|r| r.flat);
    if previous.is_none() && theirs.is_none() {
        write_record(dir, &record)
            .map_err(|e| failed(tr!("Could not create {path}: {error}", path = dir.join(RECORD).display(), error = e)))?;
    }
    let not_replaced = |path: &Path, e: std::io::Error| failed(tr!("Could not replace {path}: {error}", path = path.display(), error = e));
    let previous = || match theirs {
        Some(build) => adopt(dir, build).map(Some).map_err(|e| not_replaced(dir, e)),
        None => Ok(previous),
    };
    let given_back = |_: &std::io::Error| {
        if theirs.is_some() {
            abandon(dir);
        }
    };
    let program = match placing {
        Placing::File(name) => {
            let target = dir.join(name);
            heronite_platform::fs::make_executable(&part).map_err(failed)?;
            let previous = previous()?;
            files::put_program(dir, &part, &target).inspect_err(given_back).map_err(|e| not_replaced(&target, e))?;
            part_guard.keep();
            let program = files::recorded_name(dir, &target);
            let (mut placed, sums) = previous.map(|r| (r.files.unwrap_or_default(), r.sums)).unwrap_or_default();
            placed.extend(program.clone().filter(|p| !placed.contains(p)));
            (record.files, record.sums, record.program) = (Some(placed), sums, program);
            target
        }
        Placing::Archive(find) => {
            progress(Progress::Unpacking);
            let fresh = dir.join(APP_NEW);
            let _ = fs::remove_dir_all(&fresh);
            let fresh_guard = Leftover(Some(fresh.clone()));
            fs::create_dir_all(&fresh).map_err(failed)?;
            let scale = Scale::of_archive(&fresh, size);
            unpack(&part, &release.asset, &fresh, &scale, &stop)?;
            drop(part_guard);
            let inside = match find(&fresh) {
                Ok(inside) => inside,
                // Some projects zip the archive they build.
                Err(why) => match only_archive(&fresh).map_err(failed)? {
                    Some(inner) => {
                        let name = inner.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        // In a folder of its own: a link in the outer archive takes no file elsewhere.
                        let apart = fresh.join(INNER);
                        fs::create_dir(&apart).map_err(failed)?;
                        unpack(&inner, &name, &apart, &scale, &stop)?;
                        fs::remove_file(&inner).map_err(failed)?;
                        files::combine(&apart, inner.parent().unwrap_or(&fresh)).map_err(failed)?;
                        find(&fresh).map_err(failed)?
                    }
                    None => return Err(failed(why)),
                },
            };
            let root = record.root(dir);
            // Whoever installed it there left out a folder that holds everything.
            let unpacked = if record.flat { files::unwrapped(&fresh) } else { fresh.clone() };
            let relative = inside.strip_prefix(&unpacked).map(Path::to_path_buf).map_err(failed)?;
            heronite_platform::fs::make_executable(&inside).map_err(failed)?;
            if stop() {
                return Err(InstallError::Cancelled);
            }
            let program = root.join(relative);
            let (placed, sums) = files::shipped(&unpacked, dir, &root).map_err(failed)?;
            let name = files::recorded_name(dir, &program).unwrap_or_default();
            let old_program =
                previous()?.and_then(|r| r.program).or_else(|| find(&root).ok().and_then(|old| files::recorded_name(dir, &old)));
            files::swap_in(dir, &unpacked, old_program.as_deref(), &name).inspect_err(given_back).map_err(|e| not_replaced(&root, e))?;
            fresh_guard.keep();
            (record.files, record.sums, record.program) = (Some(placed), sums, Some(name));
            program
        }
    };
    if let Err(e) = write_record(dir, &record) {
        log::warn!("emulator install: writing {}: {e}", dir.join(RECORD).display());
    }
    Ok(program)
}

pub(crate) fn read_record(dir: &Path) -> Option<Record> {
    serde_json::from_str(&fs::read_to_string(dir.join(RECORD)).ok()?).ok()
}

pub(super) fn write_record(dir: &Path, record: &Record) -> std::io::Result<()> {
    fs::write(dir.join(RECORD), serde_json::to_string_pretty(record)?)
}

/// True if `dir` is empty/new or already managed by Heronite for `repo`.
pub fn takes(dir: &Path, repo: &str) -> bool {
    match read_record(dir) {
        Some(record) => record.repo.eq_ignore_ascii_case(repo),
        None => !is_foreign(dir),
    }
}

/// Existing build installed by another launcher, to be adopted on update.
pub struct Theirs<'a> {
    pub repo: &'a str,
    pub tag: &'a str,
    pub program: &'a Path,
    pub files: Option<&'a [String]>,
    /// Install timestamp in Unix seconds; files modified later are treated as user data.
    pub at: i64,
}

fn adopt(dir: &Path, build: &Theirs) -> std::io::Result<Record> {
    // The record of a build removed since, or of a takeover that was cut short, says nothing now.
    let stale = |r: Record| !r.has_build() || (r.flat && r.repo.eq_ignore_ascii_case(build.repo));
    if !read_record(dir).is_some_and(stale) && fs::symlink_metadata(dir.join(RECORD)).is_ok() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    let files: Option<Vec<String>> = build.files.map(|files| files.iter().filter(|f| files::is_inside(f)).cloned().collect());
    let record = Record {
        repo: build.repo.into(),
        tag: build.tag.into(),
        asset: String::new(),
        installed_at: String::new(),
        sums: files.as_ref().map(|files| files::sums_since(dir, files, build.at)).unwrap_or_default(),
        files,
        program: files::recorded_name(dir, build.program),
        flat: true,
    };
    write_record(dir, &record)?;
    Ok(record)
}

fn abandon(dir: &Path) {
    if let Err(e) = fs::remove_file(dir.join(RECORD)) {
        log::warn!("emulator install: {}: {e}", dir.join(RECORD).display());
    }
}

#[cfg(test)]
pub(crate) fn mark_as_build(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let record = Record {
        repo: "o/r".into(),
        tag: "v1".into(),
        asset: "a".into(),
        installed_at: String::new(),
        files: None,
        sums: BTreeMap::new(),
        program: None,
        flat: false,
    };
    write_record(dir, &record).unwrap();
}

pub(super) fn is_leftover(name: &str) -> bool {
    name == APP_NEW || name == APP_OLD || (name.starts_with('.') && name.ends_with(".part"))
}

// Non-empty directory without Heronite's record; avoid clobbering user files.
fn is_foreign(dir: &Path) -> bool {
    read_record(dir).is_none()
        && fs::read_dir(dir).is_ok_and(|entries| entries.flatten().any(|e| !is_leftover(&e.file_name().to_string_lossy())))
}

// Stable across versions so updates replace in place without invalidating registered paths.
fn file_name(download: &Download, release: &Release, name: &str, windows_binary: Option<&str>) -> String {
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { '_' }).collect();
    let safe = safe.trim().trim_matches('.').to_string();
    let safe = if safe.is_empty() { "emulator".to_string() } else { safe };
    let asset = release.asset.to_ascii_lowercase();
    if asset.ends_with(".appimage") {
        return format!("{safe}.AppImage");
    }
    if asset.ends_with(".exe") {
        return windows_binary.map(String::from).unwrap_or_else(|| format!("{safe}.exe"));
    }
    match download.asset.suffix.strip_prefix('.').filter(|ext| !ext.is_empty() && !ext.contains('.')) {
        Some(ext) => format!("{safe}.{ext}"),
        None => safe,
    }
}

// Shallowest case-insensitive match (`pattern` or `*suffix`).
pub(crate) fn find_program(root: &Path, pattern: &str) -> Option<PathBuf> {
    let pattern = pattern.to_ascii_lowercase();
    let fits = |name: &str| {
        let name = name.to_ascii_lowercase();
        match pattern.strip_prefix('*') {
            Some(end) => name.ends_with(end),
            None => name == pattern,
        }
    };
    let mut level = vec![root.to_path_buf()];
    for _ in 0..8 {
        let mut next = Vec::new();
        let mut found = Vec::new();
        for dir in &level {
            let Ok(entries) = fs::read_dir(dir) else { continue };
            for e in entries.flatten() {
                let Ok(kind) = e.file_type() else { continue };
                if kind.is_dir() {
                    next.push(e.path());
                } else if fits(&e.file_name().to_string_lossy()) {
                    found.push(e.path());
                }
            }
        }
        found.sort();
        if let Some(first) = found.into_iter().next() {
            return Some(first);
        }
        if next.is_empty() {
            return None;
        }
        next.sort();
        level = next;
    }
    None
}

fn only_archive(root: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut archives = files::list(root)?.into_iter().filter(|f| is_archive(f));
    let first = archives.next();
    Ok(first.filter(|_| archives.next().is_none()).map(|f| root.join(f)))
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
