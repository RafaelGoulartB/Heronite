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
