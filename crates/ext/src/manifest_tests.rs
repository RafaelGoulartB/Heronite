use std::time::Duration;

use super::*;
use crate::fixtures::{with, ANIKI_HELPER, APOLLO_SYNC, BACKLOGGD_STATUS, CUSTOM_IMPORTER};
use crate::schema::{ButtonVariant, FieldKind, OptionsSource, WellKnownFolder};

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

/// `base` with `from` replaced by `to` (which must be there).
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
fn custom_importer_parses() {
    let m = parse(CUSTOM_IMPORTER).unwrap();
    assert_eq!((m.id.as_str(), m.name.as_str(), m.version.to_string().as_str()), ("custom-importer", "Custom Importer", "1.0.0"));
    assert_eq!(m.memory, DEFAULT_MEMORY);
    assert_eq!(m.platforms, [Os::Linux, Os::Windows]);
    assert!(m.supports_current_os() || Os::current().is_none());
    assert_eq!(m.activation, [ActivationEvent::Command("import-game".into())]);
    let p = &m.permissions;
    assert_eq!(p.library.read, [LibraryReadScope::Games, LibraryReadScope::Paths]);
    assert_eq!(p.library.create, [LibraryCreateScope::Sideload]);
    assert_eq!(p.files.pick.len(), 2);
    assert_eq!(p.files.pick("source").unwrap().access, FileAccess::ReadTrash);
    assert_eq!(p.files.pick("storage").unwrap().kind, PickKind::Folder);
    assert!(p.network.hosts.is_empty());
    assert_eq!(m.contributes.library_add_menu[0].command, "import-game");

    let s = &m.settings;
    assert_eq!(s.fields.len(), 5);
    assert_eq!(
        s.field("source").unwrap().kind,
        FieldKind::Folder { pick: "source".into(), access: FileAccess::ReadTrash, suggested: None }
    );
    assert!(s.field("source").unwrap().validate.must_exist);
    let FieldKind::List { min, max, item } = &s.field("storage").unwrap().kind else { panic!() };
    assert_eq!((*min, *max), (1, 32));
    assert_eq!(item[0].validate.max_len, Some(40));
    assert!(item[0].validate.required);
    // A record's folder takes the pick named by its list.
    assert_eq!(item[1].kind, FieldKind::Folder { pick: "storage".into(), access: FileAccess::ReadWrite, suggested: None });
    assert_eq!(
        s.field("defaultStorage").unwrap().kind,
        FieldKind::Select { options: vec![], options_from: Some(OptionsSource::Setting("storage".into())) }
    );
    assert_eq!(s.field("openMetadata").unwrap().default, Some(serde_json::json!(true)));
    assert_eq!(s.field("namePattern").unwrap().validate.pattern.as_deref(), Some(r"^[^/\\]+$"));
    assert_eq!(m.permissions_json["files"]["pick"][0]["id"], "source");
}

#[test]
fn backloggd_status_parses() {
    let m = parse(BACKLOGGD_STATUS).unwrap();
    let net = &m.permissions.network;
    assert_eq!(net.hosts.iter().map(|h| h.text()).collect::<Vec<_>>(), ["backloggd.com", "www.backloggd.com"]);
    assert!(net.cookies);
    assert_eq!(net.rate.interval(), Duration::from_secs(2));
    assert_eq!(net.rate.text(), "1/2s");
    let login = &m.permissions.auth.web_login[0];
    assert_eq!((login.id.as_str(), login.session_for.as_str()), ("backloggd", "backloggd.com"));
    assert!(m.permissions.auth.secrets);
    assert_eq!(m.permissions.optional, ["auth.web_login.backloggd"]);
    assert!(m.permissions.is_optional("auth.web_login.backloggd"));
    assert_eq!(m.data.len(), 5);
    assert_eq!(m.data_key("played").unwrap().values.len(), 6);
    assert!(m.data_key("slug").unwrap().sync);
    assert_eq!(m.activation.len(), 5);
    assert!(m.activates_on(&ActivationEvent::Event("game.status_changed".into())));

    let menu = &m.contributes.game_menu;
    assert_eq!(menu.len(), 2);
    assert_eq!(menu[1].items.len(), 5);
    assert_eq!(menu[1].items[0].checked.as_deref(), Some("ext.backloggd-status.game.playing == true"));
    assert_eq!(menu[1].items[2].command.as_deref(), Some("setPlayed:completed"));

    let s = &m.settings;
    assert_eq!(s.pages.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["account", "mapping"]);
    assert_eq!(s.sections[0].page.as_deref(), Some("account"));
    let status = s.field("status").unwrap();
    assert_eq!(status.kind, FieldKind::Status { bind: "data:account".into() });
    assert_eq!(s.page_of(status), Some("account"), "through its section");
    let sign_in = s.field("signIn").unwrap();
    assert!(matches!(&sign_in.kind, FieldKind::Button { action, variant: ButtonVariant::Primary, confirm: None } if action == "signIn"));
    assert_eq!(sign_in.visible.as_deref(), Some("!ext.backloggd-status.signed_in"));
    let FieldKind::Table { rows_from, column } = &s.field("map").unwrap().kind else { panic!() };
    assert_eq!(*rows_from, OptionsSource::Statuses);
    assert_eq!(column.len(), 2);
    assert!(matches!(&s.field("pullNow").unwrap().kind, FieldKind::Button { confirm: Some(_), .. }));
    assert_eq!(s.field("help").unwrap().kind, FieldKind::Link { url: "https://backloggd.com/about".into() });
}

#[test]
fn aniki_helper_parses() {
    let m = parse(ANIKI_HELPER).unwrap();
    assert_eq!(m.main, "src/main.mjs");
    assert_eq!(m.memory, 64 * 1024 * 1024);
    assert_eq!(m.permissions.background, Some(BackgroundPermission { every: Duration::from_secs(3600), while_playing: false }));
    assert!(m.permissions.images.palette && m.permissions.ui.layout);
    assert_eq!(m.permissions.network.rate.interval(), Duration::from_millis(250));
    assert!(m.permissions.network.hosts[1].subdomains);
    assert_eq!(m.contributes.widgets[1].targets, [WidgetTarget::Focus, WidgetTarget::Drawer]);
    assert_eq!(m.contributes.card_badges[0].tone, Tone::Accent);
    assert_eq!(m.data_key("stats.month_h").unwrap().scope, DataScope::Global);
    let s = &m.settings;
    assert_eq!(s.pages.len(), 3);
    assert_eq!(s.field("rssUrl").unwrap().kind, FieldKind::Url { grants_host: true });
    assert_eq!(s.field("months").unwrap().kind, FieldKind::Number { min: Some(1.0), max: Some(24.0), step: Some(1.0) });
    assert_eq!(s.field("months").unwrap().default, Some(serde_json::json!(12)));
    assert_eq!(s.secret_keys(), ["steamKey"]);
    let FieldKind::Select { options, .. } = &s.field("accentFrom").unwrap().kind else { panic!() };
    assert_eq!(options[1].label.as_deref(), Some("Vibrant"));
    assert_eq!(s.field("about").unwrap().kind, FieldKind::Info);
}

#[test]
fn apollo_sync_local_origin_is_tied_to_its_setting() {
    let m = parse(APOLLO_SYNC).unwrap();
    let local = m.permissions.network.local.as_ref().unwrap();
    assert_eq!((local.origins_from.as_slice(), local.tls), (&["apolloUrl".to_owned()][..], TlsPolicy::PinFirstUse));
    assert_eq!(m.settings.field("apolloUrl").unwrap().kind, FieldKind::LocalOrigin);

    assert_refused(&edit(APOLLO_SYNC, r#"origins_from = ["apolloUrl"]"#, r#"origins_from = ["server"]"#), "no local-origin setting");
    assert_refused(
        &edit(APOLLO_SYNC, r#"local = { origins_from = ["apolloUrl"], tls = "pin-first-use" }"#, ""),
        "needs [permissions.network] local",
    );
    assert_refused(&edit(APOLLO_SYNC, r#"tls = "pin-first-use""#, r#"tls = "trust-anything""#), "unknown variant");
}

#[test]
fn a_minimal_manifest_has_defaults() {
    let m = parse(MINIMAL).unwrap();
    assert!(m.permissions == Permissions::default() && m.contributes.is_empty() && m.settings.is_empty());
    assert_eq!(m.permissions_json, serde_json::json!({}));
    assert!(m.activation.is_empty() && m.platforms.is_empty() && m.library.is_none());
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
        "[permissions.optional]\nlist = []\nall = true",
    ] {
        assert_refused(&with(MINIMAL, extra), "unknown field");
    }
    // An unknown scope is no permission either.
    assert_refused(&with(MINIMAL, "[permissions.library]\nread = [\"passwords\"]"), "unknown variant");
    assert_refused(
        &with(MINIMAL, "[permissions.files]\npick = [{ id = \"a\", kind = \"folder\", access = \"delete\", purpose = \"x\" }]"),
        "unknown variant",
    );
}

#[test]
fn the_computer_is_read_only_when_asked_for() {
    assert!(!parse(MINIMAL).unwrap().permissions.system.hardware);
    let m = parse(&with(MINIMAL, "[permissions.system]\nhardware = true")).unwrap();
    assert!(m.permissions.system.hardware);
    assert!(m.permissions.keys().contains(&"system.hardware".to_owned()));
    assert_eq!(m.permissions_json["system"], serde_json::json!({ "hardware": true }));
    // Optional only when it is asked for.
    assert_refused(&with(MINIMAL, "[permissions.optional]\nlist = [\"system.hardware\"]"), "names no permission");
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
fn menus_have_one_level_of_sub_items() {
    let nested = edit(
        BACKLOGGD_STATUS,
        r#"{ id = "refresh", label = "Refresh status", command = "refreshOne" },"#,
        r#"{ id = "played", label = "Played", items = [{ id = "p", label = "P", command = "p" }] },"#,
    );
    assert_refused(&nested, "one level of sub-items");
    assert_refused(&with(MINIMAL, "[contributes]\ngame_menu = [{ id = \"a\", label = \"A\" }]"), "needs a command or items");
    assert_refused(
        &with(MINIMAL, "[contributes]\ngame_menu = [{ id = \"a\", label = \"A\", command = \"x\", items = [{ id = \"b\", label = \"B\", command = \"b\" }] }]"),
        "not both",
    );
    assert_refused(
        &with(
            MINIMAL,
            "[contributes]\ngame_menu = [{ id = \"a\", label = \"A\", command = \"x\" }, { id = \"A\", label = \"B\", command = \"y\" }]",
        ),
        "given twice",
    );
}

#[test]
fn settings_lists_do_not_nest() {
    let nested = edit(
        CUSTOM_IMPORTER,
        "  [[settings.item]]\n  key = \"name\"\n  label = \"Name\"\n  type = \"text\"",
        "  [[settings.item]]\n  key = \"name\"\n  label = \"Name\"\n  type = \"list\"",
    );
    assert_refused(&nested, "no lists in lists");
    let table_in_list = edit(
        CUSTOM_IMPORTER,
        "  [[settings.item]]\n  key = \"name\"\n  label = \"Name\"\n  type = \"text\"\n  validate = { required = true, maxLen = 40 }",
        "  [[settings.item]]\n  key = \"name\"\n  label = \"Name\"\n  type = \"table\"\n  rows_from = \"heronite:statuses\"",
    );
    assert_refused(&table_in_list, "no lists in lists");
    let column = edit(
        BACKLOGGD_STATUS,
        "  key = \"played\"\n  label = \"Played\"\n  type = \"select\"",
        "  key = \"played\"\n  label = \"Played\"\n  type = \"folder\"",
    );
    assert_refused(&column, "a table's column is");
}

#[test]
fn bad_patterns_are_refused() {
    for bad in ["(", "a{2,1}", "(?=x)y", "(?<=x)y", r"\1", "[z-a]"] {
        let text = edit(CUSTOM_IMPORTER, r#"pattern = "^[^/\\\\]+$""#, &format!("pattern = {}", toml::Value::String(bad.into())));
        assert_refused(&text, "not a regular expression");
    }
    let long = edit(CUSTOM_IMPORTER, r#"pattern = "^[^/\\\\]+$""#, &format!("pattern = \"{}\"", "a".repeat(201)));
    assert_refused(&long, "1 to 200 characters");
    let deep = edit(CUSTOM_IMPORTER, r#"pattern = "^[^/\\\\]+$""#, &format!("pattern = \"{}a{}\"", "(".repeat(20), ")".repeat(20)));
    assert_refused(&deep, "not a regular expression");
    // A pattern on a switch does not apply.
    let on_switch =
        edit(CUSTOM_IMPORTER, "type = \"switch\"\ndefault = true", "type = \"switch\"\ndefault = true\nvalidate = { pattern = \"a\" }");
    assert_refused(&on_switch, "does not apply to a switch field");
}

#[test]
fn settings_are_checked_against_their_type() {
    // A key that belongs to another type.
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
    // Secrets have no default.
    assert_refused(
        &edit(ANIKI_HELPER, "label = \"Steam Web API key\"", "label = \"Steam Web API key\"\ndefault = \"x\""),
        "default does not apply",
    );
    // A folder must be a declared pick, with no more access than it.
    assert_refused(
        &edit(CUSTOM_IMPORTER, "key = \"source\"\nlabel", "key = \"downloads\"\nlabel"),
        "declare it in [permissions.files] pick",
    );
    assert_refused(&edit(CUSTOM_IMPORTER, "access = \"read+trash\"\nvalidate", "access = \"read-write\"\nvalidate"), "more than pick");
    // A link goes to the homepage's host or a declared host.
    assert_refused(&edit(BACKLOGGD_STATUS, "url = \"https://backloggd.com/about\"", "url = \"https://evil.example/\""), "must be https");
    // Two keys alike.
    assert_refused(&edit(CUSTOM_IMPORTER, "key = \"openMetadata\"", "key = \"source\""), "given twice");
    // An unknown section or page.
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
fn pages_need_the_table_form() {
    let text = with(
        MINIMAL,
        "[[settings]]\nkey = \"a\"\nlabel = \"A\"\ntype = \"switch\"\n[[settings.pages]]\nid = \"general\"\nlabel = \"General\"",
    );
    assert_refused(&text, "[[settings.fields]]");
}

#[test]
fn the_top_level_is_checked() {
    assert!(matches!(parse(&edit(MINIMAL, "api = 1", "api = 2")), Err(ExtError::NewerApi(2))));
    assert_refused(&edit(MINIMAL, "api = 1", "api = \"1\""), "api must be");
    assert_refused(&edit(MINIMAL, "api = 1\n", ""), "api is missing");
    assert_refused(&edit(MINIMAL, "id = \"minimal\"", "id = \"Minimal\""), "lowercase letters");
    assert_refused(&edit(MINIMAL, "name = \"Minimal\"", &format!("name = \"{}\"", "x".repeat(41))), "longer than 40");
    assert_refused(&edit(MINIMAL, "name = \"Minimal\"", "name = \"Two\\nlines\""), "line breaks");
    assert_refused(&edit(MINIMAL, "version = \"0.1.0\"", "version = \"1.0\""), "version");
    assert_refused(&edit(MINIMAL, "main = \"main.js\"", "main = \"main.ts\""), ".js or .mjs");
    assert_refused(&edit(MINIMAL, "main = \"main.js\"", "main = \"../main.js\""), "not a path inside");
    assert_refused(&with(MINIMAL, "memory = \"256MB\""), "memory must be");
    assert_refused(&with(MINIMAL, "memory = \"lots\""), "memory must be");
    assert_eq!(parse(&with(MINIMAL, "memory = 48")).unwrap().memory, 48 * 1024 * 1024);
    assert_refused(&with(MINIMAL, "homepage = \"http://example.org\""), "https");
    assert_refused(&with(MINIMAL, &format!("description = \"{}\"", "x".repeat(301))), "longer than 300");
    assert_refused(&with(MINIMAL, "[activation]\non = [\"boot\"]"), "is not startup");
    assert_refused(&with(MINIMAL, "[activation]\non = [\"uri\"]"), "[contributes] uri");
    assert_refused(&with(MINIMAL, "[activation]\non = [\"event:Bad Name\"]"), "not an event");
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
    // A store needs both its permission and its table.
    assert_refused(&with(MINIMAL, "[permissions.library]\nstore = true"), "needs a [library] table");
    assert_refused(&with(MINIMAL, "[library]\nstore = \"itch\"\nname = \"itch.io\""), "store is not true");
    let store = parse(&with(
        MINIMAL,
        "[permissions.library]\nstore = true\n[library]\nstore = \"itch\"\nname = \"itch.io\"\ninstall = [\"download\", \"handoff\"]",
    ))
    .unwrap();
    assert_eq!(store.library.as_ref().unwrap().playtime, PlaytimePolicy::Raise);
    // A badge reads a game's data key.
    assert_refused(&edit(ANIKI_HELPER, "from = \"has_update\"", "from = \"news\""), "scope is not game");
    assert_refused(&edit(ANIKI_HELPER, "from = \"has_update\"", "from = \"nothing\""), "names no [[data]] key");
    assert_refused(&with(MINIMAL, "[[data]]\nkey = \"mood\"\nscope = \"game\"\ntype = \"enum\""), "an enum lists");
}

#[test]
fn rates_and_durations_read_back() {
    for (text, interval) in [("2/s", 500), ("30/min", 2000), ("1/2s", 2000), ("1/5m", 300_000), ("100/h", 36_000)] {
        let rate = Rate::parse(text).unwrap();
        assert_eq!(rate.interval(), Duration::from_millis(interval), "{text}");
        assert_eq!(Rate::parse(&rate.text()).unwrap(), rate, "{text}");
    }
    assert_eq!(parse_duration("1h30m"), Some(Duration::from_secs(5400)));
    assert_eq!(parse_duration("2d"), Some(Duration::from_secs(172_800)));
    assert_eq!(parse_duration("15"), None);
    assert_eq!(parse_duration(""), None);
}

#[test]
fn a_console_shelf_id_is_lowercase_like_its_published_list() {
    let shelf = |id: &str| {
        with(ANIKI_HELPER, "").replacen("console_shelves = [{ id = \"suggested\"", &format!("console_shelves = [{{ id = \"{id}\""), 1)
    };
    assert!(parse(&shelf("suggested")).is_ok());
    assert!(parse(&shelf("play-next_2")).is_ok());
    assert_refused(&shelf("PlayNext"), "a shelf id is lowercase");
    // What a shelf is named is a list `publish_list` takes.
    let store = crate::data_store::ExtDataStore::new();
    store.register_manifest(&parse(&shelf("play-next_2")).unwrap());
    assert!(store.publish_list("aniki-helper", "play-next_2", vec!["g".into()]).is_ok());
}

#[test]
fn a_status_setting_binds_to_a_declared_global_status_key() {
    let m = parse(BACKLOGGD_STATUS).unwrap();
    assert_eq!(m.data_key("account").unwrap().kind, DataType::Status);
    assert_refused(&edit(BACKLOGGD_STATUS, "bind = \"data:account\"", "bind = \"data:nobody\""), "names no [[data]] key");
    assert_refused(&edit(BACKLOGGD_STATUS, "bind = \"data:account\"", "bind = \"data:slug\""), "scope = \"global\"");
    assert_refused(&edit(BACKLOGGD_STATUS, "bind = \"data:account\"", "bind = \"data:played\""), "scope = \"global\"");
    // A string key is a banner of text only.
    let string = edit(
        BACKLOGGD_STATUS,
        "key = \"account\"\nscope = \"global\"\ntype = \"status\"",
        "key = \"account\"\nscope = \"global\"\ntype = \"string\"",
    );
    assert!(parse(&string).is_ok());
    let number = edit(
        BACKLOGGD_STATUS,
        "key = \"account\"\nscope = \"global\"\ntype = \"status\"",
        "key = \"account\"\nscope = \"global\"\ntype = \"number\"",
    );
    assert_refused(&number, "type status");
}

#[test]
fn a_status_value_is_a_tone_and_a_line_of_text() {
    use serde_json::json;
    let store = crate::data_store::ExtDataStore::new();
    store.register_manifest(&parse(BACKLOGGD_STATUS).unwrap());
    let set = |v: serde_json::Value| store.set_global("backloggd-status", "account", v);
    assert!(set(json!({ "tone": "success", "text": "Signed in as rafa" })).is_ok());
    assert!(set(json!({ "text": "No tone is neutral" })).is_ok());
    for bad in [
        json!("text only"),
        json!({ "tone": "purple", "text": "x" }),
        json!({ "tone": "info" , "text": "a\nb" }),
        json!({ "tone": "info" }),
        json!({ "tone": "info", "text": "x", "icon": "star" }),
        json!({ "tone": 3, "text": "x" }),
        json!({ "text": "x".repeat(201) }),
    ] {
        assert!(set(bad.clone()).is_err(), "{bad}");
    }
    assert_eq!(store.snapshot().get_global("backloggd-status", "account"), Some(&json!({ "text": "No tone is neutral" })));
}

#[test]
fn a_badge_needs_no_expose() {
    // `has_update` of aniki-helper is not exposed to themes, and its badge shows.
    let m = parse(ANIKI_HELPER).unwrap();
    assert!(!m.data_key("has_update").unwrap().expose);
    let store = crate::data_store::ExtDataStore::new();
    store.register_manifest(&m);
    store.set_game("aniki-helper", "g", "has_update", serde_json::json!(true)).unwrap();
    assert_eq!(store.snapshot().card_badges("g")[0].text, "Updated");
}

const SOURCE_PICK: &str = r#"{ id = "source", kind = "folder", access = "read+trash","#;
const SOURCE_SETTING: &str = "type = \"folder\"\naccess = \"read+trash\"";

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

    // A file setting cannot hold the folder such a pick grants.
    let setting = "\n[[settings]]\nkey = \"exe\"\nlabel = \"Game\"\ntype = \"file\"\n";
    let text = format!("{}{setting}", edit(CUSTOM_IMPORTER, "pick = [", &format!("pick = [\n  {exe}")));
    assert_refused(&text, "a file setting cannot hold");
}

#[test]
fn a_folder_setting_may_suggest_a_well_known_folder() {
    let m = parse(&edit(CUSTOM_IMPORTER, SOURCE_SETTING, &format!("{SOURCE_SETTING}\ndefault = \"downloads\""))).unwrap();
    let field = m.settings.field("source").unwrap();
    let FieldKind::Folder { suggested, .. } = &field.kind else { panic!("{:?}", field.kind) };
    assert_eq!(*suggested, Some(WellKnownFolder::Downloads));
    assert_eq!(field.default, None, "a suggestion is not a value the script reads");
    for f in WellKnownFolder::ALL {
        assert_eq!(WellKnownFolder::parse(f.name()), Some(f));
    }
    // A path, another name, another type: refused.
    for bad in ["\"/home/me/Downloads\"", "\"~/Downloads\"", "\"Downloads\"", "\"music\"", "3", "true"] {
        assert_refused(&edit(CUSTOM_IMPORTER, SOURCE_SETTING, &format!("{SOURCE_SETTING}\ndefault = {bad}")), "default");
    }
    // Only a top-level folder field suggests one.
    let item = "type = \"folder\"\n  access = \"read-write\"";
    assert_refused(&edit(CUSTOM_IMPORTER, item, &format!("{item}\n  default = \"documents\"")), "only a top-level folder field");
}
