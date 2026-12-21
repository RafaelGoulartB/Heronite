//! Installing through a package manager (Flatpak, pkexec and the system's, winget, Scoop) or the
//! user's terminal (the AUR), behind [`Runner`] so the steps are tested without running any.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use heronite_i18n::tr;
use heronite_launch::system_packages::{self, Failure};

use super::plan::{Remote, FLATHUB_REPO};
use super::{InstallError, Progress};

/// What winget answers when the package is already there and nothing newer is: success here.
/// `APPINSTALLER_CLI_ERROR_UPDATE_NOT_APPLICABLE` and `..._PACKAGE_ALREADY_INSTALLED`.
const WINGET_ALREADY_INSTALLED: [i32; 2] = [0x8A15002B_u32 as i32, 0x8A150061_u32 as i32];

/// A command to run: `host` ones run on the host when Heronite is a Flatpak.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cmd {
    pub argv: Vec<String>,
    pub host: bool,
}

impl Cmd {
    fn new(argv: &[&str]) -> Self {
        Self { argv: argv.iter().map(|s| s.to_string()).collect(), host: false }
    }
    fn on_host(mut self) -> Self {
        self.host = true;
        self
    }
}

/// Runs the programs an install needs.
pub(crate) trait Runner: Sync {
    /// Runs `cmd` to its end, `line` hearing its output; see [`system_packages::run`].
    fn run(
        &self,
        cmd: &Cmd,
        admin: bool,
        ok_codes: &[i32],
        cancel: &dyn Fn() -> bool,
        line: &(dyn Fn(String) + Sync),
    ) -> Result<(), Failure>;
    /// The output of a short query (a few seconds at most); `None` when it failed.
    fn output(&self, cmd: &Cmd) -> Option<String>;
    /// Starts `argv` without waiting for it: its process id.
    fn start(&self, argv: &[String]) -> Result<u32, String>;
    /// Whether the process `pid` still runs.
    fn alive(&self, pid: u32) -> bool;
    /// Kills the process `pid` and its group.
    fn kill(&self, pid: u32);
}

/// The real programs.
#[derive(Default)]
pub(crate) struct RealRunner {
    /// What [`Runner::start`] started, reaped by [`Runner::alive`] (an ended child that is not
    /// waited for would still look alive).
    started: Mutex<Vec<Child>>,
}

fn command(cmd: &Cmd) -> Command {
    let mut c = Command::new(&cmd.argv[0]);
    c.args(&cmd.argv[1..]);
    if cmd.host {
        heronite_platform::flatpak::host(c)
    } else {
        c
    }
}

impl Runner for RealRunner {
    fn run(
        &self,
        cmd: &Cmd,
        admin: bool,
        ok_codes: &[i32],
        cancel: &dyn Fn() -> bool,
        line: &(dyn Fn(String) + Sync),
    ) -> Result<(), Failure> {
        system_packages::run(command(cmd), admin, ok_codes, cancel, line)
    }

    fn output(&self, cmd: &Cmd) -> Option<String> {
        super::system::quick_output(command(cmd), Duration::from_secs(15))
    }

    fn start(&self, argv: &[String]) -> Result<u32, String> {
        let (program, args) = argv.split_first().ok_or_else(|| "nothing to run".to_string())?;
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| tr!("Could not run {program}: {error}", program = program, error = e))?;
        let pid = child.id();
        self.started.lock().unwrap_or_else(|e| e.into_inner()).push(child);
        Ok(pid)
    }

    fn alive(&self, pid: u32) -> bool {
        let mut started = self.started.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(child) = started.iter_mut().find(|c| c.id() == pid) {
            return matches!(child.try_wait(), Ok(None));
        }
        heronite_platform::process::is_alive(pid)
    }

    fn kill(&self, pid: u32) {
        use heronite_platform::process::{signal, signal_group, Signal};
        signal_group(pid, Signal::Kill);
        signal(pid, Signal::Kill);
    }
}

fn outcome(r: Result<(), Failure>) -> Result<(), InstallError> {
    r.map_err(|f| match f {
        Failure::Cancelled => InstallError::Cancelled,
        Failure::Failed(e) => InstallError::Failed(e),
    })
}

/// The last part of a line a progress bar redrew with `\r`.
fn shown(line: String) -> String {
    match line.rsplit('\r').map(str::trim).find(|s| !s.is_empty()) {
        Some(last) if last.len() != line.len() => last.to_string(),
        _ => line,
    }
}

/// `flatpak install` from Flathub, adding it for the user first when no installation has it.
pub(crate) fn flatpak(
    runner: &dyn Runner,
    app: &str,
    remote: Remote,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(), InstallError> {
    let stop = || cancel.load(Ordering::Relaxed);
    let line = |l: String| progress(Progress::Line(shown(l)));
    if remote == Remote::AddForUser {
        let add = Cmd::new(&["flatpak", "remote-add", "--user", "--if-not-exists", "flathub", FLATHUB_REPO]).on_host();
        outcome(runner.run(&add, false, &[], &stop, &line))?;
    }
    let mut argv = vec!["flatpak", "install"];
    if remote != Remote::System {
        argv.push("--user");
    }
    argv.extend(["-y", "--noninteractive", "flathub", app]);
    outcome(runner.run(&Cmd::new(&argv).on_host(), false, &[], &stop, &line))
}

/// The system's package manager as administrator (`argv` starts with `pkexec`).
pub(crate) fn admin(
    runner: &dyn Runner,
    argv: &[String],
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(), InstallError> {
    progress(Progress::WaitingForPassword);
    let cmd = Cmd { argv: argv.to_vec(), host: false };
    outcome(runner.run(&cmd, true, &[], &|| cancel.load(Ordering::Relaxed), &|l| progress(Progress::Line(shown(l)))))
}

pub(crate) fn winget(
    runner: &dyn Runner,
    program: &str,
    id: &str,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(), InstallError> {
    let cmd = Cmd::new(&[
        program,
        "install",
        "--id",
        id,
        "-e",
        "--accept-source-agreements",
        "--accept-package-agreements",
        "--disable-interactivity",
    ]);
    outcome(runner.run(&cmd, false, &WINGET_ALREADY_INSTALLED, &|| cancel.load(Ordering::Relaxed), &|l| progress(Progress::Line(shown(l)))))
}

/// `scoop install <bucket>/<app>`, adding the bucket first when Scoop does not have it (that needs
/// git: Scoop says so when it is missing).
pub(crate) fn scoop(
    runner: &dyn Runner,
    program: &str,
    bucket: &str,
    app: &str,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(), InstallError> {
    let stop = || cancel.load(Ordering::Relaxed);
    let line = |l: String| progress(Progress::Line(shown(l)));
    let buckets = runner.output(&Cmd::new(&[program, "bucket", "list"])).unwrap_or_default();
    let has = buckets.lines().any(|l| l.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(bucket)));
    // Adding a bucket that is there fails too (the list may not have been read): what it said is
    // only reported when the install then fails as well.
    let mut bucket_problem = None;
    if !has {
        match runner.run(&Cmd::new(&[program, "bucket", "add", bucket]), false, &[], &stop, &line) {
            Ok(()) => {}
            Err(Failure::Cancelled) => return Err(InstallError::Cancelled),
            Err(Failure::Failed(e)) => bucket_problem = Some(e),
        }
    }
    let target = format!("{bucket}/{app}");
    match (outcome(runner.run(&Cmd::new(&[program, "install", &target]), false, &[], &stop, &line)), bucket_problem) {
        (Err(InstallError::Failed(_)), Some(e)) => {
            Err(InstallError::Failed(tr!("Could not add Scoop's {bucket} bucket: {error}", bucket = bucket, error = e)))
        }
        (result, _) => result,
    }
}

/// A path between single quotes for `sh`.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// How long the terminal may take to start the script, once the program that opened it ended
/// (some, like gnome-terminal's, hand the window to a server and end at once).
const TERMINAL_START: Duration = Duration::from_secs(20);

/// Runs `<helper> -S --needed <package>` in the user's terminal and waits for it. The script
/// writes its process id, then the helper's exit status into marker files: the terminal program
/// itself may end at once or live on, so its lifetime says nothing. `work` is a fresh folder for
/// those files, removed afterwards.
pub(crate) fn aur(
    runner: &dyn Runner,
    terminal: &[String],
    helper: &str,
    package: &str,
    work: &Path,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(), InstallError> {
    struct Clean(PathBuf);
    impl Drop for Clean {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    std::fs::create_dir_all(work).map_err(|e| InstallError::Failed(e.to_string()))?;
    let _clean = Clean(work.to_path_buf());
    let (script, pid_file, marker) = (work.join("install.sh"), work.join("pid"), work.join("status"));
    let pid_str = pid_file.to_string_lossy();
    let marker_str = marker.to_string_lossy();
    let text = format!(
        "echo $$ > {pid}.tmp && mv {pid}.tmp {pid}\n{helper} -S --needed {package}\necho $? > {marker}.tmp && mv {marker}.tmp {marker}\nprintf '\\n%s ' {close}\nread _\n",
        pid = quoted(&pid_str),
        helper = quoted(helper),
        package = quoted(package),
        marker = quoted(&marker_str),
        close = quoted(tr!("Press Enter to close.")),
    );
    std::fs::write(&script, text).map_err(|e| InstallError::Failed(e.to_string()))?;
    let argv: Vec<String> = terminal.iter().cloned().chain(["sh".to_string(), script.to_string_lossy().into_owned()]).collect();
    let launcher = runner.start(&argv).map_err(InstallError::Failed)?;
    progress(Progress::WaitingForTerminal);
    let read_number = |p: &Path| std::fs::read_to_string(p).ok().and_then(|t| t.trim().parse::<i64>().ok());
    let mut launcher_ended: Option<Instant> = None;
    let mut script_gone: Option<Instant> = None;
    loop {
        if let Some(code) = read_number(&marker) {
            return match code {
                0 => Ok(()),
                code => Err(InstallError::Failed(tr!("The terminal's installation ended with an error (code {code}).", code = code))),
            };
        }
        let script_pid = read_number(&pid_file).and_then(|p| u32::try_from(p).ok());
        if cancel.load(Ordering::Relaxed) {
            if let Some(pid) = script_pid {
                runner.kill(pid);
            }
            runner.kill(launcher);
            return Err(InstallError::Cancelled);
        }
        let closed = match script_pid {
            // The script ended without its status: the window was closed. A moment of grace
            // for the status written as it ended.
            Some(pid) if !runner.alive(pid) => script_gone.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(1),
            Some(_) => false,
            None => {
                if launcher_ended.is_none() && !runner.alive(launcher) {
                    launcher_ended = Some(Instant::now());
                }
                launcher_ended.is_some_and(|at| at.elapsed() > TERMINAL_START)
            }
        };
        if closed {
            return Err(InstallError::Failed(tr!("The terminal was closed before the installation finished.").into()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
pub(crate) mod tests;
