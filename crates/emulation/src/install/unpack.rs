//! Unpacking the archive of a release: what the program itself reads (zip) and what a tool of the
//! system does (tar, 7z, rar), never outside the folder nor past what a build may weigh.

use std::cell::Cell;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use heronite_i18n::tr;
use heronite_launch::net::CANCELLED;
use heronite_launch::probe::{Probe, SystemProbe};

use super::files;
use super::InstallError;

/// An archive may unpack to this many times its size, and to `LEAST_ROOM` whatever its size.
const MOST_TIMES: u64 = 20;
const LEAST_ROOM: u64 = 8 << 30;
/// The longest path a link in an archive may have, what Linux takes.
#[cfg(unix)]
const LONGEST_LINK: u64 = 4096;

const TARS: [&str; 7] = [".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar.zst"];

/// Whether `name` is an archive [`unpack`] unpacks.
pub fn is_archive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".zip", ".7z", ".rar"].iter().chain(&TARS).any(|e| lower.ends_with(e))
}

/// Weighs what is unpacked in `folder` now and then, whatever unpacks it: a small archive can hold
/// enough to fill the disk.
pub(super) struct Scale<'a> {
    folder: &'a Path,
    most: u64,
    every: Duration,
    next: Cell<Instant>,
    over: Cell<bool>,
}

impl<'a> Scale<'a> {
    /// For what an archive of `size` bytes, or one in it, unpacks to in `folder`.
    pub(super) fn of_archive(folder: &'a Path, size: u64) -> Self {
        Self::new(folder, size.saturating_mul(MOST_TIMES).max(LEAST_ROOM), Duration::from_secs(1))
    }

    pub(super) fn new(folder: &'a Path, most: u64, every: Duration) -> Self {
        Self { folder, most, every, next: Cell::new(Instant::now() + every), over: Cell::new(false) }
    }

    fn weigh(&self) -> bool {
        let start = Instant::now();
        self.over.set(files::weight(self.folder) > self.most);
        // Thousands of files take a while to ask: that is kept to a small part of the time.
        self.next.set(Instant::now() + self.every.max(start.elapsed() * 10));
        self.over.get()
    }

    fn is_over(&self) -> bool {
        self.over.get() || (Instant::now() >= self.next.get() && self.weigh())
    }
}

/// Unpacks `archive` (its kind from `name`) into `dest`, a folder of what `scale` weighs.
pub(super) fn unpack(archive: &Path, name: &str, dest: &Path, scale: &Scale, stop: &dyn Fn() -> bool) -> Result<(), InstallError> {
    let unpacked = unpack_with(archive, name, dest, &|| stop() || scale.is_over());
    if stop() {
        return Err(InstallError::Cancelled);
    }
    let unpacked = match scale.over.get() || scale.weigh() {
        true => Err(format!("it holds more than {} GB", scale.most >> 30)),
        false => unpacked,
    };
    unpacked.map_err(|e| InstallError::Failed(tr!("Could not unpack {file}: {error}", file = name, error = e)))
}

/// Errors are in English, put inside a translated sentence by the caller; [`CANCELLED`] when
/// `cancel` said stop.
fn unpack_with(archive: &Path, name: &str, dest: &Path, cancel: &dyn Fn() -> bool) -> Result<(), String> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        unzip(archive, dest, cancel)
    } else if let Some(kind) = ["7z", "rar"].into_iter().find(|k| lower.ends_with(&format!(".{k}"))) {
        let mut cmd = seven_zip_command(archive, dest).ok_or_else(|| format!("nothing on this computer unpacks a {kind} archive"))?;
        run_tool(&mut cmd, cancel)
    } else if TARS.iter().any(|e| lower.ends_with(e)) {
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
pub(super) fn unzip(archive: &Path, dest: &Path, cancel: &dyn Fn() -> bool) -> Result<(), String> {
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
            let mut target = String::new();
            (&mut entry).take(LONGEST_LINK + 1).read_to_string(&mut target).map_err(|e| e.to_string())?;
            if target.len() as u64 > LONGEST_LINK {
                return Err(format!("{} is not a link", out.display()));
            }
            // A link may only point inside the folder.
            let target = Path::new(&target);
            let escapes = target.is_absolute() || target.components().any(|c| matches!(c, std::path::Component::ParentDir));
            if !escapes {
                std::os::unix::fs::symlink(target, &out).map_err(|e| e.to_string())?;
            }
            continue;
        }
        let mut f = fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        copy(&mut entry, &mut f, cancel).map_err(|e| format!("{}: {e}", out.display()))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            heronite_platform::fs::set_mode(&out, mode & 0o777).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// [`std::io::copy`] that `cancel` can stop.
fn copy(from: &mut dyn Read, to: &mut fs::File, cancel: &dyn Fn() -> bool) -> std::io::Result<()> {
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel() {
            return Err(std::io::Error::other(CANCELLED));
        }
        match from.read(&mut buf)? {
            0 => return Ok(()),
            n => to.write_all(&buf[..n])?,
        }
    }
}
