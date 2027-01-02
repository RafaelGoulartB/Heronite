use heronite_data::console_theme::{presets, ConsolePrefs, Layout};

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
        shelf_tab: None,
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
    assert!(change(&mut p, "interface.clock", choice(1)));
    assert_eq!(p.theme.interface.clock, heronite_data::console_theme::Clock::Off);
    let n = Value::Number { value: 200, min: 80, max: 140, step: 5, suffix: "%" };
    assert!(change(&mut p, "interface.scale", n));
    assert_eq!(p.theme.interface.scale, 140, "clamped");
    assert!(!change(&mut p, "interface.clock", choice(1)), "same value changes nothing");
    assert!(!change(&mut p, "interface.clock", choice(99)), "out of range is ignored");
}

#[test]
fn audio_shortcut_is_available_even_when_the_theme_hides_status_icons() {
    let mut p = ConsolePrefs::default();
    let id = "interface.audio_output_button";
    let row = |p: &ConsolePrefs| rows_of(p, Card::Interface).into_iter().find(|r| r.id.as_ref() == id).unwrap();
    assert!(!p.theme.interface.status_icons);
    assert!(row(&p).enabled);
    assert_eq!(row(&p).value, Value::Toggle(false));
    assert!(change(&mut p, id, Value::Toggle(true)));
    assert!(!is_edited(&p, &data()));
    assert!(run(&mut p, &Command::new("theme.use", Arg::Pick("pulse".into())), &data()));
    assert_eq!(row(&p).value, Value::Toggle(true));
    assert!(change(&mut p, id, Value::Toggle(false)));
    assert!(!p.audio_output_button);
}

#[test]
fn audio_is_a_subsection_of_controls() {
    let p = ConsolePrefs::default();
    assert!(PANEL.iter().any(|(_, cards)| *cards == [Card::Controls, Card::Audio].as_slice()));
    assert!(rows_of(&p, Card::Controls).iter().all(|r| !r.id.starts_with("music.") && !r.id.starts_with("controls.sound")));
    let audio = rows_of(&p, Card::Audio);
    for id in ["controls.sounds", "controls.sound_style", "controls.sound_volume", "music.mode", "music.volume", "music.playlist"] {
        assert!(audio.iter().any(|r| r.id.as_ref() == id), "{id}");
    }
    assert!(super::host::music_setup_row(Some(true), false, true).is_none());
    assert!(!super::host::music_setup_row(None, true, true).unwrap().enabled);
    assert!(super::host::music_setup_row(Some(false), false, true).unwrap().enabled);
    assert!(super::host::music_setup_row(Some(false), false, false).unwrap().enabled);
}

#[test]
fn console_music_uses_local_files_and_does_not_edit_the_theme() {
    let mut p = ConsolePrefs::default();
    assert!(!is_edited(&p, &data()));
    let before = p.theme.clone();
    let enabled = |p: &ConsolePrefs, id: &str| rows_of(p, Card::Audio).into_iter().find(|r| r.id.as_ref() == id).unwrap().enabled;
    assert!(!enabled(&p, "music.volume"));
    assert!(enabled(&p, "music.playlist"));
    assert!(change(&mut p, "music.mode", choice(2)));
    assert!(enabled(&p, "music.volume"));
    assert!(enabled(&p, "music.playlist"));
    assert!(change(&mut p, "music.mode", choice(3)));
    let path = std::env::temp_dir().join("test.flac").display().to_string();
    p.music.menu.tracks.push(path.clone());
    assert_eq!(p.music.playlist(None).unwrap().tracks, vec![path]);
    assert_eq!(p.theme, before);
    assert!(!is_edited(&p, &data()));
    p.music.menu.tracks.clear();
    assert_eq!(p.music.playlist(None), None);
}

#[test]
fn cover_fit_can_be_changed_and_reset_independently_of_shape() {
    let mut prefs = classic();
    let base = presets::classic();
    assert!(rows_of(&prefs, Card::Covers).iter().any(|r| r.id.as_ref() == "tiles.fit"));
    assert!(change(&mut prefs, "tiles.fit", choice(1)));
    assert!(prefs.theme.tiles.whole_covers());
    assert_eq!(prefs.theme.tiles.shape, base.tiles.shape);
    assert!(differs("tiles.fit", &prefs, &base));
    let reset = reset_command("tiles.fit", &prefs, &base).unwrap();
    assert!(run(&mut prefs, &reset, &data()));
    assert_eq!(prefs.theme, base);
}

#[test]
fn compact_grid_needs_whole_covers_and_a_grid_tab() {
    let mut prefs = classic();
    let id = "tiles.compact_grid";
    let enabled = |p: &ConsolePrefs| rows_of(p, Card::Covers).into_iter().find(|r| r.id.as_ref() == id).unwrap().enabled;
    assert!(!enabled(&prefs));
    assert!(change(&mut prefs, "tiles.fit", choice(1)));
    assert!(enabled(&prefs));
    assert!(change(&mut prefs, id, Value::Toggle(true)));
    assert!(prefs.theme.tiles.compact_grid);
    let reset = reset_command(id, &prefs, &presets::classic()).unwrap();
    assert!(run(&mut prefs, &reset, &data()));
    assert!(!prefs.theme.tiles.compact_grid && prefs.theme.tiles.whole_covers());
    prefs.theme.tabs.retain(|t| t.layout != Layout::Grid);
    assert!(!enabled(&prefs));
}

#[test]
fn main_row_sort_is_per_tab_and_default_restores_the_theme() {
    use heronite_data::SortMode;
    let mut p = classic();
    p.theme.tabs = vec![
        TabSpec::new("First", Layout::Cinema, "installed"),
        TabSpec::new("Second", Layout::Spotlight, "installed"),
        TabSpec::new("Grid", Layout::Grid, "installed"),
    ];
    let base = p.theme.clone();
    let summary =
        |p: &ConsolePrefs| group_tabs(rows_of(p, Card::Tabs)).into_iter().find(|r| r.id.as_ref() == "tab.1").unwrap().summary.unwrap();
    assert!(!summary(&p).contains(tr!("Default order")));
    let rows = rows_of(&p, Card::Tabs);
    assert_eq!(rows.iter().filter(|r| r.id.ends_with(".sort")).count(), 3);
    let row = rows.iter().find(|r| r.id.as_ref() == "tab.1.sort").unwrap();
    let Value::Choice { options, index } = &row.value else { panic!() };
    assert_eq!(*index, 0);
    let recent = options.iter().position(|label| label.as_ref() == tr!("Recent activity")).unwrap();
    assert!(change(&mut p, "tab.1.sort", choice(recent)));
    assert_eq!(p.theme.tabs[0].sort, None);
    assert_eq!(p.theme.tabs[1].sort, Some(SortMode::RecentActivity));
    assert!(summary(&p).contains(tr!("Recent activity")));
    for (index, &layout) in Layout::ALL.iter().enumerate() {
        change(&mut p, "tab.1.layout", choice(index));
        let visible = !matches!(layout, Layout::Shelves | Layout::Dashboard);
        assert_eq!(tab_sort_row(1, &p.theme.tabs[1]).is_some(), visible, "{layout:?}");
        assert_eq!(summary(&p).contains(tr!("Recent activity")), visible);
    }
    change(&mut p, "tab.1.layout", choice(Layout::ALL.iter().position(|l| *l == Layout::Spotlight).unwrap()));
    assert_eq!(changed_in(&[Card::Tabs], &p, &base), 1);
    assert!(!change(&mut p, "tab.1.sort", choice(99)));
    assert!(change(&mut p, "tab.1.sort", choice(0)));
    assert_eq!(p.theme, base);
}

#[test]
fn tabs_have_no_fixed_cap_and_keep_a_last_tab() {
    let mut p = classic();
    let add = Command::new("tab.add", Arg::Press);
    for _ in 0..20 {
        assert!(run(&mut p, &add, &data()));
    }
    assert_eq!(p.theme.tabs.len(), 22);
    assert!(Layout::ALL.iter().all(|layout| p.theme.uses(*layout)));
    assert!(rows_of(&p, Card::Tabs).iter().any(|r| r.id.as_ref() == "tab.add"));
    for _ in 0..22 {
        run(&mut p, &Command::new("tab.0.remove", Arg::Press), &data());
    }
    assert_eq!(p.theme.tabs.len(), 1);
    assert!(rows_of(&p, Card::Tabs).iter().all(|r| !r.id.ends_with(".remove")), "the last tab cannot be removed");
}

#[test]
fn the_shelf_target_follows_reorders_and_survives_renaming_or_saving() {
    use super::tabs::shelf_target;
    for id in ["tab.2.name", "tab.2.source", "tab.2.layout", "tab.add", "theme.save", "theme.rename"] {
        assert_eq!(shelf_target(Some(2), id), Some(2));
    }
    assert_eq!(shelf_target(Some(2), "tab.2.up"), Some(1));
    assert_eq!(shelf_target(Some(1), "tab.2.up"), Some(2));
    assert_eq!(shelf_target(Some(2), "tab.1.remove"), Some(1));
    assert_eq!(shelf_target(Some(2), "tab.2.remove"), None);
    assert_eq!(shelf_target(None, "tab.2.up"), None);
    assert_eq!(shelf_target(Some(2), "theme.use"), None);
}

#[test]
fn shelf_preview_follows_the_target_even_when_a_tab_moves() {
    let mut p = classic();
    let mut d = data();
    let preview = |p: &ConsolePrefs, d: &Data, current| shelf_preview_tab(&Ctx { prefs: p, data: d }, current);
    let mut custom = TabSpec::new("Co-op", Layout::Shelves, "all");
    custom.shelves = Some(vec![]);
    p.theme.tabs = vec![custom, TabSpec::new("Grid", Layout::Grid, "all"), TabSpec::new("Shared", Layout::Cinema, "all")];
    p.theme.tabs.push(TabSpec::new("Favourites", Layout::Cinema, "favourites"));
    assert_eq!(preview(&p, &d, None), Some(2), "shared rows preview on a tab that inherits them");
    assert_eq!(preview(&p, &d, Some(0)), Some(2));
    assert_eq!(preview(&p, &d, Some(1)), Some(2));
    for &layout in SHELF_LAYOUTS {
        p.theme.tabs[3].layout = layout;
        assert_eq!(preview(&p, &d, Some(3)), Some(3), "editing shared shelves keeps the current {layout:?} tab");
    }
    d.shelf_tab = Some(0);
    assert_eq!(preview(&p, &d, Some(3)), Some(0));
    assert!(run(&mut p, &Command::new("tab.1.up", Arg::Press), &d));
    d.shelf_tab = super::tabs::shelf_target(d.shelf_tab, "tab.1.up");
    assert_eq!(preview(&p, &d, Some(0)), Some(1));
    assert_eq!(p.theme.tabs[1].name, "Co-op");
}

#[test]
fn undo_only_follows_the_shelves_being_edited() {
    use super::shelves::rows_changed;
    let before = classic().theme;
    let mut after = before.clone();
    after.tabs[1].layout = Layout::Cinema;
    assert!(!rows_changed(&before, &after, Some(0)));
    after.tabs[0].shelves = Some(before.shelves.clone());
    assert!(rows_changed(&before, &after, Some(0)));
    assert!(!rows_changed(&before, &after, None));
    after.shelves.clear();
    assert!(rows_changed(&before, &after, None));
}

#[test]
fn undo_follows_shared_shelves_until_the_selected_tab_has_rows_again() {
    use super::shelves::rows_changed;
    let mut cinema = classic().theme;
    cinema.tabs[1].layout = Layout::Cinema;
    cinema.tabs[1].shelves = Some(cinema.shelves.clone());
    let mut grid = cinema.clone();
    grid.tabs[1].layout = Layout::Grid;
    let mut edited = grid.clone();
    edited.shelves[0].on = !edited.shelves[0].on;
    let target = Some(1);
    assert!(rows_changed(&edited, &grid, target), "undo the shared change while the tab has no shelves");
    assert!(rows_changed(&grid, &cinema, target), "undo the layout change and return to the custom shelves");
    assert!(rows_changed(&cinema, &grid, target), "redo must also follow the change of target");
    assert!(!rows_changed(&cinema, &grid, Some(0)));
}

#[test]
fn both_controller_editors_collapse_tabs_and_focus_follows_a_move() {
    use crate::console::list::ListNav;
    let mut p = classic();
    p.theme.tabs.push(TabSpec::new("Third", Layout::Cinema, "all"));
    let d = data();
    let rows = group_rows(0, &Ctx { prefs: &p, data: &d });
    let mut nav = ListNav::default();
    assert!(nav.focus_id(&rows, "tab.2.up"));
    assert!(run(&mut p, &Command::new("tab.2.up", Arg::Press), &d));
    let rows = group_rows(0, &Ctx { prefs: &p, data: &d });
    follow_tab(&mut nav, &rows, tabs::TabMove::Up(2), 3, 3);
    let current = nav.focused(&rows).unwrap();
    assert_eq!(current.id.as_ref(), "tab.1.up");
    assert_eq!(current.parent.as_deref(), Some("tab.1"));
    assert!(nav.open_groups().contains(&SharedString::from("tab.1")));
}

#[test]
fn custom_shelves_follow_the_tab_and_never_change_shared_or_other_tabs() {
    let mut p = classic();
    p.theme.tabs.push(TabSpec::new("Second", Layout::Cinema, "all"));
    let shared = p.theme.shelves.clone();
    let mut d = data();
    d.shelf_tab = Some(2);
    let list = |p: &ConsolePrefs| rows(Card::Shelves, &Ctx { prefs: p, data: &d });
    assert!(list(&p).iter().any(|r| r.id.as_ref() == "shelf.2.custom"));
    assert!(!list(&p).iter().any(|r| r.id.as_ref() == "shelf.2.add"));
    assert!(!change(&mut p, "shelf.2.0", Value::Toggle(false)));
    assert!(change(&mut p, "shelf.2.custom", Value::Toggle(true)));
    assert!(list(&p).iter().any(|r| r.id.as_ref() == "shelf.2.add"));
    assert!(movable("shelf.2.0") && removable("shelf.2.0"));
    assert!(!movable("shelf.2.custom") && !removable("shelf.target"));
    assert!(change(&mut p, "shelf.2.0", Value::Toggle(!shared[0].on)));
    assert!(run(&mut p, &Command::new("shelf.2.0", Arg::Text("Mine".into())), &d));
    assert!(matches!(activate("shelf.2.0", &Ctx { prefs: &p, data: &d }),
        Step::Text { id, initial, .. } if id == "shelf.2.0" && initial == "Mine"));
    assert!(run(&mut p, &Command::new("shelf.2.0", Arg::Move(1)), &d));
    assert!(run(&mut p, &Command::new("shelf.2.0", Arg::Remove), &d));
    let add = Command::new("shelf.2.add", Arg::Pick("genre:Adventure".into()));
    assert!(run(&mut p, &add, &d));
    assert!(!run(&mut p, &add, &d));
    assert!(!addable_kinds(&Ctx { prefs: &p, data: &d }).iter().any(|(_, kind, _)| kind == "genre:Adventure"));
    assert!(run(&mut p, &Command::new("tab.2.up", Arg::Press), &d));
    assert_eq!(p.theme.shelves_for(1)[0].title, "Mine");
    assert_eq!(p.theme.shelves_for(0), shared);
    assert_eq!(p.theme.shelves, shared);
    assert!(change(&mut p, "shelf.1.custom", Value::Toggle(false)));
    assert!(p.theme.tabs[1].shelves.is_none());
    assert_eq!(p.theme.shelves_for(1), shared);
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
    assert!(!row(&p, "layouts.dashboard.art").enabled);
    change(&mut p, "tab.0.layout", choice(3));
    assert!(row(&p, "layouts.dashboard.week").enabled);
    assert!(row(&p, "layouts.dashboard.art").enabled);
    assert!(change(&mut p, "layouts.dashboard.art", choice(1)));
    assert_eq!(p.theme.layouts.dashboard.art, heronite_data::console_theme::DashboardArt::Square);
    assert!(applies("layouts.dashboard.week", &p.theme));
    assert!(!applies("layouts.carousel_reflect", &p.theme));
    assert!(applies("nav.wrap", &p.theme));
    let minimal = presets::minimal();
    assert!(applies("layouts.spotlight_sections.media", &minimal));
    assert!(!applies("layouts.spotlight_cards", &minimal));
    let classic = presets::classic();
    assert!(!applies("layouts.spotlight_sections.media", &classic));
}

#[test]
fn a_theme_is_edited_when_it_differs_from_its_base() {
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
    assert!(matches!(extra_pad(&mut st, Pad::RT, Some("shelf.1.2")), Extra::Rename(id) if id == "shelf.1.2"));
    assert!(matches!(extra_pad(&mut st, Pad::RT, Some("shelf.1.custom")), Extra::Pass));
    st.data.shelf_tab = Some(4);
    st.forget_steps();
    assert_eq!(st.data.shelf_tab, Some(4), "saving keeps the editor on its tab");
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
    let gone = Data { installed: Vec::new(), ..data.clone() };
    p.based_on = "package:night-shelf".into();
    assert!(is_edited(&p, &gone));
}

#[test]
fn the_screen_saver_options_wait_for_the_screen_saver() {
    use heronite_data::console_theme::IdleGames;
    let mut p = ConsolePrefs::default();
    let row = |p: &ConsolePrefs, id: &str| rows_of(p, Card::Startup).into_iter().find(|r| r.id.as_ref() == id).unwrap();
    assert!(!row(&p, "startup.idle_after").enabled && !row(&p, "startup.idle_slide").enabled, "off");
    assert!(change(&mut p, "startup.idle", choice(2)));
    assert!(row(&p, "startup.idle_after").enabled, "dim waits too");
    assert!(!row(&p, "startup.idle_games").enabled && !row(&p, "startup.idle_slide").enabled, "dimming shows no pictures");
    assert!(change(&mut p, "startup.idle", choice(1)));
    assert!(row(&p, "startup.idle_games").enabled && row(&p, "startup.idle_slide").enabled);
    assert!(change(&mut p, "startup.idle_after", choice(0)));
    assert!(change(&mut p, "startup.idle_games", choice(1)));
    assert!(change(&mut p, "startup.idle_slide", choice(7)));
    assert_eq!((p.idle_minutes, p.idle_games, p.idle_slide_secs), (1, IdleGames::Installed, 120));
    // A time written by hand shows as the next one offered.
    p.idle_minutes = 7;
    assert!(matches!(row(&p, "startup.idle_after").value, Value::Choice { index: 4, .. }));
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
fn a_tab_and_a_shelf_can_show_a_system_or_a_genre() {
    let facts = Facts { platforms: vec!["Super Nintendo".into()], genres: vec!["Fighting".into()], ..Default::default() };
    let sources: Vec<String> = source_options(&facts, "all").into_iter().map(|(source, _)| source).collect();
    let (prefs, data) = (ConsolePrefs::default(), Data { facts, ..Default::default() });
    let kinds: Vec<String> = addable_kinds(&Ctx { prefs: &prefs, data: &data }).into_iter().map(|(_, kind, _)| kind).collect();
    for value in ["platform:Super Nintendo", "genre:Fighting"] {
        assert!(sources.iter().any(|s| s == value), "tab {value}");
        assert!(kinds.iter().any(|k| k == value), "shelf {value}");
        let known = source_options(&data.facts, value).into_iter().find(|(k, _)| k == value);
        assert_eq!(source_options(&Facts::default(), value).pop(), known, "imported tabs retain the same label without library data");
    }
    assert!(kinds.iter().any(|k| k == "systems"));
}
