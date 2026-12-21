//! Downloading a project's own build into the `<catalog id>` folder of the downloads folder
//! (`prefs::downloads_dir`): streamed to a `.part` file, checked against GitHub's SHA-256,
//! unpacked into a temporary folder and only then swapped into place, so a cancelled or failed
//! update never breaks the install before it.
//!
//! The downloads folder is the user's to pick, so a build's folder is known by the record left in
//! it ([`RECORD`]) and nothing is replaced or deleted in a folder without one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use heronite_i18n::tr;
use heronite_launch::net::{Net, CANCELLED};
use heronite_launch::probe::{Probe, SystemProbe};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::release::Release;
use super::sources::{Download, Package};
use super::{InstallError, Progress};

/// The folder an archive is unpacked into, under the emulator's folder.
pub(crate) const APP_DIR: &str = "app";
/// What a download wrote, next to it: it marks the folder as a build Heronite downloaded, and
/// names the version so a later one can offer updates.
pub(crate) const RECORD: &str = "install.json";
/// The unpacked archive before it is swapped in, and the build it replaces until then.
const APP_NEW: &str = ".app-new";
const APP_OLD: &str = ".app-old";

/// What [`RECORD`] holds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub repo: String,
    pub tag: String,
    pub asset: String,
    pub installed_at: String,
}

/// Removes a file or folder when dropped, unless [`kept`](Leftover::keep).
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

/// Downloads `release` (picked for `download`) into `dir` and places the program: returns its
/// path. `name` is the emulator's name (the AppImage's file name, stable across versions so an
/// update replaces it in place); `windows_binary` the name a Windows program is given.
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
    let stop = || cancel.load(Ordering::Relaxed);
    if is_foreign(dir) {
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
    let received = |got: u64, total: Option<u64>| {
        let total = total.or((release.size > 0).then_some(release.size));
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|at| at.elapsed() >= Duration::from_millis(100)) || Some(got) == total {
            *last = Some(Instant::now());
            progress(Progress::Downloading { received: got, total });
        }
    };
    progress(Progress::Downloading { received: 0, total: (release.size > 0).then_some(release.size) });
    net.download_progress(&release.url, &part, &stop, &received).map_err(|e| {
        if e == CANCELLED || stop() {
            InstallError::Cancelled
        } else {
            failed(tr!("The download failed: {error}", error = e))
        }
    })?;
    if stop() {
        return Err(InstallError::Cancelled);
    }
    let size = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if release.size > 0 && size != release.size {
        return Err(failed(tr!("The download is damaged (its size or checksum is not the published one). Try again.")));
    }
    if let Some(expected) = &release.sha256 {
        let actual = sha256_of(&part).map_err(failed)?;
        if &actual != expected {
            return Err(failed(tr!("The download is damaged (its size or checksum is not the published one). Try again.")));
        }
    }
    let record = Record {
        repo: release.repo.clone(),
        tag: release.tag.clone(),
        asset: release.asset.clone(),
        installed_at: chrono::Utc::now().to_rfc3339(),
    };
    // A program is never in the folder without its record: the folder would no longer be known
    // as Heronite's. (A build already there keeps its own record until the new one is in.)
    if read_record(dir).is_none() {
        write_record(dir, &record)
            .map_err(|e| failed(tr!("Could not create {path}: {error}", path = dir.join(RECORD).display(), error = e)))?;
    }
    let program = match download.package {
        Package::File => {
            let target = dir.join(file_name(download, release, name, windows_binary));
            heronite_platform::fs::make_executable(&part).map_err(failed)?;
            heronite_platform::fs::rename_replacing(&part, &target)
                .map_err(|e| failed(tr!("Could not replace {path}: {error}", path = target.display(), error = e)))?;
            part_guard.keep();
            target
        }
        Package::Archive { exe } => {
            progress(Progress::Unpacking);
            let fresh = dir.join(APP_NEW);
            let _ = fs::remove_dir_all(&fresh);
            let fresh_guard = Leftover(Some(fresh.clone()));
            fs::create_dir_all(&fresh).map_err(failed)?;
            unpack(&part, &release.asset, &fresh, &stop).map_err(|e| {
                if e == CANCELLED || stop() {
                    InstallError::Cancelled
                } else {
                    failed(tr!("Could not unpack {file}: {error}", file = release.asset, error = e))
                }
            })?;
            drop(part_guard);
            let Some(inside) = find_program(&fresh, exe) else {
                return Err(failed(tr!("{file} does not have {program} inside.", file = release.asset, program = exe)));
            };
            let relative = inside.strip_prefix(&fresh).map(Path::to_path_buf).map_err(failed)?;
            heronite_platform::fs::make_executable(&inside).map_err(failed)?;
            if stop() {
                return Err(InstallError::Cancelled);
            }
            swap_in(dir, &fresh)
                .map_err(|e| failed(tr!("Could not replace {path}: {error}", path = dir.join(APP_DIR).display(), error = e)))?;
            fresh_guard.keep();
            dir.join(APP_DIR).join(relative)
        }
    };
    if let Err(e) = write_record(dir, &record) {
        log::warn!("emulator install: writing {}: {e}", dir.join(RECORD).display());
    }
    Ok(program)
}

/// The record of the build in `dir`, when Heronite downloaded one there.
pub(crate) fn read_record(dir: &Path) -> Option<Record> {
    serde_json::from_str(&fs::read_to_string(dir.join(RECORD)).ok()?).ok()
}

fn write_record(dir: &Path, record: &Record) -> std::io::Result<()> {
    fs::write(dir.join(RECORD), serde_json::to_string_pretty(record)?)
}

/// Makes `dir` a build's folder, as a download would.
#[cfg(test)]
pub(crate) fn mark_as_build(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let record = Record { repo: "o/r".into(), tag: "v1".into(), asset: "a".into(), installed_at: String::new() };
    write_record(dir, &record).unwrap();
}

/// What a download that was interrupted may have left in its folder.
fn is_leftover(name: &str) -> bool {
    name == APP_NEW || name == APP_OLD || (name.starts_with('.') && name.ends_with(".part"))
}

/// `dir` has something in it and no record of Heronite's: someone else's folder (the user picked
/// `~/.config` and this is their RetroArch settings), where a download would replace their files.
fn is_foreign(dir: &Path) -> bool {
    read_record(dir).is_none()
        && fs::read_dir(dir).is_ok_and(|entries| entries.flatten().any(|e| !is_leftover(&e.file_name().to_string_lossy())))
}

/// Deletes the build in `dir` that runs `program`: only what Heronite put there (the unpacked
/// archive or the program, what an interrupted download left, the record). The folder goes too
/// unless the user keeps something else in it.
pub(crate) fn remove_build(dir: &Path, program: &Path) -> std::io::Result<()> {
    let gone = |res: std::io::Result<()>| match res {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    for name in [APP_DIR, APP_NEW, APP_OLD] {
        let unpacked = dir.join(name);
        if unpacked.is_dir() {
            gone(fs::remove_dir_all(&unpacked))?;
        }
    }
    if program.parent() == Some(dir) {
        gone(fs::remove_file(program))?;
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') && name.ends_with(".part") {
            gone(fs::remove_file(entry.path()))?;
        }
    }
    // Last: until then the folder is still known as Heronite's, and removing can be tried again.
    gone(fs::remove_file(dir.join(RECORD)))?;
    let _ = fs::remove_dir(dir);
    Ok(())
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The program's file name: the same for every version, so an update replaces it in place and
/// the emulator's registered path stays valid.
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

/// Moves `fresh` in as `<dir>/app`; the previous one comes back when that fails.
fn swap_in(dir: &Path, fresh: &Path) -> std::io::Result<()> {
    let app = dir.join(APP_DIR);
    let old = dir.join(APP_OLD);
    let _ = fs::remove_dir_all(&old);
    let had = app.exists();
    if had {
        heronite_platform::fs::rename_replacing(&app, &old)?;
    }
    if let Err(e) = heronite_platform::fs::rename_replacing(fresh, &app) {
        if had {
            let _ = heronite_platform::fs::rename_replacing(&old, &app);
        }
        return Err(e);
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

/// The program in an unpacked folder: `pattern` is a file name or `*` and how the name ends,
/// letter case aside. The shallowest match wins (then the first by name).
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

/// Unpacks `archive` (its kind from `name`) into `dest`. Errors are in English, put inside a
/// translated sentence by the caller; [`CANCELLED`] when `cancel` said stop.
fn unpack(archive: &Path, name: &str, dest: &Path, cancel: &dyn Fn() -> bool) -> Result<(), String> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        unzip(archive, dest, cancel)
    } else if lower.ends_with(".7z") {
        let mut cmd = seven_zip_command(archive, dest).ok_or_else(|| "nothing on this computer unpacks a 7z archive".to_string())?;
        run_tool(&mut cmd, cancel)
    } else if [".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar.zst"].iter().any(|e| lower.ends_with(e)) {
        heronite_launch::net::extract_tar(archive, dest, 0, cancel)
    } else {
        Err(format!("unknown kind of archive: {name}"))
    }
}

fn run_tool(cmd: &mut Command, cancel: &dyn Fn() -> bool) -> Result<(), String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let out = heronite_data::proc::Run::new()
        .poll(cancel)
        .grace(Duration::from_secs(3))
        .run(cmd)
        .map_err(|e| format!("could not run {program}: {e}"))?;
    if out.aborted {
        Err(CANCELLED.into())
    } else if out.success() {
        Ok(())
    } else {
        Err(format!("{program} failed: {}", heronite_data::proc::last_lines(&out.stderr_text(), 3).trim()))
    }
}

/// 7-Zip (`7z`, `7zz`, `7za`, or in its usual folder on Windows), else a `tar` that is libarchive's
/// (`bsdtar`, Windows' own `tar.exe`).
fn seven_zip_command(archive: &Path, dest: &Path) -> Option<Command> {
    let mut seven = ["7z", "7zz", "7za"].into_iter().find_map(|n| SystemProbe.which(n));
    if seven.is_none() && cfg!(windows) {
        seven = std::env::var_os("ProgramFiles")
            .map(|p| Path::new(&p).join("7-Zip").join("7z.exe"))
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned());
    }
    if let Some(program) = seven {
        let mut cmd = Command::new(program);
        cmd.arg("x").arg("-y").arg(format!("-o{}", dest.display())).arg(archive);
        return Some(cmd);
    }
    let tars: &[&str] = if cfg!(windows) { &["tar"] } else { &["bsdtar"] };
    let tar = tars.iter().find_map(|n| SystemProbe.which(n))?;
    let mut cmd = Command::new(tar);
    cmd.arg("-xf").arg(archive).arg("-C").arg(dest);
    Some(cmd)
}

/// Unpacks a zip archive, refusing entries that would land outside `dest`.
fn unzip(archive: &Path, dest: &Path, cancel: &dyn Fn() -> bool) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        if cancel() {
            return Err(CANCELLED.into());
        }
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(relative) = entry.enclosed_name() else {
            return Err(format!("{} would be written outside the folder", entry.name().unwrap_or_default()));
        };
        let out = dest.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        #[cfg(unix)]
        if entry.is_symlink() {
            use std::io::Read;
            let mut target = String::new();
            entry.read_to_string(&mut target).map_err(|e| e.to_string())?;
            // A link may only point inside the folder.
            let target = Path::new(&target);
            let escapes = target.is_absolute() || target.components().any(|c| matches!(c, std::path::Component::ParentDir));
            if !escapes {
                std::os::unix::fs::symlink(target, &out).map_err(|e| e.to_string())?;
            }
            continue;
        }
        let mut f = fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        std::io::copy(&mut entry, &mut f).map_err(|e| format!("{}: {e}", out.display()))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            heronite_platform::fs::set_mode(&out, mode & 0o777).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
