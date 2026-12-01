use serde_json::json;

use super::*;

fn entry(id: &str, version: &str) -> serde_json::Value {
    json!({
        "id": id, "name": "Backloggd Status", "version": version, "api": 1, "author": "reubensinha",
        "description": "Sync statuses with Backloggd.", "license": "MIT", "os": ["linux", "windows"],
        "hosts": ["backloggd.com"],
        "permissionsDigest": "a".repeat(64),
        "riskSummary": { "level": "high", "items": [{ "level": "high", "title": "Signs you in to backloggd.com" }] },
        "package": { "url": "https://example.org/backloggd-status-1.0.0.heronite-ext", "sha256": "b".repeat(64), "size": 1234 }
    })
}

fn list(entries: Vec<serde_json::Value>) -> String {
    json!({ "type": "extensions", "version": 1, "name": "Test list", "revoked": [{ "id": "acme-rss", "versions": ["1.0.0"], "reason": "leaks a key" }], "extensions": entries }).to_string()
}

#[test]
fn a_list_reads_with_its_revocations() {
    let index = parse(&list(vec![entry("backloggd-status", "1.0.0")])).unwrap();
    assert_eq!(index.name.as_deref(), Some("Test list"));
    let e = index.get("backloggd-status").unwrap();
    assert_eq!(e.version, semver::Version::new(1, 0, 0));
    assert_eq!(e.risk_summary.level, Some(RiskLevel::High));
    assert!(matches!(&e.files, EntryFiles::Package(f) if f.size == 1234));
    assert!(e.runs_here() || Os::current().is_none());
    assert!(index.revocation("acme-rss", "1.0.0").is_some());
    assert!(index.revocation("acme-rss", "1.0.1").is_none());
    assert!(index.warnings.is_empty());
}

#[test]
fn snake_case_keys_and_files_entries_read_too() {
    let mut e = entry("files-entry", "2.0.0");
    let obj = e.as_object_mut().unwrap();
    obj.remove("package");
    let digest = obj.remove("permissionsDigest").unwrap();
    obj.insert("permissions_digest".into(), digest);
    obj.insert(
        "files".into(),
        json!({
            "extension.toml": { "url": "https://example.org/extension.toml", "sha256": "c".repeat(64), "size": 100 },
            "main.js": { "url": "https://example.org/main.js", "sha256": "d".repeat(64), "size": 200 }
        }),
    );
    let index = parse(&list(vec![e])).unwrap();
    assert!(matches!(&index.get("files-entry").unwrap().files, EntryFiles::Files(f) if f.len() == 2));
}

#[test]
fn a_wrong_entry_is_left_out() {
    let mut bad_url = entry("bad-url", "1.0.0");
    bad_url["package"]["url"] = json!("http://example.org/x");
    let mut bad_digest = entry("bad-digest", "1.0.0");
    bad_digest["permissionsDigest"] = json!("nope");
    let mut both = entry("both", "1.0.0");
    both["files"] = json!({});
    let mut ip_host = entry("ip-host", "1.0.0");
    ip_host["hosts"] = json!(["127.0.0.1"]);
    let mut odd_file = entry("odd-file", "1.0.0");
    odd_file.as_object_mut().unwrap().remove("package");
    odd_file["files"] = json!({ "extension.toml": { "url": "https://e.org/a", "sha256": "c".repeat(64), "size": 1 }, "run.sh": { "url": "https://e.org/b", "sha256": "c".repeat(64), "size": 1 } });
    let index = parse(&list(vec![
        entry("good", "1.0.0"),
        bad_url,
        bad_digest,
        both,
        ip_host,
        odd_file,
        entry("Bad Id", "1.0.0"),
        entry("good", "2.0.0"),
    ]))
    .unwrap();
    assert_eq!(index.entries.len(), 1);
    assert_eq!(index.entries[0].version.to_string(), "1.0.0", "the first is kept");
    assert_eq!(index.warnings.len(), 7, "{:?}", index.warnings);
}

#[test]
fn a_list_of_another_kind_is_refused() {
    assert!(parse(&json!({ "type": "metadata", "extensions": [] }).to_string()).is_err());
    assert!(parse(&json!({ "extensions": [] }).to_string()).is_err());
    assert!(parse(&json!({ "type": "extensions", "version": 2 }).to_string()).is_err());
    assert!(parse("not json").is_err());
}
