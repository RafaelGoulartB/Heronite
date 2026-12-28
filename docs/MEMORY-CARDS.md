# PlayStation memory cards

Open **☰ → Emulators → Memory cards** or search for **Memory cards** in the command palette. You can use it before adding an emulator to Heronite.

1. Select a card from the PS1 or PS2 list, or choose **Open memory card** to pick an image elsewhere.
2. Check the card path and free space. Each row is one in-game save. Saves with the same disc serial appear together. Heronite shows the title when the game provides one, the save identifier, the size and the block or file count. When a disc serial matches a single title in the Collection on that console, Heronite shows the game name too.
3. Choose **Export .mcs…** or **Export .psu…** beside the save and pick a destination folder. The result shows the new file path. If the name is taken, Heronite adds a number and leaves the existing file alone.

In console mode, use **A** to select a card or save, **X** to choose the current folder in the export browser, **Y** to refresh and **B** to go back.

![A PS1 memory card with five saves, individual export buttons and seven free blocks](../assets/screenshots/memory-cards.webp)

Heronite opens the source for reading only. Let the emulator finish saving before you open a card. Heronite reads the card twice and retries once if the contents, size or modification time change. A game can pause between writes, so use **Refresh** after it finishes. Exports use the snapshot you opened. On the card list, **Refresh** searches for cards again.

Save states capture a running emulator session and stay in the separate launch flow.

## Supported images

| Console | Card file | Individual export |
| --- | --- | --- |
| PlayStation | 128 KiB raw cards such as DuckStation `.mcd` and `.mcr`, or images with GME, VGS/MEM or PSX headers | `.mcs` with the first directory frame and every 8 KiB block in save order |
| PlayStation 2 | PCSX2 `.ps2` file cards of 8, 16, 32 or 64 MiB with 512-byte pages, with or without the 16-byte spare area | `.psu` with the save directory, file metadata and all its live files |

The file contents determine the format. Automatic discovery also checks `.mc`, `.srm`, `.psm`, `.ps`, `.ddf`, `.ps1` and `.bin`. Use **Open memory card** for a different extension. The PS2 space figure excludes filesystem metadata and reserved replacement blocks.

Heronite checks the usual data folders on Linux and Windows, Flatpak data and config folders, and registered portable installations. It looks in `memcards` and follows the memory card folder and slot paths in DuckStation’s `settings.ini` and PCSX2’s `inis/PCSX2.ini`. The Heronite Flatpak has read-only access to the default DuckStation and PCSX2 Flatpak data folders. Use the file picker for locations outside the sandbox and export to a writable folder.

## Limits

- PCSX2 folder cards and compressed images are unsupported. PSU represents one flat save directory. Saves with subfolders cannot be exported.
- A formatted empty card has no saves. Unformatted or truncated images and unreadable filesystem headers show an error.
- On partially damaged cards, Heronite hides unreliable free space figures and disables export of affected saves, including both saves when they share a block or cluster. You can still export intact saves.
- Heronite does not repair cards, recover deleted saves or verify the game’s own data checksums. PS2 spare bytes are skipped without error correction.
- A missing title or an ambiguous disc match does not prevent export. The save identifier remains available. The export includes the original save data regardless of how its name is displayed.
