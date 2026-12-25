use anyhow::Result;
use serde_json::{Map, Value};

use crate::json_store::{self, INDENT_2};
use crate::paths::DataPaths;

pub type Settings = Map<String, Value>;

pub const SANDBOX_FILESYSTEM_KEY: &str = "heroniteSandboxFilesystem";

/// Sandbox options inherit individually. Older complete objects remain
/// explicit overrides, while an empty object inherits every option.
pub fn merge_sandbox(base: Option<&Value>, local: Option<&Value>) -> Option<Value> {
    let mut result = base.and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(local) = local.and_then(Value::as_object) {
        result.extend(local.clone());
    }
    (!result.is_empty()).then_some(Value::Object(result))
}

/// Applies local settings, including partial sandbox switches and an inherited filesystem policy.
pub fn apply_game_overrides(settings: &mut Settings, mut local: Settings) {
    let switches = merge_sandbox(settings.get("heroniteSandbox"), local.get("heroniteSandbox"));
    if local.get(SANDBOX_FILESYSTEM_KEY).is_some_and(Value::is_null) {
        local.remove(SANDBOX_FILESYSTEM_KEY);
    }
    settings.extend(local);
    if let Some(switches) = switches {
        settings.insert("heroniteSandbox".into(), switches);
    }
}

/// Default install folder of a new setup (`~/Games/Heronite`). On Windows
/// `<home>\Games\Heronite`, and the user's folder when `home` is empty
/// (Windows sets no `HOME` of its own).
pub fn default_install_dir(home: &str) -> String {
    #[cfg(windows)]
    {
        let home = Some(home.trim_end_matches(['/', '\\']))
            .filter(|h| !h.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(heronite_platform::dirs::home)
            .unwrap_or_default();
        home.join("Games").join("Heronite").to_string_lossy().into_owned()
    }
    #[cfg(not(windows))]
    unix_install_dir(home)
}

fn unix_install_dir(home: &str) -> String {
    format!("{}/Games/Heronite", home.trim_end_matches('/'))
}

/// `defaultWinePrefixDir` of a new setup (`~/Games/Heronite/Prefixes`).
pub fn default_wine_prefix_dir(home: &str) -> String {
    format!("{}/Prefixes", unix_install_dir(home))
}

pub fn shared_wine_prefix(home: &str) -> String {
    format!("{}/shared", default_wine_prefix_dir(home))
}

/// `GlobalConfigV0.getFactoryDefaults()` on Linux (not Flatpak). `wineVersion`
/// is left out: Heroic fills it with the first Wine it finds, which only the
/// Wine manager knows.
pub fn factory_defaults(home: &str) -> Settings {
    let home = home.trim_end_matches('/');
    let prefixes = default_wine_prefix_dir(home);
    // Heroic's literal, in its order; the path-like values are filled in below.
    let mut out: Settings = serde_json::from_str(FACTORY_JSON).expect("valid factory defaults");
    let set = |out: &mut Settings, k: &str, v: String| {
        out.insert(k.to_owned(), Value::String(v));
    };
    set(&mut out, "defaultInstallPath", default_install_dir(home));
    set(&mut out, "defaultSteamPath", format!("{home}/.steam/steam"));
    set(&mut out, "defaultWinePrefix", prefixes.clone());
    set(&mut out, "defaultWinePrefixDir", prefixes);
    set(&mut out, "winePrefix", shared_wine_prefix(home));
    out
}

const FACTORY_JSON: &str = r#"{
  "analyticsOptIn": false,
  "checkUpdatesInterval": 10,
  "enableUpdates": false,
  "addDesktopShortcuts": false,
  "addStartMenuShortcuts": false,
  "autoInstallDxvk": true,
  "autoInstallVkd3d": true,
  "autoInstallDxvkNvapi": true,
  "addSteamShortcuts": false,
  "preferSystemLibs": false,
  "checkForUpdatesOnStartup": true,
  "autoUpdateGames": false,
  "customWinePaths": [],
  "defaultInstallPath": "",
  "libraryTopSection": "disabled",
  "defaultSteamPath": "",
  "defaultWinePrefix": "",
  "defaultWinePrefixDir": "",
  "hideChangelogsOnStartup": false,
  "language": "en",
  "maxWorkers": 0,
  "minimizeOnLaunch": false,
  "nvidiaPrime": false,
  "enviromentOptions": [],
  "wrapperOptions": [],
  "showFps": false,
  "useGameMode": false,
  "wineCrossoverBottle": "Heroic",
  "winePrefix": "",
  "enableEsync": true,
  "enableFsync": true,
  "enableNtsync": true,
  "enableMsync": false,
  "enableWineWayland": false,
  "enableHDR": false,
  "enableWoW64": false,
  "eacRuntime": true,
  "gamepadRepeatDelay": 50,
  "gamepadInitialRepeatDelay": 300,
  "battlEyeRuntime": true,
  "framelessWindow": false,
  "hideWindowOnProtocolLaunch": false,
  "beforeLaunchScriptPath": "",
  "afterLaunchScriptPath": "",
  "disableUMU": false,
  "verboseLogs": true,
  "downloadProtonToSteam": false,
  "advertiseAvxForRosetta": false,
  "noTrayIcon": false,
  "showValveProton": false,
  "rememberPrefixPrograms": true,
  "steamGridDbApiKey": "",
  "disableGOGPresence": false
}"#;

/// `s` with a leading `~` (alone, or before `/` or `\`) replaced by `home`.
pub fn expand_tilde(s: &str, home: &str) -> String {
    match s.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("{home}{rest}"),
        _ => s.to_string(),
    }
}

/// Variables that turn NTSync on when set to `1`: how it was chosen before Sync had it.
pub const NTSYNC_VARS: [&str; 2] = ["PROTON_USE_NTSYNC", "WINENTSYNC"];

/// Whether the variables in `settings` turn NTSync on. It counts as the choice only while
/// `enableNtsync` is not saved.
pub fn ntsync_by_variable(settings: &Settings) -> bool {
    let text = |e: &Value, key: &str| e.get(key).and_then(Value::as_str).unwrap_or_default().trim_matches('"').to_string();
    let list = settings.get("enviromentOptions").and_then(Value::as_array);
    list.is_some_and(|l| l.iter().any(|e| NTSYNC_VARS.contains(&text(e, "key").as_str()) && text(e, "value") == "1"))
}

/// Whether the game's own file has a saved NTSync choice, not one implied by older settings.
pub fn has_saved_ntsync(paths: &DataPaths, app_name: &str) -> bool {
    let doc = json_store::read_value(&paths.game_config(app_name)).unwrap_or(Value::Null);
    doc.get(app_name).is_some_and(|section| section.get("enableNtsync").is_some())
}

/// `GlobalConfig.getSettings()`: factory defaults overlaid with the file's
/// `defaultSettings` (what the UI shows).
pub fn load_global(paths: &DataPaths, home: &str) -> Settings {
    let mut out = factory_defaults(home);
    let file = json_store::read_value(&paths.global_config()).unwrap_or(Value::Null);
    if let Some(Value::Object(saved)) = file.get("defaultSettings") {
        for (k, v) in saved {
            out.insert(k.clone(), v.clone());
        }
        if !saved.contains_key("enableNtsync") {
            let on = ntsync_by_variable(&out) || (out["enableFsync"] == true && out["enableEsync"] == true);
            out.insert("enableNtsync".into(), Value::Bool(on));
        }
    }
    // Old configs only have `defaultWinePrefix`.
    let missing_dir = saved_str(&out, "defaultWinePrefixDir").is_none();
    if missing_dir {
        if let Some(old) = saved_str(&out, "defaultWinePrefix") {
            out.insert("defaultWinePrefixDir".into(), Value::String(old));
        }
    }
    if let Some(prefix) = saved_str(&out, "winePrefix") {
        out.insert("winePrefix".into(), Value::String(expand_tilde(&prefix, home)));
    } else {
        out.insert("winePrefix".into(), Value::String(shared_wine_prefix(home)));
    }
    out
}

fn saved_str(m: &Settings, key: &str) -> Option<String> {
    match m.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

const INHERITED_KEYS: [&str; 25] = [
    "autoInstallDxvk",
    "autoInstallDxvkNvapi",
    "autoInstallVkd3d",
    "DXVKFpsCap",
    "preferSystemLibs",
    "autoSyncSaves",
    "enableEsync",
    "enableMsync",
    "enableFSR",
    "enableFsync",
    "enableNtsync",
    "enableWineWayland",
    "enableHDR",
    "enableWoW64",
    "enableDXVKFpsLimit",
    "maxSharpness",
    "launcherArgs",
    "nvidiaPrime",
    "offlineMode",
    "enviromentOptions",
    "wrapperOptions",
    "savesPath",
    "showFps",
    "showMangohud",
    "targetExe",
];
const INHERITED_KEYS_2: [&str; 5] = ["useGameMode", "battlEyeRuntime", "eacRuntime", "beforeLaunchScriptPath", "afterLaunchScriptPath"];
// `heroniteSharedFolders` ("Folders visible to Proton"),
// `heroniteMangohudFpsLimit`, `heroniteFpsLimit*` (the FPS limit),
// `heroniteMangohudHidden` (MangoHud starts hidden),
// `heroniteLsfg*` and `heroniteMako*` (frame generation), `heroniteGpu*` (the graphics card
// settings, `heronite_launch::gpu`), `heronitePreferSdl` and
// `heroniteKeepAwake` are Heronite's. A game's `heroniteUmuId` is its own and
// never inherited.
const INHERITED_KEYS_3: [&str; 45] = [
    "gamescope",
    "verboseLogs",
    "advertiseAvxForRosetta",
    "heroniteSharedFolders",
    "heroniteMangohudFpsLimit",
    "heroniteMangohudHidden",
    "heroniteFpsLimit",
    "heroniteFpsLimitMethod",
    "heroniteFpsLimitSmooth",
    "heroniteFpsLimitNoFocus",
    "heroniteLsfg",
    "heroniteLsfgMultiplier",
    "heroniteLsfgFlowScale",
    "heroniteLsfgPerformance",
    "heroniteLsfgHdr",
    "heroniteLsfgProfile",
    "heroniteMako",
    "heroniteMakoAdaptive",
    "heroniteMakoMultiplier",
    "heroniteMakoTargetFps",
    "heroniteMakoMaxMultiplier",
    "heroniteMakoQuality",
    "heroniteMakoFlowScale",
    "heroniteMakoHdr",
    "heroniteMakoOverlay",
    "heronitePreferSdl",
    "heroniteKeepAwake",
    "heroniteSandbox",
    SANDBOX_FILESYSTEM_KEY,
    "heroniteGpuDevice",
    "heroniteGpuSmoothMotion",
    "heroniteGpuReflex",
    "heroniteGpuShaderCache",
    "heroniteGpuDlssUpgrade",
    "heroniteGpuDlssPreset",
    "heroniteGpuDlssIndicator",
    "heroniteGpuFsr4Upgrade",
    "heroniteGpuFsr4Indicator",
    "heroniteGpuXessUpgrade",
    "heroniteGpuAntiLag",
    "heroniteGpuGlthread",
    "heroniteGpuVsync",
    "heroniteGpuVendor",
    "heroniteGpuVram",
    "heroniteGpuPreference",
];

/// The defaults of `GameConfigV0.getSettings()` before the game's own section
/// is laid over them. `is_new_file`: the game has no config file yet
/// (`disableUMU: false` is only set then).
pub fn default_game_settings(global: &Settings, is_new_file: bool, home: &str) -> Settings {
    let mut out = Settings::new();
    let copy = |out: &mut Settings, key: &str| {
        if let Some(v) = global.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    };
    for k in INHERITED_KEYS {
        copy(&mut out, k);
    }
    for k in INHERITED_KEYS_2 {
        copy(&mut out, k);
        if k == "eacRuntime" {
            out.insert("language".into(), Value::String(String::new()));
        }
    }
    for k in INHERITED_KEYS_3 {
        copy(&mut out, k);
    }
    out.insert("enableQuickSavesMenu".into(), Value::Bool(false));
    out.insert("steamRuntime".into(), Value::Bool(false));
    if is_new_file {
        out.insert("disableUMU".into(), Value::Bool(false));
    }
    if let Some(v) = global.get("wineVersion") {
        out.insert("wineVersion".into(), v.clone());
    }
    let prefix = saved_str(global, "winePrefix").unwrap_or_else(|| shared_wine_prefix(home));
    out.insert("winePrefix".into(), Value::String(prefix));
    out
}

fn read_game_section(paths: &DataPaths, app_name: &str) -> (bool, Settings) {
    let path = paths.game_config(app_name);
    let existed = path.exists();
    let doc = json_store::read_value(&path).unwrap_or(Value::Null);
    let mut section = match doc.get(app_name) {
        Some(Value::Object(o)) => o.clone(),
        _ => Settings::new(),
    };
    // Resolve the legacy choice before either the settings panel or launch merges global defaults.
    if ntsync_by_variable(&section) {
        section.entry("enableNtsync").or_insert(Value::Bool(true));
    } else if let Some(fsync) = section.get("enableFsync").and_then(Value::as_bool) {
        let auto = fsync && section.get("enableEsync") != Some(&Value::Bool(false));
        section.entry("enableNtsync").or_insert(Value::Bool(auto));
    }
    (existed, section)
}

/// Effective settings of a game: global defaults overlaid with the game's
/// section (`GameConfigV0.getSettings()`).
pub fn load_game(paths: &DataPaths, app_name: &str, home: &str) -> Settings {
    let global = load_global(paths, home);
    let (existed, section) = read_game_section(paths, app_name);
    let mut out = default_game_settings(&global, !existed, home);
    apply_game_overrides(&mut out, section);
    if let Some(Value::String(p)) = out.get("winePrefix") {
        let fixed = expand_tilde(p, home);
        out.insert("winePrefix".into(), Value::String(fixed));
    }
    out
}

/// The game's own overrides, including the Sync choice implied by older files.
pub fn game_overrides(paths: &DataPaths, app_name: &str) -> Settings {
    read_game_section(paths, app_name).1
}

/// `GameConfig.setSetting` for one or more keys of one game.
pub fn set_game_settings(paths: &DataPaths, app_name: &str, home: &str, changes: &[(String, Value)]) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let path = paths.game_config(app_name);
    let new_file_defaults = if path.exists() {
        None
    } else {
        let mut defaults = default_game_settings(&load_global(paths, home), true, home);
        defaults.remove("heroniteSandbox");
        defaults.remove(SANDBOX_FILESYSTEM_KEY);
        Some(defaults)
    };
    json_store::update_value_indented(&path, INDENT_2, |doc| {
        let obj = doc.as_object_mut().expect("update_value gives an object or replaces it");
        if obj.is_empty() {
            // New file: Heroic writes the whole effective configuration.
            obj.insert(app_name.to_owned(), Value::Object(new_file_defaults.unwrap_or_default()));
            obj.insert("version".into(), Value::String("v0".into()));
            obj.insert("explicit".into(), Value::Bool(true));
        }
        if !matches!(obj.get(app_name), Some(Value::Object(_))) {
            obj.insert(app_name.to_owned(), Value::Object(Settings::new()));
        }
        if !obj.contains_key("version") {
            obj.insert("version".into(), Value::String("v0".into()));
        }
        let Some(Value::Object(section)) = obj.get_mut(app_name) else { unreachable!() };
        for (k, v) in changes {
            if k == SANDBOX_FILESYSTEM_KEY && v.is_null() {
                section.remove(k);
            } else {
                section.insert(k.clone(), v.clone());
            }
        }
        Ok(())
    })
}

/// An emulated game that became an executable game: the emulator's
/// arguments the import copied into the game's `launcherArgs` (`-batch
/// "{InstallDir}/game.cue"`...) would be passed to the new program. Clears
/// them when they are still `emulator_args`; arguments the user changed stay.
pub fn forget_emulator_args(paths: &DataPaths, app_name: &str, emulator_args: &str) -> Result<()> {
    let path = paths.game_config(app_name);
    if emulator_args.trim().is_empty() || !path.exists() {
        return Ok(());
    }
    if read_game_section(paths, app_name).1.get("launcherArgs").and_then(Value::as_str) != Some(emulator_args) {
        return Ok(());
    }
    json_store::update_value_indented(&path, INDENT_2, |doc| {
        if let Some(Value::Object(section)) = doc.get_mut(app_name) {
            section.insert("launcherArgs".into(), Value::String(String::new()));
        }
        Ok(())
    })
}

/// [`set_game_settings`] for a single key.
pub fn set_game_setting(paths: &DataPaths, app_name: &str, home: &str, key: &str, value: Value) -> Result<()> {
    set_game_settings(paths, app_name, home, &[(key.to_owned(), value)])
}

/// `GlobalConfig.setSetting` for one or more keys.
pub fn set_global_settings(paths: &DataPaths, home: &str, changes: &[(String, Value)]) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    json_store::update_value_indented(&paths.global_config(), INDENT_2, |doc| {
        let obj = doc.as_object_mut().expect("object");
        if !matches!(obj.get("defaultSettings"), Some(Value::Object(_))) {
            obj.insert("defaultSettings".into(), Value::Object(factory_defaults(home)));
        }
        if !obj.contains_key("version") {
            obj.insert("version".into(), Value::String("v0".into()));
        }
        let Some(Value::Object(section)) = obj.get_mut("defaultSettings") else { unreachable!() };
        for (k, v) in changes {
            section.insert(k.clone(), v.clone());
        }
        Ok(())
    })?;
    // A copy lives in the electron-store config too (Heroic's layout).
    let store = paths.store_config();
    if store.exists() {
        json_store::update_value(&store, |doc| {
            if let Some(Value::Object(copy)) = doc.get_mut("settings") {
                for (k, v) in changes {
                    copy.insert(k.clone(), v.clone());
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// [`set_global_settings`] for a single key.
pub fn set_global_setting(paths: &DataPaths, home: &str, key: &str, value: Value) -> Result<()> {
    set_global_settings(paths, home, &[(key.to_owned(), value)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn setup() -> (tempfile::TempDir, DataPaths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        fs::create_dir_all(paths.games_config_dir()).unwrap();
        (dir, paths)
    }

    const GLOBAL: &str = "{\n  \"defaultSettings\": {\n    \"useGameMode\": true,\n    \"winePrefix\": \"~/pfx\",\n    \"wineVersion\": {\n      \"bin\": \"/w/wine\",\n      \"name\": \"W\",\n      \"type\": \"wine\"\n    },\n    \"zzCustom\": [\n      1,\n      2\n    ]\n  },\n  \"version\": \"v0\"\n}";

    #[test]
    fn legacy_game_sync_takes_precedence_over_global_ntsync() {
        let (_d, paths) = setup();
        for fsync in [true, false] {
            set_global_setting(&paths, "/home/u", "enableNtsync", json!(!fsync)).unwrap();
            let game = json!({"g": {"enableFsync": fsync, "enableEsync": true}});
            fs::write(paths.game_config("g"), game.to_string()).unwrap();
            assert_eq!(load_game(&paths, "g", "/home/u")["enableNtsync"], fsync);
            assert_eq!(game_overrides(&paths, "g")["enableNtsync"], fsync);
            assert_eq!(load_game(&paths, "other", "/home/u")["enableNtsync"], !fsync);
        }
    }

    #[test]
    fn inherited_sync_defaults_to_auto_and_preserves_legacy_fsync_only() {
        let (_d, paths) = setup();
        let global = load_global(&paths, "/home/u");
        assert_eq!(factory_defaults("/home/u")["enableNtsync"], true);
        assert_eq!(default_game_settings(&global, false, "/home/u")["enableNtsync"], true);
        let sync = json!({"enableFsync": true, "enableEsync": false});
        fs::write(paths.game_config("g"), json!({"g": sync}).to_string()).unwrap();
        assert_eq!(load_game(&paths, "g", "/home/u")["enableNtsync"], false);
        fs::write(paths.global_config(), json!({"defaultSettings": sync}).to_string()).unwrap();
        assert_eq!(load_global(&paths, "/home/u")["enableNtsync"], false);
    }

    #[test]
    fn a_variable_that_turns_ntsync_on_is_the_choice_until_one_is_saved() {
        let (_d, paths) = setup();
        for (var, value, on) in [("PROTON_USE_NTSYNC", "1", true), ("WINENTSYNC", "1", true), ("WINENTSYNC", "0", false), ("A", "1", false)]
        {
            let env = json!([{"key": var, "value": value}]);
            for esync in [true, false] {
                let mut s = json!({"enableFsync": false, "enableEsync": esync, "enviromentOptions": env});
                fs::write(paths.global_config(), json!({"defaultSettings": s}).to_string()).unwrap();
                assert_eq!(load_global(&paths, "/home/u")["enableNtsync"], on, "{var}={value}");
                fs::write(paths.global_config(), r#"{"defaultSettings": {"enableNtsync": false}}"#).unwrap();
                fs::write(paths.game_config("g"), json!({"g": s}).to_string()).unwrap();
                assert_eq!(load_game(&paths, "g", "/home/u")["enableNtsync"], on, "{var}={value}");
                assert!(!has_saved_ntsync(&paths, "g"));

                s["enableNtsync"] = json!(false);
                fs::write(paths.global_config(), json!({"defaultSettings": s}).to_string()).unwrap();
                assert_eq!(load_global(&paths, "/home/u")["enableNtsync"], false);
                fs::write(paths.game_config("g"), json!({"g": s}).to_string()).unwrap();
                assert_eq!(game_overrides(&paths, "g")["enableNtsync"], false);
                assert!(has_saved_ntsync(&paths, "g"));
            }
        }
    }

    #[test]
    fn global_load_merges_factory_defaults_and_expands_tilde() {
        let (_d, paths) = setup();
        fs::write(paths.global_config(), GLOBAL).unwrap();
        let g = load_global(&paths, "/home/u");
        assert_eq!(g["useGameMode"], true);
        assert_eq!(g["winePrefix"], "/home/u/pfx");
        assert_eq!(g["enableFsync"], true); // factory default
        assert_eq!(g["defaultInstallPath"], default_install_dir("/home/u"));
        #[cfg(not(windows))]
        assert_eq!(g["defaultInstallPath"], "/home/u/Games/Heronite");
        assert_eq!(g["wineVersion"]["name"], "W");
        let (_d2, empty) = setup();
        let g = load_global(&empty, "/home/u");
        assert_eq!(g["winePrefix"], "/home/u/Games/Heronite/Prefixes/shared");
        assert!(g.get("wineVersion").is_none());
    }

    #[test]
    fn global_write_keeps_everything_else_byte_identical() {
        let (_d, paths) = setup();
        fs::write(paths.global_config(), GLOBAL).unwrap();
        set_global_setting(&paths, "/home/u", "useGameMode", json!(false)).unwrap();
        let text = fs::read_to_string(paths.global_config()).unwrap();
        assert_eq!(text, GLOBAL.replace("\"useGameMode\": true", "\"useGameMode\": false"));
        set_global_setting(&paths, "/home/u", "maxWorkers", json!(4)).unwrap();
        let text = fs::read_to_string(paths.global_config()).unwrap();
        assert!(text.contains("    ],\n    \"maxWorkers\": 4\n  },\n  \"version\": \"v0\"\n}"), "{text}");
        assert!(!text.ends_with('\n'));
    }

    #[test]
    fn global_write_mirrors_into_the_electron_store_copy() {
        let (_d, paths) = setup();
        fs::write(paths.global_config(), GLOBAL).unwrap();
        fs::create_dir_all(paths.store_config().parent().unwrap()).unwrap();
        let store = "{\n\t\"language\": \"en\",\n\t\"settings\": {\n\t\t\"maxWorkers\": 0\n\t}\n}";
        fs::write(paths.store_config(), store).unwrap();
        set_global_setting(&paths, "/home/u", "maxWorkers", json!(6)).unwrap();
        let text = fs::read_to_string(paths.store_config()).unwrap();
        assert_eq!(text, store.replace("\"maxWorkers\": 0", "\"maxWorkers\": 6"));
        let before = fs::read_to_string(paths.store_config()).unwrap();
        fs::write(paths.store_config(), "{\n\t\"language\": \"en\"\n}").unwrap();
        set_global_setting(&paths, "/home/u", "maxWorkers", json!(7)).unwrap();
        assert_eq!(fs::read_to_string(paths.store_config()).unwrap(), "{\n\t\"language\": \"en\"\n}");
        drop(before);
    }

    #[test]
    fn new_game_file_gets_defaults_then_the_change() {
        let (_d, paths) = setup();
        fs::write(paths.global_config(), GLOBAL).unwrap();
        set_game_setting(&paths, "g1", "/home/u", "launcherArgs", json!("-windowed")).unwrap();
        let text = fs::read_to_string(paths.game_config("g1")).unwrap();
        assert!(text.starts_with("{\n  \"g1\": {\n    "), "{text}");
        assert!(text.ends_with("  },\n  \"version\": \"v0\",\n  \"explicit\": true\n}"), "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["g1"]["launcherArgs"], "-windowed");
        assert_eq!(v["g1"]["useGameMode"], true); // inherited from the defaults
        assert_eq!(v["g1"]["disableUMU"], false);
        assert_eq!(v["g1"]["winePrefix"], "/home/u/pfx");
        assert_eq!(v["g1"]["wineVersion"]["bin"], "/w/wine");
        assert!(v["g1"].get("zzCustom").is_none());
    }

    #[test]
    fn existing_game_file_changes_only_the_key() {
        let (_d, paths) = setup();
        let original = "{\n  \"g2\": {\n    \"useGameMode\": false,\n    \"custom\": {\n      \"a\": [\n        1\n      ]\n    },\n    \"winePrefix\": \"/mine\"\n  },\n  \"version\": \"v0\",\n  \"explicit\": true\n}";
        fs::write(paths.game_config("g2"), original).unwrap();
        set_game_setting(&paths, "g2", "/h", "useGameMode", json!(true)).unwrap();
        let text = fs::read_to_string(paths.game_config("g2")).unwrap();
        assert_eq!(text, original.replace("\"useGameMode\": false", "\"useGameMode\": true"));
        set_game_setting(&paths, "g2", "/h", "verboseLogs", json!(false)).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(paths.game_config("g2")).unwrap()).unwrap();
        assert_eq!(v["g2"]["verboseLogs"], false);
        assert_eq!(v["g2"]["custom"]["a"][0], 1);
        assert_eq!(v["explicit"], true);
        let keys: Vec<_> = v["g2"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["useGameMode", "custom", "winePrefix", "verboseLogs"]);
        assert!(!paths.game_config("g3").exists());
    }
}
