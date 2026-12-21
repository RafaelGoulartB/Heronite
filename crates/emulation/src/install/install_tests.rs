use super::*;
use crate::install::run::tests::FakeRunner;
use crate::install::sources::{Asset, Channel, Download, Package, Sources};
use heronite_launch::net::FakeNet;
use heronite_launch::system_packages::Failure;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Mutex;

const APPIMAGE: Download = Download {
    repo: "PCSX2/pcsx2",
    channel: Channel::Latest,
    asset: Asset { suffix: ".AppImage", all: &["linux"], none: &[] },
    package: Package::File,
};

const PCSX2: Sources = Sources {
    id: "pcsx2",
    flatpak: Some("net.pcsx2.PCSX2"),
    pacman: Some("pcsx2"),
    aur: None,
    apt: None,
    dnf: None,
    zypper: None,
    winget: Some("PCSX2Team.PCSX2"),
    scoop: None,
    linux: Some(APPIMAGE),
    windows: None,
};

#[derive(Default)]
struct Env {
    files: HashSet<String>,
    vars: Vec<(String, String)>,
}

impl DetectEnv for Env {
    fn which(&self, name: &str) -> Option<String> {
        // The catalog names its programs per system (`pcsx2-qt.exe` on Windows).
        let known = crate::catalog::emulator_definition("pcsx2").is_some_and(|d| d.binaries.iter().any(|b| b == name));
        (known && self.files.contains("/usr/bin/pcsx2-qt")).then(|| "/usr/bin/pcsx2-qt".into())
    }
    fn flatpak_installed(&self, _: &str) -> bool {
        false
    }
    fn exists(&self, path: &str) -> bool {
        self.files.contains(path)
    }
    fn read_dir(&self, _: &str) -> Vec<String> {
        vec![]
    }
    fn home(&self) -> String {
        "/home/u".into()
    }
    fn var(&self, key: &str) -> Option<String> {
        self.vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }
}

fn arch() -> System {
    System {
        os: Os::Linux,
        runs_x86_64: true,
        family: Family::Arch,
        pkexec: Some("/usr/bin/pkexec".into()),
        fuse: true,
        flatpak: Some(FlatpakFacts { flathub: Some(Flathub::System) }),
        ..Default::default()
    }
}

fn option(system: &System, method: Method) -> InstallOption {
    options_for(&PCSX2, system).into_iter().find(|o| o.method == method).unwrap()
}

fn run(
    paths: &DataPaths,
    net: &FakeNet,
    runner: &FakeRunner,
    env: &Env,
    os: Os,
    o: &InstallOption,
    cancel: bool,
) -> (Result<Installed, InstallError>, Vec<Progress>) {
    let tmp = tempfile::tempdir().unwrap();
    let m = Machine { net, runner, env, os, temp: tmp.path().to_path_buf() };
    let seen = Mutex::new(Vec::new());
    let res = install_with(&m, paths, "pcsx2", o, &AtomicBool::new(cancel), &|p| seen.lock().unwrap().push(p));
    (res, seen.into_inner().unwrap())
}

fn github(bytes: &[u8]) -> FakeNet {
    let url = "https://github.com/PCSX2/pcsx2/releases/download/v2.4.0/pcsx2-v2.4.0-linux-appimage-x64-Qt.AppImage";
    FakeNet::online()
        .with_json(
            "https://api.github.com/repos/PCSX2/pcsx2/releases/latest",
            json!({"tag_name": "v2.4.0", "assets": [{"name": "pcsx2-v2.4.0-linux-appimage-x64-Qt.AppImage", "browser_download_url": url, "size": bytes.len()}]}),
        )
        .with_file(url, bytes.to_vec())
}

#[test]
fn a_download_is_installed_added_and_removed_with_its_files() {
    let d = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(d.path());
    let (res, seen) =
        run(&paths, &github(b"elf"), &FakeRunner::default(), &Env::default(), Os::Linux, &option(&arch(), Method::Download), false);
    let installed = res.unwrap();
    let e = installed.emulator.unwrap();
    assert_eq!(Path::new(&e.executable), managed_dir(&paths).join("pcsx2/PCSX2.AppImage"));
    assert!(!installed.already_added);
    assert_eq!(seen.first(), Some(&Progress::Resolving));
    assert_eq!(seen.last(), Some(&Progress::Registering));
    assert_eq!(installed_tag(&paths, "pcsx2").as_deref(), Some("v2.4.0"));
    assert!(is_managed(&paths, &e));
    // Installing again keeps the one emulator.
    let (again, _) =
        run(&paths, &github(b"elf2"), &FakeRunner::default(), &Env::default(), Os::Linux, &option(&arch(), Method::Download), false);
    assert!(again.unwrap().already_added);
    // A copy of it shares the folder: the files stay while it is there.
    let copy = crate::store::duplicate_user_emulator(&paths, &e.id).unwrap();
    assert!(!remove_managed_files(&paths, &e).unwrap());
    crate::store::remove_user_emulator(&paths, &copy.id).unwrap();
    assert!(remove_managed_files(&paths, &e).unwrap());
    assert!(!managed_dir(&paths).join("pcsx2").exists());
    let system = UserEmulator { executable: "/usr/bin/pcsx2-qt".into(), launch_kind: "native".into(), ..Default::default() };
    assert!(!is_managed(&paths, &system) && !remove_managed_files(&paths, &system).unwrap());
}

#[test]
fn a_cancelled_or_impossible_install_adds_nothing() {
    let d = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(d.path());
    let (res, _) =
        run(&paths, &github(b"elf"), &FakeRunner::default(), &Env::default(), Os::Linux, &option(&arch(), Method::Download), true);
    assert_eq!(res.unwrap_err(), InstallError::Cancelled);
    let no_flatpak = System { flatpak: None, ..arch() };
    let (res, _) =
        run(&paths, &FakeNet::online(), &FakeRunner::default(), &Env::default(), Os::Linux, &option(&no_flatpak, Method::Flatpak), false);
    assert!(matches!(res, Err(InstallError::Failed(e)) if e.contains("Flatpak")));
    let failing = FakeRunner { fail: vec![("/usr/bin/pkexec".into(), Failure::Failed("target not found".into()))], ..Default::default() };
    let (res, _) = run(&paths, &FakeNet::online(), &failing, &Env::default(), Os::Linux, &option(&arch(), Method::Pacman), false);
    assert_eq!(res.unwrap_err(), InstallError::Failed("target not found".into()));
    assert!(crate::store::list_user_emulators(&paths).unwrap().is_empty());
}

#[test]
fn flatpak_and_package_installs_are_added() {
    let d = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(d.path());
    let runner = FakeRunner::default();
    let (res, _) = run(&paths, &FakeNet::online(), &runner, &Env::default(), Os::Linux, &option(&arch(), Method::Flatpak), false);
    assert_eq!(res.unwrap().emulator.unwrap().flatpak_id.as_deref(), Some("net.pcsx2.PCSX2"));
    let env = Env { files: ["/usr/bin/pcsx2-qt".to_string()].into(), ..Default::default() };
    let (res, seen) = run(&paths, &FakeNet::online(), &FakeRunner::default(), &env, Os::Linux, &option(&arch(), Method::Pacman), false);
    assert_eq!(res.unwrap().emulator.unwrap().executable, "/usr/bin/pcsx2-qt");
    assert_eq!(seen[0], Progress::WaitingForPassword);
    // Installed, but nowhere to be found.
    let (res, _) =
        run(&paths, &FakeNet::online(), &FakeRunner::default(), &Env::default(), Os::Linux, &option(&arch(), Method::Pacman), false);
    let lost = res.unwrap();
    assert!(lost.emulator.is_none() && lost.note.is_some());
    assert_eq!(crate::store::list_user_emulators(&paths).unwrap().len(), 2);
}

#[test]
fn winget_installs_are_found_through_its_links() {
    let d = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(d.path());
    let windows = System { os: Os::Windows, runs_x86_64: true, winget: Some("winget".into()), ..Default::default() };
    let local = r"C:\Users\u\AppData\Local";
    let bin = crate::catalog::emulator_definition("pcsx2").unwrap().binaries[0].clone();
    let link = crate::pathutil::join_all(local, &["Microsoft", "WinGet", "Links", &bin]);
    let env = Env { files: [link.clone()].into(), vars: vec![("LOCALAPPDATA".into(), local.into())] };
    let (res, _) = run(&paths, &FakeNet::online(), &FakeRunner::default(), &env, Os::Windows, &option(&windows, Method::Winget), false);
    assert_eq!(res.unwrap().emulator.unwrap().executable, link);
}
