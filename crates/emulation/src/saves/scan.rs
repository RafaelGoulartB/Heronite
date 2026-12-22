//! Finding a game's save files: the configured `gamePaths` first, then
//! conservative default locations (a dedicated prefix's user folders,
//! Steam `userdata/<account>/<appid>`, save-named folders next to the game;
//! in a shared prefix only folders matching the game's title/app name,
//! Electron userData named by the install's package.json, and files that
//! share a Local Storage key).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use heronite_data::models::{SavesPath, SavesSettings};

use super::backup::SavesGame;
use super::roots::{self, GameRoots};
use super::yaml;
use super::SavesEnv;

/// Bounds on a save scan: a shared prefix or a huge install tree must not
/// stall a scan or produce unbounded work.
const MAX_WALK_DEPTH: usize = 12;
const MAX_ENTRIES_PER_DIR: usize = 4096;
const MAX_FOUND_FILES: usize = 20_000;

/// What proved a save file/location belongs to the game; earlier variants
/// win when the same root+rel is found twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SaveSource {
    /// The game's configured `gamePaths` (user instruction).
    UserConfig,
    /// A store/game-settings exact location (Epic, GOG, Steam remotecache).
    StoreExact,
    /// An engine fingerprint (Unity `app.info`, Godot project, ...).
    EngineFeature,
    /// A location learned from session snapshot diffs.
    Learned,
    /// A Wine `Shell Folders` redirected folder.
    WineShell,
    /// Conservative title/heuristic scan.
    Heuristic,
}

impl SaveSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserConfig => "user-config",
            Self::StoreExact => "store-exact",
            Self::EngineFeature => "engine-feature",
            Self::Learned => "learned",
            Self::WineShell => "wine-shell",
            Self::Heuristic => "heuristic",
        }
    }
}

/// One save file found for a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    /// `prefix`, `install`, `userdata`, `home` or `absolute`.
    pub root: String,
    /// Path inside the root (forward slashes); the full path for `absolute`.
    pub rel: String,
    pub path: PathBuf,
    /// What proved this file is a save.
    pub source: SaveSource,
}

pub(crate) const PREFIX_USER_DIRS: &[&str] = &["AppData/Roaming", "AppData/LocalLow", "AppData/Local", "Documents", "Saved Games"];
const NOISE_DIRS: &[&str] = &[
    "temp",
    "tmp",
    "cache",
    "caches",
    "gpucache",
    "code cache",
    "crashdumps",
    "crashpad",
    "crashes",
    "shadercache",
    "dxvk",
    "easyanticheat",
    "logs",
    "log",
    // Electron/Chromium caches that never hold saves.
    "dawncache",
    "dawngraphitecache",
    "dawnwebgpucache",
    "graphitedawncache",
    "shared_proto_db",
    // Chromium's spellcheck dictionary (hundreds of KB per language).
    "dictionaries",
    // Electron/Chromium caches and crash databases that hold no saves.
    "webcache",
    "service worker",
    "blob_storage",
    "crash reports",
    "crashreports",
    "node_modules",
    "component_crx_cache",
    "extensions_crx_cache",
    // Game content folders, never the player's own save data.
    "mods",
    "workshop",
    "screenshots",
];
pub(crate) const SAVE_DIR_NAMES: &[&str] =
    &["save", "saves", "savedata", "save_data", "saved", "savegames", "save_games", "userdata", "win64_save", "profile", "profiles"];

/// Found files keyed by `(root, rel)`, each with the evidence that found it.
pub(crate) type Found = BTreeMap<(String, String), (PathBuf, SaveSource)>;

/// Inserts a found file; a stronger evidence source replaces a weaker one
/// for the same root+rel. The total number of found files is capped so a
/// pathological tree cannot grow the result without bound.
pub(crate) fn insert_found(out: &mut Found, root: &str, rel: &str, path: PathBuf, source: SaveSource) {
    let key = (root.to_string(), rel.to_string());
    if !out.contains_key(&key) && out.len() >= MAX_FOUND_FILES {
        return;
    }
    match out.get(&key) {
        Some((_, existing)) if *existing <= source => {}
        _ => {
            out.insert(key, (path, source));
        }
    }
}

/// Sorted entries of a directory, capped at `MAX_ENTRIES_PER_DIR`.
fn sorted_entries(dir: &Path) -> Vec<fs::DirEntry> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    entries.truncate(MAX_ENTRIES_PER_DIR);
    entries
}

/// Folders that never hold saves: caches, Chromium internals, and a
/// player's own backup copy (`<save>.bak-<stamp>`, `*_old`, ...) next to the
/// saves.
pub(crate) fn is_noise(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    NOISE_DIRS.contains(&lower.as_str()) || is_cache_dir_name(&lower) || is_backup_copy(&lower)
}

/// Vendor cache folders often carry the game's or engine's prefix
/// (`GameShaderCache`, `WeGameCache`). The exact names in `NOISE_DIRS` miss
/// those; any `*cache` folder is a cache, as in Hoard's `junkdirs.rs`.
fn is_cache_dir_name(name: &str) -> bool {
    name.len() > "cache".len() && name.ends_with("cache")
}

/// Backups of the saves (a player's copy, a game's `.old`) must not be
/// backed up again. `backup` itself stays allowed: a folder named just
/// `backup` can hold live saves.
fn is_backup_copy(name: &str) -> bool {
    if name.match_indices(".bak-").any(|(i, _)| i > 0 && i + ".bak-".len() < name.len()) {
        return true;
    }
    const SUFFIXES: &[&str] = &[".bak", "-bak", "_bak", ".backup", "-backup", "_backup", ".old", "-old", "_old"];
    SUFFIXES.iter().any(|suffix| name.len() > suffix.len() && name.ends_with(suffix))
}

/// Engine settings and screenshots kept under an Unreal-style `Saved` tree:
/// `Saved/Config`, `Saved/Screenshots`. They are never saves.
pub(crate) fn is_saved_engine_noise(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    let comps: Vec<&str> = lower.split('/').filter(|c| !c.is_empty()).collect();
    comps.windows(2).any(|w| w[0] == "saved" && matches!(w[1], "config" | "screenshots"))
}

/// Windows/Wine system folders (`AppData/.../Microsoft/Windows/INetCookies`,
/// `INetCache`, `History`). The prefix walk sees them, but no game saves there.
pub(crate) fn is_windows_system_noise(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    let comps: Vec<&str> = lower.split('/').filter(|c| !c.is_empty()).collect();
    comps.windows(2).any(|w| w[0] == "microsoft" && w[1] == "windows")
}

/// Files that never hold saves: logs, crash dumps, anti-cheat binaries,
/// Steam emulators' playtime counters and games' settings files.
pub(crate) fn is_noise_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "playtime.txt" || matches!(lower.rsplit_once('.').map(|(_, ext)| ext), Some("log" | "dmp" | "eac")) || is_settings_file(&lower)
}

/// Options/settings files kept next to saves (`dc_options.json`,
/// `settings.json`, `config.ini`). Only config-style extensions are matched,
/// so a save whose name happens to mention one of those words
/// (`game_config.sav`) is still backed up.
fn is_settings_file(lower: &str) -> bool {
    let Some((stem, ext)) = lower.rsplit_once('.') else { return false };
    if !matches!(ext, "json" | "ini" | "cfg" | "conf" | "toml" | "yaml" | "yml" | "xml") {
        return false;
    }
    stem.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).any(|w| {
        matches!(
            w,
            "option"
                | "options"
                | "setting"
                | "settings"
                | "config"
                | "configs"
                | "configuration"
                | "preference"
                | "preferences"
                | "prefs"
                | "keybind"
                | "keybinds"
                | "keybinding"
                | "keybindings"
        )
    })
}

/// Whether an entry of an older manifest is skipped by the current noise rules.
pub(crate) fn is_ignored_manifest_rel(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    lower.split('/').any(is_noise)
        || is_content_noise(rel)
        || is_saved_engine_noise(rel)
        || is_windows_system_noise(rel)
        || is_noise_file(name)
}

/// Whether a stored learned location is noise under the current rules
/// (for example the old `AppData/Local/dxvk` entries recorded before `dxvk`
/// became a noise folder).
pub(crate) fn learned_path_is_noise(path: &str) -> bool {
    is_ignored_manifest_rel(path)
}

/// The Sims 4 keeps older copies of each save as `Slot_xxx.save.verN`; skip
/// those when the current `.save` exists in the same folder.
fn is_old_save_version(lower: &str, names: &BTreeSet<String>) -> bool {
    let Some((stem, version)) = lower.rsplit_once(".save.ver") else { return false };
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    names.contains(&format!("{stem}.save"))
}

/// A game's own content folder (not equipment for saves).
fn is_content_noise(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    lower == "the sims 4/content" || lower.ends_with("/the sims 4/content")
}

/// The lowercased alphanumeric words of `s`, with a Roman numeral word turned
/// into its decimal value: `Final Fantasy VII` and `Final Fantasy 7` give the
/// same token.
pub(crate) fn normalize_token(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).fold(String::new(), |mut out, word| {
        out.push_str(&roman_to_decimal(word).map_or_else(|| word.to_lowercase(), |n| n.to_string()));
        out
    })
}

/// A canonical Roman numeral word (`II`..`XII`, `MCMXC`...) as its value.
/// Single letters are left alone: `I`, `V` and `X` are common words.
fn roman_to_decimal(word: &str) -> Option<u32> {
    let letters = word.chars().count();
    if !(2..=12).contains(&letters) {
        return None;
    }
    let mut value = 0u32;
    let mut previous = 0u32;
    for ch in word.chars().rev() {
        let digit = match ch.to_ascii_uppercase() {
            'I' => 1,
            'V' => 5,
            'X' => 10,
            'L' => 50,
            'C' => 100,
            'D' => 500,
            'M' => 1000,
            _ => return None,
        };
        if digit < previous {
            value = value.checked_sub(digit)?;
        } else {
            value = value.checked_add(digit)?;
            previous = digit;
        }
    }
    (to_roman(value) == word.to_ascii_uppercase()).then_some(value)
}

fn to_roman(mut value: u32) -> String {
    const STEPS: &[(u32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for &(amount, letters) in STEPS {
        while value >= amount {
            out.push_str(letters);
            value -= amount;
        }
    }
    out
}

pub(crate) fn game_tokens(game: &SavesGame) -> Vec<String> {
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

/// Names stored in Electron's `Local Storage` LevelDB. A game that also
/// writes a save file next to its install often uses the same name (for
/// example `villagedb_383510262` and `villagedb_383510262.qt`).
fn electron_save_keys(user_data: &Path) -> BTreeSet<String> {
    let dir = user_data.join("Local Storage").join("leveldb");
    let Ok(entries) = fs::read_dir(dir) else { return BTreeSet::new() };
    let mut entries: Vec<fs::DirEntry> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    let mut keys = BTreeSet::new();
    let mut budget = 32 * 1024 * 1024usize;
    for e in entries {
        if budget == 0 {
            break;
        }
        if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let Ok(file) = fs::File::open(e.path()) else { continue };
        let mut bytes = Vec::new();
        if file.take(budget as u64).read_to_end(&mut bytes).is_err() {
            continue;
        }
        budget = budget.saturating_sub(bytes.len());
        keys.extend(ascii_names(&bytes));
    }
    keys
}

/// Lowercased ASCII names (letters, digits, `_`, `-`, `.`) in a binary file.
fn ascii_names(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (index, &byte) in bytes.iter().enumerate() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.') {
            continue;
        }
        push_ascii_name(&bytes[start..index], &mut out);
        start = index + 1;
    }
    push_ascii_name(&bytes[start..], &mut out);
    out
}

fn push_ascii_name(bytes: &[u8], out: &mut Vec<String>) {
    if !(6..=128).contains(&bytes.len()) || !bytes.iter().any(|b| b.is_ascii_alphabetic()) {
        return;
    }
    let Ok(name) = std::str::from_utf8(bytes) else { return };
    let mut suffix = name.to_ascii_lowercase();
    // LevelDB stores the key next to its block metadata, so the run can start
    // with an internal byte that happens to be ASCII (`jvillagedb_...`). The
    // useful key is a suffix; keep every suffix that can name a file.
    while suffix.len() >= 6 {
        if suffix.len() <= 64 {
            out.push(suffix.clone());
        }
        suffix.remove(0);
    }
}

/// Files under the install folder whose stem is also a Local Storage key:
/// an Electron game that mirrors a file save into `localStorage` uses one
/// name for both (`villagedb_383510262.qt` and the `villagedb_383510262`
/// key), so the key proves the file is a save rather than game data.
fn scan_install_keys(root: &str, base: &Path, rel: &str, depth: usize, keys: &BTreeSet<String>, out: &mut Found, source: SaveSource) {
    if depth > 4 || out.len() >= MAX_FOUND_FILES {
        return;
    }
    for e in sorted_entries(base) {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let child_rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if ft.is_dir() {
            if !is_noise(&name) {
                scan_install_keys(root, &e.path(), &child_rel, depth + 1, keys, out, source);
            }
        } else if ft.is_file() {
            let Some(stem) = Path::new(&name).file_stem().and_then(|s| s.to_str()) else { continue };
            let stem = stem.to_ascii_lowercase();
            // Short keys (`storage`, cache names) are too generic to identify a file.
            if stem.len() < 8 {
                continue;
            }
            let named = keys.contains(&stem)
                || keys.iter().any(|key| key.strip_prefix(&stem).is_some_and(|rest| rest.starts_with('_') || rest.starts_with('-')));
            if named {
                insert_found(out, root, &child_rel, e.path(), source);
            }
        }
    }
}

pub(crate) fn walk_dir(root: &str, dir: &Path, rel: &str, out: &mut Found, source: SaveSource) {
    walk_dir_at(root, dir, rel, 0, out, source);
}

fn walk_dir_at(root: &str, dir: &Path, rel: &str, depth: usize, out: &mut Found, source: SaveSource) {
    if depth > MAX_WALK_DEPTH || out.len() >= MAX_FOUND_FILES {
        return;
    }
    let entries = sorted_entries(dir);
    let names: BTreeSet<String> = entries.iter().map(|e| e.file_name().to_string_lossy().to_ascii_lowercase()).collect();
    for e in entries {
        if out.len() >= MAX_FOUND_FILES {
            return;
        }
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
            if is_noise(&name) || is_content_noise(&child_rel) || is_saved_engine_noise(&child_rel) || is_windows_system_noise(&child_rel) {
                continue;
            }
            walk_dir_at(root, &e.path(), &child_rel, depth + 1, out, source);
        } else if ft.is_file() {
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "desktop.ini" | "thumbs.db" | ".ds_store")
                || is_noise_file(&lower)
                || is_windows_system_noise(&child_rel)
                || is_old_save_version(&lower, &names)
            {
                continue;
            }
            insert_found(out, root, &child_rel, e.path(), source);
        }
    }
}

pub(crate) fn walk_matching(
    root: &str,
    dir: &Path,
    rel_prefix: &str,
    tokens: &[String],
    depth: usize,
    out: &mut Found,
    source: SaveSource,
) {
    if depth > 5 || out.len() >= MAX_FOUND_FILES {
        return;
    }
    for e in sorted_entries(dir) {
        if out.len() >= MAX_FOUND_FILES {
            return;
        }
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
            if is_noise(&name) || is_content_noise(&child_rel) || is_saved_engine_noise(&child_rel) || is_windows_system_noise(&child_rel) {
                continue;
            }
            if name_matches(&name, tokens) {
                walk_dir(root, &e.path(), &child_rel, out, source);
            } else {
                walk_matching(root, &e.path(), &child_rel, tokens, depth + 1, out, source);
            }
        } else if ft.is_file() && !is_noise_file(&name) && !is_windows_system_noise(&child_rel) && name_matches(&name, tokens) {
            insert_found(out, root, &child_rel, e.path(), source);
        }
    }
}

fn scan_install(root: &str, base: &Path, rel: &str, depth: usize, out: &mut Found, source: SaveSource) {
    if depth > 4 || out.len() >= MAX_FOUND_FILES {
        return;
    }
    for e in sorted_entries(base) {
        if out.len() >= MAX_FOUND_FILES {
            return;
        }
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
            walk_dir(root, &e.path(), &child_rel, out, source);
        } else if !is_noise(&name) {
            scan_install(root, &e.path(), &child_rel, depth + 1, out, source);
        }
    }
}

pub(crate) fn normalize_rel(raw: &str) -> Option<String> {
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

fn scan_configured(entry: &SavesPath, roots: &GameRoots, out: &mut Found, source: SaveSource) {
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
            insert_found(out, "absolute", &abs_rel(&full), full, source);
        } else if full.is_dir() {
            let mut inner = Found::new();
            walk_dir("absolute", &full, "", &mut inner, source);
            let base = abs_rel(&full).trim_end_matches('/').to_string();
            for ((_, rel), (path, src)) in inner {
                insert_found(out, "absolute", &format!("{base}/{rel}"), path, src);
            }
        }
        return;
    }
    let Some(base) = roots::root_base(&root, roots) else { return };
    let Some(sub) = normalize_rel(&entry.path) else { return };
    let base_path = Path::new(base);
    if sub.is_empty() {
        walk_dir(&root, base_path, "", out, source);
        return;
    }
    let full = base_path.join(&sub);
    if full.is_file() {
        insert_found(out, &root, &sub, full, source);
    } else if full.is_dir() {
        walk_dir(&root, &full, &sub, out, source);
    }
}

fn finish(map: Found) -> Vec<ScannedFile> {
    map.into_iter().map(|((root, rel), (path, source))| ScannedFile { root, rel, path, source }).collect()
}

/// The save files of `game`: its configured locations when it has any,
/// otherwise exact store/engine sources, learned locations, then the
/// conservative default rules.
pub fn scan_game(env: &SavesEnv, game: &SavesGame, roots: &GameRoots, cfg: &SavesSettings) -> Vec<ScannedFile> {
    let mut out = Found::new();
    if let Some(configured) = cfg.game_paths_for(&game.runner, &game.app_name) {
        for entry in &configured.paths {
            scan_configured(entry, roots, &mut out, SaveSource::UserConfig);
        }
        return finish(out);
    }

    let features = super::features::detect(game, roots);
    super::precise::scan_precise(env, game, roots, &mut out);
    super::features::scan_feature_dirs(&features, roots, &mut out);

    // Learned locations are adopted once two sessions changed files there or
    // an engine fingerprint verified them.
    for learned in cfg.learned_for(&game.runner, &game.app_name) {
        if learned_path_is_noise(&learned.path) {
            continue;
        }
        let verified = learned.verified || features.verifies_location(&learned.root, &learned.path);
        if !SavesSettings::learned_active(learned) && !verified {
            continue;
        }
        let mut tmp = Found::new();
        super::precise::scan_location(&mut tmp, roots, &learned.root, &learned.path, SaveSource::Learned);
        let source = if verified { SaveSource::EngineFeature } else { SaveSource::Learned };
        for ((root, rel), (path, _)) in tmp {
            insert_found(&mut out, &root, &rel, path, source);
        }
    }

    let mut tokens = game_tokens(game);
    for token in super::features::extra_tokens(&features) {
        if !tokens.contains(&token) {
            tokens.push(token);
        }
    }
    let electron_names = features.electron_names.clone();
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
                    walk_dir("prefix", &dir, &rel, &mut out, SaveSource::Heuristic);
                } else if !tokens.is_empty() {
                    walk_matching("prefix", &dir, &rel, &tokens, 0, &mut out, SaveSource::Heuristic);
                }
            }
            // Electron names its userData folder after package.json, not after
            // the game title, so a shared prefix's title matching cannot find
            // it. The package name is exact evidence; take that folder and the
            // install files that share a Local Storage key (a save mirror).
            if !electron_names.is_empty() {
                let mut keys = BTreeSet::new();
                for name in &electron_names {
                    let dir = user_dir.join("AppData").join("Roaming").join(name);
                    if !dir.is_dir() {
                        continue;
                    }
                    let rel = format!("{user_rel}/AppData/Roaming/{name}");
                    walk_dir("prefix", &dir, &rel, &mut out, SaveSource::EngineFeature);
                    keys.extend(electron_save_keys(&dir));
                }
                if !keys.is_empty() {
                    if let Some(install) = roots.install.as_deref() {
                        scan_install_keys("install", Path::new(install), "", 0, &keys, &mut out, SaveSource::EngineFeature);
                    }
                }
            }
        }
        // `Public` and `ProgramData` are shared folders, not user profiles:
        // only a prefix dedicated to this game proves they belong to it.
        // Shared prefixes reach them through session learning instead (the
        // writer is attributed to the running game).
        if roots.dedicated_prefix {
            for (rel, dir) in roots::prefix_shared_dirs(pbase) {
                walk_dir("prefix", &dir, rel, &mut out, SaveSource::Heuristic);
            }
        }
    }
    if let Some(install) = roots.install.as_deref() {
        scan_install("install", Path::new(install), "", 0, &mut out, SaveSource::Heuristic);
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
                        let mut tmp = Found::new();
                        walk_dir("userdata", &game_dir, &rel, &mut tmp, SaveSource::Heuristic);
                        for ((root, full_rel), (path, src)) in tmp {
                            let inner = full_rel.splitn(3, '/').nth(2).unwrap_or("");
                            if !super::precise::steam_userdata_noise(inner) {
                                insert_found(&mut out, &root, &full_rel, path, src);
                            }
                        }
                    }
                }
            }
        }
    }
    finish(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roman_numerals_match_their_digits() {
        assert_eq!(roman_to_decimal("VII"), Some(7));
        assert_eq!(roman_to_decimal("IV"), Some(4));
        assert_eq!(roman_to_decimal("ii"), Some(2));
        assert_eq!(roman_to_decimal("I"), None);
        assert_eq!(roman_to_decimal("IIII"), None);
        assert_eq!(roman_to_decimal("DIVX"), None);
        assert_eq!(normalize_token("Crisis Core - Final Fantasy 7 Reunion"), normalize_token("CRISIS CORE FINAL FANTASY VII REUNION"));
        assert_ne!(normalize_token("Final Fantasy 8"), normalize_token("Final Fantasy VII"));
    }

    #[test]
    fn backup_copies_are_not_saves() {
        assert!(is_noise("76561197960270388.bak-20261128002550"));
        assert!(is_noise("SAVE.BAK-1"));
        assert!(!is_noise("backup"));
        assert!(!is_noise(".bak-1"));
        assert!(!is_noise("x.bak-"));
        assert!(is_noise("Crashes"));
        assert!(is_noise("EasyAntiCheat"));
        assert!(is_noise("dxvk"));
        assert!(is_noise("GameShaderCache"), "cache-suffixed folders are noise");
        assert!(is_noise("slot.sav.bak"));
        assert!(is_noise("slot.old"));
        assert!(is_noise("Mods"));
        assert!(is_noise("Screenshots"));
        assert!(is_noise("workshop"));
        assert!(!is_noise("showcase"), "only names ending in cache are caches");
        assert!(is_noise_file("Player.log"));
        assert!(is_noise_file("UE4Minidump.dmp"));
        assert!(is_noise_file("easyanticheat_linux_x64.eac"));
        assert!(is_noise_file("playtime.txt"));
        assert!(!is_noise_file("Slot_00000002.save"));
        assert!(is_noise_file("dc_options.json"));
        assert!(is_noise_file("settings.json"));
        assert!(is_noise_file("config.ini"));
        assert!(!is_noise_file("user_0.dat"));
        assert!(!is_noise_file("save.json"));
        assert!(!is_noise_file("game_config.sav"), "only config-style extensions are settings");
        assert!(is_saved_engine_noise("drive_c/users/steamuser/AppData/Local/SB/Saved/Config/WindowsNoEditor/Engine.ini"));
        assert!(is_saved_engine_noise("Engine/Saved/Screenshots/shot.png"));
        assert!(!is_saved_engine_noise("drive_c/users/steamuser/AppData/Local/SB/Saved/SaveGames/a.sav"));
        assert!(is_windows_system_noise("drive_c/users/steamuser/AppData/Local/Microsoft/Windows/INetCookies/index.dat"));
        assert!(!is_windows_system_noise("drive_c/users/steamuser/AppData/Roaming/DeadCell/save.json"));
        assert!(is_ignored_manifest_rel("drive_c/users/steamuser/AppData/Local/SB/Saved/Crashes/cc/CrashContext.runtime-xml"));
        assert!(!is_ignored_manifest_rel("drive_c/users/steamuser/AppData/Local/SB/Saved/SaveGames/a.sav"));
        assert!(learned_path_is_noise("drive_c/users/steamuser/AppData/Local/dxvk"));
        assert!(!learned_path_is_noise("drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save"));
    }

    #[test]
    fn noise_files_content_and_old_save_versions_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("Documents");
        let game = docs.join("Electronic Arts/The Sims 4");
        fs::create_dir_all(game.join("saves")).unwrap();
        fs::create_dir_all(game.join("content/1.content.beta.pc.31.0.2")).unwrap();
        fs::write(game.join("content/1.content.beta.pc.31.0.2/a.package"), b"pack").unwrap();
        fs::write(game.join("saves/Slot_00000002.save"), b"save").unwrap();
        fs::write(game.join("saves/Slot_00000002.save.ver0"), b"old").unwrap();
        fs::write(game.join("saves/Slot_orphan.save.ver1"), b"no base").unwrap();
        fs::write(game.join("saves/Player.log"), b"log").unwrap();
        fs::write(game.join("saves/UE4Minidump.dmp"), b"dump").unwrap();
        let mut out = BTreeMap::new();
        walk_dir("prefix", &docs, "drive_c/users/steamuser/Documents", &mut out, SaveSource::Heuristic);
        let rels: Vec<&str> = out.keys().map(|(_, rel)| rel.as_str()).collect();
        assert!(rels.iter().any(|r| r.ends_with("/saves/Slot_00000002.save")));
        assert!(rels.iter().any(|r| r.ends_with("/saves/Slot_orphan.save.ver1")));
        assert!(!rels.iter().any(|r| r.contains("/content/")));
        assert!(!rels.iter().any(|r| r.ends_with("Slot_00000002.save.ver0")));
        assert!(!rels.iter().any(|r| r.ends_with("Player.log")));
        assert!(!rels.iter().any(|r| r.ends_with("UE4Minidump.dmp")));
    }

    #[test]
    fn saved_config_screenshots_and_playtime_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("SB/Saved");
        fs::create_dir_all(saved.join("Config/WindowsNoEditor")).unwrap();
        fs::create_dir_all(saved.join("Screenshots")).unwrap();
        fs::create_dir_all(saved.join("SaveGames")).unwrap();
        fs::write(saved.join("Config/WindowsNoEditor/Engine.ini"), b"cfg").unwrap();
        fs::write(saved.join("Screenshots/shot.png"), b"png").unwrap();
        fs::write(saved.join("SaveGames/a.sav"), b"save").unwrap();
        let mut out = BTreeMap::new();
        walk_dir("prefix", &saved, "drive_c/users/steamuser/AppData/Local/SB/Saved", &mut out, SaveSource::Heuristic);
        let rels: Vec<&str> = out.keys().map(|(_, rel)| rel.as_str()).collect();
        assert_eq!(rels, vec!["drive_c/users/steamuser/AppData/Local/SB/Saved/SaveGames/a.sav"]);

        let gse = dir.path().join("GSE Saves/3489700");
        fs::create_dir_all(&gse).unwrap();
        fs::write(gse.join("playtime.txt"), b"0").unwrap();
        let mut out = BTreeMap::new();
        walk_dir("prefix", &gse, "drive_c/users/steamuser/AppData/Roaming/GSE Saves/3489700", &mut out, SaveSource::Heuristic);
        assert!(out.is_empty());
    }

    #[test]
    fn leveldb_keys_keep_the_suffix() {
        let mut out = Vec::new();
        push_ascii_name(b"jvillagedb_383510262", &mut out);
        assert!(out.iter().any(|key| key == "villagedb_383510262"));
    }

    #[test]
    fn install_files_need_a_matching_key() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        fs::write(data.join("villagedb_383510262.qt"), b"save").unwrap();
        fs::write(dir.path().join("storage.js"), b"code").unwrap();
        let keys: BTreeSet<String> = ["villagedb_383510262".to_string(), "storage".to_string()].into_iter().collect();
        let mut out = BTreeMap::new();
        scan_install_keys("install", dir.path(), "", 0, &keys, &mut out, SaveSource::Heuristic);
        let rels: Vec<&str> = out.keys().map(|(_, rel)| rel.as_str()).collect();
        assert_eq!(rels, vec!["data/villagedb_383510262.qt"]);
    }

    #[test]
    fn engine_verified_learned_location_is_scanned_after_one_session() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let install = dir.path().join("install");
        let user = prefix.join("drive_c/users/steamuser");
        let game_dir = user.join("AppData/Local/ZingangGame");
        fs::create_dir_all(game_dir.join("Saved/SaveGames")).unwrap();
        fs::write(game_dir.join("Saved/SaveGames/a.sav"), b"save").unwrap();
        fs::create_dir_all(game_dir.join("Other")).unwrap();
        fs::write(game_dir.join("Other/b.sav"), b"save").unwrap();
        fs::create_dir_all(install.join("Engine/Binaries")).unwrap();
        fs::create_dir_all(install.join("ZingangGame/Content")).unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: true,
        };
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        let paths = heronite_data::DataPaths::at(data.clone());
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "bf4808".into(), title: "F.I.S.T.".into(), runner: "legendary".into(), steam_app_id: None };
        let cfg: SavesSettings = serde_json::from_value(serde_json::json!({
            "learned": {
                "legendary:bf4808": [{
                    "root": "prefix",
                    "path": "drive_c/users/steamuser/AppData/Local/ZingangGame",
                    "sessions": 1
                }]
            }
        }))
        .unwrap();
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        let b = files
            .iter()
            .find(|f| f.rel == "drive_c/users/steamuser/AppData/Local/ZingangGame/Other/b.sav")
            .unwrap_or_else(|| panic!("learned location verified by the Unreal fingerprint should be scanned: {rels:?}"));
        assert_eq!(b.source, SaveSource::EngineFeature);
    }

    #[test]
    fn learned_unreal_saved_root_does_not_collect_config() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let install = dir.path().join("install");
        let user = prefix.join("drive_c/users/steamuser");
        let game_dir = user.join("AppData/Local/SB");
        fs::create_dir_all(game_dir.join("Saved/Config/WindowsNoEditor")).unwrap();
        fs::create_dir_all(game_dir.join("Saved/SaveGames")).unwrap();
        fs::write(game_dir.join("Saved/Config/WindowsNoEditor/Engine.ini"), b"cfg").unwrap();
        fs::write(game_dir.join("Saved/SaveGames/a.sav"), b"save").unwrap();
        fs::create_dir_all(install.join("Engine/Binaries")).unwrap();
        fs::create_dir_all(install.join("SB/Content")).unwrap();
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: true,
        };
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        let paths = heronite_data::DataPaths::at(data);
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "g".into(), title: "Stellar Blade".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg: SavesSettings = serde_json::from_value(serde_json::json!({
            "learned": {
                "sideload:g": [{
                    "root": "prefix",
                    "path": "drive_c/users/steamuser/AppData/Local/SB/Saved",
                    "sessions": 1,
                    "verified": true
                }]
            }
        }))
        .unwrap();
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.iter().any(|r| r.ends_with("SB/Saved/SaveGames/a.sav")), "{rels:?}");
        assert!(!rels.iter().any(|r| r.contains("/Config/")), "{rels:?}");
    }

    #[test]
    fn stale_parent_and_child_learned_entries_both_scan_until_the_next_learning_trims() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(install.join("GameData/slotdata")).unwrap();
        fs::write(install.join("GameData/slotdata/slot1.sav"), b"save").unwrap();
        fs::create_dir_all(install.join("GameData/other")).unwrap();
        fs::write(install.join("GameData/other/other.bin"), b"data").unwrap();
        let data = dir.path().join("data");
        let paths = heronite_data::DataPaths::at(data);
        fs::create_dir_all(paths.collection_settings().parent().unwrap()).unwrap();
        fs::write(
            paths.collection_settings(),
            serde_json::json!({
                "saves": {
                    "learned": {
                        "sideload:deadcell": [
                            { "root": "install", "path": "GameData", "sessions": 2 },
                            { "root": "install", "path": "GameData/slotdata", "sessions": 2 }
                        ]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let roots = GameRoots {
            prefix: None,
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: false,
            windows_game: false,
        };
        let probe = heronite_launch::SystemProbe;
        let env = SavesEnv::new(&paths, &probe);
        let game = SavesGame { app_name: "deadcell".into(), title: "Dead Cells".into(), runner: "sideload".into(), steam_app_id: None };

        // Saved settings written before the fix still hold both entries, and
        // scanning alone does not trim the parent.
        let cfg = heronite_data::settings::load(&paths).unwrap().saves;
        assert_eq!(cfg.learned_for("sideload", "deadcell").len(), 2);
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.contains(&"GameData/slotdata/slot1.sav"), "{rels:?}");
        assert!(rels.contains(&"GameData/other/other.bin"), "stale parent still scans its files: {rels:?}");

        // Learning the child again trims the stale parent.
        crate::settings_ext::record_learned_saves(
            &paths,
            "sideload",
            "deadcell",
            &[crate::settings_ext::LearnedObservation {
                root: "install".into(),
                path: "GameData/slotdata".into(),
                verified: false,
                at: Some("2026-12-21T05:45:15.880Z".into()),
            }],
        )
        .unwrap();
        let cfg = heronite_data::settings::load(&paths).unwrap().saves;
        let learned: Vec<&str> = cfg.learned_for("sideload", "deadcell").iter().map(|e| e.path.as_str()).collect();
        assert_eq!(learned, vec!["GameData/slotdata"]);
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.contains(&"GameData/slotdata/slot1.sav"), "{rels:?}");
        assert!(!rels.contains(&"GameData/other/other.bin"), "trimmed parent must not be scanned: {rels:?}");
    }

    #[test]
    fn settings_only_save_folder_and_wine_system_noise_are_not_saves() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        let prefix = dir.path().join("prefix");
        let save_dir = install.join("game/save");
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(save_dir.join("dc_options.json"), b"{}").unwrap();
        let inetcookies = prefix.join("drive_c/users/steamuser/AppData/Local/Microsoft/Windows/INetCookies");
        fs::create_dir_all(&inetcookies).unwrap();
        fs::write(inetcookies.join("index.dat"), b"cookies").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let env = SavesEnv::new(&paths, &heronite_launch::SystemProbe);
        let roots = GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: Some(install.to_string_lossy().into_owned()),
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix: true,
            windows_game: true,
        };
        let game = SavesGame { app_name: "deadcell".into(), title: "Dead Cell".into(), runner: "sideload".into(), steam_app_id: None };
        let cfg: SavesSettings = serde_json::from_value(serde_json::json!({
            "learned": {
                "sideload:deadcell": [{ "root": "install", "path": "game/save", "sessions": 2 }]
            }
        }))
        .unwrap();

        // Opening the game recreates only its options file: nothing to back up.
        assert!(scan_game(&env, &game, &roots, &cfg).is_empty());

        fs::write(save_dir.join("user_0.dat"), b"save").unwrap();
        let files = scan_game(&env, &game, &roots, &cfg);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, vec!["game/save/user_0.dat"]);
    }

    #[test]
    fn public_and_programdata_scan_only_when_the_prefix_belongs_to_the_game_or_was_learned() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let public = prefix.join("drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save");
        fs::create_dir_all(&public).unwrap();
        fs::write(public.join("data00-1.bin"), b"save").unwrap();
        let program_data = prefix.join("drive_c/ProgramData/MyGame");
        fs::create_dir_all(&program_data).unwrap();
        fs::write(program_data.join("slot.sav"), b"save").unwrap();
        let paths = heronite_data::DataPaths::at(dir.path().join("data"));
        let env = SavesEnv::new(&paths, &heronite_launch::SystemProbe);
        let game = SavesGame { app_name: "re2".into(), title: "Resident Evil 2".into(), runner: "sideload".into(), steam_app_id: None };
        let make = |dedicated_prefix| GameRoots {
            prefix: Some(prefix.to_string_lossy().into_owned()),
            install: None,
            userdata: None,
            home: dir.path().join("home").to_string_lossy().into_owned(),
            steam_app_id: None,
            dedicated_prefix,
            windows_game: true,
        };
        let cfg = SavesSettings::default();
        let dedicated = scan_game(&env, &game, &make(true), &cfg);
        let rels: Vec<&str> = dedicated.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.contains(&"drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save/data00-1.bin"), "{rels:?}");
        assert!(rels.contains(&"drive_c/ProgramData/MyGame/slot.sav"), "{rels:?}");

        let shared = make(false);
        assert!(scan_game(&env, &game, &shared, &cfg).is_empty(), "a shared prefix has no static attribution for Public/ProgramData");

        let learned: SavesSettings = serde_json::from_value(serde_json::json!({
            "learned": {
                "sideload:re2": [{
                    "root": "prefix",
                    "path": "drive_c/users/Public/Documents/Steam/CODEX/883710/remote/win64_save",
                    "sessions": 2
                }]
            }
        }))
        .unwrap();
        let files = scan_game(&env, &game, &shared, &learned);
        let found = files
            .iter()
            .find(|f| f.rel.ends_with("win64_save/data00-1.bin"))
            .unwrap_or_else(|| panic!("learned Public location should scan in a shared prefix: {files:?}"));
        assert_eq!(found.source, SaveSource::Learned);
    }

    #[test]
    fn walk_dir_is_bounded_in_depth_and_result_count() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("saves");
        let mut deep = root.clone();
        for i in 0..(MAX_WALK_DEPTH + 2) {
            deep.push(format!("d{i}"));
        }
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("too-deep.sav"), b"x").unwrap();
        let shallow = root.join("a/b/c");
        fs::create_dir_all(&shallow).unwrap();
        fs::write(shallow.join("ok.sav"), b"x").unwrap();
        let mut out = BTreeMap::new();
        walk_dir("prefix", &root, "saves", &mut out, SaveSource::Heuristic);
        let rels: Vec<&str> = out.keys().map(|(_, rel)| rel.as_str()).collect();
        assert!(rels.iter().any(|r| r.ends_with("/ok.sav")), "{rels:?}");
        assert!(!rels.iter().any(|r| r.ends_with("too-deep.sav")), "deeper than the cap is skipped: {rels:?}");

        let mut capped = BTreeMap::new();
        for i in 0..(MAX_FOUND_FILES + 10) {
            insert_found(&mut capped, "prefix", &format!("f{i}.sav"), PathBuf::from(format!("/x/f{i}.sav")), SaveSource::Heuristic);
        }
        assert_eq!(capped.len(), MAX_FOUND_FILES);
    }
}
