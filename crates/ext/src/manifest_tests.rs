use super::*;
use crate::fixtures::{with, ANIKI_HELPER, BACKLOGGD_STATUS, CUSTOM_IMPORTER};

fn manifest_err(text: &str) -> String {
    match parse(text) {
        Ok(_) => panic!("accepted:\n{text}"),
        Err(e) => e.to_string(),
    }
}

fn assert_refused(text: &str, why: &str) {
    let e = manifest_err(text);
    assert!(e.contains(why), "expected \"{why}\" in: {e}");
}

fn edit(base: &str, from: &str, to: &str) -> String {
    assert!(base.contains(from), "fixture lacks {from}");
    base.replacen(from, to, 1)
}

const MINIMAL: &str = r#"
api = 1
id = "minimal"
name = "Minimal"
version = "0.1.0"
author = "Someone"
main = "main.js"
"#;

#[test]
fn only_explicit_library_workflows_can_be_replaced_once() {
    let command =
        |id: &str, target: &str| format!("\n[[contributes.commands]]\nid = \"{id}\"\nlabel = \"Import\"\nreplaces = \"{target}\"\n");
    for (target, _) in heronite_package::desktop_action::DesktopAction::REPLACEABLE {
        let entry = command("start", target);
        let m = parse(&format!("{MINIMAL}{entry}")).unwrap();
        assert_eq!(m.contributes.commands[0].replaced().unwrap().workflow().unwrap().0, *target);
        assert_refused(&format!("{MINIMAL}{entry}{}", command("again", target)), "contributes.commands.replaces");
    }
    for target in ["app.palette", "settings.extensions", "library.search", "game.settings", "game.play", "nav.settings", "exec", "*"] {
        assert_refused(&format!("{MINIMAL}{}", command("bad", target)), "replaces must name");
    }
}

#[test]
fn unknown_permissions_are_refused() {
    for extra in [
        "[permissions]\ncamera = true",
        "[permissions.network]\nhosts = [\"api.example.org\"]\nproxy = \"socks5://x\"",
        "[permissions.files]\npick = [{ id = \"a\", kind = \"folder\", access = \"read\", purpose = \"x\", recursive = true }]",
        "[permissions.library]\nread = [\"games\"]\ndelete = [\"games\"]",
        "[permissions.launch]\nobserve = true\nexec = true",
        "[permissions.auth]\nsecrets = true\nkeychain = true",
        "[permissions.images]\nscreenshot = true",
        "[permissions.background]\nevery = \"1h\"\nboot = true",
        "[permissions.ui]\nlayout = true\noverlay = true",
        "[permissions.system]\nhardware = true\nserial = true",
        "[permissions.downloads]\nobserve = true\ncancel = true",
        "[permissions.extensions]\nread = [\"other\"]\nwrite = [\"other\"]",
        "[permissions.optional]\nlist = []\nall = true",
    ] {
        assert_refused(&with(MINIMAL, extra), "unknown field");
    }
    assert_refused(&with(MINIMAL, "[permissions.library]\nread = [\"passwords\"]"), "unknown variant");
    assert_refused(
        &with(MINIMAL, "[permissions.files]\npick = [{ id = \"a\", kind = \"folder\", access = \"delete\", purpose = \"x\" }]"),
        "unknown variant",
    );
}

#[test]
fn the_download_queue_is_watched_before_it_is_controlled() {
    let m = parse(&with(
        MINIMAL,
        "[permissions.downloads]\nobserve = true\ncontrol = true\n[permissions.optional]\nlist = [\"downloads.control\"]",
    ))
    .unwrap();
    assert!(m.permissions.downloads.observe && m.permissions.downloads.control);
    assert!(m.permissions.keys().contains(&"downloads.observe".to_owned()));
    assert!(m.permissions.covers_optional("downloads.control") && !m.permissions.covers_optional("downloads.observe"));
    assert_refused(&with(MINIMAL, "[permissions.downloads]\ncontrol = true"), "permissions.downloads.control needs observe = true");
    let none = parse(MINIMAL).unwrap();
    assert!(!none.permissions.downloads.observe && !none.permissions.downloads.control, "both default to false");
}

const OBSERVE: &str = "[permissions.launch]\nobserve = true";

#[test]
fn a_run_while_playing_is_from_10_seconds_to_10_minutes_and_needs_launch_observe() {
    let m = parse(&with(MINIMAL, &format!("{OBSERVE}\n[permissions.background]\nplaying = \"30s\""))).unwrap();
    let bg = m.permissions.background.unwrap();
    assert_eq!((bg.every, bg.while_playing, bg.playing), (None, false, Some(Duration::from_secs(30))), "every is not needed");
    let keys = m.permissions.keys();
    assert!(keys.contains(&"background.playing".to_owned()));
    assert!(!keys.contains(&"background".to_owned()), "no scheduled run to approve");
    for edge in ["10s", "10m"] {
        assert!(parse(&with(MINIMAL, &format!("{OBSERVE}\n[permissions.background]\nplaying = \"{edge}\""))).is_ok(), "{edge}");
    }
    let both = parse(&with(MINIMAL, &format!("{OBSERVE}\n[permissions.background]\nevery = \"1h\"\nplaying = \"1m\"")))
        .unwrap()
        .permissions
        .background
        .unwrap();
    assert_eq!((both.every, both.playing), (Some(Duration::from_secs(3600)), Some(Duration::from_secs(60))));

    for (playing, why) in
        [("9s", "from 10 seconds to 10 minutes"), ("10m1s", "from 10 seconds to 10 minutes"), ("often", "is not a duration")]
    {
        assert_refused(&with(MINIMAL, &format!("{OBSERVE}\n[permissions.background]\nplaying = \"{playing}\"")), why);
    }
    assert_refused(&with(MINIMAL, "[permissions.background]\nplaying = \"30s\""), "playing needs [permissions.launch] observe = true");
    assert_refused(&with(MINIMAL, "[permissions.background]\nwhile_playing = true"), "permissions.background needs every");
    assert_refused(
        &with(MINIMAL, &format!("{OBSERVE}\n[permissions.background]\nplaying = \"30s\"\nwhile_playing = true")),
        "it needs every too",
    );
    assert_refused(
        &with(MINIMAL, &format!("{OBSERVE}\n[permissions.background]\nplaying = \"30s\"\n[permissions.optional]\nlist = [\"background\"]")),
        "names no permission",
    );
    let optional = parse(&with(
        MINIMAL,
        &format!("{OBSERVE}\n[permissions.background]\nplaying = \"30s\"\n[permissions.optional]\nlist = [\"background.playing\"]"),
    ))
    .unwrap();
    assert!(optional.permissions.covers_optional("background.playing"));
}

#[test]
fn unlocks_are_only_for_achievements_the_extension_imports() {
    let m = parse(&with(MINIMAL, "[permissions.library]\nwrite = [\"unlocks\", \"achievements\"]")).unwrap();
    assert_eq!(m.permissions.library.write, [LibraryWriteScope::Achievements, LibraryWriteScope::Unlocks]);
    assert!(m.permissions.keys().contains(&"library.write.unlocks".to_owned()));
    assert_refused(&with(MINIMAL, "[permissions.library]\nwrite = [\"unlocks\"]"), "write = [\"unlocks\"] needs \"achievements\" too");
    let import = parse(&with(MINIMAL, "[permissions.library]\nwrite = [\"achievements\"]")).unwrap();
    assert!(!import.permissions.library.write.contains(&LibraryWriteScope::Unlocks), "an import alone gains nothing");
}

#[test]
fn other_extensions_are_named_by_id_once_and_never_its_own() {
    let m = parse(&with(MINIMAL, "[permissions.extensions]\nread = [\"hltb-provider\", \" stats \"]\nrun = [\"hltb-provider\"]")).unwrap();
    assert_eq!(m.permissions.extensions.read, ["hltb-provider", "stats"]);
    assert_eq!(m.permissions.extensions.run, ["hltb-provider"]);
    let keys = m.permissions.keys();
    for key in
        ["extensions.read", "extensions.read.hltb-provider", "extensions.read.stats", "extensions.run", "extensions.run.hltb-provider"]
    {
        assert!(keys.contains(&key.to_owned()), "{key}");
    }
    assert!(parse(MINIMAL).unwrap().permissions.extensions.is_empty());
    assert_refused(
        &with(MINIMAL, "[permissions.extensions]\nread = [\"minimal\"]"),
        "permissions.extensions.read: \"minimal\" is this extension's own id",
    );
    assert_refused(
        &with(MINIMAL, "[permissions.extensions]\nrun = [\"a-b\", \"a-b\"]"),
        "permissions.extensions.run: \"a-b\" is given twice",
    );
    for bad in ["Upper", "a--b", "x", "-a", "a_b"] {
        assert_refused(&with(MINIMAL, &format!("[permissions.extensions]\nread = [\"{bad}\"]")), "is not an extension id");
    }
    let many: Vec<String> = (0..17).map(|i| format!("\"ext-{i}\"")).collect();
    assert_refused(&with(MINIMAL, &format!("[permissions.extensions]\nrun = [{}]", many.join(", "))), "lists more than 16 extensions");
    assert!(parse(&with(MINIMAL, &format!("[permissions.extensions]\nrun = [{}]", many[..16].join(", ")))).is_ok());
    // Either list, or one of its ids, may be asked only when first used.
    let later = parse(&with(
        MINIMAL,
        "[permissions.extensions]\nread = [\"hltb-provider\"]\nrun = [\"helper\"]\n[permissions.optional]\nlist = [\"extensions.read\", \"extensions.run.helper\"]",
    ))
    .unwrap();
    assert!(
        later.permissions.covers_optional("extensions.read.hltb-provider") && later.permissions.covers_optional("extensions.run.helper")
    );
    assert!(!later.permissions.covers_optional("extensions.run.other"));
    assert_refused(
        &with(MINIMAL, "[permissions.extensions]\nread = [\"a-b\"]\n[permissions.optional]\nlist = [\"extensions.run\"]"),
        "names no permission",
    );
}

#[test]
fn a_command_is_exposed_to_other_extensions_only_when_it_says_so() {
    let m = parse(&with(
        MINIMAL,
        "[[contributes.commands]]\nid = \"refresh\"\nlabel = \"Refresh\"\nexpose = true\n[[contributes.commands]]\nid = \"own\"\nlabel = \"Own\"",
    ))
    .unwrap();
    let exposed: Vec<(&str, bool)> = m.contributes.commands.iter().map(|c| (c.id.as_str(), c.expose)).collect();
    assert_eq!(exposed, [("refresh", true), ("own", false)]);
    assert_refused(&with(MINIMAL, "[[contributes.commands]]\nid = \"a\"\nlabel = \"A\"\nexpose = \"yes\""), "expose");
}

#[test]
fn unknown_contributions_and_keys_are_refused() {
    for extra in [
        "[contributes]\ntoolbar = []",
        "[contributes]\ngame_menu = [{ id = \"a\", label = \"A\", command = \"a\", color = \"red\" }]",
        "[contributes]\nwidgets = [{ id = \"w\", targets = [\"focus\"], html = \"<b>\" }]",
        "[contributes]\ncommands = [{ id = \"a\", label = \"A\", shortcut = \"ctrl+a\" }]",
        "[library]\nstore = \"itch\"\nname = \"itch.io\"\nlaunch = \"x\"",
        "[[data]]\nkey = \"a\"\nscope = \"game\"\ntype = \"bool\"\nwritable = true",
        "[activation]\non = []\nlazy = true",
        "[platforms]\nos = [\"linux\"]\narch = [\"x86_64\"]",
        "telemetry = true",
    ] {
        assert_refused(&with(MINIMAL, extra), "unknown field");
    }
    assert_refused(&with(MINIMAL, "[contributes]\nwidgets = [{ id = \"w\", targets = [\"lockscreen\"] }]"), "unknown variant");
    assert_refused(&with(MINIMAL, "[platforms]\nos = [\"macos\"]"), "unknown variant");
}

#[test]
fn desktop_bars_require_live_surfaces_and_unique_targets() {
    let widget = r#"[[contributes.widgets]]
id = "tools"
surface = "controls"
targets = ["toolbar", "footer", "focus"]"#;
    let m = parse(&with(MINIMAL, widget)).unwrap();
    let targets = &m.contributes.widgets[0].targets;
    assert_eq!(targets, &[WidgetTarget::Toolbar, WidgetTarget::Footer, WidgetTarget::Focus]);
    for target in targets {
        assert_eq!(serde_json::to_value(target).unwrap(), target.text());
    }
    assert_refused(&with(MINIMAL, &widget.replace("surface = \"controls\"\n", "")), "surface is required");
    assert_refused(&with(MINIMAL, &widget.replace("toolbar", "footer")), "\"footer\" is given twice");
    assert!(parse(&with(MINIMAL, "[[contributes.widgets]]\nid = \"facts\"\ntargets = [\"focus\"]")).is_ok());
}

#[test]
fn replacement_panels_are_live_unambiguous_and_limited_to_information() {
    let widget = r#"[[contributes.widgets]]
id = "reading"
targets = ["focus", "drawer"]
surface = "reading"
replaces = "game.overview""#;
    for panel in Widget::REPLACEABLE {
        let m = parse(&with(MINIMAL, &widget.replace("game.overview", panel.id()))).unwrap();
        assert_eq!(m.contributes.widgets[0].replaced(), Some(panel));
    }
    for id in ["action.play", "game.play", "game.action_buttons", "game.rating", "settings", "ext:other.panel", "overview", ""] {
        assert_refused(&with(MINIMAL, &widget.replace("game.overview", id)), "replaces must name one");
    }
    for target in ["console", "shell", "toolbar", "footer"] {
        assert_refused(&with(MINIMAL, &widget.replace("drawer", target)), "only for focus and drawer");
    }
    assert_refused(&with(MINIMAL, &widget.replace("surface = \"reading\"\n", "")), "needs a live surface");
    assert_refused(&with(MINIMAL, &format!("{widget}\ndefault_anchor = \"after:game.details\"")), "cannot be combined");
    assert_refused(&with(MINIMAL, &format!("{widget}\n[[contributes.hide]]\ntarget = \"game.overview\"")), "cannot also hide");
    let second = widget.replace("reading", "summary").replace("\"focus\", ", "");
    assert_refused(&with(MINIMAL, &format!("{widget}\n{second}")), "on drawer");
    let focus = widget.replace(", \"drawer\"", "");
    assert!(parse(&with(MINIMAL, &format!("{focus}\n{second}"))).is_ok());
}

#[test]
fn settings_are_checked_against_their_type() {
    assert_refused(
        &edit(CUSTOM_IMPORTER, "type = \"switch\"\ndefault = true", "type = \"switch\"\ndefault = true\noptions = [\"a\"]"),
        "options does not apply",
    );
    assert_refused(
        &edit(CUSTOM_IMPORTER, "type = \"switch\"\ndefault = true", "type = \"switch\"\ndefault = \"yes\""),
        "default does not fit",
    );
    assert_refused(&edit(CUSTOM_IMPORTER, "type = \"switch\"\ndefault = true", "type = \"toggle\""), "is not text, secret");
    assert_refused(&edit(CUSTOM_IMPORTER, "type = \"switch\"\ndefault = true", "type = \"switch\"\nwidth = 3"), "unknown field");
    assert_refused(&edit(ANIKI_HELPER, "default = 12", "default = 30"), "outside min and max");
    assert_refused(&edit(ANIKI_HELPER, "default = \"vibrant\"", "default = \"neon\""), "not one of the options");
    assert_refused(
        &edit(ANIKI_HELPER, "options_from = \"heronite:smart_groups\"", "options_from = \"heronite:passwords\""),
        "is not heronite:statuses",
    );
    assert_refused(
        &edit(ANIKI_HELPER, "options_from = \"heronite:smart_groups\"", "options = [\"a\"]\noptions_from = \"heronite:smart_groups\""),
        "give one of them",
    );
    assert_refused(
        &edit(CUSTOM_IMPORTER, "options_from = \"setting:storage\"", "options_from = \"setting:openMetadata\""),
        "names no other list",
    );
    assert_refused(
        &edit(ANIKI_HELPER, "label = \"Steam Web API key\"", "label = \"Steam Web API key\"\ndefault = \"x\""),
        "default does not apply",
    );
    assert_refused(
        &edit(CUSTOM_IMPORTER, "key = \"source\"\nlabel", "key = \"downloads\"\nlabel"),
        "declare it in [permissions.files] pick",
    );
    assert_refused(&edit(CUSTOM_IMPORTER, "access = \"read+trash\"\nvalidate", "access = \"read-write\"\nvalidate"), "more than pick");
    assert_refused(&edit(BACKLOGGD_STATUS, "url = \"https://backloggd.com/about\"", "url = \"https://evil.example/\""), "must be https");
    assert_refused(&edit(CUSTOM_IMPORTER, "key = \"openMetadata\"", "key = \"source\""), "given twice");
    assert_refused(
        &edit(BACKLOGGD_STATUS, "section = \"login\"\ntype = \"status\"", "section = \"nowhere\"\ntype = \"status\""),
        "not in settings.sections",
    );
    assert_refused(
        &edit(BACKLOGGD_STATUS, "page = \"mapping\"\ntype = \"switch\"", "page = \"advanced\"\ntype = \"switch\""),
        "not in settings.pages",
    );
}

#[test]
fn permissions_are_checked() {
    assert_refused(&with(MINIMAL, "[permissions.network]\nhosts = [\"127.0.0.1\"]"), "IP address");
    assert_refused(&with(MINIMAL, "[permissions.network]\nhosts = [\"example.org:8080\"]"), "no path, port");
    assert_refused(&with(MINIMAL, "[permissions.network]\nhosts = [\"a.org\"]\nrate = \"20/s\""), "faster than");
    assert_refused(&with(MINIMAL, "[permissions.network]\nhosts = [\"a.org\"]\nrate = \"fast\""), "not a rate");
    assert_refused(&with(MINIMAL, "[permissions.background]\nevery = \"5m\""), "at least 15 minutes");
    assert_refused(&with(MINIMAL, "[permissions.background]\nevery = \"often\""), "not a duration");
    assert_refused(&with(MINIMAL, "[permissions.launch]\nveto = true"), "needs hook");
    assert_refused(&with(MINIMAL, "[permissions.optional]\nlist = [\"network.local\"]"), "names no permission");
    assert_refused(
        &edit(BACKLOGGD_STATUS, "session_for = \"backloggd.com\"", "session_for = \"evil.example\""),
        "not in [permissions.network] hosts",
    );
    assert_refused(
        &edit(BACKLOGGD_STATUS, "start = \"https://backloggd.com/users/sign_in\"", "start = \"http://backloggd.com/\""),
        "https",
    );
    assert_refused(
        &with(MINIMAL, "[permissions.files]\npick = [{ id = \"a\", kind = \"folder\", access = \"read\", purpose = \"x\" }, { id = \"a\", kind = \"file\", access = \"read\", purpose = \"y\" }]"),
        "given twice",
    );
    assert_refused(&with(MINIMAL, "[permissions.library]\nstore = true"), "needs a [library] table");
    assert_refused(&with(MINIMAL, "[library]\nstore = \"itch\"\nname = \"itch.io\""), "store is not true");
    let store = parse(&with(
        MINIMAL,
        "[permissions.library]\nstore = true\n[library]\nstore = \"itch\"\nname = \"itch.io\"\ninstall = [\"download\", \"handoff\"]",
    ))
    .unwrap();
    assert_eq!(store.library.as_ref().unwrap().playtime, PlaytimePolicy::Raise);
    assert_refused(&edit(ANIKI_HELPER, "from = \"has_update\"", "from = \"news\""), "scope is not game");
    assert_refused(&edit(ANIKI_HELPER, "from = \"has_update\"", "from = \"nothing\""), "names no [[data]] key");
    assert_refused(&with(MINIMAL, "[[data]]\nkey = \"mood\"\nscope = \"game\"\ntype = \"enum\""), "an enum lists");
}

const SOURCE_PICK: &str = r#"{ id = "source", kind = "folder", access = "read+trash","#;

#[test]
fn only_a_file_pick_may_grant_its_parent() {
    let m = parse(CUSTOM_IMPORTER).unwrap();
    assert_eq!(m.permissions.files.pick("source").unwrap().grant, FileGrantTarget::Self_, "the file or folder itself by default");
    assert_refused(&edit(CUSTOM_IMPORTER, SOURCE_PICK, &format!("{SOURCE_PICK} grant = \"parent\",")), "only for kind = \"file\"");
    assert_refused(&edit(CUSTOM_IMPORTER, SOURCE_PICK, &format!("{SOURCE_PICK} grant = \"sibling\",")), "grant");

    let exe = r#"{ id = "exe", kind = "file", access = "read", grant = "parent", purpose = "The game" },"#;
    let m = parse(&edit(CUSTOM_IMPORTER, "pick = [", &format!("pick = [\n  {exe}"))).unwrap();
    let pick = m.permissions.files.pick("exe").unwrap();
    assert_eq!((pick.kind, pick.grant, pick.granted_kind()), (PickKind::File, FileGrantTarget::Parent, PickKind::Folder));
    let explicit = r#"{ id = "exe", kind = "file", access = "read", grant = "self", purpose = "The game" },"#;
    let m = parse(&edit(CUSTOM_IMPORTER, "pick = [", &format!("pick = [\n  {explicit}"))).unwrap();
    assert_eq!(m.permissions.files.pick("exe").unwrap().granted_kind(), PickKind::File);

    let setting = "\n[[settings]]\nkey = \"exe\"\nlabel = \"Game\"\ntype = \"file\"\n";
    let text = format!("{}{setting}", edit(CUSTOM_IMPORTER, "pick = [", &format!("pick = [\n  {exe}")));
    assert_refused(&text, "a file setting cannot hold");
}

#[test]
fn hidden_parts_are_checked_against_the_shared_list() {
    let hide = |rows: &[(&str, Option<&str>)]| {
        let mut text = MINIMAL.to_owned();
        for (target, when) in rows {
            text.push_str(&format!("\n[[contributes.hide]]\ntarget = \"{target}\"\n"));
            if let Some(when) = when {
                text.push_str(&format!("when = \"{when}\"\n"));
            }
        }
        text
    };
    let m = parse(&hide(&[("action.play", Some("data.viewer")), ("nav.downloads", None)])).unwrap();
    assert_eq!(m.contributes.hide.len(), 2);
    assert_eq!(m.contributes.hide[0].part(), Some(heronite_package::ui_parts::UiPart::Play));
    assert_eq!(m.contributes.hide[0].when.as_deref(), Some("data.viewer"));
    assert!(m.contributes.hide[1].when.is_none());

    assert_refused(&hide(&[("action.delete", None)]), "is not a part Heronite can hide; one of: action.play");
    assert_refused(&hide(&[("nav.settings", None)]), "\"nav.settings\" cannot be hidden");
    assert_refused(&hide(&[("search.box", None)]), "cannot be hidden");
    assert_refused(&hide(&[("action.play", None), ("action.play", Some("data.x"))]), "contributes.hide: \"action.play\" is given twice");
    assert_refused(&hide(&[("action.play", Some("game.installed"))]), "reads a game");
    assert_refused(&hide(&[("action.play", Some("!game.favourite"))]), "reads a game");
    assert!(parse(&hide(&[("action.play", Some("data.endgame.on"))])).is_ok(), "a key ending in game. is not a game's flag");
    assert_refused(&hide(&[("action.play", Some(&"x".repeat(201)))]), "contributes.hide.action.play.when");
    assert_refused(&with(MINIMAL, "[[contributes.hide]]\ntarget = \"action.play\"\nwhere = \"x\""), "unknown field");

    let many: Vec<(&str, Option<&str>)> = (0..=MAX_CONTRIBUTIONS).map(|_| ("action.play", None)).collect();
    assert_refused(&hide(&many), "contributes.hide lists more than 32 parts");
}

#[test]
fn nav_tabs_open_pages_of_heronite_or_its_own() {
    const PAGE: &str = "\n[[contributes.nav_pages]]\nid = \"board\"\nlabel = \"Board\"\nsurface = \"board\"\n";
    let tabs = |rows: &[&str]| {
        let mut text = format!("{MINIMAL}{PAGE}");
        for (i, row) in rows.iter().enumerate() {
            text.push_str(&format!("\n[[contributes.nav_tabs]]\nid = \"t{i}\"\n{row}\n"));
        }
        text
    };
    let m = parse(&tabs(&[
        "route = \"downloads\"",
        "route = \"stats\"\nlabel = \"Stats\"\nicon = \"chart\"\nwhen = \"data.ready\"",
        "route = \"settings\"",
        "route = \"ext:minimal/board\"\nlabel = \"Board\"",
    ]))
    .unwrap();
    let t = &m.contributes.nav_tabs;
    assert_eq!(t.len(), 4);
    assert_eq!(t[0].route(), Some(heronite_package::ui_parts::Route::Downloads));
    assert!(t[0].label.is_none() && t[0].own_page().is_none());
    assert_eq!((t[1].label.as_deref(), t[1].icon.as_deref(), t[1].when.as_deref()), (Some("Stats"), Some("chart"), Some("data.ready")));
    assert_eq!((t[3].route(), t[3].own_page()), (None, Some("board")));

    assert_refused(
        &tabs(&["route = \"library\""]),
        "contributes.nav_tabs.t0.route: \"library\" is not a page of Heronite; one of: downloads, stats,",
    );
    assert_refused(&tabs(&["route = \"library\""]), "or ext:minimal/<page id> for one of its own pages");
    assert_refused(&tabs(&["route = \"collection\""]), "\"collection\" needs no tab");
    assert_refused(&tabs(&["route = \"ext:other/board\"\nlabel = \"B\""]), "\"ext:other/board\" is not one of this extension's pages");
    assert_refused(
        &tabs(&["route = \"ext:minimal/nope\"\nlabel = \"B\""]),
        "\"ext:minimal/nope\" names no page of contributes.nav_pages (it has board)",
    );
    assert_refused(&tabs(&["route = \"ext:minimal/board\""]), "contributes.nav_tabs.t0.label is required");
    assert_refused(
        &tabs(&["route = \"downloads\"", "route = \"downloads\"\nlabel = \"D\""]),
        "contributes.nav_tabs.route: \"downloads\" is given twice",
    );
    assert_refused(&tabs(&["route = \"downloads\"\nwhen = \"game.installed\""]), "reads a game");
    assert_refused(&tabs(&["route = \"downloads\"\nlabel = \"A label that is far too long for a tab\""]), "contributes.nav_tabs.t0.label");
    assert_refused(&tabs(&["route = \"downloads\"\nicon = \"Bad Icon\""]), "is not an icon name");
    assert_refused(&tabs(&["route = \"downloads\"\npage = \"x\""]), "unknown field");
    let dup = format!(
        "{MINIMAL}\n[[contributes.nav_tabs]]\nid = \"a\"\nroute = \"stats\"\n[[contributes.nav_tabs]]\nid = \"a\"\nroute = \"wine\"\n"
    );
    assert_refused(&dup, "contributes.nav_tabs: \"a\" is given twice");

    let many: Vec<&str> = (0..=MAX_CONTRIBUTIONS).map(|_| "route = \"stats\"").collect();
    assert_refused(&tabs(&many), "contributes.nav_tabs lists more than 32 tabs");
}

#[test]
fn a_page_may_take_the_place_of_one_of_heronites_pages() {
    let page = |id: &str, extra: &str| format!("\n[[contributes.nav_pages]]\nid = \"{id}\"\nlabel = \"P\"\nsurface = \"p\"\n{extra}\n");
    let m = parse(&format!("{MINIMAL}{}{}", page("stats", "replaces = \"stats\""), page("notes", ""))).unwrap();
    let p = &m.contributes.nav_pages;
    assert_eq!((p[0].replaced(), p[1].replaced()), (Some(heronite_package::ui_parts::Route::Stats), None));
    assert!(parse(&format!("{MINIMAL}{}", page("shop", "replaces = \"battlenet\""))).is_ok(), "a store client's page");

    let one = |extra: &str| format!("{MINIMAL}{}", page("p", extra));
    assert_refused(&one("replaces = \"collection\""), "contributes.nav_pages.p.replaces: \"collection\" cannot be replaced");
    assert_refused(&one("replaces = \"settings\""), "the settings that turn the extension off");
    assert_refused(&one("replaces = \"ext:other/board\""), "is an extension's page; only a page of Heronite can be replaced");
    assert_refused(&one("replaces = \"ext:minimal/p\""), "is an extension's page");
    assert_refused(
        &one("replaces = \"library\""),
        "contributes.nav_pages.p.replaces: \"library\" is not a page of Heronite an extension can replace; one of: downloads, stats,",
    );
    assert_refused(
        &format!("{MINIMAL}{}{}", page("a", "replaces = \"stats\""), page("b", "replaces = \"stats\""),),
        "contributes.nav_pages.replaces: \"stats\" is given twice",
    );
    assert_refused(&one("replaces = \"stats\"\nwhen = \"data.ready\""), "unknown field");
}

#[test]
fn a_page_cannot_both_take_the_place_of_a_page_and_hide_it() {
    let text = |replaces: &str, target: &str| {
        format!(
            "{MINIMAL}\n[[contributes.nav_pages]]\nid = \"p\"\nlabel = \"P\"\nsurface = \"p\"\nreplaces = \"{replaces}\"\n\n[[contributes.hide]]\ntarget = \"{target}\"\n"
        )
    };
    assert_refused(
        &text("stats", "nav.stats"),
        "contributes.nav_pages.p.replaces: \"stats\" is also hidden by contributes.hide (\"nav.stats\")",
    );
    assert_refused(&text("steam", "nav.stores"), "\"steam\" is also hidden by contributes.hide (\"nav.stores\")");
    assert!(parse(&text("stats", "nav.downloads")).is_ok(), "another page may be hidden");
}

#[test]
fn a_tab_names_the_page_a_replacing_page_takes_the_place_of() {
    let text = |route: &str| {
        format!(
            "{MINIMAL}\n[[contributes.nav_pages]]\nid = \"p\"\nlabel = \"P\"\nsurface = \"p\"\nreplaces = \"stats\"\n\n[[contributes.nav_tabs]]\nid = \"t\"\nroute = \"{route}\"\nlabel = \"T\"\n"
        )
    };
    assert!(parse(&text("stats")).is_ok());
    assert_refused(
        &text("ext:minimal/p"),
        "contributes.nav_tabs.t.route: the page \"p\" takes the place of \"stats\"; name route = \"stats\"",
    );
}

#[test]
fn keybindings_run_its_own_commands_and_are_kept_in_one_order() {
    const COMMANDS: &str =
        "\n[[contributes.commands]]\nid = \"export\"\nlabel = \"Export\"\n[[contributes.commands]]\nid = \"info\"\nlabel = \"Info\"\n";
    let keys = |rows: &[&str]| {
        let mut text = format!("{MINIMAL}{COMMANDS}");
        for row in rows {
            text.push_str(&format!("\n[[contributes.keybindings]]\ncommand = \"export\"\n{row}\n"));
        }
        text
    };
    let m = parse(&keys(&[
        "key = \"ctrl+shift+e\"",
        "key = \"shift+alt+g\"\nwhen = \"data.ready\"",
        "key = \"f5+ctrl+alt\"",
        "key = \"alt+9\"",
        "key = \"ctrl+shift+f12\"",
    ]))
    .unwrap();
    let k: Vec<&str> = m.contributes.keybindings.iter().map(|b| b.key.as_str()).collect();
    assert_eq!(k, ["ctrl+shift+e", "alt+shift+g", "ctrl+alt+f5", "alt+9", "ctrl+shift+f12"]);
    assert_eq!(m.contributes.keybindings[1].when.as_deref(), Some("data.ready"));
    let info = format!("{MINIMAL}{COMMANDS}\n[[contributes.keybindings]]\ncommand = \"info\"\nkey = \"ctrl+i\"\n");
    assert_eq!(parse(&info).unwrap().contributes.keybindings[0].command, "info");

    assert_refused(&keys(&["key = \"e\""]), "contributes.keybindings[0].key: \"e\" needs ctrl or alt");
    assert_refused(&keys(&["key = \"shift+e\""]), "\"shift+e\" needs ctrl or alt");
    assert_refused(&keys(&["key = \"ctrl+space\""]), "\"space\" in \"ctrl+space\" is neither a modifier");
    assert_refused(&keys(&["key = \"ctrl+f13\""]), "\"f13\" in \"ctrl+f13\"");
    assert_refused(&keys(&["key = \"super+e\""]), "\"super\" in \"super+e\"");
    assert_refused(&keys(&["key = \"Ctrl+E\""]), "\"Ctrl+E\" is written in lowercase: \"ctrl+e\"");
    assert_refused(&keys(&["key = \"ctrl+shift+ctrl+e\""]), "\"ctrl+shift+ctrl+e\" names ctrl twice");
    assert_refused(&keys(&["key = \"ctrl+a+b\""]), "holds two keys, a and b");
    assert_refused(&keys(&["key = \"ctrl+alt\""]), "\"ctrl+alt\" has no key");
    // One of Heronite's own shortcuts still loads (it never fires): a later
    // release that takes a key must not stop an installed extension.
    for own in
        ["ctrl+k", "ctrl+l", "ctrl+3", "ctrl+f", "ctrl+a", "ctrl+c", "ctrl+v", "ctrl+x", "ctrl+z", "ctrl+y", "shift+ctrl+z", "alt+f4"]
    {
        let m = parse(&keys(&[&format!("key = \"{own}\"")])).unwrap();
        assert!(crate::keybinding::reserved(&m.contributes.keybindings[0].key).is_some(), "{own}");
    }
    let unknown = format!("{MINIMAL}{COMMANDS}\n[[contributes.keybindings]]\ncommand = \"nope\"\nkey = \"ctrl+e\"\n");
    assert_refused(&unknown, "contributes.keybindings[0].command: \"nope\" names no command of contributes.commands (it has export, info)");
    let none = format!("{MINIMAL}\n[[contributes.keybindings]]\ncommand = \"export\"\nkey = \"ctrl+e\"\n");
    assert_refused(&none, "(it has none)");
    assert_refused(
        &keys(&["key = \"ctrl+shift+e\"", "key = \"shift+ctrl+e\""]),
        "contributes.keybindings.key: \"ctrl+shift+e\" is given twice",
    );
    assert_refused(&keys(&["key = \"ctrl+e\"\nwhen = \"game.installed\""]), "contributes.keybindings[0].when reads a game");
    assert_refused(&keys(&["key = \"ctrl+e\"\nlabel = \"x\""]), "unknown field");
    let rows: Vec<String> = (0..=16).map(|i| format!("key = \"ctrl+alt+{}\"", (b'a' + i) as char)).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    assert_refused(&keys(&rows), "contributes.keybindings lists more than 16 shortcuts");
    assert!(parse(&keys(&rows[..16])).is_ok(), "16 are allowed");
}

#[test]
fn a_search_has_a_label_and_a_keyword_of_its_own() {
    let search = |rows: &[&str]| {
        let mut text = MINIMAL.to_owned();
        for row in rows {
            text.push_str(&format!("\n[[contributes.search]]\n{row}\n"));
        }
        text
    };
    let wiki = "id = \"wiki\"\nlabel = \"Search the wiki\"\nkeyword = \"wiki\"";
    let m = parse(&search(&[&format!("{wiki}\nicon = \"search\"\nplaceholder = \"A page's name\"\nwhen = \"data.ready\"")])).unwrap();
    let s = &m.contributes.search[0];
    assert_eq!((s.id.as_str(), s.label.as_str(), s.keyword.as_str()), ("wiki", "Search the wiki", "wiki"));
    assert_eq!(
        (s.icon.as_deref(), s.placeholder.as_deref(), s.when.as_deref()),
        (Some("search"), Some("A page's name"), Some("data.ready"))
    );
    assert!(parse(&search(&[wiki, "id = \"notes\"\nlabel = \"Notes\"\nkeyword = \"my-notes2\""])).is_ok());

    assert_refused(
        &search(&["id = \"wiki page\"\nlabel = \"W\"\nkeyword = \"wiki\""]),
        "contributes.search.id: \"wiki page\" is not an id",
    );
    assert_refused(&search(&["id = \"wiki\"\nkeyword = \"wiki\""]), "missing field `label`");
    assert_refused(&search(&[&format!("id = \"wiki\"\nlabel = \"{}\"\nkeyword = \"wiki\"", "x".repeat(61))]), "longer than 60 characters");
    assert_refused(&search(&["id = \"wiki\"\nlabel = \"W\""]), "missing field `keyword`");
    assert_refused(&search(&["id = \"wiki\"\nlabel = \"W\"\nkeyword = \"w\""]), "contributes.search.wiki.keyword: \"w\" is not a keyword");
    assert_refused(&search(&["id = \"wiki\"\nlabel = \"W\"\nkeyword = \"abcdefghijklmnopq\""]), "is not a keyword");
    assert_refused(&search(&["id = \"wiki\"\nlabel = \"W\"\nkeyword = \"Wiki\""]), "\"Wiki\" is not a keyword");
    assert_refused(&search(&["id = \"wiki\"\nlabel = \"W\"\nkeyword = \"9wiki\""]), "\"9wiki\" is not a keyword");
    assert_refused(&search(&["id = \"wiki\"\nlabel = \"W\"\nkeyword = \"wiki_\""]), "\"wiki_\" is not a keyword");
    assert_refused(&search(&["id = \"wiki\"\nlabel = \"W\"\nkeyword = \"play\""]), "\"play\" is a word the command palette reads itself");
    assert_refused(&search(&[&format!("{wiki}\nicon = \"Big Icon\"")]), "contributes.search.wiki.icon");
    assert_refused(&search(&[&format!("{wiki}\nplaceholder = \"{}\"", "x".repeat(121))]), "placeholder is longer than 120 characters");
    assert_refused(&search(&[&format!("{wiki}\nwhen = \"game.installed\"")]), "contributes.search.wiki.when reads a game");
    assert_refused(
        &search(&[wiki, "id = \"wiki\"\nlabel = \"Other\"\nkeyword = \"other\""]),
        "contributes.search: \"wiki\" is given twice",
    );
    assert_refused(
        &search(&[wiki, "id = \"other\"\nlabel = \"Other\"\nkeyword = \"wiki\""]),
        "contributes.search.keyword: \"wiki\" is given twice",
    );
    assert_refused(&search(&[&format!("{wiki}\nshortcut = \"ctrl+w\"")]), "unknown field");
    let rows: Vec<String> = (0..=8).map(|i| format!("id = \"s{i}\"\nlabel = \"S{i}\"\nkeyword = \"s{i}\"")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    assert_refused(&search(&rows), "contributes.search lists more than 8 searches");
    assert!(parse(&search(&rows[..8])).is_ok(), "8 are allowed");
}

const VIEW_DATA: &str = r#"
[[data]]
key = "handheld"
scope = "game"
type = "enum"
values = ["verified", "playable", "unsupported"]

[[data]]
key = "coop"
scope = "game"
type = "bool"

[[data]]
key = "deal"
scope = "game"
type = "status"

[[data]]
key = "hours"
scope = "game"
type = "number"

[[data]]
key = "studio"
scope = "game"
type = "string"

[[data]]
key = "tint"
scope = "game"
type = "color"

[[data]]
key = "tags"
scope = "game"
type = "list"

[[data]]
key = "ready"
scope = "global"
type = "bool"
"#;

/// `MINIMAL` and its `[[data]]` keys, with an entry of `[[contributes.<kind>]]` per row.
fn views(kind: &str, rows: &[&str]) -> String {
    let mut text = format!("{MINIMAL}{VIEW_DATA}");
    for row in rows {
        text.push_str(&format!("\n[[contributes.{kind}]]\n{row}\n"));
    }
    text
}

#[test]
fn game_fields_use_the_extensions_own_game_data_in_either_native_section() {
    let fact = "id = \"time\"\nlabel = \"Hours\"\ntarget = \"game.quick_facts\"\nfrom = \"hours\"";
    let detail = "id = \"maker\"\nlabel = \"Studio\"\ntarget = \"game.details\"\nfrom = \"studio\"";
    let m = parse(&views("game_fields", &[fact, detail])).unwrap();
    assert!(m.contributes.widgets.is_empty());
    assert!(m.permissions.keys().is_empty());
    assert_eq!(m.contributes.game_fields[0].target, GameFieldTarget::QuickFacts);
    assert_eq!(m.contributes.game_fields[1].target, GameFieldTarget::Details);
    assert_eq!(
        serde_json::to_value(&m.contributes.game_fields[0]).unwrap(),
        serde_json::json!({"id":"time","label":"Hours","target":"game.quick_facts","from":"hours"})
    );
    let padded = fact.replace("Hours", "\\n Hours \\t");
    assert_eq!(parse(&views("game_fields", &[&padded])).unwrap().contributes.game_fields[0].label, "Hours");
    let base = parse(&views("game_fields", &[])).unwrap();
    assert!(base.contributes.game_fields.is_empty());
    assert!(!crate::permissions::PermissionDiff::between(&base, &m).needs_approval());
    let summary = crate::permissions::summary(&m);
    assert!(summary.iter().any(|i| i.key == "contributes.game_fields" && i.kind == crate::permissions::ItemKind::Contribution));
    for (key, why) in [
        ("ready", "scope is not game"),
        ("unknown", "names no [[data]] key"),
        ("other.hours", "names no [[data]] key"),
        ("tags", "list"),
        ("tint", "color"),
    ] {
        assert_refused(&views("game_fields", &[&fact.replace("hours", key)]), why);
    }
}

#[test]
fn game_fields_reject_invalid_rows_and_duplicate_ids_across_targets() {
    let row = "id = \"time\"\nlabel = \"Hours\"\ntarget = \"game.quick_facts\"\nfrom = \"hours\"";
    for (from, to, why) in [
        ("game.quick_facts", "game.overview", "unknown variant"),
        ("time", "bad id", "is not an id"),
        ("Hours", "  ", "label is empty"),
        ("Hours", "Two\\nlines", "line breaks"),
        ("from", "source", "unknown field"),
    ] {
        assert_refused(&views("game_fields", &[&row.replace(from, to)]), why);
    }
    let other = row.replace("time", "TIME").replace("game.quick_facts", "game.details");
    assert_refused(&views("game_fields", &[row, &other]), "is given twice");
    let rows: Vec<_> = (0..9).map(|i| row.replace("time", &format!("time{i}"))).collect();
    let rows: Vec<_> = rows.iter().map(String::as_str).collect();
    assert!(parse(&views("game_fields", &rows[..8])).is_ok());
    assert_refused(&views("game_fields", &rows), "more than 8");
}

#[test]
fn game_fields_opt_in_to_native_presentation_and_an_own_command() {
    let fact = r#"id = "time"
label = "Hours"
target = "game.quick_facts"
from = "hours"
icon = "dot"
tone = "success"
format = "grouped"
tooltip = "  Last checked  "
tooltip_from = "studio"
command = "inspect""#;
    let detail = r#"id = "offer"
label = "Offer"
target = "game.details"
from = "deal"
icon = "tag"
tone = "status"
tooltip_from = "studio"
command = "inspect""#;
    let text = views("game_fields", &[fact, detail]);
    assert_refused(&text, "names no command");
    let m = parse(&with(&text, "[[contributes.commands]]\nid = \"inspect\"\nlabel = \"Inspect\"")).unwrap();
    assert!(m.permissions.keys().is_empty());
    assert!(!m.contributes.commands[0].expose);
    let fields = serde_json::to_value(m.contributes.game_fields).unwrap();
    assert_eq!(fields[0]["tooltip"], "Last checked");
    assert_eq!(fields[0]["format"], "grouped");
    assert_eq!(fields[0]["tone"], "success");
    assert_eq!(fields[1]["tone"], "status");
    assert_eq!(fields[1]["command"], "inspect");
}

#[test]
fn game_fields_reject_unsafe_presentation_and_wrong_references() {
    let row = "id = \"time\"\nlabel = \"Hours\"\ntarget = \"game.details\"\nfrom = \"hours\"";
    let command = "[[contributes.commands]]\nid = \"inspect\"\nlabel = \"Inspect\"";
    let source = |key: &str, options: &str| with(&views("game_fields", &[&format!("{}\n{options}", row.replace("hours", key))]), command);
    for (key, options, why) in [
        ("hours", "icon = \"not-an-icon\"", "not a built-in icon"),
        ("hours", "icon = \"https://example.org/a.svg\"", "not a built-in icon"),
        ("hours", "icon = \"../image.svg\"", "not a built-in icon"),
        ("hours", "tone = \"#ff0000\"", "variant"),
        ("hours", "tone = \"status\"", "status key"),
        ("studio", "format = \"grouped\"", "number key"),
        ("coop", "format = \"grouped\"", "number key"),
        ("deal", "format = \"grouped\"", "number key"),
        ("hours", "format = \"%.2f\"", "variant"),
        ("hours", "tooltip = \"  \"", "tooltip is empty"),
        ("hours", "tooltip = \"two\\nlines\"", "line breaks"),
        ("hours", "tooltip = \"\\u202efoo\"", "formatting characters"),
        ("hours", "tooltip_from = \"other.studio\"", "tooltip_from"),
        ("hours", "tooltip_from = \"ready\"", "scope is not game"),
        ("hours", "tooltip_from = \"tags\"", "string key"),
        ("hours", "tooltip_from = \"hours\"", "string key"),
        ("hours", "command = \"other.inspect\"", "names no command"),
        ("hours", "command = \"inspect:other\"", "names no command"),
        ("hours", "command = \"INSPECT\"", "names no command"),
        ("hours", "command = \"inspect()\"", "names no command"),
        ("hours", "style = \"color:red\"", "unknown field"),
        ("hours", "url = \"https://example.org/\"", "unknown field"),
        ("hours", "args = { gameKey = \"another\" }", "unknown field"),
        ("hours", "on_click = \"doIt()\"", "unknown field"),
        ("hours", "shell = \"inspect\"", "unknown field"),
    ] {
        assert_refused(&source(key, options), why);
    }
    let tooltip = |n| source("hours", &format!("tooltip = \"{}\"", "時".repeat(n)));
    assert!(parse(&tooltip(120)).is_ok());
    assert_refused(&tooltip(121), "longer than 120");
}

#[test]
fn a_collection_shows_a_list_the_script_publishes() {
    let plan = "id = \"plan\"\nlabel = \"Backlog plan\"\nfrom = \"plan\"";
    let m = parse(&views("collections", &[&format!("{plan}\nicon = \"list\"\nwhen = \"data.ready\"")])).unwrap();
    let c = &m.contributes.collections[0];
    assert_eq!((c.id.as_str(), c.label.as_str(), c.from.as_str()), ("plan", "Backlog plan", "plan"));
    assert_eq!((c.icon.as_deref(), c.when.as_deref()), (Some("list"), Some("data.ready")));
    assert!(parse(&views("collections", &[plan, "id = \"sale\"\nlabel = \"On sale\"\nfrom = \"deals.today_1\""])).is_ok());

    assert_refused(&views("collections", &["id = \"plan\"\nfrom = \"plan\""]), "missing field `label`");
    assert_refused(&views("collections", &["id = \"plan\"\nlabel = \"P\""]), "missing field `from`");
    assert_refused(
        &views("collections", &["id = \"my plan\"\nlabel = \"P\"\nfrom = \"plan\""]),
        "contributes.collections.id: \"my plan\" is not an id",
    );
    assert_refused(
        &views("collections", &[&format!("id = \"plan\"\nlabel = \"{}\"\nfrom = \"plan\"", "x".repeat(41))]),
        "longer than 40 characters",
    );
    assert_refused(
        &views("collections", &["id = \"plan\"\nlabel = \"P\"\nfrom = \"Plan\""]),
        "contributes.collections.plan.from: \"Plan\" is not a list id",
    );
    assert_refused(&views("collections", &[&format!("id = \"plan\"\nlabel = \"P\"\nfrom = \"{}\"", "p".repeat(65))]), "is not a list id");
    assert_refused(&views("collections", &[&format!("{plan}\nicon = \"Big Icon\"")]), "contributes.collections.plan.icon");
    assert_refused(
        &views("collections", &[&format!("{plan}\nwhen = \"game.installed\"")]),
        "contributes.collections.plan.when reads a game",
    );
    assert_refused(&views("collections", &[plan, plan]), "contributes.collections: \"plan\" is given twice");
    assert_refused(&views("collections", &[&format!("{plan}\nsort = \"title\"")]), "unknown field");
    let rows: Vec<String> = (0..=16).map(|i| format!("id = \"c{i}\"\nlabel = \"C{i}\"\nfrom = \"c{i}\"")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    assert_refused(&views("collections", &rows), "contributes.collections lists more than 16 collections");
    assert!(parse(&views("collections", &rows[..16])).is_ok(), "16 are allowed");
}

#[test]
fn a_filter_reads_a_game_key_that_is_a_bool_an_enum_or_a_status() {
    for from in ["handheld", "coop", "deal"] {
        let m = parse(&views("filters", &[&format!("id = \"f\"\nlabel = \"F\"\nfrom = \"{from}\"")])).unwrap();
        assert_eq!(m.contributes.filters[0].from, from);
    }
    for (from, kind) in [("hours", "number"), ("studio", "string"), ("tint", "color"), ("tags", "list")] {
        assert_refused(
            &views("filters", &[&format!("id = \"f\"\nlabel = \"F\"\nfrom = \"{from}\"")]),
            &format!("contributes.filters.f.from: \"{from}\" is a [[data]] key of type {kind}; a filter takes a bool, enum or status key"),
        );
    }
    assert_refused(
        &views("filters", &["id = \"f\"\nlabel = \"F\"\nfrom = \"ready\""]),
        "contributes.filters.f.from: \"ready\" is a [[data]] key whose scope is not game",
    );
    assert_refused(&views("filters", &["id = \"f\"\nlabel = \"F\"\nfrom = \"nothing\""]), "\"nothing\" names no [[data]] key");
    assert_refused(&views("filters", &["id = \"f\"\nfrom = \"coop\""]), "missing field `label`");
    assert_refused(&views("filters", &["id = \"f\"\nlabel = \"F\"\nfrom = \"coop\"\nicon = \"star\""]), "unknown field");
    assert_refused(
        &views("filters", &["id = \"f\"\nlabel = \"F\"\nfrom = \"coop\"\nwhen = \"!game.installed\""]),
        "contributes.filters.f.when reads a game",
    );
    assert_refused(
        &views("filters", &["id = \"f\"\nlabel = \"F\"\nfrom = \"coop\"", "id = \"f\"\nlabel = \"G\"\nfrom = \"deal\""]),
        "contributes.filters: \"f\" is given twice",
    );
    let rows: Vec<String> = (0..=16).map(|i| format!("id = \"f{i}\"\nlabel = \"F{i}\"\nfrom = \"coop\"")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    assert_refused(&views("filters", &rows), "contributes.filters lists more than 16 filters");
}

#[test]
fn a_sort_order_reads_a_game_key_that_is_a_number_or_a_string() {
    for from in ["hours", "studio"] {
        let m = parse(&views("sorts", &[&format!("id = \"s\"\nlabel = \"S\"\nfrom = \"{from}\"\nwhen = \"data.ready\"")])).unwrap();
        assert_eq!((m.contributes.sorts[0].from.as_str(), m.contributes.sorts[0].when.as_deref()), (from, Some("data.ready")));
    }
    for (from, kind) in [("coop", "bool"), ("handheld", "enum"), ("deal", "status"), ("tint", "color"), ("tags", "list")] {
        assert_refused(
            &views("sorts", &[&format!("id = \"s\"\nlabel = \"S\"\nfrom = \"{from}\"")]),
            &format!("contributes.sorts.s.from: \"{from}\" is a [[data]] key of type {kind}; a sort order takes a number or string key"),
        );
    }
    assert_refused(&views("sorts", &["id = \"s\"\nlabel = \"S\"\nfrom = \"ready\""]), "whose scope is not game");
    assert_refused(
        &views("sorts", &[&format!("id = \"s\"\nlabel = \"{}\"\nfrom = \"hours\"", "x".repeat(41))]),
        "longer than 40 characters",
    );
    assert_refused(&views("sorts", &["id = \"s\"\nlabel = \"S\"\nfrom = \"hours\"\nwhen = \"game.favourite\""]), "reads a game");
    assert_refused(
        &views("sorts", &["id = \"s\"\nlabel = \"S\"\nfrom = \"hours\"", "id = \"s\"\nlabel = \"T\"\nfrom = \"studio\""]),
        "contributes.sorts: \"s\" is given twice",
    );
    assert_refused(&views("sorts", &["id = \"s\"\nlabel = \"S\"\nfrom = \"hours\"\ndescending = true"]), "unknown field");
    let rows: Vec<String> = (0..=16).map(|i| format!("id = \"s{i}\"\nlabel = \"S{i}\"\nfrom = \"hours\"")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    assert_refused(&views("sorts", &rows), "contributes.sorts lists more than 16 sorts");
    assert!(parse(&views("sorts", &rows[..16])).is_ok(), "16 are allowed");
}
