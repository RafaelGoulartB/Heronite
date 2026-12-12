//! Environment variables Heroic sets for games (Linux only): ports of
//! `setupEnvVars`, `setupWrapperEnvVars`, `setupWineEnvVars` and
//! `setupWrappers` from `backend/launcher.ts`.
//!
//! The maps returned here are *additions* on top of the inherited process
//! environment (the spawner merges them).

use std::collections::BTreeMap;
use std::path::Path;

use heronite_i18n::tr;
use regex::Regex;

use crate::fps_limit::{self, Applied, Method, Tools};
use crate::probe::Probe;
use crate::settings::{GameSettings, Gamescope, GlobalSettings};
use crate::steam::SteamLocator;

pub type Env = BTreeMap<String, String>;

/// DXVK's frame limit (DirectX 8-11) and VKD3D-Proton's (DirectX 12).
pub const DXVK_FRAME_RATE: [&str; 2] = ["DXVK_FRAME_RATE", "VKD3D_FRAME_RATE"];

/// `heronitePreferSdl`: `PROTON_PREFER_SDL=1`, controllers through SDL
/// instead of hidraw (fixes undetected controllers, swapped buttons and
/// double input; PlayStation controllers lose their own features).
pub const KEY_PREFER_SDL: &str = "heronitePreferSdl";

pub fn setup_env_vars(s: &GameSettings, install_path: Option<&str>, probe: &dyn Probe) -> Env {
    let mut ret = crate::gpu::env(&crate::gpu::for_launch(&s.gpu, probe), probe);
    if let Some(p) = install_path.filter(|p| !p.is_empty()) {
        // Used by the Steam runtime to mount the game directory.
        ret.insert("STEAM_COMPAT_INSTALL_PATH".into(), p.into());
    }
    if let Some(rt) = &s.steam_runtime {
        // umu uses PROTONPATH to pick the runtime.
        ret.insert("PROTONPATH".into(), rt.clone());
    }
    for (k, v) in &s.env_options {
        ret.insert(k.clone(), v.clone());
    }
    let limit = s.fps_limit.applied(&Tools::detect(s, probe)).filter(|a| a.by(Method::MangoHud));
    let hud = fps_limit::Hud::of(s.show_mangohud, s.mangohud_hidden);
    if limit.is_some() || hud == fps_limit::Hud::Hidden {
        let existing = ret.get(MANGOHUD_CONFIG).cloned().or_else(|| probe.env_var(MANGOHUD_CONFIG));
        if let Some(config) = fps_limit::mangohud_config(limit.as_ref(), hud, existing.as_deref()) {
            ret.insert(MANGOHUD_CONFIG.into(), config);
        }
    }
    // Fixes the std::log_error crash in Fall Guys (Heroic does the same).
    if probe.env_var("LD_PRELOAD").is_none() && !ret.contains_key("LD_PRELOAD") {
        ret.insert("LD_PRELOAD".into(), String::new());
    }
    ret
}

const MANGOHUD_CONFIG: &str = "MANGOHUD_CONFIG";

pub fn setup_wrapper_env_vars(app_name: &str, runner: &str) -> Env {
    let mut ret = Env::new();
    ret.insert("HEROIC_APP_NAME".into(), app_name.into());
    ret.insert("HEROIC_APP_RUNNER".into(), runner.into());
    // umu's game id: umu (Proton's launcher) is Linux's.
    if !cfg!(windows) {
        ret.insert("GAMEID".into(), "umu-0".into());
    }
    let (source, store) = match runner {
        "gog" => (Some("gog"), Some("gog")),
        "legendary" => (Some("epic"), Some("egs")),
        "nile" => (Some("amazon"), Some("amazon")),
        "itch" => (Some("itch"), Some("itchio")),
        "sideload" => (Some("sideload"), None),
        "zoom" => (Some("zoom"), Some("zoomplatform")),
        _ => (None, None),
    };
    if let Some(s) = source {
        ret.insert("HEROIC_APP_SOURCE".into(), s.into());
    }
    if let Some(s) = store {
        ret.insert("STORE".into(), s.into());
    }
    ret
}

/// Like Node's `path.join`: lexically resolves `.` and `..`.
pub fn join(a: &str, b: &str) -> String {
    use std::path::Component;
    let mut out: Vec<String> = Vec::new();
    let absolute = a.starts_with('/');
    for comp in Path::new(a).join(b).components() {
        match comp {
            Component::Normal(c) => out.push(c.to_string_lossy().into_owned()),
            Component::ParentDir => {
                if out.last().map(|l| l != "..").unwrap_or(false) {
                    out.pop();
                } else if !absolute {
                    out.push("..".into());
                }
            }
            _ => {}
        }
    }
    let joined = out.join("/");
    if absolute {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".into()
    } else {
        joined
    }
}

fn dirname(p: &str) -> String {
    Path::new(p).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|| ".".into())
}

/// `lib`/`lib32` of a Wine build as Heroic's `getWineLibs` finds them.
pub fn wine_libs(s: &GameSettings, probe: &dyn Probe) -> (Option<String>, Option<String>) {
    let w = &s.wine_version;
    if w.lib.is_some() && w.lib32.is_some() {
        return (w.lib.clone(), w.lib32.clone());
    }
    let dir = dirname(&w.bin);
    let lib32 = join(&dir, "../lib");
    let lib = join(&dir, "../lib64");
    (probe.exists(&lib).then_some(lib), probe.exists(&lib32).then_some(lib32))
}

fn deprecated_ge_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(GE|Wine|Proton)-(Proton[7-8]|[4-7].*-GE|GE-4.[0-9]*)").unwrap())
}

/// `WINEDEBUG` of a Proton game whose settings do not turn `verboseLogs`
/// on. Proton's own default (`-all`) hides the loader's errors; these lines
/// only appear when a DLL fails to load, which costs nothing while the game
/// runs. Only reaches the log when the key is absent: the launch log is then
/// on (`log_writer::launch_log_switches`), while `verboseLogs: false` turns
/// it off altogether and `true` (the default of a new game) already logs
/// Wine's errors through `+fixme`.
pub const QUIET_WINEDEBUG: &str = "-all,err+module";

/// `setupWineEnvVars`. `runtime_dir` is `<data>/tools/runtimes`.
pub fn setup_wine_env_vars(s: &GameSettings, game_id: &str, runtime_dir: &str, probe: &dyn Probe) -> Env {
    let w = &s.wine_version;
    let kind = w.kind.as_str();
    let home = probe.home();
    let mut ret = Env::new();

    match kind {
        "wine" => {
            ret.insert("WINEPREFIX".into(), s.wine_prefix.clone());
            // Don't let Wine mess with file associations.
            let wmb = "winemenubuilder.exe=d";
            if let Some((k, v)) = s.env_options.iter().find(|(k, _)| k.eq_ignore_ascii_case("winedlloverrides")) {
                ret.insert(k.clone(), format!("{v};{wmb}"));
            } else {
                ret.insert("WINEDLLOVERRIDES".into(), wmb.into());
            }
        }
        "proton" => {
            // The Steam folder in use, not a fixed one: Proton reads the
            // client's own files there, and the Flatpak's, the Snap's and
            // Debian's Steam are not in `~/.steam/steam`. The setting is not
            // known here; with no Steam it is `~/.steam/steam`.
            let steam = SteamLocator::detect(&GlobalSettings::default(), probe).steam_path;
            ret.insert("STEAM_COMPAT_CLIENT_INSTALL_PATH".into(), join(&steam.to_string_lossy(), "."));
            ret.insert("WINEPREFIX".into(), s.wine_prefix.clone());
            ret.insert("STEAM_COMPAT_DATA_PATH".into(), s.wine_prefix.clone());
            ret.insert("PROTONPATH".into(), dirname(&w.bin));
        }
        "toolkit" => {
            ret.insert("WINEPREFIX".into(), s.wine_prefix.clone());
        }
        _ => {}
    }

    if s.show_fps {
        ret.insert("DXVK_HUD".into(), "fps".into());
    }
    if let Some(a) = s.fps_limit.applied(&Tools::detect(s, probe)).filter(|a| a.by(Method::Dxvk)) {
        for var in DXVK_FRAME_RATE {
            ret.insert(var.into(), a.limit.to_string());
        }
    }
    if s.enable_fsr {
        ret.insert("WINE_FULLSCREEN_FSR".into(), "1".into());
        ret.insert("WINE_FULLSCREEN_FSR_STRENGTH".into(), s.max_sharpness.filter(|n| *n != 0).unwrap_or(2).to_string());
    } else {
        ret.insert("WINE_FULLSCREEN_FSR".into(), "0".into());
    }
    let is_proton = kind == "proton";
    if s.enable_esync && !is_proton {
        ret.insert("WINEESYNC".into(), "1".into());
    }
    if !s.enable_esync && is_proton {
        ret.insert("PROTON_NO_ESYNC".into(), "1".into());
    }
    if s.enable_fsync && !is_proton {
        ret.insert("WINEFSYNC".into(), "1".into());
    }
    if !s.enable_fsync && is_proton {
        ret.insert("PROTON_NO_FSYNC".into(), "1".into());
    }
    if s.enable_wine_wayland {
        if is_proton {
            ret.insert("PROTON_ENABLE_WAYLAND".into(), "1".into());
            if s.enable_hdr {
                ret.insert("PROTON_ENABLE_HDR".into(), "1".into());
            }
        } else {
            ret.insert("DISPLAY".into(), String::new());
            if s.enable_hdr {
                ret.insert("DXVK_HDR".into(), "1".into());
            }
        }
    }
    // gamescope's HDR reaches DirectX games only when DXVK offers it.
    if s.gamescope.enable_upscaling && s.gamescope.enable_hdr {
        ret.insert("DXVK_HDR".into(), "1".into());
    }
    if s.enable_wow64 {
        if is_proton {
            ret.insert("PROTON_USE_WOW64".into(), "1".into());
        } else {
            ret.insert("WINEARCH".into(), "wow64".into());
        }
    }
    if is_proton && s.prefer_sdl {
        ret.insert("PROTON_PREFER_SDL".into(), "1".into());
    }
    if is_proton {
        if s.auto_install_dxvk_nvapi {
            ret.insert("PROTON_ENABLE_NVAPI".into(), "1".into());
            ret.insert("DXVK_NVAPI_ALLOW_OTHER_DRIVERS".into(), "1".into());
        } else {
            ret.insert("PROTON_DISABLE_NVAPI".into(), "1".into());
        }
    }
    if s.auto_install_dxvk_nvapi && kind == "wine" {
        ret.insert("DXVK_ENABLE_NVAPI".into(), "1".into());
        ret.insert("DXVK_NVAPI_ALLOW_OTHER_DRIVERS".into(), "1".into());
    }
    let user_dxvk_config = s.env_options.iter().rev().find(|(k, _)| k == crate::gpu::DXVK_CONFIG).map(|(_, v)| v.as_str());
    ret.extend(crate::gpu::wine_env(&crate::gpu::for_launch(&s.gpu, probe), is_proton, user_dxvk_config));
    if s.eac_runtime {
        ret.insert("PROTON_EAC_RUNTIME".into(), join(runtime_dir, "eac_runtime"));
    }
    if s.battleye_runtime {
        ret.insert("PROTON_BATTLEYE_RUNTIME".into(), join(runtime_dir, "battleye_runtime"));
    }
    if is_proton {
        use crate::shared_folders::{container_env, ENV_KEY};
        let user = s.env_options.iter().find(|(k, _)| k == ENV_KEY).map(|(_, v)| v.clone());
        if let Some(v) = container_env(&s.shared_folders, &[probe.env_var(ENV_KEY), user]) {
            ret.insert(ENV_KEY.into(), v);
        }
    }
    if is_proton {
        // GE-Proton guesses the AppID from the prefix path otherwise.
        let compat = probe.env_var("STEAM_COMPAT_APP_ID").filter(|v| !v.is_empty()).unwrap_or_else(|| "0".into());
        ret.insert("STEAM_COMPAT_APP_ID".into(), compat.clone());
        ret.insert("SteamAppId".into(), probe.env_var("SteamAppId").filter(|v| !v.is_empty()).unwrap_or(compat));
        ret.insert(
            "SteamGameId".into(),
            probe.env_var("SteamGameId").filter(|v| !v.is_empty()).unwrap_or_else(|| format!("heroic-{game_id}")),
        );
        ret.insert("PROTON_LOG_DIR".into(), home.clone());
        let has = |k: &str| s.env_options.iter().any(|(key, _)| key == k);
        if !has("WINEDEBUG") {
            ret.insert("WINEDEBUG".into(), if s.verbose_logs { "+fixme" } else { QUIET_WINEDEBUG }.into());
        }
        if s.verbose_logs {
            if !has("DXVK_LOG_LEVEL") {
                ret.insert("DXVK_LOG_LEVEL".into(), "info".into());
            }
            if !has("VKD3D_DEBUG") {
                ret.insert("VKD3D_DEBUG".into(), "fixme".into());
            }
        }
    }
    if !s.prefer_system_libs && kind == "wine" {
        if probe.env_var("ORIG_LD_LIBRARY_PATH").is_none() {
            ret.insert("ORIG_LD_LIBRARY_PATH".into(), probe.env_var("LD_LIBRARY_PATH").unwrap_or_default());
        }
        if let (Some(lib), Some(lib32)) = wine_libs(s, probe) {
            let ld = [Some(lib.clone()), Some(lib32.clone()), probe.env_var("LD_LIBRARY_PATH")]
                .into_iter()
                .flatten()
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join(":");
            ret.insert("LD_LIBRARY_PATH".into(), ld);
            let (g64, g32) = (join(&lib, "gstreamer-1.0"), join(&lib32, "gstreamer-1.0"));
            if probe.exists(&g64) && probe.exists(&g32) {
                ret.insert("GST_PLUGIN_SYSTEM_PATH_1_0".into(), format!("{g64}:{g32}"));
            }
            let (d64, d32) = (join(&lib, "wine"), join(&lib32, "wine"));
            if probe.exists(&d64) && probe.exists(&d32) {
                ret.insert("WINEDLLPATH".into(), format!("{d64}:{d32}"));
            }
        } else {
            log::error!("Couldn't find all library folders of {}; falling back to system libraries", w.name);
        }
    }
    if deprecated_ge_regex().is_match(&w.name) {
        ret.insert("SteamVirtualGamepadInfo".into(), String::new());
    }
    ret
}

/// Wrappers Heroic puts in front of the game, resolved against `$PATH`.
pub struct WrapperPlan {
    pub wrappers: Vec<String>,
    /// Why a requested tool is missing (Heroic aborts the launch for these).
    pub error: Option<String>,
    /// Worth telling in the plan's notes (the launch goes on).
    pub notes: Vec<String>,
}

/// Port of the Linux half of `prepareLaunch` + `setupWrappers`.
/// `steam_runtime` is the umu binary when the wrapper list should include it
/// (native games with the Steam runtime, or legendary through Proton+umu).
pub fn build_wrappers(s: &GameSettings, probe: &dyn Probe, steam_runtime: Option<&str>) -> WrapperPlan {
    build_wrappers_in(s, probe, steam_runtime, None, None)
}

/// [`build_wrappers`] with the game in the sandbox (`sandbox`: the program
/// of [`crate::sandbox::prelude`]). It goes last, before the Steam runtime:
/// gamescope, GameMode and MangoHud stay outside (they only set the
/// environment, or draw the game) and what runs Windows programs inside.
/// `frame_gen`: MAKO's `mako-launch` ([`crate::frame_gen::apply`]), right
/// after the sandbox: it runs inside it, and outside umu's container, which
/// it hands MAKO's Vulkan layer to.
pub fn build_wrappers_in(
    s: &GameSettings,
    probe: &dyn Probe,
    steam_runtime: Option<&str>,
    sandbox: Option<&[String]>,
    frame_gen: Option<&str>,
) -> WrapperPlan {
    let mut error = None;
    let mut notes = Vec::new();
    let mut mangohud: Vec<String> = Vec::new();
    let mut gamemode: Option<String> = None;
    let mut gamescope: Vec<String> = Vec::new();
    let limit = s.fps_limit.applied(&Tools::detect(s, probe));
    let limit_by = |m: Method| limit.filter(|a| a.by(m));

    if s.show_mangohud && probe.env_var("SteamDeck").as_deref() != Some("1") {
        match probe.which("mangohud") {
            Some(bin) => mangohud = vec![bin, "--dlsym".into()],
            None => error = Some(tr!("Mangohud is enabled, but `mangohud` executable could not be found on $PATH").to_string()),
        }
    } else if limit_by(Method::MangoHud).is_some() {
        // Only limits: the overlay stays hidden (`no_display`).
        mangohud = probe.which("mangohud").map(|bin| vec![bin, "--dlsym".into()]).unwrap_or_default();
    }
    if s.use_game_mode {
        match probe.which("gamemoderun") {
            Some(bin) => gamemode = Some(bin),
            None => {
                error.get_or_insert_with(|| {
                    tr!("GameMode is enabled, but `gamemoderun` executable could not be found on $PATH").to_string()
                });
            }
        }
    }
    let g = &s.gamescope;
    let gs_limit = limit_by(Method::Gamescope);
    if (g.enable_upscaling || gs_limit.is_some()) && probe.env_var("SteamDeck").as_deref() != Some("1") {
        if let Some(bin) = probe.which("gamescope") {
            let old = probe.gamescope_is_old(&bin);
            gamescope.push(bin);
            gamescope.extend(gamescope_args(g, old, s.show_mangohud, gs_limit.as_ref()));
        } else {
            log::warn!("Gamescope is enabled, but `gamescope` executable could not be found on $PATH");
        }
    }

    let mut wrappers: Vec<String> = Vec::new();
    // Gamescope is always the first wrapper.
    wrappers.extend(gamescope.iter().cloned());
    for w in &s.wrapper_options {
        wrappers.push(w.exe.clone());
        wrappers.extend(crate::args::split_args(&w.args));
    }
    let mangohud_wraps = !mangohud.is_empty() && gamescope.is_empty();
    if mangohud_wraps {
        wrappers.extend(mangohud);
    }
    if let Some(gm) = gamemode {
        wrappers.push(gm);
    }
    wrappers.retain(|w| !w.is_empty());
    if let Some(prelude) = sandbox {
        wrappers.extend(prelude.iter().cloned());
    }
    if let Some(launcher) = frame_gen.filter(|l| !l.is_empty()) {
        // `mako-launch` puts MangoHud's layer next to MAKO's with Python.
        if mangohud_wraps && probe.which("python3").is_none() {
            notes.push(tr!("MangoHud does not show with MAKO frame generation: python3 was not found").to_string());
        }
        wrappers.push(launcher.to_string());
    }
    if let Some(rt) = steam_runtime.filter(|rt| !rt.is_empty()) {
        wrappers.push(rt.to_string());
    }
    WrapperPlan { wrappers, error, notes }
}

/// Gamescope's options for the game's settings, ending with `--` (the game
/// command follows). `old`: gamescope before 3.12, which has other upscaling
/// flags. `mangoapp`: MangoHud runs inside gamescope instead of as a wrapper.
/// `limit`: the FPS limit, when gamescope applies it.
pub fn gamescope_args(g: &Gamescope, old: bool, mangoapp: bool, limit: Option<&Applied>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if g.enable_upscaling {
        if !g.game_width.is_empty() {
            out.extend(["-w".into(), g.game_width.clone()]);
        }
        if !g.game_height.is_empty() {
            out.extend(["-h".into(), g.game_height.clone()]);
        }
        if !g.upscale_width.is_empty() {
            out.extend(["-W".into(), g.upscale_width.clone()]);
        }
        if !g.upscale_height.is_empty() {
            out.extend(["-H".into(), g.upscale_height.clone()]);
        }
        match (g.upscale_method.as_str(), old) {
            ("fsr", true) => out.push("-U".into()),
            ("fsr", false) => out.extend(["-F".into(), "fsr".into()]),
            ("nis", true) => out.push("-Y".into()),
            ("nis", false) => out.extend(["-F".into(), "nis".into()]),
            ("integer", true) => out.push("-i".into()),
            ("integer", false) => out.extend(["-S".into(), "integer".into()]),
            ("stretch", false) => out.extend(["-S".into(), "stretch".into()]),
            _ => {}
        }
        // Only FSR and NIS have a sharpness.
        let sharpness = g.sharpness.trim().parse::<u8>().ok().filter(|_| matches!(g.upscale_method.as_str(), "fsr" | "nis"));
        if let Some(n) = sharpness {
            out.extend([if old { "--fsr-sharpness" } else { "--sharpness" }.into(), n.min(20).to_string()]);
        }
        match g.window_type.as_str() {
            "fullscreen" => out.push("-f".into()),
            "borderless" => out.push("-b".into()),
            _ => {}
        }
        // Before 3.12 gamescope has no HDR, and an unknown option stops it.
        if g.enable_hdr && !old {
            out.push("--hdr-enabled".into());
        }
    }
    if let Some(a) = limit {
        out.extend(["-r".into(), a.limit.to_string()]);
        if a.no_focus > 0 {
            out.extend(["-o".into(), a.no_focus.to_string()]);
        }
    }
    if g.enable_force_grab_cursor {
        out.push("--force-grab-cursor".into());
    }
    if mangoapp {
        out.push("--mangoapp".into());
    }
    out.extend(crate::args::split_args(&g.additional_options));
    // Must be the last option.
    out.push("--".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;
    use serde_json::json;

    fn settings(v: serde_json::Value) -> GameSettings {
        GameSettings::from_map(v.as_object().unwrap(), "/home/u")
    }

    #[test]
    fn shared_folders_reach_the_runtime_container() {
        let proton = json!({"bin": "/t/GE-Proton9/proton", "name": "GE-Proton9", "type": "proton"});
        let s = settings(json!({
            "wineVersion": proton, "winePrefix": "/pfx",
            "heroniteSharedFolders": ["/data", "/games/"],
            "enviromentOptions": [{"key":"PRESSURE_VESSEL_FILESYSTEMS_RW","value":"/srv"}]
        }));
        let probe = FakeProbe::new("/home/u");
        let e = setup_wine_env_vars(&s, "0", "/r", &probe);
        assert_eq!(e["PRESSURE_VESSEL_FILESYSTEMS_RW"], "/srv:/data:/games");
        // Plain Wine runs outside the container.
        let wine =
            settings(json!({"wineVersion": {"bin": "/usr/bin/wine", "name": "Wine", "type": "wine"}, "heroniteSharedFolders": ["/data"]}));
        assert!(!setup_wine_env_vars(&wine, "0", "/r", &probe).contains_key("PRESSURE_VESSEL_FILESYSTEMS_RW"));
    }

    #[test]
    fn proton_env_matches_heroic() {
        let s = settings(json!({
            "wineVersion": {"bin": "/t/GE-Proton9/proton", "name": "GE-Proton9", "type": "proton"},
            "winePrefix": "/pfx", "enableEsync": true, "enableFsync": false,
            "autoInstallDxvkNvapi": true, "verboseLogs": true, "showFps": true,
            "enviromentOptions": [{"key":"WINEDEBUG","value":"-all"}]
        }));
        let probe = FakeProbe::new("/home/u");
        let e = setup_wine_env_vars(&s, "0", "/tools/runtimes", &probe);
        assert_eq!(e["STEAM_COMPAT_DATA_PATH"], "/pfx");
        assert_eq!(e["PROTONPATH"], "/t/GE-Proton9");
        assert_eq!(e["STEAM_COMPAT_CLIENT_INSTALL_PATH"], "/home/u/.steam/steam");
        assert_eq!(e["SteamGameId"], "heroic-0");
        assert_eq!(e["PROTON_NO_FSYNC"], "1");
        assert!(!e.contains_key("PROTON_NO_ESYNC"));
        assert_eq!(e["PROTON_ENABLE_NVAPI"], "1");
        assert_eq!(e["DXVK_HUD"], "fps");
        assert_eq!(e["WINE_FULLSCREEN_FSR"], "0");
        assert_eq!(e["DXVK_LOG_LEVEL"], "info");
        assert!(!e.contains_key("WINEDEBUG"), "user-set WINEDEBUG is left to the env options");
        assert!(!e.contains_key("LD_LIBRARY_PATH"));
    }

    #[test]
    fn proton_is_told_the_steam_folder_in_use() {
        use heronite_data::steam_roots::{flatpak_steam_root, linux_candidates};
        let home = Path::new("/home/u");
        let s = settings(json!({"wineVersion": {"bin": "/t/GE-Proton9/proton", "name": "GE-Proton9", "type": "proton"}}));
        let client = |probe: &FakeProbe| setup_wine_env_vars(&s, "0", "/r", probe)["STEAM_COMPAT_CLIENT_INSTALL_PATH"].clone();
        // The probe's own spelling of a path under `root` (`\` on Windows).
        let under = |root: &Path, name: &str| root.join(name).to_string_lossy().into_owned();
        let probe = || FakeProbe::new("/home/u").with_steam_roots(linux_candidates(home, None));

        // No Steam at all: the usual folder.
        assert_eq!(client(&probe()), "/home/u/.steam/steam");
        // The Flatpak's Steam beside an empty `~/.steam/steam`.
        let flatpak = flatpak_steam_root(home);
        let empty_native = probe().with_path(&home.join(".steam/steam").to_string_lossy());
        assert_eq!(client(&empty_native), "/home/u/.steam/steam");
        let with_flatpak = empty_native.with_path(&under(&flatpak, "config"));
        assert_eq!(client(&with_flatpak), "/home/u/.var/app/com.valvesoftware.Steam/.local/share/Steam");
        // A Steam in a folder of its own (another drive): the client that runs.
        let custom = Path::new("/mnt/games/Steam");
        let running = with_flatpak.with_path(&under(custom, "steam.sh")).with_running_steam_root(custom.to_path_buf());
        assert_eq!(client(&running), "/mnt/games/Steam");
        assert_eq!(client(&running.with_env("HERONITE_STEAM_DIR", "/opt/steam")), "/opt/steam");
    }

    #[test]
    fn proton_keeps_the_dll_loader_errors_in_the_log() {
        let proton = |extra: serde_json::Value| {
            let mut v = json!({"wineVersion": {"bin": "/t/GE-Proton9/proton", "name": "GE-Proton9", "type": "proton"}});
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            setup_wine_env_vars(&settings(v), "0", "/r", &FakeProbe::new("/home/u"))
        };
        assert_eq!(proton(json!({}))["WINEDEBUG"], QUIET_WINEDEBUG);
        assert_eq!(proton(json!({"verboseLogs": true}))["WINEDEBUG"], "+fixme");
        let own = proton(json!({"enviromentOptions": [{"key": "WINEDEBUG", "value": "-all"}]}));
        assert!(!own.contains_key("WINEDEBUG"));
        // Plain Wine shows its errors already.
        let wine = settings(json!({"wineVersion": {"bin": "/usr/bin/wine", "name": "Wine", "type": "wine"}}));
        assert!(!setup_wine_env_vars(&wine, "0", "/r", &FakeProbe::new("/home/u")).contains_key("WINEDEBUG"));
    }

    #[test]
    fn plain_wine_env_appends_to_user_dll_overrides() {
        let s = settings(json!({
            "wineVersion": {"bin": "/w/bin/wine", "name": "Wine", "type": "wine"},
            "winePrefix": "/pfx", "enableFsync": true,
            "enviromentOptions": [{"key":"WINEDLLOVERRIDES","value":"dxgi=n"}]
        }));
        let probe = FakeProbe::new("/h").with_path("/w/lib64").with_path("/w/lib").with_path("/w/lib64/wine").with_path("/w/lib/wine");
        let e = setup_wine_env_vars(&s, "0", "/r", &probe);
        assert_eq!(e["WINEDLLOVERRIDES"], "dxgi=n;winemenubuilder.exe=d");
        assert_eq!(e["WINEFSYNC"], "1");
        assert_eq!(e["LD_LIBRARY_PATH"], "/w/lib64:/w/lib");
        assert_eq!(e["WINEDLLPATH"], "/w/lib64/wine:/w/lib/wine");
        assert_eq!(e["ORIG_LD_LIBRARY_PATH"], "");
    }

    #[test]
    fn wrappers_follow_heroic_order() {
        let s = settings(json!({
            "useGameMode": true, "showMangohud": true,
            "wrapperOptions": [{"exe":"taskset","args":"-c 0-3"}]
        }));
        let probe = FakeProbe::new("/h").with_bin("mangohud", "/usr/bin/mangohud").with_bin("gamemoderun", "/usr/bin/gamemoderun");
        let w = build_wrappers(&s, &probe, Some("/umu"));
        assert!(w.error.is_none());
        assert_eq!(w.wrappers, ["taskset", "-c", "0-3", "/usr/bin/mangohud", "--dlsym", "/usr/bin/gamemoderun", "/umu"]);
        let missing = build_wrappers(&s, &FakeProbe::new("/h"), None);
        assert!(missing.error.unwrap().contains("mangohud"));
    }

    #[test]
    fn mako_launch_runs_inside_the_sandbox_and_outside_umu() {
        let s = settings(json!({"useGameMode": true, "showMangohud": true}));
        let probe = FakeProbe::new("/h").with_bin("mangohud", "/usr/bin/mangohud").with_bin("gamemoderun", "/usr/bin/gamemoderun");
        let sandbox = ["/bin/sh".to_string(), "-c".into(), "exec bwrap".into(), "sh".into()];
        let w = build_wrappers_in(&s, &probe, Some("/umu"), Some(&sandbox), Some("/t/mako/current/bin/mako-launch"));
        let expected = [
            "/usr/bin/mangohud",
            "--dlsym",
            "/usr/bin/gamemoderun",
            "/bin/sh",
            "-c",
            "exec bwrap",
            "sh",
            "/t/mako/current/bin/mako-launch",
            "/umu",
        ];
        assert_eq!(w.wrappers, expected);
        assert!(w.notes[0].contains("python3"), "{:?}", w.notes);
        let with_python = probe.with_bin("python3", "/usr/bin/python3");
        assert!(build_wrappers_in(&s, &with_python, None, None, Some("/m")).notes.is_empty());
        // Without MangoHud there is nothing to say.
        let plain = build_wrappers_in(&settings(json!({})), &FakeProbe::new("/h"), None, None, Some("/m"));
        assert_eq!((plain.wrappers, plain.notes), (vec!["/m".to_string()], vec![]));
    }

    #[test]
    fn a_wrapper_with_an_unclosed_quote_keeps_its_arguments() {
        let s = settings(json!({"wrapperOptions": [{"exe": "taskset", "args": "-c 0-3 --name Rafa's"}]}));
        let w = build_wrappers(&s, &FakeProbe::new("/h"), None);
        assert_eq!(w.wrappers, ["taskset", "-c", "0-3", "--name", "Rafa's"]);
    }

    #[test]
    fn mangohud_fps_limit_keeps_the_users_config() {
        let probe = FakeProbe::new("/h").with_bin("mangohud", "/usr/bin/mangohud");
        let on = settings(json!({"showMangohud": true, "heroniteFpsLimit": "60", "heroniteFpsLimitMethod": "mangohud"}));
        assert_eq!(setup_env_vars(&on, None, &probe)["MANGOHUD_CONFIG"], "read_cfg,fps_limit=60");
        let user = settings(json!({
            "showMangohud": true, "heroniteMangohudFpsLimit": "45",
            "enviromentOptions": [{"key":"MANGOHUD_CONFIG","value":"fps,frametime"}]
        }));
        assert_eq!(setup_env_vars(&user, None, &probe)["MANGOHUD_CONFIG"], "fps,frametime,fps_limit=45");
        let inherited = probe.clone().with_env("MANGOHUD_CONFIG", "read_cfg,cpu_temp");
        assert_eq!(setup_env_vars(&on, None, &inherited)["MANGOHUD_CONFIG"], "read_cfg,cpu_temp,fps_limit=60");
        for off in [
            json!({"showMangohud": true, "heroniteFpsLimit": "", "heroniteFpsLimitMethod": "mangohud"}),
            json!({"showMangohud": true, "heroniteFpsLimit": "0", "heroniteFpsLimitMethod": "mangohud"}),
            json!({"showMangohud": true, "heroniteFpsLimit": "60", "heroniteFpsLimitMethod": "dxvk", "wineVersion": {"bin": "/p/proton", "name": "P", "type": "proton"}}),
        ] {
            assert!(!setup_env_vars(&settings(off), None, &probe).contains_key("MANGOHUD_CONFIG"));
        }
    }

    #[test]
    fn mangohud_can_start_hidden() {
        let probe = FakeProbe::new("/h").with_bin("mangohud", "/usr/bin/mangohud");
        let hidden = settings(json!({"showMangohud": true, "heroniteMangohudHidden": true}));
        assert_eq!(setup_env_vars(&hidden, None, &probe)["MANGOHUD_CONFIG"], "read_cfg,no_display=1");
        assert_eq!(build_wrappers(&hidden, &probe, None).wrappers, ["/usr/bin/mangohud", "--dlsym"]);
        let limited = settings(json!({"showMangohud": true, "heroniteMangohudHidden": true, "heroniteFpsLimit": "60"}));
        assert_eq!(setup_env_vars(&limited, None, &probe)["MANGOHUD_CONFIG"], "read_cfg,no_display=1,fps_limit=60");
        let user = settings(json!({
            "showMangohud": true, "heroniteMangohudHidden": true,
            "enviromentOptions": [{"key":"MANGOHUD_CONFIG","value":"fps,frametime"}]
        }));
        assert_eq!(setup_env_vars(&user, None, &probe)["MANGOHUD_CONFIG"], "fps,frametime,no_display=1");
        // Off: the switch alone says nothing.
        let off = settings(json!({"showMangohud": false, "heroniteMangohudHidden": true}));
        assert!(!setup_env_vars(&off, None, &probe).contains_key("MANGOHUD_CONFIG"));
    }

    #[test]
    fn mangohud_limits_with_the_overlay_hidden() {
        let s = settings(json!({"heroniteFpsLimit": "50", "heroniteFpsLimitSmooth": true}));
        let probe = FakeProbe::new("/h").with_bin("mangohud", "/usr/bin/mangohud");
        assert_eq!(setup_env_vars(&s, None, &probe)["MANGOHUD_CONFIG"], "read_cfg,no_display,fps_limit=50,fps_limit_method=early");
        let w = build_wrappers(&s, &probe, None);
        assert!(w.error.is_none());
        assert_eq!(w.wrappers, ["/usr/bin/mangohud", "--dlsym"]);
    }

    #[test]
    fn one_limiter_per_launch() {
        let proton = json!({"bin": "/t/GE-Proton9/proton", "name": "GE-Proton9", "type": "proton"});
        let s = settings(json!({"wineVersion": proton, "heroniteFpsLimit": "60"}));
        let mangohud = FakeProbe::new("/h").with_bin("mangohud", "/usr/bin/mangohud");
        // Automatic: MangoHud when installed, else DXVK / VKD3D-Proton.
        assert!(setup_env_vars(&s, None, &mangohud).contains_key("MANGOHUD_CONFIG"));
        assert!(!setup_wine_env_vars(&s, "0", "/r", &mangohud).contains_key("DXVK_FRAME_RATE"));
        let bare = FakeProbe::new("/h");
        assert!(!setup_env_vars(&s, None, &bare).contains_key("MANGOHUD_CONFIG"));
        let e = setup_wine_env_vars(&s, "0", "/r", &bare);
        assert_eq!((e["DXVK_FRAME_RATE"].as_str(), e["VKD3D_FRAME_RATE"].as_str()), ("60", "60"));
        // gamescope running the game limits it; nothing else does.
        let gs = settings(json!({"wineVersion": proton, "heroniteFpsLimit": "60", "heroniteFpsLimitNoFocus": "15",
            "gamescope": {"enableUpscaling": true, "windowType": "windowed"}}));
        let both = mangohud.clone().with_bin("gamescope", "/usr/bin/gamescope");
        assert!(!setup_env_vars(&gs, None, &both).contains_key("MANGOHUD_CONFIG"));
        assert!(!setup_wine_env_vars(&gs, "0", "/r", &both).contains_key("DXVK_FRAME_RATE"));
        let w = build_wrappers(&gs, &both, None).wrappers;
        assert_eq!(w, ["/usr/bin/gamescope", "-r", "60", "-o", "15", "--"]);
        // gamescope picked for the limit alone still runs the game.
        let picked = settings(json!({"heroniteFpsLimit": "30", "heroniteFpsLimitMethod": "gamescope"}));
        assert_eq!(build_wrappers(&picked, &both, None).wrappers, ["/usr/bin/gamescope", "-r", "30", "--"]);
        // Without gamescope the pick falls back to the automatic limiter.
        assert_eq!(build_wrappers(&picked, &mangohud, None).wrappers, ["/usr/bin/mangohud", "--dlsym"]);
    }

    #[test]
    fn gamescope_hdr_and_sharpness() {
        let proton = json!({"bin": "/t/GE-Proton9/proton", "name": "GE-Proton9", "type": "proton"});
        let s = settings(json!({"wineVersion": proton, "gamescope": {"enableUpscaling": true, "windowType": "fullscreen",
            "upscaleMethod": "fsr", "sharpness": "5", "enableHdr": true}}));
        let probe = FakeProbe::new("/h").with_bin("gamescope", "/usr/bin/gamescope");
        let w = build_wrappers(&s, &probe, None).wrappers;
        assert_eq!(w, ["/usr/bin/gamescope", "-F", "fsr", "--sharpness", "5", "-f", "--hdr-enabled", "--"]);
        assert_eq!(setup_wine_env_vars(&s, "0", "/r", &probe).get("DXVK_HDR").map(String::as_str), Some("1"));
        // Before 3.12: the old flag, and no HDR (it would stop gamescope).
        let old = FakeProbe { old_gamescope: true, ..probe.clone() };
        assert_eq!(build_wrappers(&s, &old, None).wrappers, ["/usr/bin/gamescope", "-U", "--fsr-sharpness", "5", "-f", "--"]);
        // Integer scaling has no sharpness; gamescope off, no HDR anywhere.
        let mut g = s.gamescope.clone();
        g.upscale_method = "integer".into();
        assert!(!gamescope_args(&g, false, false, None).iter().any(|a| a == "--sharpness"));
        g.enable_upscaling = false;
        assert_eq!(gamescope_args(&g, false, false, None), ["--"]);
        let off = settings(json!({"wineVersion": proton, "gamescope": {"enableHdr": true}}));
        assert!(!setup_wine_env_vars(&off, "0", "/r", &probe).contains_key("DXVK_HDR"));
    }

    #[test]
    fn env_vars_and_wrapper_env() {
        let s = settings(json!({"nvidiaPrime": true, "steamRuntime": "/rt"}));
        let e = setup_env_vars(&s, Some("/games/x"), &FakeProbe::new("/h"));
        assert_eq!(e["DRI_PRIME"], "1");
        assert_eq!(e["STEAM_COMPAT_INSTALL_PATH"], "/games/x");
        assert_eq!(e["PROTONPATH"], "/rt");
        assert_eq!(e["LD_PRELOAD"], "");
        let e2 = setup_env_vars(&s, None, &FakeProbe::new("/h").with_env("LD_PRELOAD", "x"));
        assert!(!e2.contains_key("LD_PRELOAD"));
        let we = setup_wrapper_env_vars("Calluna", "legendary");
        assert_eq!(we["STORE"], "egs");
        assert_eq!(we["HEROIC_APP_SOURCE"], "epic");
        assert_eq!(we.get("GAMEID").map(String::as_str), (!cfg!(windows)).then_some("umu-0"));
    }
}
