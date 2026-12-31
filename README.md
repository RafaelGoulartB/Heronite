<h1 align="center"><a href="https://heronite.app"><img src="assets/icon.svg" alt="" width="44" height="51" align="absmiddle" /></a> Heronite</h1>

<p align="center">
  <a href="https://github.com/RafaelGoulartB/Heronite"><img alt="GitHub stars" src="https://img.shields.io/github/stars/RafaelGoulartB/Heronite?style=social" /></a>
  <a href="https://github.com/RafaelGoulartB/Heronite/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/RafaelGoulartB/Heronite?color=2B8CA8&label=release" /></a>
  <a href="https://github.com/RafaelGoulartB/Heronite/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/RafaelGoulartB/Heronite/total?color=2B8CA8&logo=github&label=downloads" /></a>
  <a href="https://github.com/RafaelGoulartB/Heronite/actions/workflows/ci.yml"><img alt="CI on Linux and Windows" src="https://img.shields.io/github/actions/workflow/status/RafaelGoulartB/Heronite/ci.yml?branch=main&label=CI&logo=githubactions&logoColor=white" /></a>
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-2B8CA8.svg?logo=rust&logoColor=white" />
  <a href="LICENSE"><img alt="License: GPL v3" src="https://img.shields.io/badge/License-GPL_v3-2B8CA8.svg" /></a>
</p>

<p align="center">
  Every game you own, on Linux and Windows, in one fast native launcher.
</p>

<p align="center">
  <a href="https://heronite.app"><b>Website</b></a> ·
  <a href="https://github.com/RafaelGoulartB/Heronite/releases/latest"><b>Download</b></a> ·
  <a href="https://github.com/RafaelGoulartB/Heronite/releases"><b>Release notes</b></a> ·
  <a href="https://github.com/RafaelGoulartB/Heronite/wiki"><b>Wiki</b></a>
</p>

<p align="center">
  <img alt="Heronite's Collection in Focus view: picking CONTROL and back to ELDEN RING, a look at its Compatibility, Performance and GPU settings, then the Grid view and back to Focus" src="assets/screenshots/demo.webp" width="100%" />
</p>

Bring your store libraries, local games and ROMs together in one Collection. Play natively, through Wine or Proton on Linux, or with an emulator. Heronite tracks your play time and [stays light on your PC](#light-on-your-pc).

## 📥 Download

<div align="center">

| Download | Details |
|:---|:---|
| **🐧 [Linux AppImage](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-x86_64.AppImage)** | Any distro · Self-updating |
| **🪟 [Windows Installer](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-Setup-x86_64.exe)** | Windows 10/11 · No admin required |
| **🪟 [Windows Portable](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-Portable-x86_64.zip)** | Extract the ZIP and run |

**Other installation options**

| Platform | Install with |
|:---|:---|
| 🪟 Windows ARM64 | [Installer](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-Setup-aarch64.exe) · [Portable](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-Portable-aarch64.zip) |
| 🪟 Windows | [Scoop](docs/INSTALL.md#windows) |
| 🐧 Arch Linux | [Pacman](docs/INSTALL.md#arch-linux) · [.pkg.tar.zst](https://github.com/RafaelGoulartB/Heronite/releases/latest) |
| 🐧 Debian / Ubuntu | [APT](docs/INSTALL.md#debian-and-ubuntu) · [.deb](https://github.com/RafaelGoulartB/Heronite/releases/latest) |
| 🐧 Fedora | [DNF](docs/INSTALL.md#fedora) · [COPR](docs/INSTALL.md#fedora-copr) · [.rpm](https://github.com/RafaelGoulartB/Heronite/releases/latest) |
| ❄️ NixOS / Nix | [Nix flake](docs/INSTALL.md#nixos-and-nix) |

[Installation guide](docs/INSTALL.md)

</div>

The Windows files are not code-signed yet, so SmartScreen may show a warning.

---

## Your library, organized

- Browse your **Collection** in Focus, Grid or [List](assets/screenshots/collection-list.webp) view. Compare play time, ratings and HowLongToBeat estimates side by side.
- **Group and filter** games by platform, store, genre or status. Save views like *Playing now* or *Backlog*.
- Add **local games**, browser games, scripts or entire ROM folders. Find covers and artwork on Steam, SteamGridDB and IGDB.
- Rate games and add **custom fields**. Edit several games at once and undo changes.
- Track **achievements** from stores and local saves. You can also [capture the moment you unlock one](assets/screenshots/achievement-moments.webp).
- Keep notes, screenshots and replays in each game’s **Journal**.
- Open any game, page or action from the **command palette** with <kbd>Ctrl</kbd> <kbd>K</kbd>.

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/collection.webp"><img src="assets/screenshots/collection.webp" width="100%" alt="Collection in Focus view with ELDEN RING selected, showing screenshots, overview, details, and the play timeline over the game's art" /></a><br /><sub><b>Collection</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/command-palette.webp"><img src="assets/screenshots/command-palette.webp" width="100%" alt="Command palette searching for 'contr', listing matching games and the play, settings, and open folder actions for Control" /></a><br /><sub><b>Command palette</b></sub></td>
  </tr>
</table>

## Stores and launchers

Choose which stores Heronite syncs with.

- Heronite reads your **Steam** library from the local client, including games shared through Steam Families. The Steam Web API is optional.
- **Epic Games, GOG and Amazon Games** share one download queue for installs, updates and repairs. On Windows, choose between Legendary and the Epic Games Launcher.
- **itch.io** lets you install and update games or play copies already installed by the itch app.
- **Xbox and PC Game Pass** games appear in your Collection on Windows.
- **Battle.net, EA app, Ubisoft Connect and Rockstar Games** work through their own clients on Windows and Wine on Linux.
- Sync with **Heroic** on either platform, **Lutris, Bottles and Faugus** on Linux, or **GOG Galaxy and Playnite** on Windows.
- Import [Playnite 10 backups](assets/screenshots/playnite-backup.webp) on Linux or Windows.

## Configure and play

- Manage **Wine and Proton** builds and prefixes on Linux. Choose a version per game and enable frame generation with [MAKO](https://github.com/eugeniosegala/MAKO) or Lossless Scaling.
- Install **emulators**, scan ROMs, manage save states and export individual saves from [PS1 and PS2 memory cards](assets/screenshots/memory-cards.webp).
- Customise **launch settings** with presets, scripts and companion apps. On Linux, you can restrict a game’s access to the network and your home folder.
- Unlock **GOG achievements** without Galaxy through [Comet](https://github.com/imLinguin/comet).
- Adjust volume, take screenshots and write notes in the **in-game overlay**. On Windows, use windowed or borderless mode.
- On Linux, monitor performance with **MangoHud** and save instant replays with [GPU Screen Recorder](https://git.dec05eba.com/gpu-screen-recorder/about/).

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/game-settings.webp"><img src="assets/screenshots/game-settings-proton.webp" width="100%" alt="Control's Compatibility settings: GE-Proton-latest as the version, ProtonDB Platinum with the recommended build, the game's prefix, and the Winecfg, Winetricks, and Run .exe in prefix buttons" /></a><br /><sub><b>Proton and prefix, per game</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/wine-manager.webp"><img src="assets/screenshots/wine-manager-builds.webp" width="100%" alt="Wine Manager with Proton-CachyOS, GE-Proton, DW-Proton, UMU-Proton, and Proton-EM, each explained, next to the list of Proton-CachyOS builds" /></a><br /><sub><b>Wine Manager</b></sub></td>
  </tr>
</table>

## Look back at what you played

- See your **play time** by week, month or year and set a yearly backlog goal.
- You can also track **games launched elsewhere** while Heronite is open or in the tray.
- Relive your **year in review** and share a card with your highlights.

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/statistics.webp"><img src="assets/screenshots/statistics.webp" width="100%" alt="Statistics Overview for October 2026 with total time played, cards for the other tabs, and a day-by-day chart per game" /></a><br /><sub><b>Overview</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/year-in-review.webp"><img src="assets/screenshots/year-in-review.webp" width="100%" alt="Year in review intro story: Your 2026 in games, with days, games, and sessions next to a wall of covers" /></a><br /><sub><b>Year in review</b></sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/stats-backlog.webp"><img src="assets/screenshots/stats-backlog.webp" width="100%" alt="Backlog tab for 2026 with 9 games beaten, the yearly goal ring, and the beaten games along the year" /></a><br /><sub><b>Backlog</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/year-in-review-wrap.webp"><img src="assets/screenshots/year-in-review-wrap.webp" width="100%" alt="Year in review closing story: 410 screenshots, 9 games beaten, and a share card with 711 hours played in 2026" /></a><br /><sub><b>Share card</b></sub></td>
  </tr>
</table>

## Console mode

Play from the couch with a controller. Console mode can open automatically when you connect one.

Choose a theme, customise tabs and shelves, or explore your library by system and genre with [Worlds](assets/screenshots/console-worlds.webp).

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/console-home.webp"><img src="assets/screenshots/console-home.webp" width="100%" alt="Console home with SP Football Life 2026 large over its art and a Continue playing shelf of covers" /></a><br /><sub><b>Home</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/console-game.webp"><img src="assets/screenshots/console-game.webp" width="100%" alt="Console game page for ELDEN RING with Play, Status, Favourite, Game settings, Playtime, and Ludusavi backup rows next to its details" /></a><br /><sub><b>Game page</b></sub></td>
  </tr>
</table>

## Recomp launcher

Browse, install and update fan-made PC ports from [RecompLauncher](https://recomplauncher.com/) and [Quiver Launcher](https://quiverlauncher.com/), or [import your games and play time](https://heronite.app/guides/import-recomps/). You’ll need your own copy of each game.

<p align="center">
  <a href="assets/screenshots/recomps.webp"><img src="assets/screenshots/recomps.webp" width="680" alt="Heronite’s recomp catalog with game covers, console filters, and a Linux build filter" /></a>
</p>

## Make it yours

- Personalise your **desktop** with light and dark themes, animated covers, custom fonts and backgrounds.
- Use Heronite in English, Brazilian Portuguese, Spanish, German, French, Simplified Chinese, Russian, Turkish, Japanese or Polish.
- Schedule **backups** of your Collection and protect game saves with [Ludusavi](https://github.com/mtkennerly/ludusavi).
- **Sync** progress, ratings, notes and saves across PCs or a dual boot through a shared folder or [rclone](https://rclone.org/).
- Check **disk usage** by game and clean up leftover files.

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/console-settings.webp"><img src="assets/screenshots/console-settings.webp" width="100%" alt="Console mode settings: the Minimal, Classic, Cinema, and Pulse themes, and the theme in use with a live preview next to its focus colour, cover shape and size, corners, background picture, font, hint bar, and button glyphs" /></a><br /><sub><b>Console mode themes</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/storage.webp"><img src="assets/screenshots/storage-panel.webp" width="100%" alt="Storage settings with disk usage bars, space to free up, and a treemap of installed games by size" /></a><br /><sub><b>Storage</b></sub></td>
  </tr>
</table>

## Community add-ons

Install desktop themes, console themes, metadata sources and extensions made by the community from inside Heronite, or build your own and share them in [heronite-addons](https://github.com/RafaelGoulartB/heronite-addons).

[Desktop themes](docs/extension/themes.md) · [Console themes](docs/extension/console-themes.md) · [Metadata sources](docs/extension/metadata.md) · [Extensions](docs/extension/extensions.md) · [Troubleshooting](docs/extension/extensions.md#if-an-extension-breaks-heronite)

## Light on your PC

Heronite is a native Rust app with a GPU-rendered interface. We [measured idle usage](scripts/idle-cost.sh) with a collection of 200 games.

| | Heronite Usage |
|---|---|
| Memory while idle | **~150 MB** in a single process, **~80 MB** closed to the tray |
| CPU while idle | **~0.1%** (0.05 s of CPU time over 60 s) |
| Install size | **64 MB** (app + store login helper) |
| Start to library on screen | **~215 ms** median |


## Run from source

<details>
<summary>Show build instructions</summary>

<br>

You need stable Rust. On Linux, also `clang` and `lld`, a Vulkan driver, and GTK/WebKitGTK; on Windows, the Visual Studio Build Tools ("Desktop development with C++") and [CMake](https://cmake.org) on the `PATH` (it builds SDL, which reads the controllers in console mode). Heronite downloads legendary, gogdl, and nile itself; [Ludusavi](https://github.com/mtkennerly/ludusavi) is optional.

```bash
# quick build (the login window and the extension host are their own binaries, so build them too)
cargo build --profile quick -p heronite-epic-login -p heronite-ext-host && cargo run --profile quick -p heronite

# release build, installed for the current user (Linux)
scripts/install.sh

# installer and portable zip in dist\ (Windows, needs Inno Setup 6.3 or later)
powershell -ExecutionPolicy Bypass -File scripts\windows\package.ps1
```

</details>


## Contributors

Heronite is better because of the people who gave their time to it. Thank you! 💜

<a href="https://github.com/RafaelGoulartB/Heronite/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=RafaelGoulartB/Heronite" alt="Heronite contributors" />
</a>

Feel free to contribute too: every [pull request](https://github.com/RafaelGoulartB/Heronite/pulls) and [issue](https://github.com/RafaelGoulartB/Heronite/issues) is welcome!

## License

Copyright (C) 2026 [Rafael Goulart](https://www.linkedin.com/in/rafael-goulartb/)

Licensed under the [GNU General Public License v3.0](LICENSE). Third-party components keep their own licenses; see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Contact

- **Questions and ideas:** [Discussions](https://github.com/RafaelGoulartB/Heronite/discussions)
- **Bugs:** [Issues](https://github.com/RafaelGoulartB/Heronite/issues)
- **Contributing:** start with [CONTRIBUTING.md](CONTRIBUTING.md) and the [architecture notes](docs/ARCHITECTURE.md)
- **Security problems:** report them privately, as [SECURITY.md](SECURITY.md) explains
- **Anything else:** [hello@heronite.app](mailto:hello@heronite.app)
