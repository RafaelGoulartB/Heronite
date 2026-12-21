use super::*;

/// Records what it was asked to run; `fail` names the commands (by their first words) that fail.
#[derive(Default)]
pub(crate) struct FakeRunner {
    pub ran: Mutex<Vec<(Vec<String>, bool, bool)>>,
    pub fail: Vec<(String, Failure)>,
    pub output: Option<String>,
    /// What the "terminal" does with the script: writes the pid (alive or not) and the status.
    pub terminal: Option<(bool, Option<i32>)>,
}

impl Runner for FakeRunner {
    fn run(&self, cmd: &Cmd, admin: bool, _ok: &[i32], _cancel: &dyn Fn() -> bool, line: &(dyn Fn(String) + Sync)) -> Result<(), Failure> {
        self.ran.lock().unwrap().push((cmd.argv.clone(), cmd.host, admin));
        line(format!("ran {}\r", cmd.argv.join(" ")));
        let joined = cmd.argv.join(" ");
        match self.fail.iter().find(|(prefix, _)| joined.starts_with(prefix.as_str())) {
            Some((_, f)) => Err(f.clone()),
            None => Ok(()),
        }
    }
    fn output(&self, cmd: &Cmd) -> Option<String> {
        self.ran.lock().unwrap().push((cmd.argv.clone(), cmd.host, false));
        self.output.clone()
    }
    fn start(&self, argv: &[String]) -> Result<u32, String> {
        self.ran.lock().unwrap().push((argv.to_vec(), false, false));
        let script = Path::new(argv.last().unwrap());
        let text = std::fs::read_to_string(script).unwrap();
        assert!(text.contains("'yay' -S --needed 'pcsx2-bin'"), "{text}");
        if let Some((_, status)) = self.terminal {
            let dir = script.parent().unwrap();
            std::fs::write(dir.join("pid"), "4242\n").unwrap();
            if let Some(code) = status {
                std::fs::write(dir.join("status"), format!("{code}\n")).unwrap();
            }
        }
        Ok(7)
    }
    fn alive(&self, pid: u32) -> bool {
        pid == 4242 && self.terminal.is_some_and(|(alive, _)| alive)
    }
    fn kill(&self, pid: u32) {
        self.ran.lock().unwrap().push((vec![format!("kill {pid}")], false, false));
    }
}

fn argvs(r: &FakeRunner) -> Vec<String> {
    r.ran
        .lock()
        .unwrap()
        .iter()
        .map(|(a, host, admin)| format!("{}{}{}", if *host { "host: " } else { "" }, if *admin { "admin: " } else { "" }, a.join(" ")))
        .collect()
}

#[test]
fn flatpak_adds_flathub_for_the_user_when_missing() {
    let r = FakeRunner::default();
    let seen = Mutex::new(Vec::new());
    flatpak(&r, "net.pcsx2.PCSX2", Remote::AddForUser, &AtomicBool::new(false), &|p| seen.lock().unwrap().push(p)).unwrap();
    assert_eq!(
        argvs(&r),
        [
            "host: flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo",
            "host: flatpak install --user -y --noninteractive flathub net.pcsx2.PCSX2",
        ]
    );
    // A line a progress bar redrew shows its last state.
    assert!(seen.lock().unwrap().iter().any(|p| matches!(p, Progress::Line(l) if l.starts_with("ran flatpak install"))));
    let r = FakeRunner::default();
    flatpak(&r, "net.pcsx2.PCSX2", Remote::System, &AtomicBool::new(false), &|_| {}).unwrap();
    assert_eq!(argvs(&r), ["host: flatpak install -y --noninteractive flathub net.pcsx2.PCSX2"]);
}

#[test]
fn the_system_package_waits_for_the_password_and_reports_failures() {
    let r = FakeRunner { fail: vec![("pkexec".into(), Failure::Failed("no".into()))], ..Default::default() };
    let seen = Mutex::new(Vec::new());
    let argv = ["pkexec", "pacman", "-S", "--needed", "--noconfirm", "pcsx2"].map(String::from);
    let res = admin(&r, &argv, &AtomicBool::new(false), &|p| seen.lock().unwrap().push(p));
    assert_eq!(res, Err(InstallError::Failed("no".into())));
    assert_eq!(seen.lock().unwrap()[0], Progress::WaitingForPassword);
    assert_eq!(argvs(&r), ["admin: pkexec pacman -S --needed --noconfirm pcsx2"]);
    let cancelled = FakeRunner { fail: vec![("pkexec".into(), Failure::Cancelled)], ..Default::default() };
    assert_eq!(admin(&cancelled, &argv, &AtomicBool::new(true), &|_| {}), Err(InstallError::Cancelled));
}

#[test]
fn winget_and_scoop_commands() {
    let r = FakeRunner::default();
    winget(&r, "winget", "PCSX2Team.PCSX2", &AtomicBool::new(false), &|_| {}).unwrap();
    assert_eq!(
        argvs(&r),
        ["winget install --id PCSX2Team.PCSX2 -e --accept-source-agreements --accept-package-agreements --disable-interactivity"]
    );
    let r = FakeRunner { output: Some("Name   Source\n----   ------\nmain   https://x\nGames  https://y\n".into()), ..Default::default() };
    scoop(&r, "scoop.cmd", "games", "pcsx2", &AtomicBool::new(false), &|_| {}).unwrap();
    assert_eq!(argvs(&r), ["scoop.cmd bucket list", "scoop.cmd install games/pcsx2"]);
    // The bucket could not be added and the app is then not found: what adding it said is the reason.
    let no_git = FakeRunner {
        output: Some("main https://x\n".into()),
        fail: vec![
            ("scoop bucket add".into(), Failure::Failed("git is required".into())),
            ("scoop install".into(), Failure::Failed("Couldn't find manifest".into())),
        ],
        ..Default::default()
    };
    let err = scoop(&no_git, "scoop", "extras", "dolphin", &AtomicBool::new(false), &|_| {}).unwrap_err();
    assert!(matches!(&err, InstallError::Failed(e) if e.contains("extras") && e.contains("git is required")), "{err:?}");
    assert_eq!(argvs(&no_git), ["scoop bucket list", "scoop bucket add extras", "scoop install extras/dolphin"]);
    // A bucket that was there all along (its list was not read) fails to be added: the install goes on.
    let there = FakeRunner { fail: vec![("scoop bucket add".into(), Failure::Failed("already exists".into()))], ..Default::default() };
    scoop(&there, "scoop", "games", "pcsx2", &AtomicBool::new(false), &|_| {}).unwrap();
}

fn run_aur(r: &FakeRunner, cancel: bool) -> (Result<(), InstallError>, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join("aur");
    let seen = Mutex::new(Vec::new());
    let res = aur(r, &["kitty".into()], "yay", "pcsx2-bin", &work, &AtomicBool::new(cancel), &|p| seen.lock().unwrap().push(p));
    if res.is_ok() {
        assert!(seen.lock().unwrap().contains(&Progress::WaitingForTerminal));
    }
    assert!(!work.exists(), "the script and markers are removed");
    (res, tmp)
}

#[test]
fn the_aur_runs_in_the_terminal_and_reads_its_status() {
    let ok = FakeRunner { terminal: Some((true, Some(0))), ..Default::default() };
    assert_eq!(run_aur(&ok, false).0, Ok(()));
    let ran = argvs(&ok);
    assert!(ran[0].starts_with("kitty sh ") && ran[0].ends_with("install.sh"), "{ran:?}");
    let failed = FakeRunner { terminal: Some((true, Some(1))), ..Default::default() };
    assert!(matches!(run_aur(&failed, false).0, Err(InstallError::Failed(e)) if e.contains("(code 1)")));
    let closed = FakeRunner { terminal: Some((false, None)), ..Default::default() };
    assert!(matches!(run_aur(&closed, false).0, Err(InstallError::Failed(e)) if e.contains("closed")));
    let waiting = FakeRunner { terminal: Some((true, None)), ..Default::default() };
    assert_eq!(run_aur(&waiting, true).0, Err(InstallError::Cancelled));
    assert_eq!(argvs(&waiting)[1..], ["kill 4242", "kill 7"]);
}

#[cfg(unix)]
#[test]
fn the_aur_script_writes_its_markers() {
    // The real script, run by `sh` as a terminal would, with a helper that only says its status.
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("yay");
    std::fs::write(&bin, "#!/bin/sh\nexit 3\n").unwrap();
    heronite_platform::fs::make_executable(&bin).unwrap();
    struct Sh(RealRunner);
    impl Runner for Sh {
        fn run(&self, c: &Cmd, a: bool, o: &[i32], k: &dyn Fn() -> bool, l: &(dyn Fn(String) + Sync)) -> Result<(), Failure> {
            self.0.run(c, a, o, k, l)
        }
        fn output(&self, c: &Cmd) -> Option<String> {
            self.0.output(c)
        }
        fn start(&self, argv: &[String]) -> Result<u32, String> {
            // `read` gets an end of input at once.
            self.0.start(&argv[1..])
        }
        fn alive(&self, pid: u32) -> bool {
            self.0.alive(pid)
        }
        fn kill(&self, pid: u32) {
            self.0.kill(pid)
        }
    }
    let res = aur(
        &Sh(RealRunner::default()),
        &["unused".into()],
        bin.to_str().unwrap(),
        "pcsx2-bin",
        &tmp.path().join("w"),
        &AtomicBool::new(false),
        &|_| {},
    );
    assert!(matches!(res, Err(InstallError::Failed(e)) if e.contains("(code 3)")));
}
