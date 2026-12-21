//! Full emulator catalog (port of `emulation/catalog.ts`).

use std::sync::OnceLock;

use heronite_launch::emulators as launch_catalog;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EmulatorDefinitionProfile {
    pub id: String,
    pub name: String,
    pub platform_id: String,
    pub platform_name: String,
    pub extensions: Vec<String>,
    pub arguments: String,
    /// RetroArch cores that run it, by file stem (`snes9x_libretro`), the
    /// preferred one first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cores: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_indicator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rom_glob: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlist_extensions: Option<Vec<String>>,
    /// 'emulator' | 'rom'
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EmulatorDefinition {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    /// Executable names of this system (`pcsx2-qt`; `pcsx2-qt.exe` on
    /// Windows).
    pub binaries: Vec<String>,
    /// Folders a Windows install is usually in (empty elsewhere).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub install_folders: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flatpak_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_dir_hints: Option<Vec<String>>,
    pub profiles: Vec<EmulatorDefinitionProfile>,
}

struct P {
    id: &'static str,
    name: &'static str,
    platform_id: &'static str,
    platform_name: &'static str,
    ext: &'static [&'static str],
    cart: bool,
    cores: &'static [&'static str],
    folder_indicator: Option<&'static str>,
    playlists: Option<&'static [&'static str]>,
}

const fn p(
    id: &'static str,
    name: &'static str,
    platform_id: &'static str,
    platform_name: &'static str,
    ext: &'static [&'static str],
) -> P {
    P { id, name, platform_id, platform_name, ext, cart: false, cores: &[], folder_indicator: None, playlists: None }
}

impl P {
    const fn cart(mut self) -> Self {
        self.cart = true;
        self
    }
    const fn playlists(mut self, v: &'static [&'static str]) -> Self {
        self.playlists = Some(v);
        self
    }
    const fn indicator(mut self, v: &'static str) -> Self {
        self.folder_indicator = Some(v);
        self
    }
}

const fn ra(
    id: &'static str,
    name: &'static str,
    platform_id: &'static str,
    platform_name: &'static str,
    cores: &'static [&'static str],
    ext: &'static [&'static str],
) -> P {
    P { cores, ..p(id, name, platform_id, platform_name, ext) }
}

struct D {
    id: &'static str,
    name: &'static str,
    website: Option<&'static str>,
    binaries: &'static [&'static str],
    win_binaries: &'static [&'static str],
    win_folders: &'static [&'static str],
    core_dir_hints: Option<&'static [&'static str]>,
    profiles: &'static [P],
}

// The RetroArch cores of each system, the preferred one first: a profile
// takes the first one installed, so the others stand in for it.
const NES_CORES: &[&str] = &["nestopia_libretro", "fceumm_libretro", "mesen_libretro", "quicknes_libretro"];
const SNES_CORES: &[&str] = &["snes9x_libretro", "bsnes_libretro", "bsnes_hd_beta_libretro", "snes9x2010_libretro", "mesen-s_libretro"];
const GB_CORES: &[&str] = &["gambatte_libretro", "sameboy_libretro", "gearboy_libretro", "mgba_libretro"];
const GBA_CORES: &[&str] = &["mgba_libretro", "vbam_libretro", "vba_next_libretro", "gpsp_libretro"];
const N64_CORES: &[&str] = &["mupen64plus_next_libretro", "parallel_n64_libretro"];
const NDS_CORES: &[&str] = &["melonds_libretro", "melondsds_libretro", "desmume_libretro", "desmume2015_libretro"];
const MD_CORES: &[&str] = &["genesis_plus_gx_libretro", "genesis_plus_gx_wide_libretro", "picodrive_libretro", "blastem_libretro"];
const MS_CORES: &[&str] =
    &["genesis_plus_gx_libretro", "genesis_plus_gx_wide_libretro", "picodrive_libretro", "gearsystem_libretro", "smsplus_libretro"];
const GG_CORES: &[&str] = &["genesis_plus_gx_libretro", "genesis_plus_gx_wide_libretro", "gearsystem_libretro", "smsplus_libretro"];
const SATURN_CORES: &[&str] = &["mednafen_saturn_libretro", "kronos_libretro", "yabasanshiro_libretro", "yabause_libretro"];
const PS1_CORES: &[&str] = &["pcsx_rearmed_libretro", "swanstation_libretro", "mednafen_psx_hw_libretro", "mednafen_psx_libretro"];
const PCE_CORES: &[&str] = &["mednafen_pce_fast_libretro", "mednafen_pce_libretro", "mednafen_supergrafx_libretro"];
const NGP_CORES: &[&str] = &["mednafen_ngp_libretro", "race_libretro"];
const LYNX_CORES: &[&str] = &["mednafen_lynx_libretro", "handy_libretro"];
const A2600_CORES: &[&str] = &["stella_libretro", "stella2014_libretro"];

static TABLE: &[D] = &[
    D {
        id: "dolphin",
        name: "Dolphin",
        website: Some("https://dolphin-emu.org/"),
        // Not `dolphin`: on Linux that is KDE's file manager.
        binaries: &["dolphin-emu"],
        win_binaries: &["Dolphin.exe"],
        win_folders: &["Dolphin", "Dolphin-x64", "Dolphin Emulator"],
        core_dir_hints: None,
        profiles: &[
            p(
                "gamecube",
                "Nintendo GameCube",
                "nintendo_gamecube",
                "Nintendo GameCube",
                &["elf", "dol", "gcm", "tgc", "ciso", "gcz", "iso", "wad", "rvz", "wia", "m3u"],
            )
            .playlists(&["m3u"]),
            p(
                "wii",
                "Nintendo Wii",
                "nintendo_wii",
                "Nintendo Wii",
                &["elf", "dol", "tgc", "wbfs", "ciso", "gcz", "iso", "wad", "rvz", "wia", "m3u"],
            )
            .playlists(&["m3u"]),
        ],
    },
    D {
        id: "pcsx2",
        name: "PCSX2",
        website: Some("https://pcsx2.net/"),
        binaries: &["pcsx2-qt", "pcsx2"],
        win_binaries: &["pcsx2-qt.exe", "pcsx2-qtx64-avx2.exe", "pcsx2-qtx64.exe"],
        win_folders: &["PCSX2"],
        core_dir_hints: None,
        profiles: &[p(
            "ps2",
            "PlayStation 2",
            "sony_playstation2",
            "PlayStation 2",
            &["iso", "bin", "mdf", "img", "chd", "cso", "gz", "m3u"],
        )
        .playlists(&["m3u", "cue"])],
    },
    D {
        id: "duckstation",
        name: "DuckStation",
        website: Some("https://www.duckstation.org/"),
        binaries: &["duckstation-qt", "duckstation"],
        win_binaries: &["duckstation-qt-x64-ReleaseLTCG.exe", "duckstation-qt.exe"],
        win_folders: &["DuckStation"],
        core_dir_hints: None,
        profiles: &[p("ps1", "PlayStation", "sony_playstation", "PlayStation", &["iso", "bin", "img", "chd", "pbp", "ecm", "m3u", "cue"])
            .playlists(&["cue", "m3u"])],
    },
    D {
        id: "ppsspp",
        name: "PPSSPP",
        website: Some("https://www.ppsspp.org/"),
        binaries: &["PPSSPPSDL", "ppsspp", "ppsspp-sdl"],
        win_binaries: &["PPSSPPWindows64.exe", "PPSSPPWindows.exe"],
        win_folders: &["PPSSPP"],
        core_dir_hints: None,
        profiles: &[p("psp", "PlayStation Portable", "sony_psp", "PlayStation Portable", &["iso", "cso", "pbp", "prx", "elf", "chd"])],
    },
    D {
        id: "rpcs3",
        name: "RPCS3",
        website: Some("https://rpcs3.net/"),
        binaries: &["rpcs3"],
        win_binaries: &["rpcs3.exe"],
        win_folders: &["RPCS3"],
        core_dir_hints: None,
        profiles: &[p("ps3", "PlayStation 3", "sony_playstation3", "PlayStation 3", &["iso", "pkg"]).indicator("EBOOT.BIN")],
    },
    D {
        id: "cemu",
        name: "Cemu",
        website: Some("https://cemu.info/"),
        binaries: &["cemu", "Cemu"],
        win_binaries: &["Cemu.exe"],
        win_folders: &["Cemu"],
        core_dir_hints: None,
        profiles: &[p("wiiu", "Nintendo Wii U", "nintendo_wiiu", "Nintendo Wii U", &["wud", "wux", "iso", "wad", "rpx", "elf"])],
    },
    D {
        id: "ryujinx",
        name: "Ryujinx",
        website: Some("https://ryujinx.org/"),
        binaries: &["ryujinx", "Ryujinx"],
        win_binaries: &["Ryujinx.exe"],
        win_folders: &["Ryujinx"],
        core_dir_hints: None,
        profiles: &[p("switch", "Nintendo Switch", "nintendo_switch", "Nintendo Switch", &["nsp", "xci", "nca", "nro", "nso"])],
    },
    D {
        id: "eden",
        name: "Eden",
        website: Some("https://eden-emu.dev/"),
        binaries: &["eden", "eden-cli"],
        win_binaries: &["eden.exe", "eden-cli.exe"],
        win_folders: &["Eden"],
        core_dir_hints: None,
        profiles: &[p("switch", "Nintendo Switch", "nintendo_switch", "Nintendo Switch", &["nsp", "xci", "nca", "nro", "nso"])],
    },
    D {
        id: "xemu",
        name: "Xemu",
        website: Some("https://xemu.app/"),
        binaries: &["xemu"],
        win_binaries: &["xemu.exe"],
        win_folders: &["xemu"],
        core_dir_hints: None,
        profiles: &[p("xbox", "Xbox", "microsoft_xbox", "Xbox", &["iso", "xiso"])],
    },
    D {
        id: "xenia",
        name: "Xenia",
        website: Some("https://github.com/has207/xenia-edge"),
        // Xenia Edge (its AUR package's name), Canary, then master.
        binaries: &["xenia_edge", "xenia_canary", "xenia"],
        win_binaries: &["xenia_edge.exe", "xenia_canary.exe", "xenia.exe"],
        win_folders: &["xenia_edge", "xenia_canary", "xenia-canary", "Xenia"],
        core_dir_hints: None,
        // Disc images and archives, and extracted games (`default.xex`).
        profiles: &[p("x360", "Xbox 360", "microsoft_xbox360", "Xbox 360", &["iso", "xex", "zar"]).indicator("default.xex")],
    },
    D {
        id: "melonds",
        name: "melonDS",
        website: Some("https://melonds.kuribo64.net/"),
        binaries: &["melonDS", "melonds"],
        win_binaries: &["melonDS.exe"],
        win_folders: &["melonDS"],
        core_dir_hints: None,
        profiles: &[p("nds", "Nintendo DS", "nintendo_ds", "Nintendo DS", &["nds", "dsi", "ids"]).cart()],
    },
    D {
        id: "mgba",
        name: "mGBA",
        website: Some("https://mgba.io/"),
        binaries: &["mgba-qt", "mgba"],
        win_binaries: &["mGBA.exe"],
        win_folders: &["mGBA"],
        core_dir_hints: None,
        profiles: &[
            p("gba", "Game Boy Advance", "nintendo_gameboyadvance", "Game Boy Advance", &["gba", "agb", "mb", "bin"]).cart(),
            p("gb", "Game Boy / Color", "nintendo_gameboy", "Game Boy", &["gb", "gbc", "sgb", "bin"]).cart(),
        ],
    },
    D {
        id: "flycast",
        name: "Flycast",
        website: Some("https://github.com/flyinghead/flycast"),
        binaries: &["flycast"],
        win_binaries: &["flycast.exe"],
        win_folders: &["Flycast"],
        core_dir_hints: None,
        profiles: &[p("dreamcast", "Dreamcast", "sega_dreamcast", "Dreamcast", &["gdi", "cdi", "chd", "cue", "iso", "m3u"])
            .playlists(&["gdi", "cue", "m3u"])],
    },
    D {
        id: "mame",
        name: "MAME",
        website: Some("https://www.mamedev.org/"),
        binaries: &["mame", "mame-mame"],
        win_binaries: &["mame.exe", "mame64.exe"],
        win_folders: &["MAME"],
        core_dir_hints: None,
        profiles: &[p("arcade", "Arcade", "arcade", "Arcade", &["zip", "7z"])],
    },
    D {
        id: "scummvm",
        name: "ScummVM",
        website: Some("https://www.scummvm.org/"),
        binaries: &["scummvm"],
        win_binaries: &["scummvm.exe"],
        win_folders: &["ScummVM"],
        core_dir_hints: None,
        profiles: &[p("scumm", "ScummVM", "pc", "PC", &["scummvm"])],
    },
    D {
        id: "vita3k",
        name: "Vita3K",
        website: Some("https://vita3k.org/"),
        binaries: &["Vita3K", "vita3k"],
        win_binaries: &["Vita3K.exe"],
        win_folders: &["Vita3K"],
        core_dir_hints: None,
        profiles: &[p("vita", "PlayStation Vita", "sony_psvita", "PlayStation Vita", &["vpk"]).indicator("eboot.bin")],
    },
    D {
        id: "shadps4",
        name: "shadPS4",
        website: Some("https://shadps4.net/"),
        binaries: &["shadps4", "ShadPS4"],
        win_binaries: &["shadPS4.exe", "shadPS4QtLauncher.exe"],
        win_folders: &["shadPS4"],
        core_dir_hints: None,
        profiles: &[p("ps4", "PlayStation 4", "sony_playstation4", "PlayStation 4", &["pkg"]).indicator("eboot.bin")],
    },
    D {
        id: "azahar",
        name: "Azahar",
        website: Some("https://azahar-emu.org/"),
        binaries: &["azahar", "citra", "citra-qt"],
        win_binaries: &["azahar.exe", "citra-qt.exe"],
        win_folders: &["Azahar", "Citra"],
        core_dir_hints: None,
        profiles: &[p("3ds", "Nintendo 3DS", "nintendo_3ds", "Nintendo 3DS", &["3ds", "3dsx", "cci", "cxi", "app", "cia"]).cart()],
    },
    D {
        id: "mupen64plus",
        name: "Mupen64Plus",
        website: Some("https://mupen64plus.org/"),
        binaries: &["mupen64plus"],
        win_binaries: &["mupen64plus.exe", "mupen64plus-ui-console.exe"],
        win_folders: &["Mupen64Plus"],
        core_dir_hints: None,
        profiles: &[p("n64", "Nintendo 64", "nintendo_64", "Nintendo 64", &["n64", "v64", "z64"])],
    },
    D {
        id: "m64py",
        name: "M64Py",
        website: Some("https://m64py.sourceforge.net/"),
        binaries: &["m64py"],
        win_binaries: &["m64py.exe"],
        win_folders: &["M64Py"],
        core_dir_hints: None,
        profiles: &[p("n64", "Nintendo 64", "nintendo_64", "Nintendo 64", &["n64", "v64", "z64"]).cart()],
    },
    D {
        id: "gopher64",
        name: "gopher64",
        website: Some("https://github.com/gopher64/gopher64"),
        binaries: &["gopher64", "gopher64-linux-x86_64"],
        win_binaries: &["gopher64-windows-x86_64.exe", "gopher64.exe"],
        win_folders: &["gopher64"],
        core_dir_hints: None,
        profiles: &[p("n64", "Nintendo 64", "nintendo_64", "Nintendo 64", &["n64", "v64", "z64"]).cart()],
    },
    D {
        id: "epsxe",
        name: "ePSXe",
        website: Some("https://www.epsxe.com/"),
        // The Linux builds (2.0.5 is the last): 64-bit and 32-bit.
        binaries: &["epsxe_x64", "ePSXe", "epsxe"],
        win_binaries: &["ePSXe.exe"],
        win_folders: &["ePSXe"],
        core_dir_hints: None,
        profiles: &[p(
            "ps1",
            "PlayStation",
            "sony_playstation",
            "PlayStation",
            &["cue", "bin", "iso", "img", "ccd", "mdf", "nrg", "pbp", "ecm"],
        )],
    },
    D {
        id: "desmume",
        name: "DeSmuME",
        website: Some("https://desmume.org/"),
        binaries: &["desmume", "desmume-cli"],
        win_binaries: &["DeSmuME_0.9.13_x64.exe"],
        win_folders: &["DeSmuME"],
        core_dir_hints: None,
        profiles: &[p("nds", "Nintendo DS", "nintendo_ds", "Nintendo DS", &["nds", "srl", "zip"])],
    },
    D {
        id: "retroarch",
        name: "RetroArch",
        website: Some("https://www.retroarch.com/"),
        binaries: &["retroarch"],
        win_binaries: &["retroarch.exe"],
        win_folders: &["RetroArch", "RetroArch-Win64"],
        core_dir_hints: Some(&[
            "/usr/lib/libretro",
            "/usr/lib64/libretro",
            "/usr/lib/x86_64-linux-gnu/libretro",
            "/usr/share/libretro/cores",
        ]),
        profiles: &[
            ra("nes", "NES", "nintendo_nes", "Nintendo Entertainment System", NES_CORES, &["nes", "fds", "unf", "unif"]).cart(),
            ra("snes", "SNES", "nintendo_super_nes", "Super Nintendo", SNES_CORES, &["sfc", "smc", "swc", "fig", "bs"]).cart(),
            ra("gb", "Game Boy", "nintendo_gameboy", "Game Boy", GB_CORES, &["gb", "gbc", "sgb"]).cart(),
            ra("gba", "Game Boy Advance", "nintendo_gameboyadvance", "Game Boy Advance", GBA_CORES, &["gba", "agb", "mb"]).cart(),
            ra("n64", "Nintendo 64", "nintendo_64", "Nintendo 64", N64_CORES, &["n64", "v64", "z64"]).cart(),
            ra("nds", "Nintendo DS", "nintendo_ds", "Nintendo DS", NDS_CORES, &["nds", "dsi", "ids"]).cart(),
            ra("md", "Mega Drive / Genesis", "sega_genesis", "Mega Drive", MD_CORES, &["md", "gen", "smd", "bin"]).cart(),
            ra("ms", "Master System", "sega_master_system", "Master System", MS_CORES, &["sms", "bin"]).cart(),
            ra("gg", "Game Gear", "sega_gamegear", "Game Gear", GG_CORES, &["gg", "bin"]).cart(),
            ra("saturn", "Saturn", "sega_saturn", "Sega Saturn", SATURN_CORES, &["cue", "chd", "iso", "m3u"]),
            ra("dc", "Dreamcast", "sega_dreamcast", "Dreamcast", &["flycast_libretro"], &["gdi", "cdi", "chd", "cue", "m3u"]),
            ra("ps1", "PlayStation", "sony_playstation", "PlayStation", PS1_CORES, &["cue", "bin", "iso", "chd", "pbp", "m3u"]),
            ra("psp", "PSP", "sony_psp", "PlayStation Portable", &["ppsspp_libretro"], &["iso", "cso", "pbp", "chd"]),
            ra("pce", "PC Engine", "nec_turbografx_16", "PC Engine", PCE_CORES, &["pce", "cue", "chd", "sgx"]).cart(),
            ra("ngp", "Neo Geo Pocket", "snk_neogeopocket", "Neo Geo Pocket", NGP_CORES, &["ngp", "ngc", "ngpc"]).cart(),
            ra("wswan", "WonderSwan", "bandai_wonderswan", "WonderSwan", &["mednafen_wswan_libretro"], &["ws", "wsc"]).cart(),
            ra("lynx", "Atari Lynx", "atari_lynx", "Atari Lynx", LYNX_CORES, &["lnx", "lyx"]).cart(),
            ra("a2600", "Atari 2600", "atari_2600", "Atari 2600", A2600_CORES, &["a26", "bin"]).cart(),
            // Arcade sets are made for one core's version: no stand-ins.
            ra("arcade", "Arcade", "arcade", "Arcade", &["fbneo_libretro"], &["zip", "7z"]),
            ra("mame", "MAME", "arcade", "Arcade", &["mame_libretro"], &["zip", "7z"]),
        ],
    },
    D {
        id: "custom",
        name: "Custom",
        website: None,
        binaries: &[],
        win_binaries: &[],
        win_folders: &[],
        core_dir_hints: None,
        profiles: &[p("custom", "Custom", "other", "Other", &[])],
    },
];

fn build() -> Vec<EmulatorDefinition> {
    TABLE
        .iter()
        .map(|d| {
            let launch = launch_catalog::emulator_definition(d.id);
            EmulatorDefinition {
                id: d.id.into(),
                name: d.name.into(),
                website: d.website.map(Into::into),
                binaries: if cfg!(windows) { d.win_binaries } else { d.binaries }.iter().map(|s| s.to_string()).collect(),
                install_folders: if cfg!(windows) { d.win_folders } else { &[] }.iter().map(|s| s.to_string()).collect(),
                flatpak_id: launch.and_then(|l| l.flatpak_id).map(Into::into),
                stop_pattern: launch.and_then(|l| l.stop_pattern).map(Into::into),
                // The system's libretro folders are Linux's.
                core_dir_hints: d.core_dir_hints.filter(|_| !cfg!(windows)).map(|h| h.iter().map(|s| s.to_string()).collect()),
                profiles: d
                    .profiles
                    .iter()
                    .map(|pr| {
                        let lp = launch_catalog::definition_profile(d.id, pr.id);
                        let mut extensions: Vec<String> = pr.ext.iter().map(|s| s.to_string()).collect();
                        if pr.cart {
                            extensions.push("zip".into());
                            extensions.push("7z".into());
                        }
                        EmulatorDefinitionProfile {
                            id: pr.id.into(),
                            name: pr.name.into(),
                            platform_id: pr.platform_id.into(),
                            platform_name: pr.platform_name.into(),
                            extensions,
                            arguments: lp.map(|l| l.arguments.to_string()).unwrap_or_else(|| "{ImagePath}".into()),
                            cores: pr.cores.iter().map(|s| s.to_string()).collect(),
                            folder_indicator: pr.folder_indicator.map(Into::into),
                            rom_glob: None,
                            playlist_extensions: pr.playlists.map(|v| v.iter().map(|s| s.to_string()).collect()),
                            working_dir: lp.and_then(|l| l.working_dir).map(Into::into),
                        }
                    })
                    .collect(),
            }
        })
        .collect()
}

/// `EMULATOR_DEFINITIONS` (including the `custom` pseudo emulator).
pub fn emulator_definitions() -> &'static [EmulatorDefinition] {
    static DEFS: OnceLock<Vec<EmulatorDefinition>> = OnceLock::new();
    DEFS.get_or_init(build)
}

/// `getEmulatorDefinition`.
pub fn emulator_definition(id: &str) -> Option<&'static EmulatorDefinition> {
    emulator_definitions().iter().find(|d| d.id == id)
}

/// `getDefinitionProfile`.
pub fn definition_profile(definition_id: &str, profile_id: &str) -> Option<&'static EmulatorDefinitionProfile> {
    emulator_definition(definition_id)?.profiles.iter().find(|p| p.id == profile_id)
}

/// `guessDefinitionId`: which catalog emulator a free-form name refers to.
pub fn guess_definition_id(name: Option<&str>) -> String {
    let normalized: String = name.unwrap_or("").to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if normalized.is_empty() {
        return "custom".into();
    }
    const ALIASES: &[(&str, &str)] = &[
        ("retroarch", "retroarch"),
        ("dolphin", "dolphin"),
        ("pcsx2", "pcsx2"),
        ("duckstation", "duckstation"),
        ("ppsspp", "ppsspp"),
        ("rpcs3", "rpcs3"),
        ("cemu", "cemu"),
        ("ryujinx", "ryujinx"),
        ("eden", "eden"),
        ("xemu", "xemu"),
        ("xenia", "xenia"),
        ("melonds", "melonds"),
        ("mgba", "mgba"),
        ("flycast", "flycast"),
        ("mame", "mame"),
        ("scummvm", "scummvm"),
        ("vita3k", "vita3k"),
        ("shadps4", "shadps4"),
        ("azahar", "azahar"),
        ("citra", "azahar"),
        // M64Py before Mupen64Plus: "M64Py (Mupen64Plus)" is the frontend.
        ("m64py", "m64py"),
        ("mupen64plus", "mupen64plus"),
        ("gopher64", "gopher64"),
        ("epsxe", "epsxe"),
        ("desmume", "desmume"),
    ];
    for (needle, id) in ALIASES {
        if normalized.contains(needle) {
            return (*id).into();
        }
    }
    "custom".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_emulators_build_their_launch_commands() {
        let rom = heronite_launch::emulators::vars_for_rom("/roms/Super Mario 64 (USA).z64", None, None, "Super Mario 64");
        let argv =
            |id: &str, profile: &str| heronite_launch::emulators::expand_argv(&definition_profile(id, profile).unwrap().arguments, &rom);
        let rom_path = "/roms/Super Mario 64 (USA).z64";
        assert_eq!(argv("mupen64plus", "n64"), ["--fullscreen", "--nosaveoptions", rom_path]);
        assert_eq!(argv("m64py", "n64"), [rom_path]);
        assert_eq!(argv("gopher64", "n64"), ["--fullscreen", rom_path]);
        assert_eq!(argv("epsxe", "ps1"), ["-nogui", "-loadiso", rom_path]);
        assert_eq!(argv("desmume", "nds"), [rom_path]);
        let ext = |id: &str, profile: &str| definition_profile(id, profile).unwrap().extensions.clone();
        assert_eq!(ext("mupen64plus", "n64"), ["n64", "v64", "z64"]);
        assert_eq!(ext("gopher64", "n64"), ["n64", "v64", "z64", "zip", "7z"]);
        assert!(ext("epsxe", "ps1").contains(&"cue".to_string()) && !ext("epsxe", "ps1").contains(&"chd".to_string()));
        assert_eq!(ext("desmume", "nds"), ["nds", "srl", "zip"]);
        for (id, exe) in
            [("epsxe", "ePSXe.exe"), ("desmume", "DeSmuME_0.9.13_x64.exe"), ("m64py", "m64py.exe"), ("mupen64plus", "mupen64plus.exe")]
        {
            assert!(TABLE.iter().find(|d| d.id == id).unwrap().win_binaries.contains(&exe), "{id}");
        }
    }

    #[test]
    fn every_profile_exists_in_the_launch_catalog() {
        for d in emulator_definitions() {
            let l = launch_catalog::emulator_definition(&d.id).unwrap_or_else(|| panic!("{} missing in launch catalog", d.id));
            for pr in &d.profiles {
                assert!(l.profiles.iter().any(|lp| lp.id == pr.id), "{}:{} missing in launch catalog", d.id, pr.id);
            }
        }
        assert_eq!(emulator_definitions().len(), 25);
        let eden = definition_profile("eden", "switch").unwrap();
        assert_eq!(eden.arguments, "-f -g {ImagePath}");
        assert_eq!(eden.platform_id, "nintendo_switch");
    }
}
