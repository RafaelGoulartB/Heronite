//! Importing scanned ROMs (port of `emulation/import-roms.ts`) and the ROM
//! auto-scan on refresh.

use std::collections::HashMap;

use anyhow::Result;
use heronite_data::models::{CollectionGameMetadata, LocalGameMeta, LocalGameRom, LocalMetaFile, MetadataFile};
use heronite_data::status::{inferred_status_id, load_statuses};
use heronite_data::{json_store, DataPaths};
use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::pathutil::{dirname, normalize_key};
use crate::scan::{imported_with, live_emulator_ids, orphaned, preview_rom_scan, store_owned, store_owned_rom_paths};
use crate::sha1::sha1_hex;
use crate::store::{self, resolve_template};
use crate::types::{RomScanArgs, RomScanImportArgs, RomScanImportResult, RomScanItem, UpsertRomScannerArgs};
use heronite_launch::emulators::{UserEmulator, UserEmulatorProfile};

/// `emuAppName`: `emu_` + first 16 hex chars of sha1(`emulatorId|profileId|key`).
pub fn emu_app_name(emulator_id: &str, profile_id: &str, key: &str) -> String {
    let hash = sha1_hex(format!("{emulator_id}|{profile_id}|{key}").as_bytes());
    format!("emu_{}", &hash[..16])
}

fn find_existing<'a>(
    metas: &'a LocalMetaFile,
    emulator_id: &str,
    profile_id: &str,
    live: &std::collections::HashSet<String>,
    item: &RomScanItem,
) -> Option<&'a LocalGameMeta> {
    let keys: std::collections::HashSet<String> = item.roms.iter().map(|r| normalize_key(&r.path)).collect();
    let owns = |meta: &&LocalGameMeta| meta.roms.iter().flatten().any(|r| keys.contains(&normalize_key(&r.path)));
    let candidates = || metas.games.values().filter(|meta| !store_owned(meta)).filter(owns);
    candidates()
        .find(|meta| imported_with(meta, emulator_id, profile_id))
        .or_else(|| candidates().find(|meta| meta.source == "emulator" && orphaned(meta, live)))
}

/// Shallow merge into `sideload_apps/library.json` `games` like
/// `{ ...current[index], ...game }` -- except that empty art strings never
/// replace art the game already has (Heronite wipes it on re-import). `at` is
/// where each app name is in `games` (the first of it), kept up to date.
fn upsert_sideload_game(games: &mut Vec<Value>, at: &mut HashMap<String, usize>, game: Value) {
    let app = game["app_name"].as_str().unwrap_or_default().to_owned();
    match at.get(&app).and_then(|&i| games.get_mut(i)) {
        Some(current) => {
            let cur = current.as_object_mut().expect("game object");
            for (k, v) in game.as_object().expect("game object") {
                let keep_art = matches!(k.as_str(), "art_cover" | "art_square")
                    && v.as_str() == Some("")
                    && cur.get(k).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
                if !keep_art {
                    cur.insert(k.clone(), v.clone());
                }
            }
        }
        None => {
            at.insert(app, games.len());
            games.push(game);
        }
    }
}

/// Where each app name is in `games`: the first of it.
fn positions(games: &[Value]) -> HashMap<String, usize> {
    let mut at = HashMap::with_capacity(games.len());
    for (i, g) in games.iter().enumerate() {
        if let Some(app) = g.get("app_name").and_then(Value::as_str) {
            at.entry(app.to_owned()).or_insert(i);
        }
    }
    at
}

/// Adds `platform_name` to the platforms of the sideloaded game `app_name` in the metadata `file`
/// (its field source `manual`, as an edit by hand).
pub fn seed_platforms(file: &mut MetadataFile, app_name: &str, platform_name: Option<&str>) {
    let Some(platform) = platform_name.filter(|p| !p.is_empty()) else {
        return;
    };
    let key = format!("sideload:{app_name}");
    let entry = file.games.entry(key).or_insert_with(|| CollectionGameMetadata {
        app_name: app_name.into(),
        runner: "sideload".into(),
        ..Default::default()
    });
    if entry.platforms.iter().any(|p| p.eq_ignore_ascii_case(platform)) {
        return;
    }
    entry.platforms.push(platform.into());
    entry.field_sources.insert("platforms".into(), "manual".into());
}

/// What a game an emulator starts is made of (see [`emulated_entry`]).
pub struct EmulatedGame<'a> {
    pub app_name: &'a str,
    pub title: &'a str,
    /// The overlay's `source`: `emulator` for a ROM scan, `ext:<store>` for a store extension's game.
    pub source: &'a str,
    pub roms: Vec<LocalGameRom>,
    /// Its overlay entry when it is in the library already.
    pub existing: Option<LocalGameMeta>,
}

/// A game an emulator starts, as [`write_emulated_entries`] writes it.
#[derive(Debug, Clone)]
pub struct EmulatedEntry {
    /// Its overlay entry (`local_library/library.json`).
    pub meta: LocalGameMeta,
    /// Its entry in `sideload_apps/library.json`.
    pub game: Value,
    /// The name of its system, added to its metadata's platforms.
    pub platform_name: Option<String>,
}

/// The entries of a game `emulator` starts with `profile`, as the ROM scan makes them: the overlay
/// starts from `existing`, so the selected ROM, save states, notes and status survive a re-import.
/// `not_played` is the status of a game new to the library.
pub fn emulated_entry(emulator: &UserEmulator, profile: &UserEmulatorProfile, game: EmulatedGame<'_>, not_played: &str) -> EmulatedEntry {
    let EmulatedGame { app_name, title, source, roms, existing } = game;
    let template = resolve_template(emulator, profile);
    // What the emulator is: a Linux program, or a Windows one (under Wine on
    // Linux; every emulator on Windows).
    let native = emulator.launch_kind != "wine" && !cfg!(windows);
    let installed_exe = if emulator.launch_kind == "flatpak" { "flatpak".to_string() } else { emulator.executable.clone() };
    let first_rom = roms.first().map(|r| r.path.clone());
    let mut meta = existing.clone().unwrap_or_default();
    meta.app_name = app_name.to_owned();
    meta.runner = "sideload".into();
    meta.playnite_id = existing.as_ref().map(|m| m.playnite_id.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| app_name.to_owned());
    meta.source = source.to_owned();
    meta.launch_kind = "emulator".into();
    meta.title = title.to_owned();
    meta.remapped_executable = Some(installed_exe.clone());
    meta.launcher_args = Some(template.arguments.clone());
    meta.roms = Some(roms);
    meta.emulator_name = Some(emulator.name.clone());
    meta.emulator_id = Some(emulator.id.clone());
    meta.emulator_profile_id = Some(profile.id.clone());
    meta.platform_id = template.platform_id.clone();
    meta.completion_status_id = existing.as_ref().and_then(|m| m.completion_status_id.clone()).or_else(|| Some(not_played.to_owned()));

    let folder = match &first_rom {
        Some(r) => dirname(r),
        None => dirname(&installed_exe),
    };
    let game = json!({
        "runner": "sideload",
        "app_name": app_name,
        "title": title,
        "art_cover": "",
        "art_square": "",
        "is_installed": !installed_exe.is_empty() && first_rom.is_some(),
        "canRunOffline": true,
        "is_linux_native": native,
        "folder_name": folder,
        "install": {
            "executable": installed_exe,
            "platform": if native { "linux" } else { "Windows" },
            "is_dlc": false,
        },
    });
    EmulatedEntry { meta, game, platform_name: template.platform_name }
}

/// Writes `entries` to the sideload library, the overlay and the metadata (their platforms), one
/// write of each file. A game already there keeps the art and the keys the entry does not set.
pub fn write_emulated_entries(paths: &DataPaths, entries: &[EmulatedEntry]) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    json_store::update_value(&paths.sideload_library(), |doc| {
        let obj = doc.as_object_mut().expect("object");
        let games = obj.entry("games").or_insert_with(|| Value::Array(vec![]));
        if !games.is_array() {
            *games = Value::Array(vec![]);
        }
        let list = games.as_array_mut().expect("array");
        let mut at = positions(list);
        for e in entries {
            upsert_sideload_game(list, &mut at, e.game.clone());
        }
        Ok(())
    })?;
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for e in entries {
            file.games.insert(e.meta.app_name.clone(), e.meta.clone());
        }
        Ok(())
    })?;
    json_store::update::<MetadataFile, _>(&paths.metadata(), |file| {
        for e in entries {
            seed_platforms(file, &e.meta.app_name, e.platform_name.as_deref());
        }
        Ok(())
    })?;
    Ok(())
}

/// `importScannedRoms`.
pub fn import_scanned_roms(paths: &DataPaths, args: &RomScanImportArgs) -> Result<RomScanImportResult> {
    let mut result = RomScanImportResult { scanner_id: args.scanner_id.clone().unwrap_or_default(), ..Default::default() };
    let Some(emulator) = store::get_user_emulator(paths, &args.emulator_id)? else {
        result.errors.push(tr!("Emulator not found.").into());
        return Ok(result);
    };
    let Some(profile) = emulator.profile(&args.profile_id).cloned() else {
        result.errors.push(tr!("Emulator profile not found.").into());
        return Ok(result);
    };
    let scanner = store::upsert_rom_scanner(
        paths,
        UpsertRomScannerArgs {
            id: args.scanner_id.clone(),
            name: None,
            emulator_id: emulator.id.clone(),
            profile_id: profile.id.clone(),
            directory: args.directory.clone(),
            scan_subfolders: args.scan_subfolders,
            merge_related_files: args.merge_related_files,
            auto_scan_on_refresh: args.auto_scan_on_refresh,
            rom_glob: args.rom_glob.clone(),
        },
    )?;
    result.scanner_id = scanner.id;

    let mut metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    // A store extension's ROM stays its game's, also when picked by hand.
    let theirs = store_owned_rom_paths(&metas);
    let selected: Vec<&RomScanItem> = args
        .games
        .iter()
        .filter(|g| g.import && !g.roms.is_empty())
        .filter(|g| !g.roms.iter().any(|r| theirs.contains(&normalize_key(&r.path))))
        .collect();
    result.skipped = args.games.len() - selected.len();
    if selected.is_empty() {
        return Ok(result);
    }

    let statuses = load_statuses(paths)?;
    let not_played = inferred_status_id(0.0, &statuses);

    let live = live_emulator_ids(paths)?;
    let mut entries: Vec<EmulatedEntry> = vec![];
    for item in selected {
        let existing = find_existing(&metas, &emulator.id, &profile.id, &live, item).cloned();
        let mut identity: Vec<String> = item.roms.iter().map(|r| normalize_key(&r.path)).collect();
        identity.sort();
        let app_name =
            existing.as_ref().map(|m| m.app_name.clone()).unwrap_or_else(|| emu_app_name(&emulator.id, &profile.id, &identity.join("|")));
        let roms: Vec<LocalGameRom> = match &existing {
            Some(ex) => {
                let incoming: Vec<String> = item.roms.iter().map(|r| normalize_key(&r.path)).collect();
                ex.roms
                    .iter()
                    .flatten()
                    .filter(|r| !incoming.contains(&normalize_key(&r.path)))
                    .cloned()
                    .chain(item.roms.iter().cloned())
                    .collect()
            }
            None => item.roms.clone(),
        };
        let title = if !item.title.is_empty() {
            item.title.clone()
        } else {
            existing.as_ref().map(|m| m.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| app_name.clone())
        };
        let entry = emulated_entry(
            &emulator,
            &profile,
            EmulatedGame { app_name: &app_name, title: &title, source: "emulator", roms, existing: existing.clone() },
            &not_played,
        );
        metas.games.insert(app_name, entry.meta.clone());
        entries.push(entry);
        if existing.is_some() {
            result.updated += 1;
        } else {
            result.imported += 1;
        }
    }

    write_emulated_entries(paths, &entries)?;
    log::info!("ROM scan imported {}, updated {}", result.imported, result.updated);
    Ok(result)
}

/// Outcome of scanning ROM folders in the background.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AutoScanReport {
    /// Folders that were scanned.
    pub scanned: usize,
    /// Newly imported games.
    pub imported: usize,
    /// One message per folder that could not be scanned (missing folder,
    /// unknown emulator, ...).
    pub errors: Vec<String>,
}

fn is_legacy_indicator_title(title: &str) -> bool {
    ["eboot", "eboot.bin"].iter().any(|t| title.trim().eq_ignore_ascii_case(t))
}

/// Games of folder indicator emulators (RPCS3, Vita3K, shadPS4) imported
/// before the scan named them were all called "EBOOT".
fn retitle_legacy_folder_games(paths: &DataPaths, games: &[RomScanItem], emulator_id: &str, profile_id: &str) -> Result<()> {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let live = live_emulator_ids(paths)?;
    let renames: Vec<(String, String)> = games
        .iter()
        .filter(|g| g.already_imported && !g.title.is_empty())
        .filter_map(|g| {
            let meta = find_existing(&metas, emulator_id, profile_id, &live, g)?;
            (is_legacy_indicator_title(&meta.title) && meta.title != g.title).then(|| (meta.app_name.clone(), g.title.clone()))
        })
        .collect();
    if renames.is_empty() {
        return Ok(());
    }
    // The library first, the meta last: the meta tells which games are still
    // legacy, so a failure in between is retried by the next scan.
    json_store::update_value(&paths.sideload_library(), |doc| {
        let games = doc.get_mut("games").and_then(Value::as_array_mut).into_iter().flatten();
        for game in games {
            let new = renames.iter().find(|(app, _)| game["app_name"].as_str() == Some(app.as_str()));
            if let (Some((_, title)), true) = (new, game["title"].as_str().is_some_and(is_legacy_indicator_title)) {
                game["title"] = Value::String(title.clone());
            }
        }
        Ok(())
    })?;
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        for (app_name, title) in &renames {
            if let Some(meta) = file.games.get_mut(app_name).filter(|m| is_legacy_indicator_title(&m.title)) {
                meta.title = title.clone();
            }
        }
        Ok(())
    })?;
    Ok(())
}

/// Scans one saved folder and imports the games not imported yet.
pub fn scan_saved_folder(paths: &DataPaths, scanner: &crate::types::RomScanner) -> Result<(usize, Vec<String>)> {
    let preview = preview_rom_scan(
        paths,
        &RomScanArgs {
            emulator_id: scanner.emulator_id.clone(),
            profile_id: scanner.profile_id.clone(),
            directory: scanner.directory.clone(),
            scan_subfolders: Some(scanner.scan_subfolders),
            merge_related_files: Some(scanner.merge_related_files),
            rom_glob: scanner.rom_glob.clone(),
        },
    )?;
    let mut errors = preview.errors.clone();
    if let Err(e) = retitle_legacy_folder_games(paths, &preview.games, &scanner.emulator_id, &scanner.profile_id) {
        log::warn!("Could not rename games imported as EBOOT: {e:#}");
    }
    let newcomers: Vec<RomScanItem> = preview
        .games
        .into_iter()
        .filter(|g| !g.already_imported)
        .map(|mut g| {
            g.import = true;
            g
        })
        .collect();
    if newcomers.is_empty() {
        return Ok((0, errors));
    }
    let result = import_scanned_roms(
        paths,
        &RomScanImportArgs {
            emulator_id: scanner.emulator_id.clone(),
            profile_id: scanner.profile_id.clone(),
            directory: scanner.directory.clone(),
            scanner_id: Some(scanner.id.clone()),
            scan_subfolders: Some(scanner.scan_subfolders),
            merge_related_files: Some(scanner.merge_related_files),
            auto_scan_on_refresh: Some(scanner.auto_scan_on_refresh),
            rom_glob: scanner.rom_glob.clone(),
            games: newcomers,
        },
    )?;
    errors.extend(result.errors);
    Ok((result.imported, errors))
}

/// `runAutoRomScanners` with a report: every scanner with `autoScanOnRefresh`
/// (or, with `only`, exactly that scanner whatever its flag) imports the games
/// not imported yet.
pub fn run_rom_scanners(paths: &DataPaths, only: Option<&str>) -> Result<AutoScanReport> {
    let mut report = AutoScanReport::default();
    for scanner in store::list_rom_scanners(paths)? {
        match only {
            Some(id) if scanner.id != id => continue,
            None if !scanner.auto_scan_on_refresh => continue,
            _ => {}
        }
        report.scanned += 1;
        match scan_saved_folder(paths, &scanner) {
            Ok((n, errors)) => {
                report.imported += n;
                report.errors.extend(errors.into_iter().map(|e| format!("{}: {e}", scanner.name)));
            }
            Err(e) => report.errors.push(format!("{}: {e:#}", scanner.name)),
        }
    }
    Ok(report)
}

/// `runAutoRomScanners`: for every scanner with `autoScanOnRefresh`, imports
/// the games not imported yet.
pub fn run_auto_rom_scanners(paths: &DataPaths) -> Result<usize> {
    Ok(run_rom_scanners(paths, None)?.imported)
}

/// `setEmulatorLaunchRom`: remembers which ROM (disc) to launch.
pub fn set_emulator_launch_rom(paths: &DataPaths, app_name: &str, rom_path: &str) -> Result<Option<LocalGameMeta>> {
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        Ok(file.games.get_mut(app_name).map(|m| {
            m.selected_rom_path = Some(rom_path.to_string());
            m.clone()
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::UpsertUserEmulatorArgs;
    use std::fs::{create_dir_all, write};

    fn setup() -> (tempfile::TempDir, DataPaths, tempfile::TempDir, String, String) {
        let data_dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(data_dir.path());
        let roms = tempfile::tempdir().unwrap();
        create_dir_all(roms.path().join("Sub")).unwrap();
        write(roms.path().join("Alpha (USA).iso"), "x").unwrap();
        write(roms.path().join("Sub/Beta (EU).iso"), "x").unwrap();
        let e = store::upsert_user_emulator(
            &paths,
            UpsertUserEmulatorArgs {
                definition_id: "pcsx2".into(),
                name: "PCSX2".into(),
                executable: "/opt/pcsx2".into(),
                launch_kind: "native".into(),
                ..Default::default()
            },
        )
        .unwrap();
        (data_dir, paths, roms, e.id, e.profiles[0].id.clone())
    }

    fn scan(paths: &DataPaths, e: &str, p: &str, dir: &str) -> Vec<RomScanItem> {
        preview_rom_scan(paths, &RomScanArgs { emulator_id: e.into(), profile_id: p.into(), directory: dir.into(), ..Default::default() })
            .unwrap()
            .games
    }

    #[test]
    fn an_entry_merges_into_its_game_and_a_new_one_is_added_once() {
        let game = |app: &str, title: &str, art: &str| json!({ "app_name": app, "title": title, "art_square": art });
        let mut list = vec![game("a", "A", "a.png"), game("b", "B", "b.png")];
        let mut at = positions(&list);
        for g in [game("b", "B2", ""), game("c", "C", "c.png"), game("c", "C2", "")] {
            upsert_sideload_game(&mut list, &mut at, g);
        }
        let titles: Vec<(&str, &str)> = list.iter().map(|g| (g["title"].as_str().unwrap(), g["art_square"].as_str().unwrap())).collect();
        assert_eq!(titles, [("A", "a.png"), ("B2", "b.png"), ("C2", "c.png")], "empty art keeps the game's");
    }

    #[test]
    fn import_writes_all_files_and_reimport_updates() {
        let (_h, paths, roms, e, p) = setup();
        let dir = roms.path().to_str().unwrap();
        let games = scan(&paths, &e, &p, dir);
        assert_eq!(games.len(), 2);
        let r = import_scanned_roms(
            &paths,
            &RomScanImportArgs {
                emulator_id: e.clone(),
                profile_id: p.clone(),
                directory: dir.into(),
                games: games.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((r.imported, r.updated, r.skipped), (2, 0, 0));
        assert!(r.errors.is_empty());
        assert!(!r.scanner_id.is_empty());

        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert_eq!(metas.games.len(), 2);
        let alpha = metas.games.values().find(|m| m.title == "Alpha").unwrap();
        assert!(alpha.app_name.starts_with("emu_"));
        assert_eq!(alpha.launch_kind, "emulator");
        assert_eq!(alpha.source, "emulator");
        assert_eq!(alpha.remapped_executable.as_deref(), Some("/opt/pcsx2"));
        assert_eq!(alpha.launcher_args.as_deref(), Some("-fullscreen -slowboot -- {ImagePath}"));
        assert_eq!(alpha.platform_id.as_deref(), Some("sony_playstation2"));
        assert_eq!(alpha.completion_status_id.as_deref(), Some("not-played"));
        assert_eq!(alpha.playnite_id, alpha.app_name);

        let side = json_store::read_value(&paths.sideload_library()).unwrap();
        let list = side["games"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        let g = list.iter().find(|g| g["title"] == "Alpha").unwrap();
        assert_eq!(g["runner"], "sideload");
        assert_eq!(g["is_installed"], true);
        assert_eq!(g["canRunOffline"], true);
        assert_eq!(g["install"]["executable"], "/opt/pcsx2");
        assert_eq!(g["install"]["platform"], if cfg!(windows) { "Windows" } else { "linux" });
        assert_eq!(g["is_linux_native"], !cfg!(windows));
        assert_eq!(g["folder_name"].as_str().unwrap(), dir);

        let md: MetadataFile = json_store::read(&paths.metadata()).unwrap();
        let m = &md.games[&format!("sideload:{}", alpha.app_name)];
        assert_eq!(m.platforms, ["PlayStation 2"]);
        assert_eq!(m.field_sources["platforms"], "manual");

        assert_eq!(store::list_rom_scanners(&paths).unwrap().len(), 1);

        let again = scan(&paths, &e, &p, dir);
        assert!(again.iter().all(|g| g.already_imported && !g.import));
        json_store::update_value(&paths.sideload_library(), |doc| {
            doc["games"][0]["art_cover"] = json!("https://art/1.png");
            Ok(())
        })
        .unwrap();
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            let k = f.games.keys().next().unwrap().clone();
            f.games.get_mut(&k).unwrap().selected_rom_path = Some("/x/sel.iso".into());
            Ok(())
        })
        .unwrap();
        let mut forced = again.clone();
        for g in &mut forced {
            g.import = true;
        }
        let r2 = import_scanned_roms(
            &paths,
            &RomScanImportArgs { emulator_id: e, profile_id: p, directory: dir.into(), games: forced, ..Default::default() },
        )
        .unwrap();
        assert_eq!((r2.imported, r2.updated), (0, 2));
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert_eq!(metas.games.len(), 2);
        assert!(metas.games.values().any(|m| m.selected_rom_path.as_deref() == Some("/x/sel.iso")));
        let side = json_store::read_value(&paths.sideload_library()).unwrap();
        assert_eq!(side["games"].as_array().unwrap().len(), 2);
        assert_eq!(side["games"][0]["art_cover"], "https://art/1.png");
    }

    #[test]
    fn a_scan_leaves_a_store_extension_s_rom_to_its_game() {
        let (_h, paths, roms, e, p) = setup();
        let dir = roms.path().to_str().unwrap();
        let alpha = roms.path().join("Alpha (USA).iso").to_string_lossy().into_owned();
        let emulator = store::get_user_emulator(&paths, &e).unwrap().unwrap();
        let rom = LocalGameRom { name: None, path: alpha.clone(), extra: Default::default() };
        let game = EmulatedGame { app_name: "ext-romm-1", title: "Alpha", source: "ext:romm", roms: vec![rom], existing: None };
        let entry = emulated_entry(&emulator, emulator.profile(&p).unwrap(), game, "not-played");
        assert_eq!((entry.meta.source.as_str(), entry.meta.launch_kind.as_str()), ("ext:romm", "emulator"));
        write_emulated_entries(&paths, &[entry]).unwrap();

        let games = scan(&paths, &e, &p, dir);
        let found = games.iter().find(|g| g.title == "Alpha").unwrap();
        assert!(found.already_imported && !found.import, "its ROM counts as imported");
        store::upsert_rom_scanner(
            &paths,
            UpsertRomScannerArgs { emulator_id: e.clone(), profile_id: p.clone(), directory: dir.into(), ..Default::default() },
        )
        .unwrap();
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 1, "only Beta");
        // Picked by hand: still not adopted nor imported a second time.
        let forced: Vec<RomScanItem> = games.into_iter().map(|g| RomScanItem { import: true, ..g }).collect();
        let r = import_scanned_roms(
            &paths,
            &RomScanImportArgs { emulator_id: e, profile_id: p, directory: dir.into(), games: forced, ..Default::default() },
        )
        .unwrap();
        assert_eq!((r.imported, r.updated, r.skipped), (0, 1, 1));
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert_eq!(metas.games.len(), 2);
        assert_eq!(metas.games["ext-romm-1"].source, "ext:romm");
        let side = json_store::read_value(&paths.sideload_library()).unwrap();
        assert_eq!(side["games"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn auto_scan_imports_only_newcomers() {
        let (_h, paths, roms, e, p) = setup();
        let dir = roms.path().to_str().unwrap();
        store::upsert_rom_scanner(
            &paths,
            UpsertRomScannerArgs { emulator_id: e.clone(), profile_id: p.clone(), directory: dir.into(), ..Default::default() },
        )
        .unwrap();
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 2);
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 0);
        write(roms.path().join("Gamma.iso"), "x").unwrap();
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 1);
        store::upsert_rom_scanner(
            &paths,
            UpsertRomScannerArgs {
                emulator_id: e,
                profile_id: p,
                directory: dir.into(),
                auto_scan_on_refresh: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        write(roms.path().join("Delta.iso"), "x").unwrap();
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 0);
    }

    #[test]
    fn discs_imported_as_a_game_each_stay_apart_when_one_is_missing() {
        let (_h, paths, roms, e, p) = setup();
        let disc = |n: usize| {
            let dir = roms.path().join(format!("Riven (USA) (Disc {n})"));
            create_dir_all(&dir).unwrap();
            write(dir.join(format!("Riven (USA) (Disc {n}).iso")), "x").unwrap();
        };
        let dir = roms.path().to_str().unwrap();
        disc(1);
        disc(2);
        store::upsert_rom_scanner(
            &paths,
            UpsertRomScannerArgs { emulator_id: e.clone(), profile_id: p.clone(), directory: dir.into(), ..Default::default() },
        )
        .unwrap();
        let discs = || {
            let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
            let mut found: Vec<(String, Vec<String>)> = metas
                .games
                .into_values()
                .filter(|m| m.title.contains("Riven"))
                .map(|m| (m.title, m.roms.into_iter().flatten().filter_map(|r| r.name).collect()))
                .collect();
            found.sort();
            found
        };
        let is = |title: &str, names: &[&str]| (title.to_string(), names.iter().map(|n| n.to_string()).collect::<Vec<_>>());

        // As a version that kept them apart imported them.
        let apart: Vec<RomScanItem> = scan(&paths, &e, &p, dir)
            .into_iter()
            .find(|g| g.roms.len() == 2)
            .unwrap()
            .roms
            .into_iter()
            .map(|r| RomScanItem { title: "Riven (USA)".into(), roms: vec![r], already_imported: false, import: true })
            .collect();
        let args =
            RomScanImportArgs { emulator_id: e.clone(), profile_id: p.clone(), directory: dir.into(), games: apart, ..Default::default() };
        assert_eq!(import_scanned_roms(&paths, &args).unwrap().imported, 2);
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            let first = f.games.values_mut().find(|m| m.roms.iter().flatten().any(|r| r.path.contains("Disc 1"))).unwrap();
            first.title = "My Riven".into();
            Ok(())
        })
        .unwrap();
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 2, "Alpha and Beta");
        let before = [is("My Riven", &["Disc 1"]), is("Riven (USA)", &["Disc 2"])];
        assert_eq!(discs(), before);

        disc(3);
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 1, "the new disc alone");
        let all = [before[0].clone(), before[1].clone(), is("Riven (USA)", &["Disc 3"])];
        assert_eq!(discs(), all);

        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |f| {
            f.games.retain(|_, m| !m.roms.iter().flatten().any(|r| r.path.contains("Disc 2")));
            Ok(())
        })
        .unwrap();
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 1, "the removed disc alone");
        assert_eq!(discs(), all);
    }

    #[test]
    fn a_new_disc_joins_the_game_its_discs_were_merged_into() {
        let (_h, paths, roms, e, p) = setup();
        let disc = |n: usize| {
            let dir = roms.path().join(format!("Riven/CD{n}"));
            create_dir_all(&dir).unwrap();
            write(dir.join(format!("Riven (Disc {n}).iso")), "x").unwrap();
        };
        disc(1);
        disc(2);
        store::upsert_rom_scanner(
            &paths,
            UpsertRomScannerArgs { emulator_id: e, profile_id: p, directory: roms.path().to_str().unwrap().into(), ..Default::default() },
        )
        .unwrap();
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 3, "Alpha, Beta and Riven");
        disc(3);
        assert_eq!(run_auto_rom_scanners(&paths).unwrap(), 0);
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        let riven: Vec<usize> = metas.games.values().filter(|m| m.title == "Riven").map(|m| m.roms.iter().flatten().count()).collect();
        assert_eq!(riven, [3]);
    }
}
