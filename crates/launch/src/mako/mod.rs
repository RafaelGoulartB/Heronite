//! MAKO frame generation on Linux (<https://github.com/eugeniosegala/MAKO>):
//! a Vulkan layer with its own frame generation model (MAKO FG), for Vulkan
//! games and DirectX games through DXVK / VKD3D-Proton.
//!
//! Heronite downloads MAKO's official release into `<data>/tools/mako`
//! ([`install`]) and starts the game through MAKO's `mako-launch`, which
//! loads only MAKO's own layer (no other implicit Vulkan layer, lsfg-vk
//! included) and then runs the rest of the command. The game's settings
//! (`heroniteMako*`, Heronite keys) reach the layer through the environment
//! (`MAKO_ENV=1`), so none of the user's own MAKO profiles apply.
//!
//! License: MAKO Renderer is GPL-3.0-or-later, the MAKO FG model is
//! CC BY-NC 4.0 and ships as binaries only. Heronite never bundles it: it is
//! downloaded from the official release on the user's machine and left
//! unmodified (nothing of the extracted tree is removed).

mod install;
mod release;

use std::path::{Path, PathBuf};

use heronite_data::DataPaths;
use heronite_i18n::tr;
use serde_json::{Map, Value};

use crate::env::Env;

/// What [`install_or_update`] did.
pub use crate::tools::Updated;
pub use install::{ensure, install_or_update, installed, update_available, Installed};
pub use release::{latest, Release};

/// On/off. Frame generation is one choice per game: see
/// [`crate::frame_gen::Method`].
pub const KEY_ENABLED: &str = "heroniteMako";
/// Adaptive (a target FPS) instead of Fixed (a multiplier).
pub const KEY_ADAPTIVE: &str = "heroniteMakoAdaptive";
/// Fixed: frames shown per real frame, [`MULTIPLIERS`].
pub const KEY_MULTIPLIER: &str = "heroniteMakoMultiplier";
/// Adaptive: the FPS aimed at, `10..=1000` ([`TARGET_FPS`] are the choices).
pub const KEY_TARGET_FPS: &str = "heroniteMakoTargetFps";
/// Adaptive: the highest multiplier it may use, [`MULTIPLIERS`].
pub const KEY_MAX_MULTIPLIER: &str = "heroniteMakoMaxMultiplier";
/// [`Quality::id`].
pub const KEY_QUALITY: &str = "heroniteMakoQuality";
/// Resolution of the motion estimation, in percent ([`FLOW_SCALES`]).
pub const KEY_FLOW_SCALE: &str = "heroniteMakoFlowScale";
pub const KEY_HDR: &str = "heroniteMakoHdr";
/// MAKO's own overlay: real and generated FPS.
pub const KEY_OVERLAY: &str = "heroniteMakoOverlay";
/// Steam games only: the MAKO folder ([`dir`]) the launch options name (see
/// `heronite_steam::options`). Other games get it at launch.
pub const KEY_DIR: &str = "heroniteMakoDir";
/// The keys new games inherit from the global defaults.
pub const INHERITED_KEYS: [&str; 9] =
    [KEY_ENABLED, KEY_ADAPTIVE, KEY_MULTIPLIER, KEY_TARGET_FPS, KEY_MAX_MULTIPLIER, KEY_QUALITY, KEY_FLOW_SCALE, KEY_HDR, KEY_OVERLAY];

pub const MULTIPLIERS: [u32; 4] = [2, 3, 4, 5];
pub const TARGET_FPS: [u32; 7] = [60, 72, 90, 120, 144, 165, 240];
pub const FLOW_SCALES: [u32; 16] = [25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100];
pub const DEFAULT_MULTIPLIER: u32 = 2;
pub const DEFAULT_TARGET_FPS: u32 = 90;
pub const DEFAULT_MAX_MULTIPLIER: u32 = 3;
pub const DEFAULT_FLOW_SCALE: u32 = 80;

pub const WEBSITE: &str = "https://github.com/eugeniosegala/MAKO";

/// MAKO FG's mode: how often it searches for motion (`MAKO_FG_MODE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quality {
    Quality,
    #[default]
    Balanced,
    Performance,
    ExtraPerformance,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Quality::Quality, Quality::Balanced, Quality::Performance, Quality::ExtraPerformance];

    /// The value of [`KEY_QUALITY`] and of `MAKO_FG_MODE`.
    pub fn id(self) -> &'static str {
        match self {
            Quality::Quality => "quality",
            Quality::Balanced => "balanced",
            Quality::Performance => "performance",
            Quality::ExtraPerformance => "extra-performance",
        }
    }

    /// Unknown: the default.
    pub fn parse(id: &str) -> Quality {
        Quality::ALL.into_iter().find(|q| q.id() == id.trim()).unwrap_or_default()
    }
}

/// The game's MAKO settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mako {
    pub enabled: bool,
    pub adaptive: bool,
    /// Fixed mode, `2..=5`.
    pub multiplier: u32,
    /// Adaptive mode, `10..=1000`.
    pub target_fps: u32,
    /// Adaptive mode, `2..=5`.
    pub max_multiplier: u32,
    pub quality: Quality,
    /// Percent, `25..=100`.
    pub flow_scale: u32,
    pub hdr: bool,
    pub overlay: bool,
}

impl Default for Mako {
    fn default() -> Self {
        Self {
            enabled: false,
            adaptive: false,
            multiplier: DEFAULT_MULTIPLIER,
            target_fps: DEFAULT_TARGET_FPS,
            max_multiplier: DEFAULT_MAX_MULTIPLIER,
            quality: Quality::default(),
            flow_scale: DEFAULT_FLOW_SCALE,
            hdr: false,
            overlay: false,
        }
    }
}

impl Mako {
    /// Out-of-range numbers are clamped: MAKO refuses to start with them.
    /// `0` is the default (what resetting a tab writes for a number).
    pub fn from_map(m: &Map<String, Value>) -> Self {
        let number =
            |key: &str| m.get(key).and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))).filter(|n| *n > 0);
        let flag = |key: &str| m.get(key) == Some(&Value::Bool(true));
        Self {
            enabled: flag(KEY_ENABLED),
            adaptive: flag(KEY_ADAPTIVE),
            multiplier: number(KEY_MULTIPLIER).map_or(DEFAULT_MULTIPLIER, |n| n.clamp(2, 5) as u32),
            target_fps: number(KEY_TARGET_FPS).map_or(DEFAULT_TARGET_FPS, |n| n.clamp(10, 1000) as u32),
            max_multiplier: number(KEY_MAX_MULTIPLIER).map_or(DEFAULT_MAX_MULTIPLIER, |n| n.clamp(2, 5) as u32),
            quality: Quality::parse(m.get(KEY_QUALITY).and_then(Value::as_str).unwrap_or("")),
            flow_scale: number(KEY_FLOW_SCALE).map_or(DEFAULT_FLOW_SCALE, |n| n.clamp(25, 100) as u32),
            hdr: flag(KEY_HDR),
            overlay: flag(KEY_OVERLAY),
        }
    }
}

/// Why this machine cannot use MAKO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// MAKO is built for Linux on x86-64 only.
    Platform,
    /// The Flatpak's sandbox cannot load a layer from the host.
    Flatpak,
}

impl Unsupported {
    /// Said to the user.
    pub fn reason(self) -> &'static str {
        match self {
            Unsupported::Platform => tr!("MAKO frame generation needs Linux on a 64-bit x86 computer"),
            Unsupported::Flatpak => tr!("MAKO frame generation is not available in the Flatpak version of Heronite"),
        }
    }
}

/// Whether this machine can use MAKO.
pub fn supported() -> Result<(), Unsupported> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err(Unsupported::Platform);
    }
    if heronite_platform::flatpak::active() {
        return Err(Unsupported::Flatpak);
    }
    Ok(())
}

/// `<data>/tools/mako`.
pub fn dir(paths: &DataPaths) -> PathBuf {
    paths.tools_dir().join("mako")
}

/// The `mako-launch` games start through. Its path stays the same across
/// updates (`current` points to the installed release).
pub fn launcher(paths: &DataPaths) -> PathBuf {
    launcher_in(&dir(paths))
}

/// [`launcher`] of the MAKO folder `dir` (a [`dir`]).
pub fn launcher_in(dir: &Path) -> PathBuf {
    dir.join("current/bin/mako-launch")
}

/// The MAKO folder of a [`launcher_in`] path; `None` for any other path
/// (one without a folder in front included).
pub fn dir_of_launcher(launcher: &Path) -> Option<&Path> {
    let dir = launcher.parent()?.parent()?.parent()?;
    (!dir.as_os_str().is_empty() && launcher_in(dir) == launcher).then_some(dir)
}

/// The launcher settings file Heronite owns (`MAKO_LAUNCH_CONFIG`): never
/// the user's own `~/.config/mako-render/launcher.conf`. HDR can only be
/// turned on there.
pub fn launcher_config(paths: &DataPaths, hdr: bool) -> PathBuf {
    launcher_config_in(&dir(paths), hdr)
}

/// [`launcher_config`] of the MAKO folder `dir`.
pub fn launcher_config_in(dir: &Path, hdr: bool) -> PathBuf {
    dir.join(launcher_config_name(hdr))
}

/// The file name of [`launcher_config`].
pub fn launcher_config_name(hdr: bool) -> &'static str {
    if hdr {
        "launcher-hdr.conf"
    } else {
        "launcher.conf"
    }
}

/// What [`launcher_config`] holds, in `mako-launch`'s `key=value` format.
fn launcher_config_text(hdr: bool) -> &'static str {
    if hdr {
        "version=1\ndisable_hdr_exposure=0\n"
    } else {
        "version=1\n"
    }
}

/// The variables for `s`. `mako-launch` adds the ones that turn the layer on.
pub fn env_for(s: &Mako, paths: &DataPaths) -> Env {
    env_for_dir(s, &dir(paths))
}

/// [`env_for`] with MAKO in the folder `dir`.
pub fn env_for_dir(s: &Mako, dir: &Path) -> Env {
    let mut env = Env::new();
    let mut set = |k: &str, v: String| {
        env.insert(k.to_string(), v);
    };
    let bit = |b: bool| if b { "1" } else { "0" }.to_string();
    set("MAKO_ENV", "1".into());
    set("MAKO_ADAPTIVE", bit(s.adaptive));
    if s.adaptive {
        set("MAKO_TARGET_FPS", s.target_fps.to_string());
        set("MAKO_ADAPTIVE_MAX_MULTIPLIER", s.max_multiplier.to_string());
    } else {
        set("MAKO_MULTIPLIER", s.multiplier.to_string());
    }
    set("MAKO_FG_MODE", s.quality.id().into());
    set("MAKO_FLOW_SCALE", format!("{:.2}", s.flow_scale as f32 / 100.0));
    set("MAKO_OVERLAY", bit(s.overlay));
    set("MAKO_LAUNCH_CONFIG", path_text(&launcher_config_in(dir, s.hdr)));
    env
}

fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mako(v: Value) -> Mako {
        Mako::from_map(v.as_object().unwrap())
    }

    #[test]
    fn settings_read_with_defaults_and_clamps() {
        assert_eq!(mako(json!({})), Mako::default());
        let s = mako(json!({
            "heroniteMako": true, "heroniteMakoAdaptive": true, "heroniteMakoMultiplier": 9,
            "heroniteMakoTargetFps": "5", "heroniteMakoMaxMultiplier": 1, "heroniteMakoQuality": "performance",
            "heroniteMakoFlowScale": 300, "heroniteMakoOverlay": true
        }));
        assert!(s.enabled && s.adaptive && s.overlay && !s.hdr);
        assert_eq!((s.multiplier, s.target_fps, s.max_multiplier, s.flow_scale), (5, 10, 2, 100));
        assert_eq!(s.quality, Quality::Performance);
        let odd = mako(json!({"heroniteMakoQuality": "ultra", "heroniteMakoTargetFps": 5000, "heroniteMakoFlowScale": "10"}));
        assert_eq!((odd.quality, odd.target_fps, odd.flow_scale), (Quality::Balanced, 1000, 25));
        // Only `true` turns a switch on.
        assert!(!mako(json!({"heroniteMako": "yes"})).enabled);
        // What resetting a tab writes for a number: the default.
        let reset = mako(
            json!({"heroniteMakoTargetFps": 0, "heroniteMakoFlowScale": 0, "heroniteMakoMaxMultiplier": 0, "heroniteMakoMultiplier": 0}),
        );
        assert_eq!(reset, Mako::default());
    }

    #[test]
    fn new_games_inherit_the_keys() {
        let global: Map<String, Value> = INHERITED_KEYS.iter().map(|k| (k.to_string(), json!(true))).collect();
        let game = heronite_data::game_config::default_game_settings(&global, true, "/home/u");
        assert!(INHERITED_KEYS.iter().all(|k| game.contains_key(*k)));
    }

    #[test]
    fn the_choices_are_within_makos_ranges() {
        assert!(MULTIPLIERS.iter().all(|m| (2..=5).contains(m)));
        assert!(TARGET_FPS.iter().all(|f| (10..=1000).contains(f)) && TARGET_FPS.contains(&DEFAULT_TARGET_FPS));
        assert!(FLOW_SCALES.contains(&DEFAULT_FLOW_SCALE) && FLOW_SCALES.windows(2).all(|w| w[1] == w[0] + 5));
        assert_eq!(Quality::ALL.map(Quality::id), ["quality", "balanced", "performance", "extra-performance"]);
        assert!(Quality::ALL.iter().all(|q| Quality::parse(q.id()) == *q));
    }

    #[test]
    fn fixed_and_adaptive_variables() {
        let paths = DataPaths::at("/d");
        let fixed = env_for(&Mako { enabled: true, multiplier: 3, ..Default::default() }, &paths);
        let got: Vec<(&str, &str)> = fixed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let conf = path_text(&paths.tools_dir().join("mako").join("launcher.conf"));
        assert_eq!(
            got,
            [
                ("MAKO_ADAPTIVE", "0"),
                ("MAKO_ENV", "1"),
                ("MAKO_FG_MODE", "balanced"),
                ("MAKO_FLOW_SCALE", "0.80"),
                ("MAKO_LAUNCH_CONFIG", conf.as_str()),
                ("MAKO_MULTIPLIER", "3"),
                ("MAKO_OVERLAY", "0"),
            ]
        );
        let adaptive =
            Mako { adaptive: true, target_fps: 144, max_multiplier: 4, quality: Quality::ExtraPerformance, ..Default::default() };
        let a = env_for(&adaptive, &paths);
        assert_eq!((a["MAKO_ADAPTIVE"].as_str(), a["MAKO_TARGET_FPS"].as_str()), ("1", "144"));
        assert_eq!((a["MAKO_ADAPTIVE_MAX_MULTIPLIER"].as_str(), a["MAKO_FG_MODE"].as_str()), ("4", "extra-performance"));
        assert!(!a.contains_key("MAKO_MULTIPLIER"));
        // Never the model: MAKO's default is its own (MAKO FG).
        assert!(!a.contains_key("MAKO_FRAME_GENERATION_MODEL"));
    }

    #[test]
    fn hdr_picks_the_launcher_file_and_the_overlay_its_switch() {
        let paths = DataPaths::at("/d");
        let e = env_for(&Mako { hdr: true, overlay: true, flow_scale: 25, ..Default::default() }, &paths);
        assert_eq!(e["MAKO_LAUNCH_CONFIG"], path_text(&paths.tools_dir().join("mako").join("launcher-hdr.conf")));
        assert_eq!((e["MAKO_OVERLAY"].as_str(), e["MAKO_FLOW_SCALE"].as_str()), ("1", "0.25"));
        assert!(launcher_config_text(true).contains("disable_hdr_exposure=0"));
        assert_eq!(launcher_config_text(false), "version=1\n");
        assert_eq!(launcher(&paths), paths.tools_dir().join("mako/current/bin/mako-launch"));
    }

    #[test]
    fn the_launcher_path_gives_its_folder_back() {
        let dir = Path::new("/d/my tools/mako");
        assert_eq!(dir_of_launcher(&launcher_in(dir)), Some(dir));
        assert_eq!(dir_of_launcher(Path::new("/usr/bin/mako-launch")), None);
        assert_eq!(dir_of_launcher(Path::new("mako-launch")), None);
        assert_eq!(dir_of_launcher(Path::new("current/bin/mako-launch")), None);
    }
}
