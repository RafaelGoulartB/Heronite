use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use heronite_data::library::{CollectionGame, Library};
use heronite_data::models::{LocalMetaFile, MetadataFile};
use heronite_data::{json_store, DataPaths};
use heronite_ext::library_host::LibraryChange;
use heronite_ext::store_sync::StoreSyncReport;
use heronite_launch::plan::{build_plan, LaunchOptions, LaunchPlan, PlanContext};
use heronite_launch::SystemProbe;

use super::*;
use crate::services::extensions::library_host::AppLibraryHost;

/// A data folder with the emulator `fake` (profiles `snes` and `snes-fast`) and a ROM folder holding `Here.sfc`.
struct Rig {
    _dir: tempfile::TempDir,
    host: AppLibraryHost,
    roms: PathBuf,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let exe = dir.path().join("bin/fake-emu");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
    let profile = |id: &str, args: &str| UserEmulatorProfile {
        id: id.into(),
        name: id.into(),
        platform_id: Some("nintendo_super_nes".into()),
        platform_name: Some("SNES".into()),
        arguments: args.into(),
        extensions: vec![".sfc".into()],
        core_path: Some(dir.path().join("cores/snes.so").to_string_lossy().into_owned()),
        ..Default::default()
    };
    let emulator = UserEmulator {
        id: "fake".into(),
        definition_id: "custom".into(),
        name: "Fake Emu".into(),
        executable: exe.to_string_lossy().into_owned(),
        install_dir: Some(dir.path().join("bin").to_string_lossy().into_owned()),
        launch_kind: "native".into(),
        profiles: vec![profile("snes", "{ImagePath}"), profile("snes-fast", "--fast {ImagePath}")],
        ..Default::default()
    };
    heronite_emulation::store::insert_user_emulator(&paths, emulator).unwrap();
    let roms = dir.path().join("roms");
    std::fs::create_dir_all(&roms).unwrap();
    std::fs::write(roms.join("Here.sfc"), b"rom").unwrap();
    let (tx, _rx) = unbounded();
    let host = AppLibraryHost::new(paths.clone(), tx);
    host.set_library(Arc::new(Library::load(&paths).unwrap()));
    Rig { _dir: dir, host, roms }
}

fn entry(id: &str, emulator: &str, profile: &str, rom: &Path, installed: bool) -> StoreGameEntry {
    StoreGameEntry {
        store_game_id: id.into(),
        title: format!("Game {id}"),
        installed,
        install_path: None,
        playtime_mins: None,
        last_played: None,
        cover_url: Some("https://romm.example.org/cover.png".into()),
        cover: None,
        platform: Some("nintendo_super_nes".into()),
        launch: StoreLaunchKind::Emulator {
            emulator_id: emulator.into(),
            profile_id: profile.into(),
            handle_id: "h1".into(),
            rom_path: rom.file_name().unwrap().to_string_lossy().into_owned(),
            rom_file: Some(rom.to_path_buf()),
        },
        install_plan: Some(heronite_ext::InstallPlan::Download {
            url: "https://romm.example.org/rom".into(),
            sha256: None,
            size: None,
            auth: None,
        }),
        extra: BTreeMap::new(),
    }
}

impl Rig {
    fn sync(&self, games: Vec<StoreGameEntry>) -> StoreSyncReport {
        let report = self.host.write_store_games("romm-ext", "romm", games).unwrap();
        self.host.set_library(Arc::new(Library::load(&self.host.paths).unwrap()));
        report
    }
    fn game(&self, id: &str) -> Arc<CollectionGame> {
        self.host.game(&format!("sideload_{}", heronite_ext::ext_store_app_name("romm", id))).unwrap()
    }
    fn meta(&self, id: &str) -> LocalGameMeta {
        let file: LocalMetaFile = json_store::read(&self.host.paths.local_meta()).unwrap();
        file.games[&heronite_ext::ext_store_app_name("romm", id)].clone()
    }
    fn plan(&self, id: &str) -> LaunchPlan {
        let g = self.game(id);
        build_plan(&PlanContext::load(&self.host.paths), &SystemProbe, &g.game, g.meta.as_deref(), &LaunchOptions::default())
    }
    fn counts(&self) -> (usize, usize) {
        let side = json_store::read_value(&self.host.paths.sideload_library()).unwrap();
        let metas: LocalMetaFile = json_store::read(&self.host.paths.local_meta()).unwrap();
        (side["games"].as_array().unwrap().len(), metas.games.len())
    }
}

#[test]
fn an_emulator_entry_is_written_as_the_rom_scan_writes_a_game() {
    let r = rig();
    let rom = r.roms.join("Here.sfc");
    let report = r.sync(vec![entry("1", "fake", "snes", &rom, true)]);
    assert_eq!((report.added, report.not_playable.len(), report.missing_rom.len()), (1, 0, 0));

    let m = r.meta("1");
    assert_eq!((m.source.as_str(), m.launch_kind.as_str()), ("ext:romm", "emulator"));
    assert_eq!((m.emulator_id.as_deref(), m.emulator_profile_id.as_deref()), (Some("fake"), Some("snes")));
    assert_eq!(m.roms.as_ref().unwrap()[0].path, rom.to_string_lossy());
    assert_eq!(m.platform_id.as_deref(), Some("nintendo_super_nes"));
    assert_eq!(m.launcher_args.as_deref(), Some("{ImagePath}"));
    assert_eq!(m.plugin_id.as_deref(), Some("romm-ext"));
    assert_eq!(
        m.extra[crate::services::extensions::library_write::INSTALL_PLAN_KEY]["url"],
        "https://romm.example.org/rom",
        "installed: the plan stays, to install it again after an uninstall"
    );
    assert_eq!(m.extra[EXT_LAUNCH_KEY]["romPath"], "Here.sfc");

    let g = r.game("1");
    assert!(g.installed);
    assert_eq!(g.launch_kind.as_deref(), Some("emulator"));
    assert_eq!(g.game.art_square.as_deref(), Some("https://romm.example.org/cover.png#heronite-extension"), "public addresses only");
    let metadata: MetadataFile = json_store::read(&r.host.paths.metadata()).unwrap();
    assert_eq!(metadata.games[&format!("sideload:{}", g.app_name)].platforms, ["SNES"]);
    let lib = r.host.library().unwrap();
    assert_eq!(
        crate::collection::organize::system_extras(&lib).systems.get(&g.key).map(String::as_str),
        Some("Super Nintendo"),
        "as a scanned SNES game"
    );
    assert_eq!(crate::runtime::listed_only(&g), None);
    assert_eq!(crate::runtime::rom_not_downloaded(&g), None);
    let LaunchPlan::Emulator { rom: Some(started), .. } = r.plan("1") else { panic!("{:?}", r.plan("1")) };
    assert_eq!(started, rom.to_string_lossy());
}

#[test]
fn a_second_sync_keeps_what_the_user_chose_and_adds_nothing() {
    let r = rig();
    let rom = r.roms.join("Here.sfc");
    r.sync(vec![entry("1", "fake", "snes", &rom, true)]);
    let key = r.game("1").key.clone();
    let app = r.game("1").app_name.clone();
    // The user picks another profile, a ROM, and writes a note, a status and a category.
    json_store::update::<LocalMetaFile, _>(&r.host.paths.local_meta(), |f| {
        let m = f.games.get_mut(&app).unwrap();
        m.emulator_profile_id = Some("snes-fast".into());
        m.selected_rom_path = Some(rom.to_string_lossy().into_owned());
        Ok(())
    })
    .unwrap();
    let change = LibraryChange {
        game_key: key.clone(),
        status: Some(Some("playing".into())),
        add_categories: vec!["RPG".into()],
        notes: Some(Some("Boss next".into())),
        ..Default::default()
    };
    r.host.write_batch("tester", "Mine", vec![change]).unwrap();
    let before = r.counts();

    let report = r.sync(vec![entry("1", "fake", "snes", &rom, true)]);
    assert_eq!((report.added, report.updated), (0, 1));
    assert_eq!(r.counts(), before, "no second game");
    let m = r.meta("1");
    assert_eq!(m.emulator_profile_id.as_deref(), Some("snes-fast"), "the user's profile stays");
    assert_eq!(m.selected_rom_path.as_deref(), Some(rom.to_str().unwrap()));
    let g = r.game("1");
    assert_eq!(g.details().notes.as_deref(), Some("Boss next"));
    assert!(g.status_raw.as_deref().is_some_and(|s| s.contains("playing")), "{:?}", g.status_raw);
    assert_eq!(heronite_data::categories::Categories::load(&r.host.paths).of_game("sideload", &app), ["RPG"]);

    // The store asks for another profile: that one is taken, the user had changed it.
    r.sync(vec![entry("1", "fake", "snes", &rom, true)]);
    json_store::update::<LocalMetaFile, _>(&r.host.paths.local_meta(), |f| {
        f.games.get_mut(&app).unwrap().emulator_profile_id = Some("snes".into());
        Ok(())
    })
    .unwrap();
    r.sync(vec![entry("1", "fake", "snes", &rom, true)]);
    assert_eq!(r.meta("1").emulator_profile_id.as_deref(), Some("snes"), "back to the store's: the same as asked");
    r.sync(vec![entry("1", "fake", "snes-fast", &rom, true)]);
    assert_eq!(r.meta("1").emulator_profile_id.as_deref(), Some("snes-fast"), "the store's new choice");
}

#[test]
fn a_rom_not_downloaded_is_not_installed_and_says_so() {
    let r = rig();
    let later = r.roms.join("Later.sfc");
    let report = r.sync(vec![entry("1", "fake", "snes", &later, false), entry("2", "fake", "snes", &later, true)]);
    assert_eq!(report.missing_rom, ["2"], "said installed, no file");
    let g = r.game("1");
    assert!(!g.installed);
    assert_eq!(g.launch_kind.as_deref(), Some("emulator"), "ready for the file");
    let m = r.meta("1");
    assert!(m.extra.contains_key(crate::services::extensions::library_write::INSTALL_PLAN_KEY), "the plan stays for Install");
    assert_eq!(m.extra[EXT_LAUNCH_KEY]["handleId"], "h1");
    assert_eq!(crate::runtime::rom_not_downloaded(&g).as_deref(), Some("Game 1 is not installed: romm has not downloaded its ROM yet"));

    // A rescan of install states agrees, and flips it once the file is there.
    let probe = SystemProbe;
    heronite_launch::install_state::refresh_local_install_states(&r.host.paths, &probe).unwrap();
    assert!(!Library::load(&r.host.paths).unwrap().get(&g.key).unwrap().installed);
    std::fs::write(&later, b"rom").unwrap();
    heronite_launch::install_state::refresh_local_install_states(&r.host.paths, &probe).unwrap();
    assert!(Library::load(&r.host.paths).unwrap().get(&g.key).unwrap().installed);
}

#[test]
fn an_unknown_emulator_or_profile_lists_the_game_and_says_what_is_missing() {
    let r = rig();
    let rom = r.roms.join("Here.sfc");
    let report = r.sync(vec![entry("1", "gone", "snes", &rom, true), entry("2", "fake", "n64", &rom, true)]);
    let missing: Vec<(&str, &str, &str)> =
        report.not_playable.iter().map(|n| (n.store_game_id.as_str(), n.missing.as_str(), n.message.as_str())).collect();
    assert_eq!(missing, [("1", "emulator", "no emulator \"gone\""), ("2", "profile", "Fake Emu has no profile \"n64\"")]);
    let one = r.game("1");
    assert_eq!(r.meta("1").launch_kind, "");
    assert_eq!(one.game.install.platform.as_deref(), Some("nintendo_super_nes"), "the store's platform");
    assert_eq!(
        crate::runtime::listed_only(&one).as_deref(),
        Some("Game 1 is listed by romm and cannot be started from Heronite: there is no emulator gone")
    );
    assert_eq!(
        crate::runtime::listed_only(&r.game("2")).as_deref(),
        Some("Game 2 is listed by romm and cannot be started from Heronite: Fake Emu has no profile n64")
    );
    assert!(matches!(r.plan("1"), LaunchPlan::Unavailable(_)));

    // Once the store names one the user has, the next sync makes it playable; and back.
    r.sync(vec![entry("1", "fake", "snes", &rom, true)]);
    assert!(matches!(r.plan("1"), LaunchPlan::Emulator { .. }));
    assert!(r.meta("1").extra[EXT_LAUNCH_KEY].get("missing").is_none());
    r.sync(vec![entry("1", "gone", "snes", &rom, true)]);
    let m = r.meta("1");
    assert_eq!((m.launch_kind.as_str(), m.emulator_id.as_deref(), m.remapped_executable.as_deref()), ("", None, None));
    assert!(crate::runtime::listed_only(&r.game("1")).is_some());
}

#[test]
fn a_rom_downloaded_for_a_game_whose_emulator_is_missing_makes_it_installed() {
    let r = rig();
    let later = r.roms.join("Later.sfc");
    r.sync(vec![entry("1", "gone", "snes", &later, false), entry("2", "fake", "n64", &later, false)]);
    let installed = |id: &str| Library::load(&r.host.paths).unwrap().get(&r.game(id).key).unwrap().installed;
    let probe = SystemProbe;
    heronite_launch::install_state::refresh_local_install_states(&r.host.paths, &probe).unwrap();
    assert!(!installed("1") && !installed("2"));
    assert!(crate::services::extensions::has_download_plan(&r.game("1")), "Install downloads it");
    assert_eq!(r.meta("1").roms.unwrap()[0].path, later.to_string_lossy(), "the ROM's place is kept");

    // The download puts the ROM there: installed, and Play says what is missing.
    std::fs::write(&later, b"rom").unwrap();
    heronite_launch::install_state::refresh_local_install_states(&r.host.paths, &probe).unwrap();
    assert!(installed("1") && installed("2"));
    r.host.set_library(Arc::new(Library::load(&r.host.paths).unwrap()));
    let one = r.game("1");
    assert!(crate::services::extensions::can_remove_rom(&one), "Uninstall removes the ROM");
    assert_eq!(
        crate::runtime::listed_only(&one).as_deref(),
        Some("Game 1 is listed by romm and cannot be started from Heronite: there is no emulator gone")
    );
    assert_eq!(r.meta("1").launch_kind, "", "still not one an emulator starts");

    // A sync that finds it there says so at once.
    r.sync(vec![entry("1", "gone", "snes", &later, true)]);
    assert!(r.game("1").installed);
}

#[test]
fn a_rom_whose_emulator_s_program_is_gone_stays_installed_and_play_says_why() {
    let r = rig();
    let rom = r.roms.join("Here.sfc");
    r.sync(vec![entry("1", "fake", "snes", &rom, true)]);
    std::fs::remove_file(r._dir.path().join("bin/fake-emu")).unwrap();
    heronite_launch::install_state::refresh_local_install_states(&r.host.paths, &SystemProbe).unwrap();
    r.host.set_library(Arc::new(Library::load(&r.host.paths).unwrap()));
    let g = r.game("1");
    assert!(g.installed, "its ROM is there");
    assert_eq!(crate::runtime::listed_only(&g), None);
    assert!(matches!(r.plan("1"), LaunchPlan::Unavailable(why) if why == "Emulator executable was not found"), "{:?}", r.plan("1"));
}

#[test]
fn emulators_list_names_no_path() {
    let r = rig();
    let list = list_emulators(&r.host.paths).unwrap();
    let text = serde_json::to_string(&list).unwrap();
    assert_eq!(list[0].id, "fake");
    assert_eq!(list[0].profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["snes", "snes-fast"]);
    assert_eq!(list[0].profiles[0].platform_id.as_deref(), Some("nintendo_super_nes"));
    assert_eq!(list[0].profiles[0].extensions, ["sfc"]);
    let root = r._dir.path().to_string_lossy().into_owned();
    assert!(!text.contains(&root) && !text.contains('/') && !text.contains('\\'), "{text}");
}

#[test]
fn uri_and_steam_store_games_open_their_address() {
    let r = rig();
    let store_entry = |id: &str, launch: StoreLaunchKind| StoreGameEntry {
        installed: true,
        cover_url: None,
        cover: None,
        install_plan: None,
        launch,
        ..entry(id, "fake", "snes", &r.roms.join("Here.sfc"), true)
    };
    r.sync(vec![
        store_entry("web", StoreLaunchKind::Uri { uri: "https://play.example.org/1".into() }),
        store_entry("steam", StoreLaunchKind::Steam { app_id: 620 }),
    ]);
    assert_eq!(r.plan("web"), LaunchPlan::Browser { url: "https://play.example.org/1".into() });
    let steam = r.plan("steam");
    assert!(
        matches!(&steam, LaunchPlan::SteamUri { app_id, .. } if app_id == "620")
            || steam == LaunchPlan::Unavailable(heronite_launch::steam::not_found_message()),
        "{steam:?}"
    );
    // The window comes back: Heronite checks the install states again.
    heronite_launch::install_state::refresh_local_install_states(&r.host.paths, &SystemProbe).unwrap();
    let lib = Library::load(&r.host.paths).unwrap();
    assert!(lib.get(&r.game("web").key).unwrap().installed && lib.get(&r.game("steam").key).unwrap().installed);
}
