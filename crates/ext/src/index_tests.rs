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
fn releases_check_the_system_contract_and_revocations_before_selecting() {
    let mut primary = entry("acme-rss", "1.0.0");
    primary["os"] = json!([]);
    let mut available = entry("acme-rss", "1.1.0");
    available["os"] = json!([]);
    available["permissionsDigest"] = json!("c".repeat(64));
    let mut withdrawn = available.clone();
    withdrawn["version"] = json!("2.0.0");
    let mut elsewhere = entry("acme-rss", "3.0.0");
    elsewhere["os"] = if Os::current() == Some(Os::Linux) { json!(["windows"]) } else { json!(["linux"]) };
    let mut catalog: serde_json::Value = serde_json::from_str(&list(vec![primary])).unwrap();
    catalog["revoked"][0]["versions"] = json!(["2.0.0"]);
    catalog["releases"] = json!([withdrawn, {"api":99}, {"id":"bad"}, elsewhere, available]);
    let index = parse(&catalog.to_string()).unwrap();
    assert_eq!(index.warnings.len(), 1);
    assert_eq!(index.entries, [super::entry(&available).unwrap()]);
    assert!(index.revocation("acme-rss", "2.0.0").is_some());
}
