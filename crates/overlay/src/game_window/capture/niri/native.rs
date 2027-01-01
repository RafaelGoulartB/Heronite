use std::fs;
use std::io::{self, BufRead, BufReader, Cursor, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{open, openat, unlinkat, AtFlags, Mode, OFlags};
use rustix::process::geteuid;
use serde_json::json;

use super::{read_events, read_reply, request, Response, Socket, Window};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PNG: u64 = 64 * 1024 * 1024;
const MAX_DECODED: usize = 128 * 1024 * 1024;
const FILENAME: &str = "window.png";

pub(super) fn prepare(events: &Socket) -> Option<Destination> {
    if !supports_path(request(b"\"Version\"\n", Some(events))?) {
        return None;
    }
    Destination::new(Path::new(&std::env::var_os("XDG_RUNTIME_DIR")?))
}

pub(super) struct Destination {
    directory: Option<tempfile::TempDir>,
    parent: fs::File,
    original: fs::Metadata,
    path: PathBuf,
}

impl Destination {
    fn new(runtime: &Path) -> Option<Self> {
        if !runtime.is_absolute() || runtime.canonicalize().ok()? != runtime {
            return None;
        }
        let root = fs::symlink_metadata(runtime).ok()?;
        if !root.is_dir() || root.uid() != geteuid().as_raw() || root.mode() & 0o022 != 0 {
            return None;
        }
        // niri creates the file itself. Make its parent private from birth,
        // unique across concurrent captures and removed even on early returns.
        let directory = tempfile::Builder::new()
            .prefix(".heronite-")
            .rand_bytes(16)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(runtime)
            .ok()?;
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let parent = fs::File::from(open(directory.path(), flags, Mode::empty()).ok()?);
        let original = parent.metadata().ok()?;
        let path = directory.path().join(FILENAME);
        Some(Self { directory: Some(directory), parent, original, path })
    }

    fn owns(&self, current: &fs::Metadata) -> bool {
        (current.dev(), current.ino()) == (self.original.dev(), self.original.ino())
    }

    fn cleanup(&mut self) -> Option<()> {
        let directory = self.directory.take()?;
        let current = fs::symlink_metadata(directory.path()).ok();
        if let Some(meta) = current.as_ref().filter(|m| self.owns(m)) {
            directory.close().ok()?;
            return (meta.mode() & 0o077 == 0).then_some(());
        }
        // The name was replaced. Remove our file through the pinned descriptor
        // and keep TempDir from recursively deleting somebody else's directory.
        let _ = unlinkat(&self.parent, FILENAME, AtFlags::empty());
        let path = directory.keep();
        if current.is_some_and(|m| m.is_symlink()) {
            let _ = fs::remove_file(&path);
        }
        // A rename can leave our empty directory beside the replacement.
        // Resolve only our descriptor and never recurse at the new name.
        let moved = fs::read_link(format!("/proc/self/fd/{}", self.parent.as_raw_fd())).ok()?;
        if moved.parent() == path.parent() && self.owns(&fs::symlink_metadata(&moved).ok()?) {
            let _ = fs::remove_dir(moved);
        }
        None
    }

    pub(super) fn capture(self, window: &Window, events: &mut BufReader<Socket>) -> Option<Vec<u8>> {
        // A focus query ran since creation. Check the name that niri will
        // open, including dangling symlinks, before making any request to write.
        let current = fs::symlink_metadata(self.directory.as_ref()?.path()).ok()?;
        if !self.owns(&current) || current.mode() & 0o077 != 0 {
            return None;
        }
        if !fs::symlink_metadata(&self.path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            return None;
        }
        let path = self.path.to_str()?;
        let action = json!({"Action": {"ScreenshotWindow": {
            "id": window.id,
            "write_to_disk": true,
            "send_notification": false,
            "show_pointer": false,
            "path": path,
        }}});
        let deadline = Instant::now() + CAPTURE_TIMEOUT;
        let ack: String = read_reply(request(format!("{action}\n").as_bytes(), Some(events.get_ref()))?)?;
        if ack != "Handled" {
            return None;
        }
        events.get_mut().deadline = Some(deadline);
        if !read_events(events, window, Some(path)) {
            return None;
        }
        events.get_mut().deadline = None;
        self.read(deadline, MAX_PNG)
    }

    fn read(mut self, deadline: Instant, limit: u64) -> Option<Vec<u8>> {
        if Instant::now() >= deadline {
            return None;
        }
        // Pin the original directory across the IPC request. Never follow a
        // replacement link or block opening a FIFO before checking the file.
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let mut file = fs::File::from(openat(&self.parent, FILENAME, flags, Mode::empty()).ok()?);
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.uid() != geteuid().as_raw() || meta.nlink() != 1 || !(1..=limit).contains(&meta.len()) {
            return None;
        }
        // Compare timestamps from the same filesystem, at its own resolution.
        if meta.modified().ok()? < self.original.modified().ok()? {
            return None;
        }
        let mut bytes = vec![0; usize::try_from(meta.len()).ok()?];
        file.read_exact(&mut bytes).ok()?;
        let after = file.metadata().ok()?;
        if after.len() != meta.len() || after.nlink() != 1 || after.modified().ok()? != meta.modified().ok()? {
            return None;
        }
        self.cleanup()?;
        validate_png(&bytes, deadline)?;
        Some(bytes)
    }
}

impl Drop for Destination {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

// Check through IEND, including compressed data and checksums. A signature
// alone would accept an interrupted write. Decode only one row at a time.
fn validate_png(bytes: &[u8], deadline: Instant) -> Option<()> {
    let mut input = Cursor::new(bytes);
    let decoder = png::Decoder::new_with_limits(&mut input, png::Limits { bytes: MAX_DECODED });
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control.is_some() || reader.output_buffer_size()? > MAX_DECODED {
        return None;
    }
    while reader.next_row().ok()?.is_some() {
        if Instant::now() >= deadline {
            return None;
        }
    }
    reader.finish().ok()?;
    (input.position() == bytes.len() as u64 && Instant::now() < deadline).then_some(())
}

// Older compositors can silently ignore the path and write to the user's
// screenshots folder. Only use the known 26.12 protocol, including patch builds.
pub(super) fn supports_path(reader: impl BufRead) -> bool {
    let Some(Response::Version(version)) = read_reply(reader) else { return false };
    let release = match version.split_once(" (") {
        None => &version,
        Some((release, "unknown commit)")) => release,
        Some((release, build)) => {
            let Some(build) = build.strip_suffix(')') else { return false };
            let commit = if let Some(commit) = build.strip_prefix("git commit ") {
                commit
            } else {
                // Packaged builds may report a short commit hash and a local build tag.
                let Some((hash, tag)) = build.split_once('-') else { return false };
                if !(7..=40).contains(&hash.len()) || tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return false;
                }
                hash
            };
            if commit.is_empty() || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                return false;
            }
            release
        }
    };
    release == "26.12" || release.strip_prefix("26.12.").is_some_and(|n| n.parse::<u32>().is_ok() && !n.starts_with('+'))
}

#[cfg(test)]
mod tests;
