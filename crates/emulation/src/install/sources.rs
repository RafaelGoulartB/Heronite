//! Where each emulator of the catalog can be installed from. Data only: what this computer can
//! use of it (which package manager it has, what is recommended) is decided elsewhere.

/// One emulator's sources. `None`: not there, so not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sources {
    /// Its id in the catalog (`crate::catalog`).
    pub id: &'static str,
    /// Flathub application id. May differ from the catalog's, which is the one looked for on
    /// this computer: an app that moved keeps its old id there.
    pub flatpak: Option<&'static str>,
    /// Arch's official repositories (`core`, `extra`, `multilib`).
    pub pacman: Option<&'static str>,
    /// AUR package, a `-bin` one where there is one: nothing to compile.
    pub aur: Option<&'static str>,
    /// Debian's and Ubuntu's own repositories (`main`, `universe`).
    pub apt: Option<&'static str>,
    /// Fedora's own repositories (not RPM Fusion, not a COPR).
    pub dnf: Option<&'static str>,
    /// openSUSE Tumbleweed's own repository.
    pub zypper: Option<&'static str>,
    /// winget package identifier (`PCSX2Team.PCSX2`).
    pub winget: Option<&'static str>,
    pub scoop: Option<Scoop>,
    /// The project's own Linux x86_64 build.
    pub linux: Option<Download>,
    /// The project's own Windows x64 build.
    pub windows: Option<Download>,
}

/// A Scoop app and the bucket it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scoop {
    /// `extras`, `games` or `main`.
    pub bucket: &'static str,
    pub app: &'static str,
}

/// A build the project publishes in its GitHub releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Download {
    /// `owner/repository` on GitHub.
    pub repo: &'static str,
    pub channel: Channel,
    pub asset: Asset,
    pub package: Package,
}

/// Which release of the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// The newest release that is not a pre-release (`/releases/latest`).
    Latest,
    /// The newest release, pre-releases too: for projects that publish nothing else.
    Newest,
    /// A tag whose release is replaced in place (`continuous`).
    Tag(&'static str),
}

/// Which file of the release: its name ends with `suffix`, has every word of `all` and none of
/// `none`, letter case aside. It must match one file only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    pub suffix: &'static str,
    pub all: &'static [&'static str],
    pub none: &'static [&'static str],
}

impl Asset {
    pub fn matches(&self, file_name: &str) -> bool {
        let name = file_name.to_ascii_lowercase();
        let has = |word: &&str| name.contains(&word.to_ascii_lowercase());
        name.ends_with(&self.suffix.to_ascii_lowercase()) && self.all.iter().all(has) && !self.none.iter().any(has)
    }
}

/// What the file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Package {
    /// The program itself: an AppImage, a single executable.
    File,
    /// An archive (zip, 7z, tar.gz, tar.xz: by the file's name) to unpack. `exe` names the
    /// program inside it, wherever it is: a file name, or `*` and how the name ends
    /// (`*.AppImage`), letter case aside.
    Archive { exe: &'static str },
}

impl Download {
    /// The program it brings is an AppImage.
    pub fn is_appimage(&self) -> bool {
        let ends = |name: &str| name.to_ascii_lowercase().ends_with(".appimage");
        match self.package {
            Package::File => ends(self.asset.suffix),
            Package::Archive { exe } => ends(exe),
        }
    }
}

const fn none(id: &'static str) -> Sources {
    Sources {
        id,
        flatpak: None,
        pacman: None,
        aur: None,
        apt: None,
        dnf: None,
        zypper: None,
        winget: None,
        scoop: None,
        linux: None,
        windows: None,
    }
}

/// A build in `repo`'s GitHub releases.
const fn gh(repo: &'static str, channel: Channel, asset: Asset, package: Package) -> Option<Download> {
    Some(Download { repo, channel, asset, package })
}

const fn asset(suffix: &'static str, all: &'static [&'static str], none: &'static [&'static str]) -> Asset {
    Asset { suffix, all, none }
}

const fn scoop(bucket: &'static str, app: &'static str) -> Option<Scoop> {
    Some(Scoop { bucket, app })
}

const APPIMAGE: Package = Package::Archive { exe: "*.AppImage" };

// Checked one by one against the live sources on 2026-12-21, in the catalog's order:
// - flatpak: the Flathub API (`/api/v2/appstream/<id>`, not end-of-life: `/api/v2/eol/rebase`);
// - pacman: `pacman -Si` in core/extra/multilib, its files on archlinux.org list one of the catalog's binaries;
// - aur: the AUR RPC and the PKGBUILD (installs one of the catalog's binaries, builds today), only when not in Arch's repos;
// - apt: Debian 13 or 14 and both Ubuntu 24.04 and 26.04 (packages.debian.org, Launchpad); dnf: Fedora 44 and 45
//   (mdapi.fedoraproject.org); zypper: Tumbleweed's oss repository metadata. Repology to find them;
// - winget, scoop: the manifest in microsoft/winget-pkgs, ScoopInstaller/Extras or Calinou/scoop-games, its download alive;
// - downloads: the asset names of the last three releases, the program's name inside each archive.
// A source left out was not there, was a different generation of the program, or did not work.
static TABLE: &[Sources] = &[
    Sources {
        flatpak: Some("org.DolphinEmu.dolphin-emu"),
        pacman: Some("dolphin-emu"),
        dnf: Some("dolphin-emu"),
        zypper: Some("dolphin-emu"),
        scoop: scoop("games", "dolphin"),
        ..none("dolphin")
    },
    Sources {
        flatpak: Some("net.pcsx2.PCSX2"),
        aur: Some("pcsx2-latest-bin"),
        zypper: Some("pcsx2"),
        winget: Some("PCSX2Team.PCSX2"),
        scoop: scoop("games", "pcsx2"),
        linux: gh("PCSX2/pcsx2", Channel::Latest, asset(".AppImage", &["linux", "x64"], &[]), Package::File),
        windows: gh(
            "PCSX2/pcsx2",
            Channel::Latest,
            asset(".7z", &["windows", "x64"], &["symbols"]),
            Package::Archive { exe: "pcsx2-qt.exe" },
        ),
        ..none("pcsx2")
    },
    Sources {
        flatpak: Some("org.duckstation.DuckStation"),
        aur: Some("duckstation-qt-bin"),
        winget: Some("Stenzek.DuckStation"),
        scoop: scoop("games", "duckstation"),
        // The numbered releases carry no Linux build: `latest` is the rolling one, replaced in place.
        linux: gh("stenzek/duckstation", Channel::Tag("latest"), asset(".AppImage", &["x64"], &["sse2"]), Package::File),
        windows: gh(
            "stenzek/duckstation",
            Channel::Tag("latest"),
            asset(".zip", &["windows-x64"], &["sse2"]),
            Package::Archive { exe: "duckstation-qt-x64-ReleaseLTCG.exe" },
        ),
        ..none("duckstation")
    },
    Sources {
        flatpak: Some("org.ppsspp.PPSSPP"),
        pacman: Some("ppsspp"),
        zypper: Some("ppsspp"),
        winget: Some("PPSSPPTeam.PPSSPP"),
        scoop: scoop("games", "ppsspp"),
        linux: gh("hrydgard/ppsspp", Channel::Latest, asset(".AppImage", &["x86_64"], &[]), Package::File),
        windows: gh(
            "hrydgard/ppsspp",
            Channel::Latest,
            asset(".zip", &["windows-x64"], &[]),
            Package::Archive { exe: "PPSSPPWindows64.exe" },
        ),
        ..none("ppsspp")
    },
    Sources {
        flatpak: Some("net.rpcs3.RPCS3"),
        aur: Some("rpcs3-bin"),
        zypper: Some("rpcs3"),
        scoop: scoop("games", "rpcs3"),
        // The project's own mirrors of its builds, one release per build.
        linux: gh("RPCS3/rpcs3-binaries-linux", Channel::Latest, asset(".AppImage", &["linux64"], &[]), Package::File),
        windows: gh("RPCS3/rpcs3-binaries-win", Channel::Latest, asset(".7z", &["win64"], &[]), Package::Archive { exe: "rpcs3.exe" }),
        ..none("rpcs3")
    },
    Sources {
        flatpak: Some("info.cemu.Cemu"),
        aur: Some("cemu-bin"),
        winget: Some("Cemu.Cemu"),
        // Not `extras/cemu`: that one is CEmu, a calculator emulator.
        scoop: scoop("games", "cemu"),
        linux: gh("cemu-project/Cemu", Channel::Latest, asset(".AppImage", &["x86_64"], &[]), Package::File),
        windows: gh("cemu-project/Cemu", Channel::Latest, asset(".zip", &["windows-x64"], &[]), Package::Archive { exe: "Cemu.exe" }),
        ..none("cemu")
    },
    // Its builds are on its own forge (git.ryujinx.app), not on GitHub.
    Sources { flatpak: Some("app.ryujinx.Ryujinx"), aur: Some("ryujinx-bin"), scoop: scoop("games", "ryujinx"), ..none("ryujinx") },
    // Its builds are on its own forge and server, not on GitHub.
    Sources { flatpak: Some("dev.eden_emu.eden"), aur: Some("eden-pgo-bin"), scoop: scoop("games", "eden"), ..none("eden") },
    Sources {
        flatpak: Some("app.xemu.xemu"),
        aur: Some("xemu-bin"),
        zypper: Some("xemu"),
        winget: Some("xemu-project.xemu"),
        scoop: scoop("games", "xemu"),
        linux: gh("xemu-project/xemu", Channel::Latest, asset(".AppImage", &["x86_64"], &["dbg"]), Package::File),
        windows: gh(
            "xemu-project/xemu",
            Channel::Latest,
            asset(".zip", &["windows-x86_64"], &["dbg", "pdb"]),
            Package::Archive { exe: "xemu.exe" },
        ),
        ..none("xemu")
    },
    Sources {
        aur: Some("xenia-edge-bin"),
        // Scoop's Xenia Edge looks for `xenia_edge.exe`, which its archive no longer has.
        scoop: scoop("games", "xenia-canary"),
        // Xenia Edge; its Windows archive names the program `xenia.exe`.
        linux: gh("has207/xenia-edge", Channel::Latest, asset("_linux.AppImage", &[], &[]), Package::File),
        windows: gh("has207/xenia-edge", Channel::Latest, asset("_windows.zip", &[], &[]), Package::Archive { exe: "xenia.exe" }),
        ..none("xenia")
    },
    Sources {
        flatpak: Some("net.kuribo64.melonDS"),
        aur: Some("melonds-bin"),
        zypper: Some("melonds"),
        winget: Some("melonDS.melonDS"),
        scoop: scoop("games", "melonds"),
        // A zip that holds the AppImage.
        linux: gh("melonDS-emu/melonDS", Channel::Latest, asset(".zip", &["appimage", "x86_64"], &[]), APPIMAGE),
        windows: gh(
            "melonDS-emu/melonDS",
            Channel::Latest,
            asset(".zip", &["windows", "x86_64"], &[]),
            Package::Archive { exe: "melonDS.exe" },
        ),
        ..none("melonds")
    },
    Sources {
        flatpak: Some("io.mgba.mGBA"),
        pacman: Some("mgba-qt"),
        apt: Some("mgba-qt"),
        winget: Some("JeffreyPfau.mGBA"),
        scoop: scoop("games", "mgba"),
        linux: gh("mgba-emu/mgba", Channel::Latest, asset(".AppImage", &["x64"], &[]), Package::File),
        windows: gh("mgba-emu/mgba", Channel::Latest, asset(".7z", &["win64"], &[]), Package::Archive { exe: "mGBA.exe" }),
        ..none("mgba")
    },
    Sources {
        flatpak: Some("org.flycast.Flycast"),
        scoop: scoop("games", "flycast"),
        linux: gh("flyinghead/flycast", Channel::Latest, asset(".AppImage", &["x86_64"], &[]), Package::File),
        windows: gh("flyinghead/flycast", Channel::Latest, asset(".zip", &["win64"], &[]), Package::Archive { exe: "flycast.exe" }),
        ..none("flycast")
    },
    // Its Windows build is a self-extracting exe, and it publishes no Linux build.
    Sources {
        flatpak: Some("org.mamedev.MAME"),
        pacman: Some("mame"),
        apt: Some("mame"),
        dnf: Some("mame"),
        zypper: Some("mame"),
        winget: Some("MAMEdev.MAME"),
        scoop: scoop("games", "mame"),
        ..none("mame")
    },
    Sources {
        flatpak: Some("org.scummvm.ScummVM"),
        pacman: Some("scummvm"),
        apt: Some("scummvm"),
        dnf: Some("scummvm"),
        zypper: Some("scummvm"),
        winget: Some("ScummVM.ScummVM"),
        scoop: scoop("games", "scummvm"),
        ..none("scummvm")
    },
    Sources {
        aur: Some("vita3k-bin"),
        winget: Some("Vita3K.Vita3K"),
        scoop: scoop("games", "vita3k"),
        linux: gh("Vita3K/Vita3K", Channel::Tag("continuous"), asset(".AppImage", &["x86_64"], &[]), Package::File),
        windows: gh(
            "Vita3K/Vita3K",
            Channel::Tag("continuous"),
            asset(".zip", &["windows"], &["arm64"]),
            Package::Archive { exe: "Vita3K.exe" },
        ),
        ..none("vita3k")
    },
    Sources {
        flatpak: Some("net.shadps4.shadPS4"),
        aur: Some("shadps4"),
        winget: Some("shadps4-emu.shadPS4"),
        // A zip that holds the AppImage.
        linux: gh("shadps4-emu/shadPS4", Channel::Latest, asset(".zip", &["linux-sdl"], &[]), APPIMAGE),
        windows: gh("shadps4-emu/shadPS4", Channel::Latest, asset(".zip", &["win64-sdl"], &[]), Package::Archive { exe: "shadPS4.exe" }),
        ..none("shadps4")
    },
    Sources {
        flatpak: Some("org.azahar_emu.Azahar"),
        aur: Some("azahar"),
        winget: Some("AzaharEmu.Azahar"),
        scoop: scoop("games", "azahar"),
        linux: gh("azahar-emu/azahar", Channel::Latest, asset(".AppImage", &[], &[]), Package::File),
        windows: gh("azahar-emu/azahar", Channel::Latest, asset(".zip", &["windows-msvc"], &[]), Package::Archive { exe: "azahar.exe" }),
        ..none("azahar")
    },
    Sources {
        pacman: Some("mupen64plus"),
        apt: Some("mupen64plus-ui-console"),
        dnf: Some("mupen64plus"),
        zypper: Some("mupen64plus-ui-console"),
        windows: gh(
            "mupen64plus/mupen64plus-core",
            Channel::Latest,
            asset(".zip", &["bundle-win64"], &[]),
            Package::Archive { exe: "mupen64plus-ui-console.exe" },
        ),
        ..none("mupen64plus")
    },
    Sources {
        flatpak: Some("net.sourceforge.m64py.M64Py"),
        aur: Some("m64py"),
        windows: gh(
            "mupen64plus/mupen64plus-ui-python",
            Channel::Latest,
            asset(".zip", &["x86_64", "portable"], &[]),
            Package::Archive { exe: "m64py.exe" },
        ),
        ..none("m64py")
    },
    Sources {
        flatpak: Some("io.github.gopher64.gopher64"),
        aur: Some("gopher64"),
        scoop: scoop("games", "gopher64"),
        linux: gh("gopher64/gopher64", Channel::Latest, asset("-linux-x86_64", &[], &[]), Package::File),
        windows: gh("gopher64/gopher64", Channel::Latest, asset("-windows-x86_64.exe", &[], &[]), Package::File),
        ..none("gopher64")
    },
    // The AUR package no longer builds.
    Sources { winget: Some("ePSXe.ePSXe"), ..none("epsxe") },
    Sources {
        flatpak: Some("org.desmume.DeSmuME"),
        pacman: Some("desmume"),
        apt: Some("desmume"),
        winget: Some("DeSmuMETeam.DeSmuME"),
        windows: gh(
            "TASEmulators/desmume",
            Channel::Latest,
            asset(".zip", &["win64"], &[]),
            Package::Archive { exe: "DeSmuME_0.9.13_x64.exe" },
        ),
        ..none("desmume")
    },
    // Its builds are on buildbot.libretro.com, not on GitHub.
    Sources {
        flatpak: Some("org.libretro.RetroArch"),
        pacman: Some("retroarch"),
        apt: Some("retroarch"),
        dnf: Some("retroarch"),
        zypper: Some("retroarch"),
        winget: Some("Libretro.RetroArch"),
        scoop: scoop("extras", "retroarch"),
        ..none("retroarch")
    },
];

/// The sources of the catalog emulator `id`.
pub fn sources(id: &str) -> Option<&'static Sources> {
    TABLE.iter().find(|s| s.id == id)
}

/// Every emulator that has sources.
pub fn all() -> &'static [Sources] {
    TABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_rules_pick_one_file_by_name() {
        let rule = Asset { suffix: ".AppImage", all: &["linux", "x64"], none: &["debug"] };
        assert!(rule.matches("pcsx2-v2.4.0-linux-appimage-x64-Qt.AppImage"));
        assert!(!rule.matches("pcsx2-v2.4.0-linux-appimage-x64-Qt.AppImage.zsync"));
        assert!(!rule.matches("pcsx2-v2.4.0-windows-x64-Qt.7z"));
        assert!(!rule.matches("pcsx2-v2.4.0-linux-x64-debug.AppImage"));
    }

    #[test]
    fn every_entry_is_a_catalog_emulator() {
        for s in all() {
            assert!(crate::catalog::emulator_definition(s.id).is_some(), "{} is not in the catalog", s.id);
            assert_eq!(all().iter().filter(|o| o.id == s.id).count(), 1, "{} twice", s.id);
        }
    }

    #[test]
    fn every_catalog_emulator_has_a_row_in_catalog_order() {
        let catalog: Vec<&str> =
            crate::catalog::emulator_definitions().iter().map(|d| d.id.as_str()).filter(|id| *id != "custom").collect();
        let table: Vec<&str> = all().iter().map(|s| s.id).collect();
        assert_eq!(table, catalog);
    }

    #[test]
    fn every_download_rule_is_well_formed() {
        for s in all() {
            for (download, windows) in [(s.linux, false), (s.windows, true)] {
                let Some(d) = download else { continue };
                let (owner, name) = d.repo.split_once('/').unwrap_or_else(|| panic!("{}: {} is not owner/name", s.id, d.repo));
                assert!(!owner.is_empty() && !name.is_empty() && !name.contains('/'), "{}: {}", s.id, d.repo);
                assert!(!d.asset.suffix.is_empty(), "{}: empty suffix", s.id);
                if let Channel::Tag(tag) = d.channel {
                    assert!(!tag.is_empty(), "{}: empty tag", s.id);
                }
                let exe = match d.package {
                    Package::Archive { exe } => exe,
                    Package::File => {
                        if windows {
                            assert!(d.asset.suffix.to_ascii_lowercase().ends_with(".exe"), "{}: not a program", s.id);
                        }
                        continue;
                    }
                };
                if windows {
                    assert!(exe.ends_with(".exe"), "{}: {exe}", s.id);
                    #[cfg(windows)]
                    {
                        let def = crate::catalog::emulator_definition(s.id).unwrap();
                        assert!(def.binaries.iter().any(|b| b == exe), "{}: {exe} is not one of its binaries", s.id);
                    }
                } else {
                    assert!(!exe.to_ascii_lowercase().ends_with(".exe"), "{}: {exe}", s.id);
                    #[cfg(not(windows))]
                    {
                        let def = crate::catalog::emulator_definition(s.id).unwrap();
                        assert!(exe == "*.AppImage" || def.binaries.iter().any(|b| b == exe), "{}: {exe}", s.id);
                    }
                }
            }
        }
    }

    #[test]
    fn package_manager_names_are_plain() {
        let words = |s: &Sources| [s.flatpak, s.pacman, s.aur, s.apt, s.dnf, s.zypper, s.winget].into_iter().flatten();
        for s in all() {
            for name in words(s) {
                assert!(!name.is_empty() && !name.contains(char::is_whitespace), "{}: {name:?}", s.id);
            }
            if let Some(scoop) = s.scoop {
                assert!(["extras", "games", "main"].contains(&scoop.bucket), "{}: bucket {}", s.id, scoop.bucket);
            }
        }
    }

    /// The rule matches exactly one of `assets`.
    fn picks(download: Option<Download>, assets: &[&str]) -> Vec<String> {
        let rule = download.expect("a download").asset;
        assets.iter().filter(|a| rule.matches(a)).map(|a| a.to_string()).collect()
    }

    // Asset names as published on 2026-12-21.

    #[test]
    fn pcsx2_rules_pick_the_appimage_and_the_7z() {
        let assets = [
            "pcsx2-v2.8.2-linux-appimage-x64-Qt.AppImage",
            "pcsx2-v2.8.2-linux-flatpak-x64-Qt.flatpak",
            "pcsx2-v2.8.2-macos-Qt.tar.xz",
            "pcsx2-v2.8.2-windows-x64-installer.exe",
            "pcsx2-v2.8.2-windows-x64-Qt-symbols.7z",
            "pcsx2-v2.8.2-windows-x64-Qt.7z",
        ];
        let s = sources("pcsx2").unwrap();
        assert_eq!(picks(s.linux, &assets), ["pcsx2-v2.8.2-linux-appimage-x64-Qt.AppImage"]);
        assert_eq!(picks(s.windows, &assets), ["pcsx2-v2.8.2-windows-x64-Qt.7z"]);
        assert!(s.linux.unwrap().is_appimage());
    }

    #[test]
    fn duckstation_rules_skip_the_sse2_and_arm_builds() {
        let assets = [
            "DuckStation-arm64.AppImage",
            "DuckStation-armhf.AppImage",
            "duckstation-mac-release.zip",
            "duckstation-windows-arm64-installer.exe",
            "duckstation-windows-arm64-release-symbols.7z",
            "duckstation-windows-arm64-release.zip",
            "duckstation-windows-x64-installer.exe",
            "duckstation-windows-x64-release-symbols.7z",
            "duckstation-windows-x64-release.zip",
            "duckstation-windows-x64-sse2-installer.exe",
            "duckstation-windows-x64-sse2-release-symbols.7z",
            "duckstation-windows-x64-sse2-release.zip",
            "DuckStation-x64-SSE2.AppImage",
            "DuckStation-x64.AppImage",
        ];
        let s = sources("duckstation").unwrap();
        assert_eq!(picks(s.linux, &assets), ["DuckStation-x64.AppImage"]);
        assert_eq!(picks(s.windows, &assets), ["duckstation-windows-x64-release.zip"]);
    }

    #[test]
    fn xemu_rules_skip_debug_builds_and_symbols() {
        let assets = [
            "xemu-0.8.141-aarch64.AppImage",
            "xemu-0.8.141-dbg-aarch64.AppImage",
            "xemu-0.8.141-dbg-macos-universal-unsigned.zip",
            "xemu-0.8.141-dbg-windows-arm64-pdb.zip",
            "xemu-0.8.141-dbg-windows-arm64.zip",
            "xemu-0.8.141-dbg-windows-x86_64-pdb.zip",
            "xemu-0.8.141-dbg-windows-x86_64.zip",
            "xemu-0.8.141-dbg-x86_64.AppImage",
            "xemu-0.8.141-macos-universal-unsigned.zip",
            "xemu-0.8.141-macos-universal.zip",
            "xemu-0.8.141-windows-arm64-pdb.zip",
            "xemu-0.8.141-windows-arm64.zip",
            "xemu-0.8.141-windows-x86_64-pdb.zip",
            "xemu-0.8.141-windows-x86_64.zip",
            "xemu-0.8.141-x86_64.AppImage",
            "xemu-0.8.141.tar.zst",
            "xemu-win-aarch64-release.zip",
            "xemu-win-x86_64-release.zip",
        ];
        let s = sources("xemu").unwrap();
        assert_eq!(picks(s.linux, &assets), ["xemu-0.8.141-x86_64.AppImage"]);
        assert_eq!(picks(s.windows, &assets), ["xemu-0.8.141-windows-x86_64.zip"]);
    }

    #[test]
    fn vita3k_rules_pick_from_the_continuous_release() {
        let assets = [
            "android-latest.apk",
            "macos-arm64-latest.dmg",
            "macos-latest.dmg",
            "ubuntu-aarch64-latest.7z",
            "ubuntu-aarch64-latest.zip",
            "ubuntu-latest.7z",
            "ubuntu-latest.zip",
            "Vita3K-aarch64.AppImage",
            "Vita3K-aarch64.AppImage.zsync",
            "Vita3K-x86_64.AppImage",
            "Vita3K-x86_64.AppImage.zsync",
            "windows-arm64-latest.7z",
            "windows-arm64-latest.zip",
            "windows-latest.7z",
            "windows-latest.zip",
        ];
        let s = sources("vita3k").unwrap();
        assert_eq!(picks(s.linux, &assets), ["Vita3K-x86_64.AppImage"]);
        assert_eq!(picks(s.windows, &assets), ["windows-latest.zip"]);
    }

    #[test]
    fn zipped_appimages_are_appimages() {
        let assets = [
            "melonDS-1.1-appimage-aarch64.zip",
            "melonDS-1.1-appimage-x86_64.zip",
            "melonDS-1.1-freebsd-x86_64.zip",
            "melonDS-1.1-macOS-universal.zip",
            "melonDS-1.1-netbsd-x86_64.zip",
            "melonDS-1.1-openbsd-x86_64.zip",
            "melonDS-1.1-ubuntu-aarch64.zip",
            "melonDS-1.1-ubuntu-x86_64.zip",
            "melonDS-1.1-windows-aarch64.zip",
            "melonDS-1.1-windows-x86_64.zip",
        ];
        let s = sources("melonds").unwrap();
        assert_eq!(picks(s.linux, &assets), ["melonDS-1.1-appimage-x86_64.zip"]);
        assert_eq!(picks(s.windows, &assets), ["melonDS-1.1-windows-x86_64.zip"]);
        assert!(s.linux.unwrap().is_appimage());
        assert!(sources("shadps4").unwrap().linux.unwrap().is_appimage());
        assert!(!sources("gopher64").unwrap().linux.unwrap().is_appimage());
    }
}
