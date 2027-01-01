use super::*;
use crate::launchers::LAUNCH_KIND;
use crate::library::tests_support::game_with;
use crate::num::JsNum;

fn copy(runner: &str, app: &str, title: &str, igdb: Option<f64>, steam: Option<&str>) -> Arc<CollectionGame> {
    game_with(app, runner, |info, _, md, meta, _| {
        info.title = title.into();
        md.igdb_id = igdb.map(JsNum);
        md.steam_app_id = steam.map(str::to_string);
        meta.source = String::new();
        meta.launch_kind = String::new();
    })
}

fn keys(groups: &CopyGroups) -> Vec<Vec<&str>> {
    let mut v: Vec<Vec<&str>> = groups.groups.iter().map(|g| g.members.iter().map(String::as_str).collect()).collect();
    v.sort();
    v
}

#[test]
fn galaxy_trusts_the_store_release_not_the_title_and_respects_unlinking() {
    for (release, runner, name) in [("gog_17", "gog", "17"), ("epic_Moon", "legendary", "Moon"), ("steam_23", "sideload", "steam_23")] {
        let mut store = game_with(name, runner, |_, _, _, meta, _| {
            if runner == "sideload" {
                meta.source = "steam".into();
                meta.launch_kind = "steam-uri".into();
                meta.steam_app_id = Some("23".into());
            }
        });
        let mut galaxy = game_with("galaxy_1", "sideload", |info, _, _, meta, _| {
            info.title = "Edited in Galaxy".into();
            meta.source = "galaxy".into();
            meta.launch_kind = LAUNCH_KIND.into();
            meta.store_game_id = Some(release.into());
        });
        Arc::get_mut(&mut store).unwrap().playtime_minutes = 50;
        Arc::get_mut(&mut galaxy).unwrap().playtime_minutes = 80;
        let apart = CopiesFile { apart: vec![[store.key.clone(), galaxy.key.clone()]], ..Default::default() };
        let other = copy(runner, "99", "Edited in Galaxy", None, None);
        let games = [store, galaxy, other];
        let linked = groups(&games, &CopiesFile::default());
        assert_eq!(linked.get(&games[0].key).unwrap().members.len(), 2);
        assert_eq!(linked.get(&games[0].key).unwrap().members[0], games[0].key, "keep the store's Install action");
        assert!(linked.get(&games[2].key).is_none());
        assert_eq!(totals(games.iter().map(Arc::as_ref)).playtime_minutes, 80);
        assert!(groups(&games, &apart).is_empty());
    }
}

#[test]
fn galaxy_mirrors_preserve_store_groups_even_when_the_steam_entry_was_folded_in() {
    let gog = copy("gog", "17", "Moon", Some(123.), None);
    let steam = game_with("steam_23", "sideload", |info, _, md, meta, _| {
        info.title = "Moon".into();
        md.igdb_id = Some(JsNum(123.));
        meta.launch_kind = "steam-uri".into();
        meta.steam_app_id = Some("23".into());
    });
    let mirror = |release: &str| {
        game_with(&format!("galaxy_1_{release}"), "sideload", |info, _, md, meta, _| {
            info.title = "Moon".into();
            md.igdb_id = Some(JsNum(123.));
            meta.source = "galaxy".into();
            meta.launch_kind = LAUNCH_KIND.into();
            meta.store_game_id = Some(release.into());
        })
    };
    let mut games = vec![gog, mirror("gog_17"), mirror("steam_23"), steam];
    let grouped = groups(&games, &CopiesFile::default());
    assert_eq!(grouped.get("gog_17").unwrap().members.len(), 4);
    let apart = CopiesFile { apart: vec![[games[1].key.clone(), games[3].key.clone()]], ..Default::default() };
    assert_eq!(groups(&games, &apart).get("gog_17").unwrap().members.len(), 3);

    let unmatched = [games[0].clone(), games[3].clone(), mirror("epic_Moon"), mirror("amazon_x")];
    let grouped = groups(&unmatched, &CopiesFile::default());
    assert_eq!(grouped.get("gog_17").unwrap().members.len(), 4);

    games.pop();
    let store = Arc::make_mut(&mut games[0]);
    store.steam_link = Some(Box::new(crate::library::SteamLink { app_id: "23".into(), installed: true }));
    store.via_steam = true;
    store.steam_launch_id = Some("23".into());
    store.playtime_minutes = 732;
    Arc::make_mut(&mut games[1]).playtime_minutes = 1487;
    Arc::make_mut(&mut games[2]).title = "Renamed Steam release".into();
    Arc::make_mut(&mut games[2]).playtime_minutes = 182;
    let grouped = groups(&games, &CopiesFile::default());
    assert_eq!(grouped.get("gog_17").unwrap().members.len(), 3);
    assert_eq!(totals(games.iter().map(Arc::as_ref)).playtime_minutes, 1487);
    assert_eq!(totals(games.iter().rev().map(Arc::as_ref)).playtime_minutes, 1487);
}

#[test]
fn a_shared_id_and_title_link_copies_of_different_stores() {
    let games = [
        copy("gog", "1", "The Witcher® 3", Some(1942.0), None),
        copy("legendary", "w3", "the witcher 3", Some(1942.0), None),
        copy("nile", "a", "Hades", None, Some("1145360")),
        copy("gog", "2", "HADES™", None, Some("1145360")),
    ];
    let g = groups(&games, &CopiesFile::default());
    assert_eq!(keys(&g), [vec!["gog_1", "legendary_w3"], vec!["gog_2", "nile_a"]]);
    assert!(!g.get("gog_1").unwrap().chosen && !g.get("gog_1").unwrap().manual);
}

#[test]
fn ids_alone_titles_alone_editions_and_one_store_never_link() {
    let games = [
        copy("gog", "1", "Fallout 3", Some(10.0), None),
        copy("legendary", "f3", "Fallout 3 Game of the Year Edition", Some(10.0), None),
        copy("gog", "2", "Portal", Some(1.0), None),
        copy("legendary", "p", "Portal", Some(2.0), None),
        copy("nile", "p", "Portal", None, None),
        copy("legendary", "x1", "Control", Some(5.0), None),
        copy("legendary", "x2", "Control", Some(5.0), None),
    ];
    assert!(groups(&games, &CopiesFile::default()).is_empty());
}

#[test]
fn an_ungrouped_pair_stays_apart_and_a_manual_link_joins_anything() {
    let games = [
        copy("gog", "1", "Fallout 3", Some(10.0), None),
        copy("legendary", "f3", "Fallout 3", Some(10.0), None),
        copy("nile", "goty", "Fallout 3 GOTY", None, None),
    ];
    let file = CopiesFile { apart: vec![["legendary_f3".into(), "gog_1".into()]], ..Default::default() };
    assert!(groups(&games, &file).is_empty());

    let file = CopiesFile { links: vec![vec!["gog_1".into(), "nile_goty".into(), "gone_key".into()]], ..Default::default() };
    let g = groups(&games, &file);
    assert_eq!(keys(&g), [vec!["gog_1", "legendary_f3", "nile_goty"]]);
    assert!(g.get("nile_goty").unwrap().manual);
}

/// #606: a game unlinked from Steam is no copy of the Steam game it shares a title and an IGDB
/// id with (IGDB matched the Steam game too), so its group brings back no Steam copy or
/// trailer; a link the user makes by hand still joins them.
#[test]
fn a_game_unlinked_from_steam_is_no_copy_of_a_steam_game() {
    let steam = game_with("steam_9", "sideload", |info, _, md, meta, _| {
        info.title = "UNI".into();
        md.igdb_id = Some(JsNum(77.0));
        meta.launch_kind = "steam-uri".into();
        meta.steam_app_id = Some("9".into());
    });
    let uni = |not_on: &[&str]| {
        let not_on: Vec<String> = not_on.iter().map(|s| s.to_string()).collect();
        game_with("uni", "sideload", |info, _, md, meta, _| {
            info.title = "UNI".into();
            md.igdb_id = Some(JsNum(77.0));
            md.extra.insert("notOn".into(), serde_json::json!(not_on));
            meta.source = "manual".into();
            meta.launch_kind = "executable".into();
        })
    };
    let linked = [steam.clone(), uni(&[])];
    assert_eq!(keys(&groups(&linked, &CopiesFile::default())), [vec!["sideload_steam_9", "sideload_uni"]]);

    let games = [steam, uni(&["steam"])];
    let g = groups(&games, &CopiesFile::default());
    assert!(g.is_empty());
    assert!(g.suggested("sideload_uni").is_empty());

    let file = CopiesFile { links: vec![vec!["sideload_uni".into(), "sideload_steam_9".into()]], ..Default::default() };
    assert_eq!(keys(&groups(&games, &file)), [vec!["sideload_steam_9", "sideload_uni"]]);

    let mirror = game_with("galaxy_1_steam_9", "sideload", |info, _, md, meta, _| {
        info.title = "UNI".into();
        md.igdb_id = Some(JsNum(77.0));
        meta.source = "galaxy".into();
        meta.launch_kind = LAUNCH_KIND.into();
        meta.store_game_id = Some("steam_9".into());
    });
    assert!(!groups(&[mirror.clone(), uni(&[])], &CopiesFile::default()).is_empty());
    assert!(groups(&[mirror, uni(&["steam"])], &CopiesFile::default()).is_empty());
}

fn paths() -> (tempfile::TempDir, DataPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    (dir, paths)
}

#[test]
fn decisions_round_trip_and_keep_unknown_fields() {
    let (_dir, paths) = paths();
    std::fs::create_dir_all(paths.local_library()).unwrap();
    std::fs::write(paths.copies(), r#"{"future":{"x":1},"links":[["a","b"]]}"#).unwrap();
    link(&paths, &["b".into(), "c".into()]).unwrap();
    set_preferred(&paths, "c", &["a".into(), "b".into(), "c".into()]).unwrap();
    let file = CopiesFile::read(&paths);
    assert_eq!(file.links, [vec!["a", "b", "c"]]);
    assert_eq!(file.preferred, ["c"]);
    assert_eq!(file.extra["future"], serde_json::json!({"x": 1}));

    set_preferred(&paths, "a", &["a".into(), "b".into(), "c".into()]).unwrap();
    assert_eq!(CopiesFile::read(&paths).preferred, ["a"]);

    unlink(&paths, &["a".into(), "b".into(), "c".into()]).unwrap();
    let file = CopiesFile::read(&paths);
    assert!(file.links.is_empty() && file.preferred.is_empty());
    assert_eq!(file.apart.len(), 3);
    assert_eq!(file.extra["future"], serde_json::json!({"x": 1}));

    link(&paths, &["a".into(), "b".into()]).unwrap();
    let file = CopiesFile::read(&paths);
    assert_eq!(file.apart, [["a".to_string(), "c".to_string()], ["b".to_string(), "c".to_string()]]);
}

#[test]
fn groups_survive_reloads_and_refreshes_and_every_record_stays() {
    use crate::library::Library;
    let (_dir, paths) = paths();
    let w = |p: std::path::PathBuf, s: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    let gog = r#"{"games":[{"runner":"gog","app_name":"1","title":"Hades","install":{}}],"__timestamp":{"games":"x"}}"#;
    w(paths.gog_library(), gog);
    w(
        paths.legendary_library(),
        r#"{"library":[{"runner":"legendary","app_name":"h","title":"HADES","install":{}},
                       {"runner":"legendary","app_name":"c","title":"Celeste","install":{}}],
            "__timestamp":{"library":"x"}}"#,
    );
    w(paths.gog_installed(), r#"{"installed":[{"appName":"1","install_path":"/games/hades","platform":"windows"}]}"#);
    w(
        paths.metadata(),
        r#"{"games":{"gog:1":{"appName":"1","runner":"gog","igdbId":113},
                     "legendary:h":{"appName":"h","runner":"legendary","igdbId":113}}}"#,
    );
    w(paths.timestamps(), r#"{"1":{"totalPlayed":60},"h":{"totalPlayed":45,"lastPlayed":"2026-05-01T00:00:00.000Z"}}"#);
    let sessions = r#"{"sessions":{"h":[{"startedAt":"2026-05-01T00:00:00.000Z","endedAt":"2026-05-01T00:45:00.000Z","elapsedSeconds":2700,"source":"heroic"}]}}"#;
    w(paths.sessions(), sessions);

    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.games.len(), 3, "both copies stay entries of their own");
    let order: Vec<&str> = lib.copies_of("legendary_h").iter().map(|g| g.key.as_str()).collect();
    assert_eq!(order, ["gog_1", "legendary_h"], "the installed copy first");
    assert_eq!(lib.launch_copy("legendary_h").unwrap().key, "gog_1");
    assert_eq!(lib.copy_totals("gog_1").playtime_minutes, 105);
    assert_eq!(lib.copies_of("legendary_c").len(), 1);
    assert_eq!(lib.launch_copy("legendary_c").unwrap().key, "legendary_c");

    set_preferred(&paths, "legendary_h", &["gog_1".into(), "legendary_h".into()]).unwrap();
    w(paths.gog_library(), gog);
    let lib = Library::load(&paths).unwrap();
    assert!(lib.copies.get("gog_1").unwrap().chosen);
    assert_eq!(lib.copies_of("gog_1")[0].key, "legendary_h");
    assert_eq!(lib.launch_copy("legendary_h").unwrap().key, "gog_1");

    w(paths.gog_library(), r#"{"games":[],"__timestamp":{"games":"x"}}"#);
    let lib = Library::load(&paths).unwrap();
    assert!(lib.copies.is_empty());
    w(paths.gog_library(), gog);
    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.copies_of("gog_1")[0].key, "legendary_h");

    unlink(&paths, &["gog_1".into(), "legendary_h".into()]).unwrap();
    let lib = Library::load(&paths).unwrap();
    assert!(lib.copies.is_empty());
    assert_eq!(lib.games.len(), 3);
    assert_eq!(lib.get("gog_1").unwrap().playtime_minutes, 60);
    assert_eq!(lib.get("legendary_h").unwrap().playtime_minutes, 45);
    assert_eq!(lib.get("legendary_h").unwrap().sessions.as_ref().map(|s| s.len()), Some(1));
    assert_eq!(std::fs::read_to_string(paths.sessions()).unwrap(), sessions);
}

fn rom(app: &str, title: &str, system: &str) -> Arc<CollectionGame> {
    game_with(app, "sideload", |info, _, _, meta, _| {
        info.title = title.into();
        meta.source = "emulator".into();
        meta.launch_kind = "emulator".into();
        meta.platform_id = Some(system.into());
    })
}

#[test]
fn versions_of_a_rom_merge_together_unless_the_user_keeps_some_apart() {
    let (snes, gba) = ("nintendo_super_nes", "nintendo_gameboyadvance");
    let games = [
        rom("usa", "Super Metroid (USA)", snes),
        rom("hack", "Super Metroid (Hack Redux)", snes),
        rom("pt", "Super Metroid [T-Pt]", snes),
        rom("gba", "Super Metroid", gba),
        rom("other", "F-Zero", snes),
        rom("d1", "Riven (Disc 1)", snes),
        rom("d2", "Riven (Disc 2)", snes),
    ];
    let key = |app: &str| format!("sideload_{app}");
    let all = vec![key("usa"), key("hack"), key("pt")];
    assert_eq!(groups(&games, &CopiesFile::default()).versions, std::slice::from_ref(&all));

    let (_dir, paths) = paths();
    link_versions(&paths, &[all[..2].to_vec(), vec![key("other")]]).unwrap();
    let file = CopiesFile::read(&paths);
    assert_eq!(file.links.len(), 1, "a game alone links nothing");
    assert_eq!(groups(&games, &file).versions, std::slice::from_ref(&all), "one version is still out");

    keep_apart(&paths, &all).unwrap();
    let file = CopiesFile::read(&paths);
    assert_eq!((file.links.len(), file.apart.len()), (1, 2), "the linked pair stays linked");
    let kept = groups(&games, &file);
    assert!(kept.versions.is_empty() && kept.suggested(&key("pt")).is_empty());

    // A stale batch cannot override the separation. An explicit manual link can.
    assert!(link_versions(&paths, std::slice::from_ref(&all)).is_err());
    assert_eq!(CopiesFile::read(&paths), file);
    link(&paths, &all).unwrap();
    let merged = groups(&games, &CopiesFile::read(&paths));
    assert_eq!(merged.get(&key("pt")).unwrap().members.len(), 3);
    assert!(merged.versions.is_empty());
}

#[test]
fn version_batches_never_bridge_other_groups_or_pull_in_missing_copies() {
    let games = [
        rom("a", "Alpha (USA)", "snes"),
        rom("b", "Alpha (Japan)", "snes"),
        rom("c", "Beta (USA)", "snes"),
        rom("d", "Beta (Japan)", "snes"),
    ];
    let key = |i: usize| games[i].key.clone();
    let (_dir, paths) = paths();
    let batch = groups(&games, &CopiesFile::default()).versions;
    assert_eq!(batch.len(), 2);
    let before = link_versions(&paths, &batch).unwrap();
    assert_eq!(CopiesFile::read(&paths).links, batch);
    restore(&paths, &before).unwrap();

    link(&paths, &[key(0), key(2)]).unwrap();
    keep_apart(&paths, &[key(1), key(3)]).unwrap();
    let file = CopiesFile::read(&paths);
    assert!(groups(&games, &file).versions.is_empty());
    assert!(groups(&games[..2], &file).versions.is_empty());
    assert!(link_versions(&paths, &batch).is_err());
    assert_eq!(CopiesFile::read(&paths), file);
}

#[test]
fn a_multi_system_emulator_needs_a_matching_profile_when_the_system_is_unknown() {
    let legacy = |app: &str, profile: Option<&str>| {
        game_with(app, "sideload", |info, _, _, meta, _| {
            info.title = "Aladdin".into();
            meta.launch_kind = "emulator".into();
            meta.emulator_id = Some("retroarch".into());
            meta.emulator_profile_id = profile.map(str::to_owned);
        })
    };
    let games = [legacy("a", Some("snes")), legacy("b", Some("gba")), legacy("c", None), legacy("d", None)];
    let copies = groups(&games, &CopiesFile::default());
    assert!(copies.versions.is_empty() && copies.suggested("sideload_a").is_empty());
    let same = [games[0].clone(), legacy("e", Some("snes"))];
    assert_eq!(groups(&same, &CopiesFile::default()).versions.len(), 1);
}

#[test]
fn discs_imported_separately_are_not_offered_as_versions_of_a_clean_title() {
    let disc = |app: &str, path: &str, name: &str| {
        game_with(app, "sideload", |info, _, _, meta, _| {
            info.title = "Riven".into();
            meta.launch_kind = "emulator".into();
            meta.platform_id = Some("sony_playstation".into());
            meta.roms = Some(vec![crate::models::LocalGameRom { name: Some(name.into()), path: path.into(), ..Default::default() }]);
        })
    };
    let games = [
        disc("a", "CD1/Riven (Disc 1).chd", "Riven"),
        disc("b", r"CD2\Riven [Disk 2].chd", "Riven"),
        disc("c", "Riven.chd", "Disc 3"),
        rom("d", "Riven", "sony_playstation"),
    ];
    let copies = groups(&games, &CopiesFile::default());
    assert!(copies.versions.is_empty() && copies.suggested("sideload_d").is_empty());
}
