use super::*;
use serde_json::json;

#[test]
fn unknown_keys_and_values_are_kept_or_defaulted() {
    let text = json!({
        "format": 1,
        "name": "Mine",
        "futureThing": {"a": 1},
        "tiles": {"shape": "hexagon", "size": "l"},
        "tabs": [{"name": "A", "layout": "holodeck"}],
    })
    .to_string();
    let t = ConsoleTheme::from_json(&text).unwrap();
    assert_eq!(t.tiles.shape, TileShape::Portrait);
    assert_eq!(t.tiles.size, TileSize::Large);
    assert_eq!(t.tabs[0].layout, Layout::Shelves);
    assert_eq!(t.extra["futureThing"]["a"], 1);
    let again: Value = serde_json::from_str(&t.to_json().unwrap()).unwrap();
    assert_eq!(again["futureThing"]["a"], 1);
}

#[test]
fn cover_fit_defaults_to_crop_and_round_trips_with_the_theme() {
    for tiles in [json!({}), json!({"fit": "unknown"}), json!({"fit": null})] {
        let theme = ConsoleTheme::from_json(&json!({"format": 1, "tiles": tiles}).to_string()).unwrap();
        assert_eq!(theme.tiles.fit, CoverFit::Crop);
    }
    let mut theme = presets::classic();
    theme.tiles.fit = CoverFit::Whole;
    let saved = theme.to_json().unwrap();
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap()["tiles"]["fit"], "whole");
    assert!(ConsoleTheme::from_json(&saved).unwrap().tiles.whole_covers());
}

#[test]
fn compact_grid_is_opt_in_and_remembers_the_choice_when_cropped() {
    let mut theme = presets::classic();
    theme.tabs = vec![TabSpec::new("Library", Layout::Grid, "all")];
    theme.tiles.fit = CoverFit::Whole;
    let legacy = theme.to_json().unwrap();
    assert!(!legacy.contains("compactGrid"));
    assert!(!ConsoleTheme::from_json(&legacy).unwrap().compact_grid(0));
    theme.tiles.compact_grid = true;
    theme.tiles.fit = CoverFit::Crop;
    let mut reloaded = ConsoleTheme::from_json(&theme.to_json().unwrap()).unwrap();
    assert!(!reloaded.compact_grid(0));
    reloaded.tiles.fit = CoverFit::Whole;
    assert!(reloaded.compact_grid(0));
}

#[test]
fn borrowed_grids_keep_their_normal_slots() {
    let mut theme = presets::classic();
    theme.tiles.fit = CoverFit::Whole;
    theme.tiles.compact_grid = true;
    theme.tabs = vec![
        TabSpec::new("Worlds", Layout::Worlds, "all"),
        TabSpec::new("Library", Layout::Grid, "all"),
        TabSpec::new("Home", Layout::Shelves, "all"),
    ];
    assert!(!theme.compact_grid(0));
    assert!(theme.compact_grid(1));
    assert!(!theme.compact_grid(2));
    assert!(!theme.compact_grid(theme.tabs.len()));
}

#[test]
fn worlds_is_opt_in_and_picker_preferences_round_trip() {
    let default = presets::default_theme();
    assert!(!default.uses(Layout::Worlds));
    let mut t = presets::by_id("worlds").unwrap();
    assert_eq!(t.tabs.len(), 1);
    assert_eq!(t.tabs[0].layout, Layout::Worlds);
    assert_eq!(t.layouts.world_axis, WorldAxis::Systems);
    assert_eq!(t.layouts.world_style, WorldStyle::Panorama);
    t.layouts.world_axis = WorldAxis::Genres;
    t.layouts.world_style = WorldStyle::Gallery;
    let saved = t.to_json().unwrap();
    let value: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(value["tabs"][0]["layout"], "worlds");
    assert_eq!(value["layouts"]["worldAxis"], "genres");
    assert_eq!(value["layouts"]["worldStyle"], "gallery");
    assert_eq!(ConsoleTheme::from_json(&saved).unwrap(), t.normalized());
}

#[test]
fn normalized_clamps_and_repairs() {
    let mut t = ConsoleTheme { tabs: (0..9).map(|_| TabSpec::default()).collect(), ..ConsoleTheme::default() };
    t.interface.scale = 400;
    t.background.dim = 255;
    t.menu.items.retain(|m| m.item != "settings");
    t.menu.items.iter_mut().for_each(|m| m.on = false);
    let t = t.normalized();
    assert_eq!(t.tabs.len(), 9);
    assert!(t.tabs.iter().all(|t| !t.name.is_empty()));
    assert_eq!(t.interface.scale, SCALE_RANGE.1);
    assert_eq!(t.background.dim, DIM_MAX);
    for locked in MENU_LOCKED {
        assert!(t.menu.items.iter().any(|m| m.item == locked && m.on));
    }
    let empty = ConsoleTheme { tabs: vec![], ..ConsoleTheme::default() }.normalized();
    assert_eq!(empty.tabs.len(), 2);
}

#[test]
fn a_broken_shelf_in_a_theme_does_not_lose_the_tabs() {
    let saved = json!({ "format": 1, "tabs": [
        {"name": "First", "shelves": ["recent"]},
        {"name": "Second", "shelves": [false, {"kind":"added"}]},
        {"name": "Third", "shelves": []},
        {"name": "Fourth", "shelves": [{"Kind": "recent"}, {"kind": "  "}]}
    ]});
    let t = ConsoleTheme::from_json(&saved.to_string()).unwrap();
    assert_eq!(t.tabs.len(), 4);
    assert_eq!(t.tabs[0].shelves, None);
    assert_eq!(t.shelves_for(1), [ShelfSpec::new("added", true)]);
    assert_eq!(t.tabs[2].shelves, Some(Vec::new()));
    assert_eq!(t.tabs[3].shelves, None);
}

#[test]
fn tab_sort_round_trips_and_unknown_orders_keep_the_tab() {
    let theme = ConsoleTheme::from_json(
        r#"{"tabs":[
        {"name":"Old","layout":"cinema"},
        {"name":"New","layout":"spotlight","sort":"recentActivity"},
        {"name":"Future","sort":"unknown"},
        {"name":"Invalid","sort":42},
        {"name":"Desktop","sort":"protonDb"}
    ]}"#,
    )
    .unwrap();
    assert_eq!(theme.tabs.len(), 5);
    assert_eq!(theme.tabs[1].sort, Some(SortMode::RecentActivity));
    let json = serde_json::to_value(&theme).unwrap();
    assert_eq!(json["tabs"][1]["sort"], "recentActivity");
    for i in [0, 2, 3, 4] {
        assert!(json["tabs"][i].get("sort").is_none());
    }
    assert_eq!(ConsoleTheme::from_json(&theme.to_json().unwrap()).unwrap(), theme);
}

#[test]
fn each_tab_inherits_or_replaces_the_shared_shelves_and_round_trips() {
    let text = json!({
        "format": 1,
        "tabs": [
            {"name": "Shared"},
            {"name": "Local", "shelves": [
                {"kind": "genre:RPG", "title": "Quests"},
                {"kind": "genre:RPG"}, {"kind": "  "}, {"kind": "ext:invalid"}
            ]},
            {"name": "No rows", "shelves": []}
        ],
        "shelves": [{"kind": "installed"}]
    })
    .to_string();
    let mut theme = ConsoleTheme::from_json(&text).unwrap();
    theme.shelves.push(ShelfSpec::new("added", true));
    assert_eq!(theme.shelves_for(0), theme.shelves);
    assert_eq!(theme.shelves_for(1).len(), 1);
    assert_eq!(theme.shelves_for(1)[0].title, "Quests");
    assert!(theme.shelves_for(2).is_empty());
    let saved = theme.to_json().unwrap();
    let json: Value = serde_json::from_str(&saved).unwrap();
    assert!(json["tabs"][0].get("shelves").is_none());
    assert_eq!(json["tabs"][2]["shelves"], json!([]));
    assert_eq!(ConsoleTheme::from_json(&saved).unwrap(), theme);
}

#[test]
fn the_built_in_classic_and_first_cinema_become_cinema_unless_changed() {
    for old in [presets::classic(), presets::first_cinema(), presets::second_cinema(), presets::five_tab_cinema()] {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        ConsolePrefs { theme: old.clone(), based_on: old.id.clone(), ..ConsolePrefs::default() }.save(&paths).unwrap();
        let p = ConsolePrefs::load(&paths);
        assert_eq!((p.theme, p.based_on.as_str()), (presets::cinema(), "cinema"), "{}", old.id);
        let changed = ConsoleTheme { shelf_limit: 7, ..old.clone() };
        let mut p = ConsolePrefs { theme: changed.clone(), based_on: old.id.clone(), ..ConsolePrefs::default() };
        upgrade_cinema(&mut p);
        assert_eq!(p.theme, changed);
    }
}

/// `theme` as an app from before Software (and Recomps, which came later) wrote it.
fn without_software(mut theme: ConsoleTheme) -> Value {
    theme.menu.items.retain(|m| m.item != "software" && m.item != "recomps");
    serde_json::to_value(theme).unwrap()
}

/// Writes a console.json of 2.3.0 with `theme` in use.
fn write_prefs_2_3_0(paths: &AppPaths, theme: &Value, based_on: &str) {
    let migrated = ["minimal-showcase", "arcade-covers", "living-room-badges", "classic-sounds"];
    let prefs = json!({ "theme": theme, "basedOn": based_on, "migrated": migrated });
    json_store::write_indented(&paths.console_prefs(), &prefs, b"  ").unwrap();
}

#[test]
fn software_joins_the_menu_of_2_3_0_once() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    for preset in presets::all() {
        write_prefs_2_3_0(&paths, &without_software(preset.clone()), &preset.id);
        assert_eq!(ConsolePrefs::load(&paths).theme, preset, "an untouched preset is still that preset");
    }
    let mut p = ConsolePrefs::load(&paths);
    p.theme.menu.items.iter_mut().filter(|m| m.item == "software").for_each(|m| m.on = false);
    p.save(&paths).unwrap();
    assert_eq!(ConsolePrefs::load(&paths).theme, p.theme, "hidden stays hidden");
    p.theme.menu.items.retain(|m| m.item != "software");
    p.save(&paths).unwrap();
    assert_eq!(ConsolePrefs::load(&paths).theme, p.theme, "removed stays removed");
}

#[test]
fn a_theme_file_of_2_3_0_gets_software_like_the_theme_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    let mut mine = ConsoleTheme { id: "mine".into(), name: "Mine".into(), ..presets::hub() };
    mine.menu.items.iter_mut().filter(|m| m.item == "emulators").for_each(|m| m.on = false);
    mine.menu.items.swap(0, 4);
    let old = without_software(mine);
    write_prefs_2_3_0(&paths, &old, "mine");
    json_store::write_indented(&paths.console_themes_dir().join("mine.json"), &old, b"  ").unwrap();
    let theme = ConsolePrefs::load(&paths).theme;
    let items: Vec<&str> = theme.menu.items.iter().map(|m| m.item.as_str()).collect();
    assert_eq!(items[..4], ["emulators", "recomps", "software", "downloads"]);
    assert_eq!(store::list(&paths), std::slice::from_ref(&theme));

    let mut hidden = theme;
    hidden.menu.items[2].on = false;
    store::save(&paths, &hidden).unwrap();
    assert_eq!(store::list(&paths), [hidden]);
}

#[test]
fn recomps_joins_the_menu_that_has_software_once() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    for preset in presets::all() {
        let mut old = preset.clone();
        old.menu.items.retain(|m| m.item != "recomps");
        let migrated = ["minimal-showcase", "arcade-covers", "living-room-badges", "classic-sounds", "software-menu"];
        let prefs = json!({ "theme": old, "basedOn": preset.id, "migrated": migrated });
        json_store::write_indented(&paths.console_prefs(), &prefs, b"  ").unwrap();
        assert_eq!(ConsolePrefs::load(&paths).theme, preset);
    }
    let mut p = ConsolePrefs::load(&paths);
    p.theme.menu.items.retain(|m| m.item != "recomps");
    p.save(&paths).unwrap();
    assert_eq!(ConsolePrefs::load(&paths).theme, p.theme, "removed stays removed");
}

#[test]
fn the_classic_and_first_cinema_of_1_7_0_become_cinema() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    for old in [presets::classic(), presets::first_cinema()] {
        let mut theme = without_software(old.clone());
        theme["controls"]["sounds"] = false.into();
        theme["controls"]["soundStyle"] = "soft".into();
        json_store::write_indented(&paths.console_prefs(), &json!({ "theme": theme, "basedOn": old.id }), b"  ").unwrap();
        let p = ConsolePrefs::load(&paths);
        assert_eq!((p.theme, p.based_on.as_str()), (presets::cinema(), "cinema"), "{}", old.id);
    }
}

#[test]
fn audio_output_button_is_opt_in_and_stays_out_of_shared_themes() {
    let mut p: ConsolePrefs = lenient(json!({"fullscreen": false})).unwrap();
    assert!(!p.audio_output_button);
    p.audio_output_button = true;
    let saved = serde_json::to_value(p).unwrap();
    assert_eq!(saved["audioOutputButton"], true);
    assert!(saved["theme"].get("audioOutputButton").is_none());
    assert!(lenient::<ConsolePrefs>(saved).unwrap().audio_output_button);
}

#[test]
fn series_choices_survive_restart_without_inheriting_the_library_sort() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    let mut p = ConsolePrefs {
        kept_filters: serde_json::from_value(json!({"sort": SORT_SERIES_RELEASE, "carousel": 2})).unwrap(),
        ..Default::default()
    };
    let cinema = TabSpec::new("Cinema", Layout::Cinema, "all");
    let xbox = TabSpec::new("Home", Layout::Xbox, "all");
    assert!(serde_json::to_value(&p.kept_filters).unwrap().get("seriesTabs").is_none());
    assert!(!p.kept_filters.series_in(&cinema));
    assert!(!p.kept_filters.series_in(&xbox));
    p.kept_filters.set_series_in(&cinema, true);
    p.kept_filters.set_series_in(&xbox, true);
    p.kept_filters.set_series_in(&xbox, false);
    p.save(&paths).unwrap();
    let saved = ConsolePrefs::load(&paths).kept_filters;
    assert_eq!((saved.sort, saved.carousel), (SORT_SERIES_RELEASE, 2));
    assert!(saved.series_in(&cinema));
    assert!(!saved.series_in(&xbox));
    assert!(!saved.series_in(&TabSpec::new("Cinema", Layout::Cinema, "installed")));
    assert!(!saved.series_in(&TabSpec::new("Home", Layout::Cinema, "all")));
    assert!(!saved.series_in(&TabSpec::new("Cinema", Layout::Carousel, "all")));
}

#[test]
fn prefs_and_store_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    assert_eq!(ConsolePrefs::load(&paths), ConsolePrefs::default());
    let p = ConsolePrefs { theme: presets::cinema(), based_on: "cinema".into(), ..ConsolePrefs::default() };
    p.save(&paths).unwrap();
    assert_eq!(ConsolePrefs::load(&paths).theme.tabs[0].layout, Layout::Cinema);
    for sort in 0..CONSOLE_SORTS.len() {
        let kept = KeptFilters { show: 1, sort, favourites: true, carousel: 1, ..Default::default() };
        ConsolePrefs { kept_filters: kept.clone(), ..p.clone() }.save(&paths).unwrap();
        assert_eq!(ConsolePrefs::load(&paths).kept_filters, kept);
    }

    let mut mine = presets::pulse();
    mine.name = "Meu Tema Ção".into();
    let saved = store::save(&paths, &mine).unwrap();
    assert_eq!(saved.id, "meu-tema-cao");
    let again = store::save(&paths, &ConsoleTheme { id: String::new(), ..mine.clone() }).unwrap();
    assert_eq!(again.id, "meu-tema-cao-2");
    assert_eq!(store::list(&paths).len(), 2);
    let file = dir.path().join(format!("x.{}", store::EXTENSION));
    store::export(&saved, &file).unwrap();
    let imported = store::import(&paths, &file).unwrap();
    assert_eq!(imported.name, "Meu Tema Ção");
    store::delete(&paths, &saved.id).unwrap();
    assert!(store::find(&paths, "meu-tema-cao").is_none());
    assert!(store::find(&paths, "pulse").is_some());
}

#[test]
fn the_screen_saver_keeps_its_times_in_range() {
    let p = ConsolePrefs::default();
    assert_eq!((p.idle, p.idle_games), (Idle::Off, IdleGames::All));
    assert_eq!((p.idle_after(), p.idle_slide()), (Duration::from_secs(5 * 60), Duration::from_secs(15)));
    // Read from a file written before these options, and from one with times out of range.
    let old: ConsolePrefs = lenient(json!({"idle": "attract"})).unwrap();
    assert_eq!((old.idle, old.idle_after(), old.idle_games), (Idle::Attract, Duration::from_secs(5 * 60), IdleGames::All));
    let wild: ConsolePrefs = lenient(json!({"idleMinutes": 0, "idleSlideSecs": 9000, "idleGames": "favourites"})).unwrap();
    assert_eq!((wild.idle_after(), wild.idle_slide()), (Duration::from_secs(60), Duration::from_secs(120)));
    assert_eq!(wild.idle_games, IdleGames::Favourites);
    let out = serde_json::to_value(ConsolePrefs { idle_minutes: 10, idle_games: IdleGames::Installed, ..p }).unwrap();
    assert_eq!(
        (out["idleMinutes"].as_u64(), out["idleGames"].as_str(), out["idleSlideSecs"].as_u64()),
        (Some(10), Some("installed"), Some(15))
    );
}

#[test]
fn an_id_cannot_leave_the_themes_folder() {
    let t = ConsoleTheme { id: "../../evil".into(), ..ConsoleTheme::default() }.normalized();
    assert_eq!(t.id, "evil");
    let dup = ConsoleTheme { shelves: vec![ShelfSpec::new("recent", true), ShelfSpec::new("recent", false)], ..ConsoleTheme::default() };
    assert_eq!(dup.normalized().shelves.len(), 1);
}

#[test]
fn a_migration_runs_once_so_the_user_can_pick_the_old_value_again() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    let mut old = presets::living_room();
    old.tiles.badges = Badges::All;
    ConsolePrefs { theme: old, extra: Map::new(), ..ConsolePrefs::default() }.save(&paths).unwrap();
    let mut p = ConsolePrefs::load(&paths);
    assert_eq!(p.theme.tiles.badges, Badges::Running);
    p.theme.tiles.badges = Badges::All;
    p.save(&paths).unwrap();
    assert_eq!(ConsolePrefs::load(&paths).theme.tiles.badges, Badges::All);
    let mut p = ConsolePrefs::load(&paths);
    p.theme = presets::minimal();
    p.theme.game_page = GamePage::Sheet;
    p.save(&paths).unwrap();
    assert_eq!(ConsolePrefs::load(&paths).theme.game_page, GamePage::Sheet);
    let mut p = ConsolePrefs::load(&paths);
    p.theme = presets::arcade();
    p.theme.layouts.wheel_items = WheelItems::Logo;
    p.save(&paths).unwrap();
    assert_eq!(ConsolePrefs::load(&paths).theme.layouts.wheel_items, WheelItems::Logo);
}

#[test]
fn ext_refs_round_trip_and_old_themes_stay_compatible() {
    let old_text = json!({
        "format": 1,
        "name": "Legacy",
        "layouts": {
            "dashboard": { "week": true, "downloads": false },
            "spotlightSections": { "media": false, "about": true }
        }
    })
    .to_string();
    let old = ConsoleTheme::from_json(&old_text).unwrap();
    assert!(old.ext_widgets.is_empty());
    assert!(old.ext_tokens.is_empty());
    assert!(old.layouts.dashboard.week && !old.layouts.dashboard.downloads);
    assert_eq!(old.layouts.dashboard.art, DashboardArt::Art, "a theme from before the choice keeps the game's art");
    let square = ConsoleTheme::from_json(&json!({"format": 1, "layouts": {"dashboard": {"art": "square"}}}).to_string()).unwrap();
    assert_eq!(square.layouts.dashboard.art, DashboardArt::Square);
    let square_out: Value = serde_json::from_str(&square.to_json().unwrap()).unwrap();
    assert_eq!(square_out["layouts"]["dashboard"]["art"], "square");
    assert!(!old.layouts.spotlight_sections.media && old.layouts.spotlight_sections.about);
    let old_out: Value = serde_json::from_str(&old.to_json().unwrap()).unwrap();
    assert!(old_out.get("extWidgets").is_none());
    assert!(old_out.get("extTokens").is_none());

    let new_text = json!({
        "format": 1,
        "name": "Ext Console",
        "tabs": [
            { "name": "Deck", "layout": "shelves", "source": "ext:aniki-pro.curated_list" },
            { "name": "Bad", "layout": "grid", "source": "ext:../evil.tab" }
        ],
        "shelves": [
            { "kind": "recent", "on": true },
            { "kind": "ext:hltb.quick_picks", "on": true, "title": "Quick Picks" },
            { "kind": "ext:BadUpper.shelf", "on": true }
        ],
        "menu": {
            "items": [
                { "item": "collection", "on": true },
                { "item": "ext:aniki.tools_page", "on": true },
                { "item": "ext:broken", "on": true }
            ]
        },
        "extWidgets": ["ext:aniki.week_card", "ext:aniki.week_card", "ext:invalid..id", "plain"],
        "extTokens": {
            "accent": "ext:aniki.accent",
            "badToken": "not-an-ext-ref",
            "bad/key": "ext:aniki.accent"
        }
    })
    .to_string();
    let theme = ConsoleTheme::from_json(&new_text).unwrap();
    assert_eq!(theme.tabs[0].source, "ext:aniki-pro.curated_list");
    assert_eq!(theme.tabs[1].source, "all", "invalid ext: source falls back to all");
    let shelf_kinds: Vec<&str> = theme.shelves.iter().map(|s| s.kind.as_str()).collect();
    assert_eq!(shelf_kinds, ["recent", "ext:hltb.quick_picks"]);
    let menu_items: Vec<&str> = theme.menu.items.iter().map(|m| m.item.as_str()).collect();
    assert!(menu_items.contains(&"ext:aniki.tools_page"));
    assert!(!menu_items.contains(&"ext:broken"));
    assert_eq!(theme.ext_widgets, ["ext:aniki.week_card"]);
    assert_eq!(theme.ext_tokens.get("accent").map(String::as_str), Some("ext:aniki.accent"));
    assert_eq!(theme.ext_tokens.len(), 1);

    let back = ConsoleTheme::from_json(&theme.to_json().unwrap()).unwrap();
    assert_eq!(back, theme);
    assert_eq!(parse_ext_ref("ext:aniki-pro.week_card"), Some(("aniki-pro", "week_card")));
    assert!(!is_valid_ext_ref("ext:aniki.a.b"));
    assert!(!is_valid_ext_ref("ext:-bad.name"));
    assert!(!is_valid_ext_ref("ext:ok."));
}

#[test]
fn console_music_is_local_opt_in_and_follows_the_game_key() {
    let mut p: ConsolePrefs = serde_json::from_str("{}").unwrap();
    let theme = p.theme.to_json().unwrap();
    let m = &mut p.music;
    assert_eq!(m.volume, 30);
    m.menu.tracks = vec!["menu.ogg".into(), "second.wav".into()];
    m.games.insert("steam:1".into(), MusicPlaylist { order: MusicOrder::Random, tracks: vec!["game.flac".into()] });
    assert_eq!(m.playlist(Some("steam:1")), None);
    m.mode = MusicMode::Global;
    assert_eq!(m.playlist(Some("steam:1")), Some(&m.menu));
    m.mode = MusicMode::PerGame;
    assert_eq!(m.playlist(Some("steam:1")), m.games.get("steam:1"));
    assert_eq!(m.playlist(Some("gog:1")), None);
    assert_eq!(m.playlist(None), None);
    m.mode = MusicMode::Fallback;
    assert_eq!(m.playlist(Some("steam:1")), m.games.get("steam:1"));
    assert_eq!(m.playlist(Some("gog:1")), Some(&m.menu));
    assert_eq!(m.playlist(None), Some(&m.menu));
    assert_eq!(p.theme.to_json().unwrap(), theme);
    let saved = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<ConsolePrefs>(&saved).unwrap().music, p.music);
}

#[test]
fn music_imports_older_single_track_assignments() {
    let p: ConsolePrefs = serde_json::from_value(serde_json::json!({"music": {
        "mode": "fallback", "volume": 40, "defaultTrack": "menu.wav", "tracks": {"steam:1": "game.ogg", "steam:2": ""}
    }}))
    .unwrap();
    assert_eq!(p.music.menu.tracks, ["menu.wav"]);
    assert_eq!(p.music.games["steam:1"].tracks, ["game.ogg"]);
    assert_eq!(p.music.playlist(Some("steam:2")), Some(&p.music.menu));
    assert_eq!(p.music.menu.order, MusicOrder::Sequential);
    assert_eq!(p.music.volume, 40);
    assert_eq!(serde_json::from_value::<ConsolePrefs>(serde_json::to_value(&p).unwrap()).unwrap().music, p.music);
}
