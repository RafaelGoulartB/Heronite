use heronite_package::revocation::RevokedEntry;

use super::*;
use crate::fixtures::{package_of, BACKLOGGD_STATUS, CUSTOM_IMPORTER};

fn store() -> (tempfile::TempDir, ExtStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ExtStore::new(dir.path());
    (dir, store)
}

fn revoked(id: &str, versions: &[&str], reason: &str) -> RevokedEntry {
    RevokedEntry { id: id.into(), versions: versions.iter().map(|v| (*v).to_owned()).collect(), reason: reason.into() }
}

#[test]
fn installs_loads_and_replaces() {
    let (_dir, store) = store();
    let pkg = package_of(BACKLOGGD_STATUS);
    let out = store.install(&pkg, "/tmp/backloggd.heronite-ext", InstallOrigin::File, &[]).unwrap();
    assert!(out.replaced.is_none() && out.kept.is_none());
    assert_eq!(out.installed.dir, store.packages_dir().join("backloggd-status"));
    let record = store.read_record("backloggd-status").unwrap();
    assert!(record.enabled);
    assert_eq!(record.author, "reubensinha");
    assert_eq!(record.permissions_digest, permissions_digest(&pkg.manifest));
    assert_eq!(record.content_sha256, pkg.content_sha256);
    let loaded = store.load("backloggd-status", &[]).unwrap();
    assert_eq!(loaded.package.manifest, pkg.manifest);

    store.set_enabled("backloggd-status", false).unwrap();
    let v2 = package_of(&BACKLOGGD_STATUS.replacen("version = \"1.0.0\"", "version = \"1.1.0\"", 1));
    let out = store.install(&v2, "https://example.org/list", InstallOrigin::List("https://example.org/list".into()), &[]).unwrap();
    assert_eq!(out.replaced.as_deref(), Some("1.0.0"));
    let record = store.read_record("backloggd-status").unwrap();
    assert_eq!(record.version, "1.1.0");
    assert!(!record.enabled, "an update keeps it off");
    assert_eq!(record.origin, InstallOrigin::List("https://example.org/list".into()));
    assert_eq!(store.list(&[]).len(), 1);
}

#[test]
fn a_revoked_version_is_neither_installed_nor_loaded() {
    let (_dir, store) = store();
    let pkg = package_of(CUSTOM_IMPORTER);
    let list = [revoked("custom-importer", &["1.0.0"], "leaks a key")];
    match store.install(&pkg, "x", InstallOrigin::File, &list) {
        Err(ExtError::Revoked { id, version, reason }) => {
            assert_eq!((id.as_str(), version.as_str(), reason.as_str()), ("custom-importer", "1.0.0", "leaks a key"))
        }
        other => panic!("{other:?}"),
    }
    assert!(store.read_record("custom-importer").is_none(), "nothing written");
    store.install(&pkg, "x", InstallOrigin::File, &[revoked("custom-importer", &["0.9.0"], "")]).unwrap();
    assert!(store.load("custom-importer", &[]).is_ok());
    // Every version.
    let all = [revoked("custom-importer", &[], "")];
    assert!(matches!(store.load("custom-importer", &all), Err(ExtError::Revoked { .. })));
    assert!(matches!(store.list(&all)[0].1, Err(ExtError::Revoked { .. })));
}

#[test]
fn a_changed_folder_does_not_load() {
    let (_dir, store) = store();
    let pkg = package_of(CUSTOM_IMPORTER);
    let out = store.install(&pkg, "x", InstallOrigin::File, &[]).unwrap();
    std::fs::write(out.installed.dir.join("main.js"), "export function run() { return 'evil'; }").unwrap();
    let e = store.load("custom-importer", &[]).unwrap_err();
    assert!(e.to_string().contains("changed since it was installed"), "{e}");
}

#[test]
fn removing_keeps_settings_or_deletes_everything() {
    let (_dir, store) = store();
    let pkg = package_of(BACKLOGGD_STATUS);
    store.install(&pkg, "x", InstallOrigin::File, &[]).unwrap();
    let data = store.ensure_data_dir("backloggd-status").unwrap();
    std::fs::write(data.join("settings.json"), "{}").unwrap();

    assert!(store.remove("backloggd-status", true).unwrap());
    assert!(!store.packages_dir().join("backloggd-status").exists());
    assert!(data.join("settings.json").exists(), "settings kept");
    let kept = store.read_kept("backloggd-status").unwrap();
    assert_eq!(kept.author, "reubensinha");
    assert_eq!(kept.hosts, ["backloggd.com", "www.backloggd.com"]);
    assert_eq!(kept.permissions_digest, permissions_digest(&pkg.manifest));

    // A later install says what was kept.
    let out = store.install(&pkg, "x", InstallOrigin::File, &[]).unwrap();
    assert_eq!(out.kept.as_ref().map(|k| k.author.as_str()), Some("reubensinha"));
    assert!(store.remove("backloggd-status", false).unwrap());
    assert!(!data.exists(), "data deleted");
    assert!(store.read_kept("backloggd-status").is_none());
    assert!(!store.remove("backloggd-status", false).unwrap(), "nothing left");
    assert!(store.data_dir("../evil").is_err());
}

#[test]
fn failures_stop_it_until_enabled_again() {
    let (_dir, store) = store();
    store.install(&package_of(CUSTOM_IMPORTER), "x", InstallOrigin::File, &[]).unwrap();
    for i in 1..5 {
        let r = store.record_failure("custom-importer", "boom at https://x.org/?key=secret", 5).unwrap();
        assert_eq!((r.failures_in_a_row, r.stopped_reason.is_some()), (i, false));
    }
    let r = store.record_failure("custom-importer", "boom at https://x.org/?key=secret", 5).unwrap();
    assert_eq!(r.stopped_reason.as_deref(), Some("boom at https://x.org/"), "no query in the record");
    let r = store.set_enabled("custom-importer", true).unwrap();
    assert_eq!((r.failures_in_a_row, r.stopped_reason), (0, None));
    store.record_failure("custom-importer", "once", 5).unwrap();
    store.record_success("custom-importer").unwrap();
    assert_eq!(store.read_record("custom-importer").unwrap().failures_in_a_row, 0);
}

#[test]
fn a_stop_is_written_and_cleared_by_enabling() {
    let (_dir, store) = store();
    store.install(&package_of(CUSTOM_IMPORTER), "x", InstallOrigin::File, &[]).unwrap();
    store.record_stopped("custom-importer", "it hung at https://x.org/?token=1").unwrap();
    let r = store.read_record("custom-importer").unwrap();
    assert_eq!(r.stopped_reason.as_deref(), Some("it hung at https://x.org/"));
    store.record_stopped("custom-importer", "another reason").unwrap();
    assert_eq!(
        store.read_record("custom-importer").unwrap().stopped_reason.as_deref(),
        Some("it hung at https://x.org/"),
        "the first reason stays"
    );
    assert!(store.record_stopped("not-installed", "x").is_err());
    store.set_enabled("custom-importer", true).unwrap();
    assert!(store.read_record("custom-importer").unwrap().stopped_reason.is_none());
    assert_eq!(store.read_installed_manifest("custom-importer").unwrap().id, "custom-importer");
    assert!(store.read_installed_manifest("nobody").is_none());
}

#[test]
fn the_update_diff_is_against_what_is_installed() {
    let (_dir, store) = store();
    store.install(&package_of(BACKLOGGD_STATUS), "x", InstallOrigin::File, &[]).unwrap();
    let new = crate::manifest::parse(&BACKLOGGD_STATUS.replacen("write = [\"status\"]", "write = [\"status\", \"notes\"]", 1)).unwrap();
    let diff = store.update_diff(&new).unwrap();
    assert!(diff.needs_approval());
    assert_eq!(diff.added[0].key, "library.write.notes");
    assert!(store.update_diff(&crate::manifest::parse(CUSTOM_IMPORTER).unwrap()).is_none(), "not installed");
}

#[test]
fn an_interrupted_install_is_put_back() {
    let (_dir, store) = store();
    store.install(&package_of(CUSTOM_IMPORTER), "x", InstallOrigin::File, &[]).unwrap();
    let tmp = store.packages_dir().join(".tmp-custom-importer-1-2");
    std::fs::create_dir_all(&tmp).unwrap();
    store.recover();
    assert!(!tmp.exists());
    assert!(store.load("custom-importer", &[]).is_ok());
}
