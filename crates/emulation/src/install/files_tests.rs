use super::*;

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn record(tag: &str, files: Option<Vec<String>>, program: Option<&str>) -> Record {
    Record { repo: "o/r".into(), tag: tag.into(), asset: "a".into(), installed_at: String::new(), files, program: program.map(Into::into) }
}

/// Installs an archive of `files` in `dir`, as a download does.
fn install(dir: &Path, tag: &str, files: &[(&str, &str)], old_program: Option<&str>, program: &str) {
    let fresh = dir.join(APP_NEW);
    write(&fresh, files);
    let placed = list(&fresh).unwrap().into_iter().map(|f| format!("app/{f}")).collect();
    swap_in(dir, &fresh, old_program, program).unwrap();
    write_record(dir, &record(tag, Some(placed), Some(program))).unwrap();
}

/// Every file in `dir` with its text, but the record.
fn contents(dir: &Path) -> Vec<(String, String)> {
    let files = list(dir).unwrap().into_iter().filter(|f| f != RECORD);
    files.map(|f| (f.clone(), fs::read_to_string(dir.join(f)).unwrap())).collect()
}

fn pairs(files: &[(&str, &str)]) -> Vec<(String, String)> {
    files.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

const V1: &[(&str, &str)] = &[("emu.exe", "1"), ("data/a.dat", "1"), ("data/gone.dat", "1")];
const V2: &[(&str, &str)] = &[("emu.exe", "2"), ("data/a.dat", "2")];

#[test]
fn removing_deletes_the_files_unpacked_and_keeps_the_users() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    install(&dir, "v1", V1, None, "app/emu.exe");
    remove_build(&dir, &dir.join("app/emu.exe")).unwrap();
    assert!(!dir.exists());

    install(&dir, "v1", V1, None, "app/emu.exe");
    write(&dir, &[("app/dev_hdd0/save.bin", "save"), ("app/data/mine.dat", "mine")]);
    fs::create_dir_all(dir.join("app/cache/empty")).unwrap();
    remove_build(&dir, &dir.join("app/emu.exe")).unwrap();
    let kept = [("app/data/mine.dat", "mine"), ("app/dev_hdd0/save.bin", "save")];
    assert_eq!(contents(&dir), pairs(&kept));
    assert!(!dir.join("app/cache").exists());
    // Nothing of Heronite's is left: a program the user puts there is theirs.
    assert_eq!(read_record(&dir).unwrap().files, Some(vec![]));
    write(&dir, &[("app/emu.exe", "theirs")]);
    remove_build(&dir, &dir.join("app/emu.exe")).unwrap();
    assert!(dir.join("app/emu.exe").is_file());
}

#[test]
fn an_update_replaces_its_own_files_and_keeps_the_users() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    install(&dir, "v1", V1, None, "app/emu.exe");
    write(&dir, &[("app/memstick/save.bin", "save"), ("app/config.ini", "mine")]);
    // The new build has a file where the user has one of their own.
    let v2 = [V2, &[("config.ini", "default")]].concat();
    install(&dir, "v2", &v2, Some("app/emu.exe"), "app/emu.exe");
    let expected = [
        ("app/config.ini", "default"),
        ("app/config.ini.old", "mine"),
        ("app/data/a.dat", "2"),
        ("app/emu.exe", "2"),
        ("app/memstick/save.bin", "save"),
    ];
    assert_eq!(contents(&dir), pairs(&expected));
    assert!(!dir.join(APP_OLD).exists() && !dir.join(APP_NEW).exists());
}

#[test]
fn the_users_files_follow_the_program_into_a_versioned_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("cemu");
    install(&dir, "v1", &[("Cemu_2.6/Cemu.exe", "1"), ("Cemu_2.6/res/a", "1")], None, "app/Cemu_2.6/Cemu.exe");
    write(&dir, &[("app/Cemu_2.6/mlc01/save.bin", "save")]);
    install(&dir, "v2", &[("Cemu_2.7/Cemu.exe", "2")], Some("app/Cemu_2.6/Cemu.exe"), "app/Cemu_2.7/Cemu.exe");
    assert_eq!(contents(&dir), pairs(&[("app/Cemu_2.7/Cemu.exe", "2"), ("app/Cemu_2.7/mlc01/save.bin", "save")]));
    assert!(!dir.join("app/Cemu_2.6").exists());
    // Also after it was removed, and when the archive has no folder of its own any more.
    remove_build(&dir, &dir.join("app/Cemu_2.7/Cemu.exe")).unwrap();
    let old = read_record(&dir).unwrap().program;
    install(&dir, "v3", &[("Cemu.exe", "3")], old.as_deref(), "app/Cemu.exe");
    assert_eq!(contents(&dir), pairs(&[("app/Cemu.exe", "3"), ("app/mlc01/save.bin", "save")]));
}

#[test]
fn a_build_without_a_list_of_its_files_only_loses_its_program() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    write(&dir, &[("app/emu.exe", "1"), ("app/a.dll", "1"), ("app/save.bin", "save")]);
    write_record(&dir, &record("v1", None, None)).unwrap();
    install(&dir, "v2", &[("emu.exe", "2"), ("a.dll", "2")], Some("app/emu.exe"), "app/emu.exe");
    let updated = [("app/a.dll", "2"), ("app/a.dll.old", "1"), ("app/emu.exe", "2"), ("app/save.bin", "save")];
    assert_eq!(contents(&dir), pairs(&updated));
    write_record(&dir, &record("v2", None, None)).unwrap();
    remove_build(&dir, &dir.join("app/emu.exe")).unwrap();
    assert_eq!(contents(&dir), pairs(&[updated[0], updated[1], updated[3]]));
}

#[test]
fn a_failed_update_puts_the_previous_build_back() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    install(&dir, "v1", &[("Emu-1/emu.exe", "1"), ("Emu-1/data/a", "1")], None, "app/Emu-1/emu.exe");
    write(&dir, &[("app/Emu-1/save.bin", "save")]);
    let before = contents(&dir);
    // There is nothing to put in: it fails once the old files were moved.
    let missing = dir.join(APP_NEW);
    assert!(swap_in(&dir, &missing, Some("app/Emu-1/emu.exe"), "app/Emu-2/emu.exe").is_err());
    assert_eq!(contents(&dir), before);
    assert!(!dir.join(APP_OLD).exists());
}

#[test]
fn a_record_names_nothing_outside_its_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    write(tmp.path(), &[("mine.txt", "mine"), ("emu/app/emu.exe", "1")]);
    let outside = tmp.path().join("mine.txt").to_string_lossy().into_owned();
    write_record(&dir, &record("v1", Some(vec!["../mine.txt".into(), outside, "app/emu.exe".into()]), None)).unwrap();
    remove_build(&dir, &dir.join("app/emu.exe")).unwrap();
    assert!(tmp.path().join("mine.txt").is_file() && !dir.exists());
}
