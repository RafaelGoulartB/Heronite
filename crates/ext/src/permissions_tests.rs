use super::*;
use crate::fixtures::{ANIKI_HELPER, BACKLOGGD_STATUS, CUSTOM_IMPORTER};
use crate::manifest::parse;

fn edit(base: &str, from: &str, to: &str) -> Manifest {
    assert!(base.contains(from), "fixture lacks {from}");
    parse(&base.replacen(from, to, 1)).unwrap()
}

#[test]
fn every_operation_the_broker_answers_is_importable_with_the_right_permissions() {
    let all = ["library", "http", "files", "store", "launch", "auth", "secrets", "images", "layout", "system", "downloads", "ext"];
    let mut granted: Vec<String> =
        ["settings", "storage", "data", "ui", "log", "ids", "text", "app", "notify", "assets"].iter().map(|m| (*m).to_owned()).collect();
    granted.extend(all.iter().map(|m| (*m).to_owned()));
    granted.extend(["fs", "games", "stats", "emulators"].iter().map(|m| (*m).to_owned()));
    for op in crate::ops::OPS {
        assert!(crate::ops::allowed(&granted, op), "{op}");
    }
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
    assert!(matches!(store.grant_handle(&m, "source", &downloads, Some(FileAccess::ReadWrite), None), Err(ExtError::Permission(_))));
    assert!(matches!(store.grant_handle(&m, "home", &downloads, None, None), Err(ExtError::Permission(_))));
    assert!(store.grant_handle(&m, "source", Path::new("relative"), None, None).is_err());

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
fn a_broken_grants_file_grants_nothing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(GRANTS_FILE), "{ not json").unwrap();
    assert_eq!(GrantStore::open(dir.path()).snapshot(), Grants::default());
}

fn added(old: &str, from: &str, to: &str) -> (Vec<String>, bool) {
    let diff = PermissionDiff::between(&parse(old).unwrap(), &edit(old, from, to));
    (diff.added.iter().map(|i| i.key.clone()).collect(), diff.needs_approval())
}

#[test]
fn an_update_that_widens_a_permission_is_held() {
    let (keys, needs) = added(ANIKI_HELPER, "every = \"1h\"", "every = \"30m\"");
    assert_eq!(keys, ["background.every:1800"]);
    assert!(needs);
    assert_eq!(added(ANIKI_HELPER, "every = \"1h\"", "every = \"2h\""), (Vec::new(), false));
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
    let (keys, needs) = added(BACKLOGGD_STATUS, "rate = \"1/2s\"", "rate = \"2/s\"");
    assert_eq!(keys, ["network.rate:2/s"]);
    assert!(needs);
    assert_eq!(added(BACKLOGGD_STATUS, "rate = \"1/2s\"", "rate = \"1/5s\"").0.len(), 0);
    let (keys, needs) =
        added(BACKLOGGD_STATUS, "start = \"https://backloggd.com/users/sign_in\"", "start = \"https://www.backloggd.com/users/sign_in\"");
    assert_eq!(keys, ["auth.web_login.backloggd:changed"]);
    assert!(needs);
    let (keys, needs) = added(BACKLOGGD_STATUS, "list = [\"auth.web_login.backloggd\"]", "list = []");
    assert_eq!(keys, ["optional.required:auth.web_login.backloggd"]);
    assert!(needs);
    let pick = "api = 1\nid = \"pick-ext\"\nname = \"Pick\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[permissions.files]\npick = [{ id = \"x\", kind = \"folder\", access = \"read\", purpose = \"p\" }]\n";
    let (keys, _) = added(pick, "kind = \"folder\"", "kind = \"file\"");
    assert_eq!(keys, ["files.pick.x:kind"]);
    let with_memory = ANIKI_HELPER.replacen("main = \"main.js\"", "main = \"main.js\"\nmemory = \"64MB\"", 1);
    let (keys, needs) = added(&with_memory, "memory = \"64MB\"", "memory = \"96MB\"");
    assert_eq!(keys, ["memory:96"]);
    assert!(needs);
    let same = PermissionDiff::between(&parse(CUSTOM_IMPORTER).unwrap(), &parse(CUSTOM_IMPORTER).unwrap());
    assert!(same.is_empty() && !same.needs_approval());
}

const PICK_STORAGE: &str =
    r#"{ id = "storage", kind = "folder", access = "read-write", purpose = "Move the game's folder to its storage location" },"#;

fn with_exe_pick(grant: &str) -> Manifest {
    let exe = format!(r#"{{ id = "exe", kind = "file", access = "read-write",{grant} purpose = "The game's executable" }},"#);
    edit(CUSTOM_IMPORTER, PICK_STORAGE, &format!("{PICK_STORAGE}\n  {exe}"))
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
    if let Some(home) = dirs::home_dir().and_then(|h| std::fs::canonicalize(h).ok()) {
        let probe = std::fs::read_dir(&home).ok().into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.is_file());
        if let Some(file) = probe {
            assert!(parent_grant_target(&file).unwrap_err().to_string().contains("home folder"));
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

    let root = store.claim_move(&h1, &p("Downloads/Hades"), &p("Games/Hades"), true).unwrap();
    assert!(store.root_move_in_progress(&h1) && !store.root_move_in_progress(&h2));
    refused(store.claim_move(&h2, &p("Downloads/Hades"), &p("Games/Other"), true), "already being moved");
    refused(store.claim_move(&h2, &p("Downloads/Hades/Content"), &p("Games/Content"), false), "this folder is being moved");
    refused(store.claim_move(&h2, &p("Downloads"), &p("Games/All"), false), "this folder is being moved");
    refused(store.claim_move(&h2, &p("Other/Sub"), &p("Downloads/Hades/Sub"), false), "destination folder is being moved");
    refused(store.claim_move(&h2, &p("Other/Sub"), &p("Games/Hades/Sub"), false), "move into or out of the destination");
    let side = store.claim_move(&h2, &p("Downloads/Celeste"), &p("Games/Celeste"), false).unwrap();
    assert_eq!(store.moves_in_progress(), 2);
    drop(root);
    assert!(!store.root_move_in_progress(&h1));

    let into = store.claim_move(&h2, &p("Other/Sub"), &p("Downloads/Hades/Sub"), false).unwrap();
    refused(store.claim_move(&h1, &p("Downloads/Hades"), &p("Games/Hades"), true), "move into or out of this folder");
    refused(store.claim_move(&h1, &p("Other"), &p("Games/Other"), false), "move into or out of this folder");
    refused(store.claim_move(&h1, &p("Elsewhere/X"), &p("Downloads/Hades/Sub/X"), false), "move into or out of the destination");
    refused(store.claim_move(&h1, &p("Elsewhere/X"), &p("Downloads/Celeste"), false), "move into or out of the destination");
    drop((into, side));
    assert_eq!(store.moves_in_progress(), 0);
    drop(store.claim_move(&h1, &p("Downloads/Hades"), &p("Games/Hades"), true).unwrap());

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
    assert!(store.grant_pick(&parent, "exe", &game, None, None).is_err());
    assert!(store.grant_pick(&parent, "exe", &game.join("gone.exe"), None, None).is_err());
    let file = store.grant_pick(&own, "exe", &game.join("Hades.exe"), None, None).unwrap();
    assert_eq!((file.rel, store.handle(&file.handle).unwrap().kind), (None, PickKind::File));
    store.retain_allowed(&parent).unwrap();
    assert!(store.handle(&granted.handle).is_some() && store.handle(&file.handle).is_none());
    store.retain_allowed(&own).unwrap();
    assert!(store.handle(&granted.handle).is_none());
}

#[test]
fn each_new_library_workflow_requires_approval_even_for_an_existing_command() {
    let base = "api = 1\nid = \"importer\"\nname = \"Import\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
        [[contributes.commands]]\nid = \"choose\"\nlabel = \"Choose files\"\n";
    let plain = parse(base).unwrap();
    let add = parse(&format!("{base}replaces = \"library.add\"\n")).unwrap();
    let scan = parse(&format!("{base}replaces = \"library.scanFolder\"\n")).unwrap();
    for (before, after, permission) in [(&plain, &add, "ui.action.library.add"), (&add, &scan, "ui.action.library.scanFolder")] {
        let diff = PermissionDiff::between(before, after);
        assert!(diff.needs_approval());
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].key, permission);
        assert!(!PermissionDiff::between(after, &plain).needs_approval());
    }
}

#[test]
fn replacement_panels_require_fresh_consent_for_each_panel_and_view() {
    let text = "api = 1\nid = \"info\"\nname = \"Info\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
        [[contributes.widgets]]\nid = \"content\"\nsurface = \"details\"\ntargets = [\"focus\"]\n";
    let ordinary = parse(text).unwrap();
    let replacing = format!("{text}replaces = \"game.overview\"\n");
    let overview = parse(&replacing).unwrap();
    let both = edit(&replacing, "\"focus\"", "\"focus\", \"drawer\"");
    let details = edit(&replacing, "game.overview", "game.details");
    for (before, after, key) in [
        (&ordinary, &overview, "ui.panel.focus.game.overview"),
        (&overview, &both, "ui.panel.drawer.game.overview"),
        (&overview, &details, "ui.panel.focus.game.details"),
    ] {
        let diff = PermissionDiff::between(before, after);
        assert!(diff.needs_approval());
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].key, key);
    }
    assert!(!PermissionDiff::between(&both, &overview).needs_approval());
    assert!(!PermissionDiff::between(&overview, &ordinary).needs_approval());
}

#[test]
fn an_existing_grid_permission_does_not_cover_the_desktop() {
    let grid = "api = 1\nid = \"tools\"\nname = \"Tools\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[permissions.ui]\nlayout = true\n";
    let old = parse(grid).unwrap();
    let new = parse(&format!("{grid}desktop = true\n")).unwrap();
    let diff = PermissionDiff::between(&old, &new);
    assert!(diff.needs_approval());
    assert_eq!(diff.added.len(), 1);
    assert_eq!(diff.added[0].key, "ui.desktop");
    assert!(!PermissionDiff::between(&new, &old).needs_approval());
}

#[test]
fn a_new_desktop_bar_waits_for_approval_even_if_the_extension_had_a_widget() {
    let manifest = |targets: &str| {
        parse(&format!(
            "api = 1\nid = \"tools\"\nname = \"Tools\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
             [[contributes.widgets]]\nid = \"tools\"\nsurface = \"tools\"\ntargets = [{targets}]\n"
        ))
        .unwrap()
    };
    let shell = manifest("\"shell\"");
    let toolbar = manifest("\"toolbar\"");
    let both = manifest("\"toolbar\", \"footer\"");
    let contribution = summary(&both).into_iter().find(|i| i.key == "contributes.widgets").unwrap();
    assert_eq!(contribution.title, "Shows 1 widget in the desktop toolbar and in the desktop footer");
    for (old, new, expected) in [(&shell, &toolbar, "ui.widgets.toolbar"), (&toolbar, &both, "ui.widgets.footer")] {
        let diff = PermissionDiff::between(old, new);
        assert!(diff.needs_approval());
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].key, expected);
        assert_eq!(diff.added[0].level, RiskLevel::Low);
        assert!(!PermissionDiff::between(new, old).needs_approval());
    }
    assert!(PermissionDiff::between(&both, &manifest("\"footer\", \"toolbar\"")).is_empty());
}

#[test]
fn hidden_parts_are_one_low_line_and_a_new_one_waits_for_the_user() {
    let base = "api = 1\nid = \"viewer\"\nname = \"Viewer\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\n[[contributes.hide]]\ntarget = \"action.play\"\n";
    let both = format!("{base}\n[[contributes.hide]]\ntarget = \"nav.downloads\"\nwhen = \"data.viewer\"\n");
    let m = parse(&both).unwrap();
    let items = summary(&m);
    let hides: Vec<&PermissionItem> = items.iter().filter(|i| i.key.starts_with("ui.hide.")).collect();
    assert_eq!(hides.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), ["ui.hide.action.play", "ui.hide.nav.downloads"]);
    assert!(hides.iter().all(|i| i.kind == ItemKind::Permission && i.level == RiskLevel::Low));
    assert_eq!(hides[0].title, "Hides parts of Heronite: Play, the Downloads page");
    let lines = merged(&items);
    let line = lines.iter().find(|l| l.item.key.starts_with("ui.hide.")).unwrap();
    assert_eq!((line.keys.len(), line.area), (2, Area::Interface));
    assert_eq!(risk_level(&m), RiskLevel::Low, "no Sensitive access mark");

    let diff = PermissionDiff::between(&parse(base).unwrap(), &m);
    assert_eq!(diff.added.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), ["ui.hide.nav.downloads"]);
    assert!(diff.needs_approval());
    let back = PermissionDiff::between(&m, &parse(base).unwrap());
    assert!(!back.needs_approval(), "showing a part again needs no approval");
}

#[test]
fn replaced_pages_are_one_low_line_and_a_new_one_waits_for_the_user() {
    let base = "api = 1\nid = \"pages\"\nname = \"Pages\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\n[[contributes.nav_pages]]\nid = \"stats\"\nlabel = \"Stats\"\nsurface = \"stats\"\nreplaces = \"stats\"\n";
    let both =
        format!("{base}\n[[contributes.nav_pages]]\nid = \"queue\"\nlabel = \"Queue\"\nsurface = \"queue\"\nreplaces = \"downloads\"\n");
    let m = parse(&both).unwrap();
    let items = summary(&m);
    let replaced: Vec<&PermissionItem> = items.iter().filter(|i| i.key.starts_with("ui.replace.")).collect();
    assert_eq!(replaced.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), ["ui.replace.stats", "ui.replace.downloads"]);
    assert!(replaced.iter().all(|i| i.kind == ItemKind::Permission && i.level == RiskLevel::Low));
    assert_eq!(replaced[0].title, "Replaces pages of Heronite: Downloads, Statistics");
    let lines = merged(&items);
    let line = lines.iter().find(|l| l.item.key.starts_with("ui.replace.")).unwrap();
    assert_eq!((line.keys.len(), line.area), (2, Area::Interface));
    assert_eq!(risk_level(&m), RiskLevel::Low, "no Sensitive access mark");

    let diff = PermissionDiff::between(&parse(base).unwrap(), &m);
    assert_eq!(diff.added.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), ["ui.replace.downloads"]);
    assert!(diff.needs_approval());
    let back = PermissionDiff::between(&m, &parse(base).unwrap());
    assert!(!back.needs_approval(), "giving a page back needs no approval");
    let plain = base.replace("replaces = \"stats\"\n", "");
    assert!(
        PermissionDiff::between(&parse(&plain).unwrap(), &parse(base).unwrap()).needs_approval(),
        "an ordinary page that starts replacing one"
    );
}

#[test]
fn nav_tabs_are_a_contribution_that_needs_no_approval() {
    let base = "api = 1\nid = \"top-bar\"\nname = \"Top bar\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n";
    let tabs = format!(
        "{base}\n[[contributes.nav_tabs]]\nid = \"d\"\nroute = \"downloads\"\n[[contributes.nav_tabs]]\nid = \"s\"\nroute = \"stats\"\n"
    );
    let m = parse(&tabs).unwrap();
    let items = summary(&m);
    let tab = items.iter().find(|i| i.key == "contributes.nav_tabs").unwrap();
    assert_eq!((tab.kind, tab.level, tab.title.as_str()), (ItemKind::Contribution, RiskLevel::Low, "Adds 2 tabs to the header"));
    assert_eq!(risk_level(&m), RiskLevel::Low);
    assert!(!PermissionDiff::between(&parse(base).unwrap(), &m).needs_approval(), "a tab opens a page that is there already");
}

#[test]
fn keybindings_are_a_contribution_that_needs_no_approval() {
    let base = "api = 1\nid = \"keys\"\nname = \"Keys\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n[[contributes.commands]]\nid = \"export\"\nlabel = \"Export\"\n";
    let keys = format!(
        "{base}\n[[contributes.keybindings]]\ncommand = \"export\"\nkey = \"ctrl+shift+e\"\n[[contributes.keybindings]]\ncommand = \"export\"\nkey = \"alt+e\"\n"
    );
    let m = parse(&keys).unwrap();
    let items = summary(&m);
    let item = items.iter().find(|i| i.key == "contributes.keybindings").unwrap();
    assert_eq!((item.kind, item.level, item.title.as_str()), (ItemKind::Contribution, RiskLevel::Low, "Adds 2 keyboard shortcuts"));
    assert_eq!(risk_level(&m), RiskLevel::Low);
    assert!(!PermissionDiff::between(&parse(base).unwrap(), &m).needs_approval(), "a shortcut runs a command the palette has already");
}

#[test]
fn searches_are_a_contribution_that_needs_no_approval() {
    let base = "api = 1\nid = \"wiki\"\nname = \"Wiki\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n";
    let one = format!("{base}\n[[contributes.search]]\nid = \"wiki\"\nlabel = \"Search the wiki\"\nkeyword = \"wiki\"\n");
    let m = parse(&one).unwrap();
    let items = summary(&m);
    let item = items.iter().find(|i| i.key == "contributes.search").unwrap();
    assert_eq!(
        (item.kind, item.level, item.title.as_str()),
        (ItemKind::Contribution, RiskLevel::Low, "Adds 1 search to the command palette")
    );
    assert_eq!(risk_level(&m), RiskLevel::Low);
    assert!(!PermissionDiff::between(&parse(base).unwrap(), &m).needs_approval(), "a search is given only what is typed after its keyword");
    let two = format!("{one}\n[[contributes.search]]\nid = \"notes\"\nlabel = \"Notes\"\nkeyword = \"notes\"\n");
    let items = summary(&parse(&two).unwrap());
    assert_eq!(items.iter().find(|i| i.key == "contributes.search").unwrap().title, "Adds 2 searches to the command palette");
}

#[test]
fn collections_filters_and_sorts_are_contributions_that_need_no_approval() {
    let base = "api = 1\nid = \"views\"\nname = \"Views\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
                [[data]]\nkey = \"coop\"\nscope = \"game\"\ntype = \"bool\"\n[[data]]\nkey = \"hours\"\nscope = \"game\"\ntype = \"number\"\n";
    let views = format!(
        "{base}\n[[contributes.collections]]\nid = \"plan\"\nlabel = \"Plan\"\nfrom = \"plan\"\n\
         [[contributes.collections]]\nid = \"sale\"\nlabel = \"On sale\"\nfrom = \"sale\"\n\
         [[contributes.filters]]\nid = \"coop\"\nlabel = \"Co-op\"\nfrom = \"coop\"\n\
         [[contributes.sorts]]\nid = \"hours\"\nlabel = \"Hours to beat\"\nfrom = \"hours\"\n"
    );
    let m = parse(&views).unwrap();
    let items = summary(&m);
    let line = |key: &str| {
        let item = items.iter().find(|i| i.key == key).unwrap();
        assert_eq!((item.kind, item.level), (ItemKind::Contribution, RiskLevel::Low), "{key}");
        item.title.clone()
    };
    assert_eq!(line("contributes.collections"), "Adds 2 collections to the library's filters");
    assert_eq!(line("contributes.filters"), "Adds 1 filter to the library's filters");
    assert_eq!(line("contributes.sorts"), "Adds 1 sort order to the library's sort menu");
    assert_eq!(risk_level(&m), RiskLevel::Low);
    assert!(!PermissionDiff::between(&parse(base).unwrap(), &m).needs_approval(), "they read only what the extension publishes already");
}

const ORGANISER: &str = "api = 1\nid = \"organiser\"\nname = \"Organiser\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
                         [permissions.library]\nread = [\"games\"]\nwrite = [\"categories\", \"status\"]\n";

fn line_of(m: &Manifest, key: &str) -> PermissionItem {
    summary(m).into_iter().find(|i| i.key == key).unwrap_or_else(|| panic!("no line {key}"))
}

#[test]
fn hiding_games_is_sensitive_access_and_waits_for_the_user() {
    let m =
        edit(ORGANISER, "read = [\"games\"]\nwrite = [\"categories\", \"status\"]", "read = [\"games\", \"hidden\"]\nwrite = [\"hidden\"]");
    let hidden = line_of(&m, "library.write.hidden");
    assert_eq!((hidden.title.as_str(), hidden.level), ("Hides games and shows hidden ones again", RiskLevel::High));
    assert!(hidden.detail.contains("locked behind a PIN"), "{}", hidden.detail);
    assert_eq!(risk_level(&m), RiskLevel::High, "the installer marks it Sensitive access");
    let with_hidden = "read = [\"games\", \"hidden\"]\nwrite = [\"categories\", \"status\", \"hidden\"]";
    let (keys, needs) = added(ORGANISER, "read = [\"games\"]\nwrite = [\"categories\", \"status\"]", with_hidden);
    assert!(keys.contains(&"library.write.hidden".to_owned()) && needs, "{keys:?}");
}

#[test]
fn remove_from_collection_is_a_medium_line_without_the_sensitive_mark() {
    let m = edit(ORGANISER, "write = [\"categories\", \"status\"]", "remove = true");
    let remove = line_of(&m, "library.remove");
    assert_eq!((remove.title.as_str(), remove.level), ("Opens Remove from Collection for a game", RiskLevel::Medium));
    assert!(remove.detail.contains("you confirm each one"), "{}", remove.detail);
    assert_eq!(risk_level(&m), RiskLevel::Medium);
    assert!(granted_modules(&m).contains(&"games".to_owned()), "remove alone opens the library's module");
    assert!(m.permissions.keys().contains(&"library.remove".to_owned()), "it may be asked at run time");
    let (keys, needs) = added(ORGANISER, "write = [\"categories\", \"status\"]", "write = [\"categories\", \"status\"]\nremove = true");
    assert_eq!((keys.as_slice(), needs), (["library.remove".to_owned()].as_slice(), true));
}

#[test]
fn the_library_s_structure_is_a_scope_of_its_own_and_waits_for_the_user() {
    let m = parse(ORGANISER).unwrap();
    assert_eq!(line_of(&m, "library.write.categories").title, "Changes games' categories");
    assert_eq!(line_of(&m, "library.write.status").title, "Changes games' statuses");
    let with = "write = [\"categories\", \"status\", \"structure\"]";
    let structure = line_of(&edit(ORGANISER, "write = [\"categories\", \"status\"]", with), "library.write.structure");
    assert_eq!(
        (structure.title.as_str(), structure.level),
        ("Adds, renames and deletes categories, smart categories and statuses", RiskLevel::Medium)
    );
    assert!(structure.detail.contains("only from something you click") && structure.detail.contains("undone"), "{}", structure.detail);
    let (keys, needs) = added(ORGANISER, "write = [\"categories\", \"status\"]", with);
    assert_eq!((keys.as_slice(), needs), (["library.write.structure".to_owned()].as_slice(), true));
    assert_eq!(risk_level(&m), RiskLevel::Medium);
}

#[test]
fn system_notifications_are_a_low_line_that_waits_for_the_user() {
    let with = "write = [\"categories\", \"status\"]\n[permissions.ui]\nnotifications = true";
    let m = edit(ORGANISER, "write = [\"categories\", \"status\"]", with);
    let line = line_of(&m, "ui.notifications");
    assert_eq!((line.title.as_str(), line.level), ("Shows system notifications", RiskLevel::Low));
    assert!(line.detail.contains("at most one every 30 seconds"), "{}", line.detail);
    assert_eq!(risk_level(&m), RiskLevel::Medium, "no more than the library's lines: no Sensitive access mark");
    assert!(m.permissions.keys().contains(&"ui.notifications".to_owned()), "it may be asked at run time");
    let (keys, needs) = added(ORGANISER, "write = [\"categories\", \"status\"]", with);
    assert_eq!((keys.as_slice(), needs), (["ui.notifications".to_owned()].as_slice(), true));
}

#[test]
fn the_download_queue_is_two_low_lines_that_wait_for_the_user() {
    let base = "api = 1\nid = \"dl\"\nname = \"DL\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n";
    let observe = parse(&format!("{base}[permissions.downloads]\nobserve = true\n")).unwrap();
    let both = parse(&format!("{base}[permissions.downloads]\nobserve = true\ncontrol = true\n")).unwrap();
    let seen = line_of(&observe, "downloads.observe");
    assert_eq!((seen.title.as_str(), seen.level), ("Sees what Heronite is downloading and installing, and how far it is", RiskLevel::Low));
    let control = line_of(&both, "downloads.control");
    assert_eq!((control.title.as_str(), control.level), ("Pauses and resumes downloads", RiskLevel::Low));
    assert_eq!(risk_level(&both), RiskLevel::Low, "no Sensitive access mark");
    assert_eq!(Area::of("downloads.control"), Area::Games);
    let modules = granted_modules(&observe);
    assert!(["downloads.list", "downloads.pause", "downloads.resume"].iter().all(|op| crate::ops::allowed(&modules, op)));
    let none = parse(base).unwrap();
    assert!(!crate::ops::allowed(&granted_modules(&none), "downloads.list"));
    // Each one a version starts asking for is held for the user's approval.
    let added = |old: &Manifest, new: &Manifest| {
        let diff = PermissionDiff::between(old, new);
        (diff.added.iter().map(|i| i.key.clone()).collect::<Vec<_>>(), diff.needs_approval())
    };
    assert_eq!(added(&none, &observe), (vec!["downloads.observe".to_owned()], true));
    assert_eq!(added(&observe, &both), (vec!["downloads.control".to_owned()], true));
    // Either may be asked only when first used.
    let later = parse(&format!(
        "{base}[permissions.downloads]\nobserve = true\ncontrol = true\n[permissions.optional]\nlist = [\"downloads.observe\", \"downloads.control\"]\n"
    ))
    .unwrap();
    assert!(summary(&later).iter().filter(|i| i.key.starts_with("downloads.")).all(|i| i.optional));
}

#[test]
fn other_extensions_are_one_low_line_each_and_one_more_waits_for_the_user() {
    let base = "api = 1\nid = \"uses\"\nname = \"Uses\"\nversion = \"1.0.0\"\nauthor = \"Tests\"\nmain = \"main.js\"\n";
    let both = |read: &str, run: &str| parse(&format!("{base}[permissions.extensions]\nread = [{read}]\nrun = [{run}]\n")).unwrap();
    let m = both("\"hltb-provider\", \"stats\"", "\"hltb-provider\"");
    let read = line_of(&m, "extensions.read.stats");
    assert_eq!(
        (read.title.as_str(), read.level),
        ("Reads what these extensions publish for other extensions: hltb-provider, stats", RiskLevel::Low)
    );
    assert_eq!(line_of(&m, "extensions.read.hltb-provider").title, read.title, "one line in the installer");
    let run = line_of(&m, "extensions.run.hltb-provider");
    assert_eq!((run.title.as_str(), run.level), ("Runs commands of these extensions: hltb-provider", RiskLevel::Low));
    assert_eq!(risk_level(&m), RiskLevel::Low, "no Sensitive access mark");
    assert_eq!(merged(&summary(&m)).iter().filter(|i| i.item.title.starts_with("Reads what these")).count(), 1);
    assert!(crate::ops::allowed(&granted_modules(&m), "ext.run") && crate::ops::allowed(&granted_modules(&m), "data.read"));
    let reader = both("\"stats\"", "");
    assert!(!crate::ops::allowed(&granted_modules(&reader), "ext.run"), "no run list, no ext.run");

    let added = |old: &Manifest, new: &Manifest| {
        let diff = PermissionDiff::between(old, new);
        (diff.added.iter().map(|i| i.key.clone()).collect::<Vec<_>>(), diff.needs_approval())
    };
    let none = parse(base).unwrap();
    let one = both("\"stats\"", "\"hltb-provider\"");
    assert!(added(&none, &one).1);
    // One more id in either list waits for the user; the same ids, or fewer, do not.
    assert_eq!(
        added(&one, &both("\"stats\", \"hltb-provider\"", "\"hltb-provider\"")),
        (vec!["extensions.read.hltb-provider".to_owned()], true)
    );
    assert_eq!(added(&one, &both("\"stats\"", "\"hltb-provider\", \"helper\"")), (vec!["extensions.run.helper".to_owned()], true));
    assert_eq!(added(&one, &both("\"stats\"", "\"hltb-provider\"")), (Vec::new(), false));
    assert_eq!(added(&one, &both("", "\"hltb-provider\"")), (Vec::new(), false));

    let later = parse(&format!(
        "{base}[permissions.extensions]\nread = [\"stats\"]\nrun = [\"helper\"]\n[permissions.optional]\nlist = [\"extensions.read\"]\n"
    ))
    .unwrap();
    assert!(line_of(&later, "extensions.read.stats").optional && !line_of(&later, "extensions.run.helper").optional);
}

const TRACKER: &str = "api = 1\nid = \"tracker\"\nname = \"Tracker\"\nversion = \"1.0.0\"\nauthor = \"T\"\nmain = \"main.js\"\n\
                       [permissions.launch]\nobserve = true\n[permissions.background]\nplaying = \"30s\"\n\
                       [permissions.library]\nread = [\"games\"]\nwrite = [\"achievements\"]\n";

#[test]
fn a_run_while_playing_is_a_line_as_sensitive_as_while_playing_and_waits_for_the_user() {
    let m = parse(TRACKER).unwrap();
    let line = line_of(&m, "background.playing");
    assert_eq!((line.title.as_str(), line.level), ("Runs every 30 seconds while you play", RiskLevel::Medium));
    assert_eq!(line.detail, "may use the computer during games");
    assert_eq!(
        line.level,
        line_of(&parse(&ANIKI_HELPER.replace("while_playing = false", "while_playing = true")).unwrap(), "background.while_playing").level
    );
    assert!(summary(&m).iter().all(|i| i.key != "background"), "no scheduled run without every");
    assert_eq!(
        line_of(&edit(TRACKER, "playing = \"30s\"", "playing = \"2m\""), "background.playing").title,
        "Runs every 2 minutes while you play"
    );
    assert_eq!(
        line_of(&edit(TRACKER, "playing = \"30s\"", "playing = \"90s\""), "background.playing").title,
        "Runs every 90 seconds while you play"
    );

    let later = edit(TRACKER, "playing = \"30s\"\n", "playing = \"30s\"\n[permissions.optional]\nlist = [\"background.playing\"]\n");
    assert!(line_of(&later, "background.playing").optional);

    let (keys, needs) = added(TRACKER, "playing = \"30s\"\n", "every = \"1h\"\n");
    assert_eq!((keys.as_slice(), needs), (["background".to_owned()].as_slice(), true));
    let (keys, needs) =
        added(&TRACKER.replace("playing = \"30s\"\n", "every = \"1h\"\n"), "every = \"1h\"\n", "every = \"1h\"\nplaying = \"30s\"\n");
    assert_eq!((keys.as_slice(), needs), (["background.playing".to_owned()].as_slice(), true), "an update that adds it waits");
    let (keys, needs) = added(TRACKER, "playing = \"30s\"", "playing = \"10s\"");
    assert_eq!((keys.as_slice(), needs), (["background.playing:10".to_owned()].as_slice(), true), "more often waits too");
    assert_eq!(added(TRACKER, "playing = \"30s\"", "playing = \"1m\""), (Vec::new(), false));
}

#[test]
fn unlocking_while_playing_is_a_low_line_that_waits_for_the_user() {
    let unlocks = edit(TRACKER, "write = [\"achievements\"]", "write = [\"achievements\", \"unlocks\"]");
    let line = line_of(&unlocks, "library.write.unlocks");
    assert_eq!((line.title.as_str(), line.level), ("Unlocks achievements while you play, with Heronite's notice", RiskLevel::Low));
    assert!(line.detail.contains("only achievements it imported"), "{}", line.detail);
    let (keys, needs) = added(TRACKER, "write = [\"achievements\"]", "write = [\"achievements\", \"unlocks\"]");
    assert_eq!((keys.as_slice(), needs), (["library.write.unlocks".to_owned()].as_slice(), true));
    assert!(unlocks.permissions.keys().contains(&"library.write.unlocks".to_owned()), "it may be asked at run time");
}
