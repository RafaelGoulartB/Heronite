//! GOG cloud storage. In gogdl 1.3, even a one-way save-sync can write the opposite side
//! when one folder is empty. Only ask gogdl for credentials. Inspect all locations as a unit.

mod storage;

use std::path::PathBuf;

use anyhow::{anyhow, bail, ensure, Context, Result};
use heronite_data::{game_config, json_store, DataPaths};
use heronite_i18n::tr;
use heronite_launch::cloud::{self, Game, Mode, Outcome, Request};
use heronite_launch::host::{run_mode, Os, RunMode};
use heronite_launch::settings::{load_game_settings, GlobalSettings};
use heronite_launch::{Probe, SystemProbe};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cmd::{manifest_file, Gogdl};
use crate::installed::{self, Installed};

/// Where GOG publishes per-game client settings (no authentication).
const REMOTE_CONFIG: &str = "https://remote-config.gog.com/components/galaxy_client/clients";
const COMPONENT_VERSION: &str = "2.0.45";
/// Name of the location GOG uses when a game lists none.
const DEFAULT_NAME: &str = "__default";
const DEFAULT_LOCATION: &str = "<?APPLICATION_DATA_LOCAL?>/GOG.com/Galaxy/Applications/{client}/Storage/Shared/Files";
/// Key in the game's settings with the resolved [`SaveLocation`]s.
pub const SETTINGS_KEY: &str = "gogSaves";
const TEMPLATES_KEY: &str = "gogSaveTemplates";

#[derive(Serialize, Deserialize)]
struct Mapping {
    client: String,
    locations: Vec<(String, String)>,
}

/// One synced folder: `name` is the cloud-side folder name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveLocation {
    pub name: String,
    /// Linux path inside the game's Wine prefix; a folder of this PC on Windows.
    pub location: String,
}

/// The game's id for GOG's client services: gogdl's manifest, else the `goggame-<id>.info` file in the install folder.
pub fn client_id(paths: &DataPaths, app_name: &str, install_path: &str) -> Option<String> {
    let from = |doc: Value| doc.get("clientId").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_string);
    json_store::read_value(&manifest_file(&paths.gogdl_config_dir(), app_name)).ok().and_then(from).or_else(|| {
        std::fs::read_to_string(heronite_launch::gog::info_file(install_path, app_name))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .and_then(from)
    })
}

fn installed_windows(paths: &DataPaths, app_name: &str) -> Option<Installed> {
    installed::get(paths, app_name).filter(|i| i.platform.eq_ignore_ascii_case("windows"))
}

/// Whether the game can have cloud saves: installed as the Windows build and its client id is known.
pub fn supported(paths: &DataPaths, app_name: &str) -> bool {
    installed_windows(paths, app_name).is_some_and(|i| client_id(paths, app_name, &i.install_path).is_some())
}

fn remote_config_url(client_id: &str) -> String {
    format!("{REMOTE_CONFIG}/{client_id}?component_version={COMPONENT_VERSION}")
}

/// Name and location template of each folder GOG lists for Windows; empty when the game has no cloud saves.
fn parse_remote(client_id: &str, doc: &Value) -> Result<Vec<(String, String)>> {
    let Some(storage) = doc.pointer("/content/Windows/cloudStorage") else { return Ok(Vec::new()) };
    ensure!(storage.is_object() && storage.get("enabled").is_none_or(Value::is_boolean), "Invalid GOG cloud configuration");
    if storage.get("enabled").and_then(Value::as_bool) == Some(false) {
        return Ok(Vec::new());
    }
    let Some(list) = storage.get("locations").filter(|v| !v.is_null()) else {
        ensure!(storage["enabled"] == true, "Incomplete GOG cloud configuration");
        return Ok(vec![(DEFAULT_NAME.to_string(), DEFAULT_LOCATION.replace("{client}", client_id))]);
    };
    let list = list.as_array().context("Invalid GOG save locations")?;
    if list.is_empty() {
        return Ok(vec![(DEFAULT_NAME.to_string(), DEFAULT_LOCATION.replace("{client}", client_id))]);
    }
    list.iter()
        .map(|entry| {
            let name = entry["name"].as_str().context("Missing GOG save location name")?;
            let template = entry["location"].as_str().context("Missing GOG save location")?;
            ensure!(cloud::valid_component(name), "Unsafe GOG save location");
            Ok((name.to_string(), template.to_string()))
        })
        .collect()
}

struct Folders<'a> {
    install: &'a str,
    prefix: Option<PathBuf>,
}

impl Folders<'_> {
    fn variable(&self, name: &str) -> Result<PathBuf> {
        use heronite_platform::dirs::WindowsFolder;
        let folder = match name {
            "INSTALL" => return Ok(PathBuf::from(self.install)),
            "APPLICATION_DATA_LOCAL" => WindowsFolder::LocalAppData,
            "APPLICATION_DATA_LOCAL_LOW" => WindowsFolder::LocalAppDataLow,
            "APPLICATION_DATA_ROAMING" => WindowsFolder::RoamingAppData,
            "SAVED_GAMES" => WindowsFolder::SavedGames,
            "DOCUMENTS" => WindowsFolder::Documents,
            _ => bail!("Unknown GOG save folder"),
        };
        heronite_launch::wine::folders::known(self.prefix.as_deref(), folder)
    }
}

/// A store template is a known Windows folder and a relative path. The variable itself
/// may point to a redirected Documents folder, but its suffix cannot escape through a link.
fn resolve_template(template: &str, folders: &Folders) -> Result<String> {
    let (variable, tail) = template.strip_prefix("<?").and_then(|s| s.split_once("?>")).context("Invalid GOG save location")?;
    let base = folders.variable(variable)?;
    let tail = tail.strip_prefix(['/', '\\']).context("Missing GOG save subfolder")?;
    let rel = tail.trim_end_matches(['/', '\\']).replace('\\', "/");
    let folder = cloud::checked_subfolder(&base, &rel)?;
    Ok(folder.to_str().context("Invalid GOG save path")?.to_owned())
}

/// A missing prefix cannot tell us which Windows user or redirected folder to use.
fn resolve_all(templates: &[(String, String)], install: &str, prefix: Option<PathBuf>) -> Result<Vec<SaveLocation>> {
    let folders = Folders { install, prefix };
    templates
        .iter()
        .map(|(name, template)| Ok(SaveLocation { name: name.clone(), location: resolve_template(template, &folders)? }))
        .collect()
}

fn resolve_locations(paths: &DataPaths, app_name: &str, game: &Installed, templates: &[(String, String)]) -> Result<Vec<SaveLocation>> {
    let list = if run_mode(Os::Windows) == RunMode::Native {
        resolve_all(templates, &game.install_path, None)
    } else {
        let settings = load_game_settings(paths, app_name, &GlobalSettings::load(paths), &SystemProbe);
        if settings.wine_prefix.is_empty() && !templates.is_empty() {
            bail!(tr!("This game has no Wine prefix yet; choose one in its Wine settings"));
        }
        let prefix = heronite_launch::wine::folders::prefix(&settings);
        resolve_all(templates, &game.install_path, Some(prefix))
    }
    .context(tr!("Check the save paths and folder permissions."))?;
    let labels: std::collections::BTreeSet<_> = list.iter().map(|l| l.name.to_lowercase()).collect();
    ensure!(labels.len() == list.len() && list.iter().all(|l| cloud::valid_component(&l.name)), "Ambiguous GOG locations");
    Ok(list)
}

/// Offline launch or recovery must never inherit absolute paths from another
/// prefix. Re-evaluate the last successful discovery for this installation.
pub fn stored_locations(paths: &DataPaths, app_name: &str) -> Option<Vec<SaveLocation>> {
    let settings = game_config::game_overrides(paths, app_name);
    let mapping: Mapping = serde_json::from_value(settings.get(TEMPLATES_KEY)?.clone()).ok()?;
    let game = installed_windows(paths, app_name)?;
    if mapping.client != client_id(paths, app_name, &game.install_path)? || mapping.locations.is_empty() {
        return None;
    }
    resolve_locations(paths, app_name, &game, &mapping.locations).ok()
}

fn fetch_remote(url: &str) -> Result<String> {
    let resp = crate::api::get(url, &[])?;
    if resp.status / 100 != 2 {
        bail!(tr!("GOG answered with HTTP {status}", status = resp.status));
    }
    Ok(resp.body)
}

/// The save folders of the game.
pub fn locations(paths: &DataPaths, app_name: &str) -> Result<Vec<SaveLocation>> {
    locations_with(paths, app_name, false, &fetch_remote)
}

/// Like [`locations`] but asks GOG again and replaces the stored list.
pub fn refresh_locations(paths: &DataPaths, app_name: &str) -> Result<Vec<SaveLocation>> {
    locations_with(paths, app_name, true, &fetch_remote)
}

fn locations_with(paths: &DataPaths, app_name: &str, force: bool, fetch: &dyn Fn(&str) -> Result<String>) -> Result<Vec<SaveLocation>> {
    if !force {
        if let Some(list) = stored_locations(paths, app_name) {
            return Ok(list);
        }
    }
    let game = installed_windows(paths, app_name).ok_or_else(|| anyhow!(tr!("{app} is not installed", app = app_name)))?;
    let client = client_id(paths, app_name, &game.install_path).ok_or_else(|| anyhow!(tr!("This game has no cloud saves")))?;
    ensure!(client.bytes().all(|b| b.is_ascii_digit()), "Invalid GOG client id");
    let body = fetch(&remote_config_url(&client))?;
    let doc: Value = serde_json::from_str(&body).context("invalid answer from GOG")?;
    let templates = parse_remote(&client, &doc)?;

    let list = resolve_locations(paths, app_name, &game, &templates)?;
    // Keep the compatible resolved paths and the actual store templates together.
    // An unavailable or disabled service must not erase the last recovery mapping.
    if !list.is_empty() {
        let cached = game_config::game_overrides(paths, app_name);
        let changes = [(SETTINGS_KEY.to_owned(), json!(list)), (TEMPLATES_KEY.to_owned(), json!(Mapping { client, locations: templates }))];
        if changes.iter().any(|(name, value)| cached.get(name) != Some(value)) {
            game_config::set_game_settings(paths, app_name, &SystemProbe.home(), &changes)?;
        }
    }
    Ok(list)
}

/// The legacy saveTimestamps document is deliberately not a common base. An unresolved
/// gogdl conflict also returned a timestamp and exit status zero.
pub fn sync(paths: &DataPaths, app: &str, request: &Request) -> Result<Outcome> {
    ensure!(cloud::valid_component(app) && app.bytes().all(|b| b.is_ascii_digit()), "Invalid game id");
    let game = installed_windows(paths, app).ok_or_else(|| anyhow!(tr!("{app} is not installed", app)))?;
    let client = client_id(paths, app, &game.install_path).ok_or_else(|| anyhow!(tr!("This game has no cloud saves")))?;
    let account = crate::user::account(paths).ok_or_else(|| anyhow!(tr!("You are not logged in to GOG")))?.user_id;
    let settings = load_game_settings(paths, app, &GlobalSettings::load(paths), &SystemProbe);
    let scope = cloud::fingerprint(&(&client, &game.install_path, &settings.wine_prefix, &settings.wine_version.kind))?;
    let list = if request.mode == Mode::Restore {
        stored_locations(paths, app).context(tr!("No protected save copy is available for these folders."))?
    } else {
        // Re-resolve against the active prefix, even if a previous prefix left paths in game settings.
        refresh_locations(paths, app)?
    };
    ensure!(!list.is_empty(), tr!("This game has no cloud saves"));
    let folders: cloud::Folders = list.iter().map(|l| (l.name.clone(), PathBuf::from(&l.location))).collect();
    ensure!(folders.len() == list.len(), "Duplicate GOG save location");
    let names = folders.keys().cloned().collect();
    // Compare the mapping itself during a transfer. Re-parsing a potentially
    // large Wine registry for every object is unnecessary once roots are pinned.
    let mapping = game_config::game_overrides(paths, app).remove(TEMPLATES_KEY).context("Missing GOG save mapping")?;
    ensure!(stored_locations(paths, app).as_ref() == Some(&list), "GOG save locations changed");
    let check = || {
        (request.check)()?;
        ensure!(
            crate::user::account(paths).is_some_and(|a| a.user_id == account)
                && installed_windows(paths, app).is_some_and(|current| current.install_path == game.install_path)
                && client_id(paths, app, &game.install_path).as_ref() == Some(&client)
                && game_config::game_overrides(paths, app).get(TEMPLATES_KEY) == Some(&mapping),
            "GOG account or save locations changed"
        );
        Ok(())
    };
    let request = Request { check: &check, ..*request };
    let saves = Game {
        paths,
        runner: "gog",
        app,
        account: &account,
        scope: &scope,
        folders,
        locations_current: &|| stored_locations(paths, app).as_ref() == Some(&list),
        include: &|_| true,
    };
    saves.run(&request, || {
        let gogdl = Gogdl::locate_or_install(paths)?;
        storage::Storage::connect(paths, &gogdl, app, &game.install_path, &client, &account, names)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::*;
    use std::path::Path;

    #[cfg(unix)]
    fn make_prefix(prefix: &Path, user: &str) {
        std::fs::create_dir_all(prefix).unwrap();
        let registry = format!(
            r#"[Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Shell Folders] 1234
"Local AppData"="C:\\users\\{user}\\AppData\\Local"
"AppData"="C:\\users\\{user}\\AppData\\Roaming"
"Personal"="C:\\users\\{user}\\Documents"
"{{4C5C32FF-BB9D-43B0-B5B4-2D72E54EAAA4}}"="C:\\users\\{user}\\Saved Games"
"{{A520A1A4-1780-4FF6-BD18-167343C5AF16}}"="C:\\users\\{user}\\AppData\\LocalLow"
"#
        );
        std::fs::write(prefix.join("user.reg"), registry).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn variables_resolve_inside_the_registered_wine_profile() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("pfx");
        let f = Folders { install: "/games/g", prefix: Some(prefix.clone()) };
        let r = |t: &str| PathBuf::from(resolve_template(t, &f).unwrap());
        assert_eq!(r("<?INSTALL?>\\saves\\slot1"), Path::new("/games/g/saves/slot1"));
        assert!(resolve_template("<?DOCUMENTS?>/save", &f).is_err());
        assert!(!prefix.exists());
        make_prefix(&prefix, "player");
        let user = prefix.join("drive_c/users/player");
        assert_eq!(r("<?APPLICATION_DATA_LOCAL?>\\Studio\\Game"), user.join("AppData/Local/Studio/Game"));
        assert_eq!(r("<?APPLICATION_DATA_ROAMING?>/Game"), user.join("AppData/Roaming/Game"));
        assert_eq!(r("<?APPLICATION_DATA_LOCAL_LOW?>\\X"), user.join("AppData/LocalLow/X"));
        assert_eq!(r("<?SAVED_GAMES?>/Game"), user.join("Saved Games/Game"));
        assert_eq!(r("<?DOCUMENTS?>\\My Games\\G"), user.join("Documents/My Games/G"));
        assert!(resolve_template("<?DOCUMENTS?>/a/../b//./c", &f).is_err());
        assert!(resolve_template("<?NOPE?>/x", &f).is_err());
        assert!(resolve_template("<?INSTALL", &f).is_err());
    }

    fn install(dir: &Path, paths: &DataPaths, platform: &str, client: Option<&str>) -> String {
        let game = dir.join("game");
        std::fs::create_dir_all(&game).unwrap();
        if let Some(c) = client {
            std::fs::write(game.join("goggame-42.info"), json!({"clientId": c}).to_string()).unwrap();
        }
        let mut entry = Installed::new("42");
        entry.platform = platform.into();
        entry.install_path = game.display().to_string();
        installed::upsert(paths, &entry).unwrap();
        game.display().to_string()
    }

    fn set_prefix(paths: &DataPaths, prefix: &Path, proton: bool) {
        let kind = if proton { "proton" } else { "wine" };
        game_config::set_game_setting(paths, "42", "/home/x", "winePrefix", json!(prefix.display().to_string())).unwrap();
        game_config::set_game_setting(paths, "42", "/home/x", "wineVersion", json!({"bin": "/w/bin/wine", "name": "W", "type": kind}))
            .unwrap();
    }

    const IN_INSTALL: &str =
        r#"{"content":{"Windows":{"cloudStorage":{"enabled":true,"locations":[{"name":"saves","location":"<?INSTALL?>\\Saves"}]}}}}"#;

    #[test]
    fn location_discovery_never_creates_an_empty_save_folder_or_accepts_a_partial_map() {
        let (dir, paths) = setup();
        let game = install(dir.path(), &paths, "windows", Some("777"));
        set_prefix(&paths, &dir.path().join("pfx"), true);
        let list = locations_with(&paths, "42", true, &|_| Ok(IN_INSTALL.to_owned())).unwrap();
        assert_eq!(list.len(), 1);
        let folder = Path::new(&game).join("Saves");
        assert_eq!(Path::new(&list[0].location), folder);
        assert!(!folder.exists());
        for invalid in ["<?INSTALL?>/../other", "<?INSTALL?>", "/absolute", "<?UNKNOWN?>/save", "<?INSTALL?>/a/../../x"] {
            let mut doc: Value = serde_json::from_str(IN_INSTALL).unwrap();
            doc["content"]["Windows"]["cloudStorage"]["locations"].as_array_mut().unwrap().push(json!({"name":"other","location":invalid}));
            assert!(locations_with(&paths, "42", true, &|_| Ok(doc.to_string())).is_err(), "{invalid}");
            assert_eq!(stored_locations(&paths, "42").unwrap(), list);
        }
    }

    #[cfg(unix)]
    #[test]
    fn documents_can_be_redirected_but_a_remote_subfolder_may_not_follow_a_link() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        make_prefix(&prefix, "player");
        let home = prefix.join("drive_c/users/player");
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir(&docs).unwrap();
        symlink(&docs, home.join("Documents")).unwrap();
        let folders = Folders { prefix: Some(prefix), install: "/games/g" };
        let template = "<?DOCUMENTS?>/studio/saves";
        assert!(resolve_template(template, &folders).is_ok());
        symlink(dir.path(), docs.join("studio")).unwrap();
        assert!(resolve_template(template, &folders).is_err());
        assert!(!dir.path().join("saves").exists());
    }

    #[cfg(unix)]
    #[test]
    fn active_prefix_and_runner_replace_the_cached_mapping_before_sync() {
        let (dir, paths) = setup();
        install(dir.path(), &paths, "windows", Some("777"));
        let fetch = |_: &str| Ok(IN_INSTALL.replace("INSTALL", "DOCUMENTS"));
        set_prefix(&paths, &dir.path().join("first"), false);
        make_prefix(&dir.path().join("first"), "old-player");
        let old = locations_with(&paths, "42", true, &fetch).unwrap();
        assert!(old[0].location.contains("/first/drive_c/users/old-player/"));
        set_prefix(&paths, &dir.path().join("second"), true);
        assert!(locations_with(&paths, "42", true, &fetch).is_err());
        assert!(stored_locations(&paths, "42").is_none(), "an uninitialised prefix cannot reuse the first user’s saves");
        make_prefix(&dir.path().join("second/pfx"), "steamuser");
        let offline = locations_with(&paths, "42", false, &|_| unreachable!()).unwrap();
        let new = locations_with(&paths, "42", true, &fetch).unwrap();
        assert_eq!(offline, new);
        assert!(new[0].location.contains("/second/pfx/drive_c/users/steamuser/"));
        assert_eq!(stored_locations(&paths, "42").unwrap(), new);
        make_prefix(&dir.path().join("second/pfx"), "new-player");
        let moved = stored_locations(&paths, "42").unwrap();
        assert!(moved[0].location.contains("/second/pfx/drive_c/users/new-player/"));
        make_prefix(&dir.path().join("second/pfx"), "steamuser");
        assert!(locations_with(&paths, "42", true, &|_| bail!("offline")).is_err());
        assert_eq!(stored_locations(&paths, "42").unwrap(), new);
        set_prefix(&paths, &dir.path().join("first"), false);
        assert_eq!(stored_locations(&paths, "42").unwrap(), old, "recover in the original prefix without a network request");
        install(dir.path(), &paths, "windows", Some("888"));
        assert!(stored_locations(&paths, "42").is_none(), "another GOG client needs its own mapping");
    }
}
