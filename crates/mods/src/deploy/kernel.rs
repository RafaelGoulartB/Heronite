//! The game inherits a private mount namespace. All namespace operations run
//! in a fresh, single-threaded invocation of Heronite, never in the UI process.
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use heronite_i18n::tr;

pub const WRAP: &str = "--heronite-mod-overlay";
pub const STEAM: &str = "--heronite-steam-overlay";
const PROBE: &str = "--heronite-overlay-probe";
const LEASE: &str = ".kernel-session";

/// A durable Steam launch option must be a transparent pass-through when
/// launching outside Heronite, including after an interrupted session.
pub(super) fn active(layers: &Path) -> io::Result<bool> {
    let file = match File::open(layers.join(LEASE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

pub(crate) fn in_use(root: &Path, game: &Path) -> bool {
    let Ok(game) = game.canonicalize() else { return false };
    fs::read_dir(root).into_iter().flatten().flatten().any(|entry| {
        let layers = entry.path().join(".layers");
        active(&layers).unwrap_or(false) && layers.join("game").canonicalize().is_ok_and(|path| path == game)
    })
}

pub(super) fn prepare(layers: &Path) -> Result<File, String> {
    // Check the actual filesystems, user namespace policy and mount options
    // before opening a Steam URI or considering a child successfully started.
    let check = || -> io::Result<File> {
        let output = Command::new(std::env::current_exe()?).arg(PROBE).arg(layers).output()?;
        if !output.status.success() {
            return Err(io::Error::other(super::first_lines(&String::from_utf8_lossy(&output.stderr), output.status.code())));
        }
        normalize_upper(&layers.join("upper").canonicalize()?)?;
        let file = File::create_new(layers.join(LEASE))?;
        file.try_lock()?;
        Ok(file)
    };
    check().map_err(|e| {
        tr!(
            "Kernel OverlayFS is unavailable. Check user namespace and filesystem support or choose a FUSE backend in Mods → Game. {error}",
            error = e
        )
    })
}

/// Called before normal CLI parsing. Preserve non-UTF-8 game arguments and
/// exec in place so the launcher tracks the real process and its exit status.
pub fn handle_cli() {
    let mut args = std::env::args_os().skip(1);
    let Some(mode) = args.next() else { return };
    if mode != WRAP && mode != STEAM && mode != PROBE {
        return;
    }
    if let Err(e) = run(&mode, &mut args) {
        eprintln!("Heronite OverlayFS: {e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn run(mode: &OsStr, args: &mut impl Iterator<Item = OsString>) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid overlay command");
    let dir = args.next().ok_or_else(invalid)?;
    let layers = Path::new(&dir);
    if mode == PROBE {
        return enter(layers);
    }
    if args.next().as_deref() != Some(OsStr::new("--")) {
        return Err(invalid());
    }
    let program = args.next().ok_or_else(invalid)?;
    if active(layers)? {
        enter(layers)?;
    } else if mode != STEAM {
        return Err(io::Error::other("mod session is no longer active"));
    }
    Err(Command::new(program).args(args).exec())
}

fn syscall(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn enter(layers: &Path) -> io::Result<()> {
    let layers = layers.canonicalize()?;
    let game = layers.join("game").canonicalize()?;
    let parent = layers.parent().ok_or_else(|| io::Error::other("missing mod directory"))?;
    super::check_places(&game, parent).map_err(io::Error::other)?;
    let cwd = std::env::current_dir()?;
    let target = CString::new(game.as_os_str().as_bytes())?;
    // SAFETY: no pointers. This is the isolated helper, before any threads
    // start. A single identity mapping keeps Wine and Steam running as the user.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    // SAFETY: unshare only affects this helper. No other threads share its fs.
    syscall(unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) })?;
    fs::write("/proc/self/setgroups", "deny")?;
    fs::write("/proc/self/uid_map", format!("{uid} {uid} 1"))?;
    fs::write("/proc/self/gid_map", format!("{gid} {gid} 1"))?;
    // SAFETY: constant C path, unused arguments for a propagation change.
    syscall(unsafe { libc::mount(std::ptr::null(), c"/".as_ptr(), std::ptr::null(), libc::MS_REC | libc::MS_PRIVATE, std::ptr::null()) })?;
    // Lower paths are resolved before covering the game. Relative names also
    // keep commas and colons in user paths out of mount option parsing.
    std::env::set_current_dir(&layers)?;
    fs::create_dir_all("kernel-work")?;
    let opts = c"lowerdir=000:game,upperdir=upper,workdir=kernel-work,userxattr";
    // SAFETY: all arguments are NUL-terminated and live through the call.
    syscall(unsafe {
        libc::mount(c"overlay".as_ptr(), target.as_ptr(), c"overlay".as_ptr(), libc::MS_NOSUID | libc::MS_NODEV, opts.as_ptr().cast())
    })?;
    // Re-resolve a cwd inside the game, otherwise relative opens would keep
    // pointing into the original game directory underneath the mount.
    std::env::set_current_dir(cwd)
}

/// Both drivers recognize 0:0 character whiteouts and user.overlay.opaque.
/// Older FUSE mounts can also leave alternate markers. Install their kernel
/// equivalents first, and never overwrite a real file on a name collision.
fn normalize_upper(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let path = CString::new(dir.as_os_str().as_bytes())?;
    let mut flag = [0u8; 1];
    // SAFETY: valid C strings, with one writable byte for the attribute.
    let n = unsafe { libc::lgetxattr(path.as_ptr(), c"user.fuseoverlayfs.opaque".as_ptr(), flag.as_mut_ptr().cast(), flag.len()) };
    if n == -1 && !matches!(io::Error::last_os_error().raw_os_error(), Some(libc::ENODATA | libc::ENOTSUP)) {
        return Err(io::Error::last_os_error());
    }
    let opaque = || {
        // SAFETY: the path and name are C strings and the value is one byte.
        syscall(unsafe { libc::lsetxattr(path.as_ptr(), c"user.overlay.opaque".as_ptr(), c"y".as_ptr().cast(), 1, 0) })
    };
    if n == 1 && flag[0] == b'y' {
        opaque()?;
        // SAFETY: both C strings are live and the replacement is installed.
        syscall(unsafe { libc::lremovexattr(path.as_ptr(), c"user.fuseoverlayfs.opaque".as_ptr()) })?;
    }
    for item in fs::read_dir(dir)? {
        let item = item?;
        let kind = item.file_type()?;
        if kind.is_dir() {
            normalize_upper(&item.path())?;
            continue;
        }
        let name = item.file_name();
        let Some(hidden) = name.as_bytes().strip_prefix(b".wh.") else { continue };
        if !kind.is_file() || item.metadata()?.len() != 0 || matches!(hidden, b"" | b"." | b"..") {
            continue;
        }
        if hidden == b".wh..opq" {
            opaque()?;
        } else {
            let target = dir.join(OsStr::from_bytes(hidden));
            let cpath = CString::new(target.as_os_str().as_bytes())?;
            // SAFETY: valid path; device 0:0 is the kernel's deletion marker.
            if let Err(e) = syscall(unsafe { libc::mknod(cpath.as_ptr(), libc::S_IFCHR, 0) }) {
                if e.kind() != io::ErrorKind::AlreadyExists
                    || !target.symlink_metadata().is_ok_and(|m| m.file_type().is_char_device() && m.rdev() == 0)
                {
                    return Err(e);
                }
            }
        }
        fs::remove_file(item.path())?;
    }
    Ok(())
}
