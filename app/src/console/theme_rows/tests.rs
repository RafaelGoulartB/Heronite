use heronite_data::console_theme::{presets, ConsolePrefs, Layout, MAX_TABS};

use super::*;
use crate::console::Pad;

fn data() -> Data {
    Data {
        facts: Facts {
            statuses: vec![("playing".into(), "Playing".into())],
            categories: vec!["Co-op".into()],
            smart: vec![("g1".into(), "Unplayed".into())],
            platforms: vec!["PC".into(), "PlayStation 2".into()],
            stores: vec!["Steam".into()],
            genres: vec!["Adventure".into()],
        },
        saved: Vec::new(),
        installed: Vec::new(),
    }
}

fn change(prefs: &mut ConsolePrefs, id: &str, value: Value) -> bool {
    run(prefs, &Command::changed(id, value), &data())
}

fn choice(index: usize) -> Value {
    Value::Choice { options: Vec::new(), index }
}

/// The prefs of a machine on Classic (two tabs, shelves and a grid).
fn classic() -> ConsolePrefs {
    ConsolePrefs { theme: presets::classic(), based_on: "classic".into(), ..ConsolePrefs::default() }
}

fn rows_of(prefs: &ConsolePrefs, card: Card) -> Vec<Row> {
    let d = data();
    rows(card, &Ctx { prefs, data: &d })
}

#[test]
fn toggles_choices_and_numbers_write_the_theme() {
    let mut p = ConsolePrefs::default();
    assert!(change(&mut p, "nav.wrap", Value::Toggle(true)));
    assert!(p.theme.nav.wrap);
    assert!(change(&mut p, "interface.clock", choice(2)));
    assert_eq!(p.theme.interface.clock, heronite_data::console_theme::Clock::Off);
    let n = Value::Number { value: 200, min: 80, max: 140, step: 5, suffix: "%" };
    assert!(change(&mut p, "interface.scale", n));
    assert_eq!(p.theme.interface.scale, 140, "clamped");
    assert!(!change(&mut p, "interface.clock", choice(2)), "same value changes nothing");
    assert!(!change(&mut p, "interface.clock", choice(99)), "out of range is ignored");
}

#[test]
fn physical_media_logos_are_opt_in_across_theme_changes() {
    let mut p = ConsolePrefs::default();
    let row = rows_of(&p, Card::Appearance).into_iter().find(|r| r.id == "appearance.physical_media_logos").unwrap();
    assert!(matches!(row.value, Value::Toggle(false)));
    assert!(change(&mut p, &row.id, Value::Toggle(true)));
    assert!(run(&mut p, &Command::new("theme.use", Arg::Pick("cinema".into())), &data()));
    assert!(p.show_physical_media_logos);
    assert!(!is_edited(&p, &Data::default()));
}

#[test]
fn startup_options_live_in_the_prefs_not_the_theme() {
    let mut p = ConsolePrefs::default();
    assert!(change(&mut p, "startup.open_in", choice(1)));
    assert_eq!(p.open_in, heronite_data::console_theme::OpenIn::Console);
    assert!(change(&mut p, "startup.idle", choice(2)));
    assert_eq!(p.idle, heronite_data::console_theme::Idle::Dim);
    assert!(p.fullscreen, "on by default");
    assert!(change(&mut p, "startup.fullscreen", Value::Toggle(false)));
    assert!(!p.fullscreen);
}

#[test]
fn tabs_stay_between_one_and_four() {
    let mut p = ConsolePrefs::default();
    let add = Command::new("tab.add", Arg::Press);
    for _ in 0..10 {
        run(&mut p, &add, &data());
    }
    assert_eq!(p.theme.tabs.len(), MAX_TABS);
    let layouts: Vec<Layout> = p.theme.tabs.iter().map(|t| t.layout).collect();
    let mut unique = layouts.clone();
    unique.dedup();
    assert_eq!(unique.len(), layouts.len(), "new tabs take layouts not used yet");
    for _ in 0..10 {
        run(&mut p, &Command::new("tab.0.remove", Arg::Press), &data());
    }
    assert_eq!(p.theme.tabs.len(), 1);
    assert!(rows_of(&p, Card::Tabs).iter().all(|r| !r.id.ends_with(".remove")), "the last tab cannot be removed");
}

#[test]
fn a_tab_follows_its_layout_name_until_renamed() {
    let mut p = classic();
    run(&mut p, &Command::new("tab.1.name", Arg::Text("Games".into())), &data());
    change(&mut p, "tab.1.layout", choice(5));
    assert_eq!(p.theme.tabs[1].layout, Layout::Wheel);
    assert_eq!(p.theme.tabs[1].name, "Games");
    run(&mut p, &Command::new("tab.add", Arg::Press), &data());
    let added = p.theme.tabs.len() - 1;
    let name = p.theme.tabs[added].name.clone();
    assert_eq!(name, tr(layout_name(p.theme.tabs[added].layout)));
    change(&mut p, &format!("tab.{added}.layout"), choice(2));
    assert_eq!(p.theme.tabs[added].name, "Cinema", "a tab named after its layout follows it");
}

#[test]
fn a_tab_source_comes_from_the_library() {
    let mut p = ConsolePrefs::default();
    let options = source_options(&data().facts, "all");
    let at = options.iter().position(|(v, _)| v == "status:playing").unwrap();
    change(&mut p, "tab.0.source", choice(at));
    assert_eq!(p.theme.tabs[0].source, "status:playing");
    assert!(options.iter().any(|(v, _)| v == "category:Co-op" && v != "all"));
    let odd = source_options(&data().facts, "store:Itch");
    assert_eq!(odd.last().unwrap().0, "store:Itch", "an unknown source is kept");
}

#[test]
fn shelves_toggle_move_remove_and_add() {
    let mut p = ConsolePrefs::default();
    let first = p.theme.shelves[0].kind.clone();
    let second = p.theme.shelves[1].kind.clone();
    run(&mut p, &Command::new("shelf.0", Arg::Move(1)), &data());
    assert_eq!((p.theme.shelves[0].kind.as_str(), p.theme.shelves[1].kind.as_str()), (second.as_str(), first.as_str()));
    assert!(!run(&mut p, &Command::new("shelf.0", Arg::Move(-1)), &data()), "already first");
    change(&mut p, "shelf.0", Value::Toggle(false));
    assert!(!p.theme.shelves[0].on);
    let n = p.theme.shelves.len();
    run(&mut p, &Command::new("shelf.0", Arg::Remove), &data());
    assert_eq!(p.theme.shelves.len(), n - 1);
    run(&mut p, &Command::new("shelf.add", Arg::Pick("genre:Adventure".into())), &data());
    run(&mut p, &Command::new("shelf.add", Arg::Pick("genre:Adventure".into())), &data());
    assert_eq!(p.theme.shelves.iter().filter(|s| s.kind == "genre:Adventure").count(), 1);
    run(&mut p, &Command::new("shelf.0", Arg::Text("  Mine  ".into())), &data());
    assert_eq!(p.theme.shelves[0].title, "Mine");
}

#[test]
fn only_missing_shelf_kinds_are_offered() {
    let p = ConsolePrefs::default();
    let d = data();
    let kinds: Vec<String> = addable_kinds(&Ctx { prefs: &p, data: &d }).into_iter().map(|(_, k, _)| k).collect();
    assert!(!kinds.contains(&"recent".to_string()), "already in the theme");
    assert!(!kinds.contains(&"random".to_string()), "switched off is still in the theme");
    let mut fewer = ConsolePrefs::default();
    fewer.theme.shelves.retain(|s| s.kind != "random");
    let again: Vec<String> = addable_kinds(&Ctx { prefs: &fewer, data: &d }).into_iter().map(|(_, k, _)| k).collect();
    assert!(again.contains(&"random".to_string()));
    assert!(kinds.contains(&"platform:PlayStation 2".to_string()));
    assert!(kinds.contains(&"genre:Adventure".to_string()));
    assert!(!kinds.contains(&"statuses".to_string()), "the default shelves have it");
    assert!(kinds.contains(&"status:playing".to_string()), "a single status can still be added on its own");
}

#[test]
fn locked_menu_items_cannot_be_hidden() {
    let mut p = ConsolePrefs::default();
    let at = |p: &ConsolePrefs, item: &str| p.theme.menu.items.iter().position(|m| m.item == item).unwrap();
    let settings = at(&p, "settings");
    change(&mut p, &format!("menu.{settings}"), Value::Toggle(false));
    assert!(p.theme.menu.items[settings].on);
    let stats = at(&p, "statistics");
    change(&mut p, &format!("menu.{stats}"), Value::Toggle(false));
    assert!(!p.theme.menu.items[stats].on);
    let row = rows_of(&p, Card::Menu).into_iter().find(|r| r.id.as_ref() == format!("menu.{settings}")).unwrap();
    assert!(!row.enabled);
}

#[test]
fn the_accent_is_named_or_custom() {
    let mut p = ConsolePrefs::default();
    change(&mut p, "interface.accent", choice(3));
    assert_eq!(p.theme.interface.accent, "green");
    assert!(rows_of(&p, Card::Interface).iter().all(|r| r.id.as_ref() != "interface.accent_hex"));
    change(&mut p, "interface.accent", choice(7));
    assert_eq!(p.theme.interface.accent, "#a5dceb");
    assert!(rows_of(&p, Card::Interface).iter().any(|r| r.id.as_ref() == "interface.accent_hex"));
    run(&mut p, &Command::new("interface.accent_hex", Arg::Text("FF8800".into())), &data());
    assert_eq!(p.theme.interface.accent, "#ff8800");
    run(&mut p, &Command::new("interface.accent_hex", Arg::Text("nope".into())), &data());
    assert_eq!(p.theme.interface.accent, "#ff8800");
}

#[test]
fn colours_take_hex_or_empty() {
    assert_eq!(normalize_colour(" #ABCDEF "), Some("#abcdef".into()));
    assert_eq!(normalize_colour(""), Some(String::new()));
    assert_eq!(normalize_colour("12345"), None);
    let mut p = ConsolePrefs::default();
    run(&mut p, &Command::new("colors.panel", Arg::Text("101820".into())), &data());
    assert_eq!(p.theme.colors.panel, "#101820");
    run(&mut p, &Command::new("colors.panel", Arg::Text("blue".into())), &data());
    assert_eq!(p.theme.colors.panel, "#101820", "not a colour: kept");
    run(&mut p, &Command::new("colors.panel", Arg::Text("".into())), &data());
    assert_eq!(p.theme.colors.panel, "");
}

#[test]
fn layout_options_wait_for_a_tab_that_uses_them() {
    let mut p = classic();
    let row = |p: &ConsolePrefs, id: &str| rows_of(p, Card::Layouts).into_iter().find(|r| r.id.as_ref() == id).unwrap();
    assert!(row(&p, "layouts.jump_letters").enabled, "Classic has a grid");
    assert!(!row(&p, "layouts.grid_panel_art").enabled, "needs the right-hand panel");
    assert!(change(&mut p, "layouts.grid_panel", choice(1)));
    assert!(row(&p, "layouts.grid_panel_art").enabled);
    assert!(change(&mut p, "layouts.grid_panel_art", choice(1)));
    assert_eq!(p.theme.layouts.grid_panel_art, GridPanelArt::Wide);
    assert!(!row(&p, "layouts.dashboard.week").enabled);
    change(&mut p, "tab.0.layout", choice(3));
    assert!(row(&p, "layouts.dashboard.week").enabled);
    assert!(applies("layouts.dashboard.week", &p.theme));
    assert!(!applies("layouts.carousel_reflect", &p.theme));
    assert!(applies("nav.wrap", &p.theme));
    // Spotlight's sections are also the Showcase game page's (Minimal has no Spotlight tab).
    let minimal = presets::minimal();
    assert!(applies("layouts.spotlight_sections.media", &minimal));
    assert!(!applies("layouts.spotlight_cards", &minimal));
    let classic = presets::classic();
    assert!(!applies("layouts.spotlight_sections.media", &classic));
}

#[test]
fn a_theme_is_edited_when_it_differs_from_its_base() {
    // A new machine starts on Minimal, listed first, unedited.
    let mut p = ConsolePrefs::default();
    assert_eq!((p.theme.id.as_str(), p.based_on.as_str()), ("minimal", "minimal"));
    assert_eq!(theme_list(&Data::default())[0].0, "minimal");
    assert!(!is_edited(&p, &Data::default()));
    change(&mut p, "nav.wrap", Value::Toggle(true));
    assert!(is_edited(&p, &Data::default()));
    let row = rows_of(&p, Card::Theme).into_iter().find(|r| r.id.as_ref() == "theme.use").unwrap();
    match row.value {
        Value::Choice { options, index } => assert_eq!(index, options.len() - 1, "shows Customised"),
        v => panic!("{v:?}"),
    }
}

#[test]
fn picking_a_theme_replaces_the_theme_and_its_base() {
    let mut p = ConsolePrefs::default();
    let list = theme_list(&Data::default());
    let at = list.iter().position(|(id, _)| id == "cinema").unwrap();
    assert!(change(&mut p, "theme.use", choice(at)));
    assert_eq!(p.based_on, "cinema");
    assert_eq!(p.theme, presets::cinema());
    assert!(!is_edited(&p, &Data::default()));
    assert!(run(&mut p, &Command::new("theme.reset", Arg::Press), &data()));
    assert_eq!(p.theme, presets::minimal());
    assert_eq!(p.based_on, "minimal");
}

#[test]
fn saved_themes_get_save_rename_and_delete_rows() {
    let mut saved = presets::pulse();
    saved.id = "mine".into();
    saved.name = "Mine".into();
    let d = Data { saved: vec![saved.clone()], ..Default::default() };
    let mut p = ConsolePrefs { theme: saved.clone(), based_on: "mine".into(), ..Default::default() };
    let ids = |p: &ConsolePrefs| rows(Card::Theme, &Ctx { prefs: p, data: &d }).into_iter().map(|r| r.id.to_string()).collect::<Vec<_>>();
    let has = |ids: &[String], id: &str| ids.iter().any(|i| i == id);
    let now = ids(&p);
    assert!(has(&now, "theme.rename") && has(&now, "theme.delete"));
    assert!(!has(&now, "theme.save"), "nothing to save yet");
    p.theme.nav.wrap = true;
    assert!(has(&ids(&p), "theme.save"));
    let plain = ids(&ConsolePrefs::default());
    assert!(!has(&plain, "theme.rename") && !has(&plain, "theme.delete"));
}

#[test]
fn activating_rows_asks_for_the_right_thing() {
    let p = classic();
    let d = data();
    let cx = Ctx { prefs: &p, data: &d };
    assert!(matches!(activate("tab.0.name", &cx), Step::Text { initial, .. } if initial == "Home"));
    assert!(matches!(activate("colors.text", &cx), Step::Text { .. }));
    assert!(matches!(activate("background.image", &cx), Step::File { .. }));
    assert!(matches!(activate("shelf.add", &cx), Step::Pick { .. }));
    assert!(matches!(activate("tab.add", &cx), Step::Run(_)));
    assert!(matches!(activate("theme.delete", &cx), Step::Confirm { .. }));
    assert!(matches!(activate("theme.export", &cx), Step::Store(StoreOp::Export)));
    assert!(matches!(activate("nav.wrap", &cx), Step::Nothing));
}

#[test]
fn rows_have_unique_ids() {
    let p = ConsolePrefs::default();
    let d = data();
    let ids: Vec<String> = all_rows(&Ctx { prefs: &p, data: &d }).into_iter().map(|r| r.id.to_string()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), ids.len());
    for g in 0..PANEL.len() {
        assert!(!group_rows(g, &Ctx { prefs: &p, data: &d }).is_empty());
    }
}

#[test]
fn shifting_stops_at_the_ends() {
    let mut v = vec![1, 2, 3];
    assert_eq!(shift(&mut v, 0, -1), None);
    assert_eq!(shift(&mut v, 2, 1), None);
    assert_eq!(shift(&mut v, 0, 1), Some(1));
    assert_eq!(v, [2, 1, 3]);
}

#[test]
fn extra_pads_move_and_remove() {
    let mut st = ThemeState {
        prefs: ConsolePrefs::default(),
        data: data(),
        notice: None,
        moving: false,
        undo: Vec::new(),
        redo: Vec::new(),
        last_change: None,
    };
    assert!(matches!(extra_pad(&mut st, Pad::X, Some("nav.wrap")), Extra::Pass));
    assert!(matches!(extra_pad(&mut st, Pad::X, Some("shelf.2")), Extra::Handled));
    assert!(st.moving);
    assert!(matches!(extra_pad(&mut st, Pad::Down, Some("shelf.2")), Extra::Run(c, 1) if c.arg == Arg::Move(1)));
    assert!(matches!(extra_pad(&mut st, Pad::B, Some("shelf.3")), Extra::Handled));
    assert!(!st.moving);
    assert!(matches!(extra_pad(&mut st, Pad::LT, Some("shelf.3")), Extra::Run(c, 0) if c.arg == Arg::Remove));
    assert!(matches!(extra_pad(&mut st, Pad::LT, Some("menu.3")), Extra::Pass));
}

#[test]
fn export_names_follow_the_id() {
    assert_eq!(export_name(&presets::cinema()), "cinema.heronite-theme.json");
    let mut t = presets::cinema();
    t.id.clear();
    t.name = "My Look!".into();
    assert_eq!(export_name(&t), "my-look.heronite-theme.json");
}

#[test]
fn an_installed_theme_is_listed_and_picked_by_its_package_key() {
    let mut theme = presets::cinema();
    theme.id = "night-shelf".into();
    theme.name = "Night Shelf".into();
    let look = InstalledLook {
        theme: theme.clone(),
        version: "1.0.0".into(),
        dir: PathBuf::from("/data/extensions/console-themes/night-shelf"),
        preview: PathBuf::from("/data/extensions/console-themes/night-shelf/preview.webp"),
        list: None,
    };
    // A saved theme with the same id stays its own.
    let mut mine = presets::pulse();
    mine.id = "night-shelf".into();
    mine.name = "Mine".into();
    let data = Data { installed: vec![look], saved: vec![mine.clone()], ..data() };
    let list = theme_list(&data);
    let keys: Vec<&str> = list.iter().map(|(k, _)| k.as_str()).collect();
    let (pkg, own) =
        (keys.iter().position(|k| *k == "package:night-shelf").unwrap(), keys.iter().position(|k| *k == "night-shelf").unwrap());
    assert!(pkg > keys.iter().position(|k| *k == "living-room").unwrap() && own > pkg, "presets, installed, saved: {keys:?}");
    let mut p = classic();
    assert!(run(&mut p, &Command::new("theme.use", Arg::Pick("package:night-shelf".into())), &data));
    assert_eq!((p.theme.name.as_str(), p.based_on.as_str()), ("Night Shelf", "package:night-shelf"));
    assert!(!is_edited(&p, &data));
    assert!(based_on_saved(&p, &data.saved).is_none(), "no save, rename or delete for a package");
    assert!(run(&mut p, &Command::new("theme.use", Arg::Pick("night-shelf".into())), &data));
    assert_eq!(p.theme, mine);
    // Uninstalled: what is on screen stays, as Customised.
    let gone = Data { installed: Vec::new(), ..data.clone() };
    p.based_on = "package:night-shelf".into();
    assert!(is_edited(&p, &gone));
}

#[test]
fn a_theme_is_picked_by_id_and_changes_go_back_to_its_base() {
    let mut p = classic();
    assert!(run(&mut p, &Command::new("theme.use", Arg::Pick("pulse".into())), &data()));
    assert_eq!((p.theme.id.as_str(), p.based_on.as_str()), ("pulse", "pulse"));
    assert!(!run(&mut p, &Command::new("theme.use", Arg::Pick("nope".into())), &data()), "an unknown id changes nothing");
    assert!(change(&mut p, "nav.wrap", Value::Toggle(true)));
    assert!(is_edited(&p, &Data::default()));
    assert!(run(&mut p, &Command::new("theme.revert", Arg::Press), &data()));
    assert!(!is_edited(&p, &Data::default()));
    assert_eq!(p.based_on, "pulse");
    p.based_on.clear();
    assert!(!run(&mut p, &Command::new("theme.revert", Arg::Press), &data()), "nothing to go back to");
}

#[test]
fn an_option_knows_it_changed_and_goes_back() {
    let mut p = classic();
    let base = presets::classic();
    assert_eq!(changed_in(&CARDS, &p, &base), 0);
    assert!(change(&mut p, "tiles.corners", choice(0)));
    assert!(change(&mut p, "background.dim", Value::Number { value: 40, min: 0, max: 90, step: 10, suffix: "%" }));
    assert!(run(&mut p, &Command::new("interface.accent_hex", Arg::Text("#123456".into())), &data()));
    assert!(differs("tiles.corners", &p, &base));
    assert!(differs("interface.accent", &p, &base));
    assert!(!differs("tiles.shape", &p, &base));
    assert_eq!(changed_in(&[Card::Covers], &p, &base), 1);
    assert_eq!(changed_in(&CARDS, &p, &base), 3);
    for id in ["tiles.corners", "background.dim", "interface.accent"] {
        let cmd = reset_command(id, &p, &base).unwrap();
        assert!(run(&mut p, &cmd, &data()), "{id}");
    }
    assert_eq!(p.theme, base);
}

#[test]
fn colour_sets_read_and_apply_whole() {
    use heronite_data::appearance::{contrast, parse_hex};
    for set in &COLOUR_SETS {
        let mut p = classic();
        assert!(run(&mut p, &Command::new("colors.set", Arg::Pick(set.id.into())), &data()) || set.id == "built-in", "{}", set.id);
        assert!(set.is_on(&p.theme), "{}", set.id);
        assert!(hard_to_read(&p.theme).is_empty(), "{}: {:?}", set.id, hard_to_read(&p.theme));
        if let (Some(fg), Some(bg)) = (parse_hex(set.focus_text), parse_hex(set.accent)) {
            assert!(contrast(fg, bg) >= 4.5, "{} focus text", set.id);
        }
        assert!(is_accent(set.accent), "{}", set.id);
    }
}

#[test]
fn unreadable_text_is_made_readable() {
    let mut p = classic();
    p.theme.colors.background = "#202020".into();
    p.theme.colors.text = "#303030".into();
    assert_eq!(hard_to_read(&p.theme).len(), 1);
    assert!(run(&mut p, &Command::new("colors.readable", Arg::Press), &data()));
    assert!(hard_to_read(&p.theme).is_empty());
}

#[test]
fn choosing_a_picture_makes_it_the_background() {
    let mut p = classic();
    assert!(run(&mut p, &Command::new("background.image", Arg::Text("/x/wall.png".into())), &data()));
    assert_eq!(p.theme.background.source, heronite_data::console_theme::BackgroundSource::Image);
}

#[test]
fn smart_categories_can_be_shelves_and_tabs() {
    let d = data();
    let prefs = ConsolePrefs::default();
    let cx = Ctx { prefs: &prefs, data: &d };
    let kinds = addable_kinds(&cx);
    assert!(kinds.iter().any(|(_, k, n)| k == "smart:g1" && n == "Unplayed"), "{kinds:?}");
    assert_eq!(kind_label("smart:g1", |k| d.facts.status_name(k)), "Unplayed");
    assert!(source_options(&d.facts, "all").iter().any(|(k, _)| k == "smart:g1"));
}
