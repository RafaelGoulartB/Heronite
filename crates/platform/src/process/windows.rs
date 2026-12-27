//! Processes on Windows: handles from `OpenProcess`, groups as job objects,
//! the process list from a Toolhelp snapshot, and Ctrl+C for helpers asked
//! to stop.

use std::collections::HashMap;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, GenerateConsoleCtrlEvent, GetConsoleProcessList, GetStdHandle, SetConsoleCtrlHandler,
    ATTACH_PARENT_PROCESS, CTRL_C_EVENT, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    QueryInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP,
    CREATE_NO_WINDOW, DETACHED_PROCESS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

use super::Signal;

struct Owned(HANDLE);

// SAFETY: a kernel handle may be used and closed from any thread.
unsafe impl Send for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and closed once.
        unsafe { CloseHandle(self.0) };
    }
}

fn open(pid: u32, access: u32) -> Option<Owned> {
    // SAFETY: OpenProcess has no preconditions; a null handle is a failure.
    let h = unsafe { OpenProcess(access, 0, pid) };
    (!h.is_null()).then_some(Owned(h))
}

pub(super) fn is_alive(pid: u32) -> bool {
    match open(pid, PROCESS_SYNCHRONIZE) {
        // SAFETY: waiting zero milliseconds on a handle we hold.
        Some(h) => unsafe { WaitForSingleObject(h.0, 0) == WAIT_TIMEOUT },
        // SAFETY: reads this thread's last error, set by OpenProcess.
        None => unsafe { GetLastError() == ERROR_ACCESS_DENIED },
    }
}

pub(super) fn signal(pid: u32, _sig: Signal) {
    if let Some(h) = open(pid, PROCESS_TERMINATE) {
        // SAFETY: a handle we hold with the right to terminate.
        unsafe { TerminateProcess(h.0, 1) };
    }
}

fn jobs() -> &'static Mutex<HashMap<u32, Owned>> {
    static JOBS: OnceLock<Mutex<HashMap<u32, Owned>>> = OnceLock::new();
    JOBS.get_or_init(Default::default)
}

pub(super) fn new_group(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP)
}

pub(super) fn track_group(child: &Child) {
    // SAFETY: an anonymous job with default security; null is a failure.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        log::warn!("CreateJobObjectW: {}", std::io::Error::last_os_error());
        return;
    }
    let job = Owned(job);
    // SAFETY: both handles are open; the child's belongs to `child`.
    if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle() as HANDLE) } == 0 {
        log::warn!("AssignProcessToJobObject({}): {}", child.id(), std::io::Error::last_os_error());
        return;
    }
    jobs().lock().unwrap_or_else(|e| e.into_inner()).insert(child.id(), job);
}

fn active_processes(job: &Owned) -> Option<u32> {
    // SAFETY: zeroed is a valid value of this plain C struct.
    let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the buffer is the struct the information class asks for.
    let ok = unsafe {
        QueryInformationJobObject(
            job.0,
            JobObjectBasicAccountingInformation,
            (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(info.ActiveProcesses)
}

pub(super) fn group_alive(leader: u32) -> bool {
    let mut jobs = jobs().lock().unwrap_or_else(|e| e.into_inner());
    match jobs.get(&leader).map(active_processes) {
        Some(Some(n)) if n > 0 => true,
        Some(_) => {
            jobs.remove(&leader);
            false
        }
        // Not started here (a game of an earlier run): only the process itself.
        None => is_alive(leader),
    }
}

pub(super) fn signal_group(leader: u32, sig: Signal) {
    let jobs = jobs().lock().unwrap_or_else(|e| e.into_inner());
    match jobs.get(&leader) {
        // SAFETY: a job handle we hold.
        Some(job) => unsafe {
            TerminateJobObject(job.0, 1);
        },
        None => signal(leader, sig),
    }
}

/// The processes of the group `leader` started here (its job).
pub fn group_pids(leader: u32) -> Vec<u32> {
    const ROOM: usize = 512;
    let jobs = jobs().lock().unwrap_or_else(|e| e.into_inner());
    let Some(job) = jobs.get(&leader) else { return Vec::new() };
    let head = std::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>().div_ceil(std::mem::size_of::<usize>());
    let mut buf = vec![0usize; head + ROOM];
    // SAFETY: the buffer is aligned for the struct (its ids are `usize`) and as long as said.
    let ok = unsafe {
        QueryInformationJobObject(
            job.0,
            JobObjectBasicProcessIdList,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(buf.as_slice()) as u32,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        // Also with more processes than there is room for: no game has.
        return Vec::new();
    }
    let list = buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
    // SAFETY: the call filled the struct and `NumberOfProcessIdsInList` ids after its two counts,
    // within the buffer.
    unsafe {
        let ids = std::ptr::addr_of!((*list).ProcessIdList).cast::<usize>();
        let n = ((*list).NumberOfProcessIdsInList as usize).min(ROOM);
        std::slice::from_raw_parts(ids, n).iter().map(|id| *id as u32).collect()
    }
}

/// Whether `pid` runs in one of the groups started here (the job of a game
/// the app launched, or of a program that game started).
pub fn in_tracked_group(pid: u32) -> bool {
    let Some(process) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
    let jobs = jobs().lock().unwrap_or_else(|e| e.into_inner());
    jobs.values().any(|job| {
        let mut inside = 0;
        // SAFETY: both handles are open; `inside` receives the answer.
        unsafe { IsProcessInJob(process.0, job.0, &mut inside) != 0 && inside != 0 }
    })
}

/// The leader of the group started here that `pid` runs in (the job of a
/// game the app launched): a program the game started stays in it after
/// what started it is gone.
pub fn group_of(pid: u32) -> Option<u32> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let jobs = jobs().lock().unwrap_or_else(|e| e.into_inner());
    let leader = jobs.iter().find(|(_, job)| {
        let mut inside = 0;
        // SAFETY: both handles are open; `inside` receives the answer.
        unsafe { IsProcessInJob(process.0, job.0, &mut inside) != 0 && inside != 0 }
    });
    leader.map(|(leader, _)| *leader)
}

pub(super) fn detach(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
}

pub(super) fn new_helper_group(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(CREATE_NO_WINDOW)
}

const SEND_CTRL_C: &str = "--heronite-send-ctrl-c";
const SENT: i32 = 0x4843_5443;
static SENDS_CTRL_C: AtomicBool = AtomicBool::new(false);

pub(super) fn attach_parent_console() {
    // SAFETY: console calls on this process's own console state.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.is_null() || out == INVALID_HANDLE_VALUE {
            // Fails harmlessly when the parent has no console (Explorer).
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

pub(super) fn init_stop_helper() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == SEND_CTRL_C) {
        let mut pid = || args.next().and_then(|a| a.to_str()?.parse::<u32>().ok());
        let code = match (pid(), pid()) {
            (Some(target), Some(requester)) => send_ctrl_c(target, requester),
            _ => 2,
        };
        std::process::exit(code);
    }
    // Started with Ctrl+C off (a new process group): the helpers would get it
    // off too.
    // SAFETY: changes only this process's handling of Ctrl+C.
    unsafe { SetConsoleCtrlHandler(None, 0) };
    SENDS_CTRL_C.store(true, Ordering::SeqCst);
}

fn send_ctrl_c(target: u32, requester: u32) -> i32 {
    // SAFETY: console calls on this process's own console state.
    unsafe {
        FreeConsole();
        if AttachConsole(target) == 0 {
            // No console (a windowed program) or gone.
            return 3;
        }
        let mut list = [0u32; 64];
        let n = GetConsoleProcessList(list.as_mut_ptr(), list.len() as u32) as usize;
        if n == 0 || n > list.len() || list[..n].contains(&requester) {
            FreeConsole();
            return 4;
        }
        // The sender is on the console too: it lets the Ctrl+C pass.
        SetConsoleCtrlHandler(None, 1);
        let sent = GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) != 0;
        FreeConsole();
        if sent {
            SENT
        } else {
            5
        }
    }
}

fn ctrl_c_sent(pid: u32) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut cmd = Command::new(exe);
    cmd.arg(SEND_CTRL_C).arg(pid.to_string()).arg(std::process::id().to_string());
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(DETACHED_PROCESS);
    let Ok(mut sender) = cmd.spawn() else { return false };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match sender.try_wait() {
            Ok(Some(status)) => return status.code() == Some(SENT),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = sender.kill();
                let _ = sender.wait();
                return false;
            }
        }
    }
}

pub(super) fn ask_to_stop(pid: u32, whole_group: bool) {
    let end = move || {
        if whole_group {
            signal_group(pid, Signal::Kill);
        } else {
            signal(pid, Signal::Kill);
        }
    };
    if !SENDS_CTRL_C.load(Ordering::SeqCst) {
        end();
        return;
    }
    // Starting the sender takes a moment: not on the caller's thread (the UI's).
    let asked = std::thread::Builder::new().name("ctrl-c".into()).spawn(move || {
        if !ctrl_c_sent(pid) {
            end();
        }
    });
    if asked.is_err() {
        end();
    }
}

pub(super) fn interrupt(pid: u32) {
    ask_to_stop(pid, false);
}

pub(super) fn exit_signal(_status: &ExitStatus) -> Option<i32> {
    None
}

pub(super) fn monotonic_ms() -> u64 {
    // SAFETY: no preconditions.
    unsafe { GetTickCount64() }
}

/// A running process, as the Toolhelp snapshot lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
}

/// Every process running now.
pub fn snapshot() -> Vec<ProcessEntry> {
    // SAFETY: a process snapshot; INVALID_HANDLE_VALUE is a failure.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let snap = Owned(snap);
    // SAFETY: zeroed is a valid value of this plain C struct; dwSize is set below.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut out = Vec::new();
    // SAFETY: the snapshot handle is open and `entry` has its size set.
    let mut more = unsafe { Process32FirstW(snap.0, &mut entry) } != 0;
    while more {
        let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
        out.push(ProcessEntry {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..len]),
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap.0, &mut entry) } != 0;
    }
    out
}

/// The interactive session this process belongs to, to exclude services and other desktops.
pub fn session_id(pid: u32) -> Option<u32> {
    let mut session = 0;
    // SAFETY: the call writes one session id into our integer.
    let ok = unsafe { windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(pid, &mut session) };
    (ok != 0).then_some(session)
}

/// The full path of the program `pid` runs.
pub fn exe_path(pid: u32) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` UTF-16 units; the call writes at most that many.
    if unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize])))
}

/// The family name of the package `pid` runs from (`<name>_<publisher id>`,
/// the part of a Microsoft Store app's id before `!`), whatever folder its
/// program is in.
pub fn package_family(pid: u32) -> Option<String> {
    package_id(pid, false)
}

/// The specific Store application when Windows can tell it, otherwise the package family.
pub fn package_application(pid: u32) -> Option<String> {
    package_id(pid, true)
}

fn package_id(pid: u32, prefer_application: bool) -> Option<String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::Storage::Packaging::Appx::{
        GetApplicationUserModelId, GetPackageFamilyName, APPLICATION_USER_MODEL_ID_MAX_LENGTH, PACKAGE_FAMILY_NAME_MAX_LENGTH,
    };
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    // Most programs have no package. Only query the specific app for packaged processes.
    let mut family = [0u16; PACKAGE_FAMILY_NAME_MAX_LENGTH as usize + 1];
    let mut len = family.len() as u32;
    // SAFETY: the handle is open and the buffer holds len UTF-16 units.
    if unsafe { GetPackageFamilyName(h.0, &mut len, family.as_mut_ptr()) } != ERROR_SUCCESS {
        return None;
    }
    if prefer_application {
        let mut app = [0u16; APPLICATION_USER_MODEL_ID_MAX_LENGTH as usize + 1];
        let mut size = app.len() as u32;
        // SAFETY: the handle is still open and the buffer holds size UTF-16 units.
        if unsafe { GetApplicationUserModelId(h.0, &mut size, app.as_mut_ptr()) } == ERROR_SUCCESS && size > 1 {
            return Some(String::from_utf16_lossy(&app[..size as usize - 1]));
        }
    }
    // `len` counts the closing NUL.
    Some(String::from_utf16_lossy(&family[..len.saturating_sub(1) as usize]))
}

/// The arguments `pid` was started with, its program first, split the way
/// Windows programs split them.
pub fn command_line(pid: u32) -> Option<Vec<String>> {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
    use windows_sys::Win32::Foundation::UNICODE_STRING;
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    // u64s: the buffer starts with a UNICODE_STRING, which needs its alignment.
    let mut buf = vec![0u64; 512];
    loop {
        let mut needed = 0u32;
        let size = (buf.len() * 8) as u32;
        // SAFETY: `buf` holds `size` bytes; the call writes at most that many.
        let status = unsafe { NtQueryInformationProcess(h.0, ProcessCommandLineInformation, buf.as_mut_ptr().cast(), size, &mut needed) };
        if status >= 0 {
            break;
        }
        if needed as usize > buf.len() * 8 {
            buf.resize(needed as usize / 8 + 1, 0);
            continue;
        }
        return None;
    }
    // SAFETY: on success the buffer starts with a UNICODE_STRING whose text
    // lies in the same buffer, which outlives this borrow.
    let text = unsafe {
        let s = &*(buf.as_ptr() as *const UNICODE_STRING);
        if s.Buffer.is_null() {
            return Some(Vec::new());
        }
        std::slice::from_raw_parts(s.Buffer, s.Length as usize / 2)
    };
    Some(process_args(text))
}

/// Explorer wraps a batch command in an extra pair of quotes, e.g.
/// cmd.exe /c ""C:\My Games\play.bat" ". Only cmd consumes that outer pair.
fn process_args(line: &[u16]) -> Vec<String> {
    let args = split_command_line(line);
    let cmd = args.first().and_then(|exe| std::path::Path::new(exe).file_name());
    if cmd.is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe") || name.eq_ignore_ascii_case("cmd")) {
        let raw = String::from_utf16_lossy(line);
        if let Some((before, body)) = raw.trim_end().strip_suffix('"').and_then(|s| s.split_once("\"\"")) {
            if before.split_ascii_whitespace().next_back().is_some_and(|s| s.eq_ignore_ascii_case("/c")) {
                let unwrapped = format!("{} \"{body}", before.trim_end());
                return split_command_line(&unwrapped.encode_utf16().collect::<Vec<_>>());
            }
        }
    }
    args
}

fn split_command_line(line: &[u16]) -> Vec<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
    // An empty line would give this program's own path.
    if line.iter().all(|&c| c == u16::from(b' ') || c == u16::from(b'\t')) {
        return Vec::new();
    }
    let text: Vec<u16> = line.iter().copied().chain([0]).collect();
    let mut count = 0i32;
    // SAFETY: `text` is NUL-terminated; the returned array is freed below.
    let argv = unsafe { CommandLineToArgvW(text.as_ptr(), &mut count) };
    if argv.is_null() {
        return Vec::new();
    }
    let args = (0..count.max(0) as usize)
        .map(|i| {
            // SAFETY: `argv` holds `count` NUL-terminated strings.
            unsafe {
                let arg = *argv.add(i);
                let len = (0..).take_while(|&j| *arg.add(j) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(arg, len))
            }
        })
        .collect();
    // SAFETY: `argv` came from CommandLineToArgvW and is freed once.
    unsafe { LocalFree(argv.cast()) };
    args
}

#[cfg(test)]
pub(crate) fn split_command_line_for_tests(line: &str) -> Vec<String> {
    split_command_line(&line.encode_utf16().collect::<Vec<u16>>())
}

/// When `pid` started, in milliseconds since 1601 (Windows' file time).
pub fn start_time(pid: u32) -> Option<u64> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: a handle we hold and four FILETIMEs of ours.
    if unsafe { GetProcessTimes(h.0, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return None;
    }
    Some(((created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64) / 10_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_lives_while_any_of_its_processes_does() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", "/B", "ping", "-n", "30", "127.0.0.1"]);
        new_helper_group(&mut cmd);
        let mut child = cmd.stdout(std::process::Stdio::null()).spawn().unwrap();
        track_group(&child);
        let leader = child.id();
        child.wait().unwrap();
        assert!(group_alive(leader), "ping still runs in the job");
        signal_group(leader, Signal::Term);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while group_alive(leader) && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!group_alive(leader));
    }

    #[test]
    fn explorer_batch_commands_keep_the_script_path_as_one_argument() {
        let args = |line: &str| process_args(&line.encode_utf16().collect::<Vec<_>>());
        assert_eq!(args(r#"cmd.exe /c ""C:\Games\play.bat" ""#), ["cmd.exe", "/c", r"C:\Games\play.bat"]);
        assert_eq!(
            args(r#""C:\Windows\System32\CMD.EXE" /D /S /C ""C:\My Games\play.cmd" "arg one" ""#),
            [r"C:\Windows\System32\CMD.EXE", "/D", "/S", "/C", r"C:\My Games\play.cmd", "arg one"]
        );
        assert_eq!(args(r#"cmd.exe /c "C:\My Games\play.bat""#), ["cmd.exe", "/c", r"C:\My Games\play.bat"]);
        assert_eq!(args(r#"game.exe /c "" "name""#), ["game.exe", "/c", "", "name"]);
    }

    #[test]
    fn a_child_s_command_line_comes_back_split() {
        let mut child =
            Command::new("ping").args(["-n", "3", "-w", "100", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let args = command_line(child.id()).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert!(args[0].to_lowercase().contains("ping"), "{args:?}");
        assert_eq!(args[1..], ["-n", "3", "-w", "100", "127.0.0.1"]);
        let wide: Vec<u16> = r#""C:\Program Files\x.exe" -a "b c""#.encode_utf16().collect();
        assert_eq!(split_command_line(&wide), [r"C:\Program Files\x.exe", "-a", "b c"]);
        assert!(split_command_line(&[]).is_empty());
    }
}
