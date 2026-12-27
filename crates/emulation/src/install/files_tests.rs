use super::*;

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn record(tag: &str, files: Option<Vec<String>>, program: Option<&str>) -> Record {
    Record {
        repo: "o/r".into(),
        tag: tag.into(),
        asset: "a".into(),
        installed_at: String::new(),
        files,
        sums: BTreeMap::new(),
        program: program.map(Into::into),
        flat: false,
    }
}

/// Installs an archive of `files` in `dir`, as a download does.
fn install(dir: &Path, tag: &str, files: &[(&str, &str)], old_program: Option<&str>, program: &str) {
    let fresh = dir.join(APP_NEW);
    write(&fresh, files);
    let (placed, sums) = shipped(&fresh, dir, &dir.join(APP_DIR)).unwrap();
    swap_in(dir, &fresh, old_program, program).unwrap();
    write_record(dir, &Record { sums, ..record(tag, Some(placed), Some(program)) }).unwrap();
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
fn a_file_changed_since_it_came_is_the_users() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    let build = |v: &'static str, keys: &'static str| [("P/emu.exe", v), ("P/emu.ini", "default"), ("P/keys.ini", keys), ("P/a.dat", v)];
    install(&dir, "v1", &build("1", "one"), None, "app/P/emu.exe");
    write(&dir, &[("app/P/emu.ini", "mine"), ("app/P/keys.ini", "mine"), ("app/P/emu.exe", "updated itself")]);
    install(&dir, "v2", &build("2", "two"), Some("app/P/emu.exe"), "app/P/emu.exe");
    // In use while the build ships the same default; else beside the new one.
    let updated = [
        ("app/P/a.dat", "2"),
        ("app/P/emu.exe", "2"),
        ("app/P/emu.ini", "mine"),
        ("app/P/keys.ini", "two"),
        ("app/P/keys.ini.old", "mine"),
    ];
    assert_eq!(contents(&dir), pairs(&updated));

    remove_build(&dir, &dir.join("app/P/emu.exe")).unwrap();
    assert_eq!(contents(&dir), pairs(&[updated[2], updated[4]]));
    assert_eq!(read_record(&dir).unwrap().files, Some(vec![]));
    install(&dir, "v2", &build("2", "two"), Some("app/P/emu.exe"), "app/P/emu.exe");
    assert_eq!(contents(&dir), pairs(&updated));
    // Put back as it came: nothing of the user's is in it.
    write(&dir, &[("app/P/emu.ini", "default")]);
    remove_build(&dir, &dir.join("app/P/emu.exe")).unwrap();
    assert_eq!(contents(&dir), pairs(&[updated[4]]));
}

#[test]
fn a_changed_file_stays_in_use_only_for_its_own_default() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    install(&dir, "v1", &[("P-1/emu.exe", "1"), ("P-1/a.ini", "one"), ("P-1/b.ini", "two")], None, "app/P-1/emu.exe");
    write(&dir, &[("app/P-1/a.ini", "my a"), ("app/P-1/b.ini", "my b")]);
    // The folder has another name now, and the default of `b` is what `a` had.
    install(&dir, "v2", &[("P-2/emu.exe", "2"), ("P-2/a.ini", "one"), ("P-2/b.ini", "one")], Some("app/P-1/emu.exe"), "app/P-2/emu.exe");
    let expected = [("app/P-2/a.ini", "my a"), ("app/P-2/b.ini", "one"), ("app/P-2/b.ini.old", "my b"), ("app/P-2/emu.exe", "2")];
    assert_eq!(contents(&dir), pairs(&expected));
}

#[test]
fn a_changed_file_that_did_not_follow_the_program_says_nothing_of_the_one_there() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    install(&dir, "v1", &[("P-1/emu.exe", "1"), ("P-1/emu.ini", "default")], None, "app/P-1/emu.exe");
    write(&dir, &[("app/P-1/emu.ini", "mine"), ("app/P-2/emu.ini", "another")]);
    install(&dir, "v2", &[("P-2/emu.exe", "2"), ("P-2/emu.ini", "default")], Some("app/P-1/emu.exe"), "app/P-2/emu.exe");
    let expected =
        [("app/P-1/emu.ini", "mine"), ("app/P-2/emu.exe", "2"), ("app/P-2/emu.ini", "default"), ("app/P-2/emu.ini.old", "another")];
    assert_eq!(contents(&dir), pairs(&expected));
}

#[cfg(unix)]
#[test]
fn an_update_and_a_removal_leave_a_linked_folder_as_it_is() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let (dir, other) = (tmp.path().join("emu"), tmp.path().join("other"));
    write(&other, &[("emu.exe", "another"), ("saves/a", "save")]);
    fs::create_dir_all(other.join("empty")).unwrap();
    install(&dir, "v1", &[("v1/emu.exe", "1")], None, "app/v1/emu.exe");
    fs::remove_dir_all(dir.join("app/v1")).unwrap();
    symlink(&other, dir.join("app/v1")).unwrap();
    install(&dir, "v2", &[("v2/emu.exe", "2")], Some("app/v1/emu.exe"), "app/v2/emu.exe");
    let theirs = pairs(&[("emu.exe", "another"), ("saves/a", "save")]);
    assert_eq!(contents(&other), theirs);
    assert_eq!(fs::read(dir.join("app/v2/emu.exe")).unwrap(), b"2");

    fs::remove_dir_all(dir.join("app")).unwrap();
    symlink(&other, dir.join("app")).unwrap();
    remove_build(&dir, &dir.join("app/v2/emu.exe")).unwrap();
    assert_eq!(contents(&other), theirs);
    assert!(other.join("empty").is_dir());
}

#[cfg(unix)]
#[test]
fn what_is_behind_a_link_or_took_the_place_of_one_is_not_deleted() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let (dir, other) = (tmp.path().join("emu"), tmp.path().join("other"));
    write(&other, &[("emu.exe", "another"), ("same.dat", "1")]);
    let fresh = dir.join(APP_NEW);
    write(&fresh, &[("bin/emu.exe", "1"), ("bin/same.dat", "1"), ("default.ini", "default")]);
    symlink("default.ini", fresh.join("emu.ini")).unwrap();
    symlink("default.ini", fresh.join("other.ini")).unwrap();
    install(&dir, "v1", &[], None, "app/bin/emu.exe");
    // The user's folder is where the program was, and the settings are written over the link.
    fs::remove_dir_all(dir.join("app/bin")).unwrap();
    symlink(&other, dir.join("app/bin")).unwrap();
    fs::remove_file(dir.join("app/emu.ini")).unwrap();
    write(&dir, &[("app/emu.ini", "mine")]);
    remove_build(&dir, &dir.join("app/bin/emu.exe")).unwrap();
    assert_eq!(contents(&other), pairs(&[("emu.exe", "another"), ("same.dat", "1")]));
    assert_eq!(list(&dir).unwrap(), ["app/bin", "app/emu.ini", RECORD]);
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
fn a_program_outside_the_folder_carries_nothing_in() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("emu");
    write(tmp.path(), &[("other/emu.exe", "another"), ("other/save.bin", "save"), ("emu/mine.txt", "mine")]);
    let fresh = dir.join(APP_NEW);
    write(&fresh, &[("bin/emu.exe", "2")]);
    write_record(&dir, &Record { flat: true, ..record("v1", None, Some("../other/emu.exe")) }).unwrap();
    swap_in(&dir, &fresh, Some("../other/emu.exe"), "bin/emu.exe").unwrap();
    assert_eq!(contents(&tmp.path().join("other")), pairs(&[("emu.exe", "another"), ("save.bin", "save")]));
    assert_eq!(contents(&dir), pairs(&[("bin/emu.exe", "2"), ("mine.txt", "mine")]));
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
