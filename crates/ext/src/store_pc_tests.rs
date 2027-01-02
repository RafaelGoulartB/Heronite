use std::io::Cursor;

use super::*;
use crate::store_sync::check_install_plan;
use crate::{
    InstallPlan, MemorySecretBackend, NoopLibraryHost, PermissionDiff, RiskLevel, StoreGameEntry, StoreLaunchKind, SupervisorConfig,
};

const MANIFEST: &str = r#"
api = 1
id = "pc-test"
name = "PC store"
version = "1.0.0"
author = "Tests"
main = "main.js"
[permissions.library]
store = true
[permissions.network]
hosts = ["store.test", "*.cdn.test", "http://legacy.test"]
[permissions.optional]
list = ["network.hosts.store.test", "library.store"]
[library]
store = "pc-test"
name = "PC store"
install = ["pc-download", "handoff"]
"#;

fn entry(plan: Value) -> StoreGameEntry {
    serde_json::from_value(json!({ "storeGameId": "42", "title": "Game", "installPlan": plan })).unwrap()
}

#[test]
fn pc_download_is_disclosed_and_only_lists_platforms() {
    let old = crate::manifest::parse(&MANIFEST.replace("\"pc-download\", ", "")).unwrap();
    let new = crate::manifest::parse(MANIFEST).unwrap();
    let diff = PermissionDiff::between(&old, &new);
    assert!(diff.needs_approval());
    assert!(diff.added.iter().any(|i| i.level == RiskLevel::High && i.key == "library.store:pc-download"));
    let listed = &new.library.as_ref().unwrap().install;
    let make = |platforms: &[&str]| entry(json!({ "kind": "pc-download", "platforms": platforms }));
    let mut game = make(&["linux", "windows"]);
    assert_eq!(check_install_plan(&game, listed), Ok(()));
    assert_eq!(serde_json::to_value(&game.install_plan).unwrap(), json!({"kind":"pc-download", "platforms":["linux","windows"]}));
    assert!(check_install_plan(&game, &[InstallMethod::Download]).is_err());
    game.launch = StoreLaunchKind::Exec { path: "/bin/sh".into(), args: vec![], cwd: None };
    assert!(check_install_plan(&game, listed).is_err());
    assert_eq!(check_install_plan(&make(&["windows"]), listed), Ok(()));
    for platforms in [&[][..], &["linux", "linux"], &["windows", "linux", "windows"], &["macos"], &["Linux"]] {
        assert!(check_install_plan(&make(platforms), listed).is_err());
    }
}

#[test]
fn a_handoff_has_plain_text_a_public_link_and_an_optional_product() {
    let plan = json!({"kind":"handoff", "uri":"https://store.test/keys", "label":"Get key", "provider":"steam", "productId":"42"});
    let check = |p| check_install_plan(&entry(p), &[InstallMethod::Handoff]);
    assert_eq!(check(plan.clone()), Ok(()));
    let got = entry(plan.clone()).install_plan.unwrap();
    assert!(matches!(&got, InstallPlan::Handoff { product_id: Some(id), .. } if id == "42"));
    assert_eq!(serde_json::to_value(got).unwrap(), plan);
    assert_eq!(check(json!({"kind":"handoff", "uri":"https://store.test/keys"})), Ok(()));
    for (k, v) in [
        ("provider", Value::Null),
        ("productId", Value::Null),
        ("provider", json!("other")),
        ("productId", json!("0")),
        ("productId", json!("+1")),
        ("productId", json!("123abc")),
        ("label", json!(" ")),
        ("label", json!("Get\nkey")),
        ("label", json!("x".repeat(65))),
    ] {
        let mut bad = plan.clone();
        bad[k] = v;
        assert!(check(bad).is_err());
    }
    for uri in [
        "file:///tmp/game",
        "http://store.test/keys",
        "https://secret@store.test/",
        "https://store.test/keys?key=secret",
        "https://store.test/keys#secret",
        "https://127.0.0.1/",
        "https://store.test:8080/",
        "https://store.test/\nsecret",
        "https://store.test\\@bad.test/",
    ] {
        let mut bad = plan.clone();
        bad["uri"] = json!(uri);
        assert!(!check(bad).unwrap_err().contains("secret"));
    }
}

#[test]
fn opening_a_link_requires_the_current_store_and_manifest_host_grants() {
    let dir = tempfile::tempdir().unwrap();
    let manager = ExtManager::with_secrets(
        dir.path().join("root"),
        SupervisorConfig::new(dir.path().join("no-host")),
        Arc::new(NoopLibraryHost),
        Arc::new(MemorySecretBackend::new()),
    );
    let folder = dir.path().join("store");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join(crate::MANIFEST_FILE), MANIFEST).unwrap();
    fs::write(folder.join("main.js"), "export function onResolveInstall() {}").unwrap();
    let id = manager.register_dev(&folder).unwrap().id;
    let uri = "https://store.test/keys";
    assert!(!handoff_allowed(&manager, &id, uri));
    assert!(!download_allowed(&manager, &id));
    manager.approve_optional(&id, "library.store").unwrap();
    assert!(download_allowed(&manager, &id));
    assert!(!handoff_allowed(&manager, &id, uri));
    manager.approve_optional(&id, "network.hosts.store.test").unwrap();
    assert!(handoff_allowed(&manager, &id, uri));
    assert!(handoff_allowed(&manager, &id, "https://one.cdn.test/keys"));
    assert!(!handoff_allowed(&manager, &id, "http://legacy.test/file"));
    assert!(!handoff_allowed(&manager, &id, "https://store.test/keys?token=secret"));
    manager.grants(&id).unwrap().grant_host("https://other.test", "url").unwrap();
    assert!(!handoff_allowed(&manager, &id, "https://other.test/"));
    manager.revoke_grant(&id, "optional:network.hosts.store.test").unwrap();
    assert!(!handoff_allowed(&manager, &id, uri));
    manager.revoke_grant(&id, "optional:library.store").unwrap();
    assert!(!download_allowed(&manager, &id));
    assert!(!handoff_allowed(&manager, &id, "https://one.cdn.test/keys"));
    manager.unregister(&id);
    assert!(!download_allowed(&manager, &id));
    assert!(!handoff_allowed(&manager, &id, uri));
}

const SIGNED: &str = "https://one.cdn.test/secret-path?token=secret";

#[test]
fn the_resolver_cannot_supply_extra_fields_paths_or_error_text() {
    for format in ["zip", "tar", "installer"] {
        assert!(resolution(json!({"url":SIGNED, "format":format, "executable":"Folder/Game.exe"})).is_ok());
    }
    for error in ["expired", "unavailable", "failed"] {
        assert_ne!(resolution(json!({"error":error})).err(), Some(INVALID));
    }
    assert_eq!(resolution(json!({"error":SIGNED})).err(), Some(INVALID));
    for (field, value) in [
        ("url", json!("http://legacy.test/secret")),
        ("url", json!("https://secret:pw@store.test/")),
        ("url", json!("https://store.test/#secret")),
        ("format", json!("exe")),
        ("size", json!(0)),
        ("size", json!(-1)),
        ("size", json!(MAX_PACKAGE_BYTES + 1)),
        ("size", Value::Null),
        ("sha256", json!("x".repeat(64))),
        ("sha256", json!("abcd")),
        ("headers", json!({"Cookie":"secret"})),
        ("error", json!("expired")),
        ("executable", json!("../secret")),
        ("executable", json!("C:/secret.exe")),
        ("executable", json!("a//b")),
        ("executable", json!("a/./b")),
        ("executable", json!("CON.exe")),
        ("executable", json!("/tmp/secret")),
        ("executable", json!("a\\secret")),
    ] {
        let mut value_with_field = json!({"url":SIGNED, "format":"zip"});
        value_with_field[field] = value;
        assert_eq!(resolution(value_with_field).err(), Some(INVALID));
    }
}

fn stream(status: u16, body: &'static [u8]) -> HttpStream {
    HttpStream { status, length: Some(body.len() as u64), url: "https://one.cdn.test".into(), body: Box::new(Cursor::new(body)) }
}

fn package() -> Resolution {
    resolution(json!({"url":SIGNED,"format":"zip","size":6,"sha256":heronite_package::id::sha256_hex(b"abcdef")})).unwrap()
}

#[test]
fn resuming_authenticates_the_prefix_and_reports_the_whole_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("download");
    let part = part_of(&file);
    let mut reports = Vec::new();
    let resume = |n| {
        assert_eq!(n, 3);
        Ok((stream(206, b"def"), Some("bytes 3-5/6".into())))
    };
    fs::write(&part, b"abc").unwrap();
    transfer(&package(), &file, &Cancel::new(), &mut |n, t| reports.push((n, t)), resume, &|_| true).unwrap();
    assert_eq!(reports.first(), Some(&(3, Some(6))));
    assert_eq!(reports.last(), Some(&(6, Some(6))));
    assert!(!part.exists());
    assert_eq!(fs::read(&file).unwrap(), b"abcdef");
    fs::remove_file(&file).unwrap();
    fs::write(&part, b"bad").unwrap();
    let error = transfer(&package(), &file, &Cancel::new(), &mut |_, _| {}, resume, &|_| true).unwrap_err();
    assert!(error.contains("SHA-256"));
    assert!(!part.exists());
    assert!(!file.exists());
}

#[test]
fn a_complete_package_or_exact_length_part_is_authenticated_without_another_download() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("package");
    let part = part_of(&file);
    for path in [&part, &file] {
        fs::write(path, b"abcdef").unwrap();
        let mut progress = Vec::new();
        transfer(&package(), &file, &Cancel::new(), &mut |n, t| progress.push((n, t)), |_| panic!("already downloaded"), &|_| true)
            .unwrap();
        assert_eq!(progress, [(6, Some(6))]);
        assert_eq!(fs::read(&file).unwrap(), b"abcdef");
        assert!(!part.exists());
        fs::remove_file(&file).unwrap();
    }
}

#[test]
fn a_changed_or_unverifiable_package_is_replaced_and_revocation_removes_saved_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("package");
    let part = part_of(&file);
    for path in [&file, &part] {
        for checked in [true, false] {
            let mut r = package();
            if !checked {
                r.sha256 = None;
            }
            fs::write(path, b"staler").unwrap();
            let open = |n| {
                assert_eq!(n, 0);
                assert!(!file.exists() && !part.exists());
                Ok((stream(200, b"abcdef"), None))
            };
            transfer(&r, &file, &Cancel::new(), &mut |_, _| {}, open, &|_| true).unwrap();
            assert_eq!(fs::read(&file).unwrap(), b"abcdef");
            fs::remove_file(&file).unwrap();
        }
        fs::write(path, b"abcdef").unwrap();
        let result = transfer(&package(), &file, &Cancel::new(), &mut |_, _| {}, |_| panic!("no access"), &|_| false);
        assert_eq!(result, Err(DISABLED));
        assert!(!part.exists() && !file.exists());
    }
}

#[test]
fn short_checksummed_responses_resume_but_oversize_or_changed_prefixes_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("package");
    let part = part_of(&file);
    for body in [&b"abcdefg"[..], b"abc"] {
        let open = |_| Ok((HttpStream { length: None, ..stream(200, body) }, None));
        assert_eq!(transfer(&package(), &file, &Cancel::new(), &mut |_, _| {}, open, &|_| true), Err(SIZE));
        assert_eq!(part.exists(), body.len() == 3);
    }
    assert_eq!(fs::read(&part).unwrap(), b"abc");
    let open = |n| {
        assert_eq!(n, 3);
        fs::write(&part, b"abcd").unwrap();
        Ok((stream(206, b"def"), Some("bytes 3-5/6".into())))
    };
    let err = transfer(&package(), &file, &Cancel::new(), &mut |_, _| {}, open, &|_| true).unwrap_err();
    assert!(err.contains("SHA-256"));
    assert!(!part.exists() && !file.exists());
}

#[test]
fn an_unsized_stream_that_exhausts_available_disk_reports_no_space() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("package");
    let package = PackageTransfer { offset: 0, max_bytes: MAX_PACKAGE_BYTES, free: Some(2), allowed: &|| true };
    let reply = HttpStream { length: None, ..stream(200, b"abc") };
    let err = write_from(reply, &file, None, None, &Cancel::new(), STALL_TIMEOUT, &mut |_| {}, Some(package)).unwrap_err();
    assert_eq!(err, DownloadError::NoSpace { needed: 3, free: 2 });
    assert_eq!(transfer_error(err), NO_SPACE);
    assert!(!part_of(&file).exists() && !file.exists());
}

#[test]
fn range_ignored_or_unsatisfiable_restarts_with_a_whole_download() {
    let dir = tempfile::tempdir().unwrap();
    for unsatisfiable in [false, true] {
        let file = dir.path().join(if unsatisfiable { "retry" } else { "ignored" });
        fs::write(part_of(&file), b"bad").unwrap();
        let mut offsets = Vec::new();
        transfer(
            &package(),
            &file,
            &Cancel::new(),
            &mut |_, _| {},
            |offset| {
                offsets.push(offset);
                if offset != 0 && unsatisfiable {
                    Ok((stream(416, b""), None))
                } else {
                    Ok((stream(200, b"abcdef"), None))
                }
            },
            &|_| true,
        )
        .unwrap();
        assert_eq!(offsets, if unsatisfiable { vec![3, 0] } else { vec![3] });
        assert_eq!(fs::read(&file).unwrap(), b"abcdef");
    }
}

#[test]
fn wrong_ranges_sizes_and_revoked_grants_never_publish_a_file() {
    for range in [None, Some("bytes 2-5/6"), Some("bytes +3-5/6"), Some("bytes 3-4/6"), Some("bytes 3-5/*"), Some("bytes 3-5/7")] {
        assert!(response_size(&stream(206, b"def"), range, 3, Some(6)).is_err());
    }
    assert!(response_size(&stream(206, b"ef"), Some("bytes 3-5/6"), 3, Some(6)).is_err());
    assert!(response_size(&stream(206, b"abcdef"), Some("bytes 0-5/6"), 0, Some(6)).is_err());
    assert!(response_size(&stream(200, b"abc"), None, 0, Some(6)).is_err());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("download");
    let mut r = package();
    r.sha256 = None;
    for body in [&b"abc"[..], b"abcdefg"] {
        let open = |_| Ok((HttpStream { length: None, ..stream(200, body) }, None));
        assert_eq!(transfer(&r, &file, &Cancel::new(), &mut |_, _| {}, open, &|_| true), Err(SIZE));
        assert!(!file.exists() && !part_of(&file).exists());
    }
    let open = |_| Ok((stream(200, b"abcdef"), None));
    assert_eq!(transfer(&r, &file, &Cancel::new(), &mut |_, _| {}, open, &|_| false), Err(DISABLED));
    assert!(!file.exists() && !part_of(&file).exists());
}

#[test]
fn only_a_checksummed_transfer_can_keep_or_resume_a_partial_on_pause() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("download");
    let part = part_of(&file);
    let mut r = package();
    fs::write(&part, b"abc").unwrap();
    for checked in [true, false] {
        let cancel = Cancel::new();
        if !checked {
            r.sha256 = None;
        }
        let open = |offset| {
            if checked {
                assert_eq!(offset, 3);
                Ok((stream(206, b"def"), Some("bytes 3-5/6".into())))
            } else {
                assert_eq!(offset, 0);
                Ok((stream(200, b"abcdef"), None))
            }
        };
        assert_eq!(transfer(&r, &file, &cancel, &mut |_, _| cancel.request(), open, &|_| true), Err(CANCELLED));
        assert!(!file.exists());
        assert_eq!(part.exists(), checked);
    }
}
