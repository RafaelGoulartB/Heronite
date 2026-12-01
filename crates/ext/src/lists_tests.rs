use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::fixtures::{zip_of, BACKLOGGD_STATUS};
use crate::manifest::parse;

const URL: &str = "https://lists.example.org/extensions/index.json";

/// Serves fixed bodies by address; an address it does not have is offline.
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
fn a_list_is_kept_for_offline_use() {
    let cache = tempfile::tempdir().unwrap();
    let zip = zip_v("1.1.0");
    let body = list_with("1.1.0", &zip, &digest_v("1.1.0"));
    let online = Fake(HashMap::from([(URL.to_owned(), body.into_bytes())]));
    let at = ListLocation::Address(URL.into());
    let copy = read_list(&online, cache.path(), &at);
    assert!(copy.error.is_none() && !copy.from_cache);
    assert_eq!(copy.index.as_ref().unwrap().entries.len(), 1);

    let offline = Fake(HashMap::new());
    let copy = read_list(&offline, cache.path(), &at);
    assert!(copy.from_cache);
    assert_eq!(copy.error.as_deref(), Some("offline"));
    assert_eq!(copy.index.unwrap().entries.len(), 1);

    let nothing = read_list(&offline, cache.path(), &ListLocation::Address("https://other.example.org/i.json".into()));
    assert!(nothing.index.is_none() && nothing.error.is_some());
    let plain = read_list(&online, cache.path(), &ListLocation::Address("http://lists.example.org/i.json".into()));
    assert!(plain.index.is_none(), "https only");
}

#[test]
fn updates_say_whether_permissions_changed() {
    let zip = zip_v("1.1.0");
    let index = crate::index::parse(&list_with("1.1.0", &zip, &digest_v("1.1.0"))).unwrap();
    let copies = [ListCopy { key: URL.into(), index: Some(index), read_at: None, from_cache: false, error: None }];
    let mut installed = InstalledVersion {
        id: "backloggd-status".into(),
        version: semver::Version::new(1, 0, 0),
        list: Some(URL.into()),
        permissions_digest: digest_v("1.0.0"),
    };
    let found = updates(&copies, std::slice::from_ref(&installed));
    assert_eq!(found.len(), 1);
    assert!(!found[0].permissions_changed, "the same permissions: it may go on by itself");
    installed.permissions_digest = "f".repeat(64);
    assert!(updates(&copies, std::slice::from_ref(&installed))[0].permissions_changed);
    installed.version = semver::Version::new(1, 1, 0);
    assert!(updates(&copies, std::slice::from_ref(&installed)).is_empty(), "nothing newer");
    installed.list = None;
    installed.version = semver::Version::new(1, 0, 0);
    assert!(updates(&copies, &[installed]).is_empty(), "a file has no list");

    let revoked = revocations(&copies, &[("backloggd-status".into(), "0.9.0".into()), ("backloggd-status".into(), "1.0.0".into())]);
    assert_eq!(revoked.len(), 1);
    assert_eq!(revoked[0].1.reason, "broken");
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

    // Not the bytes the list names.
    let mut tampered = zip.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(matches!(download(&files(tampered), &at, &entry), Err(ExtError::Checksum(_))));
    assert!(matches!(download(&Fake(HashMap::new()), &at, &entry), Err(ExtError::Download(_))));

    // The list's digest is not the package's permissions.
    let lying = crate::index::parse(&list_with("1.1.0", &zip, &"e".repeat(64))).unwrap().entries.remove(0);
    assert!(matches!(download(&files(zip.clone()), &at, &lying), Err(ExtError::NotAsListed(_))));
    // Another version than the entry says.
    let other = zip_v("1.2.0");
    let entry_v = crate::index::parse(&list_with("1.1.0", &other, &digest)).unwrap().entries.remove(0);
    assert!(matches!(download(&files(other), &at, &entry_v), Err(ExtError::NotAsListed(_))));
}

#[test]
fn a_list_on_this_computer_gives_files_from_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let zip = zip_v("1.1.0");
    std::fs::write(dir.path().join("backloggd-status.heronite-ext"), &zip).unwrap();
    let index_path: PathBuf = dir.path().join("index.json");
    std::fs::write(&index_path, list_with("1.1.0", &zip, &digest_v("1.1.0"))).unwrap();
    let at = ListLocation::File(index_path);
    let copy = read_list(&Fake(HashMap::new()), dir.path(), &at);
    let entry = copy.index.unwrap().entries.remove(0);
    let pkg = download(&Fake(HashMap::new()), &at, &entry).unwrap();
    assert_eq!(pkg.manifest.id, "backloggd-status");
}
