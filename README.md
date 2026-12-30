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

Heronite brings your games from Steam, Epic Games, GOG, Amazon Games, itch.io, Xbox and PC Game Pass, Battle.net, EA app, Ubisoft Connect, and Rockstar Games, plus emulated, native Linux, and Windows games, into one Collection. It launches them natively, through Wine/Proton on Linux, or through an emulator, records every session, and [stays light on your PC](#light-on-your-pc) as a native Rust app (GPUI, GPU rendered).

Coming from Heroic, Lutris, Bottles, Faugus, GOG Galaxy, or Playnite? Heronite imports your games from them. You can also [import games and play time from RecompLauncher and Quiver Launcher](#recomp-launcher).

## 📥 Download

<div align="center">

| Download | Details |
|:---|:---|
| **🐧 [Linux AppImage](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-x86_64.AppImage)** | Any distro · Self-updating |
| **🪟 Windows x64** · [Installer](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-Setup-x86_64.exe) · [Portable ZIP](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-Portable-x86_64.zip) | Windows 10/11 · Intel and AMD |
| **🪟 Windows ARM64** · [Installer](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-Setup-aarch64.exe) · [Portable ZIP](https://github.com/RafaelGoulartB/Heronite/releases/latest/download/Heronite-Portable-aarch64.zip) | Windows 11 on ARM · Snapdragon |

**Other installation options**

| Platform | Install with |
|:---|:---|
| 🪟 Windows | [Scoop](docs/INSTALL.md#windows) |
| 🐧 Arch Linux | [Pacman](docs/INSTALL.md#arch-linux) · [.pkg.tar.zst](https://github.com/RafaelGoulartB/Heronite/releases/latest) |
| 🐧 Debian / Ubuntu | [APT](docs/INSTALL.md#debian-and-ubuntu) · [.deb](https://github.com/RafaelGoulartB/Heronite/releases/latest) |
| 🐧 Fedora | [DNF](docs/INSTALL.md#fedora) · [COPR](docs/INSTALL.md#fedora-copr) · [.rpm](https://github.com/RafaelGoulartB/Heronite/releases/latest) |
| ❄️ NixOS / Nix | [Nix flake](docs/INSTALL.md#nixos-and-nix) |

[Installation guide](docs/INSTALL.md)

</div>

The Windows files are not code-signed yet, so SmartScreen may warn about them: choose **More info**, then **Run anyway**.

---

## Your library, organized

- **Collection** lets you switch between Focus, Grid and List directly in the header. Click the active view to change its layout. With the keyboard, press <kbd>Ctrl</kbd> <kbd>L</kbd>, choose a view with the arrow keys and press <kbd>Enter</kbd>. Group or filter games by system, status, store, genre, series, game mode or year, and filter by Steam tags. Select a game for screenshots, How Long To Beat, achievements and a play timeline.
- **List** puts playtime, ratings, install sizes and other details side by side. Open **Choose columns…** to add custom fields and HowLongToBeat estimates for Main Story, Main + Extras and Completionist. On Linux, enable **Download ratings for the whole library** in the ProtonDB metadata settings to add its column. Click a heading to sort, click again to reverse the order, or drag its edge to resize. Rows start at 46 px. Adjust [row height in **List → Layout**](assets/screenshots/collection-list.webp) or **Settings → Appearance → Layout**.
- **Ratings:** give a game half stars or a grade out of 100, and sort, group or build smart categories by it.
- **Journal:** notes on your play days, screenshots and replays.
- **Local achievements** let you choose a save folder, scan a game for JSON or INI progress and see which files Heronite found.
- [**Achievement moments**](assets/screenshots/achievement-moments.webp) are off by default. In **Settings → Achievements → Moments**, choose a screenshot before the notification or the last 30 seconds of an active Linux replay. Find captures in the game’s Journal and your year in review, even with notifications off. The rare filter includes only achievements unlocked by less than 15% of players and skips those with no percentage.
  The source must report an unlock in the current session within the last 10 seconds. A late update still counts toward your achievements. Heronite checks that the game is in focus. Screenshots use the game window on Windows or `grim` on Hyprland and Sway. When Hyprland provides a window ID, `grim -T` is required even in fullscreen. Without a window ID, the game must fill the monitor. Replay needs 30 uninterrupted seconds of that game on the recorded monitor with the audio you selected. Heronite skips automatic clips while the recorder is saving another replay or if any frame predates verified gameplay. When the recorder includes extra frames, Heronite uses FFmpeg to trim the clip to 30 seconds. Choosing Moments never starts the recorder.
- **Views:** filter, sort, and save presets like Playing now or Backlog. Search forgives typos.
  Use the [arrow button next to **Group by**](assets/screenshots/collection-groups.webp) in the view menu or quick toolbar. Inward arrows collapse all groups (<kbd>Ctrl</kbd> <kbd>↑</kbd>) and outward arrows expand them (<kbd>Ctrl</kbd> <kbd>↓</kbd>). Only groups matching your search and filters change.
- **Bulk edits:** change many games at once, with undo.
- **Command palette:** <kbd>Ctrl</kbd> <kbd>K</kbd> opens any page, action, or game.
- **Add any game:** programs, browser games, scripts, or ROM folders, with art from Steam, SteamGridDB, IGDB, and more.
- **Experimental PC metadata:** opt-in, keyless PC metadata and artwork from IGDB via LizardByte GameDB, with verified store IDs where available.

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/collection.webp"><img src="assets/screenshots/collection.webp" width="100%" alt="Collection in Focus view with ELDEN RING selected, showing screenshots, overview, details, and the play timeline over the game's art" /></a><br /><sub><b>Collection</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/command-palette.webp"><img src="assets/screenshots/command-palette.webp" width="100%" alt="Command palette searching for 'contr', listing matching games and the play, settings, and open folder actions for Control" /></a><br /><sub><b>Command palette</b></sub></td>
  </tr>
</table>

## Stores and launchers

In **Stores and apps**, select a store and click the gear in the upper-right corner of [**Your library**](assets/screenshots/store-library.webp) to open [**Library settings**](assets/screenshots/store-library-settings.webp). Turn off **Read my Ubisoft Connect library**, for example, to stop automatic imports and keep the games already in your Collection. To clear those imports too, choose **Remove games imported from Ubisoft Connect** and confirm. This turns off reading and removes those games and their play history without uninstalling anything. Games you added yourself stay.

- **Epic Games, GOG, and Amazon Games:** log in and install, update, repair, or move games from one download queue. On Windows, games from their official launchers come in without downloading again.
  - On Windows, open **Stores and apps → Epic Games** and use [**Game launcher**](assets/screenshots/epic-launcher.webp) to choose **Legendary** (the default) or the **Epic Games Launcher** installed on your PC. If you choose Epic, it handles new downloads and launches games it recognizes in the same folder. Games installed only through Legendary keep using it. Heronite uses Legendary to read your library and can import games from both the classic and new Epic launchers.
  - For games installed by the new Epic Games Launcher, **Uninstall** opens Epic's confirmation even when you play through Legendary. Heronite keeps the game marked as installed until Epic removes it.
- **itch.io** lets you install, update, and uninstall games you bought or claimed. Log in with your browser (Linux) or an API key. Heronite uses butler, itch.io's own download tool. Windows-only games run under Wine/Proton on Linux.
  - Already using the itch app? Choose its games folder under **Stores and apps → itch.io → Install folder**. If itch.io uses the default folder, changing it in **Settings → General** also starts a scan.
  - Heronite uses itch receipts to match installed games to your library and add missing ones, even when you're signed out. Use [**Scan folder**](assets/screenshots/itch-app.webp) to check again.
  - In **Files and versions**, pick which copy **Play** starts. The itch app keeps managing its own copies. **Unlink** removes the connection without deleting any files.
- **Steam** reads your library from the Steam app on this PC by default, including Steam Families. You don't need to sign in to Heronite.
  - To sync your own games, playtime and last played dates without the Steam app, open **Stores and apps → Steam → [Other methods](assets/screenshots/steam-library-source.webp)**. Choose **Set up** beside [**Steam Web API**](assets/screenshots/steam-web-api.webp) and enter your [SteamID64](https://store.steampowered.com/account/) and [personal API key](https://steamcommunity.com/dev/apikey). Select **Verify**, check the account and game count, then choose **Use Web API**. Steam must allow access to your game details.
  - In Flatpak, choose **Read library now** or **Settings → Achievements → Update now** to unlock the key for the session. Automatic reads can then run without password prompts.
  - Only one source syncs at a time. Heronite remembers your choice when Steam opens. When you switch sources, your Collection keeps the higher playtime for each game. **Use this PC** switches back and keeps the key for achievements. **Forget key** removes the saved key. Both sources detect local installations from Steam's files. Installing and launching games still requires Steam.
- **Xbox and PC Game Pass (Windows):** Microsoft Store and Game Pass games show up in your Collection, launch from Heronite, and count their play time.
- **Battle.net, EA app, Ubisoft Connect, and Rockstar Games:** their games join your Collection, through the store's own app on Windows and in its own Wine prefix on Linux. Connect your EA account on the EA app's page to also see the EA games you own that are not installed.
- **Other launchers** can keep games in sync with Heroic, Lutris, Bottles, and Faugus on Linux, and with Heroic, GOG Galaxy, and Playnite on Windows. Open **Settings → Connected apps → Other launchers**.
  - **GOG Galaxy on Windows** reads your local Galaxy 2 library without a separate GOG sign-in. If more than one account is available, choose the account number first. Turn on [**GOG Galaxy**](assets/screenshots/gog-galaxy.webp) for installed GOG games and games added by hand. You can include uninstalled games and games from linked platforms separately. Galaxy starts installed games.
  - [Games imported from Galaxy](assets/screenshots/gog-galaxy-games.webp) keep cached covers, play time, last played dates, ratings and tags. Tags become categories. You can change ratings, categories and hidden games in Heronite without changing Galaxy. Use **Bring in now** to refresh after Galaxy updates its library.
  - **Playnite on Windows** can import directly. When Heronite detects Playnite, turn on the Playnite switch to import and sync your games. The ZIP backup is optional.
  - **Playnite ZIP backups** work on both Linux and Windows, even without Playnite installed. Click **Choose ZIP…**, [review the game count and filters](assets/screenshots/playnite-backup.webp), then click **Import**. Use a Playnite 10 backup containing the game library (`library/games.db`). A ZIP containing only app settings has no games to import.
  - Games keep their details, notes, categories, ratings, completion status and play time. Include library files and extension data in the backup to bring artwork and Game Activity sessions too. New games appear as uninstalled. Use **Edit game** to choose a local executable. The import skips scripts, launch commands and global Playnite settings.
  - If a damaged picture or session file stops an import, keep the original backup and make a separate ZIP containing just the `library` folder with its `.db` files. You can import a complete backup later to fill in missing images and sessions.
- **Games you already have:** add one by hand, or a whole folder at once.
- **Software:** keep OBS, a mod manager, or a controller mapper one click away in the ☰ menu. Pick them from the programs Heronite finds on your PC (Start menu and Microsoft Store apps on Windows; `.desktop` entries, Flatpak and Snap included, on Linux) or add any other, and list them in the library too if you want.

## Configure and play

- **Wine and Proton (Linux):** per-game version and prefix, DXVK, gamescope, FPS limit, DLSS/FSR upgrades, Winetricks, and frame generation: [MAKO FG](https://github.com/eugeniosegala/MAKO), free, downloaded by Heronite when you pick it and changed from the in-game overlay while you play, or Lossless Scaling through lsfg-vk.
- **Wine Manager (Linux):** download Proton-CachyOS, GE-Proton, and other builds, and manage prefixes.
- **Launching:** scripts before and after, programs alongside (like trainers), and presets to reuse.
- **Hooks:** your own scripts or programs when Heronite opens, closes, comes to the front or leaves it, and when any game starts or ends (Settings → Hooks).
- **Sandbox (Linux):** run untrusted games without network or access to your home folder.
- **ROM titles.** Scanning puts trailing articles first, so `Legend of Zelda, The (USA) (Rev 1).nes` appears as **The Legend of Zelda**. For titles from reliable matches such as LaunchBox, turn on **Settings → Metadata → When details arrive → Use metadata titles for emulated games** (off by default). For games already in your collection, choose [**Update metadata → ROM titles**](assets/screenshots/rom-titles.webp). You can undo the batch. Custom titles, sort names and files stay unchanged.
- **Emulators:** detected by themselves, installed from inside Heronite (AppImage, Flatpak, your distribution's packages, winget or Scoop), or added with RetroArch cores, with ROM scanning and save states. [Browse PS1 and PS2 memory cards](assets/screenshots/memory-cards.webp) and export individual saves.
- **GOG achievements without GOG Galaxy:** [Comet](https://github.com/imLinguin/comet) runs beside GOG games on Windows and Linux, so what they unlock counts on your GOG account and shows over the game as it happens.
- **[Controller profiles on Linux](docs/CONTROLLERS.md)** let you emulate an Xbox controller, remap buttons and switch layouts automatically for each game with InputPlumber.
- **In-game overlay:** volume, screenshots and notes over the game, with the tabs you choose; Linux also has live FPS limits and frame generation (MAKO) and can show or hide MangoHud. Windows supports windowed/borderless games, with Ctrl+Shift+G or an XInput controller's Back+Start ([limits](docs/WINDOWS-MIGRATION.md#-in-game-overlay)).
- **[Audio mixer](docs/AUDIO.md)** lets you assign existing devices to Game, Chat, Media and other channels, rename or reorder them and hide individual apps. Automatic detection stays on by default.
- **MangoHud (Linux):** choose what its HUD shows over every game (frame rate, frame times, temperatures, load) and how it looks, with a live preview and presets (Settings → MangoHud). When MangoHud is missing, Heronite installs it with your distribution's package manager or shows the command. Game defaults → MangoHud → Also in Steam games puts it in Steam games too, whose launch options Steam keeps: each gets it once, and starting hidden or shown follows the defaults.
- **[Replay on Linux](docs/AUDIO.md#record-two-tracks-on-linux)** saves the last seconds of play with Guide + X using [gpu-screen-recorder](https://git.dec05eba.com/gpu-screen-recorder/about/). Mix game audio, chat and your microphone on one track and keep game audio alone on another.

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/game-settings.webp"><img src="assets/screenshots/game-settings-proton.webp" width="100%" alt="Control's Compatibility settings: GE-Proton-latest as the version, ProtonDB Platinum with the recommended build, the game's prefix, and the Winecfg, Winetricks, and Run .exe in prefix buttons" /></a><br /><sub><b>Proton and prefix, per game</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/wine-manager.webp"><img src="assets/screenshots/wine-manager-builds.webp" width="100%" alt="Wine Manager with Proton-CachyOS, GE-Proton, DW-Proton, UMU-Proton, and Proton-EM, each explained, next to the list of Proton-CachyOS builds" /></a><br /><sub><b>Wine Manager</b></sub></td>
  </tr>
</table>

## Look back at what you played

- **Statistics:** play time by week, month, or year, plus a yearly backlog goal.
- **Year in review:** your year as full-screen stories, with a card to share.
- **Sessions:** every launch is recorded, and screenshots are matched to the game.
- **Games you open elsewhere:** [count play time from other stores, shortcuts and game executables](#games-started-outside-heronite) while Heronite is open or in the tray.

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

### Games started outside Heronite

Under [**Settings → General → Games**](assets/screenshots/outside-games.webp), turn on **Count games started outside Heronite** to follow Steam. Turn on **Also check running programs** for other ways of starting a game. Both switches start off. If you already enabled Steam tracking, the second switch stays off until you choose it.

Keep Heronite open or in the tray. Every five seconds, it looks for installed games in your Collection. You can start a game from a store, a desktop shortcut, a terminal, a mod manager or the executable itself. Time starts when Heronite recognizes the game. As with games started from Heronite, the timeline and statistics skip sessions shorter than two minutes.

- On Linux and Windows, Heronite matches the game program or its installation folder. This works with Battle.net, the EA app, Ubisoft Connect, Rockstar, Epic, GOG, Amazon, itch.io, Zoom, Steam and games you added or imported from other launchers.
- On Linux, it also recognizes Wine and Proton paths, AppImages, Flatpak app IDs and Snap games. On Windows, it can identify Microsoft Store and Xbox games by application or package ID.
- Emulated games need a known emulator and a ROM visible in its launch arguments. Choosing a ROM inside an open emulator may leave no way to identify it.

If a game is missed or a tool in its folder counts as play, open **Game settings → Start**. Choose the exact game program to follow (emulators still need a ROM), or enable **Ignore this game when started outside Heronite**. Turning off tracking keeps the time recorded so far and leaves the game running.

Heronite skips ambiguous matches. Browser and streaming sessions, protected processes, games outside the sandbox's view and very short launches can go undetected. Detecting a session does not run your launch scripts or start companion programs.

## Console mode

A controller-first layout for the couch or a TV. Turn it on from the ☰ menu, the palette, or with `--console`.

[**View all**](assets/screenshots/console-view-all.webp) at the end of a shelf opens a grid of that shelf’s games. The chips show the active filters. Clear the shelf filter to browse the rest of the tab, or press B to return to the shelf.

In **Customize → Screens**, [add a tab for each system, genre or collection](assets/screenshots/console-many-tabs.webp). Under [**Edit shelves for**](assets/screenshots/console-tab-shelves.webp), choose a tab and turn on **Custom shelves** to give it its own rows. Other tabs keep the shared rows. See [how to set up tabs and shelves](docs/extension/console-themes.md#rows-for-individual-tabs).

With the [**Worlds** theme](docs/extension/console-themes.md#worlds), pick a [system](assets/screenshots/console-worlds.webp) or [genre](assets/screenshots/console-worlds-gallery.webp) to open its [home screen](assets/screenshots/console-worlds-home.webp). Use LB and RB to browse all its games or [narrow the list](assets/screenshots/console-worlds-grid.webp). For example, choose Nintendo Switch and then Adventure, or start with Adventure and pick Nintendo Switch.

To keep the original proportions of mixed box art, choose [**Customize → Covers → Cover fit → Whole cover**](assets/screenshots/console-whole-covers.webp). Each Console theme saves this choice separately from the desktop.

Whenever the [on-screen keyboard](assets/screenshots/console-keyboard.webp) opens, you can also type on a physical keyboard. Press Enter to confirm or Esc to cancel. In notes and game descriptions, Shift+Enter starts a new line.

- The **[Captures](docs/AUDIO.md#watch-from-the-controller)** tab brings each game’s screenshots and replays together. Filter by type and play, pause or resume a clip with the controller.
- **Themes:** nine layouts (Shelves, Spotlight, Cinema, Grid, Wheel, Worlds and more), with your own covers, colours, fonts, and menus.
- **Share them:** seven built-in themes, or export yours as a `.heronite-theme.json` file.
- **Light when off:** nothing loads until you turn it on. It can open at startup or when a controller connects.

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/console-home.webp"><img src="assets/screenshots/console-home.webp" width="100%" alt="Console home with SP Football Life 2026 large over its art and a Continue playing shelf of covers" /></a><br /><sub><b>Home</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/console-game.webp"><img src="assets/screenshots/console-game.webp" width="100%" alt="Console game page for ELDEN RING with Play, Status, Favourite, Game settings, Playtime, and Ludusavi backup rows next to its details" /></a><br /><sub><b>Game page</b></sub></td>
  </tr>
</table>

## Recomp launcher

Search [RecompLauncher](https://recomplauncher.com/) and [Quiver Launcher](https://quiverlauncher.com/) together for fan-made recompilations and native PC ports. You’ll need your own copy of each game.

Press <kbd>Ctrl</kbd> <kbd>K</kbd> to [browse and install recomps](https://heronite.app/features/recomp-launcher/), [import games and play time](https://heronite.app/guides/import-recomps/), or **update all recomps**. Imported games and saves stay in their original folders.

<p align="center">
  <a href="assets/screenshots/recomps.webp"><img src="assets/screenshots/recomps.webp" width="680" alt="Heronite’s recomp catalog with game covers, console filters, and a Linux build filter" /></a>
</p>

## Make it yours

- **Appearance:** dark or light, accent colour, fonts, density, and a background picture.
- **Language:** English, Portuguese (Brazil), Spanish, German, French, Chinese (Simplified), Russian, Turkish, and Polish.
- **Saves and backups:** Ludusavi save backups after each session (and, if you choose, every 15 minutes to 2 hours while you play), and scheduled Collection backups.
- **[Epic and GOG cloud saves](docs/CLOUD-SAVES.md)** compare progress, protect both copies before a replacement and let you restore a copy on this PC, including in Console mode.
- **Sync:** status, ratings, notes, and play time stay the same across your PCs or both sides of a dual boot, through a shared folder or a cloud account ([rclone](https://rclone.org/)), which can also keep your backups, saves, and screenshots.
- **Storage:** see what your games take on each disk and clean up leftovers.
- **Startup:** start with the system, and launch games from `heronite://` links.

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/console-settings.webp"><img src="assets/screenshots/console-settings.webp" width="100%" alt="Console mode settings: the Minimal, Classic, Cinema, and Pulse themes, and the theme in use with a live preview next to its focus colour, cover shape and size, corners, background picture, font, hint bar, and button glyphs" /></a><br /><sub><b>Console mode themes</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/storage.webp"><img src="assets/screenshots/storage-panel.webp" width="100%" alt="Storage settings with disk usage bars, space to free up, and a treemap of installed games by size" /></a><br /><sub><b>Storage</b></sub></td>
  </tr>
</table>

## Community add-ons

Install desktop themes, console themes, metadata sources and extensions made by the community from inside Heronite, or build your own and share them in [heronite-addons](https://github.com/RafaelGoulartB/heronite-addons).

**Docs:** [Desktop themes](docs/extension/themes.md) · [Console themes](docs/extension/console-themes.md) · [Metadata sources](docs/extension/metadata.md) · [Extensions](docs/extension/extensions.md)

If an add-on keeps Heronite from opening, start it with `--safe-mode`: it starts without the desktop theme and the general extensions for that run (metadata sources and console themes still run), and both stay installed. After a start that does not stay up, Heronite also turns extensions off for the next start by itself and says so ([more](docs/extension/extensions.md#if-an-extension-breaks-heronite)).

## Light on your PC

A single native process drawn on the GPU, with no bundled browser like Electron-based launchers carry. The idle numbers come from [`scripts/idle-cost.sh`](scripts/idle-cost.sh), so you can check them on your own PC. Usage from a collection with 200 games.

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
