use super::*;
use crate::install::sources::{Asset, Channel};
use heronite_launch::net::FakeNet;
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
    assert!(Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(tmp.path().join("src")).arg("Emu").status().unwrap().success());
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
