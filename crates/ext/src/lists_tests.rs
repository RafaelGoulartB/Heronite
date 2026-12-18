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
