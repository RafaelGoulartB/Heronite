use super::*;
use crate::collection::{filter_games_in_order, filter_games_organized, RankedOrder};
use crate::custom_fields;
use crate::hltb::WikiCache;
use crate::library::tests_support::{game, game_with};
use crate::organize::{group_games, GroupBy, Organize, SortValue};
use crate::text::DateLocale;
use crate::ui_state::{CollectionMode, SavedView, UiState};
use crate::{DataPaths, InstallFilter, Library, ViewQuery};
use serde_json::json;

#[test]
fn the_picker_includes_every_default_and_every_shared_order_once() {
    let all: Vec<&Column> = Column::groups().into_iter().flat_map(|(_, fields)| fields).collect();
    let unique: std::collections::HashSet<_> = all.iter().copied().collect();
    assert_eq!(all.len(), unique.len());
    for spec in ListColumns::default().0 {
        assert!(unique.contains(&spec.field));
    }
    for mode in SortMode::ALL {
        // The Series column sorts its text alone. Series then release date
        // is a composite order chosen from the Sort menu.
        let expected = usize::from(mode != SortMode::SeriesRelease);
        assert_eq!(all.iter().filter(|f| f.sort_mode() == Some(mode)).count(), expected);
    }
    for field in all {
        assert!(!field.label(&[]).is_empty());
        assert_eq!(*field, serde_json::from_value::<Column>(json!(field)).unwrap());
    }
}

#[test]
fn unknown_duplicate_and_malformed_columns_do_not_destroy_valid_neighbours() {
    let spec = json!([
        {"field":"title","width":277}, {"field":"nextYear"}, {"field":"title"}, {"field":{"custom":""}},
        {"field":"rating","width":"large"}, {"field":{"custom":"engine"}}, {"field":"store"}
    ]);
    let columns = ListColumns::from_value(&spec);
    assert_eq!(columns.0.len(), 3);
    assert_eq!(columns.0[0].width, Some(277));
    assert_eq!(columns.index(&Column::Store), Some(2));
    assert_eq!(columns.visible(&CustomFields::default(), false).len(), 2);
    assert_eq!(ListColumns::from_value(&json!([{}])), ListColumns::default());
    assert_eq!(
        ListColumns::from_value(&json!([{"field":{"custom":"gone"}}])).visible(&CustomFields::default(), false),
        [ColumnSpec::new(Column::Title)]
    );
    for invalid in [json!("notes"), json!("rating"), json!({"custom":""}), json!("unknown")] {
        assert_eq!(Column::extra_sort(&invalid), None);
    }
}

#[test]
fn protondb_is_optional_and_keeps_its_position_while_other_columns_change() {
    let fields = CustomFields::default();
    let mut columns = ListColumns::from_value(&json!([
        {"field":"title"}, {"field":"protonDb", "width":166}, {"field":"store"}
    ]));
    let saved = columns.0[1].clone();
    assert!(!Column::ProtonDb.available(&fields, false));
    assert!(Column::ProtonDb.available(&fields, true));
    let mut draft = ListColumns(columns.visible(&fields, false));
    assert_eq!(draft.index(&Column::ProtonDb), None);
    draft.move_to(1, 0);
    columns.apply_visible(&draft, &fields, false);
    assert_eq!(columns.visible(&fields, false), draft.0);
    assert_eq!(columns.visible(&fields, true), [ColumnSpec::new(Column::Store), saved.clone(), ColumnSpec::new(Column::Title)]);

    let mut only = ListColumns(vec![saved.clone()]);
    let fallback = ListColumns(only.visible(&fields, false));
    assert_eq!(fallback.0, [ColumnSpec::new(Column::Title)]);
    only.apply_visible(&fallback, &fields, false);
    assert_eq!(only.visible(&fields, true), [saved]);
}

#[test]
fn a_draft_moves_widths_with_their_fields_and_keeps_one_visible_column() {
    let mut draft = ListColumns::from_value(&json!([{"field":"title","width":310},{"field":"store"}]));
    draft.move_to(0, 1);
    assert_eq!(draft.0[1].width, Some(310));
    draft.move_to(9, 0);
    draft.toggle(Column::Store);
    draft.toggle(Column::Title);
    assert_eq!(draft.0.len(), 1);
    assert_eq!(draft.0[0].width, Some(310));
    draft.toggle(Column::Store);
    assert_eq!(draft.index(&Column::Store), Some(1));
}

#[test]
fn old_preferences_and_a_themes_temporary_override_preserve_the_list() {
    let mut ui = UiState::from_value(&json!({"gridView":false,"focusList":true}));
    assert_eq!(ui.mode, CollectionMode::Focus);
    assert!(ui.focus_list);
    assert_eq!(UiState::from_value(&json!({"gridView":true})).mode, CollectionMode::Grid);
    ui.mode = CollectionMode::List;
    ui.list_columns.move_to(4, 2);
    ui.list_columns.0[1].width = Some(333);
    ui.start_theme(Some(CollectionMode::Grid), Some(false));
    assert_eq!(ui.mode, CollectionMode::Grid);
    let mut loaded = UiState::from_value(&ui.to_value());
    loaded.start_theme(None, None);
    assert_eq!(loaded.mode, CollectionMode::List);
    assert!(loaded.focus_list);
    assert_eq!(loaded.list_columns, ui.list_columns);
    assert_eq!(UiState::from_value(&loaded.to_value()).mode, CollectionMode::List);
    assert_eq!(crate::appearance::StartView::Last.resolve(loaded.mode), CollectionMode::List);
    assert_eq!(crate::appearance::StartView::List.resolve(CollectionMode::Focus), CollectionMode::List);
    loaded.mode = CollectionMode::Focus;
    loaded.start_theme(Some(CollectionMode::List), None);
    assert_eq!(loaded.mode, CollectionMode::List);
    let mut restored = UiState::from_value(&loaded.to_value());
    restored.start_theme(None, None);
    assert_eq!(restored.mode, CollectionMode::Focus);
    loaded.mode = CollectionMode::Grid;
    loaded.start_theme(None, None);
    assert_eq!(loaded.mode, CollectionMode::Grid);
}

#[test]
fn only_as_listed_temporarily_overrides_a_column_sort() {
    let mut ui = UiState::default();
    ui.sort_by_column(Column::Store);
    ui.sort_as_listed();
    ui.end_sort_as_listed();
    assert_eq!(ui.column_sort, Some(Column::Store));
    ui.set_ext_sort(Some("ext:other.test"));
    assert_eq!(ui.view_filters().column_sort, None);
    ui.set_ext_sort(None);
    assert_eq!(ui.builtin_sort(), Some(SortMode::Title));
}

#[test]
fn clicks_switch_between_builtin_and_column_sorts_and_views_restore_them() {
    let dir = tempfile::tempdir().unwrap();
    let paths = crate::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    let mut ui = UiState::default();
    ui.set_ext_sort(Some("ext:other.test"));
    ui.sort_by_column(Column::Playtime);
    assert_eq!(ui.ext_sort, None);
    assert_eq!(ui.sort, SortMode::Playtime);
    assert!(Column::Playtime.descending(ui.sort_descending));
    ui.sort_by_column(Column::Playtime);
    assert!(!Column::Playtime.descending(ui.sort_descending));
    ui.sort_by_column(Column::Store);
    assert!(!Column::Store.descending(ui.sort_descending));
    ui.sort_by_column(Column::Store);
    assert!(Column::Store.descending(ui.sort_descending));
    let saved = ui.view_filters();
    ui.sort_by_column(Column::Cover);
    assert!(ui.shows_view(&saved));
    ui.saved_views.push(SavedView::new("Stores", saved.clone()));
    ui.save(&paths).unwrap();
    let mut loaded = UiState::load(&paths);
    assert!(loaded.shows_view(&saved));
    assert_eq!(loaded.saved_views[0].filters, saved);
    loaded.set_sort(SortMode::Title);
    assert!(!loaded.shows_view(&saved));
    loaded.save(&paths).unwrap();
    assert_eq!(UiState::load(&paths).column_sort, None);
    loaded.apply_view(&saved);
    assert_eq!(loaded.column_sort, Some(Column::Store));
}

#[test]
fn renaming_a_custom_field_preserves_its_value_position_and_sort_and_removal_clears_the_sort() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let id = custom_fields::add(&paths, "Engine").unwrap().fields[0].id.clone();
    let field = Column::Custom(id.clone());
    let g = game("one", "One", |_| {});
    custom_fields::set_values(&paths, &g.key, &[(id.clone(), "Águila".into())]).unwrap();
    custom_fields::rename(&paths, &id, "Game engine").unwrap();
    let lib = Library::load(&paths).unwrap();
    let row = TableGame { game: &g, lib: &lib, organize: &Organize::default(), wiki: &WikiCache::default() };
    assert_eq!(field.label(&lib.custom_fields.fields), "Game engine");
    assert_eq!(row.text(&field, DateLocale::current()).as_deref(), Some("Águila"));
    assert_eq!(row.sort_key(&field), Some(SortValue::Text("aguila".into())));
    let mut ui = UiState::default();
    ui.list_columns.toggle(field.clone());
    ui.list_columns.move_to(ui.list_columns.0.len() - 1, 2);
    ui.sort_by_column(field.clone());
    ui.saved_views.push(SavedView::new("By engine", ui.view_filters()));
    let mut loaded = UiState::from_value(&ui.to_value());
    assert_eq!(loaded.list_columns.visible(&lib.custom_fields, false)[2].field, field);
    assert_eq!(loaded.column_sort, Some(field.clone()));
    assert!(loaded.forget_column(&id));
    assert_eq!(loaded.list_columns.index(&field), None);
    let loaded = UiState::from_value(&loaded.to_value());
    assert_eq!(loaded.column_sort, None);
    assert_eq!(loaded.saved_views[0].filters.column_sort, None);
}

#[test]
fn series_release_round_trips_separately_from_the_list_column_and_grouping() {
    let dir = tempfile::tempdir().unwrap();
    let paths = crate::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    let mut ui = UiState { mode: CollectionMode::List, group_by: GroupBy::Store, ..Default::default() };
    ui.sort_by_column(Column::Series);
    let column = ui.view_filters();
    assert_eq!(column.column_sort, Some(Column::Series));
    ui.set_sort(SortMode::SeriesRelease);
    assert_eq!(ui.column_sort, None);
    assert_eq!(ui.group_by, GroupBy::Store);
    ui.saved_views.push(SavedView::new("Chronological", ui.view_filters()));
    ui.save(&paths).unwrap();
    let mut loaded = UiState::load(&paths);
    assert_eq!(loaded.builtin_sort(), Some(SortMode::SeriesRelease));
    assert_eq!(loaded.view_filters().to_value()["sort"], "seriesRelease");
    loaded.apply_view(&column);
    assert_eq!(loaded.column_sort, Some(Column::Series));
    let saved = loaded.saved_views.remove(0);
    loaded.apply_view(&saved.filters);
    assert!(loaded.shows_view(&ui.view_filters()));
}

#[test]
fn a_multi_value_column_shows_all_items_and_sorts_by_the_first_after_filtering() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::load(&DataPaths::at(dir.path())).unwrap();
    let games = vec![
        game("a", "Moon one", |s| {
            s.installed = true;
            s.genres = vec!["RPG".into(), "Adventure".into()];
        }),
        game("b", "Moon two", |s| {
            s.installed = true;
            s.genres = vec!["Action".into()];
        }),
        game("c", "Moon six", |s| s.installed = true),
        game("d", "Moon ten", |s| s.genres = vec!["Shooter".into()]),
        game("e", "Sun", |s| s.installed = true),
    ];
    let o = Organize::default();
    let row = TableGame { game: &games[0], lib: &lib, organize: &o, wiki: &WikiCache::default() };
    assert_eq!(row.text(&Column::Genres, DateLocale::current()).as_deref(), Some("RPG, Adventure"));
    let q = ViewQuery { search: "moon".into(), install: InstallFilter::Installed, ..Default::default() };
    let rank =
        |game: &crate::CollectionGame| TableGame { game, lib: &lib, organize: &o, wiki: &WikiCache::default() }.sort_key(&Column::Genres);
    for (descending, expected) in [(false, ["b", "a", "c"]), (true, ["a", "b", "c"])] {
        let order = RankedOrder { rank: &rank, descending };
        let filtered = filter_games_in_order(&games, &q, &|_| true, &o, Some(&order));
        let groups = group_games(&filtered, GroupBy::Installed, &o);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].games.iter().map(|g| g.app_name.as_str()).collect::<Vec<_>>(), expected);
    }
}

#[test]
fn how_long_to_beat_columns_use_cached_minutes_and_sort_missing_estimates_last() {
    use HltbTime::*;
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    crate::json_store::write(
        &paths.wiki_game_info(),
        &json!({
            "Store title": {"howlongtobeat":{"mainStory": 2.5, "mainExtra": 12.25, "completionist": 20}},
            "Second": {"howlongtobeat":{"mainStory": 10, "mainExtra": 11, "completionist": 0}},
            "Third": {"howlongtobeat":{"completionist": 0.5}},
        }),
    )
    .unwrap();
    let lib = Library::load(&paths).unwrap();
    let wiki = WikiCache::load(&paths);
    let games =
        vec![game("a", "Renamed", |s| s.store_title = Some("Store title".into())), game("b", "Second", |_| {}), game("c", "Third", |_| {})];
    let o = Organize::default();
    let row = TableGame { game: &games[0], lib: &lib, organize: &o, wiki: &wiki };
    let mut ui = UiState::default();
    for (time, label, expected) in
        [(MainStory, "2h 30m", ["b", "a", "c"]), (MainExtra, "12h 15m", ["a", "b", "c"]), (Completionist, "20h", ["a", "c", "b"])]
    {
        let field = Column::Hltb(time);
        ui.list_columns.toggle(field.clone());
        ui.sort_by_column(field.clone());
        let state = UiState::from_value(&ui.to_value());
        assert_eq!(state.column_sort.as_ref(), Some(&field));
        assert!(state.list_columns.index(&field).is_some());
        assert_eq!(row.text(&field, DateLocale::current()).as_deref(), Some(label));
        let rank = |game: &crate::CollectionGame| TableGame { game, lib: &lib, organize: &o, wiki: &wiki }.sort_key(&field);
        for (reverse, order) in [(false, expected), (true, [expected[1], expected[0], expected[2]])] {
            let sort = RankedOrder { rank: &rank, descending: field.descending(reverse) };
            let sorted = filter_games_in_order(&games, &ViewQuery::default(), &|_| true, &o, Some(&sort));
            assert_eq!(sorted.iter().map(|g| g.app_name.as_str()).collect::<Vec<_>>(), order);
            let missing = TableGame { game: &sorted[2], lib: &lib, organize: &o, wiki: &wiki };
            assert_eq!(missing.text(&field, DateLocale::current()), None);
        }
    }
}

#[test]
fn missing_values_have_no_text_and_stay_last_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::load(&DataPaths::at(dir.path())).unwrap();
    let games = vec![
        game("a", "Alpha", |_| {}),
        game("b", "Bravo", |s| {
            s.minutes = 40;
            s.last_played = Some("2025-05-04T02:00:00+03:00".into());
        }),
        game("c", "Charlie", |s| {
            s.minutes = 100;
            s.last_played = Some("2025-05-04T00:00:00Z".into());
        }),
    ];
    let o = Organize::default();
    let empty = TableGame { game: &games[0], lib: &lib, organize: &o, wiki: &WikiCache::default() };
    for field in
        [Column::Playtime, Column::Rating, Column::ReleaseDate, Column::LastPlayed, Column::Genres, Column::ProtonDb, Column::Notes]
    {
        assert_eq!(empty.text(&field, DateLocale::current()), None);
    }
    for field in [Column::NoPlaytime, Column::NoCover, Column::NoRating, Column::NoGenre, Column::NoReleaseDate] {
        assert_eq!(empty.sort_key(&field), Some(SortValue::Num(1)));
    }
    for sort in [SortMode::Playtime, SortMode::LastPlayed] {
        for (descending, expected) in [(false, ["c", "b", "a"]), (true, ["b", "c", "a"])] {
            let q = ViewQuery { sort, descending, ..Default::default() };
            let sorted = filter_games_organized(&games, &q, &|_| true, &o);
            assert_eq!(sorted.iter().map(|g| g.app_name.as_str()).collect::<Vec<_>>(), expected);
        }
    }
}

#[test]
fn cover_flag_reads_the_source_and_skips_placeholders_without_opening_a_file() {
    let game = |value: &str| game_with("game", "sideload", |info, _, _, _, _| info.art_square = Some(value.to_owned()));
    assert!(!crate::art::has_cover_source(&game("fallback")));
    assert!(crate::art::has_cover_source(&game("/offline/library/poster.png")));
}

#[test]
fn missing_flags_agree_with_the_displayed_columns_and_sort_missing_games_first() {
    use crate::num::JsNum;
    use crate::organize::GameExtras;
    use Column::*;

    let dir = tempfile::tempdir().unwrap();
    let lib = Library::load(&DataPaths::at(dir.path())).unwrap();
    let full = game_with("full", "sideload", |info, _, md, _, _| {
        info.is_installed = true;
        md.release_date = Some("Q3 2024".into());
        md.critic_score = Some(JsNum(81.));
        md.description = Some("A description.".into());
        md.developers = vec!["Dev".into()];
        md.publishers = vec!["Pub".into()];
        md.genres = vec!["Puzzle".into()];
        md.platforms = vec!["PC".into()];
        md.igdb_id = Some(JsNum(123.));
    });
    let empty = game("empty", "Empty", |_| {});
    let mut extras = GameExtras::default();
    extras.sizes.insert(full.key.clone(), 2048);
    let ratings = std::collections::HashMap::from([(full.key.clone(), 80)]);
    let organize = Organize { extras: Some(&extras), ratings: Some(&ratings), ..Default::default() };
    for (g, absent) in [(&empty, true), (&full, false)] {
        let row = TableGame { game: g, lib: &lib, organize: &organize, wiki: &WikiCache::default() };
        for (field, flag) in [
            (Rating, NoRating),
            (ReleaseDate, NoReleaseDate),
            (Genres, NoGenre),
            (Developers, NoDeveloper),
            (Publishers, NoPublisher),
            (Platforms, NoPlatforms),
            (CriticScore, NoCriticScore),
            (Description, NoDescription),
            (InstallSize, NoInstallSize),
        ] {
            let missing = if field == InstallSize {
                crate::organize::sort_value(g, SortMode::InstallSize, &organize).is_none()
            } else {
                row.text(&field, DateLocale::current()).is_none()
            };
            assert_eq!(missing, absent, "{field:?}");
            assert_eq!(row.missing(&flag), Some(missing), "{flag:?}");
            assert!(flag.descending(false));
            assert_eq!(row.sort_key(&flag), Some(SortValue::Num(i64::from(missing))));
        }
        assert_eq!(row.missing(&Installed), None);
        assert_eq!(row.sort_key(&IgdbId), (!absent).then_some(SortValue::Num(123)));
    }
}

#[test]
fn imported_names_folders_and_identifiers_are_independent_columns() {
    use Column::*;
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::load(&DataPaths::at(dir.path())).unwrap();
    let game = game_with("demo", "sideload", |info, _, md, meta, _| {
        info.title = "Store title".into();
        md.title = Some("My title".into());
        md.sort_name = Some("Title, My".into());
        info.rest.insert(crate::models::OTHER_INSTALLS.into(), json!(["/a/copy", "/b/copy"]));
        meta.windows_install_directory = Some(r"C:\Games\Example\".into());
        meta.launcher_args = Some("--windowed".into());
        meta.plugin_id = Some("import".into());
        meta.platform_id = Some("console".into());
        meta.emulator_id = Some("test".into());
        meta.emulator_profile_id = Some("standard".into());
    });
    let row = TableGame { game: &game, lib: &lib, organize: &Organize::default(), wiki: &WikiCache::default() };
    for (column, value) in [
        (Title, "My title"),
        (OriginalTitle, "Store title"),
        (SortName, "Title, My"),
        (FolderName, "Example"),
        (OtherInstalls, "/a/copy, /b/copy"),
        (LaunchArguments, "--windowed"),
        (PluginId, "import"),
        (PlatformId, "console"),
        (EmulatorId, "test"),
        (EmulatorProfileId, "standard"),
        (GameKey, game.key.as_str()),
        (Copies, "1"),
    ] {
        assert_eq!(row.text(&column, DateLocale::current()).as_deref(), Some(value), "{column:?}");
    }
    assert_eq!(row.sort_key(&OtherInstalls), Some(SortValue::Text("/a/copy".into())));
    assert_eq!(row.sort_key(&Copies), Some(SortValue::Num(1)));
}

#[test]
fn table_uses_the_same_store_details_as_focus_and_keeps_unknown_booleans_blank() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::load(&DataPaths::at(dir.path())).unwrap();
    let game = game_with("demo", "itch", |info, _, md, meta, _| {
        info.extra = Some(json!({"itchCollections":["First", "first", "More"], "about":{"description":"Overview"}}));
        info.acquired = Some("2023-05-21T01:00:00Z".into());
        md.websites = vec!["https://example.org".into(), "https://example.net".into()];
        meta.selected_rom_path = Some("/roms/game.bin".into());
    });
    let row = TableGame { game: &game, lib: &lib, organize: &Organize::default(), wiki: &WikiCache::default() };
    let text = |c| row.text(&c, DateLocale::current());
    assert_eq!(text(Column::ItchCollections), Some(game.details().itch_collections.join(", ")));
    assert_eq!(row.sort_key(&Column::ItchCollections), Some(SortValue::Text("first".into())));
    assert_eq!(text(Column::Description).as_deref(), Some("Overview"));
    assert_eq!(row.sort_key(&Column::NoDescription), Some(SortValue::Num(0)));
    assert_eq!(text(Column::Websites).as_deref(), Some("https://example.org, https://example.net"));
    assert_eq!(text(Column::LinuxNative), None);
    assert_eq!(row.sort_key(&Column::LinuxNative), None);
    assert_eq!(text(Column::RomPath).as_deref(), Some("/roms/game.bin"));
    assert!(matches!(row.sort_key(&Column::Acquired), Some(SortValue::Num(_))));
    assert_eq!(text(Column::DateAdded), None);
}
