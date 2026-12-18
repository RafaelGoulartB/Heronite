use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use heronite_data::library::Library;
use heronite_epic::queue::{DmElement, ElementKind};
use heronite_ext::store_sync::DownloadAuth;
use heronite_ext::{StoreGameEntry, StoreLaunchKind};
use heronite_launch::emulators::{UserEmulator, UserEmulatorProfile};

use super::*;
use crate::services::extensions::library_host::AppLibraryHost;

const URL: &str = "http://192.168.1.10:8080/api/roms/42/content?session=q-secret";

/// A data folder with the emulator `fake` (profile `snes`) and an empty ROM folder.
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
    let emulator = UserEmulator {
        id: "fake".into(),
        definition_id: "custom".into(),
        name: "Fake Emu".into(),
        executable: exe.to_string_lossy().into_owned(),
        launch_kind: "native".into(),
        profiles: vec![UserEmulatorProfile {
            id: "snes".into(),
            name: "SNES".into(),
            platform_id: Some("nintendo_super_nes".into()),
            arguments: "{ImagePath}".into(),
            extensions: vec![".sfc".into()],
            ..Default::default()
        }],
        ..Default::default()
    };
    heronite_emulation::store::insert_user_emulator(&paths, emulator).unwrap();
    let roms = dir.path().join("roms");
    std::fs::create_dir_all(&roms).unwrap();
    let (tx, _rx) = unbounded();
    let host = AppLibraryHost::new(paths.clone(), tx);
    host.set_library(Arc::new(Library::load(&paths).unwrap()));
    Rig { _dir: dir, host, roms }
}

fn entry(id: &str, rom: &std::path::Path, plan: Option<InstallPlan>) -> StoreGameEntry {
    StoreGameEntry {
        store_game_id: id.into(),
        title: format!("Game {id}"),
        installed: false,
        install_path: None,
        playtime_mins: None,
        last_played: None,
        cover_url: None,
        cover: None,
        platform: None,
        launch: StoreLaunchKind::Emulator {
            emulator_id: "fake".into(),
            profile_id: "snes".into(),
            handle_id: "h1".into(),
            rom_path: format!("snes/{}", rom.file_name().unwrap().to_string_lossy()),
            rom_file: Some(rom.to_path_buf()),
        },
        install_plan: plan,
        extra: BTreeMap::new(),
    }
}

fn download_plan() -> InstallPlan {
    InstallPlan::Download {
        url: URL.into(),
        sha256: Some("ab".repeat(32)),
        size: Some(4 * 1024 * 1024),
        auth: Some(DownloadAuth { secret: "token".into(), header: None, scheme: Some("Bearer".into()) }),
    }
}

impl Rig {
    fn sync(&self, games: Vec<StoreGameEntry>) {
        self.host.write_store_games("romm-ext", "romm", games).unwrap();
        self.host.set_library(Arc::new(Library::load(&self.host.paths).unwrap()));
    }
    fn game(&self, id: &str) -> Arc<CollectionGame> {
        self.host.game(&format!("sideload_{}", heronite_ext::ext_store_app_name("romm", id))).unwrap()
    }
}

#[test]
fn install_queues_a_download_whose_element_names_no_address_and_no_secret() {
    let r = rig();
    let later = r.roms.join("snes").join("Later.sfc");
    let kept = r.roms.join("snes").join("Kept.sfc");
    r.sync(vec![entry("1", &later, Some(download_plan())), entry("2", &kept, None)]);

    let g = r.game("1");
    assert!(!g.installed && has_download_plan(&g));
    assert!(!can_remove_rom(&g), "not installed: nothing to remove");
    assert!(!has_download_plan(&r.game("2")), "no plan: Install keeps saying it is not downloaded");

    let params = queue_element(&g).unwrap();
    assert_eq!((params.runner.as_str(), params.app_name.as_str()), (RUNNER, g.app_name.as_str()));
    assert_eq!(params.title(), "Game 1");
    assert_eq!(params.size.as_deref(), Some("4 MiB"));
    let el = DmElement::new(ElementKind::Install, params);
    assert_eq!(store_of(&el).as_deref(), Some("romm"));
    let persisted = serde_json::to_string(&el).unwrap();
    for leak in ["192.168.1.10", "/api/roms", "q-secret", "token", "Bearer", "abab"] {
        assert!(!persisted.contains(leak), "{leak} in {persisted}");
    }
    // The overlay keeps the plan with the secret's name, nothing more.
    let overlay = std::fs::read_to_string(r.host.paths.local_meta()).unwrap();
    assert!(overlay.contains("\"secret\": \"token\"") || overlay.contains("\"secret\":\"token\""), "{overlay}");
}

#[test]
fn a_downloaded_rom_is_installed_and_offers_uninstall_and_the_plan_stays() {
    let r = rig();
    let rom = r.roms.join("snes").join("Here.sfc");
    std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
    std::fs::write(&rom, b"rom").unwrap();
    let mut installed = entry("1", &rom, Some(download_plan()));
    installed.installed = true;
    r.sync(vec![installed.clone(), entry("2", &rom, None)]);
    let g = r.game("1");
    assert!(g.installed && can_remove_rom(&g));
    assert!(crate::collection::can_uninstall_local_for_tests(&g));
    let no_plan = r.game("2");
    assert!(no_plan.installed && !can_remove_rom(&no_plan));
    assert!(!crate::collection::can_uninstall_local_for_tests(&no_plan), "it could not be downloaded again");

    // A second sync neither duplicates the game nor drops the plan.
    r.sync(vec![installed]);
    let file: LocalMetaFile = json_store::read(&r.host.paths.local_meta()).unwrap();
    assert_eq!(file.games.values().filter(|m| m.title == "Game 1").count(), 1);
    assert!(has_download_plan(&r.game("1")));
}

#[test]
fn a_job_with_no_extensions_or_no_plan_fails_with_a_sentence_and_sends_nothing() {
    let r = rig();
    let later = r.roms.join("snes").join("Later.sfc");
    r.sync(vec![entry("1", &later, Some(download_plan())), entry("2", &later, None)]);
    let element = |id: &str| {
        DmElement::new(
            ElementKind::Install,
            InstallParams { app_name: r.game(id).app_name.clone(), runner: RUNNER.into(), ..Default::default() },
        )
    };
    set_manager(None);
    let run = |id: &str| run_job(&r.host.paths, &element(id), &Cancel::new(), &mut |_| {});
    let off = run("1");
    assert_eq!(off.status, heronite_epic::queue::DmStatus::Error);
    assert_eq!(off.error.as_deref(), Some("Extensions are off for this run: turn them back on to download from romm"));
    assert_eq!(run("2").error.as_deref(), Some("romm gives no download for this game any more"));
    let gone = DmElement::new(
        ElementKind::Install,
        InstallParams { app_name: "ext-romm-gone".into(), runner: RUNNER.into(), ..Default::default() },
    );
    assert_eq!(run_job(&r.host.paths, &gone, &Cancel::new(), &mut |_| {}).error.as_deref(), Some("The game is no longer in the library"));
    assert!(!later.exists());
}

#[test]
fn failures_read_as_sentences_that_never_hold_the_token() {
    let cases = [
        (DownloadError::SecretMissing("token".into()), "RomM has no secret \"token\" saved: set it in its settings in Extensions"),
        (DownloadError::ReadOnly, "RomM's ROM folder was granted read-only: Heronite cannot write the ROM into it"),
        (DownloadError::Status(401), "RomM's server answered HTTP 401"),
        (
            DownloadError::NotAllowed("http://10.0.0.9:9000/rom".into()),
            "http://10.0.0.9:9000/rom is neither a local server you granted to RomM nor a site it may reach: nothing was sent",
        ),
        (DownloadError::Checksum, "The downloaded file is not the one RomM described (its SHA-256 differs), so it was deleted"),
        (DownloadError::NoSpace { needed: 3 * 1024 * 1024, free: 1024 }, "Not enough free space: 3 MiB needed, 1 KiB free"),
    ];
    for (e, text) in cases {
        assert_eq!(why(&e, "RomM"), text);
    }
}
