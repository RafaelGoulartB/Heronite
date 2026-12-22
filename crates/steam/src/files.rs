use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::steam_roots;
use heronite_launch::steam::{read_manifests, SteamLocator};
use heronite_launch::vdf::Vdf;

use crate::vdf_edit;
use crate::CompatTool;

const LOCAL_ROOT: [&str; 5] = ["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"];
const MAPPING_ROOT: [&str; 5] = ["InstallConfigStore", "Software", "Valve", "Steam", "CompatToolMapping"];
/// Steam's priority for a tool the user picked (`nCompatToolPriority`).
const USER_PRIORITY: &str = "250";
/// Offset between a SteamID64 and the account id `userdata` folders use.
const STEAMID64_BASE: u64 = 76561197960265728;

pub fn config_vdf(root: &Path) -> PathBuf {
    root.join("config").join("config.vdf")
}

pub fn localconfig_vdf(root: &Path, user: &str) -> PathBuf {
    root.join("userdata").join(user).join("config").join("localconfig.vdf")
}

/// The account whose settings apply: the one logged in, else the most recent login, else the only `userdata` folder.
pub fn current_user(root: &Path, home: &Path) -> Option<String> {
    pick_user(root, active_user(home))
}

/// The account Steam has signed in now: Linux keeps Steam's registry in
/// `registry.vdf`, Windows in the real one (`ActiveProcess\ActiveUser`).
fn active_user(home: &Path) -> Option<String> {
    #[cfg(windows)]
    {
        use heronite_platform::registry::{dword, Hive};
        let _ = home;
        dword(Hive::CurrentUser, r"Software\Valve\Steam\ActiveProcess", "ActiveUser").filter(|id| *id != 0).map(|id| id.to_string())
    }
    #[cfg(not(windows))]
    {
        // Each kind of Steam keeps `.steam` in the home it sees: the Flatpak's
        // and the Snap's are their sandboxes'.
        let registries = [
            home.join(".steam/registry.vdf"),
            home.join(".var/app/com.valvesoftware.Steam/.steam/registry.vdf"),
            home.join("snap/steam/common/.steam/registry.vdf"),
        ];
        registries.iter().find_map(|file| {
            let doc = Vdf::parse(&fs::read_to_string(file).ok()?).ok()?;
            let mut node = &doc;
            for key in ["Registry", "HKCU", "Software", "Valve", "Steam", "ActiveProcess"] {
                node = node.get(key)?;
            }
            node.str_of("ActiveUser").filter(|id| !id.is_empty() && *id != "0").map(str::to_string)
        })
    }
}

/// [`current_user`] once the signed-in account (`active`) is known.
fn pick_user(root: &Path, active: Option<String>) -> Option<String> {
    let has_folder = |id: &String| root.join("userdata").join(id).join("config").is_dir();
    if let Some(id) = active.filter(has_folder) {
        return Some(id);
    }
    if let Some(id) = recent_login(&root.join("config").join("loginusers.vdf")).filter(has_folder) {
        return Some(id);
    }
    let folders = heronite_shortcuts::steam::user_folders(&root.join("userdata")).ok()?;
    match folders.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}

/// The account id of `MostRecent`, else of the latest `Timestamp`.
fn recent_login(file: &Path) -> Option<String> {
    let doc = Vdf::parse(&fs::read_to_string(file).ok()?).ok()?;
    let users = doc.get("users")?.entries();
    let recent = users
        .iter()
        .find(|(_, u)| u.str_of("MostRecent") == Some("1"))
        .or_else(|| users.iter().max_by_key(|(_, u)| u.str_of("Timestamp").and_then(|t| t.parse::<u64>().ok()).unwrap_or(0)))?;
    recent.0.parse::<u64>().ok().and_then(|id| id.checked_sub(STEAMID64_BASE)).map(|id| id.to_string())
}

pub fn read_launch_options(root: &Path, user: &str, app_id: &str) -> Result<String, String> {
    let file = localconfig_vdf(root, user);
    let text = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let path = [&LOCAL_ROOT[..], &[app_id, "LaunchOptions"]].concat();
    vdf_edit::get(&text, &path).map(Option::unwrap_or_default).map_err(|e| format!("{}: {e}", file.display()))
}

/// The tool picked for the game, `""` for Steam's default.
pub fn read_compat_tool(root: &Path, app_id: &str) -> String {
    let text = fs::read_to_string(config_vdf(root)).unwrap_or_default();
    let path = [&MAPPING_ROOT[..], &[app_id, "name"]].concat();
    vdf_edit::get(&text, &path).ok().flatten().unwrap_or_default()
}

pub fn write_launch_options(root: &Path, user: &str, app_id: &str, line: &str) -> Result<(), String> {
    write_many_launch_options(root, user, &[(app_id.to_string(), line.to_string())])
}

/// The launch options of each of `app_ids` (`""` for a game without any), from one read of the file.
pub fn read_many_launch_options(root: &Path, user: &str, app_ids: &[&str]) -> Result<Vec<String>, String> {
    let file = localconfig_vdf(root, user);
    let text = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let lines = vdf_edit::get_each(&text, &LOCAL_ROOT, app_ids, "LaunchOptions").map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(lines.into_iter().map(Option::unwrap_or_default).collect())
}

/// Sets several games' launch options (app id, line) with one write of the file.
pub fn write_many_launch_options(root: &Path, user: &str, lines: &[(String, String)]) -> Result<(), String> {
    change_launch_options(root, user, &[], |_| lines.to_vec())
}

/// Changes launch options with one read and one write of the file: `change` gets the lines of
/// `app_ids` as the file has them (`""` for none) and gives the new ones (app id, line).
pub fn change_launch_options(
    root: &Path,
    user: &str,
    app_ids: &[&str],
    change: impl FnOnce(&[String]) -> Vec<(String, String)>,
) -> Result<(), String> {
    edit_file(&localconfig_vdf(root, user), |text| {
        let now = vdf_edit::get_each(text, &LOCAL_ROOT, app_ids, "LaunchOptions")?;
        let now: Vec<String> = now.into_iter().map(Option::unwrap_or_default).collect();
        let lines = change(&now);
        let items: Vec<(&str, &str)> = lines.iter().map(|(id, line)| (id.as_str(), line.as_str())).collect();
        if items.is_empty() {
            return Ok(text.to_string());
        }
        vdf_edit::set_each(text, &LOCAL_ROOT, &items, "LaunchOptions")
    })
}

/// `""` goes back to Steam's default (it drops the mapping, as Steam does).
pub fn write_compat_tool(root: &Path, app_id: &str, tool: &str) -> Result<(), String> {
    let entry = [&MAPPING_ROOT[..], &[app_id]].concat();
    edit_file(&config_vdf(root), |text| {
        if tool.is_empty() {
            return vdf_edit::remove(text, &entry);
        }
        let mut out = vdf_edit::set(text, &[&entry[..], &["name"]].concat(), tool)?;
        for (key, value) in [("config", ""), ("priority", USER_PRIORITY)] {
            let path = [&entry[..], &[key]].concat();
            if vdf_edit::get(&out, &path)?.is_none() || key == "priority" {
                out = vdf_edit::set(&out, &path, value)?;
            }
        }
        Ok(out)
    })
}

/// Rewrites `file` through `edit`, keeping its permissions and the previous version next to it (`<name>.heronite.bak`).
fn edit_file(file: &Path, edit: impl FnOnce(&str) -> Result<String, vdf_edit::EditError>) -> Result<(), String> {
    // One change at a time: each one reads what the last one wrote.
    static EDITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = EDITING.lock().unwrap_or_else(|e| e.into_inner());
    let shown = file.display();
    let text = fs::read_to_string(file).map_err(|e| format!("{shown}: {e}"))?;
    let out = edit(&text).map_err(|e| format!("{shown}: {e}"))?;
    if out == text {
        return Ok(());
    }
    let backup = file.with_file_name(format!("{}.heronite.bak", file.file_name().unwrap_or_default().to_string_lossy()));
    if let Err(e) = fs::write(&backup, &text) {
        log::warn!("Could not back up {shown} to {}: {e}", backup.display());
    }
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(file).ok().map(|m| m.permissions().mode() & 0o7777)
    };
    #[cfg(not(unix))]
    let mode = None;
    heronite_data::temps::write_atomic(file, out.as_bytes(), mode).map_err(|e| format!("{shown}: {e}"))
}

/// Tools Steam would list, read from disk: the installed Valve Proton builds
/// and every `compatibilitytools.d` entry.
pub fn compat_tools(locator: &SteamLocator) -> Vec<CompatTool> {
    let mut out: Vec<CompatTool> = Vec::new();
    for m in read_manifests(locator) {
        if let Some(name) = valve_tool_name(&m.name) {
            out.push(CompatTool { name, display: m.name.clone(), path: locator.install_dir(&m.app_id) });
        }
    }
    for dir in compat_tool_dirs(locator) {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut tools: Vec<CompatTool> = rd.flatten().filter_map(|e| read_compat_tool_vdf(&e.path())).flatten().collect();
        tools.sort_by_key(|t| t.display.to_lowercase());
        out.extend(tools);
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|t| seen.insert(t.name.clone()));
    out
}

/// Where Steam looks for custom tools.
fn compat_tool_dirs(locator: &SteamLocator) -> Vec<PathBuf> {
    let mut dirs = vec![locator.steam_path.join("compatibilitytools.d")];
    // A Flatpak's Steam sees neither the native one's folder nor the system's.
    if steam_roots::kind_of_root(&locator.steam_path) != steam_roots::SteamKind::Flatpak {
        dirs.extend([
            locator.home.join(".steam/root/compatibilitytools.d"),
            PathBuf::from("/usr/share/steam/compatibilitytools.d"),
            PathBuf::from("/usr/local/share/steam/compatibilitytools.d"),
        ]);
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| d.is_dir() && seen.insert(fs::canonicalize(d).unwrap_or_else(|_| d.clone())));
    dirs
}

/// The tools a `compatibilitytool.vdf` declares (`compat_tools/<name>/display_name`).
fn read_compat_tool_vdf(dir: &Path) -> Option<Vec<CompatTool>> {
    let doc = Vdf::parse(&fs::read_to_string(dir.join("compatibilitytool.vdf")).ok()?).ok()?;
    let tools = doc.get("compatibilitytools")?.get("compat_tools")?;
    Some(
        tools
            .entries()
            .iter()
            .map(|(name, t)| CompatTool {
                name: name.clone(),
                display: t.str_of("display_name").unwrap_or(name).to_string(),
                // `.`, a path relative to the manifest's folder, or an absolute one.
                path: t.str_of("install_path").map(|p| dir.join(p)),
            })
            .collect(),
    )
}

/// The tools in `compatibilitytools.d` the running Steam has not read: it
/// reads the folder only when it starts. `started` is when it started.
pub fn unseen_tools(locator: &SteamLocator, started: Option<std::time::SystemTime>) -> Vec<CompatTool> {
    let log = fs::read_to_string(locator.steam_path.join("logs/compat_log.txt")).ok();
    let mut out = match log.as_deref().and_then(read_at_start) {
        Some(read) => tools_not_in(locator, &read),
        None => started.map(|at| tools_added_since(locator, at)).unwrap_or_default(),
    };
    out.sort_by_key(|t| t.display.to_lowercase());
    out
}

fn read_at_start(log: &str) -> Option<Vec<PathBuf>> {
    const READ: &str = "] Processing local tool list at ";
    let start = log.rfind("] Client version: ")?;
    let read = log[start..].lines().filter_map(|line| {
        let file = &line[line.find(READ)? + READ.len()..];
        Path::new(file.strip_suffix("...").unwrap_or(file)).parent().and_then(|dir| fs::canonicalize(dir).ok())
    });
    Some(read.collect())
}

/// The tools whose folder is not one of `read` (canonical paths).
fn tools_not_in(locator: &SteamLocator, read: &[PathBuf]) -> Vec<CompatTool> {
    let mut out = Vec::new();
    for dir in compat_tool_dirs(locator) {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if !fs::canonicalize(e.path()).is_ok_and(|p| read.contains(&p)) {
                out.extend(read_compat_tool_vdf(&e.path()).into_iter().flatten());
            }
        }
    }
    out
}

/// The tools whose manifest appeared (or changed) after `since`, for a Steam
/// without a `compat_log`.
fn tools_added_since(locator: &SteamLocator, since: std::time::SystemTime) -> Vec<CompatTool> {
    let secs = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let since = secs(since);
    let mut out = Vec::new();
    for dir in compat_tool_dirs(locator) {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let changed = fs::metadata(e.path().join("compatibilitytool.vdf"))
                .is_ok_and(|m| heronite_platform::fs::changed_time(&m).is_some_and(|t| secs(t) > since));
            if changed {
                out.extend(read_compat_tool_vdf(&e.path()).into_iter().flatten());
            }
        }
    }
    out
}

pub fn automatic_tool(root: &Path, app_id: &str) -> Option<String> {
    let logs = root.join("logs");
    ["compat_log.txt", "compat_log.previous.txt"]
        .iter()
        .find_map(|f| fs::read_to_string(logs.join(f)).ok().and_then(|text| automatic_tool_in(&text, app_id)))
}

fn automatic_tool_in(log: &str, app_id: &str) -> Option<String> {
    let needle = format!("apping AppID {app_id} to tool \"");
    log.lines().rev().find_map(|line| {
        let rest = &line[line.find(&needle)? + needle.len()..];
        let (name, rest) = rest.split_once('"')?;
        let priority: u32 = rest.trim_start().strip_prefix("with priority ")?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
        (priority < USER_PRIORITY.parse().unwrap_or(250) && !name.is_empty()).then(|| name.to_string())
    })
}

/// Steam's internal name of a Valve Proton app: `Proton 9.0` is `proton_9`, `Proton 6.3` is `proton_63`.
fn valve_tool_name(app_name: &str) -> Option<String> {
    let rest = app_name.strip_prefix("Proton ")?;
    match rest {
        "Experimental" => return Some("proton_experimental".into()),
        "Hotfix" => return Some("proton_hotfix".into()),
        _ => {}
    }
    let version = rest.split_whitespace().next()?;
    let (major, minor) = version.split_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(major) || !digits(minor) {
        return None;
    }
    Some(if minor == "0" { format!("proton_{major}") } else { format!("proton_{major}{minor}") })
}

/// The game's prefix as Steam made it (after its first run through Proton).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    /// `steamapps/compatdata/<appid>` (holds `pfx`).
    pub compatdata: PathBuf,
    /// Folder of the Proton build that last ran the game (has `proton`), from the prefix's `config_info`.
    pub proton: Option<PathBuf>,
    /// First line of `config_info` (`GE-Proton9-20`, `9.0-4`...).
    pub proton_version: String,
}

/// Steam keeps it in the library the game is installed in; another library may hold a stale one from an older install.
pub fn prefix(locator: &SteamLocator, app_id: &str) -> Option<Prefix> {
    let steamapps_of_game = locator.install_dir(app_id).and_then(|dir| dir.parent()?.parent().map(Path::to_path_buf));
    let candidates: Vec<PathBuf> = steamapps_of_game
        .into_iter()
        .chain(locator.library_roots().into_iter().map(|root| root.join("steamapps")))
        .map(|apps| apps.join("compatdata").join(app_id))
        .filter(|dir| dir.join("pfx").is_dir())
        .collect();
    let compatdata = candidates.iter().find(|dir| dir.join("config_info").is_file()).or(candidates.first())?.clone();
    let info = fs::read_to_string(compatdata.join("config_info")).unwrap_or_default();
    let mut lines = info.lines();
    let proton_version = lines.next().unwrap_or("").trim().to_string();
    let proton = lines.next().and_then(proton_dir_of_fonts).filter(|d| d.join("proton").is_file());
    Some(Prefix { compatdata, proton, proton_version })
}

/// `<proton>/files/share/fonts/` (or `dist/` in old builds) → `<proton>`.
fn proton_dir_of_fonts(line: &str) -> Option<PathBuf> {
    let p = Path::new(line.trim().trim_end_matches('/'));
    let share = p.parent()?;
    (p.file_name()? == "fonts" && share.file_name()? == "share").then(|| share.parent()?.parent().map(Path::to_path_buf))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    #[test]
    fn windows_localconfig_keeps_its_bytes_around_the_launch_options() {
        let lf = include_str!("../tests/fixtures/windows-localconfig.vdf");
        for (fixture, eol) in [(lf.to_string(), "\n"), (lf.replace('\n', "\r\n"), "\r\n")] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("Steam");
            let user = "314512607";
            write(&localconfig_vdf(&root, user), &fixture);
            write(&root.join("config/loginusers.vdf"), include_str!("../tests/fixtures/windows-loginusers.vdf"));
            assert_eq!(pick_user(&root, None).as_deref(), Some(user));

            assert_eq!(read_launch_options(&root, user, "620").unwrap(), "-novid -console");
            assert_eq!(read_launch_options(&root, user, "1091500").unwrap(), "");
            write_launch_options(&root, user, "620", "-novid -dx11 +fps_max 144").unwrap();
            let once = fs::read_to_string(localconfig_vdf(&root, user)).unwrap();
            write_launch_options(&root, user, "1091500", "--launcher-skip -skipStartScreen").unwrap();
            assert_eq!(read_launch_options(&root, user, "620").unwrap(), "-novid -dx11 +fps_max 144");
            assert_eq!(read_launch_options(&root, user, "1091500").unwrap(), "--launcher-skip -skipStartScreen");
            let after = fs::read_to_string(localconfig_vdf(&root, user)).unwrap();
            let (head, _) = fixture.split_once("\"-novid -console\"").unwrap();
            assert!(after.starts_with(head));
            assert!(after.contains(&format!("\"LastPlayed\"\t\t\"1730000000\"{eol}")));
            assert!(after.contains(&format!("\"SteamUI.Beta\"\t\t\"0\"{eol}")));
            let backup = localconfig_vdf(&root, user).with_file_name("localconfig.vdf.heronite.bak");
            assert_eq!(fs::read_to_string(backup).unwrap(), once);
            write_launch_options(&root, user, "620", "").unwrap();
            assert_eq!(read_launch_options(&root, user, "620").unwrap(), "");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_flatpak_steam_does_not_get_the_native_ones_builds() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let (native, flatpak) = (home.join(".steam/root"), steam_roots::flatpak_steam_root(&home));
        for (steam, name) in [(&native, "GE-Native"), (&flatpak, "GE-Flatpak")] {
            let vdf = format!("\"compatibilitytools\" {{ \"compat_tools\" {{ \"{name}\" {{ \"install_path\" \".\" }} }} }}");
            write(&steam.join(format!("compatibilitytools.d/{name}/compatibilitytool.vdf")), &vdf);
        }
        let tools = |steam: &Path| -> Vec<String> {
            let locator =
                SteamLocator { home: home.clone(), steam_path: steam.to_path_buf(), system_roots: vec![], platform_roots: vec![] };
            compat_tools(&locator).into_iter().map(|t| t.name).filter(|n| n.starts_with("GE-")).collect()
        };
        assert_eq!(tools(&flatpak), ["GE-Flatpak"]);
        assert!(tools(&home.join(".local/share/Steam")).contains(&"GE-Native".to_string()));
    }

    #[test]
    fn unseen_tools_are_the_ones_steam_did_not_read_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let steam = dir.path().join("Steam");
        let vdf = |name: &str| format!("\"compatibilitytools\" {{ \"compat_tools\" {{ \"{name}\" {{ \"install_path\" \".\" }} }} }}");
        for name in ["old", "rewritten", "new"] {
            write(&steam.join(format!("compatibilitytools.d/{name}/compatibilitytool.vdf")), &vdf(name));
        }
        fs::create_dir_all(steam.join("ubuntu12_32")).unwrap();
        let locator = SteamLocator {
            home: dir.path().join("home"),
            steam_path: steam.clone(),
            system_roots: vec![],
            platform_roots: vec![steam.clone()],
        };
        let read = |name: &str| {
            format!(
                "[x] Processing local tool list at {}/ubuntu12_32/../compatibilitytools.d/{name}/compatibilitytool.vdf...\n",
                steam.display()
            )
        };
        let log = format!(
            "[x] Client version: 1\n{}[x] Client version: 2\n{}{}[x] Registering tool old, AppID 0\n",
            read("new"),
            read("old"),
            read("rewritten")
        );
        write(&steam.join("logs/compat_log.txt"), &log);
        let names = |tools: Vec<CompatTool>| tools.into_iter().map(|t| t.name).collect::<Vec<_>>();
        assert_eq!(names(unseen_tools(&locator, Some(std::time::UNIX_EPOCH))), ["new"]);
        write(&steam.join("logs/compat_log.txt"), "");
        assert_eq!(names(unseen_tools(&locator, Some(std::time::UNIX_EPOCH))).len(), 3);
        assert!(unseen_tools(&locator, None).is_empty());
    }
}
