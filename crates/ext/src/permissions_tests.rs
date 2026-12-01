use super::*;
use crate::fixtures::{ANIKI_HELPER, APOLLO_SYNC, BACKLOGGD_STATUS, CUSTOM_IMPORTER};
use crate::manifest::parse;

fn keys(items: &[PermissionItem]) -> Vec<&str> {
    items.iter().map(|i| i.key.as_str()).collect()
}

fn edit(base: &str, from: &str, to: &str) -> Manifest {
    assert!(base.contains(from), "fixture lacks {from}");
    parse(&base.replacen(from, to, 1)).unwrap()
}

#[test]
fn the_summary_groups_by_risk() {
    let m = parse(CUSTOM_IMPORTER).unwrap();
    let items = summary(&m);
    assert_eq!(risk_level(&m), RiskLevel::High);
    assert!(items.windows(2).all(|w| w[0].level >= w[1].level), "riskiest first");
    let pick = items.iter().find(|i| i.key == "files.pick.source:read+trash").unwrap();
    assert_eq!(pick.level, RiskLevel::High);
    assert!(pick.title.contains("trash"));
    assert_eq!(pick.purpose.as_deref(), Some("Scan downloads and send leftovers to the trash"));
    assert_eq!(items.iter().find(|i| i.key == "library.read.paths").unwrap().level, RiskLevel::High);
    assert_eq!(items.iter().find(|i| i.key == "library.read.games").unwrap().level, RiskLevel::Medium);
    assert!(items.iter().any(|i| i.key == "library.create.sideload" && i.level == RiskLevel::High));
    let menus = items.iter().find(|i| i.key == "contributes.menus").unwrap();
    assert_eq!((menus.kind, menus.level), (ItemKind::Contribution, RiskLevel::Low));

    let b = parse(BACKLOGGD_STATUS).unwrap();
    let items = summary(&b);
    let login = items.iter().find(|i| i.key == "auth.web_login.backloggd").unwrap();
    assert!(login.optional && login.level == RiskLevel::High);
    assert!(items.iter().any(|i| i.key == "network.hosts.backloggd.com" && i.level == RiskLevel::Medium && i.detail.contains("1/2s")));

    let a = parse(ANIKI_HELPER).unwrap();
    let items = summary(&a);
    assert!(keys(&items).contains(&"memory"));
    assert!(keys(&items).contains(&"settings.url.rssUrl"));
    assert!(keys(&items).contains(&"network.hosts.*.steamstatic.com"));
    assert!(items.iter().any(|i| i.key == "library.read.activity" && i.level == RiskLevel::High));

    let apollo = parse(APOLLO_SYNC).unwrap();
    let local = summary(&apollo).into_iter().find(|i| i.key.starts_with("network.local")).unwrap();
    assert_eq!(local.key, "network.local:pin-first-use");
    assert!(local.detail.contains("Apollo address") && local.detail.contains("pinned"));
}

#[test]
fn the_digest_is_of_the_permissions_as_written() {
    let m = parse(BACKLOGGD_STATUS).unwrap();
    let digest = permissions_digest(&m);
    assert!(heronite_package::id::is_sha256(&digest));
    // The same permissions written in another order, and a change outside
    // [permissions]: the same digest.
    let reordered = edit(
        BACKLOGGD_STATUS,
        "hosts = [\"backloggd.com\", \"www.backloggd.com\"]\ncookies = true",
        "cookies = true\nhosts = [\"backloggd.com\", \"www.backloggd.com\"]",
    );
    assert_eq!(permissions_digest(&reordered), digest);
    let renamed = edit(BACKLOGGD_STATUS, "name = \"Backloggd Status\"", "name = \"Backloggd\"");
    assert_eq!(permissions_digest(&renamed), digest);
    let more = edit(BACKLOGGD_STATUS, "write = [\"status\"]", "write = [\"status\", \"rating\"]");
    assert_ne!(permissions_digest(&more), digest);
    // `{}` for a manifest that asks for nothing: the rule every list uses.
    let none = parse("api = 1\nid = \"none\"\nname = \"N\"\nversion = \"1.0.0\"\nauthor = \"A\"\nmain = \"m.js\"").unwrap();
    assert_eq!(permissions_digest(&none), heronite_package::revocation::permissions_digest(&serde_json::json!({})).unwrap());
}

#[test]
fn an_update_that_keeps_or_drops_permissions_goes_on_by_itself() {
    let old = parse(BACKLOGGD_STATUS).unwrap();
    let same = edit(BACKLOGGD_STATUS, "version = \"1.0.0\"", "version = \"1.1.0\"");
    let diff = PermissionDiff::between(&old, &same);
    assert!(diff.is_empty() && !diff.needs_approval());

    let fewer = edit(BACKLOGGD_STATUS, "hosts = [\"backloggd.com\", \"www.backloggd.com\"]", "hosts = [\"backloggd.com\"]");
    let diff = PermissionDiff::between(&old, &fewer);
    assert_eq!(keys(&diff.removed), ["network.hosts.www.backloggd.com"]);
    assert!(diff.added.is_empty() && !diff.needs_approval());

    // More of the interface only: not held either.
    let more_ui = edit(BACKLOGGD_STATUS, "[contributes]", "[contributes]\ncommands = [{ id = \"pull\", label = \"Pull\" }]");
    let diff = PermissionDiff::between(&old, &more_ui);
    assert_eq!(keys(&diff.added), ["contributes.commands"]);
    assert!(!diff.needs_approval());
}

#[test]
fn an_update_asking_for_more_is_held() {
    let old = parse(BACKLOGGD_STATUS).unwrap();
    let host = edit(
        BACKLOGGD_STATUS,
        "hosts = [\"backloggd.com\", \"www.backloggd.com\"]",
        "hosts = [\"backloggd.com\", \"www.backloggd.com\", \"tracker.example.org\"]",
    );
    let diff = PermissionDiff::between(&old, &host);
    assert_eq!(keys(&diff.added), ["network.hosts.tracker.example.org"]);
    assert!(diff.needs_approval());

    let scope = edit(BACKLOGGD_STATUS, "read = [\"games\"]", "read = [\"games\", \"notes\"]");
    assert!(PermissionDiff::between(&old, &scope).needs_approval());

    let author = edit(BACKLOGGD_STATUS, "author = \"reubensinha\"", "author = \"someone-else\"");
    let diff = PermissionDiff::between(&old, &author);
    assert!(diff.author_changed && diff.added.is_empty() && diff.needs_approval());

    // More access to the same pick is a new permission.
    let importer = parse(CUSTOM_IMPORTER).unwrap();
    let text = CUSTOM_IMPORTER
        .replacen(
            "{ id = \"source\", kind = \"folder\", access = \"read+trash\"",
            "{ id = \"source\", kind = \"folder\", access = \"read-write\"",
            1,
        )
        .replacen("access = \"read+trash\"\nvalidate", "access = \"read-write\"\nvalidate", 1);
    let wider = parse(&text).unwrap();
    let diff = PermissionDiff::between(&importer, &wider);
    assert_eq!(keys(&diff.added), ["files.pick.source:read-write"]);
    assert_eq!(keys(&diff.removed), ["files.pick.source:read+trash"]);
    assert!(diff.needs_approval());
}

#[test]
fn a_reinstall_after_a_kept_removal_compares_author_and_hosts() {
    let m = parse(BACKLOGGD_STATUS).unwrap();
    let hosts = vec!["backloggd.com".to_owned(), "www.backloggd.com".to_owned()];
    assert!(!PermissionDiff::from_kept("reubensinha", &hosts, &m).needs_approval());
    let diff = PermissionDiff::from_kept("reubensinha", &hosts[..1], &m);
    assert_eq!(keys(&diff.added), ["network.hosts.www.backloggd.com"]);
    assert!(PermissionDiff::from_kept("mallory", &hosts, &m).needs_approval());
}

#[test]
fn modules_follow_the_permissions() {
    assert_eq!(granted_modules(&parse(CUSTOM_IMPORTER).unwrap()), ["settings", "storage", "data", "ui", "log", "files", "library"]);
    assert_eq!(
        granted_modules(&parse(BACKLOGGD_STATUS).unwrap()),
        ["settings", "storage", "data", "ui", "log", "http", "library", "auth", "secrets"]
    );
    assert_eq!(
        granted_modules(&parse(ANIKI_HELPER).unwrap()),
        ["settings", "storage", "data", "ui", "log", "http", "library", "images", "layout"]
    );
    assert_eq!(
        granted_modules(&parse(APOLLO_SYNC).unwrap()),
        ["settings", "storage", "data", "ui", "log", "http", "library", "secrets", "images"]
    );
}

#[test]
fn grants_persist_and_are_revoked() {
    let dir = tempfile::tempdir().unwrap();
    let m = parse(CUSTOM_IMPORTER).unwrap();
    let downloads = dir.path().join("Downloads");
    let store = GrantStore::open(dir.path());
    let id = store.grant_handle(&m, "source", &downloads, None, Some("source")).unwrap();
    assert_eq!(store.grant_handle(&m, "source", &downloads, None, Some("source")).unwrap(), id, "the same pick of the same folder");
    let games = store.grant_handle(&m, "storage", &dir.path().join("Games"), Some(FileAccess::Read), None).unwrap();
    assert_ne!(id, games);
    // More than the pick allows, a pick it does not declare, a relative path.
    assert!(matches!(store.grant_handle(&m, "source", &downloads, Some(FileAccess::ReadWrite), None), Err(ExtError::Permission(_))));
    assert!(matches!(store.grant_handle(&m, "home", &downloads, None, None), Err(ExtError::Permission(_))));
    assert!(store.grant_handle(&m, "source", Path::new("relative"), None, None).is_err());

    // Read back from the file.
    let again = GrantStore::open(dir.path());
    let grant = again.handle(&id).unwrap();
    assert_eq!((grant.path.as_path(), grant.access, grant.kind), (downloads.as_path(), FileAccess::ReadTrash, PickKind::Folder));
    assert_eq!(grant.setting.as_deref(), Some("source"));
    assert_eq!(again.entries().len(), 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.path().join(GRANTS_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    }

    assert!(again.revoke(&format!("handle:{id}")).unwrap());
    assert!(!again.revoke(&format!("handle:{id}")).unwrap(), "only once");
    assert!(!again.revoke("nonsense").unwrap());
    let third = GrantStore::open(dir.path());
    assert!(third.handle(&id).is_none());
    assert!(third.handle(&games).is_some());
    third.revoke_all().unwrap();
    assert_eq!(GrantStore::open(dir.path()).snapshot(), Grants::default());
}

#[test]
fn local_origins_pin_their_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let store = GrantStore::open(dir.path());
    let origin = store.grant_local_origin("https://192.168.1.5:47990/api/apps?x=1", "apolloUrl").unwrap();
    assert_eq!(origin, "https://192.168.1.5:47990");
    let a = "ab".repeat(32);
    let b = "cd".repeat(32);
    assert_eq!(store.pin_certificate(&origin, &a).unwrap(), PinOutcome::Pinned);
    assert_eq!(store.pin_certificate("https://192.168.1.5:47990/other", &a.to_uppercase()).unwrap(), PinOutcome::Same);
    assert_eq!(store.pin_certificate(&origin, &b).unwrap(), PinOutcome::Changed { pinned: a.clone() });
    assert_eq!(GrantStore::open(dir.path()).local_origin(&origin).unwrap().tls_sha256, Some(a), "a changed one is not taken");
    store.approve_certificate(&origin, &b).unwrap();
    assert_eq!(GrantStore::open(dir.path()).local_origin(&origin).unwrap().tls_sha256, Some(b));
    assert!(store.pin_certificate("https://10.0.0.9", &"ab".repeat(32)).is_err(), "not approved");
    assert!(store.pin_certificate(&origin, "not-a-hash").is_err());
    assert!(store.grant_local_origin("ftp://192.168.1.5", "x").is_err());
    assert!(store.revoke(&format!("origin:{origin}")).unwrap());
    assert!(GrantStore::open(dir.path()).local_origin(&origin).is_none());
}

#[test]
fn optional_permissions_and_hosts_are_approved_one_by_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = GrantStore::open(dir.path());
    let b = parse(BACKLOGGD_STATUS).unwrap();
    assert!(!store.is_optional_approved("auth.web_login.backloggd"));
    store.approve_optional(&b, "auth.web_login.backloggd").unwrap();
    assert!(matches!(store.approve_optional(&b, "library.read.games"), Err(ExtError::Permission(_))), "not optional");
    assert!(GrantStore::open(dir.path()).is_optional_approved("auth.web_login.backloggd"));

    let host = store.grant_host("https://News.Example.org/feed.xml", "rssUrl").unwrap();
    assert_eq!(host, "news.example.org");
    assert!(store.is_host_granted("news.example.org"));
    assert!(store.grant_host("http://news.example.org/", "rssUrl").is_err(), "https only");
    assert!(store.grant_host("https://127.0.0.1/", "rssUrl").is_err(), "a named host");

    // A new version drops what it no longer allows.
    let a = parse(ANIKI_HELPER).unwrap();
    store.retain_allowed(&a).unwrap();
    let left = GrantStore::open(dir.path()).snapshot();
    assert!(left.optional.is_empty(), "aniki-helper has no optional permission");
    assert!(left.hosts.contains_key("news.example.org"), "rssUrl still grants its host");
}

#[test]
fn a_broken_grants_file_grants_nothing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(GRANTS_FILE), "{ not json").unwrap();
    assert_eq!(GrantStore::open(dir.path()).snapshot(), Grants::default());
}
