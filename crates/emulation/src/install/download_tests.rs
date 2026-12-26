use super::*;
use crate::install::sources::{Asset, Channel};
use heronite_launch::net::{FakeNet, CANCELLED};
use std::io::Write;

const APPIMAGE: Download =
    Download { repo: "o/emu", channel: Channel::Latest, asset: Asset { suffix: ".AppImage", all: &[], none: &[] }, package: Package::File };

const ZIP: Download = Download {
    repo: "o/emu",
    channel: Channel::Latest,
    asset: Asset { suffix: ".zip", all: &[], none: &[] },
    package: Package::Archive { exe: "Emu.exe" },
};

fn release(asset: &str, bytes: &[u8], sha256: Option<String>) -> Release {
    Release {
        repo: "o/emu".into(),
        tag: "v1".into(),
        asset: asset.into(),
        url: format!("https://example.com/{asset}"),
        size: bytes.len() as u64,
        sha256,
    }
}

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut out);
        for (name, bytes) in files {
            let options = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
            w.start_file(*name, options).unwrap();
            w.write_all(bytes).unwrap();
        }
        w.finish().unwrap();
    }
    out.into_inner()
}

fn leftovers(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names.into_iter().filter(|n| n.starts_with('.')).collect()
}

fn fetch_with(net: &FakeNet, dir: &Path, d: &Download, r: &Release, cancel: bool) -> Result<PathBuf, InstallError> {
    let seen = Mutex::new(Vec::new());
    let res = fetch(net, dir, d, r, "My Emu", Some("emu-qt.exe"), &AtomicBool::new(cancel), &|p| seen.lock().unwrap().push(p));
    if res.is_ok() {
        assert!(seen.lock().unwrap().iter().any(|p| matches!(p, Progress::Downloading { .. })));
    }
    res
}

#[test]
fn an_appimage_is_placed_under_a_stable_name_and_made_executable() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    let bytes = b"appimage v1".to_vec();
    let r = release("emu-1.0-x86_64.AppImage", &bytes, Some(sha256_hex(&bytes)));
    let net = FakeNet::online().with_file(&r.url, bytes.clone());
    let program = fetch_with(&net, &dir, &APPIMAGE, &r, false).unwrap();
    assert_eq!(program, dir.join("My Emu.AppImage"));
    assert_eq!(fs::read(&program).unwrap(), bytes);
    #[cfg(unix)]
    assert!(heronite_platform::fs::is_executable(&program, &fs::metadata(&program).unwrap()));
    assert_eq!(read_record(&dir).unwrap().tag, "v1");
    assert!(leftovers(&dir).is_empty());
    // An update lands on the same path.
    let v2 = b"appimage v2".to_vec();
    let r2 = Release { tag: "v2".into(), ..release("emu-2.0-x86_64.AppImage", &v2, None) };
    let net = FakeNet::online().with_file(&r2.url, v2.clone());
    assert_eq!(fetch_with(&net, &dir, &APPIMAGE, &r2, false).unwrap(), program);
    assert_eq!(fs::read(&program).unwrap(), v2);
    assert_eq!(read_record(&dir).unwrap().tag, "v2");
}

#[test]
fn a_damaged_download_or_a_cancel_leaves_the_previous_install() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    mark_as_build(&dir);
    fs::write(dir.join("My Emu.AppImage"), "old").unwrap();
    let bytes = b"new".to_vec();
    let r = release("emu.AppImage", &bytes, Some("0".repeat(64)));
    let net = FakeNet::online().with_file(&r.url, bytes.clone());
    assert!(matches!(fetch_with(&net, &dir, &APPIMAGE, &r, false), Err(InstallError::Failed(e)) if e.contains("damaged")));
    let short = Release { size: 99, sha256: None, ..r.clone() };
    assert!(matches!(fetch_with(&net, &dir, &APPIMAGE, &short, false), Err(InstallError::Failed(_))));
    assert_eq!(fetch_with(&net, &dir, &APPIMAGE, &Release { sha256: None, ..r }, true).unwrap_err(), InstallError::Cancelled);
    assert_eq!(fs::read_to_string(dir.join("My Emu.AppImage")).unwrap(), "old");
    assert!(leftovers(&dir).is_empty());
    let missing = release("gone.AppImage", b"", None);
    assert!(matches!(fetch_with(&FakeNet::online(), &dir, &APPIMAGE, &missing, false), Err(InstallError::Failed(e)) if e.contains("404")));
}

#[test]
fn a_zip_is_unpacked_into_app_and_its_program_found_in_a_top_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    let bytes = zip_of(&[("Emu-1.0/emu.EXE", b"program"), ("Emu-1.0/data/x.dat", b"x"), ("Emu-1.0/plugins/sub/emu.exe", b"deeper")]);
    let r = release("emu-windows.zip", &bytes, Some(sha256_hex(&bytes)));
    let net = FakeNet::online().with_file(&r.url, bytes);
    let program = fetch_with(&net, &dir, &ZIP, &r, false).unwrap();
    assert_eq!(program, dir.join("app/Emu-1.0/emu.EXE"));
    assert_eq!(fs::read(&program).unwrap(), b"program");
    assert!(dir.join("app/Emu-1.0/data/x.dat").is_file());
    assert!(leftovers(&dir).is_empty());
    // A broken update keeps the working one.
    let broken = zip_of(&[("readme.txt", b"no program")]);
    let r2 = release("emu-windows-2.zip", &broken, None);
    let net = FakeNet::online().with_file(&r2.url, broken);
    let err = fetch_with(&net, &dir, &ZIP, &r2, false).unwrap_err();
    assert!(matches!(&err, InstallError::Failed(e) if e.contains("Emu.exe")), "{err:?}");
    assert!(program.is_file());
    assert!(leftovers(&dir).is_empty());
}

#[test]
fn the_users_saves_outlive_an_update_and_a_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    let get = |version: &str| {
        let bytes = zip_of(&[(&format!("Emu-{version}/Emu.exe"), version.as_bytes()), (&format!("Emu-{version}/data/x.dat"), b"x")]);
        let r = release("emu.zip", &bytes, None);
        fetch_with(&FakeNet::online().with_file(&r.url, bytes), &dir, &ZIP, &r, false)
    };
    get("1").unwrap();
    assert_eq!(read_record(&dir).unwrap().files.unwrap(), ["app/Emu-1/Emu.exe", "app/Emu-1/data/x.dat"]);
    fs::create_dir_all(dir.join("app/Emu-1/memstick")).unwrap();
    fs::write(dir.join("app/Emu-1/memstick/save.bin"), "save").unwrap();
    let program = get("2").unwrap();
    assert!(!dir.join("app/Emu-1").exists());
    assert_eq!(fs::read_to_string(dir.join("app/Emu-2/memstick/save.bin")).unwrap(), "save");
    files::remove_build(&dir, &program).unwrap();
    assert_eq!(files::list(&dir).unwrap(), ["app/Emu-2/memstick/save.bin", RECORD]);
    // The folder can be downloaded into again, and the saves are beside the program.
    assert_eq!(get("3").unwrap(), dir.join("app/Emu-3/Emu.exe"));
    assert_eq!(fs::read_to_string(dir.join("app/Emu-3/memstick/save.bin")).unwrap(), "save");
}

#[test]
fn a_zip_entry_outside_the_folder_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    let bytes = zip_of(&[("../evil.exe", b"x"), ("Emu.exe", b"y")]);
    let r = release("emu.zip", &bytes, None);
    let net = FakeNet::online().with_file(&r.url, bytes);
    assert!(matches!(fetch_with(&net, &dir, &ZIP, &r, false), Err(InstallError::Failed(e)) if e.contains("outside")));
    assert!(!tmp.path().join("evil.exe").exists());
    assert!(!dir.join(APP_DIR).exists());
    assert!(leftovers(&dir).is_empty());
}

#[cfg(unix)]
#[test]
fn a_tarball_keeps_its_permissions_and_a_pattern_finds_the_appimage() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src/Emu");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("Emu-x86_64.AppImage"), "x").unwrap();
    let archive = tmp.path().join("emu.tar.gz");
    assert!(std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(tmp.path().join("src"))
        .arg("Emu")
        .status()
        .unwrap()
        .success());
    let bytes = fs::read(&archive).unwrap();
    let d = Download { asset: Asset { suffix: ".tar.gz", all: &[], none: &[] }, package: Package::Archive { exe: "*.appimage" }, ..ZIP };
    let r = release("emu.tar.gz", &bytes, None);
    let net = FakeNet::online().with_file(&r.url, bytes);
    let dir = tmp.path().join("emu");
    let program = fetch_with(&net, &dir, &d, &r, false).unwrap();
    assert_eq!(program, dir.join("app/Emu/Emu-x86_64.AppImage"));
    assert!(heronite_platform::fs::is_executable(&program, &fs::metadata(&program).unwrap()));
}

#[test]
fn the_shallowest_match_is_the_program() {
    let tmp = tempfile::tempdir().unwrap();
    for f in ["b/emu.exe", "a/deep/emu.exe", "a/emu.exe", "c/Other.AppImage"] {
        let p = tmp.path().join(f);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "").unwrap();
    }
    assert_eq!(find_program(tmp.path(), "EMU.exe"), Some(tmp.path().join("a/emu.exe")));
    assert_eq!(find_program(tmp.path(), "*.appimage"), Some(tmp.path().join("c/Other.AppImage")));
    assert_eq!(find_program(tmp.path(), "missing"), None);
}

#[test]
fn file_names_stay_the_same_across_versions() {
    let r = |asset: &str| release(asset, b"", None);
    assert_eq!(file_name(&APPIMAGE, &r("pcsx2-v2.4.0-linux-appimage-x64-Qt.AppImage"), "PCSX2", None), "PCSX2.AppImage");
    let exe = Download { asset: Asset { suffix: ".exe", all: &[], none: &[] }, ..APPIMAGE };
    assert_eq!(file_name(&exe, &r("emu-1.2-win64.exe"), "Emu", Some("emu-qt.exe")), "emu-qt.exe");
    assert_eq!(file_name(&exe, &r("emu-1.2-win64.exe"), "Emu", None), "Emu.exe");
    let raw = Download { asset: Asset { suffix: "-linux-x86_64", all: &[], none: &[] }, ..APPIMAGE };
    assert_eq!(file_name(&raw, &r("emu-1.2-linux-x86_64"), "a/b", None), "a_b");
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn a_download_stops_once_it_is_larger_than_published() {
    /// Sends a byte at a time until it is told to stop.
    struct Endless(std::sync::atomic::AtomicU64);
    impl Net for Endless {
        fn is_online(&self) -> bool {
            true
        }
        fn get_json(&self, _: &str) -> Result<serde_json::Value, String> {
            Err("no".into())
        }
        fn download(&self, _: &str, _: &Path, _: heronite_launch::net::Cancel) -> Result<(), String> {
            Err("no".into())
        }
        fn download_progress(
            &self,
            _: &str,
            dest: &Path,
            cancel: heronite_launch::net::Cancel,
            received: heronite_launch::net::Received,
        ) -> Result<(), String> {
            fs::write(dest, b"x").map_err(|e| e.to_string())?;
            while !cancel() {
                received(self.0.fetch_add(1, Ordering::Relaxed) + 1, None);
            }
            Err(CANCELLED.into())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    let r = release("emu.AppImage", b"ten bytes!", None);
    let net = Endless(Default::default());
    let e = fetch(&net, &dir, &APPIMAGE, &r, "My Emu", None, &AtomicBool::new(false), &|_| {}).unwrap_err();
    assert!(matches!(&e, InstallError::Failed(why) if why.contains("damaged")), "{e}");
    assert_eq!(net.0.load(Ordering::Relaxed), 11);
    assert!(leftovers(&dir).is_empty());
}

#[test]
fn an_archive_that_would_fill_the_disk_is_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let into = |name: &str| {
        let dir = tmp.path().join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    };
    let zip = tmp.path().join("bomb.zip");
    fs::write(&zip, zip_of(&[("zeros", &vec![0; 32 << 20])])).unwrap();
    assert!(fs::metadata(&zip).unwrap().len() < 64 << 10);
    let unpacked = |name: &str, most: u64, every: Duration| {
        let dir = into(name);
        let done = unpack(&zip, "bomb.zip", &dir, &Scale::new(&dir, most, every), &|| false);
        (done, files::weight(&dir))
    };
    let (done, weight) = unpacked("stopped", 1 << 20, Duration::ZERO);
    assert!(matches!(&done, Err(InstallError::Failed(why)) if why.contains("bomb.zip")), "{done:?}");
    assert!(weight < 32 << 20, "{weight}");
    // One that is done before it was looked at is no better.
    assert!(unpacked("late", 1 << 20, Duration::from_secs(60)).0.is_err());
    assert_eq!(unpacked("fits", 64 << 20, Duration::ZERO).0, Ok(()));
}

#[cfg(unix)]
#[test]
fn an_archive_in_an_archive_writes_nothing_through_the_outer_ones_links() {
    let tmp = tempfile::tempdir().unwrap();
    let (made, home) = (tmp.path().join("made"), tmp.path().join("home"));
    fs::create_dir_all(&made).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("mine"), b"mine").unwrap();
    std::os::unix::fs::symlink(&home, made.join("out")).unwrap();
    fs::write(made.join("inner.zip"), zip_of(&[("Emu.exe", b"1"), ("out/mine", b"theirs"), ("out/new", b"theirs")])).unwrap();
    let outer = tmp.path().join("outer.tar");
    let packed = std::process::Command::new("tar").arg("-cf").arg(&outer).arg("-C").arg(&made).args(["out", "inner.zip"]).status().unwrap();
    assert!(packed.success());
    let bytes = fs::read(&outer).unwrap();
    let r = release("outer.tar", &bytes, None);
    let net = FakeNet::online().with_file(&r.url, bytes);
    let dir = tmp.path().join("emu");
    let program = fetch_with(&net, &dir, &ZIP, &r, false).unwrap();
    assert_eq!(program, dir.join("app/Emu.exe"));
    assert_eq!(fs::read(home.join("mine")).unwrap(), b"mine");
    assert!(!home.join("new").exists());
    assert_eq!(fs::read(dir.join("app/out/new")).unwrap(), b"theirs");
    assert_eq!(files::list(&dir.join("app")).unwrap(), ["Emu.exe", "out/mine", "out/new"]);
}

#[cfg(unix)]
#[test]
fn a_link_as_long_as_a_file_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = tmp.path().join("a.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
    w.add_symlink("good", "Emu.exe", zip::write::SimpleFileOptions::default()).unwrap();
    w.add_symlink("long", "a".repeat(1 << 20), zip::write::SimpleFileOptions::default()).unwrap();
    w.finish().unwrap();
    let e = crate::install::unpack::unzip(&zip, &tmp.path().join("out"), &|| false).unwrap_err();
    assert!(e.contains("long is not a link"), "{e}");
    assert_eq!(fs::read_link(tmp.path().join("out/good")).unwrap(), Path::new("Emu.exe"));
}

/// What another launcher's folder has: its build, and what the player and the game put there.
fn theirs(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn texts(dir: &Path) -> Vec<(String, String)> {
    let names = files::list(dir).unwrap().into_iter().filter(|n| n != RECORD);
    names.map(|n| (n.clone(), fs::read_to_string(dir.join(&n)).unwrap())).collect()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Updates a folder of another launcher's with an archive of `files`.
fn take_over(dir: &Path, build: &Theirs, files: &[(&str, &[u8])]) -> Result<PathBuf, InstallError> {
    let bytes = zip_of(files);
    let r = release("emu.zip", &bytes, None);
    let net = FakeNet::online().with_file(&r.url, bytes);
    let find = |root: &Path| find_program(root, "Emu.exe").ok_or_else(|| "no program".to_string());
    place(&net, dir, &r, &Placing::Archive(&find), Some(build), &AtomicBool::new(false), &|_| {})
}

#[test]
fn a_build_of_another_launcher_is_updated_where_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Party");
    let shipped = ["Emu.exe", "data/a.dat", "data/gone.dat", "emu.ini"].map(String::from);
    theirs(
        &dir,
        &[("Emu.exe", "1"), ("data/a.dat", "1"), ("data/gone.dat", "1"), ("emu.ini", "mine"), ("save.dat", "save"), ("rom.z64", "rom")],
    );
    let changed = std::time::SystemTime::now() + Duration::from_secs(3600);
    fs::File::options().write(true).open(dir.join("emu.ini")).unwrap().set_modified(changed).unwrap();
    let program = dir.join("Emu.exe");
    let build = Theirs { repo: "o/emu", tag: "v1", program: &program, files: Some(&shipped), at: now() };

    // The new build has everything in a folder, as the first one had.
    let v2: [(&str, &[u8]); 4] =
        [("Emu-2/Emu.exe", b"2"), ("Emu-2/data/a.dat", b"2"), ("Emu-2/emu.ini", b"default"), ("Emu-2/new.dat", b"2")];
    assert_eq!(take_over(&dir, &build, &v2).unwrap(), program);
    let pairs = |list: &[(&str, &str)]| list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    let updated = [
        ("Emu.exe", "2"),
        ("data/a.dat", "2"),
        ("emu.ini", "default"),
        ("emu.ini.old", "mine"),
        ("new.dat", "2"),
        ("rom.z64", "rom"),
        ("save.dat", "save"),
    ];
    assert_eq!(texts(&dir), pairs(&updated));
    // From here on it is a build like any other.
    files::remove_build(&dir, &program).unwrap();
    assert_eq!(texts(&dir), pairs(&[updated[3], updated[5], updated[6]]));
    assert!(!dir.join("data").exists());
}

#[test]
fn a_launcher_that_does_not_say_its_files_only_gives_its_program() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Party");
    theirs(&dir, &[("bin/Emu.exe", "1"), ("same.dat", "same"), ("a.dat", "1"), ("rom.z64", "rom")]);
    let program = dir.join("bin/Emu.exe");
    let build = Theirs { repo: "o/emu", tag: "v1", program: &program, files: None, at: 0 };
    // A version that cannot be put in leaves everything as it was, and the launcher's.
    let before = texts(&dir);
    assert!(take_over(&dir, &build, &[("readme.txt", b"no program")]).is_err());
    assert_eq!(texts(&dir), before);
    assert!(read_record(&dir).is_none());
    assert_eq!(take_over(&dir, &build, &[("bin/Emu.exe", b"2"), ("same.dat", b"same"), ("a.dat", b"2")]).unwrap(), program);
    let names: Vec<(String, String)> = texts(&dir);
    let has = |name: &str, text: &str| names.contains(&(name.into(), text.into()));
    assert!(
        has("bin/Emu.exe", "2") && has("a.dat", "2") && has("a.dat.old", "1") && has("same.dat", "same") && has("rom.z64", "rom"),
        "{names:?}"
    );
    assert_eq!(names.len(), 5);
}

#[test]
fn a_folder_with_a_record_already_is_not_taken_over() {
    let tmp = tempfile::tempdir().unwrap();
    theirs(tmp.path(), &[("install.json", "the game's own"), ("Emu.exe", "1"), ("save.dat", "save")]);
    let program = tmp.path().join("Emu.exe");
    let build = Theirs { repo: "o/emu", tag: "v1", program: &program, files: None, at: 0 };
    assert!(take_over(tmp.path(), &build, &[("Emu.exe", b"2")]).is_err());
    assert_eq!(fs::read_to_string(tmp.path().join("install.json")).unwrap(), "the game's own");
    fs::remove_file(tmp.path().join("install.json")).unwrap();
    // Nor does a build with names of Heronite's own files go in: some of them are deleted in the end.
    let before = texts(tmp.path());
    for name in ["install.json", ".app-old/Emu.exe", ".APP-NEW/x", ".x.part"] {
        let files: [(&str, &[u8]); 3] = [("Emu.exe", b"2"), (name, b"2"), ("readme.txt", b"2")];
        assert!(take_over(tmp.path(), &build, &files).is_err(), "{name}");
        assert_eq!(texts(tmp.path()), before, "{name}");
        assert!(read_record(tmp.path()).is_none());
    }
    // A takeover that was cut short is done again.
    adopt(tmp.path(), &build).unwrap();
    assert_eq!(take_over(tmp.path(), &build, &[("Emu.exe", b"2")]).unwrap(), program);
    assert_eq!(fs::read_to_string(tmp.path().join("save.dat")).unwrap(), "save");
}
