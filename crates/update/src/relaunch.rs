use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

/// Starts `appimage` in its own session, detached from this process, which
/// is about to exit.
pub fn relaunch(appimage: &Path) -> io::Result<u32> {
    launch(appimage, &[])
}

/// Starts `program` with `args` like [`relaunch`]: detached, in the home
/// folder, without this process's input and output. On Windows it also
/// leaves the job object this process may run in (a launcher, a terminal),
/// when that job allows it, so closing the job does not end it.
pub fn launch(program: &Path, args: &[OsString]) -> io::Result<u32> {
    #[cfg(target_os = "linux")]
    mark_fds_cloexec();
    let home = heronite_platform::dirs::home().filter(|h| h.is_dir()).unwrap_or_else(|| "/".into());
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(home).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    heronite_platform::process::detach(&mut cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `detach`'s flags (DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP) and
        // CREATE_BREAKAWAY_FROM_JOB. A job that forbids breaking away makes
        // CreateProcess fail with ERROR_ACCESS_DENIED: then it starts inside.
        const DETACHED: u32 = 0x0000_0008 | 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        cmd.creation_flags(DETACHED | CREATE_BREAKAWAY_FROM_JOB);
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(5) => {
                cmd.creation_flags(DETACHED);
            }
            other => return other.map(|child| child.id()),
        }
    }
    cmd.spawn().map(|child| child.id())
}

#[cfg(target_os = "linux")]
fn mark_fds_cloexec() {
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else { return };
    for fd in entries.flatten().filter_map(|e| e.file_name().to_str()?.parse::<libc::c_int>().ok()) {
        if fd <= 2 {
            continue;
        }
        // SAFETY: F_GETFD / F_SETFD only change this descriptor's flags; a
        // descriptor closed meanwhile (the directory listing's own) just fails.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
}
