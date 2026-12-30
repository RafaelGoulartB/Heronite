//! Resolve Epic's folder template without running a command that can mutate installed.json.
//! In particular, a cached save_path can belong to an old Wine prefix or another account.

use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use heronite_data::{json_store, DataPaths};
use heronite_i18n::tr;
use heronite_launch::cloud;
use heronite_launch::host::{run_mode, Os, RunMode};
use heronite_launch::settings::{load_game_settings, GameSettings, GlobalSettings};
use heronite_launch::wine::folders::{known, prefix};
use heronite_launch::SystemProbe;
use heronite_platform::dirs::{self, WindowsFolder};

/// The last result the settings panel put in savesPath. A different path is a manual override.
pub const DETECTED_PATH: &str = "epicDetectedSavesPath";

fn was_detected(paths: &DataPaths, app: &str, path: &str) -> bool {
    !path.is_empty() && heronite_data::game_config::game_overrides(paths, app).get(DETECTED_PATH).and_then(|p| p.as_str()) == Some(path)
}

pub(super) fn follows_template(paths: &DataPaths, app: &str, path: &str) -> Result<bool> {
    let active = detect_path(paths, app).is_ok_and(|p| p.as_deref() == Some(path));
    ensure!(
        active || !was_detected(paths, app, path),
        tr!("The detected save folder changed. Detect it again or choose a folder in game settings.")
    );
    Ok(active)
}

pub(super) fn check_prefix(root: &Path, settings: &GameSettings) -> Result<()> {
    if run_mode(Os::Windows) == RunMode::Native {
        return Ok(());
    }
    if let Some(drive) = root.ancestors().find(|p| p.file_name().is_some_and(|n| n == "drive_c")) {
        let expected = prefix(settings).join("drive_c");
        ensure!(
            expected.is_absolute()
                && (drive == expected || drive.canonicalize().is_ok_and(|p| expected.canonicalize().is_ok_and(|e| e == p))),
            tr!("The save folder could not be detected; set it in the game settings")
        );
    }
    Ok(())
}

/// A saved, previously detected path may be for a different Epic login.
/// Respect custom folders, but never transfer another Epic id's directory.
pub(super) fn check_account(root: &Path, attrs: &serde_json::Value, account: &str) -> Result<()> {
    let template = attrs["CloudSaveFolder"]["value"].as_str().unwrap_or_default();
    for (part, actual) in template.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).zip(root.iter().rev()) {
        if part.eq_ignore_ascii_case("{epicid}") {
            let id = actual.to_str().context("Invalid Epic save path")?;
            let account_folder = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
            ensure!(
                !account_folder || id.eq_ignore_ascii_case(account),
                tr!("This folder belongs to another Epic account. Detect the save folder again in game settings.")
            );
        }
    }
    Ok(())
}

/// For a launch without an online preflight. A stale folder from another prefix
/// cannot be used to rule out a partial installation in the current prefix.
pub fn launch_path(paths: &DataPaths, app: &str, account: Option<&str>) -> Option<String> {
    let settings = load_game_settings(paths, app, &GlobalSettings::load(paths), &SystemProbe);
    if was_detected(paths, app, &settings.saves_path) {
        return detect_path(paths, app).ok()?;
    }
    let root = Path::new(&settings.saves_path);
    if root.is_absolute() && check_prefix(root, &settings).is_ok() {
        let stale = account.is_some_and(|id| super::metadata(paths, app).is_ok_and(|attrs| check_account(root, &attrs, id).is_err()));
        if !stale {
            return Some(settings.saves_path);
        }
    }
    detect_path(paths, app).ok()?
}

fn resolve(paths: &DataPaths, app: &str, settings: &GameSettings, template: &str) -> Result<PathBuf> {
    let template = template.replace('\\', "/");
    let (var, suffix) = template.split_once('/').context("Missing Epic save subfolder")?;
    let mut suffix = suffix.trim_end_matches('/');
    let base = if var.eq_ignore_ascii_case("{installdir}") {
        let installed = json_store::read_value(&paths.legendary_config_dir().join("installed.json"))?;
        PathBuf::from(installed[app]["install_path"].as_str().context("Missing Epic install location")?)
    } else {
        let native = run_mode(Os::Windows) == RunMode::Native;
        let wine = (!native).then(|| prefix(settings));
        let get = |folder| known(wine.as_deref(), folder);
        match var.to_ascii_lowercase().as_str() {
            "{appdata}" => {
                // Some Epic templates express these known folders relative to Local.
                // Resolve the two specific aliases instead of accepting arbitrary '..'.
                let mut parts = suffix.splitn(3, '/');
                match (parts.next(), parts.next(), parts.next()) {
                    (Some(".."), Some(name), Some(tail)) if name.eq_ignore_ascii_case("LocalLow") => {
                        suffix = tail;
                        get(WindowsFolder::LocalAppDataLow)?
                    }
                    (Some(".."), Some(name), Some(tail)) if name.eq_ignore_ascii_case("Roaming") => {
                        suffix = tail;
                        get(WindowsFolder::RoamingAppData)?
                    }
                    _ => get(WindowsFolder::LocalAppData)?,
                }
            }
            "{userdir}" => get(WindowsFolder::Documents)?,
            "{usersavedgames}" => get(WindowsFolder::SavedGames)?,
            "{userprofile}" if native => dirs::home().context("Missing Windows profile")?,
            "{userprofile}" => {
                let local = get(WindowsFolder::LocalAppData)?;
                ensure!(local.ends_with("AppData/Local"), "Unknown Wine profile");
                local.parent().and_then(Path::parent).context("Missing Wine profile")?.to_owned()
            }
            _ => bail!("Unknown Epic save folder"),
        }
    };
    let mut parts = Vec::new();
    for part in suffix.split('/') {
        if part.eq_ignore_ascii_case("{epicid}") {
            let account = crate::user::read_user_info(paths).context("Missing Epic account")?.account_id;
            ensure!(cloud::valid_component(&account), "Invalid Epic account");
            parts.push(account);
        } else {
            ensure!(!part.contains(['{', '}']), "Unknown Epic path variable");
            parts.push(part.to_owned());
        }
    }
    cloud::checked_subfolder(&base, &parts.join("/"))
}

/// Always re-read the game's metadata and the active Wine registry. This is a
/// read-only operation, including when the game has never created any saves.
pub fn detect_path(paths: &DataPaths, app: &str) -> Result<Option<String>> {
    ensure!(cloud::valid_component(app), "Invalid game id");
    let attrs = super::metadata(paths, app)?;
    let template = attrs["CloudSaveFolder"]["value"].as_str().context("Missing Epic save folder")?;
    let settings = load_game_settings(paths, app, &GlobalSettings::load(paths), &SystemProbe);
    if run_mode(Os::Windows) != RunMode::Native
        && !template.split(['/', '\\']).next().is_some_and(|var| var.eq_ignore_ascii_case("{installdir}"))
    {
        let root = prefix(&settings);
        ensure!(
            root.is_absolute() && root.join("user.reg").is_file(),
            tr!("The Wine prefix of this game does not exist yet; launch the game once or set the save folder by hand")
        );
    }
    let path =
        resolve(paths, app, &settings, template).context(tr!("The save folder could not be detected; set it in the game settings"))?;
    check_prefix(&path, &settings)?;
    Ok(Some(path.to_str().context("Invalid Epic save path")?.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn detection_uses_the_active_wine_user_and_does_not_mutate_the_cached_path() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        fs::create_dir_all(crate::library::metadata_dir(&paths)).unwrap();
        let installed = paths.legendary_config_dir().join("installed.json");
        let old = r#"{"A":{"save_path":"/old/drive_c/Saves"}}"#;
        fs::write(&installed, old).unwrap();
        fs::write(paths.legendary_config_dir().join("user.json"), r#"{"account_id":"player"}"#).unwrap();
        fs::write(
            crate::library::metadata_dir(&paths).join("A.json"),
            r#"{"metadata":{"customAttributes":{"CloudSaveFolder":{"value":"{AppData}\\Game\\{EpicId}"}}}}"#,
        )
        .unwrap();
        for id in ["first", "second"] {
            let root = dir.path().join(id);
            let user = root.join("drive_c/users/player/AppData/Local");
            fs::create_dir_all(user.join("GAME")).unwrap();
            fs::write(
                root.join("user.reg"),
                r#"[Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Shell Folders] 1234
"Local AppData"="C:\\users\\player\\AppData\\Local"
"AppData"="C:\\users\\player\\AppData\\Roaming"
"#,
            )
            .unwrap();
            let set = |key: &str, value| heronite_data::game_config::set_game_setting(&paths, "A", "/home/test", key, value).unwrap();
            set("winePrefix", serde_json::json!(root));
            set("wineVersion", serde_json::json!({"type":"wine","name":"Wine","bin":"/path/wine"}));
            let path = detect_path(&paths, "A").unwrap().unwrap();
            assert_eq!(Path::new(&path), user.join("GAME/player"));
            set("savesPath", serde_json::json!("/old/drive_c/Saves"));
            assert_eq!(launch_path(&paths, "A", Some("player")).as_deref(), Some(path.as_str()));
            assert!(!Path::new(&path).exists());
            let linked = dir.path().join(format!("link-{id}"));
            std::os::unix::fs::symlink(&root, &linked).unwrap();
            let mut settings = load_game_settings(&paths, "A", &GlobalSettings::load(&paths), &SystemProbe);
            settings.wine_prefix = linked.to_string_lossy().into_owned();
            check_prefix(Path::new(&path), &settings).unwrap();
            assert!(check_prefix(Path::new("/old/drive_c/Saves"), &settings).is_err());
            assert!(resolve(&paths, "A", &settings, "{AppData}/../../bad").is_err());
            assert!(resolve(&paths, "A", &settings, "{AppData}/../Roaming/Game").unwrap().ends_with("AppData/Roaming/Game"));
            set("savesPath", serde_json::json!(path));
            set(DETECTED_PATH, serde_json::json!(path));
            assert!(follows_template(&paths, "A", &path).unwrap());
            let registry = root.join("user.reg");
            fs::write(&registry, fs::read_to_string(&registry).unwrap().replace("player", "new-player")).unwrap();
            let moved = detect_path(&paths, "A").unwrap().unwrap();
            assert!(moved.ends_with("/users/new-player/AppData/Local/Game/player"));
            assert!(follows_template(&paths, "A", &path).is_err());
            assert_eq!(launch_path(&paths, "A", Some("player")), Some(moved));
            let manual = dir.path().join("custom").display().to_string();
            set("savesPath", serde_json::json!(manual));
            assert!(!follows_template(&paths, "A", &manual).unwrap());
            assert_eq!(launch_path(&paths, "A", Some("player")), Some(manual));
        }
        assert_eq!(fs::read_to_string(&installed).unwrap(), old);
    }

    #[test]
    fn a_folder_detected_for_another_epic_id_cannot_cross_accounts() {
        let attrs = serde_json::json!({"CloudSaveFolder":{"value":"{UserDir}\\Game\\{EpicId}\\Slot\\"}});
        let account = "1234567890abcdef1234567890abcdef";
        let previous = "aaaaa88888abcdefaaaaa88888abcdef";
        let slot = |id| Path::new("/Game").join(id).join("Slot");
        assert!(check_account(&slot(previous), &attrs, account).is_err());
        check_account(&slot(account), &attrs, account).unwrap();
        check_account(&slot("custom"), &attrs, account).unwrap();
    }
}
