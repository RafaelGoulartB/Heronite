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
