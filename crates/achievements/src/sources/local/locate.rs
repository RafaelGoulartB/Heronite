//! Discovery is shared by automatic refresh, the per-game scan and live
//! monitoring. Keep the missing candidates too, for the first unlock.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use crate::target::LocalTarget;

const SAVES_NAMES: [&str; 2] = ["GSE Saves", "Goldberg SteamEmu Saves"];
const LIBRARIES: [&str; 3] = ["steam_api64.dll", "steam_api.dll", "libsteam_api.so"];
// Includes Engine/Binaries/ThirdParty/Steamworks/<version>/Win64.
const WALK_DEPTH: usize = 6;
const WALK_ENTRIES: usize = 4000;
const CONFIG_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Default)]
pub struct Places {
    /// The native data folder and AppData/Roaming in the game's Wine prefix.
    pub roots: Vec<PathBuf>,
    pub public_documents: Option<PathBuf>,
    pub env_app_id: Option<String>,
    pub gse_saves: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppIdFrom {
    Pin,
    Folder,
    File(PathBuf),
    LaunchSettings,
    Collection,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Located {
    pub app_id: Option<(String, AppIdFrom)>,
    /// The game's definitions, separate from the player's progress.
    pub schema: Option<PathBuf>,
    /// The most recent file, replaced with the one actually read after a scan.
    pub state: Option<PathBuf>,
    /// Other saves in scope, newest first. A stray INI can be unrelated.
    pub alternatives: Vec<PathBuf>,
    pub candidates: Vec<PathBuf>,
}

pub fn app_id(text: &str) -> Option<String> {
    let id = text.trim();
    (id.len() <= 10 && id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u32>().is_ok_and(|n| n > 0)).then(|| id.to_owned())
}

fn config(file: &Path) -> Option<String> {
    let bytes = super::read_file(file, CONFIG_BYTES).ok()?;
    Some(super::ini::text(&bytes).ok()?.into_owned())
}

fn id_in(dir: &Path) -> Option<(String, AppIdFrom)> {
    let file = named(dir, "steam_appid.txt");
    if let Some(id) = config(&file).and_then(|s| app_id(s.lines().next()?)) {
        return Some((id, AppIdFrom::File(file)));
    }
    let file = named(dir, "steam_emu.ini");
    let id = super::ini::app_id(&super::read_file(&file, CONFIG_BYTES).ok()?)?;
    Some((id, AppIdFrom::File(file)))
}

fn emulator_dir(folders: &[PathBuf]) -> Option<PathBuf> {
    let mut queue: VecDeque<_> = folders.iter().map(|p| (p.clone(), 0usize)).collect();
    let mut fallback = None;
    let mut budget = WALK_ENTRIES;
    while let Some((dir, depth)) = queue.pop_front() {
        if dir.join("steam_settings").is_dir() {
            return Some(dir);
        }
        if dir.join("steam_emu.ini").is_file() {
            // Check the other install root for definitions as well.
            return folders.iter().find(|root| root.join("steam_settings").is_dir()).cloned().or(Some(dir));
        }
        if fallback.is_none() && (dir.join("steam_appid.txt").is_file() || LIBRARIES.iter().any(|l| dir.join(l).is_file())) {
            fallback = Some(dir.clone());
        }
        // Finish checking the directories already queued even if an
        // unrelated folder full of assets used up the enumeration budget.
        if budget == 0 || depth == WALK_DEPTH {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for e in entries.flatten().take(budget) {
            budget -= 1;
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                let name = e.file_name();
                if name.eq_ignore_ascii_case("steam_settings") {
                    return Some(dir);
                }
                let next = (e.path(), depth + 1);
                if ["bin", "binaries", "engine", "thirdparty", "steamworks", "win64", "x64"].iter().any(|s| name.eq_ignore_ascii_case(s)) {
                    queue.push_front(next);
                } else {
                    queue.push_back(next);
                }
            } else if kind.is_file() && e.file_name().eq_ignore_ascii_case("steam_emu.ini") {
                return Some(dir);
            }
        }
    }
    fallback
}

fn saves_setting<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut in_saves = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_saves = line.eq_ignore_ascii_case("[user::saves]");
            continue;
        }
        if in_saves {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    return Some(v.trim().trim_matches('"')).filter(|s| !s.is_empty());
                }
            }
        }
    }
    None
}

/// Wine games may use Windows spelling even on a case-sensitive volume.
fn named(dir: &Path, name: &str) -> PathBuf {
    let file = dir.join(name);
    if cfg!(windows) || file.exists() {
        return file;
    }
    fs::read_dir(dir)
        .ok()
        .and_then(|entries| entries.flatten().take(256).find(|e| e.file_name().eq_ignore_ascii_case(name)))
        .map(|e| e.path())
        .unwrap_or(file)
}

fn state_files(target: &LocalTarget, places: &Places, emulator: Option<&Path>, id: Option<&str>) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut add = |dir: &Path, name: &str| {
        let file = named(dir, name);
        if !files.contains(&file) {
            files.push(file);
        }
    };
    let mut both = |dir: &Path| {
        add(dir, "achievements.json");
        add(dir, "achievements.ini");
    };
    // A manual choice is exclusive. A newer save for a different profile
    // elsewhere on this PC must not take over, even if this folder is empty.
    if let Some(folder) = target.pin.as_ref().and_then(|p| p.folder.as_ref()) {
        if folder.is_absolute() {
            if let Some(id) = id.filter(|id| folder.file_name() != Some(std::ffi::OsStr::new(id))) {
                both(&folder.join(id));
            }
            both(folder);
        }
        return files;
    }
    let Some(id) = id else { return files };
    let settings = emulator.map(|dir| named(dir, "steam_settings"));
    let user = settings.as_ref().and_then(|s| config(&s.join("configs.user.ini"))).unwrap_or_default();
    if let Some(base) = &places.gse_saves {
        add(&base.join(id), "achievements.json");
        add(base, "achievements.json");
    }
    if let Some(dir) = emulator {
        let local = saves_setting(&user, "local_save_path")
            .map(String::from)
            .or_else(|| config(&settings.as_ref()?.join("local_save.txt")))
            .or_else(|| config(&dir.join("local_save.txt")));
        if let Some(path) = local.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let base = dir.join(path.replace('\\', "/"));
            add(&base.join(id), "achievements.json");
            add(&base, "achievements.json");
        }
    }
    for root in &places.roots {
        for name in saves_setting(&user, "saves_folder_name").into_iter().chain(SAVES_NAMES) {
            add(&root.join(name).join(id), "achievements.json");
        }
    }
    for root in places.public_documents.iter().chain(&places.roots) {
        let steam = named(root, "Steam");
        for name in ["CODEX", "RUNE"] {
            let dir = named(&steam, name).join(id);
            add(&dir, "achievements.ini");
            add(&dir, "achievements.json");
        }
    }
    for dir in emulator.into_iter().chain(target.folders.iter().map(PathBuf::as_path)) {
        add(dir, "achievements.ini");
        for name in ["CODEX", "RUNE"] {
            for base in [dir.join("Steam").join(name), dir.join(name)] {
                if base.is_dir() {
                    add(&base.join(id), "achievements.ini");
                }
            }
        }
    }
    files
}

fn candidates(target: &LocalTarget, places: &Places) -> Located {
    let emulator = emulator_dir(&target.folders);
    let settings = emulator.as_ref().map(|e| named(e, "steam_settings")).filter(|s| s.is_dir());
    let pin = target.pin.as_ref();
    let folder = pin.and_then(|p| p.folder.as_deref()).filter(|p| p.is_absolute());
    let id = pin
        .and_then(|p| p.app_id.as_deref())
        .and_then(app_id)
        .map(|id| (id, AppIdFrom::Pin))
        .or_else(|| folder.and_then(|p| app_id(p.file_name()?.to_str()?)).map(|id| (id, AppIdFrom::Folder)))
        .or_else(|| folder.and_then(id_in))
        .or_else(|| settings.iter().chain(&emulator).chain(&target.folders).find_map(|dir| id_in(dir)))
        .or_else(|| places.env_app_id.as_deref().and_then(app_id).map(|id| (id, AppIdFrom::LaunchSettings)))
        .or_else(|| target.steam_app_id.as_deref().and_then(app_id).map(|id| (id, AppIdFrom::Collection)));
    let schema = settings.as_deref().map(|s| named(s, "achievements.json"));
    let candidates = state_files(target, places, emulator.as_deref(), id.as_ref().map(|(id, _)| id.as_str()));
    Located { app_id: id, schema, candidates, ..Default::default() }
}

pub(crate) fn watched_files(target: &LocalTarget, places: &Places) -> Vec<PathBuf> {
    let mut found = candidates(target, places);
    // On Linux the definitions can appear after the first save.
    found.candidates.extend(found.schema.filter(|path| cfg!(target_os = "linux") || path.is_file()));
    found.candidates
}

pub fn locate(target: &LocalTarget, places: &Places) -> Located {
    let mut found = candidates(target, places);
    found.schema = found.schema.filter(|path| path.is_file());
    let mut saves: Vec<_> = found
        .candidates
        .iter()
        .filter_map(|f| {
            let meta = fs::metadata(f).ok()?;
            meta.is_file().then(|| (meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH), f.clone()))
        })
        .collect();
    saves.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    let mut saves = saves.into_iter().map(|(_, f)| f);
    found.state = saves.next();
    found.alternatives = saves.collect();
    found
}

/// The users' AppData/Roaming folders and shared Documents, including a
/// prefix with no user profile yet.
pub fn add_prefix(places: &mut Places, prefix: &Path) {
    let users = heronite_data::clients::drive_c(prefix).join("users");
    places.public_documents = Some(named(&named(&users, "Public"), "Documents"));
    let Ok(entries) = fs::read_dir(&users) else { return };
    let mut roots: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().eq_ignore_ascii_case("Public"))
        .map(|e| e.path().join("AppData/Roaming"))
        .collect();
    roots.sort();
    places.roots.extend(roots);
}

pub fn native_roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(PathBuf::from).into_iter().collect();
    }
    let home = heronite_platform::dirs::home();
    let flatpak = std::env::var_os("FLATPAK_ID").is_some();
    let xdg = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute() && !flatpak);
    xdg.or_else(|| home.map(|h| h.join(".local").join("share"))).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LocalPin;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn target(folders: Vec<PathBuf>) -> LocalTarget {
        LocalTarget { app_name: "game".into(), folders, ..Default::default() }
    }

    #[test]
    fn finds_the_emulator_its_app_id_and_the_state_in_the_saves_folder() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game");
        write(&game.join("bin/x64/steam_api64.dll"), "");
        write(&game.join("bin/x64/steam_settings/steam_appid.txt"), "480\n");
        let roaming = dir.path().join("Roaming");
        write(&roaming.join("GSE Saves/480/achievements.json"), "{}");
        let places = Places { roots: vec![roaming.clone()], ..Default::default() };
        let found = locate(&target(vec![game.clone()]), &places);
        assert_eq!(found.app_id, Some(("480".into(), AppIdFrom::File(game.join("bin/x64/steam_settings/steam_appid.txt")))));
        assert_eq!(found.schema, None);
        assert_eq!(found.state, Some(roaming.join("GSE Saves/480/achievements.json")));
    }

    #[test]
    fn the_launch_settings_and_a_pin_win_in_their_order() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Game");
        write(&game.join("steam_appid.txt"), "1");
        let mut t = target(vec![game]);
        let places = Places { env_app_id: Some("2".into()), ..Default::default() };
        assert_eq!(locate(&t, &places).app_id.unwrap().0, "1");
        t.pin = Some(LocalPin { app_id: Some("3".into()), folder: Some(dir.path().join("pinned")), off: false });
        write(&dir.path().join("pinned/achievements.json"), "{}");
        let found = locate(&t, &places);
        assert_eq!(found.app_id, Some(("3".into(), AppIdFrom::Pin)));
        assert_eq!(found.state, Some(dir.path().join("pinned/achievements.json")));
        assert_eq!(locate(&target(vec![dir.path().join("none")]), &places).app_id.unwrap().1, AppIdFrom::LaunchSettings);
    }
}
