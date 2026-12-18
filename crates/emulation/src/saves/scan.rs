//! Finding a game's save files: the configured `gamePaths` first, then
//! conservative default locations (a dedicated prefix's user folders,
//! Steam `userdata/<account>/<appid>`, save-named folders next to the game;
//! in a shared prefix only folders matching the game's title/app name).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::models::{SavesPath, SavesSettings};

use super::backup::SavesGame;
use super::roots::{self, GameRoots};
use super::yaml;
use super::SavesEnv;

/// One save file found for a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    /// `prefix`, `install`, `userdata`, `home` or `absolute`.
    pub root: String,
    /// Path inside the root (forward slashes); the full path for `absolute`.
    pub rel: String,
    pub path: PathBuf,
}

const PREFIX_USER_DIRS: &[&str] = &["AppData/Roaming", "AppData/LocalLow", "AppData/Local", "Documents", "Saved Games"];
const NOISE_DIRS: &[&str] =
    &["temp", "tmp", "cache", "caches", "gpucache", "code cache", "crashdumps", "crashpad", "shadercache", "logs", "log"];
const SAVE_DIR_NAMES: &[&str] =
    &["save", "saves", "savedata", "save_data", "saved", "savegames", "save_games", "userdata", "win64_save", "profile", "profiles"];

type Found = BTreeMap<(String, String), PathBuf>;

fn is_noise(name: &str) -> bool {
    NOISE_DIRS.contains(&name.to_ascii_lowercase().as_str())
}

fn normalize_token(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).flat_map(|c| c.to_ascii_lowercase()).collect()
}

fn game_tokens(game: &SavesGame) -> Vec<String> {
    let mut out = Vec::new();
    for raw in [game.title.as_str(), game.app_name.as_str()] {
        let t = normalize_token(raw);
        if t.len() >= 3 && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

fn name_matches(name: &str, tokens: &[String]) -> bool {
    let n = normalize_token(name);
    if n.len() < 3 {
        return false;
    }
    tokens.iter().any(|t| n == *t || n.contains(t.as_str()) || (n.len() >= 4 && t.contains(n.as_str())))
}

fn walk_dir(root: &str, dir: &Path, rel: &str, out: &mut Found) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        let child_rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if ft.is_dir() {
            if is_noise(&name) {
                continue;
            }
            walk_dir(root, &e.path(), &child_rel, out);
        } else if ft.is_file() {
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "desktop.ini" | "thumbs.db" | ".ds_store") {
                continue;
            }
            out.insert((root.to_string(), child_rel), e.path());
        }
    }
}

fn walk_matching(root: &str, dir: &Path, rel_prefix: &str, tokens: &[String], depth: usize, out: &mut Found) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }
        let child_rel = format!("{rel_prefix}/{name}");
        if ft.is_dir() {
            if is_noise(&name) {
                continue;
            }
            if name_matches(&name, tokens) {
                walk_dir(root, &e.path(), &child_rel, out);
            } else {
                walk_matching(root, &e.path(), &child_rel, tokens, depth + 1, out);
            }
        } else if ft.is_file() && name_matches(&name, tokens) {
            out.insert((root.to_string(), child_rel), e.path());
        }
    }
}

fn scan_install(root: &str, base: &Path, rel: &str, depth: usize, out: &mut Found) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(base) else { return };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if !ft.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        let child_rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if SAVE_DIR_NAMES.contains(&lower.as_str()) {
            walk_dir(root, &e.path(), &child_rel, out);
        } else if !is_noise(&name) {
            scan_install(root, &e.path(), &child_rel, depth + 1, out);
        }
    }
}

fn normalize_rel(raw: &str) -> Option<String> {
    let s = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for part in s.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return None;
        }
        parts.push(part);
    }
    Some(parts.join("/"))
}

fn scan_configured(entry: &SavesPath, roots: &GameRoots, out: &mut Found) {
    let root = entry.root.trim().to_ascii_lowercase();
    if root == "absolute" {
        let raw = entry.path.trim();
        let expanded = yaml::expand_home(raw, &roots.home);
        if expanded.is_empty() {
            return;
        }
        let full = PathBuf::from(expanded);
        let abs_rel = |p: &Path| p.to_string_lossy().replace('\\', "/");
        if full.is_file() {
            out.insert(("absolute".into(), abs_rel(&full)), full);
        } else if full.is_dir() {
            let mut inner = BTreeMap::new();
            walk_dir("absolute", &full, "", &mut inner);
            let base = abs_rel(&full).trim_end_matches('/').to_string();
            for ((_, rel), path) in inner {
                out.insert(("absolute".into(), format!("{base}/{rel}")), path);
            }
        }
        return;
    }
    let Some(base) = roots::root_base(&root, roots) else { return };
    let Some(sub) = normalize_rel(&entry.path) else { return };
    let base_path = Path::new(base);
    if sub.is_empty() {
        walk_dir(&root, base_path, "", out);
        return;
    }
    let full = base_path.join(&sub);
    if full.is_file() {
        out.insert((root, sub), full);
    } else if full.is_dir() {
        walk_dir(&root, &full, &sub, out);
    }
}

fn finish(map: Found) -> Vec<ScannedFile> {
    map.into_iter().map(|((root, rel), path)| ScannedFile { root, rel, path }).collect()
}

/// The save files of `game`: its configured locations when it has any,
/// otherwise the default rules.
pub fn scan_game(_env: &SavesEnv, game: &SavesGame, roots: &GameRoots, cfg: &SavesSettings) -> Vec<ScannedFile> {
    let mut out = BTreeMap::new();
    if let Some(configured) = cfg.game_paths_for(&game.runner, &game.app_name) {
        for entry in &configured.paths {
            scan_configured(entry, roots, &mut out);
        }
        return finish(out);
    }
    let tokens = game_tokens(game);
    if let Some(prefix) = roots.prefix.as_deref() {
        let pbase = Path::new(prefix);
        if let Some(user) = roots::wine_user(pbase, None) {
            let user_dir = pbase.join("drive_c").join("users").join(&user);
            let user_rel = format!("drive_c/users/{user}");
            for cand in PREFIX_USER_DIRS {
                let dir = user_dir.join(cand);
                let rel = format!("{user_rel}/{cand}");
                if !dir.is_dir() {
                    continue;
                }
                if roots.dedicated_prefix {
                    walk_dir("prefix", &dir, &rel, &mut out);
                } else if !tokens.is_empty() {
                    walk_matching("prefix", &dir, &rel, &tokens, 0, &mut out);
                }
            }
        }
    }
    if let Some(install) = roots.install.as_deref() {
        scan_install("install", Path::new(install), "", 0, &mut out);
    }
    if let (Some(userdata), Some(id)) = (roots.userdata.as_deref(), game.steam_app_id.as_deref()) {
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(entries) = fs::read_dir(userdata) {
                let mut accounts: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
                accounts.sort_by_key(|e| e.file_name());
                for account in accounts {
                    if !account.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        continue;
                    }
                    let game_dir = account.path().join(id);
                    if game_dir.is_dir() {
                        let rel = format!("{}/{}", account.file_name().to_string_lossy(), id);
                        walk_dir("userdata", &game_dir, &rel, &mut out);
                    }
                }
            }
        }
    }
    finish(out)
}
