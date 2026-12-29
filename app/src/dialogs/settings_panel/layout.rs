//! Where every setting is: its category, its block, whether it is one of the
//! less used ones, and what a search finds it by. The desktop panel, console
//! mode, "Changed" and the search all follow this one table.

use heronite_i18n::{n_, tr};
use heronite_launch::{env, fps_limit, gpu, keep_awake, mangohud};
use heronite_steam::options;

use super::logic::Section;

/// One setting, with the ones that only matter because of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Setting {
    LaunchOption,
    Args,
    Offline,
    IgnoreUpdates,
    Language,
    TargetExe,
    Env,
    SteamLine,
    Scripts,
    Companions,
    Wrappers,
    Presets,
    Logs,
    SteamRuntime,
    Preview,
    Wine,
    ProtonTool,
    Prefix,
    SharedFolders,
    Dxvk,
    Vkd3d,
    WineD3d,
    SystemLibs,
    AntiCheat,
    UmuId,
    DisableUmu,
    Sync,
    Wow64,
    GpuDevice,
    GpuVendor,
    GpuVram,
    Vsync,
    Wayland,
    Dlss,
    Fsr4,
    Xess,
    Nvapi,
    WineFsr,
    Gamescope,
    ReShade,
    FpsLimit,
    FrameGen,
    SmoothMotion,
    Reflex,
    AntiLag,
    FpsCounter,
    MangoHud,
    Replay,
    GameMode,
    KeepAwake,
    ShaderCache,
    ThreadedGl,
    Sdl,
    AntiMicroX,
    CloudSaves,
    Sandbox,
}

/// A caption and the settings of its card.
pub type Block = (&'static str, &'static [Setting]);

use Setting::*;

const START: &[Block] = &[
    (n_!("Starting"), &[LaunchOption, Args, Offline, IgnoreUpdates, Language, TargetExe]),
    (n_!("Environment variables"), &[Env]),
    ("Steam", &[SteamLine]),
    (n_!("Scripts"), &[Scripts]),
    (n_!("Programs alongside the game"), &[Companions]),
    (n_!("Wrapper command"), &[Wrappers]),
    (n_!("Presets"), &[Presets]),
    (n_!("Advanced"), &[Logs, SteamRuntime]),
    (n_!("How the game starts"), &[Preview]),
];
const COMPATIBILITY: &[Block] = &[
    (n_!("Wine / Proton"), &[Wine, ProtonTool]),
    (n_!("Prefix"), &[Prefix]),
    (n_!("Folders visible to Proton"), &[SharedFolders]),
    (n_!("Graphics and libraries"), &[Dxvk, Vkd3d, WineD3d, SystemLibs]),
    (n_!("Anti-cheat runtimes"), &[AntiCheat]),
    (n_!("Game fixes"), &[UmuId, DisableUmu]),
    (n_!("Sync"), &[Sync]),
    (n_!("Experimental"), &[Wow64]),
];
const GRAPHICS: &[Block] = &[
    (n_!("Graphics card"), &[GpuDevice, GpuVendor, GpuVram]),
    (n_!("Screen"), &[Vsync, Wayland]),
    (n_!("Upscalers"), &[Dlss, Fsr4, Xess, Nvapi, WineFsr]),
    ("gamescope", &[Gamescope]),
    ("ReShade", &[ReShade]),
];
const PERFORMANCE: &[Block] = &[
    (n_!("Frame rate"), &[FpsLimit, FrameGen, SmoothMotion]),
    (n_!("Latency"), &[Reflex, AntiLag]),
    (n_!("On screen"), &[FpsCounter, MangoHud]),
    (n_!("Replay"), &[Replay]),
    (n_!("System"), &[GameMode, KeepAwake, ShaderCache, ThreadedGl]),
];
const CONTROLLER: &[Block] = &[(n_!("Controller"), &[Sdl]), (n_!("AntiMicroX profiles"), &[AntiMicroX])];
const SAVES: &[Block] = &[(n_!("Cloud saves"), &[CloudSaves])];
const SANDBOX: &[Block] = &[(n_!("Sandbox"), &[Sandbox])];

/// The blocks of `section`, in order. `defaults`: of Game defaults, which has
/// no Controller category ([`super::logic::default_sections`]).
pub fn blocks(section: Section, defaults: bool) -> Vec<Block> {
    match section {
        Section::General => Vec::new(),
        Section::Start => START.to_vec(),
        Section::Compatibility if defaults => COMPATIBILITY.iter().chain(CONTROLLER).copied().collect(),
        Section::Compatibility => COMPATIBILITY.to_vec(),
        Section::Graphics => GRAPHICS.to_vec(),
        Section::Performance => PERFORMANCE.to_vec(),
        Section::Controller => CONTROLLER.to_vec(),
        Section::Saves => SAVES.to_vec(),
        Section::Sandbox => SANDBOX.to_vec(),
    }
}

impl Setting {
    /// Few games need it: it folds under "More options" at the end of its
    /// category, unless it is changed.
    pub fn rare(self) -> bool {
        matches!(
            self,
            Language
                | TargetExe
                | Scripts
                | Companions
                | Wrappers
                | Presets
                | Logs
                | SteamRuntime
                | Preview
                | WineD3d
                | SystemLibs
                | UmuId
                | DisableUmu
                | Sync
                | Wow64
                | GpuVendor
                | GpuVram
                | KeepAwake
                | ShaderCache
                | ThreadedGl
        )
    }

    /// Its name, as its row says it.
    pub fn name(self) -> &'static str {
        match self {
            LaunchOption => tr!("Start with"),
            Args => tr!("Game arguments"),
            Offline => tr!("Play offline"),
            IgnoreUpdates => tr!("Ignore updates"),
            Language => tr!("Game language"),
            TargetExe => tr!("Alternative executable"),
            Env => tr!("Environment variables"),
            SteamLine => tr!("Steam launch options"),
            Scripts => tr!("Scripts"),
            Companions => tr!("Programs alongside the game"),
            Wrappers => tr!("Wrapper command"),
            Presets => tr!("Presets"),
            Logs => tr!("Detailed logs"),
            SteamRuntime => tr!("Steam Runtime"),
            Preview => tr!("Command and variables"),
            Wine => tr!("Wine / Proton"),
            ProtonTool => tr!("Compatibility tool"),
            Prefix => tr!("Prefix"),
            SharedFolders => tr!("Folders visible to Proton"),
            Dxvk => "DXVK",
            Vkd3d => "VKD3D",
            WineD3d => "WineD3D",
            SystemLibs => tr!("Prefer system libraries"),
            AntiCheat => tr!("Anti-cheat runtimes"),
            UmuId => tr!("umu ID"),
            DisableUmu => tr!("Disable umu"),
            Sync => tr!("Sync"),
            Wow64 => "WoW64",
            GpuDevice => tr!("Draws the game"),
            GpuVendor => tr!("Card maker the game sees"),
            GpuVram => tr!("Video memory the game sees"),
            Vsync => tr!("VSync"),
            Wayland => tr!("Wayland driver"),
            Dlss => tr!("Newest DLSS"),
            Fsr4 => tr!("FSR 4"),
            Xess => tr!("Newest XeSS"),
            Nvapi => "NVAPI",
            WineFsr => tr!("Wine FSR"),
            Gamescope => tr!("gamescope"),
            ReShade => "ReShade",
            FpsLimit => tr!("Maximum FPS"),
            FrameGen => tr!("Frame generation"),
            SmoothMotion => tr!("Smooth Motion"),
            Reflex => tr!("Reflex in Vulkan games"),
            AntiLag => tr!("Anti-Lag"),
            FpsCounter => tr!("FPS counter"),
            MangoHud => "MangoHud",
            Replay => tr!("Keep a replay of this game"),
            GameMode => "GameMode",
            KeepAwake => tr!("Keep the computer awake"),
            ShaderCache => tr!("Bigger shader cache"),
            ThreadedGl => tr!("Threaded OpenGL"),
            Sdl => tr!("Read controllers through SDL"),
            AntiMicroX => tr!("AntiMicroX profiles"),
            CloudSaves => tr!("Cloud saves"),
            Sandbox => tr!("Run in a sandbox"),
        }
    }

    /// What else a search finds it by: the labels inside it (as shown, so
    /// translated too) and the words people use for it.
    fn labels(self) -> &'static [&'static str] {
        match self {
            Args => &["parameters", "options"],
            Env => &["env", "NAME"],
            SteamLine => &["%command%"],
            Scripts => &["Before the game starts", "After the game exits"],
            Companions => &["trainer"],
            Logs => &["Proton logs"],
            Preview => &["How the game starts", "Command"],
            Wine => &["Version", "ProtonDB", "GE-Proton", "runner"],
            ProtonTool => &["Version", "ProtonDB", "GE-Proton", "Wine / Proton"],
            Prefix => &["Winecfg", "Winetricks", "Run .exe in prefix", "Open prefix folder", "Prefix folder", "drive_c"],
            AntiCheat => &["BattlEye", "Easy Anti-Cheat", "EAC"],
            UmuId => &["protonfixes"],
            Sync => &["NTSync", "Fsync", "Esync"],
            GpuDevice => &["Graphics card", "GPU", "PRIME"],
            Vsync => &["tearing"],
            Wayland => &["HDR", "X11"],
            Dlss => &["DLSS model", "Show the DLSS indicator", "Upscaling"],
            Fsr4 => &["Show the FSR indicator", "Upscaling"],
            Xess => &["Upscaling"],
            Nvapi => &["DXVK-NVAPI", "DLSS"],
            WineFsr => &["FSR sharpness", "Upscaling"],
            Gamescope => &[
                "Upscale method",
                "Sharpness",
                "Game width",
                "Game height",
                "Screen width",
                "Screen height",
                "Window",
                "Fullscreen",
                "HDR",
                "Keep the mouse in the game",
                "Extra gamescope options",
                "Upscaling",
                "resolution",
            ],
            FpsLimit => &["FPS limit", "Limited by", "Frame pacing", "framerate", "cap"],
            FrameGen => &["Method", "Multiplier", "MAKO FG", "Lossless Scaling (lsfg-vk)", "lsfg"],
            FpsCounter | MangoHud => &["overlay", "HUD"],
            ShaderCache => &["stutter"],
            Sdl => &["gamepad"],
            AntiMicroX => &["gamepad"],
            CloudSaves => {
                &["Saves folder", "Sync now", "Restore protected saves", "Sync automatically", "Quick sync menu on the game page"]
            }
            Sandbox => &[
                "Advanced sandbox settings",
                "Use system home directory",
                "Internet and local network",
                "Write to the game's folder",
                "Every device",
                "Folders visible to Proton",
                "Additional paths",
                "bubblewrap",
            ],
            _ => &[],
        }
    }

    /// Whether `label` (in English) is one of the labels inside it.
    pub fn has_label(self, label: &str) -> bool {
        self.labels().contains(&label)
    }

    /// The text a search looks in: the setting, its block and its category,
    /// in the app's language and in English.
    pub fn haystack(self, heading: &str, section: Section) -> String {
        let mut out = vec![self.name().to_string(), heading.to_string(), heronite_i18n::tr(heading).to_string(), section.label().into()];
        out.push(format!("{self:?} {section:?}"));
        for l in self.labels() {
            out.push((*l).to_string());
            out.push(heronite_i18n::tr(l).to_string());
        }
        heronite_data::fuzzy::fold(&out.join(" \u{b7} "))
    }

    /// The groups of [`super::changes`] it shows.
    pub fn groups(self) -> &'static [&'static str] {
        match self {
            LaunchOption => &["launch-option"],
            Args => &["launcherArgs"],
            Offline => &["offlineMode"],
            IgnoreUpdates => &["ignoreGameUpdates"],
            Language => &["language"],
            TargetExe => &["targetExe"],
            Env => &["enviromentOptions"],
            Scripts => &["beforeScript", "afterScript"],
            Companions => &["companions"],
            Wrappers => &["wrapperOptions"],
            Logs => &["verboseLogs"],
            SteamRuntime => &["steam-runtime"],
            Wine => &["wine-version", "crossoverBottle"],
            SharedFolders => &["shared-folders"],
            Dxvk => &["autoInstallDxvk"],
            Vkd3d => &["autoInstallVkd3d"],
            WineD3d => &[options::KEY_WINED3D],
            SystemLibs => &["preferSystemLibs"],
            AntiCheat => &["battlEyeRuntime", "eacRuntime"],
            UmuId => &["umuId"],
            DisableUmu => &["disableUMU"],
            Sync => &["sync"],
            Wow64 => &["enableWoW64"],
            GpuDevice => &["gpu-device", "gpu-preference"],
            GpuVendor => &["gpu-vendor"],
            GpuVram => &["gpu-vram"],
            Vsync => &["gpu-vsync"],
            Wayland => &["enableWineWayland", "enableHDR"],
            Dlss => &[gpu::KEY_DLSS_UPGRADE, "gpu-dlss-preset", gpu::KEY_DLSS_INDICATOR],
            Fsr4 => &[gpu::KEY_FSR4_UPGRADE, gpu::KEY_FSR4_INDICATOR],
            Xess => &[gpu::KEY_XESS_UPGRADE],
            Nvapi => &["autoInstallDxvkNvapi", options::KEY_NVAPI],
            WineFsr => &["enableFSR", "fsr-sharpness"],
            Gamescope => &["gamescope"],
            FpsLimit => &["fps"],
            FrameGen => &["frame-gen"],
            SmoothMotion => &[gpu::KEY_SMOOTH_MOTION],
            Reflex => &[gpu::KEY_REFLEX],
            AntiLag => &[gpu::KEY_ANTI_LAG],
            FpsCounter => &["showFps"],
            MangoHud => &["showMangohud", fps_limit::KEY_MANGOHUD_HIDDEN, mangohud::steam::KEY],
            GameMode => &["useGameMode"],
            KeepAwake => &[keep_awake::KEY],
            ShaderCache => &[gpu::KEY_SHADER_CACHE],
            ThreadedGl => &[gpu::KEY_GLTHREAD],
            Sdl => &[env::KEY_PREFER_SDL],
            AntiMicroX => &["antimicrox"],
            CloudSaves => &["autoSyncSaves", "enableQuickSavesMenu"],
            Sandbox => &["sandbox"],
            // Not settings of the game's file: Steam's, the prefix's folder,
            // the app's, or nothing to change.
            SteamLine | Presets | Preview | ProtonTool | Prefix | ReShade | Replay => &[],
        }
    }

    /// The group whose reset sits in the caption: the setting is its whole card.
    pub fn caption_mark(self) -> Option<&'static str> {
        match self {
            Env => Some("enviromentOptions"),
            Wrappers => Some("wrapperOptions"),
            Companions => Some("companions"),
            AntiMicroX => Some("antimicrox"),
            SharedFolders => Some("shared-folders"),
            Sync => Some("sync"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{blocks, Section, Setting};
    use std::collections::HashSet;

    const SECTIONS: [Section; 7] = [
        Section::Start,
        Section::Compatibility,
        Section::Graphics,
        Section::Performance,
        Section::Controller,
        Section::Saves,
        Section::Sandbox,
    ];

    fn all() -> Vec<Setting> {
        SECTIONS.iter().flat_map(|s| blocks(*s, false)).flat_map(|(_, list)| list.iter().copied()).collect()
    }

    #[test]
    fn every_setting_and_group_has_one_place() {
        let settings = all();
        let unique: HashSet<Setting> = settings.iter().copied().collect();
        assert_eq!(unique.len(), settings.len(), "a setting is in two blocks");
        assert_eq!(settings.len(), Setting::Sandbox as usize + 1, "a setting is in no block");
        let mut shown: Vec<&str> = settings.iter().flat_map(|s| s.groups().iter().copied()).collect();
        shown.sort_unstable();
        let mut groups: Vec<&str> = super::super::changes::ids().collect();
        groups.sort_unstable();
        assert_eq!(shown, groups, "every group that can change shows in exactly one setting");
    }
}
