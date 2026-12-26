//! Engine fingerprints (Unity, Unreal, Ren'Py, Godot, Electron) and the
//! exact folders their saves live in.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::backup::SavesGame;
use super::precise;
use super::roots::{self, GameRoots};
use super::scan::Found;
use super::SaveSource;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EngineKind {
    Unity,
    Unreal,
    RenPy,
    Godot,
    Electron,
}

impl EngineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unity => "unity",
            Self::Unreal => "unreal",
            Self::RenPy => "renpy",
            Self::Godot => "godot",
            Self::Electron => "electron",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct EngineFeatures {
    pub kinds: Vec<EngineKind>,
    /// Exact folders (root kind, relative path) holding this game's saves.
    pub exact_dirs: Vec<(String, String)>,
    /// Names read from engine metadata (`app.info`, `.uproject`, ...).
    pub tokens: Vec<String>,
    /// Electron's `userData` folder names (`package.json`).
    pub electron_names: Vec<String>,
}

impl EngineFeatures {
    pub fn has(&self, kind: EngineKind) -> bool {
        self.kinds.contains(&kind)
    }

    fn add_kind(&mut self, kind: EngineKind) {
        if !self.kinds.contains(&kind) {
            self.kinds.push(kind);
        }
    }

    fn add_exact(&mut self, root: String, rel: String) {
        if rel.is_empty() {
            return;
        }
        let rel = rel.replace('\\', "/").trim_end_matches('/').to_string();
        if !self.exact_dirs.iter().any(|(r, d)| *r == root && *d == rel) {
            self.exact_dirs.push((root, rel));
        }
    }

    fn add_token(&mut self, token: &str) {
        let token = token.trim();
        if token.len() >= 3 && !self.tokens.iter().any(|t| t.eq_ignore_ascii_case(token)) {
            self.tokens.push(token.to_string());
        }
    }

    /// Whether the engine proves a location: it is inside an exact folder or
    /// one of its path components carries an engine-read name.
    pub fn verifies_location(&self, root: &str, rel: &str) -> bool {
        let rel = rel.replace('\\', "/");
        for (r, dir) in &self.exact_dirs {
            if r.eq_ignore_ascii_case(root) && (rel == *dir || rel.starts_with(&format!("{dir}/"))) {
                return true;
            }
        }
        let lower = rel.to_ascii_lowercase();
        let parts: Vec<&str> = lower.split('/').filter(|part| !part.is_empty()).collect();
        // Unreal's `Saved` root holds Config/Logs/Crashes too: a token in an
        // ancestor folder does not prove the whole `Saved` tree is saves.
        if parts.last().is_some_and(|part| part.eq_ignore_ascii_case("saved")) {
            return false;
        }
        for token in &self.tokens {
            let needle = token.to_ascii_lowercase();
            if parts.iter().any(|part| *part == needle) {
                return true;
            }
        }
        false
    }
}

fn dir_entries(dir: &Path) -> Vec<fs::DirEntry> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    entries
}

fn ci_entry(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.exists() {
        return Some(direct);
    }
    dir_entries(dir).into_iter().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)).map(|e| e.path())
}

/// Resolves `components` under `base`, matching existing names in any case.
fn resolve_ci(base: &Path, components: &[&str]) -> Option<PathBuf> {
    let mut cur = base.to_path_buf();
    for comp in components {
        if comp.is_empty() || *comp == "." {
            continue;
        }
        if *comp == ".." {
            cur.pop();
            continue;
        }
        cur = ci_entry(&cur, comp)?;
    }
    cur.is_dir().then_some(cur)
}

fn has_file_with_ext(dir: &Path, ext: &str, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    for e in dir_entries(dir) {
        let Some(name) = e.file_name().to_str().map(str::to_ascii_lowercase) else { continue };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_file() && name.ends_with(ext) {
            return true;
        }
        if ft.is_dir() && !name.starts_with('.') && has_file_with_ext(&e.path(), ext, depth - 1) {
            return true;
        }
    }
    false
}

fn find_ext_file(dir: &Path, ext: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    for e in dir_entries(dir) {
        let Some(name) = e.file_name().to_str().map(str::to_ascii_lowercase) else { continue };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_file() && name.ends_with(ext) {
            return Some(e.path());
        }
        if ft.is_dir() && !name.starts_with('.') {
            if let Some(found) = find_ext_file(&e.path(), ext, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Adds a candidate folder under the Wine prefix's user folder, using the
/// actual on-disk casing when it exists.
fn add_prefix_dir(features: &mut EngineFeatures, user_dir: Option<&Path>, roots: &GameRoots, rel_parts: &[&str]) {
    let Some(user_dir) = user_dir else { return };
    let Some(found) = resolve_ci(user_dir, rel_parts) else { return };
    if let Some((root, rel)) = precise::map_host_path(&found, roots) {
        features.add_exact(root, rel);
    }
}

fn detect_unity(install: &Path, user_dir: Option<&Path>, roots: &GameRoots, features: &mut EngineFeatures) {
    let mut unity_data: Option<PathBuf> = None;
    let mut marker_dll = false;
    for e in dir_entries(install) {
        let name = e.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_file() && lower == "unityplayer.dll" {
            marker_dll = true;
        }
        if ft.is_dir() && lower.ends_with("_data") {
            let dir = e.path();
            if ci_entry(&dir, "app.info").is_some() || ci_entry(&dir, "globalgamemanagers").is_some() || ci_entry(&dir, "managed").is_some()
            {
                unity_data = Some(dir);
                break;
            }
        }
    }
    // `<install>/<Game>/<Game>_Data` layouts.
    let fallback = dir_entries(install).into_iter().filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).find_map(|e| {
        dir_entries(&e.path()).into_iter().find_map(|d| {
            let name = d.file_name().to_string_lossy().to_ascii_lowercase();
            (name.ends_with("_data") && ci_entry(&d.path(), "app.info").is_some()).then(|| d.path())
        })
    });
    if let Some(data) = unity_data.as_ref().or(fallback.as_ref()) {
        if let Some(info) = ci_entry(data, "app.info") {
            if let Ok(text) = fs::read_to_string(info) {
                let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
                let company = lines.first().copied().unwrap_or("");
                let product = lines.get(1).copied().unwrap_or("");
                if !product.is_empty() {
                    features.add_token(product);
                    if !company.is_empty() {
                        features.add_token(company);
                        add_prefix_dir(features, user_dir, roots, &["AppData", "LocalLow", company, product]);
                    }
                    add_prefix_dir(features, user_dir, roots, &["AppData", "LocalLow", product]);
                }
            }
        }
    }
    if unity_data.is_some() || marker_dll {
        features.add_kind(EngineKind::Unity);
    }
}

fn detect_unreal(install: &Path, user_dir: Option<&Path>, roots: &GameRoots, features: &mut EngineFeatures) {
    let has_engine_binaries = resolve_ci(install, &["Engine", "Binaries"]).is_some();
    let uproject = find_ext_file(install, ".uproject", 3);
    let has_pak = has_file_with_ext(install, ".pak", 3);
    if !has_engine_binaries && uproject.is_none() && !has_pak {
        return;
    }
    features.add_kind(EngineKind::Unreal);
    let mut projects: Vec<String> = Vec::new();
    if let Some(file) = uproject {
        if let Some(stem) = file.file_stem().and_then(|s| s.to_str()) {
            features.add_token(stem);
            projects.push(stem.to_string());
        }
    }
    // Shipping builds usually keep the project name as the game's subfolder
    // or in the install folder name.
    if let Some(name) = install.file_name().and_then(|n| n.to_str()) {
        projects.push(name.to_string());
    }
    // Packaged Unreal games put `<Project>/Binaries` (and `Content`) next to
    // `Engine/`; the per-user folder under `AppData/Local` is named after
    // that project (`ZingangGame`, `ProjectMayhem`, `SB`).
    for e in dir_entries(install) {
        if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case("engine") {
            continue;
        }
        let path = e.path();
        if resolve_ci(&path, &["Binaries"]).is_some() || resolve_ci(&path, &["Content"]).is_some() {
            features.add_token(&name);
            projects.push(name);
        }
    }
    if let Some(user_dir) = user_dir {
        // `<LocalAppData>/<Project>/Saved/SaveGames` (and `Saved/Saves`).
        if let Ok(entries) = fs::read_dir(user_dir.join("AppData").join("Local")) {
            for e in entries.filter_map(Result::ok).filter(|e| e.path().is_dir()) {
                let folder = e.file_name().to_string_lossy().into_owned();
                let named = projects.iter().any(|p| p.eq_ignore_ascii_case(&folder));
                let saved =
                    resolve_ci(&e.path(), &["Saved", "SaveGames"]).is_some() || resolve_ci(&e.path(), &["Saved", "Saves"]).is_some();
                // Many games share the default prefix: another game's
                // `Saved/SaveGames` under `AppData/Local` is not ours. Unnamed
                // folders are only taken when the prefix belongs to this game.
                if named || (saved && roots.dedicated_prefix) {
                    for sub in [["Saved", "SaveGames"], ["Saved", "Saves"]] {
                        add_prefix_dir(features, Some(user_dir), roots, &["AppData", "Local", &folder, sub[0], sub[1]]);
                    }
                }
            }
        }
    }
}

fn detect_renpy(install: &Path, user_dir: Option<&Path>, roots: &GameRoots, features: &mut EngineFeatures) {
    let game_dir = ci_entry(install, "game");
    let renpy_dir = ci_entry(install, "renpy");
    let rpyc = has_file_with_ext(install, ".rpyc", 2);
    let is_renpy = renpy_dir.is_some()
        || (game_dir.is_some()
            && (rpyc
                || has_file_with_ext(game_dir.as_deref().unwrap(), ".rpy", 1)
                || has_file_with_ext(game_dir.as_deref().unwrap(), ".rpyc", 1)));
    if !is_renpy {
        return;
    }
    features.add_kind(EngineKind::RenPy);
    if let Some(inst) = resolve_ci(install, &["game", "saves"]) {
        if let Some((root, rel)) = precise::map_host_path(&inst, roots) {
            features.add_exact(root, rel);
        }
    }
    // `config.save_directory = "Name-123"` in the game's scripts names the
    // `%APPDATA%/RenPy/<save_directory>` folder exactly.
    let mut save_dir: Option<String> = None;
    if let Some(gd) = game_dir {
        for e in dir_entries(&gd) {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) && (name.ends_with(".rpy") || name.ends_with(".rpyc")) {
                if let Ok(text) = fs::read_to_string(e.path()) {
                    for line in text.lines() {
                        let line = line.trim();
                        if line.starts_with('#') {
                            continue;
                        }
                        if let Some(rest) = line.strip_prefix("define config.save_directory") {
                            let value = rest.trim().trim_start_matches('=').trim();
                            if let Some(first) = value.chars().next().filter(|c| *c == '"' || *c == '\'') {
                                if let Some(end) = value[1..].find(first) {
                                    let dir = value[1..1 + end].trim();
                                    if !dir.is_empty() && !dir.contains('/') && !dir.contains('\\') && !dir.contains("..") {
                                        save_dir = Some(dir.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(user_dir) = user_dir {
        if let Some(name) = save_dir.as_deref() {
            add_prefix_dir(features, Some(user_dir), roots, &["AppData", "Roaming", "RenPy", name]);
        } else if let Some(renpy) = resolve_ci(user_dir, &["AppData", "Roaming", "RenPy"]) {
            // Match the `RenPy/<folder>` by title/app name (if there is only
            // one folder in a dedicated prefix it is certainly the game's).
            let mut dirs = dir_entries(&renpy).into_iter().filter(|e| e.path().is_dir()).map(|e| e.path()).collect::<Vec<_>>();
            let matched: Vec<PathBuf> = if dirs.len() == 1 && roots.dedicated_prefix {
                dirs.clone()
            } else {
                dirs.retain(|d| {
                    let n = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let n = super::scan::normalize_token(&n);
                    features.tokens.iter().any(|t| {
                        let t = super::scan::normalize_token(t);
                        !t.is_empty() && (n == t || n.contains(&t) || (n.len() >= 4 && t.contains(&n)))
                    })
                });
                dirs
            };
            for dir in matched {
                if let Some((root, rel)) = precise::map_host_path(&dir, roots) {
                    features.add_exact(root, rel);
                }
            }
        }
    }
}

fn detect_godot(install: &Path, user_dir: Option<&Path>, roots: &GameRoots, features: &mut EngineFeatures) {
    let project = find_ext_file(install, "project.godot", 2);
    let pck = find_ext_file(install, ".pck", 2);
    if project.is_none() && pck.is_none() {
        return;
    }
    let mut name: Option<String> = None;
    let mut custom: Option<String> = None;
    if let Some(file) = project.as_ref() {
        if let Ok(text) = fs::read_to_string(file) {
            for line in text.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix("config/name=") {
                    name = Some(rest.trim().trim_matches('"').to_string());
                } else if let Some(rest) = line.strip_prefix("config/custom_user_dir_name=") {
                    custom = Some(rest.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    let name =
        name.filter(|n| !n.is_empty()).or_else(|| pck.as_ref().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())));
    features.add_kind(EngineKind::Godot);
    if let Some(n) = name.as_deref() {
        features.add_token(n);
        add_prefix_dir(features, user_dir, roots, &["AppData", "Roaming", "Godot", "app_userdata", n]);
        if let Some(c) = custom.as_deref().filter(|c| !c.is_empty()) {
            features.add_token(c);
            add_prefix_dir(features, user_dir, roots, &["AppData", "Roaming", c]);
        } else {
            add_prefix_dir(features, user_dir, roots, &["AppData", "Roaming", n]);
        }
    }
}

fn electron_app_names(install: &Path) -> Vec<String> {
    let package = install.join("resources").join("app").join("package.json");
    let Ok(text) = fs::read_to_string(package) else { return Vec::new() };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let mut names = Vec::new();
    for key in ["productName", "name"] {
        let Some(name) = json.get(key).and_then(serde_json::Value::as_str).map(str::trim).filter(|n| !n.is_empty()) else {
            continue;
        };
        if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
            continue;
        }
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    names
}

fn detect_electron(install: &Path, user_dir: Option<&Path>, roots: &GameRoots, features: &mut EngineFeatures) {
    let names = electron_app_names(install);
    if names.is_empty() {
        return;
    }
    features.add_kind(EngineKind::Electron);
    for name in &names {
        features.add_token(name);
        features.electron_names.push(name.clone());
        add_prefix_dir(features, user_dir, roots, &["AppData", "Roaming", name]);
    }
}

/// Detects the engines the game's install folder (and its metadata files)
/// point to, and the exact save folders they imply.
pub fn detect(game: &SavesGame, roots: &GameRoots) -> EngineFeatures {
    let mut features = EngineFeatures::default();
    let Some(install) = roots.install.as_deref().map(Path::new).filter(|p| p.is_dir()) else { return features };
    let prefix = roots.prefix.as_deref().map(Path::new);
    let user_dir: Option<PathBuf> = prefix.and_then(|p| {
        let user = roots::wine_user(p, None)?;
        let dir = p.join("drive_c").join("users").join(user);
        dir.is_dir().then_some(dir)
    });
    let tokens = super::scan::game_tokens(game);
    for token in &tokens {
        // Game title tokens are hints for the folder scans, not engine evidence.
        let _ = token;
    }
    let user_ref = user_dir.as_deref();
    detect_unity(install, user_ref, roots, &mut features);
    detect_unreal(install, user_ref, roots, &mut features);
    detect_renpy(install, user_ref, roots, &mut features);
    detect_godot(install, user_ref, roots, &mut features);
    detect_electron(install, user_ref, roots, &mut features);
    features
}

/// Scans the exact folders of the detected engines.
pub fn scan_feature_dirs(features: &EngineFeatures, roots: &GameRoots, out: &mut Found) {
    for (root, rel) in &features.exact_dirs {
        precise::scan_location(out, roots, root, rel, SaveSource::EngineFeature);
    }
}

/// Extra normalized-token hints from engine metadata for shared-prefix scans.
pub fn extra_tokens(features: &EngineFeatures) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for token in &features.tokens {
        let normalized = super::scan::normalize_token(token);
        if normalized.len() >= 3 && seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreal_token_does_not_verify_the_bare_saved_root() {
        let features = EngineFeatures { tokens: vec!["SB".into()], ..Default::default() };
        assert!(features.verifies_location("prefix", "drive_c/users/steamuser/AppData/Local/SB"));
        assert!(!features.verifies_location("prefix", "drive_c/users/steamuser/AppData/Local/SB/Saved"));
        assert!(features.verifies_location("prefix", "drive_c/users/steamuser/AppData/Local/SB/Saved/SaveGames"));

        let exact = EngineFeatures {
            exact_dirs: vec![("prefix".into(), "drive_c/users/steamuser/AppData/Local/SB/Saved/SaveGames".into())],
            ..Default::default()
        };
        assert!(!exact.verifies_location("prefix", "drive_c/users/steamuser/AppData/Local/SB/Saved"));
        assert!(exact.verifies_location("prefix", "drive_c/users/steamuser/AppData/Local/SB/Saved/SaveGames"));
        assert!(exact.verifies_location("prefix", "drive_c/users/steamuser/AppData/Local/SB/Saved/SaveGames/Backup"));
    }

    #[test]
    fn detects_unity_from_app_info_and_finds_local_low() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        let data = install.join("Game_Data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("app.info"), "Team Cherry\nHollow Knight\n").unwrap();
        let prefix = dir.path().join("prefix");
        let low = prefix.join("drive_c/users/steamuser/AppData/LocalLow/Team Cherry/Hollow Knight");
        fs::create_dir_all(&low).unwrap();
        fs::write(low.join("user1.dat"), b"save").unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: true,
            windows_game: true,
        };
        let game = SavesGame { app_name: "HollowKnight".into(), title: "Hollow Knight".into(), runner: "steam".into(), steam_app_id: None };
        let features = detect(&game, &roots);
        assert!(features.has(EngineKind::Unity));
        assert!(features.verifies_location("prefix", "drive_c/users/steamuser/AppData/LocalLow/Team Cherry/Hollow Knight/user1.dat"));
        let mut out = Found::new();
        scan_feature_dirs(&features, &roots, &mut out);
        assert!(out.contains_key(&("prefix".into(), "drive_c/users/steamuser/AppData/LocalLow/Team Cherry/Hollow Knight/user1.dat".into())));
    }

    #[test]
    fn detects_godot_project_name_and_user_dir() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(&install).unwrap();
        fs::write(install.join("project.godot"), "config_version=5\n\n[application]\nconfig/name=\"My Godot Game\"\n").unwrap();
        let prefix = dir.path().join("prefix");
        let save = prefix.join("drive_c/users/steamuser/AppData/Roaming/Godot/app_userdata/My Godot Game");
        fs::create_dir_all(&save).unwrap();
        fs::write(save.join("slot.dat"), b"x").unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: true,
        };
        let game = SavesGame { app_name: "godotgame".into(), title: "Other Title".into(), runner: "sideload".into(), steam_app_id: None };
        let features = detect(&game, &roots);
        assert!(features.has(EngineKind::Godot));
        let mut out = Found::new();
        scan_feature_dirs(&features, &roots, &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn detects_renpy_save_directory() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(install.join("game")).unwrap();
        fs::write(install.join("game/options.rpy"), "define config.save_directory = \"MyGame-123\"\n").unwrap();
        let prefix = dir.path().join("prefix");
        let save = prefix.join("drive_c/users/steamuser/AppData/Roaming/RenPy/MyGame-123");
        fs::create_dir_all(&save).unwrap();
        fs::write(save.join("1-1-LT1.save"), b"x").unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: true,
        };
        let game = SavesGame { app_name: "renpygame".into(), title: "Renpy Game".into(), runner: "sideload".into(), steam_app_id: None };
        let features = detect(&game, &roots);
        assert!(features.has(EngineKind::RenPy));
        assert!(features.exact_dirs.iter().any(|(_, rel)| rel.ends_with("RenPy/MyGame-123")));
    }

    #[test]
    fn unreal_in_a_shared_prefix_only_takes_this_games_project() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("FIST");
        fs::create_dir_all(install.join("Engine/Binaries")).unwrap();
        fs::create_dir_all(install.join("ZingangGame/Content")).unwrap();
        let prefix = dir.path().join("prefix");
        let user = prefix.join("drive_c/users/steamuser/AppData/Local");
        fs::create_dir_all(user.join("ZingangGame/Saved/SaveGames")).unwrap();
        fs::write(user.join("ZingangGame/Saved/SaveGames/own.sav"), b"own").unwrap();
        fs::create_dir_all(user.join("SB/Saved/SaveGames")).unwrap();
        fs::write(user.join("SB/Saved/SaveGames/other.sav"), b"other").unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: true,
        };
        let game = SavesGame { app_name: "bf4808".into(), title: "F.I.S.T.".into(), runner: "legendary".into(), steam_app_id: None };
        let features = detect(&game, &roots);
        let mut out = Found::new();
        scan_feature_dirs(&features, &roots, &mut out);
        let rels: Vec<&str> = out.keys().map(|(_, rel)| rel.as_str()).collect();
        assert!(rels.iter().any(|r| r.ends_with("ZingangGame/Saved/SaveGames/own.sav")));
        assert!(!rels.iter().any(|r| r.contains("/SB/")));
    }

    #[test]
    fn unreal_in_a_dedicated_prefix_keeps_the_saved_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("MyGame");
        fs::create_dir_all(install.join("Engine/Binaries")).unwrap();
        let prefix = dir.path().join("prefix");
        let user = prefix.join("drive_c/users/steamuser/AppData/Local");
        fs::create_dir_all(user.join("ZingangGame/Saved/SaveGames")).unwrap();
        fs::write(user.join("ZingangGame/Saved/SaveGames/own.sav"), b"own").unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: true,
            windows_game: true,
        };
        let game = SavesGame { app_name: "g".into(), title: "My Game".into(), runner: "steam".into(), steam_app_id: None };
        let features = detect(&game, &roots);
        let mut out = Found::new();
        scan_feature_dirs(&features, &roots, &mut out);
        assert!(out.keys().any(|(_, rel)| rel.ends_with("ZingangGame/Saved/SaveGames/own.sav")));
    }
}
