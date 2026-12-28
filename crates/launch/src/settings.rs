//! Effective per-game settings: Heroic's global defaults (`config.json` -> `defaultSettings`)
//! overlaid with `GamesConfig/<appName>.json[<appName>]`, like `GameConfigV0.getSettings()`.

use heronite_data::DataPaths;
use serde_json::{Map, Value};

use crate::probe::Probe;

pub type JsonMap = Map<String, Value>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WineVersion {
    pub bin: String,
    pub name: String,
    /// 'wine' | 'proton' | 'crossover' | 'toolkit'
    pub kind: String,
    pub wineserver: Option<String>,
    pub lib: Option<String>,
    pub lib32: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wrapper {
    pub exe: String,
    pub args: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gamescope {
    pub enable_upscaling: bool,
    pub enable_force_grab_cursor: bool,
    pub window_type: String,
    pub game_width: String,
    pub game_height: String,
    pub upscale_width: String,
    pub upscale_height: String,
    pub upscale_method: String,
    /// `enableHdr`: HDR output (`--hdr-enabled`).
    pub enable_hdr: bool,
    /// `sharpness`: FSR's or NIS's, `0` (sharpest) to `20`; empty: gamescope's.
    pub sharpness: String,
    pub additional_options: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameSettings {
    /// Set only when resolving an Xbox PC game. Never read from a config file.
    pub xodus: bool,
    pub wine_version: WineVersion,
    pub wine_prefix: String,
    /// `enviromentOptions` (sic), in order.
    pub env_options: Vec<(String, String)>,
    /// `heroniteSharedFolders`: folders the Steam runtime container mounts.
    pub shared_folders: Vec<String>,
    /// `heroniteCompanions`: programs run alongside the game (those turned on).
    pub companions: Vec<crate::companions::Companion>,
    /// `heroniteAntimicrox`: AntiMicroX profiles, player 1 first.
    pub antimicrox: Vec<String>,
    pub wrapper_options: Vec<Wrapper>,
    pub launcher_args: String,
    pub target_exe: String,
    /// `beforeLaunchScriptPath`: run to completion before the game starts.
    pub before_launch_script: String,
    /// `afterLaunchScriptPath`: run to completion after the game exits.
    pub after_launch_script: String,
    pub use_game_mode: bool,
    pub show_fps: bool,
    pub show_mangohud: bool,
    /// MangoHud starts hidden: its toggle key or the in-game overlay shows it
    /// (`heroniteMangohudHidden`).
    pub mangohud_hidden: bool,
    pub enable_esync: bool,
    pub enable_fsync: bool,
    pub enable_ntsync: bool,
    pub enable_wine_wayland: bool,
    pub enable_hdr: bool,
    pub enable_wow64: bool,
    pub enable_fsr: bool,
    pub max_sharpness: Option<i64>,
    /// The FPS limit and its limiter (see [`crate::fps_limit`]).
    pub fps_limit: crate::fps_limit::FpsLimit,
    /// `autoInstallDxvk`: copy DXVK into Wine prefixes before launching.
    pub auto_install_dxvk: bool,
    pub auto_install_dxvk_nvapi: bool,
    /// `autoInstallVkd3d`.
    pub auto_install_vkd3d: bool,
    /// `autoSyncSaves` + `savesPath`: cloud saves around a launch.
    pub auto_sync_saves: bool,
    pub saves_path: String,
    pub eac_runtime: bool,
    pub battleye_runtime: bool,
    pub prefer_system_libs: bool,
    pub verbose_logs: bool,
    pub offline_mode: bool,
    pub language: String,
    /// `steamRuntime`: `false` or a runtime name/path.
    pub steam_runtime: Option<String>,
    /// `disableUMU`: only `Some(true)` disables umu.
    pub disable_umu: Option<bool>,
    pub gamescope: Gamescope,
    /// `heroniteLsfg*`: Lossless Scaling frame generation.
    pub lsfg: crate::lsfg::Lsfg,
    /// `heroniteMako*`: MAKO frame generation (one method at a time, see [`crate::frame_gen`]).
    pub mako: crate::mako::Mako,
    /// `heroniteReshade*` (see [`crate::reshade`]).
    pub reshade: crate::reshade::ReShade,
    /// `heroniteGpu*` and `nvidiaPrime`: the graphics card settings.
    pub gpu: crate::gpu::Gpu,
    /// `heronitePreferSdl`: Proton reads controllers through SDL.
    pub prefer_sdl: bool,
    /// `heroniteKeepAwake` (see [`crate::keep_awake`]).
    pub keep_awake: bool,
    /// The Epic game's chosen way to start (`lastUsedLaunchOption`).
    pub launch_option: Option<crate::launch_option::LaunchOption>,
    /// `heroniteUmuId`: the umu id the user set (see [`crate::umu_ids`]).
    pub umu_id: String,
    /// `heroniteSandbox` (see [`crate::sandbox`]).
    pub sandbox: crate::sandbox::Sandbox,
    /// Whether this game explicitly set the sandbox switch.
    pub sandbox_override: Option<bool>,
    /// Logical filesystem permissions (`heroniteSandboxFilesystem`), resolved against each game at launch.
    pub filesystem: crate::sandbox::filesystem::FilesystemPolicy,
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|x| x != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn parse_wine_version(v: Option<&Value>) -> WineVersion {
    let Some(Value::Object(o)) = v else {
        return WineVersion::default();
    };
    let opt = |k: &str| {
        let s = text(o.get(k));
        (!s.is_empty()).then_some(s)
    };
    WineVersion {
        // Old configs stored the path wrapped in single quotes.
        bin: text(o.get("bin")).trim_matches('\'').to_owned(),
        name: text(o.get("name")),
        kind: text(o.get("type")),
        wineserver: opt("wineserver"),
        lib: opt("lib"),
        lib32: opt("lib32"),
    }
}

impl GameSettings {
    /// Keep the game and its prefix tools on the same host as Xodus.
    pub fn with_xodus(mut self, wine_version: WineVersion) -> Self {
        // Like Play, actions use only an explicit per-game sandbox choice.
        self.sandbox.enabled = self.sandbox_override.unwrap_or(false);
        Self { xodus: true, wine_version, disable_umu: Some(true), steam_runtime: None, ..self }
    }

    /// Apply the exception after the launch method has decided whether
    /// it runs in the sandbox (notably for emulators using Wine).
    pub fn visible_shared_folders(&self) -> &[String] {
        if self.sandbox.enabled && !self.sandbox.shared_folders {
            &[]
        } else {
            &self.shared_folders
        }
    }

    /// Builds settings from an already merged JSON map.
    pub fn from_map(m: &JsonMap, home: &str) -> Self {
        let b = |k: &str| truthy(m.get(k));
        let mut env_options = Vec::new();
        if let Some(Value::Array(a)) = m.get("enviromentOptions") {
            for e in a {
                let key = text(e.get("key"));
                if key.is_empty() {
                    continue;
                }
                env_options.push((key, remove_quote_if_necessary(&text(e.get("value")))));
            }
        }
        let mut wrapper_options = Vec::new();
        if let Some(Value::Array(a)) = m.get("wrapperOptions") {
            for e in a {
                let exe = text(e.get("exe"));
                if exe.is_empty() {
                    continue;
                }
                wrapper_options.push(Wrapper { exe, args: text(e.get("args")) });
            }
        }
        let gs = match m.get("gamescope") {
            Some(Value::Object(g)) => Gamescope {
                enable_upscaling: truthy(g.get("enableUpscaling")),
                enable_force_grab_cursor: truthy(g.get("enableForceGrabCursor")),
                window_type: text(g.get("windowType")),
                game_width: text(g.get("gameWidth")),
                game_height: text(g.get("gameHeight")),
                upscale_width: text(g.get("upscaleWidth")),
                upscale_height: text(g.get("upscaleHeight")),
                upscale_method: text(g.get("upscaleMethod")),
                enable_hdr: truthy(g.get("enableHdr")),
                sharpness: text(g.get("sharpness")),
                additional_options: text(g.get("additionalOptions")),
            },
            _ => Gamescope::default(),
        };
        let mut wine_prefix = text(m.get("winePrefix"));
        if wine_prefix.is_empty() {
            wine_prefix = format!("{}/default", heronite_data::game_config::default_wine_prefix_dir(home));
        } else {
            wine_prefix = heronite_data::game_config::expand_tilde(&wine_prefix, home);
        }
        // Imported Linux settings must not disable umu or shared folders on
        // hosts where the launcher cannot use its sandbox.
        let sandbox = if crate::sandbox::supported() { crate::sandbox::Sandbox::from_map(m) } else { Default::default() };
        let filesystem = crate::sandbox::filesystem::FilesystemPolicy::from_value(m.get(crate::sandbox::filesystem::KEY));
        let shared_folders = crate::shared_folders::parse(m.get(crate::shared_folders::KEY));
        let steam_runtime = match m.get("steamRuntime") {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        Self {
            xodus: false,
            wine_version: parse_wine_version(m.get("wineVersion")),
            wine_prefix,
            filesystem,
            env_options,
            shared_folders,
            companions: crate::companions::parse_enabled(m.get(crate::companions::KEY)),
            antimicrox: crate::antimicrox::parse(m.get(crate::antimicrox::KEY)),
            wrapper_options,
            launcher_args: text(m.get("launcherArgs")),
            target_exe: text(m.get("targetExe")),
            before_launch_script: text(m.get("beforeLaunchScriptPath")).trim().to_string(),
            after_launch_script: text(m.get("afterLaunchScriptPath")).trim().to_string(),
            use_game_mode: b("useGameMode"),
            show_fps: b("showFps"),
            show_mangohud: b("showMangohud"),
            mangohud_hidden: b(crate::fps_limit::KEY_MANGOHUD_HIDDEN),
            enable_esync: b("enableEsync"),
            enable_fsync: b("enableFsync"),
            // Older profiles enabled both backends by default.
            enable_ntsync: match m.contains_key("enableNtsync") {
                true => b("enableNtsync"),
                false => heronite_data::game_config::ntsync_by_variable(m) || (b("enableFsync") && b("enableEsync")),
            },
            enable_wine_wayland: b("enableWineWayland"),
            enable_hdr: b("enableHDR"),
            enable_wow64: b("enableWoW64"),
            enable_fsr: b("enableFSR"),
            max_sharpness: m.get("maxSharpness").and_then(Value::as_i64),
            fps_limit: crate::fps_limit::FpsLimit::from_map(m),
            auto_install_dxvk: b("autoInstallDxvk"),
            auto_install_dxvk_nvapi: b("autoInstallDxvkNvapi"),
            auto_install_vkd3d: b("autoInstallVkd3d"),
            auto_sync_saves: b("autoSyncSaves"),
            saves_path: text(m.get("savesPath")),
            eac_runtime: b("eacRuntime"),
            battleye_runtime: b("battlEyeRuntime"),
            prefer_system_libs: b("preferSystemLibs"),
            verbose_logs: b("verboseLogs"),
            offline_mode: b("offlineMode"),
            language: text(m.get("language")),
            steam_runtime,
            disable_umu: match m.get("disableUMU") {
                Some(Value::Bool(v)) => Some(*v),
                _ => None,
            },
            gamescope: gs,
            lsfg: crate::lsfg::Lsfg::from_map(m),
            mako: crate::mako::Mako::from_map(m),
            reshade: crate::reshade::ReShade::from_map(m),
            gpu: crate::gpu::Gpu::from_map(m),
            prefer_sdl: b(crate::env::KEY_PREFER_SDL),
            // On unless the game or the defaults turned it off.
            keep_awake: m.get(crate::keep_awake::KEY).map(|v| truthy(Some(v))).unwrap_or(true),
            launch_option: m.get(crate::launch_option::KEY).and_then(crate::launch_option::LaunchOption::from_value),
            umu_id: text(m.get(crate::umu_ids::KEY)).trim().to_string(),
            sandbox,
            sandbox_override: sandbox_enabled(m.get(crate::sandbox::KEY)),
        }
    }
}

/// Heroic's `removeQuoteIfNecessary`.
pub fn remove_quote_if_necessary(s: &str) -> String {
    if s.starts_with('"') && s.ends_with('"') {
        s.trim_start_matches('"').trim_end_matches('"').to_string()
    } else {
        s.to_string()
    }
}

/// `<root>/config.json` -> `defaultSettings`: the defaults every game inherits.
#[derive(Debug, Clone, Default)]
pub struct GlobalSettings {
    pub defaults: JsonMap,
}

impl GlobalSettings {
    /// A missing or unreadable file gives empty defaults.
    pub fn load(paths: &DataPaths) -> Self {
        Self::try_load(paths).unwrap_or_default()
    }

    pub(crate) fn try_load(paths: &DataPaths) -> anyhow::Result<Self> {
        let value = heronite_data::json_store::read_value(&paths.global_config())?;
        let defaults = match value.get("defaultSettings") {
            Some(Value::Object(o)) => o.clone(),
            _ => JsonMap::new(),
        };
        Ok(Self { defaults })
    }

    pub fn from_defaults(defaults: JsonMap) -> Self {
        Self { defaults }
    }

    pub fn string(&self, key: &str) -> Option<String> {
        match self.defaults.get(key) {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        }
    }

    /// A switch; missing or not a boolean is off.
    pub fn flag(&self, key: &str) -> bool {
        self.flag_or(key, false)
    }

    /// A switch; missing or not a boolean takes `default`.
    pub fn flag_or(&self, key: &str, default: bool) -> bool {
        self.defaults.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    pub fn wine_version(&self) -> WineVersion {
        parse_wine_version(self.defaults.get("wineVersion"))
    }

    /// `defaultSteamPath` without Heroic's legacy quotes.
    pub fn default_steam_path(&self) -> Option<String> {
        self.string("defaultSteamPath").map(|s| s.trim_matches('\'').to_owned())
    }
}

/// Reads `GamesConfig/<appName>.json` (the section named after the game) and merges it over the
/// global defaults.
pub fn load_game_settings(paths: &DataPaths, app_name: &str, global: &GlobalSettings, probe: &dyn Probe) -> GameSettings {
    let local = heronite_data::game_config::game_overrides(paths, app_name);
    let sandbox_override = sandbox_enabled(local.get(crate::sandbox::KEY));
    let home = probe.home();
    let mut settings = GameSettings::from_map(&game_map(local, global, &home), &home);
    settings.sandbox_override = sandbox_override;
    settings
}

/// Store clients can only use their own sandbox switch. A game default cannot sandbox a client.
pub fn load_client_settings(paths: &DataPaths, app_name: &str, global: &GlobalSettings, probe: &dyn Probe) -> GameSettings {
    let home = probe.home();
    GameSettings::from_map(&client_settings_map(paths, app_name, global, &home), &home)
}

pub(crate) fn client_settings_map(paths: &DataPaths, app_name: &str, global: &GlobalSettings, home: &str) -> JsonMap {
    let local = heronite_data::game_config::game_overrides(paths, app_name);
    let enabled = sandbox_enabled(local.get(crate::sandbox::KEY)).unwrap_or(false);
    let mut map = game_map(local, global, home);
    let sandbox = crate::sandbox::Sandbox { enabled, ..crate::sandbox::Sandbox::from_map(&map) };
    map.insert(crate::sandbox::KEY.into(), sandbox.to_value());
    map
}

fn sandbox_enabled(value: Option<&Value>) -> Option<bool> {
    if crate::sandbox::supported() {
        value?.get("enabled")?.as_bool()
    } else {
        None
    }
}

/// The global defaults under the game's own section.
fn game_map(local: JsonMap, global: &GlobalSettings, home: &str) -> JsonMap {
    let mut merged = global.defaults.clone();
    // Only fill in the defaults previously copied into saved game files.
    // In particular, do not change the prefix of a game without a config.
    if !local.is_empty() {
        let defaults = heronite_data::game_config::resolve_global(Some(&global.defaults), home);
        merged.extend(defaults.into_iter().filter(|(key, _)| heronite_data::game_config::inherits(key)));
    }
    heronite_data::game_config::apply_game_overrides(&mut merged, local);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_sic_env_options_and_quotes() {
        let m = json!({
            "enviromentOptions": [{"key":"A","value":"\"x y\""},{"key":"B","value":"1"}],
            "wrapperOptions": [{"exe":"mangohud","args":""}],
            "wineVersion": {"bin":"'/p/proton'","name":"P","type":"proton"},
            "winePrefix": "~/pfx",
            "steamRuntime": false,
            "disableUMU": true
        });
        let s = GameSettings::from_map(m.as_object().unwrap(), "/home/u");
        assert_eq!(s.env_options, vec![("A".into(), "x y".into()), ("B".into(), "1".into())]);
        assert_eq!(s.wrapper_options[0].exe, "mangohud");
        assert_eq!(s.wine_version.bin, "/p/proton");
        assert_eq!(s.wine_prefix, "/home/u/pfx");
        assert_eq!(s.steam_runtime, None);
        assert_eq!(s.disable_umu, Some(true));
    }

    #[test]
    fn sparse_files_keep_factory_switches_without_changing_unsaved_prefixes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let probe = crate::probe::FakeProbe::new("/home/u");
        let global = GlobalSettings::load(&paths);
        let game = || load_game_settings(&paths, "g", &global, &probe);
        assert_eq!(game().wine_prefix, GameSettings::from_map(&JsonMap::new(), "/home/u").wine_prefix);
        heronite_data::game_config::set_game_setting(&paths, "g", "/home/u", "launcherArgs", json!("-x")).unwrap();
        let s = game();
        assert!(s.auto_install_dxvk && s.enable_ntsync && s.verbose_logs);
        assert_eq!(s.wine_prefix, heronite_data::game_config::shared_wine_prefix("/home/u"));
    }

    #[test]
    fn game_section_overrides_global_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.games_config_dir()).unwrap();
        std::fs::write(
            paths.root.join("config.json"),
            r#"{"defaultSettings":{"useGameMode":true,"winePrefix":"/g","wineVersion":{"bin":"/w","name":"W","type":"wine"}},"version":"v0"}"#,
        )
        .unwrap();
        std::fs::write(paths.game_config("g1"), r#"{"g1":{"useGameMode":false,"winePrefix":"/mine"},"version":"v0","explicit":true}"#)
            .unwrap();
        let global = GlobalSettings::load(&paths);
        let probe = crate::probe::FakeProbe::new("/h");
        let s = load_game_settings(&paths, "g1", &global, &probe);
        assert!(!s.use_game_mode);
        assert_eq!(s.wine_prefix, "/mine");
        assert_eq!(s.wine_version.name, "W");
        let other = load_game_settings(&paths, "nope", &global, &probe);
        assert!(other.use_game_mode);
    }

    #[test]
    fn resetting_a_game_filesystem_policy_resumes_inheritance() {
        use crate::sandbox::filesystem::{Access, AdditionalPath, FilesystemPolicy, KEY};
        use heronite_data::game_config::{game_overrides, load_game, set_game_setting, set_global_settings};

        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let private_dir = dir.path().join("private");
        let private_path = private_dir.to_str().unwrap();
        let home = "/home/u";
        let probe = crate::probe::FakeProbe::new(home);
        let rule = json!({"additionalPaths": [{"path": private_path, "access": "denied"}]});
        set_global_settings(&paths, home, &[(KEY.into(), rule)]).unwrap();
        set_game_setting(&paths, "g1", home, KEY, json!({"additionalPaths": []})).unwrap();
        let global = GlobalSettings::load(&paths);
        assert!(load_game_settings(&paths, "g1", &global, &probe).filesystem.additional_paths.is_empty());

        set_game_setting(&paths, "g1", home, KEY, Value::Null).unwrap();
        assert!(!game_overrides(&paths, "g1").contains_key(KEY));
        let settings = load_game_settings(&paths, "g1", &global, &probe);
        assert_eq!(settings.filesystem.additional_paths, [AdditionalPath { path: private_path.into(), access: Access::Denied }]);
        assert_eq!(FilesystemPolicy::from_value(load_game(&paths, "g1", home).get(KEY)), settings.filesystem);
    }

    #[test]
    fn sandbox_options_inherit_individually() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        std::fs::create_dir_all(paths.games_config_dir()).unwrap();
        std::fs::write(
            paths.root.join("config.json"),
            r#"{"defaultSettings":{"heroniteSandbox":{"enabled":true,"network":true,"systemHome":false}}}"#,
        )
        .unwrap();
        std::fs::write(paths.game_config("g1"), r#"{"g1":{"heroniteSandbox":{"systemHome":true}}}"#).unwrap();
        let global = GlobalSettings::load(&paths);
        let probe = crate::probe::FakeProbe::new("/home/u");
        let game = load_game_settings(&paths, "g1", &global, &probe);
        if !crate::sandbox::supported() {
            assert_eq!(game.sandbox, crate::sandbox::Sandbox::default());
            return;
        }
        assert!(game.sandbox.system_home);
        assert!(game.sandbox.network);
        let other = load_game_settings(&paths, "g2", &global, &probe);
        assert!(!other.sandbox.system_home);
        assert!(other.sandbox.network);
        let ui = heronite_data::game_config::load_game(&paths, "g1", "/home/u");
        assert_eq!(crate::sandbox::Sandbox::from_map(&ui), game.sandbox);
    }
}
