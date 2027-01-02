use super::*;
use crate::install::tests::{exe, program, recomp, zip_of, Pc};
use crate::{install, updates, InstallError};
use heronite_data::Library;
use std::fs;
use std::sync::atomic::AtomicBool;

const WINDOWS: bool = cfg!(windows);

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A computer where RecompLauncher installed Party v1, played for 90 minutes, and Quiver Boat and
/// an emulator.
struct Launchers {
    pc: Pc,
    root: PathBuf,
    places: Places,
    catalog: Catalog,
}

impl Launchers {
    fn new() -> Self {
        let pc = Pc::new();
        let root = pc.into.with_file_name("theirs");
        let (rl, quiver) = (root.join("rl"), root.join("quiver"));
        write(&root.join("Party").join(exe("party")), program("v1"));
        write(&root.join("Party/data.bin"), "v1");
        write(&root.join("Party/rom.z64"), "rom");
        write(&root.join("Boat").join(exe("boat-sail")), program("v1"));
        write(&root.join("Boat").join(exe("boat")), program("v1"));
        write(&root.join("Emu").join(exe("emu")), program("v1"));
        fs::create_dir_all(rl.join("proton/pfx/drive_c")).unwrap();
        let (mut party, _) = recomp("v1", "game.zip", vec![]);
        party.programs.clear();
        let boat = Recomp {
            refs: vec![Ref { source: Source::Quiver, id: "q_boat".into() }],
            name: "Boat".into(),
            repo: "https://github.com/dev/boat".into(),
            ..Default::default()
        };
        let it = Self {
            pc,
            places: Places(vec![(Source::RecompLauncher, rl), (Source::Quiver, quiver)]),
            root,
            catalog: Catalog { recomps: vec![party, boat] },
        };
        it.party("v1", &exe("party"));
        let boat =
            json!({"version": "v3", "folder": "Boat", "executables": ["boat-s*"], "playTime": 40, "lastPlayed": 1_790_000_000_000u64});
        let emu = json!({"version": "v3", "folder": "Emu", "executables": []});
        write(&it.places.0[1].1.join("apps-folder.json"), json!({"path": it.root}).to_string());
        write(&it.places.0[1].1.join("installs.json"), json!({"q_boat": boat, "q_emu": emu, "odd": 7}).to_string());
        it
    }

    /// What RecompLauncher has on Party.
    fn party(&self, tag: &str, program: &str) {
        let game = json!({"id": "party", "name": "Party", "repo": "dev/party", "tag": tag, "path": self.root.join("Party"), "exe": program,
            "files": [program, "data.bin"], "installed_at": chrono::Utc::now().timestamp() + 5, "played_secs": 5400, "last_played": 1_790_007_200,
            "sessions": [[1_790_000_000, 3600], [1_790_005_400, 1800]], "proton": !WINDOWS && program.ends_with(".exe"), "setting": {"later": 1}});
        write(&self.places.0[0].1.join("library.json"), json!({"format": 9, "installed": {"party": game}}).to_string());
    }

    fn found(&self) -> Vec<Found> {
        found(&self.pc.paths, &self.places, &self.catalog)
    }

    fn names(&self) -> Vec<String> {
        self.found().iter().map(|f| format!("{} {}", f.recomp.name, f.version())).collect()
    }

    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out: Vec<_> =
            self.places.0.iter().flat_map(|(_, d)| fs::read_dir(d).unwrap().flatten()).map(|e| e.path()).filter(|p| p.is_file()).collect();
        out.sort();
        out.into_iter().map(|p| (p.clone(), fs::read(p).unwrap())).collect()
    }
}

#[test]
fn the_recomps_of_both_launchers_are_found_and_come_in_with_their_play_time() {
    let l = Launchers::new();
    let before = l.files();
    assert_eq!(l.names(), ["Boat v3", "Party: Recompiled v1"], "an emulator of Quiver's is no recomp");
    for f in l.found() {
        assert!(import(&l.pc.paths, &f).unwrap().added);
    }
    assert!(l.found().is_empty());
    let list = installed::list(&l.pc.paths);
    let party = list.iter().find(|i| i.version == "v1").unwrap();
    assert_eq!(l.pc.starts(&party.app_name), l.root.join("Party").join(exe("party")));
    let boat = list.iter().find(|i| i.version == "v3").unwrap();
    assert_eq!(l.pc.starts(&boat.app_name), l.root.join("Boat").join(exe("boat-sail")));

    let library = Library::load_with(&l.pc.paths, true).unwrap();
    let game = |i: &Installed| library.get(&i.game_key()).unwrap();
    assert_eq!((game(party).playtime_minutes, game(party).sessions.as_ref().unwrap().len()), (90, 2));
    assert_eq!(game(party).first_played.as_deref(), Some("2026-09-21T14:13:20.000Z"));
    assert_eq!((game(boat).playtime_minutes, game(boat).last_played.as_deref()), (0, Some("2026-09-21T14:13:20.000Z")));
    assert_eq!(l.files(), before, "what the launchers keep is only read");
}

#[test]
fn quiver_installs_use_the_app_id_but_the_collection_keeps_the_catalogue_id() {
    use heronite_data::AppPaths;
    use heronite_launch::net::FakeNet;

    let pc = Pc::new();
    let data = pc.into.join("com.quiverlauncher.app");
    let path = data.join("apps/Boat").join(exe("boat"));
    write(&path, program("v3"));
    let install = json!({"folder": "Boat", "version": "v3", "executables": [], "playTime": 3600});
    write(&data.join("installs.json"), json!({"k17boat": install}).to_string());
    let app = json!({"id": "k17boat", "catalogId": "qcat_boat", "slug": "boat", "name": "Boat",
        "projectType": "port", "supportedOS": ["linux", "windows"]});
    let status = json!({"slug": "boat", "provider": "github", "repository": "dev/boat"});
    let api = "https://api.quiverlauncher.com/api/v1";
    let net = FakeNet::online()
        .with_json(&format!("{api}/apps?limit=100"), json!({"items": [app]}))
        .with_json(&format!("{api}/release-status?limit=100"), json!({"items": [status]}));
    let paths = AppPaths::for_data(&pc.paths);
    let catalog = crate::catalog::load(&net, &paths, crate::catalog::FRESH).catalog;
    assert_eq!(crate::catalog::load(&FakeNet::offline(), &paths, crate::catalog::FRESH).catalog, catalog);
    let places = Places(vec![(Source::Quiver, data)]);
    let offers = found(&pc.paths, &places, &catalog);
    assert_eq!(offers.len(), 1);
    assert_eq!((offers[0].key(), offers[0].minutes()), ("quiver:k17boat".into(), 60));
    let game = import(&pc.paths, &offers[0]).unwrap();
    let record = installed::of_game(&pc.paths, &game.app_name).unwrap();
    assert_eq!(pc.starts(&game.app_name), path);
    assert_eq!(record.from.id, "qcat_boat");
    assert_eq!(record.kept_by().unwrap().id, "k17boat");
}

#[test]
fn quiver_3_finds_a_default_install_in_the_apps_folder_and_follows_it() {
    let mut l = Launchers::new();
    let data = l.root.join("QuiverLauncher");
    let boat = json!({"name": "Boat", "repository": "dev/boat", "folderName": "Boat", "installPath": null});
    let emu = json!({"name": "Emulator", "repository": "dev/emu", "folderName": "Emu"});
    write(&data.join("apps.json"), json!({"apps": [boat, emu, 7]}).to_string());
    // The data moved to the user's data folder, but the apps stayed beside the AppImage.
    write(&data.join("settings.json"), format!("\u{feff}{}", json!({"AppsPath": l.root})));
    write(&l.root.join("Boat/version.txt"), "v2\n");
    l.places.0.push((Source::Quiver, data.clone()));
    assert_eq!(l.names(), ["Boat v3", "Party: Recompiled v1"], "the Quiver 4 copy wins");
    l.places = Places(vec![(Source::Quiver, data.clone())]);
    let before = l.files();
    assert_eq!(l.names(), ["Boat v2"]);
    let game = import(&l.pc.paths, &l.found()[0]).unwrap();
    assert_eq!(l.pc.starts(&game.app_name), l.root.join("Boat").join(exe("boat")));
    assert_eq!(l.files(), before);
    assert!(l.found().is_empty());

    // Quiver 4 adopts the folder and updates it without changing Quiver 3's version.txt.
    write(&l.root.join("Boat/.quiver-version"), "v3\n");
    assert!(follow(&l.pc.paths, &l.catalog));
    assert_eq!(installed::of_game(&l.pc.paths, &game.app_name).unwrap().version, "v3");

    let moved = data.join("Apps/Boat");
    write(&moved.join(exe("boat")), program("v4"));
    write(&moved.join("version.txt"), "v4");
    // The configured folder only has the old version file left.
    for name in ["boat", "boat-sail"] {
        fs::remove_file(l.root.join("Boat").join(exe(name))).unwrap();
    }
    assert!(follow(&l.pc.paths, &l.catalog));
    assert_eq!(l.pc.starts(&game.app_name), moved.join(exe("boat")));
    assert_eq!(installed::of_game(&l.pc.paths, &game.app_name).unwrap().version, "v4");
}

/// What Windows runs for a link when `program` has them.
fn link(program: &Path) -> String {
    format!("\"{}\" \"%1\"", program.display())
}

/// What Quiver 3's updater writes when it runs from `root`.
fn updater_log(root: &Path) -> String {
    format!("[Information] Located valid manifest file at: {}\r\n", root.join("current").join("sq.version").display())
}

fn quiver_places(installed: Option<&Path>, link: Option<&str>, log: &str) -> Places {
    let libraries = quiver::libraries(installed.map(Path::to_path_buf), None, link, log);
    Places(libraries.into_iter().map(|data| (Source::Quiver, data)).collect())
}

/// Issue 866: the launcher in a folder of its own on another drive, the games in one the player chose.
#[test]
fn a_quiver_in_a_folder_of_the_players_choice_is_found_with_its_games() {
    let mut l = Launchers::new();
    let launcher = l.root.join("Program Files/QuiverLauncher");
    let games = l.root.join("Heronite/Games/Windows");
    let boat = games.join("Boat");
    write(&boat.join(exe("boat")), program("v1"));
    let log = updater_log(&launcher);

    // Quiver 3: its files are beside the program.
    let app = json!({"name": "Boat", "repository": "dev/boat", "folderName": "Boat"});
    write(&launcher.join("apps.json"), json!({"apps": [app]}).to_string());
    write(&launcher.join("settings.json"), format!("\u{feff}{}", json!({"AppsPath": games})));
    write(&boat.join("version.txt"), "v1");
    l.places = quiver_places(None, None, &log);
    assert_eq!(l.names(), ["Boat v1"]);
    assert_eq!(l.found()[0].folder(), boat);

    // Quiver 4 unzipped over it: `data` beside the program, preferred to what 3 left.
    let (data, exe_4) = (launcher.join("data"), launcher.join("QuiverLauncher.exe"));
    write(&exe_4, "MZ");
    write(&launcher.join("portable.txt"), "");
    write(&data.join("apps-folder.json"), json!({"path": games}).to_string());
    write(&data.join("installs.json"), json!({"q_boat": {"version": "v2", "folder": "Boat"}}).to_string());
    for (link, log) in [(None, log.as_str()), (Some(link(&exe_4).as_str()), "")] {
        l.places = quiver_places(None, link, log);
        assert_eq!(l.names(), ["Boat v2"]);
        assert_eq!(l.found()[0].folder(), boat);
    }
    let game = import(&l.pc.paths, &l.found()[0]).unwrap();
    assert_eq!(l.pc.starts(&game.app_name), boat.join(exe("boat")));
    assert!(l.found().is_empty());
}

#[test]
fn of_an_installed_and_a_portable_quiver_the_one_in_use_is_believed() {
    let mut l = Launchers::new();
    let library = |data: &Path, version: &str| {
        write(&data.join("apps/Boat").join(exe("boat")), program(version));
        write(&data.join("installs.json"), json!({"q_boat": {"version": version, "folder": "Boat"}}).to_string());
    };
    let (installed, portable) = (l.root.join("AppData"), l.root.join("Portable"));
    library(&installed, "v1");
    library(&portable.join("data"), "v2");
    write(&portable.join("portable.txt"), "");
    let (portable_exe, installed_exe) = (portable.join("QuiverLauncher.exe"), l.root.join("Programs/quiver-launcher.exe"));
    write(&portable_exe, "MZ");
    write(&installed_exe, "MZ");
    let mut names = |link: &str| {
        // The portable copy was once unzipped over Quiver 3: the log always tells of it.
        l.places = quiver_places(Some(&installed), Some(link), &updater_log(&portable));
        l.names()
    };
    // Uninstalled, which leaves its library, and the portable copy took the links.
    assert_eq!(names(&link(&portable_exe)), ["Boat v2"]);
    // Installed later, which takes them back: the portable copy is what was left.
    assert_eq!(names(&link(&installed_exe)), ["Boat v1"]);
    // The portable program was deleted.
    fs::remove_file(&portable_exe).unwrap();
    assert_eq!(names(&link(&portable_exe)), ["Boat v1"]);
}

#[test]
fn a_program_that_took_quivers_links_is_not_taken_for_quiver() {
    let l = Launchers::new();
    let other = l.root.join("Other");
    let (program, marker, installs) = (other.join("other.exe"), other.join("portable.txt"), other.join("data/installs.json"));
    let taken = || quiver_places(None, Some(&link(&program)), "").0.len();
    for file in [&program, &marker, &installs] {
        assert_eq!(taken(), 0);
        write(file, "{}");
    }
    assert_eq!(taken(), 1);
    fs::remove_file(&marker).unwrap();
    assert_eq!(taken(), 0);
}

/// `/Tools` is on the drive of the portable copy, not on that of the game.
#[cfg(windows)]
#[test]
fn a_path_from_the_root_of_the_drive_is_on_that_of_the_portable_quiver() {
    let l = Launchers::new();
    let data = l.root.join("Quiver").join("data");
    write(&l.root.join("Quiver/portable.txt"), "");
    let boat = json!({"dir": r"Q:\Games\Boat", "launch": {"executable": "/Tools/game.exe"}});
    write(&data.join("installs.json"), json!({"q_boat": boat}).to_string());
    let expected = data.ancestors().last().unwrap().join("Tools").join("game.exe");
    assert_eq!(read(Source::Quiver, &data)[0].program.as_deref(), Some(expected.as_path()));
}

#[test]
fn the_paths_of_a_portable_quiver_are_relative_to_its_own_folder() {
    let mut l = Launchers::new();
    let launcher = l.root.join("Quiver");
    let data = launcher.join("data");
    write(&launcher.join("portable.txt"), "");
    write(&launcher.join("Apps/Boat").join(exe("boat")), program("v1"));
    write(&launcher.join("Apps/Boat").join(exe("boat-sail")), program("v1"));
    l.places = Places(vec![(Source::Quiver, data.clone())]);
    let program = |apps: &str, install: serde_json::Value| {
        write(&data.join("apps-folder.json"), json!({"path": apps}).to_string());
        write(&data.join("installs.json"), json!({"q_boat": install}).to_string());
        l.found().first().map(|f| f.program.strip_prefix(&launcher).unwrap().to_path_buf())
    };
    let (boat, sail) = (Path::new("Apps/Boat").join(exe("boat")), Path::new("Apps/Boat").join(exe("boat-sail")));
    assert_eq!(program("./Apps", json!({"folder": "Boat"})).as_ref(), Some(&boat));
    assert_eq!(program("../Quiver/Apps", json!({"folder": "Boat"})).as_ref(), Some(&boat));
    assert_eq!(program("", json!({"folder": "Boat", "dir": "./Apps/Boat"})).as_ref(), Some(&boat));
    let picked = format!("./Apps/Boat/{}", exe("boat-sail"));
    assert_eq!(program("./Apps", json!({"folder": "Boat", "program": picked})).as_ref(), Some(&sail));
    for picked in [picked, exe("boat-sail")] {
        assert_eq!(program("./Apps", json!({"folder": "Boat", "launch": {"executable": picked}})).as_ref(), Some(&sail));
    }
}

#[test]
fn a_quiver_game_added_by_hand_is_not_offered_from_an_older_folder() {
    let mut l = Launchers::new();
    let data = l.root.join("QuiverLauncher");
    let boat = json!({"name": "Boat", "catalogEntryId": "q_boat", "folderName": "Boat"});
    write(&data.join("apps.json"), json!({"apps": [boat]}).to_string());
    write(&data.join("settings.json"), r#"{"appsPath":"Games"}"#);
    let current = data.join("Games/Boat").join(exe("boat"));
    write(&current, program("v2"));
    write(&data.join("Apps/Boat").join(exe("boat")), program("v1"));
    l.places = Places(vec![(Source::Quiver, data)]);
    assert_eq!(l.found()[0].program, current);
    let game = json!({"app_name": "x", "is_installed": true, "install": {"executable": current}});
    json_store::write(&l.pc.paths.sideload_library(), &json!({"games": [game]})).unwrap();
    assert!(l.found().is_empty());
}

#[test]
fn quiver_3_honours_a_program_picked_in_the_game_folder_while_it_is_there() {
    let mut l = Launchers::new();
    let data = l.root.join("QuiverLauncher");
    let folder = l.root.join("Boat");
    let boat = json!({"name": "Boat", "catalogEntryId": "q_boat", "installPath": folder});
    write(&data.join("apps.json"), json!({"apps": [boat]}).to_string());
    l.places = Places(vec![(Source::Quiver, data)]);
    let chosen = folder.join(exe("boat-sail"));
    let choice = folder.join("selected_executable.txt");
    write(&choice, chosen.to_str().unwrap());
    assert_eq!(l.found()[0].program, chosen);
    fs::remove_file(&chosen).unwrap();
    assert_eq!(l.found()[0].program, folder.join(exe("boat")));
    write(&choice, l.root.join("Emu").join(exe("emu")).to_str().unwrap());
    assert_eq!(l.found()[0].program, folder.join(exe("boat")));
}

#[test]
fn quiver_3_prefers_the_apps_own_folder_and_ignores_unfinished_installs() {
    let mut l = Launchers::new();
    let data = l.root.join("QuiverLauncher");
    let own = l.root.join("Boat");
    let default = data.join("Apps/Boat");
    write(&default.join(exe("boat")), program("v1"));
    let save = |folder: &str| {
        let boat = json!({"Name": "Boat", "CatalogEntryId": "q_boat", "Repository": "old/boat", "FolderName": folder, "InstallPath": own});
        write(&data.join("apps.json"), json!({"Apps": [boat]}).to_string());
    };
    save("Boat");
    l.places = Places(vec![(Source::Quiver, data.clone())]);
    let found = || l.found().into_iter().map(|f| f.entry.folder).collect::<Vec<_>>();
    assert_eq!(found(), [own.as_path()]);
    let moved = l.root.join("Moved");
    fs::rename(&own, &moved).unwrap();
    assert_eq!(found(), [default.as_path()]);
    write(&default.join("install-incomplete.txt"), "");
    assert!(l.found().is_empty());
    for invalid in ["", ".", "../Moved", moved.to_str().unwrap()] {
        save(invalid);
        assert!(l.found().is_empty());
    }
}

#[test]
fn a_recomp_the_collection_has_or_whose_program_is_gone_is_not_offered() {
    let l = Launchers::new();
    fs::remove_file(l.root.join("Party").join(exe("party"))).unwrap();
    assert_eq!(l.names(), ["Boat v3"]);
    leave(&l.pc.paths, &["quiver:q_boat".into()]).unwrap();
    leave(&l.pc.paths, &["quiver:q_boat".into()]).unwrap();
    assert!(l.found()[0].left && left(&l.pc.paths).len() == 1);
    let by_hand =
        json!({"games": [{"app_name": "x", "is_installed": true, "install": {"executable": l.root.join("Boat").join(exe("boat-sail"))}}]});
    json_store::write(&l.pc.paths.sideload_library(), &by_hand).unwrap();
    assert!(l.names().is_empty());
}

#[test]
fn what_the_launcher_updates_is_followed_and_uninstalling_leaves_it_there() {
    let l = Launchers::new();
    let app = import(&l.pc.paths, &l.found()[1]).unwrap().app_name;
    assert!(!follow(&l.pc.paths, &l.catalog));
    // RecompLauncher put another version in, with another program.
    write(&l.root.join("Party").join(exe("party2")), program("v2"));
    l.party("v2", &exe("party2"));
    assert!(follow(&l.pc.paths, &l.catalog));
    assert_eq!(l.pc.starts(&app), l.root.join("Party").join(exe("party2")));
    let (next, _) = recomp("v2", "game.zip", vec![]);
    let record = &installed::list(&l.pc.paths)[0];
    assert!(updates::of(record, &Catalog { recomps: vec![next] }).is_none());

    install::remove(&l.pc.paths, &app, true, || heronite_data::sideload_uninstall::mark_uninstalled(&l.pc.paths, &app)).unwrap();
    assert!(l.root.join("Party").join(exe("party2")).is_file() && l.root.join("Party/rom.z64").is_file());
    // It can come back, as the same game.
    let again = import(&l.pc.paths, &l.found()[1]).unwrap();
    assert_eq!((again.app_name, again.added), (app, false));
}

#[test]
fn an_update_here_takes_the_folder_over_where_it_is() {
    let l = Launchers::new();
    let app = import(&l.pc.paths, &l.found()[1]).unwrap().app_name;
    let folder = l.root.join("Party");
    let party = |v: &str| vec![(format!("party-{v}/{}", exe("party")), program(v)), (format!("party-{v}/data.bin"), v.into())];
    let run = |bytes: Vec<u8>| {
        let (next, net) = recomp("v2", "game.zip", bytes);
        install(&net, &l.pc.paths, &next, &next.builds[0], &l.pc.into, &AtomicBool::new(false), &|_| {})
    };
    // One that fails leaves the folder the launcher's.
    assert!(matches!(run(b"no zip".to_vec()), Err(InstallError::Failed(_))));
    assert!(!folder.join("install.json").exists() && installed::list(&l.pc.paths)[0].kept_by().is_some());

    let out = run(zip_of(&party("v2"))).unwrap();
    assert_eq!((out.app_name.as_str(), out.added, out.version.as_str()), (app.as_str(), false, "v2"));
    assert_eq!(l.pc.starts(&app), folder.join(exe("party")));
    let text = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
    assert_eq!((text("data.bin"), text("rom.z64")), ("v2".into(), "rom".into()));
    assert!(!folder.join("data.bin.old").exists() && !l.pc.into.exists());
    // It is Heronite's now: what the launcher says no longer counts, and uninstalling deletes it.
    assert!(installed::list(&l.pc.paths)[0].kept_by().is_none() && !follow(&l.pc.paths, &l.catalog));
    install::remove(&l.pc.paths, &app, false, || Ok(())).unwrap();
    assert!(!folder.join(exe("party")).exists() && folder.join("rom.z64").is_file());
}

#[test]
fn a_folder_heronite_took_over_stays_its_own_when_the_game_comes_back() {
    let l = Launchers::new();
    let folder = l.root.join("Party");
    let update = |v: &str| {
        let (next, net) = recomp(v, "game.zip", zip_of(&[(exe("party"), program(v))]));
        install(&net, &l.pc.paths, &next, &next.builds[0], &l.pc.into, &AtomicBool::new(false), &|_| {}).unwrap()
    };
    let party = |l: &Launchers| l.found().into_iter().find(|f| f.key() == "recomplauncher:party");
    import(&l.pc.paths, &party(&l).unwrap()).unwrap();
    update("v2");
    // Taken out of the Collection, and brought in again: the launcher still says v1.
    json_store::write(&l.pc.paths.sideload_library(), &json!({"games": []})).unwrap();
    let back = import(&l.pc.paths, &party(&l).unwrap()).unwrap();
    let record = installed::of_game(&l.pc.paths, &back.app_name).unwrap();
    assert_eq!((record.version.as_str(), record.kept_by().is_none(), back.added), ("v2", true, true));
    assert_eq!(update("v3").app_name, back.app_name);
    // Uninstalled here, and installed there again by the launcher: its own once more.
    fs::write(folder.join("save.dat"), "save").unwrap();
    let forget = || heronite_data::sideload_uninstall::mark_uninstalled(&l.pc.paths, &back.app_name);
    install::remove(&l.pc.paths, &back.app_name, false, forget).unwrap();
    assert!(party(&l).is_none());
    write(&folder.join(exe("party")), program("v4"));
    l.party("v4", &exe("party"));
    import(&l.pc.paths, &party(&l).unwrap()).unwrap();
    let record = installed::of_game(&l.pc.paths, &back.app_name).unwrap();
    assert_eq!((record.version.as_str(), record.kept_by().is_some()), ("v4", true));
    update("v5");
    assert_eq!(fs::read(folder.join(exe("party"))).unwrap(), program("v5"));
    assert_eq!(fs::read_to_string(folder.join("save.dat")).unwrap(), "save");
}

#[cfg(target_os = "linux")]
#[test]
fn a_windows_build_keeps_the_prefix_it_ran_in() {
    let l = Launchers::new();
    write(&l.root.join("Party/party.exe"), "MZ");
    l.party("v1", "party.exe");
    let game = import(&l.pc.paths, &l.found()[1]).unwrap();
    assert_eq!(game.wine, Some(Some(l.places.0[0].1.join("proton"))));
    let boat = import(&l.pc.paths, &l.found()[0]).unwrap();
    assert_eq!(boat.wine, None);
}

#[cfg(target_os = "linux")]
#[test]
fn a_build_of_another_system_picked_here_is_what_comes_back() {
    let l = Launchers::new();
    let folder = l.root.join("Party");
    fs::remove_file(folder.join("party")).unwrap();
    write(&folder.join("party.exe"), "MZ");
    l.party("v1", "party.exe");
    let party = |l: &Launchers| l.found().into_iter().find(|f| f.key() == "recomplauncher:party").unwrap();
    assert!(import(&l.pc.paths, &party(&l)).unwrap().wine.is_some());
    let (mut next, net) = recomp("v2", "game.zip", zip_of(&[("party".into(), program("v2"))]));
    next.refs.push(Ref { source: Source::Quiver, id: "q_party".into() });
    next.builds[0].source = Source::Quiver;
    install(&net, &l.pc.paths, &next, &next.builds[0], &l.pc.into, &AtomicBool::new(false), &|_| {}).unwrap();
    json_store::write(&l.pc.paths.sideload_library(), &json!({"games": []})).unwrap();

    // Listed by both catalogues, then only by the launcher's own.
    let app = import(&l.pc.paths, &found(&l.pc.paths, &l.places, &Catalog { recomps: vec![next] })[0]).unwrap().app_name;
    json_store::write(&l.pc.paths.sideload_library(), &json!({"games": []})).unwrap();
    let back = import(&l.pc.paths, &party(&l)).unwrap();
    assert!(back.added && installed::of_game(&l.pc.paths, &app).is_some());
    let record = installed::of_game(&l.pc.paths, &back.app_name).unwrap();
    assert_eq!((record.os, record.from.source, record.version.as_str(), back.wine), (Os::Linux, Source::Quiver, "v2", None));
    assert_eq!(l.pc.game(&back.app_name)["install"]["platform"], "linux");
    // The Windows build ran in the launcher's prefix, which is still not Heronite's.
    assert!(record.wine && record.brought.unwrap().prefix.is_some());
}

#[test]
fn a_recomp_no_catalogue_lists_comes_in_by_the_launchers_name() {
    let l = Launchers::new();
    let none = Catalog::default();
    let found = found(&l.pc.paths, &l.places, &none);
    assert_eq!(
        found.iter().map(|f| (f.key(), f.recomp.name.clone())).collect::<Vec<_>>(),
        [("recomplauncher:party".into(), "Party".to_string())]
    );
    import(&l.pc.paths, &found[0]).unwrap();
    assert!(updates::of(&installed::list(&l.pc.paths)[0], &none).is_none());
}

#[test]
fn a_program_that_got_another_name_here_is_found_again() {
    let l = Launchers::new();
    let party = |l: &Launchers| l.found().into_iter().find(|f| f.key() == "recomplauncher:party");
    import(&l.pc.paths, &party(&l).unwrap()).unwrap();
    let offer = party(&l);
    assert!(offer.is_none());
    // Twice: the second time, the first game's record still names a program that is gone.
    for (version, name) in [("v2", "party-two"), ("v3", "party-three")] {
        let (next, net) = recomp(version, "game.zip", zip_of(&[(exe(name), program(version)), ("data.bin".into(), version.into())]));
        install(&net, &l.pc.paths, &next, &next.builds[0], &l.pc.into, &AtomicBool::new(false), &|_| {}).unwrap();
        assert!(!l.root.join("Party").join(exe("party")).exists());
        json_store::write(&l.pc.paths.sideload_library(), &json!({"games": []})).unwrap();
        let back = import(&l.pc.paths, &party(&l).unwrap()).unwrap();
        assert_eq!(l.pc.starts(&back.app_name), l.root.join("Party").join(exe(name)));
    }
}

#[test]
fn an_offer_that_is_no_longer_true_changes_nothing() {
    let l = Launchers::new();
    let offer = l.found().remove(1);
    let (next, net) = recomp("v2", "game.zip", zip_of(&[(exe("party"), program("v2"))]));
    let app = install(&net, &l.pc.paths, &next, &next.builds[0], &l.pc.into, &AtomicBool::new(false), &|_| {}).unwrap().app_name;
    let starts = l.pc.starts(&app);
    assert!(offer.is(&installed::list(&l.pc.paths)[0]) && import(&l.pc.paths, &offer).is_err());
    assert_eq!(l.pc.starts(&app), starts);
}

#[test]
fn what_makes_no_sense_in_a_library_is_left_out() {
    let l = Launchers::new();
    write(&l.root.join("Other").join(exe("other")), program("v1"));
    // A program outside the folder, by a way around, and a folder that is no full path.
    l.party("v1", &format!("../Other/{}", exe("other")));
    assert_eq!(l.names(), ["Boat v3"]);
    let file = l.places.0[0].1.join("library.json");
    let text = |sessions: serde_json::Value, path: serde_json::Value| {
        let game = json!({"name": "Party", "repo": "dev/party", "tag": "v1", "path": path, "exe": exe("party"), "sessions": sessions, "played_secs": u64::MAX, "last_played": i64::MAX});
        write(&file, json!({"installed": {"party": game, "x": "odd"}}).to_string());
    };
    text(json!([]), json!("Party"));
    assert_eq!(l.names(), ["Boat v3"]);
    text(json!([]), json!(l.root.join("Boat/../Party")));
    assert_eq!(l.names(), ["Boat v3"]);
    text(json!([[1_790_000_000, u64::MAX], [i64::MAX, 10], [1_790_000_000, 60]]), json!(l.root.join("Party")));
    let app = import(&l.pc.paths, &l.found()[1]).unwrap().app_name;
    let library = Library::load_with(&l.pc.paths, true).unwrap();
    assert_eq!(library.get(&format!("sideload_{app}")).unwrap().sessions.as_ref().unwrap().len(), 1);
    // Nor is it followed there afterwards.
    text(json!([]), json!(l.root.join("Boat/../Party")));
    assert!(!follow(&l.pc.paths, &l.catalog));
    let mut record = installed::of_game(&l.pc.paths, &app).unwrap();
    assert!(can_take_over(&record));
    record.folder = l.root.join("Boat/../Party");
    record.program = record.folder.join(exe("party"));
    assert!(!can_take_over(&record));
}
