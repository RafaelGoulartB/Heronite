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
    assert_eq!(items.iter().find(|i| i.key == "library.read.paths").unwrap().level, RiskLevel::Medium);
    assert_eq!(items.iter().find(|i| i.key == "library.read.games").unwrap().level, RiskLevel::Low);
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
    assert!(items.iter().any(|i| i.key == "library.read.activity" && i.level == RiskLevel::Medium));
    // Its activity with the internet: as a whole, sensitive, and it says why.
    assert_eq!(risk_level(&a), RiskLevel::High);
    assert!(combined_note(&a).is_some());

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
    const BASE: [&str; 10] = ["settings", "storage", "data", "ui", "log", "ids", "text", "app", "notify", "assets"];
    let with = |extra: &[&str]| BASE.iter().chain(extra).map(|m| (*m).to_owned()).collect::<Vec<_>>();
    assert_eq!(granted_modules(&parse(CUSTOM_IMPORTER).unwrap()), with(&["files", "fs", "library", "games", "stats"]));
    assert_eq!(granted_modules(&parse(BACKLOGGD_STATUS).unwrap()), with(&["http", "library", "games", "stats", "auth", "secrets"]));
    assert_eq!(granted_modules(&parse(ANIKI_HELPER).unwrap()), with(&["http", "library", "games", "stats", "images", "layout"]));
    assert_eq!(granted_modules(&parse(APOLLO_SYNC).unwrap()), with(&["http", "library", "games", "stats", "secrets", "images"]));
}

#[test]
fn reading_the_computer_is_said_at_install_and_opens_only_its_module() {
    let base = "api = 1\nid = \"pc\"\nname = \"PC\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n";
    let m = parse(&format!("{base}[permissions.system]\nhardware = true\n")).unwrap();
    let items = summary(&m);
    let item = items.iter().find(|i| i.key == "system.hardware").expect("the installer lists it");
    assert_eq!((item.kind, item.level, item.optional), (ItemKind::Permission, RiskLevel::Medium, false));
    assert_eq!(item.title, "Reads what this computer is");
    assert!(item.detail.contains("processor, memory, graphics cards and operating system"), "{}", item.detail);
    assert_eq!(Area::of(&item.key), Area::Computer);
    assert!(granted_modules(&m).contains(&"system".to_owned()));
    assert!(crate::ops::allowed(&granted_modules(&m), "system.hardware"));
    // With the internet it stays worth knowing, not sensitive: it says nothing about the user.
    let online =
        parse(&format!("{base}[permissions.system]\nhardware = true\n[permissions.network]\nhosts = [\"store.steampowered.com\"]\n"))
            .unwrap();
    assert_eq!(risk_level(&online), RiskLevel::Medium);
    // Without it, the module stays closed.
    let none = parse(base).unwrap();
    assert!(!keys(&summary(&none)).contains(&"system.hardware"));
    assert!(!crate::ops::allowed(&granted_modules(&none), "system.hardware"));
    // A version that starts asking for it is held for the user's approval.
    let diff = PermissionDiff::between(&none, &m);
    assert_eq!(keys(&diff.added), ["system.hardware"]);
    assert!(diff.needs_approval());
    // It may be asked only when first used.
    let later =
        parse(&format!("{base}[permissions.system]\nhardware = true\n[permissions.optional]\nlist = [\"system.hardware\"]\n")).unwrap();
    assert!(summary(&later).iter().any(|i| i.key == "system.hardware" && i.optional));
}

#[test]
fn every_operation_the_broker_answers_is_importable_with_the_right_permissions() {
    // A manifest that asks for everything opens every module of the table.
    let all = ["library", "http", "files", "store", "launch", "auth", "secrets", "images", "layout", "system"];
    let mut granted: Vec<String> =
        ["settings", "storage", "data", "ui", "log", "ids", "text", "app", "notify", "assets"].iter().map(|m| (*m).to_owned()).collect();
    granted.extend(all.iter().map(|m| (*m).to_owned()));
    granted.extend(["fs", "games", "stats"].iter().map(|m| (*m).to_owned()));
    for op in crate::ops::OPS {
        assert!(crate::ops::allowed(&granted, op), "{op}");
    }
    // The real manifests only open what they ask for.
    let importer = granted_modules(&parse(CUSTOM_IMPORTER).unwrap());
    assert!(crate::ops::allowed(&importer, "games.get") && crate::ops::allowed(&importer, "fs.list"));
    assert!(!crate::ops::allowed(&importer, "http.get") && !crate::ops::allowed(&importer, "launch.start"));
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

/// What an update to `new` adds, as keys.
fn added(old: &str, from: &str, to: &str) -> (Vec<String>, bool) {
    let diff = PermissionDiff::between(&parse(old).unwrap(), &edit(old, from, to));
    (diff.added.iter().map(|i| i.key.clone()).collect(), diff.needs_approval())
}

#[test]
fn an_update_that_widens_a_permission_is_held() {
    // The background run more often.
    let (keys, needs) = added(ANIKI_HELPER, "every = \"1h\"", "every = \"30m\"");
    assert_eq!(keys, ["background.every:1800"]);
    assert!(needs);
    // Less often is fine.
    assert_eq!(added(ANIKI_HELPER, "every = \"1h\"", "every = \"2h\""), (Vec::new(), false));
    // Running while playing, cookies, a new library scope, images, layout and launch show as new items.
    assert_eq!(added(ANIKI_HELPER, "while_playing = false", "while_playing = true").0, ["background.while_playing"]);
    let (keys, needs) = added(BACKLOGGD_STATUS, "write = [\"status\"]", "write = [\"status\", \"notes\"]");
    assert_eq!((keys.as_slice(), needs), (["library.write.notes".to_owned()].as_slice(), true));
    assert_eq!(
        added(
            BACKLOGGD_STATUS,
            "[permissions.optional]",
            "[permissions.launch]\nobserve = true\nhook = true\nveto = true\n\n[permissions.optional]"
        )
        .0
        .len(),
        3
    );
    // Requests faster than before.
    let (keys, needs) = added(BACKLOGGD_STATUS, "rate = \"1/2s\"", "rate = \"2/s\"");
    assert_eq!(keys, ["network.rate:2/s"]);
    assert!(needs);
    assert_eq!(added(BACKLOGGD_STATUS, "rate = \"1/2s\"", "rate = \"1/5s\"").0.len(), 0);
    // A sign-in that goes somewhere else keeps its id and changes what it is.
    let (keys, needs) =
        added(BACKLOGGD_STATUS, "start = \"https://backloggd.com/users/sign_in\"", "start = \"https://www.backloggd.com/users/sign_in\"");
    assert_eq!(keys, ["auth.web_login.backloggd:changed"]);
    assert!(needs);
    // What was asked later is now asked at install.
    let (keys, needs) = added(BACKLOGGD_STATUS, "list = [\"auth.web_login.backloggd\"]", "list = []");
    assert_eq!(keys, ["optional.required:auth.web_login.backloggd"]);
    assert!(needs);
    // A pick for another kind of thing, and more memory.
    let pick = "api = 1\nid = \"pick-ext\"\nname = \"Pick\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[permissions.files]\npick = [{ id = \"x\", kind = \"folder\", access = \"read\", purpose = \"p\" }]\n";
    let (keys, _) = added(pick, "kind = \"folder\"", "kind = \"file\"");
    assert_eq!(keys, ["files.pick.x:kind"]);
    let with_memory = ANIKI_HELPER.replacen("main = \"main.js\"", "main = \"main.js\"\nmemory = \"64MB\"", 1);
    let (keys, needs) = added(&with_memory, "memory = \"64MB\"", "memory = \"96MB\"");
    assert_eq!(keys, ["memory:96"]);
    assert!(needs);
    // And nothing changed adds nothing.
    let same = PermissionDiff::between(&parse(CUSTOM_IMPORTER).unwrap(), &parse(CUSTOM_IMPORTER).unwrap());
    assert!(same.is_empty() && !same.needs_approval());
}

#[test]
fn a_new_local_origin_and_a_new_store_are_held() {
    let two = APOLLO_SYNC.replacen("origins_from = [\"apolloUrl\"]", "origins_from = [\"apolloUrl\", \"backupUrl\"]", 1)
        + "\n[[settings]]\nkey = \"backupUrl\"\nlabel = \"Backup address\"\ntype = \"local-origin\"\n";
    let diff = PermissionDiff::between(&parse(APOLLO_SYNC).unwrap(), &parse(&two).unwrap());
    assert_eq!(keys(&diff.added), ["network.local.origin.backupUrl"]);
    assert!(diff.needs_approval());
    // A store that is another store.
    let store = |id: &str| {
        format!("api = 1\nid = \"store-ext\"\nname = \"Store\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[permissions.library]\nstore = true\n[library]\nstore = \"{id}\"\nname = \"Shop\"\n")
    };
    let diff = PermissionDiff::between(&parse(&store("shop-one")).unwrap(), &parse(&store("shop-two")).unwrap());
    assert_eq!(keys(&diff.added), ["library.store:shop-two"]);
}

#[test]
fn optional_permissions_cover_one_host_and_are_listed_and_revoked() {
    let dir = tempfile::tempdir().unwrap();
    let store = GrantStore::open(dir.path());
    let m = parse(&BACKLOGGD_STATUS.replacen(
        "list = [\"auth.web_login.backloggd\"]",
        "list = [\"auth.web_login.backloggd\", \"network.hosts\", \"network.cookies\"]",
        1,
    ))
    .unwrap();
    assert!(m.permissions.covers_optional("network.hosts.backloggd.com") && m.permissions.covers_optional("network.cookies"));
    assert!(!m.permissions.covers_optional("library.read.games"));
    store.approve_optional(&m, "network.hosts.backloggd.com").unwrap();
    store.approve_optional(&m, "network.cookies").unwrap();
    let entries = store.entries();
    assert!(entries.iter().any(|e| e.id == "optional:network.hosts.backloggd.com"));
    assert!(store.revoke("optional:network.cookies").unwrap());
    assert!(!GrantStore::open(dir.path()).is_optional_approved("network.cookies"));
    assert!(GrantStore::open(dir.path()).is_optional_approved("network.hosts.backloggd.com"));
}

#[test]
fn ordinary_access_is_not_called_risky() {
    // A file picked to be read, an intro at boot: nothing to warn about.
    let m = parse(
        r#"api = 1
id = "intro"
name = "Intro"
version = "1.0.0"
author = "Someone"
main = "main.js"
[permissions.files]
pick = [
  { id = "a", kind = "file", access = "read", purpose = "Console video" },
  { id = "b", kind = "file", access = "read", purpose = "Desktop video" },
]
[[contributes.moments]]
on = "boot"
surface = "intro"
"#,
    )
    .unwrap();
    assert_eq!(risk_level(&m), RiskLevel::Low);
    assert!(combined_note(&m).is_none());
    // The two picks read the same: one line, both reasons.
    let merged = merged(&summary(&m));
    let files: Vec<&MergedItem> = merged.iter().filter(|i| i.area == Area::Files).collect();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].keys.len(), 2);
    assert_eq!(files[0].purposes, ["Console video", "Desktop video"]);
    assert_eq!(Area::of("network.hosts.x"), Area::Internet);
    assert_eq!(Area::of("contributes.moments"), Area::Interface);
}

const PICK_STORAGE: &str =
    r#"{ id = "storage", kind = "folder", access = "read-write", purpose = "Move the game's folder to its storage location" },"#;

fn with_exe_pick(grant: &str) -> Manifest {
    let exe = format!(r#"{{ id = "exe", kind = "file", access = "read-write",{grant} purpose = "The game's executable" }},"#);
    edit(CUSTOM_IMPORTER, PICK_STORAGE, &format!("{PICK_STORAGE}\n  {exe}"))
}

#[test]
fn a_parent_pick_is_shown_ranked_and_diffed_as_a_folder() {
    let parent = with_exe_pick(r#" grant = "parent","#);
    let own = with_exe_pick("");
    let item = summary(&parent).into_iter().find(|i| i.key == "files.pick.exe:parent:read-write").unwrap();
    assert_eq!(item.level, RiskLevel::High);
    assert!(item.title.contains("whole folder of a file you choose"), "{}", item.title);
    assert!(item.detail.contains("home folder"), "{}", item.detail);
    let item = summary(&own).into_iter().find(|i| i.key == "files.pick.exe:read-write").unwrap();
    assert_eq!(item.title, "Reads, changes and moves things in a file you choose");
    // The digest and an update see the change.
    assert_ne!(permissions_digest(&parent), permissions_digest(&own));
    let diff = PermissionDiff::between(&own, &parent);
    assert!(diff.needs_approval());
    assert!(keys(&diff.added).contains(&"files.pick.exe:parent:read-write"));
}

#[test]
fn a_parent_pick_grants_the_chosen_files_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (parent, own) = (with_exe_pick(r#" grant = "parent","#), with_exe_pick(""));
    let game = dir.path().join("Games/Hades");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::write(game.join("Hades.exe"), "MZ").unwrap();
    let store = GrantStore::open(&dir.path().join("data"));
    let granted = store.grant_pick(&parent, "exe", &game.join("Hades.exe"), None, None).unwrap();
    assert_eq!(granted.rel.as_deref(), Some("Hades.exe"));
    let grant = store.handle(&granted.handle).unwrap();
    assert_eq!((grant.kind, grant.path), (PickKind::Folder, std::fs::canonicalize(&game).unwrap()));
    // A folder, or a file that is not there, is not a file to take the folder of.
    assert!(store.grant_pick(&parent, "exe", &game, None, None).is_err());
    assert!(store.grant_pick(&parent, "exe", &game.join("gone.exe"), None, None).is_err());
    // The plain pick grants the file itself.
    let file = store.grant_pick(&own, "exe", &game.join("Hades.exe"), None, None).unwrap();
    assert_eq!((file.rel, store.handle(&file.handle).unwrap().kind), (None, PickKind::File));
    // A manifest that no longer grants the parent drops the folder grant.
    store.retain_allowed(&parent).unwrap();
    assert!(store.handle(&granted.handle).is_some() && store.handle(&file.handle).is_none());
    store.retain_allowed(&own).unwrap();
    assert!(store.handle(&granted.handle).is_none());
}

#[test]
fn a_parent_grant_refuses_a_drive_root_and_the_home_folder() {
    let root = if cfg!(windows) { Path::new("C:\\") } else { Path::new("/") };
    assert!(matches!(check_parent_folder_in(root, None, &[]), Err(ExtError::Permission(m)) if m.contains("top of a drive")));
    assert!(matches!(check_parent_folder(root), Err(ExtError::Permission(m)) if m.contains("top of a drive")));
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    assert!(matches!(check_parent_folder_in(&home, Some(&home), &[]), Err(ExtError::Permission(m)) if m.contains("home folder")));
    assert!(
        matches!(check_parent_folder_in(dir.path(), Some(&home), &[]), Err(ExtError::Permission(m)) if m.contains("holds your home folder"))
    );
    assert!(check_parent_folder_in(&home.join("Games"), Some(&home), &[]).is_ok());
    // Through the real thing: a file in the home folder.
    if let Some(home) = dirs::home_dir().and_then(|h| std::fs::canonicalize(h).ok()) {
        let probe = std::fs::read_dir(&home).ok().into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.is_file());
        if let Some(file) = probe {
            assert!(parent_grant_target(&file).unwrap_err().to_string().contains("home folder"));
        }
    }
}

#[test]
fn a_parent_grant_refuses_the_standard_folders_but_not_folders_in_them() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let downloads = home.join("Downloads");
    let data = home.join(".local/share");
    let library = [downloads.clone(), home.join("Desktop"), data.clone()];
    for folder in [&downloads, &home.join("Desktop"), &data] {
        let err = check_parent_folder_in(folder, Some(&home), &library).unwrap_err();
        assert!(matches!(err, ExtError::Permission(ref m) if m.contains("standard folders")), "{err}");
    }
    let err = check_parent_folder_in(&home.join(".local"), Some(&home), &library).unwrap_err();
    assert!(matches!(err, ExtError::Permission(ref m) if m.contains("holds one of your standard folders")), "{err}");
    for folder in [downloads.join("Hades"), downloads.join("Games/Hades"), home.join("Games"), data.join("Steam/common/X")] {
        assert!(check_parent_folder_in(&folder, Some(&home), &library).is_ok(), "{}", folder.display());
    }
    // Through the real thing, where this machine has the folders.
    let real = user_library_dirs();
    if let Some(dl) = dirs::download_dir().and_then(|d| std::fs::canonicalize(d).ok()) {
        assert!(real.contains(&dl));
        assert!(check_parent_folder(&dl).is_err(), "{}", dl.display());
        let game = dl.join("Hades");
        if !game.exists() {
            let home = dirs::home_dir().and_then(|h| std::fs::canonicalize(h).ok());
            assert!(check_parent_folder_in(&game, home.as_deref(), &real).is_ok(), "{}", game.display());
        }
    }
}

#[test]
fn a_parent_grant_refuses_a_mount_point() {
    assert!(is_mount_point(1, 2));
    assert!(!is_mount_point(7, 7));
    // A plain folder is not one.
    let dir = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(dir.path()).unwrap().join("Hades");
    std::fs::create_dir_all(&folder).unwrap();
    assert!(check_parent_folder(&folder).is_ok());
    // `/proc` is a filesystem of its own wherever it exists.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let proc_dir = Path::new("/proc");
        if let (Ok(p), Ok(r)) = (std::fs::symlink_metadata(proc_dir), std::fs::symlink_metadata("/")) {
            if p.dev() != r.dev() {
                let err = check_parent_folder(proc_dir).unwrap_err();
                assert!(matches!(err, ExtError::Permission(ref m) if m.contains("mount point")), "{err}");
            }
        }
    }
}

#[test]
fn moves_are_claimed_by_the_folders_they_touch() {
    let dir = tempfile::tempdir().unwrap();
    let store = GrantStore::open(&dir.path().join("data"));
    let (h1, h2) = (HandleId("h1".into()), HandleId("h2".into()));
    let p = |rel: &str| dir.path().join(rel);
    let refused = |r: Result<MoveClaim<'_>, ExtError>, what: &str| match r {
        Err(ExtError::Permission(m)) => assert!(m.contains(what), "{m}"),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("not refused: {what}"),
    };

    // A root move of Downloads/Hades to Games/Hades.
    let root = store.claim_move(&h1, &p("Downloads/Hades"), &p("Games/Hades"), true).unwrap();
    assert!(store.root_move_in_progress(&h1) && !store.root_move_in_progress(&h2));
    refused(store.claim_move(&h2, &p("Downloads/Hades"), &p("Games/Other"), true), "already being moved");
    refused(store.claim_move(&h2, &p("Downloads/Hades/Content"), &p("Games/Content"), false), "this folder is being moved");
    refused(store.claim_move(&h2, &p("Downloads"), &p("Games/All"), false), "this folder is being moved");
    refused(store.claim_move(&h2, &p("Other/Sub"), &p("Downloads/Hades/Sub"), false), "destination folder is being moved");
    refused(store.claim_move(&h2, &p("Other/Sub"), &p("Games/Hades/Sub"), false), "move into or out of the destination");
    // Unrelated folders move meanwhile.
    let side = store.claim_move(&h2, &p("Downloads/Celeste"), &p("Games/Celeste"), false).unwrap();
    assert_eq!(store.moves_in_progress(), 2);
    drop(root);
    assert!(!store.root_move_in_progress(&h1));

    // A move into Downloads/Hades blocks moving it whole.
    let into = store.claim_move(&h2, &p("Other/Sub"), &p("Downloads/Hades/Sub"), false).unwrap();
    refused(store.claim_move(&h1, &p("Downloads/Hades"), &p("Games/Hades"), true), "move into or out of this folder");
    refused(store.claim_move(&h1, &p("Other"), &p("Games/Other"), false), "move into or out of this folder");
    refused(store.claim_move(&h1, &p("Elsewhere/X"), &p("Downloads/Hades/Sub/X"), false), "move into or out of the destination");
    refused(store.claim_move(&h1, &p("Elsewhere/X"), &p("Downloads/Celeste"), false), "move into or out of the destination");
    drop((into, side));
    assert_eq!(store.moves_in_progress(), 0);
    drop(store.claim_move(&h1, &p("Downloads/Hades"), &p("Games/Hades"), true).unwrap());

    // A move that panics still ends its claim.
    let store = std::sync::Arc::new(store);
    let s2 = store.clone();
    let src = p("Downloads/Hades");
    let res = std::thread::spawn(move || {
        let _claim = s2.claim_move(&HandleId("h1".into()), &src, Path::new("/nowhere/Hades"), true).unwrap();
        panic!("a move that fails hard");
    })
    .join();
    assert!(res.is_err());
    assert_eq!(store.moves_in_progress(), 0);
}

#[cfg(unix)]
#[test]
fn a_parent_grant_refuses_a_symlink_file() {
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("secret");
    let game = dir.path().join("Games/X");
    std::fs::create_dir_all(&secret).unwrap();
    std::fs::create_dir_all(&game).unwrap();
    let target = secret.join("config");
    std::fs::write(&target, "private").unwrap();
    let link = game.join("run");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let err = parent_grant_target(&link).unwrap_err();
    assert!(matches!(err, ExtError::Permission(ref m) if m.contains("symbolic links")), "{err}");

    let store = GrantStore::open(&dir.path().join("data"));
    let parent = with_exe_pick(r#" grant = "parent","#);
    assert!(store.grant_pick(&parent, "exe", &link, None, None).is_err());
}
