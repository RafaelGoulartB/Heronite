# Epic and GOG cloud saves

Open **Game settings → Cloud saves** for an installed game. Check the folder for Epic, or the locations supplied by GOG. On Linux, check the Wine or Proton prefix too. Choose **Sync** to compare the PC and cloud copies. The quick sync menu runs the same comparison. **Sync automatically** checks before play and again when the game exits. Leave it off to use manual sync only.

Heronite remembers when it detected an Epic folder for you. If the Windows profile, Wine prefix or install location changes, run detection again or pick the new folder by hand. Review paths inherited from older versions, since they have no record of how they were selected. GOG locations follow the current profile. If a location changes while you are deciding, start a new comparison.

## When Heronite asks

Heronite compares file names and content with the last copy it verified on both sides. Timestamps help identify saves in the comparison. A change to the computer clock or to a file's date alone never decides which copy to keep.

| What Heronite finds | What happens |
| --- | --- |
| The same files and content on both sides | No transfer. If neither side has any progress yet, manual sync says so. |
| Only the PC changed | Manual sync or the check on exit uploads the PC copy. The check before play leaves it alone. |
| Only the cloud changed | Manual sync or the check before play downloads the cloud copy. The check on exit leaves it alone. |
| First sync with one side empty | The populated copy can fill the empty side in the appropriate direction. |
| Different progress on both sides, no verified common copy, a pending decision, or a replacement that would remove files or empty a previously populated file | Heronite asks first. It never copies an empty or missing save location over a populated one. |
| **Force Download** or **Force Upload** with different saves | Heronite offers only the requested direction, with a separate confirmation. An unavailable source cannot reverse the transfer. |

Windows games can use different capitalization on different devices. Heronite keeps the existing spelling on Windows and under Wine or Proton. For example, a download into `slot` uses the game's existing `Slot` folder. Ambiguous names stop the transfer. A game may use a zero-byte file as a progress marker. Heronite preserves those files and asks before replacing a populated file with an empty one.

Some GOG games use more than one folder. If **each** side contains a folder missing from the other, choose **Upload missing folders** or **Download missing folders**. Only whole locations without saves at the destination are copied. Existing slots are left alone. Run **Sync** again to review the remaining differences. The partial transfer cannot advance the last verified sync. If you copy missing folders before play, the launch stops. Run **Sync** again to finish, or launch again and choose **Play without syncing**.

The comparison tells you which side changed since the last verified sync, or that there is no common copy yet. Compare the file counts, sizes, available dates and a sample differing file. The short code identifies file content so you can distinguish two saves even when the name, size and date match. Epic provides a date for a save set. GOG can provide individual file times. Heronite omits unavailable dates.

![Desktop comparison of PC and cloud progress, with Cancel launch focused](../assets/screenshots/cloud-saves.webp)

- **Use PC saves** replaces the active cloud copy, including files that exist only in the cloud.
- **Use cloud saves** replaces the selected files on this PC, including files that exist only on the PC.
- **Later** leaves both copies alone. Before play, use **Cancel launch** to stop or **Play without syncing** to use the PC copy for this session. This choice also skips the upload on exit.

Select a copy, read what will change, then confirm. The initial selection is safe on both screens. Use the arrow keys and Enter, or the D-pad and A. B goes back. Closing the comparison leaves it pending. When set to reopen after playing, Heronite can reopen to ask about a conflict on exit. A launch without a visible window defers a required choice and stops before starting the game. Open the game settings to resolve it.

## Recover a protected copy

1. Close the game and open **Game settings → Cloud saves → Restore protected saves**. Use the same store account, game, prefix and save folders.
2. Select the PC or cloud copy you want and confirm **Restore**. This works offline with the account and game information still on disk. It only changes the PC. A location absent from the backup is left alone.
3. To undo a restore, open the same list and choose **Before the last restore**. If you cancel or interrupt an undo, you can try again. To send recovered progress to the store, run **Sync** and review any differences.

![Console mode showing the current PC saves and both protected copies, with Later focused](../assets/screenshots/console-save-restore.webp)

If an interrupted transfer added saves in a previously empty location, **PC before the interruption** can restore the original set in one step. The confirmation explains that files added by that transfer will be removed. This option requires a populated original and is only available when every file still matches one of the two protected versions. It never removes excluded files.

These copies are built in. They live in `cloud-save-protection` inside the Heronite data folder on this device and are excluded from Collection backups. Heronite keeps the last verified copy, the originals around a replacement or unresolved decision, the last explicit choice and a copy for undoing a restore. Identical files share storage. This is a bounded recovery mechanism. For longer retention or a separate drive, set up a regular backup such as Ludusavi.

## Network failures and interruptions

An offline launch skips the network and checks for interrupted local replacements. A partial local copy must be recovered before playing, even offline. This applies to other accounts or stores using the same folder. To recover, use the original account and save folders. Losing access to the store before a comparison produces a warning and cannot authorize an upload when the game closes. A game started without a verified preflight cannot upload automatically after Heronite restarts. Changing accounts, locations or the configured prefix invalidates the session.

Before replacing saves, Heronite reads back its private copies and records the operation on disk. It checks the account, settings, local content and remote revision again after a choice. A changed copy requires a new comparison. Concurrent Heronite operations on the same game or overlapping save directories cannot write together.

If a GOG session expires while you are choosing a copy, Heronite can renew it for the same account and read the cloud listing once more. It never automatically retries an upload or deletion with renewed credentials.

Heronite stages local replacements in the root of each save location. A leftover temporary file cannot block recovery when a game changes a slot from a file into a folder. Recovery removes only empty folders along the recorded paths needed to put the original file back. If an unrelated file is in the way, move it to a safe place before trying again. Heronite attempts to roll back failed replacements and refuses to sync a partly installed set. Use **Restore protected saves** if a download or restore was interrupted. If the main index is damaged, a second checksummed index allows a manual comparison or an offline restore. It cannot authorize an automatic transfer. An interrupted upload can leave a partial cloud copy. The next comparison warns about it. The original files remain available for recovery. Only verified agreement advances the last sync. A warning, process exit code, timestamp or successful upload response alone is insufficient.

## Store support and limits

- **Epic** uses the game's include and exclude filters and the unencrypted binary BuildPatch save format used by [Legendary 0.21.1](https://github.com/legendary-gl/legendary/blob/0.21.1/legendary/utils/savegame_helper.py). Heronite stages and checks the latest unambiguous manifest and its chunks. Uploads use new chunks, read them back, then publish a new manifest. Heronite does not purge older Epic objects, so an account at its quota may need attention in the store. Legendary still handles sign-in. Heronite can request a session refresh with `get-token --bearer` without refreshing the library. Heronite resolves the save folder from the game metadata and the Windows known folders or active Wine registry. Detection never calls `sync-saves` or rewrites the installed game. If the template is unknown, select the folder manually. When switching accounts or prefixes, detect the folder again. Heronite rejects a configured path with a different Epic account ID where the game expects the current ID.
- **GOG** supports Windows builds on Windows and in a Wine or Proton prefix on Linux. Heronite resolves all locations together and uses gogdl for the game's scoped credentials. It keeps the last usable location templates from GOG to identify the active prefix and restore its saves offline. Both stores use the Windows user recorded in the active prefix. If it has no registry yet, start the game once to set it up. Heronite requests gzip and verifies the stored bytes against the object hash before decompressing them. It checks the cloud object list, tags and decoded content, respects GOG's do-not-sync markers, and verifies uploads before removing superseded slots. [gogdl 1.3.0](https://github.com/Heroic-Games-Launcher/heroic-gogdl/blob/v1.3.0/gogdl/saves.py) can print a timestamp after an unresolved conflict and transfer in the opposite direction when one side is empty. Heronite does not use its save-sync command or legacy timestamps as a baseline.
- Windows junctions and symlinks inside a save location are rejected. Files in a redirected Documents folder such as OneDrive must be readable and available for backup. Keep files on this device for offline recovery, and avoid running another sync service at the same time. Staging and the destination must be on the same filesystem.
- Unsupported formats, ambiguous locations, links inside save folders, unsafe names, incomplete listings and unverified copies stop the transfer. Keep sufficient free space for the originals and temporary files. Individual files are limited to 4 GiB. A GOG container listing of 10,000 objects or more may be paginated and is rejected.
- Heronite sends `If-None-Match: *` when creating objects and uses `If-Match` when replacing or deleting GOG objects. A rejected request stops the transfer. Heronite never retries it unconditionally. The tests use simulated services. Acceptance and enforcement by live endpoints, including Epic’s signed upload links, are unverified.
- Neither store exposes a transaction spanning the PC and the whole cloud save set. Another client can still race a request, and a cancelled network request may already have reached the server. Avoid playing or syncing from another device during a transfer. Store clients that run their own sync, including external Galaxy launches, operate independently.

## Testing without a store account

Run `cargo test -p heronite-launch --lib cloud::`, `cargo test -p heronite-epic --lib saves::`, and `cargo test -p heronite-gog --lib saves::`. The tests use temporary folders, synthetic Legendary objects, fake tool output and a loopback GOG server. They cover deferred decisions, stale answers, interrupted writes, recovery, conditional requests and responses that report success without storing the data.

For a visual check with a disposable `HERONITE_DATA_DIR`, a debug build accepts `HERONITE_DEBUG_DIALOG=cloud-saves` or `HERONITE_DEBUG_DIALOG=cloud-restore`. Add `HERONITE_DEBUG_CONSOLE=1` for Console mode. These examples only show the decision screens.
