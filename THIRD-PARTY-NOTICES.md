# Third-party notices

Heronite is licensed under the [GNU General Public License v3.0](LICENSE). It includes or is derived from the third-party work listed below. The full license texts are in [`licenses/`](licenses/).

## Heroic Games Launcher

- **Project:** [Heroic Games Launcher](https://github.com/Heroic-Games-Launcher/HeroicGamesLauncher)
- **Copyright:** the Heroic Games Launcher contributors
- **License:** GPL-3.0 ([`LICENSE`](LICENSE))
- **Used in Heronite:** parts of the code are ported from Heroic. This includes the Epic Games integration through legendary, the Wine Manager, game settings, Steam shortcuts, and the data formats Heronite reads and writes.

## Ludusavi Manifest

- **Project:** [Ludusavi Manifest](https://github.com/mtkennerly/ludusavi-manifest)
- **Copyright:** Copyright (c) 2020 Matthew T. Kennerly (mtkennerly)
- **License:** MIT ([`licenses/MIT-ludusavi-manifest.txt`](licenses/MIT-ludusavi-manifest.txt))
- **Used in Heronite:** the save-location manifest is downloaded at runtime, and the fixture `crates/saves/tests/fixtures/ludusavi_manifest_sample.yaml` copies a few game entries from it for tests.

## BatteryHub

- **Project:** [BatteryHub](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor) (formerly Wireless Battery)
- **Copyright:** the BatteryHub contributors
- **License:** GPL-3.0 ([`LICENSE`](LICENSE))
- **Used in Heronite:** the controller battery drivers in `crates/platform/src/pad_battery/` are ported from its `src/drivers/`. Each driver names the protocol references it was ported with.

## Fonts

| Font | Files | Copyright | License |
|---|---|---|---|
| [Cabin](https://github.com/impallari/Cabin) | `app/assets/fonts/Cabin-400.ttf`, `Cabin-600.ttf`, `Cabin-400-Italic.ttf`, `Cabin-600-Italic.ttf` | Copyright 2018 The Cabin Project Authors | SIL Open Font License 1.1 ([`licenses/OFL-1.1.txt`](licenses/OFL-1.1.txt)) |
| [Rubik](https://github.com/googlefonts/rubik) | `app/assets/fonts/Rubik-400.ttf`, `Rubik-600.ttf`, `Rubik-400-Italic.ttf`, `Rubik-600-Italic.ttf` | Copyright 2015 The Rubik Project Authors | SIL Open Font License 1.1 ([`licenses/OFL-1.1.txt`](licenses/OFL-1.1.txt)) |
| [Noto Sans Mono](https://github.com/notofonts/latin-greek-cyrillic) | `app/assets/fonts/NotoSansMono-400.ttf`, `NotoSansMono-600.ttf` (subset to Latin, Greek, Cyrillic and common symbols) | Copyright 2022 The Noto Project Authors | SIL Open Font License 1.1 ([`licenses/OFL-1.1.txt`](licenses/OFL-1.1.txt)) |

## Icons

| Icons | Files | Copyright | License |
|---|---|---|---|
| [Material Icons](https://github.com/google/material-design-icons), through [`@mui/icons-material`](https://github.com/mui/material-ui/tree/master/packages/mui-icons-material) | every `app/assets/icons/*.svg` with a `0 0 24 24` view box, except `brand-*`, and `moon`, `sun`, `sunrise`, `sunset`, and `emu-*` (the emulators' icons), which were drawn for Heronite (as were `play-circle`, `install-circle`, and `stop-circle`) | Google LLC (icons); Copyright (c) 2014 Call-Em-All (package) | Apache License 2.0 ([`licenses/Apache-2.0.txt`](licenses/Apache-2.0.txt)); MIT ([`licenses/MIT-mui-icons-material.txt`](licenses/MIT-mui-icons-material.txt)) |
| [Font Awesome Free](https://fontawesome.com) 6 | `app/assets/icons/fa-*.svg` | Copyright (c) 2024 Fonticons, Inc. | CC BY 4.0 ([`licenses/FontAwesome-Free.txt`](licenses/FontAwesome-Free.txt)) |
| [Simple Icons](https://simpleicons.org) 16.36.0 | `app/assets/icons/brand-*.svg` except `brand-lizardbyte.svg` and `brand-nexusmods.svg` (the logos of the stores, of the sites the Links section opens, Dolphin and RetroArch, path data unchanged) | the Simple Icons contributors; the logos are trademarks of their owners | CC0 1.0 ([`licenses/CC0-1.0-simple-icons.txt`](licenses/CC0-1.0-simple-icons.txt)) |
| [LizardByte official logo](https://github.com/LizardByte/.github/blob/81e8de9db8c471d53f7f930d56722936f2c72a73/branding/logos/logo.svg) | `app/assets/icons/brand-lizardbyte.svg` (unchanged; identifies the GameDB source, without implying endorsement) | Logo created by [BenDev9](https://github.com/BenDev9), per [upstream attribution](https://github.com/LizardByte/.github/blob/81e8de9db8c471d53f7f930d56722936f2c72a73/branding/logos/attribution.md) | GNU AGPL v3 ([`licenses/AGPL-3.0-LizardByte.txt`](licenses/AGPL-3.0-LizardByte.txt)) |
| The Nexus Mods logo, from the [Nexus Mods app](https://github.com/Nexus-Mods/NexusMods.App/blob/60cb48066236b5d229eba08c32aa10f3fd2ba106/docs/images/nexus-logo-white.svg) (`docs/images/nexus-logo-white.svg`) | `app/assets/icons/brand-nexusmods.svg` (modified for Heronite in December 2026: recoloured to the text colour, view box made square, path data unchanged) | the Nexus Mods app contributors; the logo is a trademark of its owner | GPL-3.0 ([`LICENSE`](LICENSE)) |

## Illustrations

| Illustration | Files | Copyright | License |
|---|---|---|---|
| [Xbox Series](https://zacksly.itch.io/xbox-series-button-icons-and-controls), [PS5](https://zacksly.itch.io/ps5-button-icons-and-controls) and [Switch](https://zacksly.itch.io/switch-button-icons-and-controls) Button Icons and Controls | the controllers drawn in Settings → Controller (`app/src/pages/settings/controls/pad/model.rs`: Xbox Series, DualSense, Switch Pro Controller): the outlines of their bodies, shoulder buttons, d-pads, sticks and buttons, without the makers' logos, with triggers added and recoloured | Zacksly | CC BY 3.0 ([`licenses/CC-BY-3.0-Zacksly.txt`](licenses/CC-BY-3.0-Zacksly.txt)) |

## Sounds

| Sounds | Files | Copyright | License |
|---|---|---|---|
| [UI Utility Pack Vol 1](https://opengameart.org/content/jc-sounds-ui-utility-pack-vol-1) | console mode's navigation sounds (`app/assets/sounds/console/*.wav`, made by `scripts/console-sounds.py`): sets 1 and 11 of the pack, mixed to mono, resampled, cut, faded, low-passed and levelled | JC Sounds | CC BY 4.0 ([`licenses/CC-BY-4.0-JC-Sounds.txt`](licenses/CC-BY-4.0-JC-Sounds.txt)) |

## Libraries in the AppImage

The AppImage carries these libraries in `usr/lib` because not every system has them (`scripts/appimage.sh`). libxkbcommon is built unchanged from its release source (`scripts/xkbcommon.sh`); the others are taken unchanged from Ubuntu 22.04. The .deb, .rpm and Arch packages use the system's copies instead. Each one is a separate shared library: replace it in an extracted AppImage to use another build.

| Library | Files | Copyright | License |
|---|---|---|---|
| [libxkbcommon](https://xkbcommon.org) 1.13.2 | `libxkbcommon.so.0`, `libxkbcommon-x11.so.0` | The Open Group, Dan Nicholson, Silicon Graphics, Digital Equipment Corporation, Intel Corporation, Ran Benita, and the other xkbcommon authors | MIT and similar permissive licenses ([`licenses/MIT-xkbcommon.txt`](licenses/MIT-xkbcommon.txt)) |
| [libxcb](https://xcb.freedesktop.org) | `libxcb-xkb.so.1` | Copyright (C) 2001-2006 Bart Massey, Jamey Sharp, and Josh Triplett | MIT ([`licenses/MIT-libxcb.txt`](licenses/MIT-libxcb.txt)) |
| libudev, from [systemd](https://github.com/systemd/systemd) | `libudev.so.1` | the systemd contributors | LGPL-2.1-or-later ([`licenses/LGPL-2.1.txt`](licenses/LGPL-2.1.txt)); source: the [`systemd` package of Ubuntu 22.04](https://launchpad.net/ubuntu/jammy/+source/systemd) |

## Libraries in the Windows build

The Windows build links this library statically into `heronite.exe`; it reads game controllers in console mode (`crates/platform/src/controllers.rs`). It is built unchanged from the source in the [`sdl3-src`](https://crates.io/crates/sdl3-src) crate, with only the joystick and HIDAPI parts enabled.

| Library | Copyright | License |
|---|---|---|
| [SDL](https://libsdl.org) 3.4.18 | Copyright (C) 1997-2026 Sam Lantinga | zlib ([`licenses/Zlib-SDL.txt`](licenses/Zlib-SDL.txt)) |
| [HIDAPI](https://github.com/libusb/hidapi), as included in SDL (`src/hidapi`) | Copyright (c) 2010, Alan Ott, Signal 11 Software | used under the GPL-3.0 ([`LICENSE`](LICENSE)), one of its three licenses |

## Vendored C code

| Project | Files | Copyright | License |
|---|---|---|---|
| [rcheevos](https://github.com/RetroAchievements/rcheevos) v12.5.0 (only the ROM hashing, `rc_hash`) | `crates/achievements/vendor/rcheevos/` | Copyright (c) 2018 RetroAchievements.org | MIT ([`licenses/MIT-rcheevos.txt`](licenses/MIT-rcheevos.txt)) |

## Rust crates

The Rust crates Heronite depends on are listed in [`Cargo.lock`](Cargo.lock). Each one is distributed under its own license, mostly MIT and/or Apache-2.0. To list them all with their license texts, run [`cargo about`](https://github.com/EmbarkStudios/cargo-about) or [`cargo license`](https://github.com/onur/cargo-license).

`vendor/gpui-pre-linux/` is a copy of the [`gpui-pre-linux`](https://crates.io/crates/gpui-pre-linux) 0.3.8 crate (GPUI's Linux platform from [Zed](https://github.com/zed-industries/zed), Copyright Zed Industries, Inc.), under the Apache License 2.0 ([`licenses/Apache-2.0.txt`](licenses/Apache-2.0.txt), also in the folder). It is modified: `vendor/gpui-pre-linux/PATCHES.md` lists the changes.

`vendor/gpui-pre-windows/` is a copy of the [`gpui-pre-windows`](https://crates.io/crates/gpui-pre-windows) 0.3.8 crate (GPUI's Windows platform from [Zed](https://github.com/zed-industries/zed), Copyright Zed Industries, Inc.), under the Apache License 2.0 ([`licenses/Apache-2.0.txt`](licenses/Apache-2.0.txt), also in the folder). It is modified: `vendor/gpui-pre-windows/PATCHES.md` lists the changes.

`app/src/ui/input_widget.rs`, `app/src/ui/slider.rs`, and the client-side window border helpers in `app/src/ui/window_area.rs` are adapted from [`gpui-component`](https://github.com/longbridge/gpui-kit) 0.7.1 (Copyright 2024 - 2026 Longbridge), under the Apache License 2.0 ([`licenses/Apache-2.0.txt`](licenses/Apache-2.0.txt)). They are modified for Heronite to sit directly on `gpui-base`.

## External tools

Heronite runs these programs if they are installed or downloads them on demand into the data folder. Heronite does not include them (optional compatibility and graphics tools such as DXVK, VKD3D-Proton, dxvk-nvapi, ReShade, and RenoDX are also downloaded on demand under their own licenses):

- [legendary](https://github.com/legendary-gl/legendary) (GPL-3.0) for Epic Games, downloaded from its GitHub releases when not installed
- [gogdl](https://github.com/Heroic-Games-Launcher/heroic-gogdl) (GPL-3.0) for GOG downloads and cloud saves, downloaded from its GitHub releases when not installed
- [nile](https://github.com/imLinguin/nile) (GPL-3.0) for Amazon Games, downloaded from its GitHub releases when not installed
- [butler](https://github.com/itchio/butler) (MIT) for itch.io, downloaded from itch.io's servers when not installed
- [heroic-epic-integration](https://github.com/BananaWorks07/heroic-epic-integration) (MIT) for the dummy `EpicGamesLauncher.exe` wrapper used by Epic games with `USE_FAKE_EPIC_EXE`, downloaded from its GitHub releases when a game needs it
- [Comet](https://github.com/imLinguin/comet) (GPL-3.0) for GOG game achievements, with its dummy `GalaxyCommunication` service, downloaded from its GitHub releases when a GOG game first needs it
- [fuse-overlayfs](https://github.com/containers/fuse-overlayfs) (GPL-2.0-or-later) for Linux per-game mod overlays, downloaded from its GitHub releases when not on `PATH`
- [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) (GPL-3.0) for running Proton builds outside Steam on Linux, downloaded from Lutris's runtimes when `umu-run` is not installed
- [Ludusavi](https://github.com/mtkennerly/ludusavi) (MIT) for save backups
- [rclone](https://github.com/rclone/rclone) (MIT) for cloud sync (**Settings → Cloud**), downloaded from rclone's site when not installed
- [FFmpeg](https://ffmpeg.org) (LGPL-2.1-or-later; static Windows builds from [shaka-project/static-ffmpeg-binaries](https://github.com/shaka-project/static-ffmpeg-binaries) are GPL and downloaded on demand) for store trailer playback and video helpers
- [gpu-screen-recorder](https://git.dec05eba.com/gpu-screen-recorder/about/) (GPL-3.0) for the replay buffer on Linux
- [MAKO](https://github.com/eugeniosegala/MAKO) for frame generation on Linux: MAKO Renderer (GPL-3.0-or-later) and the MAKO FG model and runtime by Eugenio Segala (CC BY-NC 4.0, binary only), downloaded unmodified from its official GitHub release when picked
- Wine/Proton builds downloaded by the Wine Manager (such as [GE-Proton](https://github.com/GloriousEggroll/proton-ge-custom) and [Proton-CachyOS](https://github.com/CachyOS/proton-cachyos)), under their own licenses
