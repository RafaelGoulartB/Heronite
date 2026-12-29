# Mods, packages and layers

**Installed** shows logical mods alphabetically. A mod can combine a project's
downloads or expose a Fluffy menu spanning several archives. Configure opens
a centered dialog with that mod's options. You can open Load Order from
Configure and close it to return to the same options.
Changes to switches save immediately. Pausing the mod preserves its choices.
A package switch affects every menu using that archive.
Disabling a package locks its options in place and preserves their selections
and Fluffy menu order. Hover over a locked option to see which package to enable.

Search **Installed** by mod, package, archive, author or option name. Combine
search with **Enabled**, **Disabled** or **Conflicts**. The first two follow
the mod's switch. Conflicts includes saved Overwrite changes. Filtering
deselects hidden rows and leaves the game's load order unchanged.

In **Installed** and **Load Order**, Ctrl-click to select several rows or
Shift-click to select a range. Enable, Disable and Delete appear on the
right for multiple selections. Delete lists the packages for confirmation.
Removing a package removes all of its layers, including unselected layers and
options it supplies to other mods. Disable individual layers to keep their files.

A **package** owns the installed files, the archive reference, update identity
and installer settings. A **layer** is one game-root-relative file tree in
the load order. A flat ZIP contributes one layer. A Fluffy package can
contribute several, one per installable option. A menu-only heading has no
layer.

## Loadouts

Saving a loadout captures package switches, option choices, paused mods and
the complete layer order, including inactive slots. Applying it restores that
order and recalculates Fluffy PAK numbers on the next launch. Removed layers
are skipped. Layers installed later receive slots using the usual insertion
rules and stay disabled until selected. Older loadouts without a saved order
keep the current one. Save again under the same name to record the order.

## ZIP placement

Open **Configure** to change the **Install folder** for an installed ZIP.
Each supported package has its own destination. Enter a path relative to the
game folder or choose **Browse**, then click **Reinstall** to rebuild that
package. Choosing **Game folder** pins the destination to the game root.
Explicit destinations persist across updates.

Choose **Use default** and click **Reinstall** to follow the game's **Mods go
into** setting again. Changing that setting queues reinstalls for all ZIPs
that inherit it. Heronite extracts downloads into staging, so keep the
original archives available. A failed rebuild leaves the previous installed
files in place.

The automatic layout handles recognizable archive wrappers, game folders
and loader files. A destination such as `mods/tools` becomes parent directories
in the layer, so `example.bin` appears as `mods/tools/example.bin` under the game.
There is one overlay at the game root. An authored Fluffy layout supplies its
own paths.

## Fluffy PAK compatibility

**Bare PAKs are a Fluffy compatibility case.** A supported game's PAK rules
also apply to a standalone `.pak` or a ZIP without `modinfo.ini` containing
a PAK at the payload root or directly under `pak_mods/`. An inherited ZIP
folder leaves these files available to Fluffy. Explicit ZIP destinations
opt out, including an explicit game-root destination. PAKs inside unrelated
subdirectories, FOMOD placements and Thunderstore packages keep their paths.
Games without a PAK profile, including Monster Hunter World, skip allocation.

At launch Fluffy reads the effective REFramework settings, including active
layers and persistent game writes. When the game supports directory loading
and it is enabled, files use names such as `pak_mods/x0000-Cape.pak`. The
per-game **Force pak_mods** option overrides detection on compatible games.
Otherwise the game profile selects the root patch or sub-patch pattern,
for example `re_chunk_000.pak.patch_001.pak` or
`re_chunk_000.pak.sub_000.pak.patch_001.pak`.

Numbers follow active layer order, then case-insensitive source path within
each layer. Existing game files, fixed placements and persistent writes
reserve numbers. Reordering or disabling a layer recalculates the names
without changing the stored payload. PAK conflicts use shared asset IDs.
The details show the competing archives when asset paths are unavailable.

## Load Order

Load Order and Configure keep a fixed height and scroll as you expand rows.
The list runs from lowest to highest priority. Later files win. Expand a mod
to see its packages and individual layers. Redundant levels are skipped.
Each group represents a contiguous run. In `AAA BBB C B`, dragging the first
B group moves only those three slots. The final B stays independent.

Selecting a group highlights its visible descendants. Expanding a group
keeps the current selection. Mod and package switches work just as they do
in Installed and Configure. Switching a mod or package affects every run
of that mod or package, even when other mods separate its layers.

Each layer has a switch. Inactive layers have dimmed names. A locked
switch preserves its choice while its package or group is disabled.
Load Order has its own search. Matching branches expand as you type.
Clearing the search restores the previous expansion state. **Active only**
is the default. Choose **All** to see every layer, **Disabled** to find
inactive layers, or **Conflicts only** to see competing entries. Selecting
a conflict clears the Load Order search to reveal the pair. Groups are
formed before filtering.
A group handle moves its entire run, including hidden members. The count
shows visible and total layers when they differ. Dragging individual rows
preserves the relative order of unselected slots. Ctrl-click and Shift-click
select multiple rows.

In Load Order, press **Ctrl+Z** to undo a move or **Ctrl+Y** to redo
it. Heronite tracks the last 50 manual moves while the Mods panel is open.
Each step restores the complete order, including hidden layers. Moving
something after undo discards the remaining redo steps. Changing the visible
filters preserves history. Installing or removing layers, or applying a
loadout with a different order, starts a fresh history.

Surviving layer IDs retain their slots across updates. New options follow
the last surviving slot of their package. New packages follow the last run
of their logical mod. Unrelated downloads append. Disabled slots participate
in these decisions.

**Installed**, **Configure** and **Load Order** show both **Overrides** and
**Overridden by** when both apply. Each badge counts distinct installed
mods, even if several downloads supply the same files. Package counts cover
only the files the package supplies in the current mod. When all overrides
in one direction are internal, the badge counts layers in that direction.
Hover over **Overridden by** to see if every file has been overridden.

**Overwrite** is always last. Game-created files and changed copies persist
there between launches. Click a conflict badge to list the other layers under
**Overrides** and **Overridden by**. Expand a layer to see the files it shares
with the current mod. Click outside the mod to close its details.

**Overwrite** counts paths where a saved file or deletion takes priority
over a mod. The saved copy can have identical contents. Expand **Overwrite**
to see the paths. Its folder icon opens the game's writable folder.
Overwrite is always enabled and cannot be dragged, disabled or deleted.
It never participates in bulk actions.

In **Installed**, **Configure** or **Load Order**, choose **Show conflicts**
beside a specific entry. Load Order selects the current mod's affected
layers and the entry you chose. If the game changed the files, the other
side is the locked **Overwrite** row. Other writers of the same files stay
unselected. When you start in Load Order, the file list stays open so you
can compare another pair. Drag the selection by a handle, Ctrl-click to
adjust it, click another row to replace it, or click empty space to clear it.

## Linux deployment

Choose **Mods → Game → Deployment backend** while the game is stopped.
The choice belongs to the game (`deploymentBackend` in `mods.json`).
Switching backends keeps the same loadouts, priority order and Overwrite files.

- **kernel OverlayFS** uses a consolidated tree and a private Linux user
  and mount namespace. The game and its children see the modded folder.
  Other programs see the original game. This requires a kernel and policy
  that allow unprivileged user namespaces and OverlayFS, plus an upper
  filesystem supporting the required file types and extended attributes.
  Heronite tests the actual mount before launch. A failed check stops the
  launch and suggests a FUSE backend. No host utilities or elevated
  privileges are required.
- **consolidated + static_nlink** is the default for games without a saved
  preference. It uses fuse-overlayfs with one mod directory and reports
  a link count of one for directories to avoid counting subdirectories.
- **consolidated fuse-overlayfs** uses the same tree with ordinary directory
  link counts. Try it if a tool relies on those counts.
- **fuse-overlayfs** supplies one lower directory per enabled layer. This can
  reduce preparation for a few large mods. A layer that needs provider-specific
  filenames still gets its own temporary tree.

The FUSE choices share the existing FUSE checks and fuse-overlayfs download.
When consolidating, Heronite resolves provider mappings, merges directories
in load order and keeps the last entry at each exact path. It links winning
files into `.layers/000` and copies files when hard links are unavailable.
It removes this temporary tree after play and rebuilds it at launch to
reflect package replacements, priority changes and game updates. Never edit
the links directly because they share file contents with installed packages.

The game is the lowest read-only layer and Overwrite is the writable top
layer. On first use of kernel OverlayFS, Heronite converts alternate FUSE
deletion markers in Overwrite to markers understood by both drivers.

### Launching with kernel OverlayFS

For a direct launch Heronite wraps the final game command after preparing
the prefix. The helper preserves the user's UID, GID, arguments and working
directory, then replaces itself with the game process. The kernel releases
the private mount when the last process in its namespace exits.

For a Steam URI launch, use **Add to Steam launch options** in Mods.
Heronite asks before inserting its helper in front of `%command%`. The
existing Steam client stays outside the namespace. Starting from Steam
without an active Heronite kernel session passes the command through.
If you move or uninstall Heronite, remove the old helper from the game's
Steam launch options. Other store clients that start games independently
of Heronite need a FUSE backend.

To test the rootless mount and Overwrite lifecycle on Linux, run
`cargo test -p heronite-mods --features manual-tests --test kernel_overlay`.

## Provider boundary

- `install/providers.rs` inspects staged files and builds into a temporary
  package directory. A recognized but invalid package reports an error.
  The core owns cancellation cleanup, replacement, registration and order.
- `catalog.rs` builds the Installed view. `layers.rs` resolves switches,
  pauses and requirements. `order.rs` maintains the single ordered list.
  Legacy JSON keys and component storage paths remain readable.
- Provider-specific target names belong in a deployment planner. Fluffy
  resolves PAKs and store-specific loose-file conversions here. Conflict
  analysis and deployment consume the same game-relative mapping.
- `apply.rs` passes the resolved layer order and planner to deployment.
  Linux selects a `DeploymentBackend` per game. Windows uses a journal to track files placed in the game directory
  and restore originals after play. Keep provider rules out of deployment.

A new provider should define its detection and build recipe, stable component
keys and any configuration UI it needs. Test replacement, inactive slots,
conflict reporting and deployment against the same root-relative trees.
