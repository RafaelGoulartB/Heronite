use std::path::{Path, PathBuf};

use heronite_data::DataPaths;
use heronite_emulation::detect::{detect_emulators, SystemEnv};
use heronite_emulation::store;

fn fixture() -> Option<PathBuf> {
    let p = std::env::var_os("HERONITE_FIXTURE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp/heronite-fixture"));
    if p.join("local_library/emulators.json").exists() {
        Some(p)
    } else {
        eprintln!("fixture not found at {}; skipping", p.display());
        None
    }
}

fn temp_copy(fixture: &Path) -> (tempfile::TempDir, DataPaths) {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "local_library/emulators.json",
        "local_library/rom-scanners.json",
        "local_library/library.json",
        "local_library/metadata.json",
        "local_library/statuses.json",
        "local_library/settings.json",
        "sideload_apps/library.json",
    ] {
        let from = fixture.join(rel);
        if from.exists() {
            let to = dir.path().join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(from, to).unwrap();
        }
    }
    let paths = DataPaths::at(dir.path());
    (dir, paths)
}

#[test]
fn real_machine_detection_and_ludusavi() {
    let Some(fx) = fixture() else { return };
    let (_d, paths) = temp_copy(&fx);
    let existing = store::list_user_emulators(&paths).unwrap();
    let detected = detect_emulators(&SystemEnv, &existing);
    println!("detected emulators: {}", detected.len());
    for d in &detected {
        println!("  {} -> {} ({}) profiles={}", d.definition_id, d.executable, d.launch_kind, d.profiles.len());
    }

    if std::env::var_os("HERONITE_TEST_REAL_LUDUSAVI").is_none() {
        return;
    }
    use heronite_emulation::ludusavi::{detect_ludusavi, SystemRunner};
    let det = detect_ludusavi(&SystemRunner::default(), &heronite_launch::SystemProbe, None);
    println!("ludusavi: {det:#?}");
    if let Some(det) = det {
        assert!(Path::new(&det.binary).exists());
        assert!(det.version.is_some());
    }
}

#[test]
fn discovery_on_this_pc_is_quick() {
    let Some(fx) = fixture() else { return };
    let existing = store::list_user_emulators(&DataPaths::at(&fx)).unwrap();
    let t = std::time::Instant::now();
    let found = heronite_emulation::discover::discover_emulators(&heronite_emulation::SystemEnv, &existing);
    eprintln!("discovery took {:?}", t.elapsed());
    for d in &found {
        eprintln!("{:<12} {} ({}) added={}", d.name, d.executable, d.source, d.already_added);
    }
    assert!(t.elapsed() < std::time::Duration::from_secs(15));
}
