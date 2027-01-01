use std::path::{Path, PathBuf};

use heronite_data::game_actions::{self, Action, TrackBy, Tracking};
use heronite_data::{json_store::write, DataPaths};
use serde_json::{json, Value};

use super::command::Arguments;
use super::{Index, SteamLocator};

struct Games {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    root: PathBuf,
    steam: SteamLocator,
}

impl Games {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let steam_path = home.join("steam");
        let paths = DataPaths::at(home.join("data"));
        let root = home.join("Games");
        let steam = SteamLocator { home, steam_path: steam_path.clone(), system_roots: vec![], platform_roots: vec![steam_path] };
        Self { _dir: dir, paths, root, steam }
    }

    fn sideload(&self, games: Value, meta: Value) {
        write(&self.paths.sideload_library(), &json!({"games": games})).unwrap();
        write(&self.paths.local_meta(), &json!({"games": meta})).unwrap();
    }

    fn index(&self) -> Index {
        Index::load(&self.paths, &self.steam).unwrap()
    }
}

fn game(app: &str, folder: &Path, exe: impl AsRef<Path>) -> Value {
    json!({"runner": "sideload", "app_name": app, "title": app, "is_installed": true,
        "install": {"install_path": folder, "executable": exe.as_ref()}})
}

fn meta(app: &str, kind: &str, source: &str) -> Value {
    json!({"appName": app, "runner": "sideload", "launchKind": kind, "source": source})
}

fn matched<'a>(index: &'a Index, path: &Path) -> Option<&'a str> {
    let hit = index.identify(path, None, || panic!("no command line needed"))?;
    Some(&index.targets[hit.slot].game.app_name)
}

#[test]
fn clients_and_imported_launchers_match_the_game_in_its_own_folder() {
    let g = Games::new();
    let mut apps = Vec::new();
    let mut entries = json!({});
    for source in ["battlenet", "ea", "ubisoft", "rockstar", "lutris", "bottles", "faugus", "playnite"] {
        let kind = if heronite_data::clients::Client::from_id(source).is_some() { "client" } else { "launcher" };
        apps.push(game(source, &g.root.join(source), ""));
        entries[source] = meta(source, kind, source);
    }
    g.sideload(json!(apps), entries);
    let index = g.index();
    for app in apps {
        let name = app["app_name"].as_str().unwrap();
        let folder = g.root.join(name);
        assert_eq!(matched(&index, &folder.join("bin/Game.exe")), Some(name));
        for other in ["Launcher.exe", "upc.exe", "Agent.exe", "Uninstall.exe", "CrashReportClient.exe", "Chrome.exe", "Steam.exe"] {
            assert_eq!(matched(&index, &folder.join(other)), None, "{other}");
        }
    }
    assert_eq!(matched(&index, &g.root.join("ea2/bin/Game.exe")), None);
}

#[test]
fn store_installs_relative_programs_and_other_copies() {
    let g = Games::new();
    for (runner, path) in [("legendary", g.paths.legendary_library()), ("itch", g.paths.itch_library()), ("nile", g.paths.nile_library())] {
        let mut entry = game(runner, &g.root.join(runner), "bin/Game.exe");
        entry["runner"] = json!(runner);
        entry["heroniteOtherInstalls"] = json!([g.root.join(format!("{runner}-old"))]);
        write(&path, &json!({"__timestamp":{"library":"1"}, "library":[entry]})).unwrap();
    }
    write(&g.paths.gog_library(), &json!({"__timestamp":{"games":"1"},"games":[{"runner":"gog","app_name":"42","title":"A"}]})).unwrap();
    write(&g.paths.gog_installed(), &json!({"installed":[{"appName":"42","install_path":g.root.join("gog")}]})).unwrap();
    let index = g.index();
    for runner in ["legendary", "itch", "nile"] {
        assert_eq!(matched(&index, &g.root.join(runner).join("bin/Game.exe")), Some(runner));
        assert_eq!(matched(&index, &g.root.join(runner).join("Win64/Game-Shipping.exe")), Some(runner));
    }
    assert_eq!(matched(&index, &g.root.join("itch-old/Game")), Some("itch"));
    assert_eq!(matched(&index, &g.root.join("gog/Game.exe")), Some("42"));
}

#[test]
fn galaxy_tracks_its_folder_without_displacing_the_store_or_explicit_tracking() {
    let g = Games::new();
    let folder = g.root.join("Amber Horizon");
    let exe = folder.join("bin/Game.exe");
    let mut details = meta("galaxy_1", "launcher", "galaxy");
    details["storeGameId"] = json!("gog_42");
    g.sideload(json!([game("galaxy_1", &folder, "")]), json!({"galaxy_1":details}));
    assert_eq!(matched(&g.index(), &exe), Some("galaxy_1"));
    write(&g.paths.gog_library(), &json!({"__timestamp":{"games":"1"},"games":[{"runner":"gog","app_name":"42","title":"Amber Horizon"}]}))
        .unwrap();
    write(&g.paths.gog_installed(), &json!({"installed":[{"appName":"42","install_path":folder}]})).unwrap();
    assert_eq!(matched(&g.index(), &exe), Some("42"));
    game_actions::set_tracking(&g.paths, "gog_42", &Tracking { ignore_outside: true, ..Default::default() }).unwrap();
    assert_eq!(matched(&g.index(), &exe), None);
    let track = Tracking { by: TrackBy::Chosen, target: exe.display().to_string(), ignore_outside: false };
    game_actions::set_tracking(&g.paths, "gog_42", &track).unwrap();
    assert_eq!(matched(&g.index(), &exe), Some("42"));
    assert_eq!(matched(&g.index(), &folder.join("bin/Other.exe")), None);
    game_actions::set_tracking(&g.paths, "gog_42", &Tracking::default()).unwrap();
    game_actions::set_tracking(&g.paths, "sideload_galaxy_1", &track).unwrap();
    assert_eq!(matched(&g.index(), &exe), Some("galaxy_1"));
}

#[test]
fn a_game_added_to_galaxy_by_hand_does_not_claim_a_stores_binary_subfolder() {
    let g = Games::new();
    let folder = g.root.join("Moon");
    let bin = folder.join("Binaries/Win64");
    let mut epic = game("Moon", &folder, "Moon.exe");
    epic["runner"] = json!("legendary");
    write(&g.paths.legendary_library(), &json!({"__timestamp":{"library":"1"}, "library":[epic]})).unwrap();
    let mut details = meta("galaxy_manual", "launcher", "galaxy");
    details["storeGameId"] = json!("generic_123");
    g.sideload(json!([game("galaxy_manual", &bin, "")]), json!({"galaxy_manual":details}));
    assert_eq!(matched(&g.index(), &bin.join("Moon-Win64-Shipping.exe")), Some("Moon"));
    game_actions::set_tracking(&g.paths, "legendary_Moon", &Tracking { by: TrackBy::Started, ..Default::default() }).unwrap();
    let index = g.index();
    assert_eq!(matched(&index, &folder.join("Moon.exe")), Some("Moon"));
    assert_eq!(matched(&index, &bin.join("Moon-Win64-Shipping.exe")), None);
}

#[test]
fn a_loose_galaxy_game_cannot_claim_a_store_game_excluded_from_tracking() {
    let g = Games::new();
    let parent = g.root.join("PC Games");
    let mut details = meta("galaxy_manual", "launcher", "galaxy");
    details["storeGameId"] = json!("generic_123");
    g.sideload(json!([game("galaxy_manual", &parent, "")]), json!({"galaxy_manual":details}));
    let mut epic = game("Moon", &parent.join("Moon"), "Moon.exe");
    epic["runner"] = json!("legendary");
    write(&g.paths.legendary_library(), &json!({"__timestamp":{"library":"1"}, "library":[epic]})).unwrap();
    game_actions::set_tracking(&g.paths, "legendary_Moon", &Tracking { ignore_outside: true, ..Default::default() }).unwrap();
    let index = g.index();
    assert_eq!(matched(&index, &parent.join("Old.exe")), Some("galaxy_manual"));
    assert_eq!(matched(&index, &parent.join("Moon/Moon.exe")), None);
    assert_eq!(matched(&index, &parent.join("Moon/Win64/Shipping.exe")), None);
}

#[test]
fn only_an_unambiguous_installed_game_counts_and_the_chosen_path_wins() {
    let g = Games::new();
    let shared = g.root.join("Title");
    let mut stale = game("old", &shared, "old.exe");
    stale["is_installed"] = json!(false);
    let mut web = game("url", &shared, "browser.exe");
    web["install"]["platform"] = json!("browser");
    g.sideload(
        json!([
            game("a", &shared, "Game.exe"),
            game("b", &shared, "Game.exe"),
            game("c", &shared, "Third.exe"),
            game("tool", &shared, "Tool.exe"),
            stale,
            web,
            game("one", &shared, ""),
            game("two", &shared, ""),
            game("three", &shared.join("Game2"), ""),
            game("many", &g.root, "")
        ]),
        json!({"tool": meta("tool", "software", "manual")}),
    );
    let index = g.index();
    for file in ["Game.exe", "Tool.exe", "old.exe", "browser.exe", "unknown.exe"] {
        assert_eq!(matched(&index, &shared.join(file)), None, "{file}");
    }
    assert_eq!(matched(&index, &shared.join("Third.exe")), Some("c"));
    assert_eq!(matched(&index, &shared.join("Game2/bin/game")), Some("three"));
    assert_eq!(matched(&index, &g.root.join("unrelated/game")), None);
    let track = Tracking { by: TrackBy::Chosen, target: shared.join("Game.exe").display().to_string(), ignore_outside: false };
    game_actions::set_tracking(&g.paths, "sideload_b", &track).unwrap();
    assert_eq!(matched(&g.index(), &shared.join("Game.exe")), Some("b"));
    game_actions::set_tracking(&g.paths, "sideload_c", &Tracking { ignore_outside: true, ..Default::default() }).unwrap();
    assert_eq!(matched(&g.index(), &shared.join("Third.exe")), None);
}

#[test]
fn paths_of_loose_files_and_play_actions_do_not_include_neighbouring_tools() {
    let g = Games::new();
    let folder = g.root.join("Mixed");
    g.sideload(json!([game("file", &folder, "Play"), game("client", &g.root.join("Store"), "")]), json!({}));
    let action = |name: &str, target: &str, counts_as_playing: bool| Action {
        id: name.into(),
        name: name.into(),
        target: g.root.join(target).display().to_string(),
        counts_as_playing,
        ..Default::default()
    };
    game_actions::save(&g.paths, "sideload_client", &[action("Alt", "mod/Alternate", true), action("Edit", "Store/Editor", false)])
        .unwrap();
    let index = g.index();
    assert_eq!(matched(&index, &folder.join("Play")), Some("file"));
    assert_eq!(matched(&index, &folder.join("Other")), None);
    assert_eq!(matched(&index, &g.root.join("mod/Alternate")), Some("client"));
    assert_eq!(matched(&index, &g.root.join("Store/Editor")), None);
    assert_eq!(matched(&index, &g.root.join("Store/Real")), Some("client"));
}

#[test]
fn the_same_emulator_needs_a_matching_rom_and_retains_the_actual_disc() {
    let g = Games::new();
    let emu = g.root.join("Emulator");
    let a = g.root.join("a.rom");
    let b = g.root.join("b.rom");
    let disc2 = g.root.join("b2.rom");
    let entry = |id: &str, roms: Vec<&PathBuf>| {
        let mut m = meta(id, "emulator", "emulator");
        m["emulatorId"] = json!("emu");
        m["roms"] = json!(roms.into_iter().map(|path| json!({"path":path})).collect::<Vec<_>>());
        m
    };
    write(&g.paths.emulators(), &json!({"emulators":[{"id":"emu","executable":emu}]})).unwrap();
    g.sideload(
        json!([game("a", &g.root, &emu), game("b", &g.root, &emu)]),
        json!({"a":entry("a",vec![&a]),"b":entry("b",vec![&b,&disc2])}),
    );
    let index = g.index();
    assert_eq!(matched(&index, &g.root.join("other")), None);
    assert!(index.identify(&emu, None, Arguments::default).is_none());
    assert!(index.identify(&emu, None, || Arguments { paths: vec![a, b], ..Default::default() }).is_none());
    let hit = index.identify(&emu, None, || Arguments { paths: vec![disc2.clone()], ..Default::default() }).unwrap();
    assert_eq!(index.targets[hit.slot].game.app_name, "b");
    assert_eq!(hit.rom.unwrap(), disc2.to_string_lossy());
    let chosen = Tracking { by: TrackBy::Chosen, target: emu.display().to_string(), ..Default::default() };
    game_actions::set_tracking(&g.paths, "sideload_a", &chosen).unwrap();
    let index = g.index();
    assert!(index.identify(&emu, None, Arguments::default).is_none());
    for flag in ["--rom=", "--game=", "--exec="] {
        let hit = index.identify(&emu, None, || Arguments::new(&[format!("{flag}{}", disc2.display())], |s| Some(s.into()))).unwrap();
        assert_eq!(index.targets[hit.slot].game.app_name, "b", "choosing the emulator cannot claim another ROM");
    }
}

#[test]
fn xbox_package_family_alone_can_identify_a_game_but_never_two() {
    let g = Games::new();
    let entry = |name: &str| {
        let mut m = meta(name, "xbox", "xbox");
        m["launcherArgs"] = json!(format!("Studio.Title_123!{name}"));
        m
    };
    let package = |index: &Index| index.identify(Path::new(""), Some("studio.title_123"), Arguments::default);
    g.sideload(json!([game("a", &g.root, "")]), json!({"a":entry("a")}));
    assert!(package(&g.index()).is_some());
    g.sideload(json!([game("a", &g.root, ""), game("b", &g.root, "")]), json!({"a":entry("a"),"b":entry("b")}));
    let index = g.index();
    assert!(package(&index).is_none());
    let app = |id: &str| index.identify(Path::new(""), Some(id), Arguments::default).map(|h| index.targets[h.slot].game.app_name.as_str());
    assert_eq!(app("Studio.Title_123!A"), Some("a"));
    assert_eq!(app("Studio.Title_123!b"), Some("b"));
    assert_eq!(app("Studio.Title_123!Launcher"), None);
}

#[test]
fn editions_in_one_battlenet_install_are_distinct() {
    let g = Games::new();
    let folder = g.root.join("World of Warcraft");
    let mut apps = Vec::new();
    let mut entries = json!({});
    let editions = [("wow", "_retail_"), ("WoWC", "_classic_"), ("wow_classic_era", "_classic_era_")];
    for (id, _) in editions {
        apps.push(game(id, &folder, ""));
        entries[id] = meta(id, "client", "battlenet");
        entries[id]["storeGameId"] = json!(id);
    }
    g.sideload(json!(apps), entries);
    let index = g.index();
    for (id, sub) in editions {
        assert_eq!(matched(&index, &folder.join(sub).join("Wow.exe")), Some(id));
    }
    assert_eq!(matched(&index, &folder.join("Utilities/Tool.exe")), None);
}

#[test]
fn steam_game_started_directly_uses_the_manifest_folder() {
    let g = Games::new();
    let apps = g.steam.steam_path.join("steamapps");
    let portal = apps.join("common/Portal");
    std::fs::create_dir_all(&portal).unwrap();
    std::fs::write(apps.join("appmanifest_400.acf"), r#""AppState" { "appid" "400" "installdir" "Portal" }"#).unwrap();
    let mut entry = meta("steam_400", "steam-uri", "steam");
    entry["steamAppId"] = json!("400");
    g.sideload(json!([game("steam_400", &g.root, "")]), json!({"steam_400":entry}));
    let index = g.index();
    assert_eq!(matched(&index, &portal.join("hl2.exe")), Some("steam_400"));
    assert_eq!(matched(&index, &apps.join("common/other/hl2.exe")), None);
}

#[test]
fn chosen_folder_and_alternative_executable_exclude_helpers_and_companions() {
    let g = Games::new();
    let folder = g.root.join("Chosen");
    std::fs::create_dir_all(&folder).unwrap();
    g.sideload(json!([game("a", &g.root, "original"), game("b", &g.root.join("Other"), "")]), json!({}));
    let tracking = Tracking { by: TrackBy::Chosen, target: folder.display().to_string(), ..Default::default() };
    game_actions::set_tracking(&g.paths, "sideload_a", &tracking).unwrap();
    heronite_data::game_config::set_game_setting(&g.paths, "a", "", crate::companions::KEY, json!([{"path":folder.join("Tool.exe")}]))
        .unwrap();
    heronite_data::game_config::set_game_settings(
        &g.paths,
        "b",
        "",
        &[
            ("targetExe".into(), json!(g.root.join("Mod/Game.exe"))),
            (crate::companions::KEY.into(), json!([{"path":g.root.join("Other/Viewer.exe")}])),
        ],
    )
    .unwrap();
    let index = g.index();
    assert_eq!(matched(&index, &g.root.join("original")), None);
    assert_eq!(matched(&index, &folder.join("real")), Some("a"));
    assert_eq!(matched(&index, &folder.join("Steam.exe")), None);
    assert_eq!(matched(&index, &folder.join("Updater.exe")), None);
    assert_eq!(matched(&index, &folder.join("Tool.exe")), None);
    assert_eq!(matched(&index, &g.root.join("Other/Viewer.exe")), None);
    assert_eq!(matched(&index, &g.root.join("Mod/Game.exe")), Some("b"));
}

#[cfg(target_os = "linux")]
#[test]
fn desktop_entry_flatpak_commands_and_symlinks_point_to_games_and_not_the_launchers() {
    let g = Games::new();
    let folder = g.root.join("A Game");
    std::fs::create_dir_all(&folder).unwrap();
    let exe = folder.join("Run");
    std::fs::write(&exe, "").unwrap();
    std::os::unix::fs::symlink(&exe, g.root.join("link")).unwrap();
    let desktop = folder.join("Title.desktop");
    std::fs::write(
        &desktop,
        format!("[Desktop Entry]\nType=Application\nName=Title\nExec=env A=1 \"{}\" --full\n", g.root.join("link").display()),
    )
    .unwrap();
    let flatpak = folder.join("Puzzle.desktop");
    std::fs::write(
        &flatpak,
        "[Desktop Entry]\nType=Application\nName=Puzzle\nExec=/usr/bin/flatpak run --arch=x86_64 --file-forwarding org.example.Puzzle @@u %U @@\n",
    )
    .unwrap();
    let command = |name: &str, cmd: &str| {
        let mut app = game(name, &folder, "");
        app["heroniteCommand"] = json!(cmd);
        app
    };
    g.sideload(
        json!([
            game("direct", &folder, desktop),
            game("fp", &folder, flatpak),
            game("fp-bin", &folder, "/var/lib/flatpak/exports/bin/org.example.Platformer"),
            command("spawn", "flatpak-spawn --host flatpak run --branch=stable org.example.Arcade//stable"),
            command("store", "flatpak run com.valvesoftware.Steam steam://run/400"),
            command("script", "MODE=1 bash ./start.sh")
        ]),
        json!({}),
    );
    let index = g.index();
    assert_eq!(matched(&index, &exe), Some("direct"));
    assert_eq!(matched(&index, &folder.join("start.sh")), Some("script"));
    assert_eq!(matched(&index, &folder.join("Unrelated")), None);
    assert!(index.has_packages());
    let app = |id| index.identify(Path::new("/app/bin/client"), Some(id), Arguments::default);
    assert_eq!(index.targets[app("org.example.Puzzle").unwrap().slot].game.app_name, "fp");
    assert_eq!(index.targets[app("org.example.Platformer").unwrap().slot].game.app_name, "fp-bin");
    assert_eq!(index.targets[app("org.example.Arcade").unwrap().slot].game.app_name, "spawn");
    assert!(app("com.valvesoftware.Steam").is_none());
}

#[cfg(windows)]
#[test]
fn windows_ignores_path_case_and_separator_for_the_whole_program_path() {
    let g = Games::new();
    g.sideload(json!([game("game", &g.root, "Example/Game.exe")]), json!({}));
    assert_eq!(matched(&g.index(), &g.root.join("example/GAME.EXE")), Some("game"));
}

#[test]
fn a_shared_host_needs_the_arguments_that_select_the_game_even_with_a_single_entry() {
    let g = Games::new();
    let host = g.root.join("Tools/ScummVM.exe");
    let app = |name| game(name, &g.root, &host);
    let arguments = |app, args| {
        heronite_data::game_config::set_game_setting(&g.paths, app, "", "launcherArgs", json!(args)).unwrap();
    };
    let identify = |index: &Index, line: &str| {
        index
            .identify(&host, None, || Arguments { words: line.split_whitespace().map(str::to_owned).collect(), ..Default::default() })
            .map(|h| index.targets[h.slot].game.app_name.clone())
    };
    g.sideload(json!([app("one")]), json!({}));
    arguments("one", "monkey");
    let first = g.index();
    assert_eq!(identify(&first, ""), None);
    assert_eq!(identify(&first, "monkey2"), None);
    assert_eq!(identify(&first, "-f monkey").as_deref(), Some("one"));
    g.sideload(json!([app("one"), app("two")]), json!({}));
    arguments("two", "monkey2");
    let both = g.index();
    assert_eq!(identify(&both, "monkey2").as_deref(), Some("two"));
    assert_eq!(identify(&both, "monkey monkey2"), None);
}

#[test]
fn a_bundled_runtime_can_be_the_game_but_installers_and_system_interpreters_cannot() {
    let g = Games::new();
    let folder = g.root.join("Adventure");
    let other = g.root.join("Shared/python.exe");
    g.sideload(json!([game("adventure", &folder, ""), game("host", &g.root, &other)]), json!({}));
    let index = g.index();
    for file in ["jre/bin/java.exe", "bin/python3.14", "mono.exe"] {
        assert_eq!(matched(&index, &folder.join(file)), Some("adventure"));
    }
    assert_eq!(matched(&index, &other), None);
    for file in ["_CommonRedist/DirectX/Install.exe", "__Installer/repair.exe", "support/helper.exe"] {
        assert_eq!(matched(&index, &folder.join(file)), None);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn wrappers_resolve_the_game_and_shared_flatpaks_require_game_arguments() {
    let g = Games::new();
    let dir = g.root.join("One");
    let command = |name: &str, line: &str| {
        let mut app = game(name, &dir, "");
        app["heroniteCommand"] = json!(line);
        app
    };
    g.sideload(
        json!([
            command("win", "env MODE=1 gamescope -F fsr -- gamemoderun prime-run mangohud --dlsym umu-run './My Game.exe'"),
            command("rom", "flatpak run org.libretro.RetroArch -L core /roms/a.sfc"),
            command("itch", "flatpak run io.itch.itch itch://games/1"),
            command("faugus", "flatpak run io.github.Faugus.faugus-launcher --game test"),
            command("prism", "flatpak run org.prismlauncher.PrismLauncher")
        ]),
        json!({}),
    );
    let index = g.index();
    assert_eq!(matched(&index, &dir.join("My Game.exe")), Some("win"));
    for file in ["umu-run", "mangohud", "prime-run", "gamemoderun", "gamescope"] {
        assert_eq!(matched(&index, &Path::new("/usr/bin").join(file)), None);
    }
    let flatpak = |id, line: &str| {
        index.identify(Path::new("/app/bin/retroarch"), Some(id), || Arguments {
            words: line.split_whitespace().map(str::to_owned).collect(),
            ..Default::default()
        })
    };
    let retro = "org.libretro.RetroArch";
    assert!(flatpak(retro, "").is_none());
    assert!(flatpak(retro, "-L core /roms/b.sfc").is_none());
    assert_eq!(index.targets[flatpak(retro, "-L core /roms/a.sfc").unwrap().slot].game.app_name, "rom");
    assert!(flatpak("io.itch.itch", "itch://games/1").is_none());
    assert!(flatpak("io.github.Faugus.faugus-launcher", "--game test").is_none());
    assert!(flatpak("org.prismlauncher.PrismLauncher", "").is_none());
}

#[test]
fn a_script_passed_to_a_host_program_is_the_target() {
    let g = Games::new();
    let host = g.root.join("Tools/javaw.exe");
    let jar = g.root.join("Local Game/play.jar");
    g.sideload(json!([game("jar", &g.root, &host)]), json!({}));
    heronite_data::game_config::set_game_setting(&g.paths, "jar", "", "launcherArgs", json!(format!("-jar \"{}\"", jar.display())))
        .unwrap();
    let index = g.index();
    assert_eq!(matched(&index, &jar), Some("jar"));
    assert_eq!(matched(&index, &host), None);
}

#[test]
fn zoom_and_imported_games_without_an_install_folder_use_their_recorded_paths() {
    let g = Games::new();
    write(&g.paths.store_config(), &json!({"settings":{"experimentalFeatures":{"zoomPlatform":true}}})).unwrap();
    write(&g.paths.zoom_library(), &json!({"__timestamp":{"games":"1"},"games":[{"runner":"zoom","app_name":"42","title":"Zoom"}]}))
        .unwrap();
    write(&g.paths.zoom_installed(), &json!({"installed":[{"appName":"42","install_path":g.root.join("Zoom Game")}]})).unwrap();
    let mut imported = meta("imported", "launcher", "lutris");
    let file = g.root.join("Elsewhere/bin/Run.exe");
    imported[heronite_data::launchers::PROGRAM_KEY] = json!(file);
    g.sideload(json!([game("imported", Path::new(""), "")]), json!({"imported":imported}));
    let index = g.index();
    assert_eq!(matched(&index, &g.root.join("Zoom Game/Play.exe")), Some("42"));
    assert_eq!(matched(&index, &file), Some("imported"));
    assert_eq!(matched(&index, &file.with_file_name("Other.exe")), None);
}

#[cfg(target_os = "linux")]
#[test]
fn a_wine_command_resolves_the_dos_path_in_the_named_prefix() {
    let g = Games::new();
    let mut cmd = game("wine", &g.root, "");
    let prefix = g.root.join("Separate prefix/wine");
    cmd["heroniteCommand"] = json!(format!(r#"env WINEPREFIX='{}' wine 'C:\Games\Quest.exe'"#, prefix.display()));
    let mut proton = game("proton", &g.root, "");
    proton["heroniteCommand"] =
        json!(format!(r#"STEAM_COMPAT_DATA_PATH='{}' /opt/GE/proton waitforexitandrun 'C:\Games\Proton Game.exe'"#, prefix.display()));
    let mut start = game("start", &g.root, "");
    start["heroniteCommand"] = json!("wine start /unix './Game 3/Play.exe'");
    g.sideload(json!([cmd, proton, start]), json!({}));
    let index = g.index();
    assert_eq!(matched(&index, &prefix.join("drive_c/Games/Quest.exe")), Some("wine"));
    assert_eq!(matched(&index, &g.root.join("Other prefix/drive_c/Games/Quest.exe")), None);
    assert_eq!(matched(&index, &prefix.join("pfx/drive_c/Games/Proton Game.exe")), Some("proton"));
    assert_eq!(matched(&index, &g.root.join("Game 3/Play.exe")), Some("start"));
    assert_eq!(matched(&index, Path::new("/opt/GE/proton")), None);
}

#[test]
fn optional_launch_flags_do_not_hide_a_game_and_only_the_tool_invocation_is_excluded() {
    let g = Games::new();
    let folder = g.root.join("Shooter");
    let exe = folder.join("game.exe");
    let loose = g.root.join("Loose.exe");
    g.sideload(json!([game("one", &folder, "game.exe"), game("two", &g.root, &loose)]), json!({}));
    let action = |id: &str, args: &str, plays| Action {
        id: id.into(),
        name: id.into(),
        target: exe.display().to_string(),
        args: args.into(),
        counts_as_playing: plays,
        ..Default::default()
    };
    let editor = Action {
        id: "edit".into(),
        name: "Edit".into(),
        target: "./game.exe -editor".into(),
        kind: heronite_data::game_actions::ActionKind::Command,
        ..Default::default()
    };
    game_actions::save(&g.paths, "sideload_one", &[action("DX11", "-force d3d11", true), action("Settings", "-config", false), editor])
        .unwrap();
    heronite_data::game_config::set_game_setting(&g.paths, "two", "", "launcherArgs", json!("-ResX 1920")).unwrap();
    let index = g.index();
    let found = |line: &str| {
        index
            .identify(&exe, None, || Arguments { words: line.split_whitespace().map(str::to_owned).collect(), ..Default::default() })
            .map(|hit| index.targets[hit.slot].game.app_name.as_str())
    };
    assert_eq!(found(""), Some("one"));
    assert_eq!(found("-force d3d11"), Some("one"));
    assert_eq!(found("-other -config"), None);
    assert_eq!(found("-editor"), None);
    assert_eq!(matched(&index, &loose), Some("two"));
}

#[test]
fn a_bundled_dosbox_counts_only_for_its_own_install() {
    let g = Games::new();
    let folder = g.root.join("Classic");
    let global = g.root.join("Tools/dosbox.exe");
    g.sideload(json!([game("classic", &folder, ""), game("other", &g.root, &global)]), json!({}));
    let index = g.index();
    assert_eq!(matched(&index, &folder.join("DOSBOX/DOSBox.exe")), Some("classic"));
    assert_eq!(matched(&index, &global), None);
    let chosen = Tracking { by: TrackBy::Chosen, target: global.display().to_string(), ..Default::default() };
    game_actions::set_tracking(&g.paths, "sideload_other", &chosen).unwrap();
    assert_eq!(matched(&g.index(), &global), Some("other"));
}

#[cfg(target_os = "linux")]
#[test]
fn snap_games_match_the_mounted_package_instead_of_the_shared_snap_command() {
    let g = Games::new();
    let mut cmd = game("puzzle", &g.root, "");
    cmd["heroniteCommand"] = json!("snap run puzzle");
    g.sideload(json!([cmd, game("other", &g.root, "/snap/bin/other"), game("steam", &g.root, "/snap/bin/steam")]), json!({}));
    let index = g.index();
    let app = |id| {
        index
            .identify(Path::new("/snap/test/42/bin/game"), Some(id), Arguments::default)
            .map(|h| index.targets[h.slot].game.app_name.as_str())
    };
    assert_eq!(app("snap:puzzle"), Some("puzzle"));
    assert_eq!(app("snap:other"), Some("other"));
    assert_eq!(app("snap:steam"), None);
    assert_eq!(matched(&index, Path::new("/usr/bin/snap")), None);
}

#[test]
fn an_apps_folder_shortcut_identifies_the_packaged_game_without_tracking_explorer() {
    let g = Games::new();
    let host = g.root.join("explorer.exe");
    let mut app = game("game", &g.root, &host);
    app["install"]["platform"] = json!("windows");
    g.sideload(json!([app]), json!({}));
    heronite_data::game_config::set_game_setting(&g.paths, "game", "", "launcherArgs", json!(r"shell:AppsFolder\Studio.Title_123!Game"))
        .unwrap();
    let index = g.index();
    let hit = index.identify(Path::new(""), Some("Studio.Title_123!Game"), Arguments::default).unwrap();
    assert_eq!(index.targets[hit.slot].game.app_name, "game");
    assert_eq!(matched(&index, &host), None);
}
