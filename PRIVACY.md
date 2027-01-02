# Privacy policy

Last updated: January 1, 2027

Heronite is a game launcher that runs on your PC. It has no Heronite account, no server, no ads and no telemetry, so the Heronite project receives none of your data. This policy applies to Heronite on Linux and Windows.

## What Heronite keeps on your PC

Heronite keeps its data in plain files, in these folders:

| | Windows | Linux |
|---|---|---|
| Data | `%APPDATA%\heronite\data` | `~/.local/share/heronite` |
| Settings | `%APPDATA%\heronite\config` | `~/.config/heronite` |
| Cache | `%LOCALAPPDATA%\heronite\cache` | `~/.cache/heronite` |
| Screenshots | `Pictures\Heronite` | `~/Pictures/Heronite` |

A portable copy keeps all of it in its own folder. See [Files and folders](https://heronite.app/docs/files-and-folders/) for what each file holds.

- **Your Collection:** the games you own or added, play sessions and play time, statuses, favourites, ratings, notes, journal entries and per-game settings.
- **Settings**, art you chose, and cached covers and game details.
- **Screenshots and replays** you capture. Automatic achievement captures are off by default. When you turn on Moments, Heronite saves files in your captures folder and links each one to the game, achievement names, identifiers, sources and unlock times in the local Journal. This needs no account. On Linux, a fullscreen monitor capture can also include other apps’ notifications or overlays. Removing a file leaves the Journal entry and your notes in place.
  - On niri, Moments captures only the focused game window. Heronite checks the window ID, the owning game process, focus and the active session before and after capture. It skips a screenshot if verification fails. For xwayland-satellite, Heronite also queries local X11 focus, window class and X-Resource process IDs. It requires matching focus and a unique matching class on the proxy, not just a window name. The default uses `grim -T`. Heronite never switches methods automatically.
  - If you choose **Native IPC**, niri 26.12 **overwrites your clipboard with the screenshot**. The image can stay in the clipboard or a clipboard manager’s history even if Heronite later discards the frame. Heronite requests a temporary PNG in a private directory under `XDG_RUNTIME_DIR` and removes that directory after each attempt. Only a verified frame goes into your captures folder and Journal.
- **Logs.** They contain file paths and game names, and stay on your PC unless you attach them to a bug report yourself.
- **Sign-ins, keys and passwords**, described next.

## Sign-ins, keys and passwords

You sign in to Epic Games, GOG, Amazon, itch.io, Xbox and EA on the store's own login page, so Heronite never sees those passwords. It keeps the session the store gives back:

- **Epic Games, GOG, Amazon and itch.io:** kept by [legendary](https://github.com/derrod/legendary), [gogdl](https://github.com/Heroic-Games-Launcher/heroic-gogdl), [nile](https://github.com/imLinguin/nile) and itch.io's butler in their folders inside the data folder. These are ordinary files that any program running as your user can read. Heroic stores them the same way.
- **Xbox, EA and extension sign-ins:** sealed with Windows DPAPI, so only your Windows user on that PC can open them. On Linux, EA and extension sign-ins go to the system keyring.

A few things are typed into Heronite itself:

- **RetroAchievements:** you type your password once. Heronite sends it to RetroAchievements, keeps only the token it gets back, and writes that token into your emulators' settings so you don't have to sign in inside each one.
- **FTP, SMB and WebDAV** (for sync): the password is saved in `rclone.conf` in the settings folder. rclone obscures it, but it is not encrypted.
- **Sunshine:** the username, and the password sealed with DPAPI.
- **Steam Web API** setup under **Stores and apps → Steam** protects your key with Windows DPAPI or the Linux keyring. Heronite saves your choice of library source locally. When available, the library and achievement records include the Steam account ID so progress from different players stays separate. Switching back to this PC keeps the key for achievements. Choose **Forget key** to remove it.
- **API keys** you paste for SteamGridDB, IGDB and Nexus Mods, and Steam keys entered only in **Settings → Achievements**, are saved as plain text on your PC. Connecting the Steam Web API library moves the Steam key to protected storage.

Heronite reads your Steam library from the local client by default. If you select the Steam Web API, it requests your owned games, playtime and last played dates directly from Valve. During setup it also requests your profile name so you can check the account before importing. Both sources read Steam's local files to detect installed games. Neither asks for a Steam password or QR sign-in. With **Count games started outside Heronite** on, it also follows Steam's local log and, on Windows, checks which game Steam reports in the registry.

**Also check running programs** is a separate choice. Both switches are off by default. Every five seconds, Heronite compares the paths and package IDs of running programs with games in your Collection. It can read launch arguments to identify scripts, Wine programs, ROMs and games that share a launcher, and environment variables such as the Wine prefix, AppImage path and Flatpak ID on Linux. Matching happens on your PC. Heronite does not save or send the process list, command lines or environments. It keeps the matched game's session and the process IDs, start times and any matched ROM path needed to resume tracking after a restart. The usual settings for play time, add-ons and sync apply to these sessions too.

Local achievements are off by default. Enabling them lets Heronite read existing achievement files and save a copy of the results, the folder you choose and the Steam App ID in your library. Heronite can ask Steam for the achievement list, icons and rarity using the App ID. It does not send your save files or their paths to Steam. Extensions with permission to read games can query the saved achievement lists and progress. That call does not expose file paths or grant access to the files.

The **Recomps** page reads the lists of installed recomps that RecompLauncher and Quiver Launcher keep on your PC, to offer to import them. Nothing of them is sent.

## What Heronite sends, and where

Heronite's own features connect to the services below. Each one sees your IP address and has its own privacy policy. Add-ons can contact other sites (see [Add-ons](#add-ons)).

| Service | When | What it receives |
|---|---|---|
| The stores you sign in to (Epic Games, GOG, Amazon, itch.io, Xbox, EA) | Listing, installing and updating your games, cloud saves, achievements | Your session for that store |
| Steam store and Steam Community | Game details, public achievement lists and the pictures of your DLC | The Steam ID of the game or DLC |
| Steam Web API | Account preview and owned games when selected, achievement data and rarity | Your SteamID64 for player data, the game ID for achievements and your API key in a request header for authenticated calls |
| Game details and art: SteamGridDB, IGDB, LaunchBox, HowLongToBeat, ProtonDB and the others in **Settings → Metadata** | Filling in covers and details | A game's name or store ID, and your key where the service needs one. Without a SteamGridDB key, art searches go through Bottles' proxy at `steamgrid.usebottles.com` |
| DuckDuckGo, Bing or Google | Only when you search for art in the art picker | Your search text |
| RetroAchievements | Only if you connect your account | Your username, your token and the games you look up |
| Nexus Mods and Thunderstore | When you browse or install mods | Your Nexus Mods key goes to Nexus Mods only |
| GitHub | Update checks (at start and every few hours; turn off in **Settings → About**), downloading updates, Wine and Proton builds, tools and the add-on catalog | A normal download request |
| RecompLauncher, Quiver Launcher, and the sites that host their pictures and downloads (mostly GitHub) | When you open **Recomps** or install from it, and every few hours for new versions while a recomp is installed | A normal download request; which recomps you have is not sent |
| Lutris, umu, ReShade, rclone.org and the Battle.net, EA, Ubisoft and Rockstar installers | When a feature needs that download | A normal download request |
| Your Sunshine server | Only if you set it up | Your Sunshine username and password, and the games you add to it |
| The cloud account or server you choose (through [rclone](https://rclone.org/)) | Only if you set up sync or cloud backups | What is listed under [Backups and sync](#backups-and-sync) |

Games, and the store tools that install them, may collect data under their own terms.

## Backups and sync

Both are off until you turn them on, and the data goes only to the folder or account you pick.

- **Backups** go to a folder you choose. Every backup includes your Collection, which also holds your SteamGridDB and IGDB keys. By default it also includes your sign-ins: the store sessions, the RetroAchievements token, Steam keys entered only in Achievements, the cloud account in `rclone.conf` and extension secrets. The protected Steam Web API key stays on this PC. After restoring elsewhere, enter it again. Keep that folder private, or turn off **Store sign-ins** in **Settings → Backups**.
- **Sync between PCs** sends each game's status, favourite, rating, notes, hidden state, play time and sessions, along with your custom statuses, smart groups, extension data, and each PC's name, operating system and Heronite version. Store sign-ins, installed games and game settings stay on each PC.
- **Cloud backups** can send Heronite backups, game saves, screenshots and replays, each only if you turn it on.

To connect Google Drive, Dropbox, OneDrive or Box, you sign in with that service in your browser, and the access token rclone gets is saved in `rclone.conf` in the settings folder. The Heronite project has no access to that account. To revoke Heronite's access, use the provider's account settings.

## How long data is kept

Heronite keeps your data until you delete it. Two things are trimmed automatically:

- Launcher logs: the last 7 days.
- Backups: the newest 10, which you can change in **Settings → Backups**.

Files sent to a cloud account stay there until you delete them there. Deleting a screenshot on your PC does not delete its cloud copy.

## Add-ons

Extensions, themes and metadata sources from the add-on catalog are made by other people. An extension runs in a sandbox and can only reach the sites its manifest lists or that you allow. **Settings → Extensions** shows which sites each one has contacted. What an add-on does with the data it gets is up to its author.

Heronite checks add-on catalogs for updates after startup and every 12 hours. If a catalog is unavailable, Heronite tries that catalog again five minutes later. It checks the lists that supplied your installed themes and metadata sources, including custom lists. For extensions it also checks all configured lists for revoked versions. These requests download the catalog index. Heronite compares versions locally and does not send the list of installed add-ons.

## Deleting your data

- Sign out of a store on its page in Heronite. You can also remove Heronite's access in your account settings on the store's website.
- On Windows, the uninstaller asks whether to delete your library, settings and cache. A silent uninstall, such as `winget uninstall`, keeps them; delete the folders listed above yourself. On Linux, delete those folders.
- Delete backups and synced files from the folder or cloud account you chose.

The project holds nothing about you, so there is nothing to request from it.

## Changes

Changes to this policy are listed in this file's [history](https://github.com/RafaelGoulartB/Heronite/commits/main/PRIVACY.md), and the date at the top is updated.

## Contact

Ask in [GitHub issues](https://github.com/RafaelGoulartB/Heronite/issues), or email [security@heronite.app](mailto:security@heronite.app) for anything you'd rather not post in public.
