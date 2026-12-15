use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use heronite_data::steam_roots;
use heronite_i18n::tr;

use crate::vdf::{self, Document, Entry, Node};
use crate::GameId;

/// 1x1 transparent PNG Heroic writes as the logo, so Steam hides the title.
pub const TRANSPARENT_LOGO_PNG: [u8; 68] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
    0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x18, 0x95, 0x63,
    0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0xd6, 0x9f, 0x16, 0xcd, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42,
    0x60, 0x82,
];

const SCHEMES: [&str; 2] = ["heronite", "heronite-rs"];

// Ids (steam-rom-manager's generate-app-id)

/// zlib's CRC-32.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// `appid` stored in `shortcuts.vdf` (and the short grid id).
pub fn shortcut_appid(exe: &str, app_name: &str) -> u32 {
    crc32(format!("{exe}{app_name}").as_bytes()) | 0x8000_0000
}

/// Grid file ids of a shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridIds {
    /// `generateAppId`: Big Picture grid (`<id>.jpg`).
    pub big_picture: String,
    /// `generateShortAppId`: every other grid image.
    pub other: String,
}

impl GridIds {
    pub fn from_appid(appid: u32) -> Self {
        Self { big_picture: (((appid as u64) << 32) | 0x0200_0000).to_string(), other: appid.to_string() }
    }

    pub fn generate(exe: &str, app_name: &str) -> Self {
        Self::from_appid(shortcut_appid(exe, app_name))
    }
}

/// `defaultSteamPath` without the quotes wrapping it (old configs). An
/// apostrophe inside a folder name is part of it.
pub fn clean_steam_path(raw: &str) -> PathBuf {
    PathBuf::from(raw.trim_matches('\''))
}

/// The Steam folder to use for the `defaultSteamPath` setting `configured`
/// (already through [`clean_steam_path`]). A setting without `userdata` is
/// not where Steam keeps its users (the setting's default is a Linux folder
/// that the Flatpak, the Snap and Windows never use): it gives way to the
/// first of the platform's Steam folders that has one, else to the first
/// that is a Steam install. With none, the setting stands.
pub fn steam_root(configured: PathBuf) -> PathBuf {
    if !configured.as_os_str().is_empty() && configured.join("userdata").is_dir() {
        return configured;
    }
    let roots = heronite_platform::dirs::home().map(|home| steam_roots::platform_roots(&home)).unwrap_or_default();
    usable_root(&roots).unwrap_or(configured)
}

fn usable_root(roots: &[PathBuf]) -> Option<PathBuf> {
    roots.iter().find(|r| r.join("userdata").is_dir()).or_else(|| roots.iter().find(|r| steam_roots::is_valid_install_dir(r))).cloned()
}

/// Best-effort "is the Steam client running" (`isSteamRunning`): pid files
/// next to / above the install folder, and Steam Deck game mode counts as
/// running. On Windows, where Steam writes no pid file, a `steam.exe`
/// running from `steam`.
pub fn is_steam_running(steam: &Path) -> bool {
    if std::env::var("XDG_CURRENT_DESKTOP").as_deref() == Ok("gamescope") {
        return true;
    }
    let mut files = Vec::new();
    if let Some(parent) = steam.parent() {
        files.push(parent.join("steam.pid"));
    }
    files.push(steam.join("steam.pid"));
    files.into_iter().any(|file| {
        fs::read_to_string(&file).ok().and_then(|s| s.trim().parse::<u32>().ok()).is_some_and(heronite_platform::process::is_alive)
    }) || runs_from(steam)
}

#[cfg(windows)]
fn runs_from(steam: &Path) -> bool {
    use heronite_platform::process::{exe_path, snapshot};
    // Case and slashes aside, and through links when the folder resolves.
    let key = |p: &Path| {
        let p = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
        s.strip_prefix(r"\\?\").unwrap_or(&s).trim_end_matches('\\').to_string()
    };
    let folder = key(steam);
    snapshot()
        .into_iter()
        .filter(|p| p.name.eq_ignore_ascii_case("steam.exe"))
        .filter_map(|p| exe_path(p.pid))
        .any(|exe| exe.parent().is_some_and(|dir| key(dir) == folder))
}

#[cfg(not(windows))]
fn runs_from(_steam: &Path) -> bool {
    false
}

/// User folders under `<steam>/userdata` (not `0` or `ac`); the error text is
/// Heroic's.
pub fn user_folders(userdata: &Path) -> Result<Vec<String>, String> {
    if !userdata.exists() {
        return Err(tr!("{path} does not exist. Can't add/remove game to/from Steam!", path = userdata.display()));
    }
    let mut folders: Vec<String> = fs::read_dir(userdata)
        .map_err(|e| format!("{}: {e}", userdata.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "0" && n != "ac")
        .collect();
    folders.sort();
    if folders.is_empty() {
        return Err(tr!("{path} does not contain a valid user directory!", path = userdata.display()));
    }
    Ok(folders)
}

// shortcuts.vdf

fn key_eq(e: &Entry, key: &str) -> bool {
    e.key.eq_ignore_ascii_case(key.as_bytes())
}

fn field(entry: &[Entry], key: &str) -> Option<String> {
    entry.iter().find(|e| key_eq(e, key)).and_then(|e| e.value.as_str())
}

fn read_doc(file: &Path) -> Result<Document> {
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    vdf::parse(&bytes).with_context(|| format!("parsing {}", file.display()))
}

/// Suffix of the copy of `shortcuts.vdf` made before every write.
pub const BACKUP_SUFFIX: &str = ".heronite-bak";

fn write_doc(file: &Path, doc: &Document) -> Result<()> {
    if file.is_file() {
        let backup = PathBuf::from(format!("{}{BACKUP_SUFFIX}", file.display()));
        if let Err(e) = fs::copy(file, &backup) {
            // Without a backup the write could lose the user's shortcuts.
            return Err(e).with_context(|| format!("backing up {}", file.display()));
        }
    }
    heronite_data::temps::write_atomic(file, &vdf::serialize(doc), None).with_context(|| format!("writing {}", file.display()))
}

/// `checkIfShortcutObjectIsValid`: problems found (empty = valid).
pub fn validate(doc: &Document) -> Vec<String> {
    let mut errors = Vec::new();
    match doc.get("shortcuts") {
        None => errors.push("Could not find entry \"shortcuts\"!".to_string()),
        Some(Node::Obj(entries)) => {
            for entry in entries {
                let Some(fields) = entry.value.as_obj() else {
                    errors.push("Entry \"shortcuts\" is not an array!".to_string());
                    break;
                };
                for key in ["AppName", "Exe", "LaunchOptions"] {
                    if !fields.iter().any(|f| key_eq(f, key)) {
                        errors.push(format!("One of the game entries is missing the {key} parameter!"));
                    }
                }
            }
        }
        Some(_) => errors.push("Entry \"shortcuts\" is not an array!".to_string()),
    }
    errors
}

/// Folder (under the application menu folder) of the `.desktop` wrappers
/// added through `steam://addnonsteamgame`.
pub const WRAPPER_DIR: &str = "heronite-rs-steam-shortcuts";

/// `<runner>-<appName>.desktop`, Heroic's `steamShortcutWrapperPath` name.
pub fn wrapper_file_name(game: &GameId) -> String {
    format!("{}-{}.desktop", game.runner, game.app_name)
}

/// `matchesHeroicGame`: a launch link of `game`, or a wrapper of `game` as
/// the executable or shortcut path.
pub fn matches_shortcut(exe: &str, shortcut_path: &str, launch_options: &str, game: &GameId) -> bool {
    let name = wrapper_file_name(game);
    let tail = format!("{WRAPPER_DIR}/{name}");
    exe.contains(&tail) || shortcut_path.contains(&tail) || matches_game(launch_options, game)
}

/// Does a shortcut point at `game`? Matches this app's launch links in
/// Heroic's forms (`appName=X&runner=Y`, `launch/X"`, `launch/Y/X"`).
pub fn matches_game(launch_options: &str, game: &GameId) -> bool {
    SCHEMES.iter().any(|scheme| launch_options.contains(&format!("{scheme}://launch")))
        && (launch_options.contains(&format!("appName={}&runner={}", game.app_name, game.runner))
            || launch_options.contains(&format!("launch/{}\"", game.app_name))
            || launch_options.contains(&format!("launch/{}/{}\"", game.runner, game.app_name)))
}

fn find_entry(shortcuts: &[Entry], game: &GameId) -> Option<usize> {
    shortcuts.iter().position(|e| {
        e.value.as_obj().is_some_and(|f| {
            let get = |k: &str| field(f, k).unwrap_or_default();
            matches_shortcut(&get("Exe"), &get("ShortcutPath"), &get("LaunchOptions"), game)
        })
    })
}

fn shortcuts_mut(doc: &mut Document) -> Option<&mut Vec<Entry>> {
    doc.get_mut("shortcuts").and_then(Node::as_obj_mut)
}

fn int(key: &str, v: u32) -> Entry {
    Entry::new(key, Node::Int(v))
}

fn text(key: &str, v: &str) -> Entry {
    Entry::new(key, Node::string(v))
}

/// What goes into a new shortcut. `exe` and `start_dir` are stored as given
/// (Heroic quotes them: `"/path/heronite-rs"`).
#[derive(Debug, Clone)]
pub struct ShortcutSpec {
    pub exe: String,
    pub start_dir: String,
    pub launch_options: String,
    pub icon: Option<String>,
    /// Unix seconds; now when `None`.
    pub last_play_time: Option<u32>,
}

/// An entry laid out the way Steam writes its own.
pub fn build_entry(title: &str, spec: &ShortcutSpec) -> Vec<Entry> {
    let last_played =
        spec.last_play_time.unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0));
    vec![
        int("appid", shortcut_appid(&spec.exe, title)),
        text("AppName", title),
        text("Exe", &spec.exe),
        text("StartDir", &spec.start_dir),
        text("icon", spec.icon.as_deref().unwrap_or("")),
        text("ShortcutPath", ""),
        text("LaunchOptions", &spec.launch_options),
        int("IsHidden", 0),
        int("AllowDesktopConfig", 1),
        int("AllowOverlay", 1),
        int("OpenVR", 0),
        int("Devkit", 0),
        text("DevkitGameID", ""),
        int("DevkitOverrideAppID", 0),
        int("LastPlayTime", last_played),
        text("FlatpakAppID", ""),
        Entry::new("tags", Node::Obj(Vec::new())),
    ]
}

fn next_index(shortcuts: &[Entry]) -> String {
    let max = shortcuts.iter().filter_map(|e| e.key_str().parse::<u64>().ok()).max();
    max.map(|m| m + 1).unwrap_or(0).to_string()
}

fn renumber(shortcuts: &mut [Entry]) {
    if shortcuts.iter().all(|e| e.key_str().parse::<u64>().is_ok()) {
        for (i, e) in shortcuts.iter_mut().enumerate() {
            e.key = i.to_string().into_bytes();
        }
    }
}

const COVER_SUFFIX: &str = "p.jpg";
const HERO_SUFFIX: &str = "_hero.jpg";
const LOGO_SUFFIX: &str = "_logo.jpg";
const PICTURE_EXT: &str = ".jpg";

/// Image files (already JPEG/PNG) to place in a user's `grid/` folder.
#[derive(Debug, Clone, Default)]
pub struct ArtFiles {
    /// `<id>p.jpg`: vertical cover (600x900).
    pub cover: Option<PathBuf>,
    /// `<id>.jpg`: wide header.
    pub header: Option<PathBuf>,
    /// `<id>_hero.jpg`: hero background.
    pub hero: Option<PathBuf>,
    /// `<id>_logo.jpg`; the transparent logo is written when `None`.
    pub logo: Option<PathBuf>,
}

fn image_exists(path: &Path) -> bool {
    path.with_extension("png").exists() || path.with_extension("jpg").exists()
}

/// `prepareImagesForSteam`: copies the artwork into `grid/` unless an image
/// with that name is already there. Failures are returned, not fatal.
pub fn install_art(config_dir: &Path, ids: &GridIds, art: &ArtFiles) -> Vec<String> {
    let grid = config_dir.join("grid");
    let mut errors = Vec::new();
    if let Err(e) = fs::create_dir_all(&grid) {
        return vec![format!("creating {}: {e}", grid.display())];
    }
    let targets = [
        (grid.join(format!("{}{COVER_SUFFIX}", ids.other)), art.cover.as_ref()),
        (grid.join(format!("{}{PICTURE_EXT}", ids.other)), art.header.as_ref()),
        (grid.join(format!("{}{HERO_SUFFIX}", ids.other)), art.hero.as_ref()),
        (grid.join(format!("{}{LOGO_SUFFIX}", ids.other)), art.logo.as_ref()),
    ];
    for (i, (dest, src)) in targets.into_iter().enumerate() {
        if image_exists(&dest) {
            continue;
        }
        let result = match src {
            Some(src) => fs::copy(src, &dest).map(|_| ()).map_err(|e| format!("copying {} to {}: {e}", src.display(), dest.display())),
            None if i == 3 => fs::write(&dest, TRANSPARENT_LOGO_PNG).map_err(|e| format!("writing {}: {e}", dest.display())),
            None => continue,
        };
        if let Err(e) = result {
            errors.push(e);
        }
    }
    errors
}

/// `removeImagesFromSteam`.
pub fn remove_art(config_dir: &Path, ids: &GridIds) -> Vec<String> {
    let grid = config_dir.join("grid");
    if !grid.exists() {
        return Vec::new();
    }
    let files = [
        format!("{}{COVER_SUFFIX}", ids.other),
        format!("{}{PICTURE_EXT}", ids.other),
        format!("{}{HERO_SUFFIX}", ids.other),
        format!("{}{PICTURE_EXT}", ids.big_picture),
        format!("{}{LOGO_SUFFIX}", ids.other),
    ];
    let mut errors = Vec::new();
    for name in files {
        let path = grid.join(name);
        if image_exists(&path) && path.exists() {
            if let Err(e) = fs::remove_file(&path) {
                errors.push(format!("Removing of {} failed with:\n{e}", path.display()));
            }
        }
    }
    errors
}

/// Result of [`add_game`] / [`remove_game`] when at least one user changed
/// (or already had the right state).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Users whose `shortcuts.vdf` now has the wanted state.
    pub users_done: Vec<String>,
    /// Per-user problems (corrupted file, write failure). Non-empty with
    /// `users_done` non-empty means "partially done".
    pub errors: Vec<String>,
    /// Add: the game was already there for every changed user.
    pub already: bool,
}

fn ensure_not_running(steam: &Path, adding: bool, title: &str) -> Result<()> {
    if is_steam_running(steam) {
        bail!(if adding {
            tr!(
                "Can't add \"{title}\" to Steam while Steam is running. Close Steam and try again (Steam overwrites shortcuts.vdf when it exits).",
                title
            )
        } else {
            tr!(
                "Can't remove \"{title}\" from Steam while Steam is running. Close Steam and try again (Steam overwrites shortcuts.vdf when it exits).",
                title
            )
        });
    }
    Ok(())
}

/// Adds `game` to every Steam user (`addNonSteamGame`, Steam closed).
pub fn add_game(steam: &Path, game: &GameId, spec: &ShortcutSpec, art: &ArtFiles) -> Result<Report> {
    ensure_not_running(steam, true, &game.title)?;
    let userdata = steam.join("userdata");
    let folders = user_folders(&userdata).map_err(|e| anyhow!(e))?;

    let mut report = Report::default();
    let mut all_already = true;
    for folder in folders {
        let config_dir = userdata.join(&folder).join("config");
        let file = config_dir.join("shortcuts.vdf");
        let step = (|| -> Result<bool> {
            fs::create_dir_all(&config_dir)?;
            if !file.exists() {
                write_doc(&file, &Document::empty_shortcuts())?;
            }
            let mut doc = read_doc(&file)?;
            let problems = validate(&doc);
            if !problems.is_empty() {
                bail!(tr!(
                    "Can't add \"{title}\" to Steam user \"{folder}\". \"{file}\" is corrupted!\n{problems}",
                    title = game.title,
                    folder = &folder,
                    file = file.display(),
                    problems = problems.join("\n")
                ));
            }
            let shortcuts = shortcuts_mut(&mut doc).expect("validated");
            if find_entry(shortcuts, game).is_some() {
                return Ok(true);
            }
            let fields = build_entry(&game.title, spec);
            let appid = shortcut_appid(&spec.exe, &game.title);
            let key = next_index(shortcuts);
            shortcuts.push(Entry { key: key.into_bytes(), value: Node::Obj(fields) });
            // Artwork first, like Heroic: a failed image is logged, not fatal.
            for e in install_art(&config_dir, &GridIds::from_appid(appid), art) {
                log::warn!("steam artwork for {}: {e}", game.title);
            }
            write_doc(&file, &doc)?;
            Ok(false)
        })();
        match step {
            Ok(already) => {
                all_already &= already;
                report.users_done.push(folder);
            }
            Err(e) => report.errors.push(format!("{e:#}")),
        }
    }
    if report.users_done.is_empty() {
        bail!("{}", report.errors.join("\n"));
    }
    report.already = all_already;
    Ok(report)
}

/// Removes `game` from every Steam user (`removeNonSteamGame`, Steam closed).
/// A missing Steam folder counts as "already removed", as in Heroic.
pub fn remove_game(steam: &Path, game: &GameId) -> Result<Report> {
    ensure_not_running(steam, false, &game.title)?;
    let userdata = steam.join("userdata");
    let Ok(folders) = user_folders(&userdata) else { return Ok(Report::default()) };

    let mut report = Report::default();
    for folder in folders {
        let config_dir = userdata.join(&folder).join("config");
        let file = config_dir.join("shortcuts.vdf");
        if !file.exists() {
            continue;
        }
        let step = (|| -> Result<bool> {
            let mut doc = read_doc(&file)?;
            let problems = validate(&doc);
            if !problems.is_empty() {
                bail!(tr!(
                    "Can't remove \"{title}\" from Steam user \"{folder}\". \"{file}\" is corrupted!\n{problems}",
                    title = game.title,
                    folder = &folder,
                    file = file.display(),
                    problems = problems.join("\n")
                ));
            }
            let shortcuts = shortcuts_mut(&mut doc).expect("validated");
            let Some(index) = find_entry(shortcuts, game) else { return Ok(false) };
            let removed = shortcuts.remove(index);
            renumber(shortcuts);
            write_doc(&file, &doc)?;
            let fields = removed.value.as_obj().cloned().unwrap_or_default();
            let ids = match fields.iter().find(|e| key_eq(e, "appid")).map(|e| &e.value) {
                Some(Node::Int(id)) => GridIds::from_appid(*id),
                _ => GridIds::generate(&field(&fields, "Exe").unwrap_or_default(), &field(&fields, "AppName").unwrap_or_default()),
            };
            for e in remove_art(&config_dir, &ids) {
                log::warn!("steam artwork for {}: {e}", game.title);
            }
            Ok(true)
        })();
        match step {
            Ok(true) => report.users_done.push(folder),
            Ok(false) => {}
            Err(e) => report.errors.push(format!("{e:#}")),
        }
    }
    Ok(report)
}

/// What sits where [`enable_client_api_on_next_start`] puts its flag file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientApiFlag {
    On,
    Blocked,
    Missing,
}

/// What is in `steam`'s folder in place of the flag file.
pub fn client_api_flag(steam: &Path) -> ClientApiFlag {
    match fs::symlink_metadata(steam.join(crate::steam_client::FLAG_FILE)) {
        Ok(m) if m.is_file() => ClientApiFlag::On,
        Ok(_) => ClientApiFlag::Blocked,
        Err(_) => ClientApiFlag::Missing,
    }
}

/// `enableSteamClientApiOnNextStart`: creates the flag file that makes the
/// next Steam start open its debugging interface.
pub fn enable_client_api_on_next_start(steam: &Path) {
    let flag = steam.join(crate::steam_client::FLAG_FILE);
    // Anything already there is left alone, a dangling link too: tools that
    // keep the interface closed on purpose (Millennium) put one there.
    if fs::symlink_metadata(&flag).is_err() {
        if let Err(e) = fs::write(&flag, "") {
            // Asked again at every Steam action: a folder that cannot be
            // written (read-only, another sandbox's) is said once per run.
            if first_failure(&flag) {
                log::warn!("Failed to create {} with: {e}", flag.display());
            } else {
                log::debug!("Failed to create {} with: {e}", flag.display());
            }
        }
    }
}

fn first_failure(flag: &Path) -> bool {
    static WARNED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    WARNED.get_or_init(Mutex::default).lock().map(|mut seen| seen.insert(flag.to_path_buf())).unwrap_or(true)
}

/// The `appid` of `game`'s shortcut in the first user file that has one.
pub fn find_appid(steam: &Path, game: &GameId) -> Option<u32> {
    let userdata = steam.join("userdata");
    user_folders(&userdata).ok()?.iter().find_map(|folder| {
        let doc = read_doc(&userdata.join(folder).join("config").join("shortcuts.vdf")).ok()?;
        let shortcuts = doc.get("shortcuts").and_then(Node::as_obj)?;
        let fields = shortcuts.get(find_entry(shortcuts, game)?)?.value.as_obj()?;
        match fields.iter().find(|e| key_eq(e, "appid")).map(|e| &e.value) {
            Some(Node::Int(id)) => Some(*id),
            _ => None,
        }
    })
}

/// `isAddedToSteam` for at least one user (reads the files; never writes).
pub fn is_added(steam: &Path, game: &GameId) -> bool {
    let userdata = steam.join("userdata");
    let Ok(folders) = user_folders(&userdata) else { return false };
    folders.iter().any(|folder| {
        let file = userdata.join(folder).join("config").join("shortcuts.vdf");
        let Ok(doc) = read_doc(&file) else { return false };
        if !validate(&doc).is_empty() {
            return false;
        }
        doc.get("shortcuts").and_then(Node::as_obj).is_some_and(|s| find_entry(s, game).is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> GameId {
        GameId { runner: "legendary".into(), app_name: "Quail".into(), title: "Cool Game".into() }
    }

    fn spec() -> ShortcutSpec {
        ShortcutSpec {
            exe: "\"/opt/heronite-rs/heronite-rs\"".into(),
            start_dir: "\"/opt/heronite-rs\"".into(),
            launch_options: "--no-gui \"heronite://launch?appName=Quail&runner=legendary\"".into(),
            icon: Some("/icons/Quail.png".into()),
            last_play_time: Some(1_700_000_000),
        }
    }

    fn steam_with(vdf: Option<&[u8]>) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let steam = dir.path().join("Steam");
        let config = steam.join("userdata/1234/config");
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(steam.join("userdata/0/config")).unwrap();
        let file = config.join("shortcuts.vdf");
        if let Some(v) = vdf {
            fs::write(&file, v).unwrap();
        }
        (dir, steam, file)
    }

    #[test]
    fn every_write_backs_up_the_previous_file_and_leaves_no_temp() {
        let original = vdf::serialize(&Document::empty_shortcuts());
        let (_d, steam, file) = steam_with(Some(&original));
        let backup = PathBuf::from(format!("{}{BACKUP_SUFFIX}", file.display()));
        let art = ArtFiles::default();
        add_game(&steam, &game(), &spec(), &art).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), original);
        let with_game = fs::read(&file).unwrap();
        assert_ne!(with_game, original);
        remove_game(&steam, &game()).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), with_game);
        let names: Vec<String> =
            fs::read_dir(file.parent().unwrap()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    }

    #[test]
    fn ids_follow_steam_rom_manager() {
        let id = shortcut_appid("\"/usr/share/discord/Discord\"", "Discord");
        assert_eq!(id, 3_916_147_392);
        let ids = GridIds::from_appid(id);
        assert_eq!(ids.other, "3916147392");
        assert_eq!(ids.big_picture, "16819724974989246464");
        assert_eq!(GridIds::generate("\"/usr/share/discord/Discord\"", "Discord"), ids);
        assert!(id & 0x8000_0000 != 0);
    }

    #[test]
    fn add_remove_round_trip_on_a_copy_of_a_real_file() {
        let (_d, steam, file) = steam_with(Some(crate::vdf::tests_support::REAL));
        let before = fs::read(&file).unwrap();
        let art_dir = tempfile::tempdir().unwrap();
        let cover = art_dir.path().join("c.jpg");
        fs::write(&cover, b"cover").unwrap();
        let art = ArtFiles { cover: Some(cover), ..Default::default() };

        assert!(!is_added(&steam, &game()));
        let report = add_game(&steam, &game(), &spec(), &art).unwrap();
        assert_eq!(report.users_done, vec!["1234".to_string()]);
        assert!(!report.already);
        assert!(is_added(&steam, &game()));

        let doc = read_doc(&file).unwrap();
        let shortcuts = doc.get("shortcuts").unwrap().as_obj().unwrap();
        assert_eq!(shortcuts.len(), 2);
        assert_eq!(shortcuts[1].key, b"1");
        let ours = shortcuts[1].value.as_obj().unwrap();
        assert_eq!(field(ours, "AppName").as_deref(), Some("Cool Game"));
        assert_eq!(field(ours, "Exe").as_deref(), Some("\"/opt/heronite-rs/heronite-rs\""));
        assert_eq!(field(ours, "icon").as_deref(), Some("/icons/Quail.png"));
        let appid = match &ours.iter().find(|e| e.key == b"appid").unwrap().value {
            Node::Int(v) => *v,
            other => panic!("{other:?}"),
        };
        assert_eq!(appid, shortcut_appid("\"/opt/heronite-rs/heronite-rs\"", "Cool Game"));
        assert!(appid & 0x8000_0000 != 0);

        let grid = steam.join("userdata/1234/config/grid");
        let ids = GridIds::from_appid(appid);
        assert_eq!(fs::read(grid.join(format!("{}p.jpg", ids.other))).unwrap(), b"cover");
        assert_eq!(fs::read(grid.join(format!("{}_logo.jpg", ids.other))).unwrap(), TRANSPARENT_LOGO_PNG);
        assert!(!grid.join(format!("{}.jpg", ids.other)).exists(), "no header given");

        let again = add_game(&steam, &game(), &spec(), &art).unwrap();
        assert!(again.already);
        assert_eq!(read_doc(&file).unwrap().get("shortcuts").unwrap().as_obj().unwrap().len(), 2);

        let removed = remove_game(&steam, &game()).unwrap();
        assert_eq!(removed.users_done, vec!["1234".to_string()]);
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(!is_added(&steam, &game()));
        assert!(!grid.join(format!("{}p.jpg", ids.other)).exists());
        assert!(!grid.join(format!("{}_logo.jpg", ids.other)).exists());
        assert!(remove_game(&steam, &game()).unwrap().users_done.is_empty());
    }
}
