use std::collections::HashMap;

use serde_json::json;

use super::*;
use crate::fixtures::{zip_of, BACKLOGGD_STATUS};
use crate::manifest::parse;

const URL: &str = "https://lists.example.org/extensions/index.json";

struct Fake(HashMap<String, Vec<u8>>);

impl ListFetcher for Fake {
    fn fetch(&self, url: &str, max: u64) -> Result<Vec<u8>, String> {
        let body = self.0.get(url).cloned().ok_or_else(|| "offline".to_owned())?;
        if body.len() as u64 > max {
            return Err("too large".into());
        }
        Ok(body)
    }
}

fn manifest_v(version: &str) -> String {
    BACKLOGGD_STATUS.replacen("version = \"1.0.0\"", &format!("version = \"{version}\""), 1)
}

fn zip_v(version: &str) -> Vec<u8> {
    zip_of(&[("extension.toml", manifest_v(version).as_bytes()), ("main.js", b"export function link() {}")])
}

fn list_with(version: &str, zip: &[u8], digest: &str) -> String {
    json!({
        "type": "extensions",
        "revoked": [{ "id": "backloggd-status", "versions": ["0.9.0"], "reason": "broken" }],
        "extensions": [{
            "id": "backloggd-status", "name": "Backloggd Status", "version": version, "api": 1, "author": "reubensinha",
            "hosts": ["backloggd.com", "www.backloggd.com"], "permissionsDigest": digest,
            "package": { "url": "https://files.example.org/bs.heronite-ext", "sha256": heronite_package::id::sha256_hex(zip), "size": zip.len() }
        }]
    })
    .to_string()
}

fn digest_v(version: &str) -> String {
    permissions_digest(&parse(&manifest_v(version)).unwrap())
}

#[test]
fn a_download_is_checked_against_its_entry() {
    let zip = zip_v("1.1.0");
    let digest = digest_v("1.1.0");
    let files = |bytes: Vec<u8>| Fake(HashMap::from([("https://files.example.org/bs.heronite-ext".to_owned(), bytes)]));
    let at = ListLocation::Address(URL.into());
    let entry = crate::index::parse(&list_with("1.1.0", &zip, &digest)).unwrap().entries.remove(0);
    let pkg = download(&files(zip.clone()), &at, &entry).unwrap();
    assert_eq!(pkg.manifest.version.to_string(), "1.1.0");

    let mut tampered = zip.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(matches!(download(&files(tampered), &at, &entry), Err(ExtError::Checksum(_))));
    assert!(matches!(download(&Fake(HashMap::new()), &at, &entry), Err(ExtError::Download(_))));

    let lying = crate::index::parse(&list_with("1.1.0", &zip, &"e".repeat(64))).unwrap().entries.remove(0);
    assert!(matches!(download(&files(zip.clone()), &at, &lying), Err(ExtError::NotAsListed(_))));
    let other = zip_v("1.2.0");
    let entry_v = crate::index::parse(&list_with("1.1.0", &other, &digest)).unwrap().entries.remove(0);
    assert!(matches!(download(&files(other), &at, &entry_v), Err(ExtError::NotAsListed(_))));
}

#[test]
fn a_cached_list_uses_the_same_release_for_the_badge_permissions_and_download() {
    let tmp = tempfile::tempdir().unwrap();
    let version = "1.1.0";
    let zip = zip_v(version);
    let digest = digest_v(version);
    let mut list: serde_json::Value = serde_json::from_str(&list_with("1.0.0", &zip_v("1.0.0"), &"a".repeat(64))).unwrap();
    let next: serde_json::Value = serde_json::from_str(&list_with(version, &zip, &digest)).unwrap();
    list["releases"] = json!([next["extensions"][0], {"minHeronite":"9999.0.0"}]);
    let location = ListLocation::Address(URL.into());
    let fetcher = Fake(HashMap::from([
        (URL.into(), list.to_string().into_bytes()),
        ("https://files.example.org/bs.heronite-ext".into(), zip.clone()),
    ]));
    let live = read_list(&fetcher, tmp.path(), &location);
    let cached = read_list(&Fake(HashMap::new()), tmp.path(), &location);
    assert!(cached.from_cache);
    assert_eq!(cached.index, live.index);
    let mut installed = InstalledVersion {
        id: "backloggd-status".into(),
        version: "1.0.0".parse().unwrap(),
        list: Some(URL.into()),
        permissions_digest: "a".repeat(64),
    };
    let copies = [cached];
    let offered = updates(&copies, std::slice::from_ref(&installed));
    assert_eq!(offered.len(), 1);
    assert!(offered[0].permissions_changed);
    let selected = &offered[0].entry;
    assert_eq!(selected.permissions_digest, digest);
    assert_eq!(download(&fetcher, &location, selected).unwrap().manifest.version.to_string(), version);
    let packages = tmp.path().join("packages");
    std::fs::create_dir(&packages).unwrap();
    std::fs::write(packages.join("backloggd-status-1.1.0.heronite-ext"), zip).unwrap();
    std::fs::write(tmp.path().join("backloggd-status.heronite-ext"), zip_v("1.0.0")).unwrap();
    let local = ListLocation::File(tmp.path().join("index.json"));
    assert_eq!(download(&fetcher, &local, selected).unwrap().manifest.version.to_string(), version);
    installed.version = "1.2.0".parse().unwrap();
    assert!(updates(&copies, &[installed]).is_empty());
}

#[test]
fn another_list_can_withdraw_the_newest_release_but_never_supply_its_replacement() {
    let item = |version: &str| {
        let v: serde_json::Value = serde_json::from_str(&list_with(version, &zip_v(version), &digest_v(version))).unwrap();
        v["extensions"][0].clone()
    };
    let copy = |key: &str, list: serde_json::Value| ListCopy {
        key: key.to_owned(),
        index: Some(index::parse(&list.to_string()).unwrap()),
        read_at: None,
        from_cache: false,
        error: None,
    };
    let origin = copy(URL, json!({"type":"extensions","extensions":[item("1.0.0")],"releases":[item("1.2.0"),item("1.1.0")]}));
    let other = copy(
        "https://other.example.org",
        json!({
            "type":"extensions", "extensions":[item("9.0.0")],
            "revoked":[{"id":"backloggd-status","versions":["1.2.0"]}]
        }),
    );
    let installed = [InstalledVersion {
        id: "backloggd-status".into(),
        version: "1.0.0".parse().unwrap(),
        list: Some(URL.into()),
        permissions_digest: digest_v("1.0.0"),
    }];
    let copies = [origin, other];
    let offers = updates(&copies, &installed);
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].entry.version.to_string(), "1.1.0");
    assert_eq!(offers[0].list, URL);
    let mut all = all_revoked(&copies);
    all[0].versions.clear();
    assert!(updates_with_revocations(&copies, &installed, &all).is_empty());
}
