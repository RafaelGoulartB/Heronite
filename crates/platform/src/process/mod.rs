//! Processes: whether one lives, stopping it, process groups and detached
//! starts.

use std::process::{Child, Command, ExitStatus};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as sys;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;

#[cfg(all(windows, test))]
pub(crate) use windows::split_command_line_for_tests;
#[cfg(windows)]
pub use windows::{
    command_line, exe_path, group_of, group_pids, in_tracked_group, package_application, package_family, session_id, snapshot, start_time,
    ProcessEntry,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
}

/// Whether `pid` names a live process (one we may not signal counts).
pub fn is_alive(pid: u32) -> bool {
    pid > 0 && sys::is_alive(pid)
}

/// Sends `sig` to the process `pid`. Never to pid 0 or 1.
pub fn signal(pid: u32, sig: Signal) {
    if pid > 1 {
        sys::signal(pid, sig);
    }
}

/// The child `cmd` starts leads a group of its own (see the module docs).
pub fn new_group(cmd: &mut Command) -> &mut Command {
    sys::new_group(cmd)
}

/// [`new_group`] for a helper program (a command-line tool the app runs and
/// reads): on Windows it gets a console of its own without a window (Windows
/// would open one for every such tool a windowed app starts), where
/// [`ask_to_stop`] sends Ctrl+C.
pub fn new_helper_group(cmd: &mut Command) -> &mut Command {
    sys::new_helper_group(cmd)
}

/// Starts following the group of `child` (a job object on Windows).
pub fn track_group(child: &Child) {
    sys::track_group(child);
}

/// Whether any process of the group `leader` started is left.
pub fn group_alive(leader: u32) -> bool {
    leader > 1 && sys::group_alive(leader)
}

/// Sends `sig` to every process of the group of `leader`.
pub fn signal_group(leader: u32, sig: Signal) {
    if leader > 1 {
        sys::signal_group(leader, sig);
    }
}

/// Asks a helper (a command-line program started from a
/// [`new_helper_group`] command) to stop, the way each system asks one.
pub fn ask_to_stop(pid: u32, whole_group: bool) {
    if pid > 1 {
        sys::ask_to_stop(pid, whole_group);
    }
}

/// Asks a helper to stop the way Ctrl+C in its terminal would: SIGINT on
/// Unix, for programs that finish their work only on Ctrl+C (SIGTERM ends
/// Comet at once); [`ask_to_stop`] on Windows. Returns at once.
pub fn interrupt(pid: u32) {
    if pid > 1 {
        sys::interrupt(pid);
    }
}

/// Call it first thing in `main` of a program that runs helpers.
pub fn init_stop_helper() {
    sys::init_stop_helper();
}

/// Makes `print!` reach the terminal that started this program, for a
/// command that prints and exits (`--display-probe`) from the windowed
/// release build, which has no console of its own.
pub fn attach_parent_console() {
    sys::attach_parent_console();
}

/// The child `cmd` starts is on its own: a new session on Unix (`setsid`),
/// no console and no job of ours on Windows.
pub fn detach(cmd: &mut Command) -> &mut Command {
    sys::detach(cmd)
}

/// The signal that ended a process (`None` when it exited, and always on
/// Windows).
pub fn exit_signal(status: &ExitStatus) -> Option<i32> {
    sys::exit_signal(status)
}

/// Milliseconds of a clock that only moves forward and that the next run of
/// the app reads the same during this boot (`CLOCK_MONOTONIC` on Linux, the
/// tick count on Windows). Unlike an `Instant`, it can be written down.
pub fn monotonic_ms() -> u64 {
    sys::monotonic_ms()
}
