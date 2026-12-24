use std::rc::Rc;

use gpui_kit::*;
use heronite_i18n::tr;
use serde_json::Value;

use super::super::advanced::{ENV, WRAPPERS};
use super::super::layout::Setting;
use super::super::logic::{self, launcher_args_error};
use super::{item, Act, Item, SettingsPanel};
use crate::console::list::Row;
use crate::icons::Icon;

impl SettingsPanel {
    /// The console rows of `setting`, one this game has ([`Self::has`]).
    pub(super) fn c_setting(&self, setting: Setting, cx: &App) -> Vec<Item> {
        use Setting as S;
        let steam = self.is_steam();
        // A Steam game whose launch options cannot change now.
        let off = steam && !self.steam_fields_editable();
        let toggle = |key, default, label: &str, desc: &str| vec![self.c_toggle(key, default, label, Some(desc), off)];
        match setting {
            S::LaunchOption => {
                let (names, index) = self.launch_option_choices();
                vec![item(
                    Row::choice("c:launch-option", tr!("Start with"), names, index)
                        .icon(Icon::PlayArrow)
                        .desc(tr!("A mode the game offers, or a playable DLC")),
                    Act::Choice(Rc::new(|this, i, cx| this.pick_launch_option(i, cx))),
                )]
            }
            S::Args => {
                let err = launcher_args_error(&self.input_text("launcherArgs", cx));
                let mut it = self.c_text("launcherArgs", tr!("Game arguments"), cx);
                it.row = it.row.desc(if err.is_empty() { tr!("Added after the game's command, like -nolauncher") } else { err });
                vec![it]
            }
            S::Offline => toggle("offlineMode", false, tr!("Play offline"), tr!("Starts without signing in to Epic")),
            S::IgnoreUpdates => toggle("ignoreGameUpdates", false, tr!("Ignore updates"), tr!("Play even when an update is waiting")),
            S::Language => {
                let mut it = self.c_text("language", tr!("Game language"), cx);
                it.row = it.row.desc(tr!("A code like en or pt-BR; empty: the app's language. Not every game reads it."));
                vec![it]
            }
            S::TargetExe => vec![self.c_path("targetExe", tr!("Alternative executable"), false, cx)],
            S::Env => self.c_pairs(ENV),
            S::Wrappers => self.c_pairs(WRAPPERS),
            S::SteamLine => vec![self.c_text("steamLine", tr!("Steam launch options"), cx)],
            S::Scripts => [
                ("beforeScript", tr!("Before the game starts"), "beforeLaunchScriptPath"),
                ("afterScript", tr!("After the game exits"), "afterLaunchScriptPath"),
            ]
            .into_iter()
            .map(|(id, label, key)| {
                let mut script = self.c_path(id, label, false, cx);
                if let Some(why) = self.steam_script_problem(key) {
                    script.row = script.row.desc(why).danger();
                }
                script
            })
            .collect(),
            S::Companions => self.c_companions(),
            S::Presets => self.c_presets(off),
            S::Logs if steam => toggle("verboseLogs", false, tr!("Proton logs"), tr!("Writes steam-<app id>.log in your home folder")),
            S::Logs => toggle("verboseLogs", true, tr!("Detailed logs"), tr!("More detail in the game's log, for troubleshooting")),
            S::SteamRuntime => vec![self.c_steam_runtime()],
            S::Preview => self.c_preview(),
            S::Wine => self.c_wine(cx),
            S::ProtonTool => self.c_proton_tool(),
            S::Prefix if steam => self.c_steam_prefix(),
            S::Prefix => self.c_prefix(cx),
            S::SharedFolders => self.c_shared_folders(),
            S::Dxvk => {
                let (about, needed) = self.dxvk_help();
                vec![self.c_toggle("autoInstallDxvk", false, "DXVK", Some(about), needed || self.tool_toggle.is_some())]
            }
            S::Vkd3d => vec![self.c_toggle(
                "autoInstallVkd3d",
                false,
                "VKD3D",
                Some(tr!("DirectX 12 through Vulkan (needs DXVK)")),
                !self.flag("autoInstallDxvk", false) || self.tool_toggle.is_some(),
            )],
            S::Nvapi if steam => toggle(heronite_steam::options::KEY_NVAPI, false, "NVAPI", tr!("DLSS and other NVIDIA features")),
            S::Nvapi => vec![self.c_toggle(
                "autoInstallDxvkNvapi",
                false,
                "DXVK-NVAPI",
                Some(tr!("DLSS and other NVIDIA features (needs DXVK)")),
                !self.flag("autoInstallDxvk", false) || self.tool_toggle.is_some(),
            )],
            S::WineD3d => toggle(
                heronite_steam::options::KEY_WINED3D,
                false,
                "WineD3D",
                tr!("OpenGL instead of DXVK and VKD3D: slower, but can help games that misbehave on Vulkan"),
            ),
            S::SystemLibs => toggle(
                "preferSystemLibs",
                false,
                tr!("Prefer system libraries"),
                tr!("Uses this computer's libraries instead of the ones shipped with this Wine build"),
            ),
            S::AntiCheat => {
                let note = |on: bool, installed: bool| (on && !installed).then(|| tr!("Downloaded before the next launch"));
                let be = note(self.flag("battlEyeRuntime", false), self.runtimes.0);
                let eac = note(self.flag("eacRuntime", false), self.runtimes.1);
                vec![
                    self.c_toggle("battlEyeRuntime", false, "BattlEye", be, false),
                    self.c_toggle("eacRuntime", false, "Easy Anti-Cheat", eac, false),
                ]
            }
            S::UmuId => self.c_fixes(cx),
            S::DisableUmu => toggle("disableUMU", false, tr!("Disable umu"), tr!("Runs Proton directly, without umu and its game fixes")),
            S::Sync => vec![self.c_sync(steam)],
            S::Wow64 => toggle("enableWoW64", false, "WoW64", tr!("32-bit games on 64-bit Wine; can break older games")),
            S::Wayland => {
                let about = if steam {
                    tr!("Proton 10 or newer, or GE-Proton")
                } else {
                    tr!("Runs the game on Wayland instead of X11; needs a Wine build that has it")
                };
                let mut v = toggle("enableWineWayland", false, tr!("Wayland driver"), about);
                let hdr = self.c_toggle("enableHDR", false, "HDR", Some(tr!("The screen and the game must support it")), off);
                // On without the driver (typed by hand): it can still be turned off.
                let alone = self.flag("enableHDR", false) && !self.flag("enableWineWayland", false);
                v.push(if alone { hdr } else { hdr.under("t:enableWineWayland") });
                v
            }
            S::GpuDevice
            | S::GpuVendor
            | S::GpuVram
            | S::Vsync
            | S::Dlss
            | S::Fsr4
            | S::Xess
            | S::SmoothMotion
            | S::Reflex
            | S::AntiLag
            | S::ShaderCache
            | S::ThreadedGl => self.c_gpu(setting, off),
            S::WineFsr => self.c_fsr(),
            S::Gamescope if off => {
                let on = self.gs_flag("enableUpscaling");
                vec![Self::c_info("gamescope-off", tr!("gamescope"), if on { tr!("On") } else { tr!("Off") })]
            }
            S::Gamescope => self.c_gamescope(cx),
            // Installed and set up on the desktop.
            S::ReShade => Vec::new(),
            S::FpsLimit => self.c_fps(steam),
            S::FrameGen => self.c_frame_gen(steam, cx),
            S::FpsCounter => toggle("showFps", false, tr!("FPS counter"), tr!("A small counter for DirectX 9 to 11 games")),
            S::MangoHud => vec![self.c_mangohud(off)],
            S::Replay => self.c_replay(cx),
            S::GameMode => toggle("useGameMode", false, "GameMode", tr!("System tweaks while the game runs (needs GameMode)")),
            S::KeepAwake => toggle(
                heronite_launch::keep_awake::KEY,
                true,
                tr!("Keep the computer awake"),
                tr!("A controller does not count as activity, so the computer could sleep mid-game"),
            ),
            S::Sdl => toggle(
                heronite_launch::env::KEY_PREFER_SDL,
                false,
                tr!("Read controllers through SDL"),
                tr!("Fixes a controller the game misses or buttons that repeat; PlayStation extras (gyro, touchpad) stop working"),
            ),
            S::AntiMicroX => self.c_antimicrox(),
            S::CloudSaves => self.c_saves(cx),
            S::Sandbox => self.c_sandbox(),
        }
    }

    fn c_steam_runtime(&self) -> Item {
        let current = match self.settings.get("steamRuntime") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => "none".to_string(),
        };
        let mut opts: Vec<SharedString> = vec![tr!("None").into()];
        opts.extend(logic::STEAM_RUNTIMES.iter().map(|(_, n)| SharedString::from(*n)));
        let index = logic::STEAM_RUNTIMES.iter().position(|(id, _)| *id == current).map_or(0, |i| i + 1);
        item(
            Row::choice("c:runtime", tr!("Steam Runtime"), opts, index)
                .desc(tr!("Steam's libraries for Linux games; can help a game that misses some")),
            Act::Choice(Rc::new(|this, i, cx| {
                let val = if i == 0 { Value::Bool(false) } else { Value::String(logic::STEAM_RUNTIMES[i - 1].0.into()) };
                this.set("steamRuntime", val, cx);
            })),
        )
    }
}
