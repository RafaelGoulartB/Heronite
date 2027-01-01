//! Which local games count as installed (port of `install-state.ts`): the pure rules, and
//! [`refresh_local_install_states`] that applies them to `sideload_apps/library.json` (and to the
//! cached Steam library).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use heronite_data::install_health::{is_path_storage_unavailable, MountCache, Mounts};
use heronite_data::models::{CompletionStatus, GameInfo, InstallInfo, LocalGameMeta, LocalMetaFile};
use heronite_data::steam_owned::{SteamOwnedFile, SteamSource};
use heronite_data::{json_store, DataPaths};
use serde_json::Value;

use crate::plan::{emulator_executable, PlanContext};
use crate::probe::Probe;
use crate::steam::{
    find_steam_binary, installed_app_ids, list_installed_games, not_a_game, steam_cdn_covers, SteamInstalledGame, SteamLocator,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallState {
    pub is_installed: bool,
    pub executable: String,
}

fn first_existing(probe: &dyn Probe, paths: &[Option<&str>]) -> String {
    paths.iter().flatten().find(|p| !p.is_empty() && probe.exists(p)).map(|p| p.to_string()).unwrap_or_default()
}

/// `emulatorRomInstalled`.
pub fn emulator_rom_installed(meta: &LocalGameMeta, probe: &dyn Probe) -> bool {
    match meta.roms.as_ref().filter(|r| !r.is_empty()) {
        None => meta.remapped_executable.as_deref().map(|p| probe.exists(p)).unwrap_or(false),
        Some(roms) => roms.iter().any(|r| probe.exists(&r.path)),
    }
}

/// `nextInstallState`: what `is_installed` / `install.executable` should be.
pub fn next_install_state(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    meta: &LocalGameMeta,
    installed_steam: &HashSet<String>,
    steam_bin: Option<&str>,
) -> InstallState {
    next_install_state_with_mounts(ctx, probe, game, meta, installed_steam, &HashSet::new(), false, steam_bin, None, None)
}

fn next_install_state_with_mounts(
    ctx: &PlanContext,
    probe: &dyn Probe,
    game: &GameInfo,
    meta: &LocalGameMeta,
    installed_steam: &HashSet<String>,
    unmounted_steam_apps: &HashSet<String>,
    has_unmounted_steam_lib: bool,
    steam_bin: Option<&str>,
    mounts: Option<&Mounts>,
    mount_cache: Option<&MountCache>,
) -> InstallState {
    let local_exe = || first_existing(probe, &[meta.remapped_executable.as_deref(), game.install.executable.as_deref()]);
    let key = format!("{}_{}", game.runner, game.app_name);
    let offline = |raw: &str| {
        mounts.is_some_and(|m| {
            let p = Path::new(raw);
            p.is_absolute() && is_path_storage_unavailable(p, mount_cache.and_then(|c| c.get(&key)), m)
        })
    };

    if meta.launch_kind == "steam-uri" {
        let app_id = meta.steam_app_id.as_deref().unwrap_or("");
        let in_manifests = !app_id.is_empty() && installed_steam.contains(app_id);
        let on_offline_drive = game.is_installed && !in_manifests && (unmounted_steam_apps.contains(app_id) || has_unmounted_steam_lib);
        let installed = in_manifests || on_offline_drive;
        return InstallState {
            is_installed: installed,
            executable: if installed { steam_bin.unwrap_or("steam").to_string() } else { String::new() },
        };
    }

    // A software tool: whether its program is still there is the system's to say when it opens.
    if meta.launch_kind == heronite_data::software::LAUNCH_KIND {
        return InstallState { is_installed: game.is_installed, executable: String::new() };
    }

    // Installed in the launcher, store client or Xbox app it came from (their sync says so; there
    // is no executable), while its folder is there or on a temporarily unmounted volume.
    if matches!(
        meta.launch_kind.as_str(),
        heronite_data::launchers::LAUNCH_KIND | heronite_data::clients::LAUNCH_KIND | heronite_data::xbox::LAUNCH_KIND
    ) {
        let folder = game.install.install_path.as_deref().filter(|f| !f.is_empty());
        let ok = folder.is_none_or(|f| probe.exists(f) || offline(f));
        return InstallState { is_installed: game.is_installed && ok, executable: String::new() };
    }

    if meta.launch_kind == "emulator" {
        let executable = emulator_executable(ctx, meta).unwrap_or_else(local_exe);
        let roms_offline = game.is_installed && meta.roms.as_ref().is_some_and(|roms| roms.iter().any(|r| offline(&r.path)));
        let roms_ok = emulator_rom_installed(meta, probe) || roms_offline;
        let exe_ok = if meta.emulator_id.as_deref().map(|s| !s.is_empty()).unwrap_or(false) && executable == "flatpak" {
            // Flatpak is Linux's; inside Heronite's own Flatpak sandbox `/var/lib/flatpak`
            // is invisible, so never stat it directly here.
            !cfg!(windows)
        } else {
            !executable.is_empty() && (probe.exists(&executable) || (game.is_installed && offline(&executable)))
        };
        // A store extension's game is installed while its ROM is there (its store downloaded it):
        // Play says what else is missing, the emulator's program kept for it to name.
        let store_rom = meta.source.starts_with("ext:");
        let installed = roms_ok && (exe_ok || store_rom);
        return InstallState { is_installed: installed, executable: if exe_ok || store_rom { executable } else { String::new() } };
    }

    // Uninstall can leave a linked program on disk, especially in another client's
    // library. Only installing or linking it again should undo that choice.
    if !game.is_installed && meta.launch_kind == "executable" && meta.source.starts_with("ext:") && meta.plugin_id.is_some() {
        return InstallState { is_installed: false, executable: game.install.executable.clone().unwrap_or_default() };
    }

    if meta.source.starts_with("ext:") && !matches!(meta.launch_kind.as_str(), "executable" | "emulator") {
        // Listed for an emulator or a profile the user does not have: installed while its ROM is there.
        if meta.roms.as_ref().is_some_and(|r| !r.is_empty()) {
            let roms_offline = game.is_installed && meta.roms.iter().flatten().any(|r| offline(&r.path));
            let installed = emulator_rom_installed(meta, probe) || roms_offline;
            return InstallState { is_installed: installed, executable: game.install.executable.clone().unwrap_or_default() };
        }
        // Heronite does not start it from a file (an address, a Steam game, one only listed):
        // installed as its store's last sync said.
        return InstallState { is_installed: game.is_installed, executable: game.install.executable.clone().unwrap_or_default() };
    }

    // Started by a command: installed while its folder is there (or on an offline drive).
    if let Some((_, folder)) = heronite_data::sideload::command_of(game) {
        let ok = probe.exists(folder) || (game.is_installed && offline(folder));
        return InstallState { is_installed: ok, executable: game.install.executable.clone().unwrap_or_default() };
    }
    let executable = local_exe();
    if meta.launch_kind == "executable" || !executable.is_empty() {
        if executable.is_empty() && game.is_installed {
            let stored = meta.remapped_executable.as_deref().or(game.install.executable.as_deref()).unwrap_or("");
            if !stored.is_empty() && offline(stored) {
                return InstallState { is_installed: true, executable: stored.to_string() };
            }
            // Keep the stored executable path if there is no backup in `remapped_executable`, so
            // reconnecting a drive or restoring the file can recover it.
            let kept = if meta.remapped_executable.as_deref().is_some_and(|s| !s.is_empty()) {
                String::new()
            } else {
                game.install.executable.clone().unwrap_or_default()
            };
            return InstallState { is_installed: false, executable: kept };
        }
        return InstallState { is_installed: !executable.is_empty(), executable };
    }
    InstallState { is_installed: false, executable: String::new() }
}

/// The sideload entry + Collection metadata created for a Steam game found by scanning manifests
/// (`steamSideloadEntry`).
pub fn steam_sideload_entry(game: &SteamInstalledGame, steam_bin: Option<&str>, status_id: &str) -> (GameInfo, LocalGameMeta) {
    let app_name = format!("steam_{}", game.app_id);
    let (art_cover, art_square) = steam_cdn_covers(&game.app_id);
    let mut info = GameInfo {
        runner: "sideload".into(),
        app_name: app_name.clone(),
        title: game.name.clone(),
        art_cover: Some(art_cover),
        art_square: Some(art_square),
        is_installed: true,
        // Steam runs it: native to the system Heronite runs on.
        is_linux_native: Some(cfg!(not(windows))),
        install: InstallInfo {
            executable: Some(steam_bin.unwrap_or("steam").to_string()),
            platform: Some(if cfg!(windows) { "Windows" } else { "linux" }.into()),
            is_dlc: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    info.rest.insert("canRunOffline".into(), serde_json::Value::Bool(false));
    let meta = LocalGameMeta {
        app_name,
        runner: "sideload".into(),
        playnite_id: format!("steam_{}", game.app_id),
        source: "steam".into(),
        launch_kind: "steam-uri".into(),
        steam_app_id: Some(game.app_id.clone()),
        store_game_id: Some(game.app_id.clone()),
        title: game.name.clone(),
        launcher_args: Some(format!("steam://rungameid/{}", game.app_id)),
        completion_status_id: Some(status_id.to_string()),
        ..Default::default()
    };
    let mut meta = meta;
    meta.extra.insert(heronite_data::steam_owned::AUTO_KEY.into(), Value::Bool(true));
    (info, meta)
}

fn new_steam_entries(
    installed_games: Vec<SteamInstalledGame>,
    known: &mut HashSet<String>,
    owned: &SteamOwnedFile,
    statuses: &[CompletionStatus],
    steam_bin: Option<&str>,
) -> Vec<(GameInfo, LocalGameMeta)> {
    let mut entries = Vec::new();
    for g in installed_games {
        if known.insert(g.app_id.clone()) {
            let minutes = owned.owned_or_shared(&g.app_id).map_or(0, |o| o.playtime_minutes);
            let status = heronite_data::status::inferred_status_id(minutes as f64, statuses);
            entries.push(steam_sideload_entry(&g, steam_bin, &status));
        }
    }
    entries
}

fn refresh_owned_installs(
    paths: &DataPaths,
    installed_steam: &HashSet<String>,
    unmounted_apps: &HashSet<String>,
    has_unmounted_lib: bool,
) -> anyhow::Result<bool> {
    let file = SteamOwnedFile::read(paths);
    let next_of = |g: &heronite_data::steam_owned::SteamOwnedGame| {
        installed_steam.contains(&g.app_id) || (g.installed && (unmounted_apps.contains(&g.app_id) || has_unmounted_lib))
    };
    if !file.games.iter().chain(&file.family).any(|g| g.installed != next_of(g)) {
        return Ok(false);
    }
    json_store::update::<SteamOwnedFile, _>(&paths.steam_owned(), |f| {
        for g in f.games.iter_mut().chain(f.family.iter_mut()) {
            g.installed = next_of(g);
        }
        Ok(())
    })?;
    Ok(true)
}

/// What [`refresh_local_install_states`] changed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RefreshReport {
    /// Games whose `is_installed` / executable changed.
    pub updated: usize,
    /// Steam games installed outside the Collection, added to it.
    pub added: usize,
}

impl RefreshReport {
    pub fn changed(&self) -> bool {
        self.updated > 0 || self.added > 0
    }
}

fn launch_kind_for_local_exe(existing: &str) -> &'static str {
    if existing == "emulator" {
        "emulator"
    } else {
        "executable"
    }
}

/// `refreshLocalInstallStates`: recomputes `is_installed` and the executable of every sideloaded
/// game with Collection metadata (a game uninstalled from Steam, a moved executable, a missing
/// ROM...) and adds the Steam games installed since the last run, unless the game is already in the
/// Collection from another source (its Steam twin, `heronite_data::steam_owned`) or reading Steam
/// is turned off (`heronite_data::settings::read_steam_library`).
pub fn refresh_local_install_states(paths: &DataPaths, probe: &dyn Probe) -> anyhow::Result<RefreshReport> {
    let ctx = PlanContext::load(paths);
    let mounts = Mounts::current();
    let mount_cache = MountCache::load(paths);
    let locator = SteamLocator::detect(&ctx.global, probe);
    let installed_steam = installed_app_ids(&locator);
    let (has_unmounted_steam, unmounted_steam_apps) = locator.unmounted_library_apps(&mounts);
    let steam_bin = find_steam_binary(probe);
    let metas: LocalMetaFile = json_store::read(&paths.local_meta())?;
    let doc = json_store::read_value(&paths.sideload_library())?;
    let entries: Vec<GameInfo> = doc
        .get("games")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(|g| serde_json::from_value(g.clone()).ok()).collect())
        .unwrap_or_default();

    let mut states: HashMap<String, InstallState> = HashMap::new();
    // `syncMetaExecutable`: the executable that was found goes to the meta.
    let mut meta_exes: HashMap<String, String> = HashMap::new();
    for game in &entries {
        if let Some(meta) = metas.games.get(&game.app_name) {
            let next = next_install_state_with_mounts(
                &ctx,
                probe,
                game,
                meta,
                &installed_steam,
                &unmounted_steam_apps,
                has_unmounted_steam,
                steam_bin.as_deref(),
                Some(&mounts),
                Some(&mount_cache),
            );
            if !next.executable.is_empty()
                && Some(next.executable.as_str()) != meta.remapped_executable.as_deref()
                && meta.launch_kind != "steam-uri"
            {
                meta_exes.insert(game.app_name.clone(), next.executable.clone());
            }
            if next.is_installed != game.is_installed || next.executable != game.install.executable.as_deref().unwrap_or("") {
                states.insert(game.app_name.clone(), next);
            }
        } else if game.is_installed && !game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser")) {
            // Sideload entry without Collection metadata: only flip true -> false when its absolute exe is gone.
            if let Some(exe) = game.install.executable.as_deref().map(str::trim).filter(|e| !e.is_empty() && Path::new(e).is_absolute()) {
                let key = format!("{}_{}", game.runner, game.app_name);
                if !probe.exists(exe) && !is_path_storage_unavailable(Path::new(exe), mount_cache.get(&key), &mounts) {
                    states.insert(game.app_name.clone(), InstallState { is_installed: false, executable: exe.to_string() });
                }
            }
        }
    }

    let mut known: HashSet<String> = metas.games.values().filter_map(|m| m.steam_app_id.clone()).collect();
    for game in &entries {
        if let Some(id) = game.app_name.strip_prefix("steam_").filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) {
            known.insert(id.to_string());
        }
    }
    // The cache keeps mirroring the manifests (the entries that stay need it);
    // only adding games is turned off with Stores → Steam's switch.
    let owned_changed = refresh_owned_installs(paths, &installed_steam, &unmounted_steam_apps, has_unmounted_steam)?;
    let mut new_steam = Vec::new();
    let mut installed_games = if heronite_data::settings::read_steam_library(paths) { list_installed_games(&locator) } else { Vec::new() };
    // Only the client knows which manifests belong to its full game list. The Web API
    // can omit e.g. an installed free game not played yet. Still respect hidden games.
    let owned = SteamOwnedFile::read(paths);
    if owned.known() && !installed_games.is_empty() {
        if owned.source == Some(SteamSource::Account) {
            let hidden =
                owned.steam_id.as_deref().map(|id| crate::steam::hidden::hidden_app_ids(&locator.installs(), id)).unwrap_or_default();
            installed_games.retain(|g| {
                !not_a_game(&g.name, &g.app_id)
                    && !hidden.contains(&g.app_id)
                    && owned.owned_or_shared(&g.app_id).is_none_or(|game| !game.hidden)
            });
        } else {
            installed_games.retain(|g| owned.get(&g.app_id).is_some_and(|game| !game.hidden));
        }
    }
    if installed_games.iter().any(|g| !known.contains(&g.app_id)) {
        // Installed through Steam for a game the Collection has from another source.
        if let Ok(lib) = heronite_data::Library::load(paths) {
            known.extend(lib.games.iter().filter_map(|g| g.steam_link.as_ref().map(|l| l.app_id.clone())));
        }
    }
    if installed_games.iter().any(|g| !known.contains(&g.app_id)) {
        let statuses = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
        new_steam = new_steam_entries(installed_games, &mut known, &owned, &statuses, steam_bin.as_deref());
    }

    if !meta_exes.is_empty() || !new_steam.is_empty() {
        json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |file| {
            for (app, exe) in &meta_exes {
                if let Some(m) = file.games.get_mut(app) {
                    m.launch_kind = launch_kind_for_local_exe(&m.launch_kind).into();
                    m.remapped_executable = Some(exe.clone());
                }
            }
            for (_, meta) in &new_steam {
                file.games.entry(meta.app_name.clone()).or_insert_with(|| meta.clone());
            }
            Ok(())
        })?;
    }
    let report = RefreshReport { updated: states.len() + usize::from(owned_changed), added: new_steam.len() };
    if states.is_empty() && new_steam.is_empty() {
        return Ok(report);
    }
    json_store::update_value(&paths.sideload_library(), |doc| {
        let obj = doc.as_object_mut().expect("update_value gives an object");
        let games = obj.entry("games").or_insert_with(|| Value::Array(Vec::new()));
        if !games.is_array() {
            *games = Value::Array(Vec::new());
        }
        let list = games.as_array_mut().expect("array");
        for g in list.iter_mut() {
            let Some(state) = g.get("app_name").and_then(Value::as_str).and_then(|a| states.get(a)) else { continue };
            let Some(entry) = g.as_object_mut() else { continue };
            entry.insert("is_installed".into(), Value::Bool(state.is_installed));
            let install = entry.entry("install").or_insert_with(|| Value::Object(Default::default()));
            if !install.is_object() {
                *install = Value::Object(Default::default());
            }
            install["executable"] = Value::String(state.executable.clone());
        }
        for (info, _) in &new_steam {
            list.push(serde_json::to_value(info)?);
        }
        Ok(())
    })?;
    if report.updated > 0 {
        log::info!("Updated install state for {} local game(s)", report.updated);
    }
    if report.added > 0 {
        log::info!("Added {} installed Steam game(s) to the local library", report.added);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;
    use heronite_data::models::LocalGameRom;
    use heronite_data::DataPaths;

    fn ctx() -> PlanContext {
        let mut c = PlanContext::load(&DataPaths::at("/nonexistent-heroic-root"));
        c.emulators.emulators.push(crate::emulators::UserEmulator {
            id: "e1".into(),
            definition_id: "custom".into(),
            executable: "/emu/pcsx2".into(),
            launch_kind: "native".into(),
            ..Default::default()
        });
        c
    }

    fn game(exe: &str) -> GameInfo {
        GameInfo {
            runner: "sideload".into(),
            app_name: "g".into(),
            install: InstallInfo { executable: Some(exe.into()), ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn steam_games_follow_manifests() {
        let meta = LocalGameMeta { launch_kind: "steam-uri".into(), steam_app_id: Some("400".into()), ..Default::default() };
        let probe = FakeProbe::new("/h");
        let installed: HashSet<String> = ["400".to_string()].into();
        let on = next_install_state(&ctx(), &probe, &game(""), &meta, &installed, Some("/usr/bin/steam"));
        assert_eq!(on, InstallState { is_installed: true, executable: "/usr/bin/steam".into() });
        let off = next_install_state(&ctx(), &probe, &game("/usr/bin/steam"), &meta, &HashSet::new(), None);
        assert_eq!(off, InstallState { is_installed: false, executable: String::new() });
    }

    #[test]
    fn emulator_games_need_emulator_and_rom() {
        let probe = FakeProbe::new("/h").with_path("/emu/pcsx2").with_path("/roms/a.iso");
        let mut meta = LocalGameMeta {
            launch_kind: "emulator".into(),
            emulator_id: Some("e1".into()),
            roms: Some(vec![LocalGameRom { name: None, path: "/roms/a.iso".into(), extra: Default::default() }]),
            ..Default::default()
        };
        let s = next_install_state(&ctx(), &probe, &game(""), &meta, &HashSet::new(), None);
        assert_eq!(s, InstallState { is_installed: true, executable: "/emu/pcsx2".into() });
        meta.roms.as_mut().unwrap()[0].path = "/roms/missing.iso".into();
        let s = next_install_state(&ctx(), &probe, &game(""), &meta, &HashSet::new(), None);
        assert!(!s.is_installed);
        assert_eq!(s.executable, "/emu/pcsx2", "emulator itself is still present");
    }

    #[test]
    fn a_store_extension_s_rom_game_is_installed_while_its_rom_is_there_whatever_its_emulator() {
        let rom = |path: &str| Some(vec![LocalGameRom { name: None, path: path.into(), extra: Default::default() }]);
        let probe = FakeProbe::new("/h").with_path("/roms/a.sfc");
        // Its emulator's program is gone: installed, and the program is kept for Play to say so.
        let mut meta = LocalGameMeta {
            source: "ext:romm".into(),
            launch_kind: "emulator".into(),
            emulator_id: Some("e1".into()),
            roms: rom("/roms/a.sfc"),
            ..Default::default()
        };
        let s = next_install_state(&ctx(), &probe, &game(""), &meta, &HashSet::new(), None);
        assert_eq!(s, InstallState { is_installed: true, executable: "/emu/pcsx2".into() });
        meta.source = "emulator".into();
        assert!(
            !next_install_state(&ctx(), &probe, &game(""), &meta, &HashSet::new(), None).is_installed,
            "a scanned ROM needs its emulator"
        );

        // Listed for an emulator the user does not have: as its ROM, not as the last sync said.
        let missing = LocalGameMeta { source: "ext:romm".into(), roms: rom("/roms/a.sfc"), ..Default::default() };
        let s = next_install_state(&ctx(), &probe, &game(""), &missing, &HashSet::new(), None);
        assert_eq!(s, InstallState { is_installed: true, executable: String::new() });
        let not_yet = LocalGameMeta { roms: rom("/roms/later.sfc"), ..missing.clone() };
        let synced_installed = GameInfo { is_installed: true, ..game("") };
        assert!(!next_install_state(&ctx(), &probe, &synced_installed, &not_yet, &HashSet::new(), None).is_installed);
    }

    #[test]
    fn plain_executables_prefer_remapped_path() {
        let probe = FakeProbe::new("/h").with_path("/new/game").with_path("/old/game");
        let meta = LocalGameMeta { launch_kind: "executable".into(), remapped_executable: Some("/new/game".into()), ..Default::default() };
        assert_eq!(next_install_state(&ctx(), &probe, &game("/old/game"), &meta, &HashSet::new(), None).executable, "/new/game");
        let gone = LocalGameMeta { launch_kind: "executable".into(), ..Default::default() };
        assert!(!next_install_state(&ctx(), &probe, &game("/nope"), &gone, &HashSet::new(), None).is_installed);
    }

    #[test]
    fn a_store_extension_s_game_with_no_program_stays_as_its_store_said() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let entry = |app: &str, installed: bool, exe: &str, platform: &str| {
            serde_json::json!({ "runner": "sideload", "app_name": app, "title": app, "is_installed": installed,
                "install": { "executable": exe, "platform": platform }, "browserUrl": "https://play.example.org" })
        };
        let games = serde_json::json!({ "games": [
            entry("ext-a-uri", true, "", "Browser"), entry("ext-a-none", true, "", "sony_playstation4"),
            entry("ext-a-off", false, "", "Browser"), entry("ext-a-exec", true, "/gone/game", "linux"),
        ] });
        json_store::write(&paths.sideload_library(), &games).unwrap();
        let meta =
            |app: &str, kind: &str| serde_json::json!({ "appName": app, "runner": "sideload", "source": "ext:a", "launchKind": kind });
        let metas = serde_json::json!({ "games": {
            "ext-a-uri": meta("ext-a-uri", ""), "ext-a-none": meta("ext-a-none", ""), "ext-a-off": meta("ext-a-off", ""),
            "ext-a-exec": meta("ext-a-exec", "executable"),
        } });
        json_store::write(&paths.local_meta(), &metas).unwrap();

        refresh_local_install_states(&paths, &FakeProbe::new("/h")).unwrap();
        let doc = json_store::read_value(&paths.sideload_library()).unwrap();
        let installed: Vec<bool> = doc["games"].as_array().unwrap().iter().map(|g| g["is_installed"].as_bool().unwrap()).collect();
        assert_eq!(installed, [true, true, false, false], "only a program that is gone makes one not installed");
    }

    #[test]
    fn refresh_follows_steam_uninstalls_and_installs() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let steamapps = home.join(".steam/steam/steamapps");
        std::fs::create_dir_all(&steamapps).unwrap();
        std::fs::write(
            steamapps.join("appmanifest_620.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"620\"\n\t\"name\"\t\t\"Portal 2\"\n\t\"StateFlags\"\t\t\"4\"\n}\n",
        )
        .unwrap();
        let paths = DataPaths::at(dir.path().join("heroic"));
        std::fs::create_dir_all(paths.sideload_library().parent().unwrap()).unwrap();
        std::fs::write(
            paths.sideload_library(),
            r#"{"games": [{"runner": "sideload", "app_name": "steam_400", "title": "Portal", "is_installed": true, "install": {"executable": "steam", "platform": "linux"}, "zz": 1}]}"#,
        )
        .unwrap();
        std::fs::create_dir_all(paths.local_meta().parent().unwrap()).unwrap();
        std::fs::write(
            paths.local_meta(),
            r#"{"games": {"steam_400": {"appName": "steam_400", "runner": "sideload", "launchKind": "steam-uri", "steamAppId": "400", "title": "Portal"}}}"#,
        )
        .unwrap();
        let probe = FakeProbe::new(home.to_str().unwrap()).with_steam_roots(vec![home.join(".steam/steam")]);

        let report = refresh_local_install_states(&paths, &probe).unwrap();
        assert_eq!(report, RefreshReport { updated: 1, added: 1 });
        let doc = json_store::read_value(&paths.sideload_library()).unwrap();
        let games = doc["games"].as_array().unwrap();
        assert_eq!(games[0]["is_installed"], false);
        assert_eq!(games[0]["install"]["executable"], "");
        assert_eq!(games[0]["zz"], 1);
        assert_eq!(games[1]["app_name"], "steam_620");
        assert_eq!(games[1]["is_installed"], true);
        let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap();
        assert_eq!(metas.games["steam_620"].launch_kind, "steam-uri");

        assert!(!refresh_local_install_states(&paths, &probe).unwrap().changed());

        std::fs::write(
            steamapps.join("appmanifest_870780.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"870780\"\n\t\"name\"\t\t\"Control\"\n\t\"StateFlags\"\t\t\"4\"\n}\n",
        )
        .unwrap();
        std::fs::create_dir_all(paths.legendary_library().parent().unwrap()).unwrap();
        std::fs::write(
            paths.legendary_library(),
            r#"{"library":[{"runner":"legendary","app_name":"ctl","title":"Control","install":{}}],"__timestamp":{"library":"x"}}"#,
        )
        .unwrap();
        std::fs::write(paths.steam_owned(), r#"{"games":[{"appId":"870780","name":"Control"}],"updatedAt":"x"}"#).unwrap();
        let report = refresh_local_install_states(&paths, &probe).unwrap();
        assert_eq!(report, RefreshReport { updated: 1, added: 0 });
        let owned = heronite_data::steam_owned::SteamOwnedFile::read(&paths);
        assert!(owned.games[0].installed);
        let doc = json_store::read_value(&paths.sideload_library()).unwrap();
        assert_eq!(doc["games"].as_array().unwrap().len(), 2);

        std::fs::write(
            steamapps.join("appmanifest_10.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"10\"\n\t\"name\"\t\t\"Counter-Strike\"\n\t\"StateFlags\"\t\t\"4\"\n}\n",
        )
        .unwrap();
        std::fs::write(
            paths.steam_owned(),
            r#"{"games":[{"appId":"870780","name":"Control","installed":true},{"appId":"10","name":"Counter-Strike","hidden":true}],"updatedAt":"x"}"#,
        )
        .unwrap();
        assert_eq!(refresh_local_install_states(&paths, &probe).unwrap().added, 0);
        let doc = json_store::read_value(&paths.sideload_library()).unwrap();
        assert_eq!(doc["games"].as_array().unwrap().len(), 2);

        // An unplayed free game may only have a local manifest. The client
        // still filters it until its next read. Web ownership isn't required.
        std::fs::write(steamapps.join("appmanifest_440.acf"), r#""AppState" { "appid" "440" "name" "Team Fortress 2" "StateFlags" "4" }"#)
            .unwrap();
        assert_eq!(refresh_local_install_states(&paths, &probe).unwrap().added, 0);
        // Games missing from the Web response still respect the selected account's
        // local hidden list, as well as the client library's filters.
        for (id, name) in [("42", "Example Playtest"), ("43", "Hidden game")] {
            let text = format!(r#""AppState" {{ "appid" "{id}" "name" "{name}" "StateFlags" "4" }}"#);
            std::fs::write(steamapps.join(format!("appmanifest_{id}.acf")), text).unwrap();
        }
        std::fs::create_dir_all(home.join(".steam/steam/config")).unwrap();
        let hidden = home.join(".steam/steam/userdata/22202/config/cloudstorage/cloud-storage-namespace-1.json");
        std::fs::create_dir_all(hidden.parent().unwrap()).unwrap();
        std::fs::write(hidden, r#"[["user-collections.hidden",{"value":"{\"added\":[43]}"}]]"#).unwrap();
        json_store::update::<SteamOwnedFile, _>(&paths.steam_owned(), |f| {
            f.steam_id = Some("76561197960287930".into());
            f.source = Some(SteamSource::Account);
            Ok(())
        })
        .unwrap();
        assert_eq!(refresh_local_install_states(&paths, &probe).unwrap().added, 1);
        let doc = json_store::read_value(&paths.sideload_library()).unwrap();
        assert_eq!(doc["games"][2]["app_name"], "steam_440");
        assert!(!refresh_local_install_states(&paths, &probe).unwrap().changed());
    }

    #[test]
    fn steam_game_on_unmounted_library_stays_installed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let steam = home.join(".steam/steam");
        let steamapps = steam.join("steamapps");
        std::fs::create_dir_all(&steamapps).unwrap();
        let (root_mount, offline_lib, empty_lib) = if cfg!(windows) {
            (r"C:\", r"Z:\\SteamLibrary", r"Z:\\EmptySteamLib")
        } else {
            ("/", "/run/media/offline/SteamLibrary", "/run/media/offline/EmptySteamLib")
        };
        std::fs::write(
            steamapps.join("libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{offline_lib}\"\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"400\"\t\t\"1000\"\n\t\t}}\n\t}}\n}}\n"),
        )
        .unwrap();
        let probe = FakeProbe::new(home.to_str().unwrap()).with_steam_roots(vec![steam]);
        let locator = SteamLocator::detect(&Default::default(), &probe);
        let mounts = Mounts::from_entries(vec![heronite_data::install_health::MountPoint {
            point: std::path::PathBuf::from(root_mount),
            fs: "ext4".into(),
            source: "/dev/root".into(),
        }]);
        let (unknown, apps) = locator.unmounted_library_apps(&mounts);
        assert!(!unknown, "modern VDF with apps table does not trigger blanket fallback");
        assert!(apps.contains("400"));

        let mut g = game("/usr/bin/steam");
        g.is_installed = true;
        let m = LocalGameMeta { launch_kind: "steam-uri".into(), steam_app_id: Some("400".into()), ..Default::default() };
        let next = next_install_state_with_mounts(
            &ctx(),
            &probe,
            &g,
            &m,
            &HashSet::new(),
            &apps,
            unknown,
            Some("/usr/bin/steam"),
            Some(&mounts),
            None,
        );
        assert!(next.is_installed, "unmounted Steam library must not flip the game to uninstalled");

        std::fs::write(
            steamapps.join("libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{empty_lib}\"\n\t\t\"apps\"\n\t\t{{\n\t\t}}\n\t}}\n}}\n"),
        )
        .unwrap();
        let (unknown_empty, apps_empty) = locator.unmounted_library_apps(&mounts);
        assert!(!unknown_empty);
        assert!(apps_empty.is_empty());
        let uninstalled = next_install_state_with_mounts(
            &ctx(),
            &probe,
            &g,
            &m,
            &HashSet::new(),
            &apps_empty,
            unknown_empty,
            Some("/usr/bin/steam"),
            Some(&mounts),
            None,
        );
        assert!(!uninstalled.is_installed, "empty unmounted apps table must not mask mounted uninstalls");
    }
}
