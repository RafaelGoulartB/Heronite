# Local achievements

Heronite can read progress that a PC game already saves as `achievements.json`
(GSE or Goldberg) or `achievements.ini` (including CODEX and RUNE). This is off by
default. The reader leaves the original files alone.

## Set up a game

1. In **Settings → Achievements → Game files**, turn on **Read achievements from game files**.
   This applies to all eligible games. Each game keeps its own folder and Steam App ID.
2. On the game page, hover over **Achievements** to see the arrow. Click the heading
   and choose **Find files**. An empty card also has a **Find files** button. If the
   card shows progress, **View all → Find files** opens the same controls.
3. Choose **Scan now** or press **F5**. Check the Steam App ID, the list of available
   achievements and the file containing your progress. Expand **Folders checked** for the save locations.
4. If needed, choose a **Save folder** and enter the **Steam App ID**. Choose **Save and scan**.
   You can supply either field on its own. **Reset** tries automatic detection again.

This applies to PC games that run outside Steam. Games launched through Steam
and console games use their own achievement sources. The **Turn on achievements**
switch must be on.

![Find files in the Achievements heading menu on the game page](../assets/screenshots/achievements-game-files-menu.webp)

<details>
<summary>What the card looks like before Heronite finds a list</summary>

With file reading on, an eligible game gets a small card until a list is
available. A list from a store or an extension takes precedence over this card.

![An empty Achievements card with a Find files button and the arrow beside the heading](../assets/screenshots/achievements-game-files-empty.webp)

</details>

### When the card is missing

Click the gear below **Play**, then choose **Saves → Local achievements → Find files**.
You can also select the game, press **Ctrl+K** and search for **Local achievements**.
Both paths work before the first unlock. If file reading is off, you can enable
it there. You don't need to install a backup tool. Closing the dialog returns
you to the screen you opened it from.

![Find files in Game settings under Saves](../assets/screenshots/achievements-game-files-saves.webp)

<details>
<summary>Where to turn on file reading for all eligible games</summary>

![The Game files option in Settings → Achievements](../assets/screenshots/achievements-game-files-settings.webp)

</details>

### Keyboard controls

| Key | Action |
| --- | --- |
| Ctrl+Tab or Ctrl+Shift+Tab | Move between the lists and **Find files**. |
| Ctrl+L, then Tab | Focus the save folder, then the App ID. |
| F5 | Save valid changes and scan the local files. |
| Ctrl+I | Show or hide the folders checked. |
| Ctrl+Shift+R | Reset the overrides and try automatic detection. |
| Ctrl+D | Ask to forget Heronite's local copy. Enter confirms and Esc cancels. |
| Page Up or Page Down | Scroll through the details or achievement list. |

## Which folder to choose

The save folder contains **your progress**. Pick the folder containing
`achievements.json` or `achievements.ini`. If the folder is named after the
game's App ID, you can also select its parent and supply the ID. For example,
for `GSE Saves/123456/achievements.json`, select `123456`, or select `GSE Saves`
and enter `123456`. An explicit folder limits the search to that location,
even when another profile has a newer save elsewhere.

The App ID is the number after `/app/` in the game's Steam store address.
Heronite checks a numbered save folder, the game's `steam_appid.txt` or
`steam_emu.ini`, its launch settings and the Collection's Steam match.
The number you type takes priority.

| Environment | Common save locations |
| --- | --- |
| Native Linux | `$XDG_DATA_HOME/GSE Saves/<id>/` or `~/.local/share/GSE Saves/<id>/`. Older installations may use `Goldberg SteamEmu Saves`. |
| Wine and Proton | Under the game's prefix, check `drive_c/users/<user>/AppData/Roaming/GSE Saves/<id>/` and `drive_c/users/Public/Documents/Steam/CODEX/<id>/` or `Steam/RUNE/<id>/`. Proton often puts `drive_c` inside `pfx`. |
| Windows | `%APPDATA%\GSE Saves\<id>\`, `%APPDATA%\Goldberg SteamEmu Saves\<id>\`, or `%PUBLIC%\Documents\Steam\CODEX\<id>\` and `%PUBLIC%\Documents\Steam\RUNE\<id>\`. |

The reader also checks portable save locations and GSE's `GseSavePath`,
`local_save.txt` and `configs.user.ini` settings. If you use a different prefix,
a removable drive or a sandbox, check that Heronite can read the chosen folder.

## Understand the result

![A scan with the App ID, list and progress file for one game](../assets/screenshots/achievements-game-files-dialog.webp)

- **List found, no unlock file.** The list in `steam_settings/achievements.json`
  describes the game's achievements. The game may create the player's save only
  after the first unlock. Check the save folder again after playing.
- **Save found, no list.** Heronite can read the list from the Steam client or
  request it from Steam using the App ID. Check the number and the connection.
  A previously read list for the same App ID can be reused offline. The number
  of entries in a partial save cannot establish the game's total.
- **Unreadable file or no matching IDs.** Check that the save belongs to this game
  and profile. If the game is writing the file, let it finish and scan again.
  A failed change of profile leaves your previous settings and copy intact.
- **Different App ID detected.** Heronite keeps your unlocks and partial
  progress when an automatic match changes. Check that the save belongs to
  the right game, then enter the new App ID to switch.
- **More than one source.** The game's default source still supplies the
  Collection totals. The dialog lets you inspect the other lists, including
  achievements [imported by an extension](extension/extensions.md#achievements-a-game-has-no-source-for).

**Forget these achievements** removes Heronite's local copy after confirmation.
It keeps the save folder, App ID, original files and other sources. The next
refresh can restore the copy, including after playing or reopening Heronite.
Choose **Scan now** or **Update now** in Settings to read the files immediately.
Heronite also checks for changes while the game runs if you enable notifications
or automatic captures. You can set up captures in **Settings → Achievements →
Moments** even with notifications off. A manual scan never triggers a screenshot
or replay.

Steam can receive the App ID and requests for descriptions, icons and rarity.
The reader does not upload save contents or folder paths to Steam. See
[Privacy](../PRIVACY.md) for details.
