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

Mod and package badges count distinct installed mods. Package counts cover
only the files that package supplies in the current mod. Two downloads
from the same competing mod count once. Sibling packages can override
files within the mod without increasing that count.

**Overwrite** is always last. Game-created files and changed copies persist
there between launches. Click a conflict badge to list the other layers under
**Overrides** and **Overridden by**. Expand a layer to see the files it shares
with the current mod. Click outside the mod to close its details.

**Overwrite** counts paths where a saved file or deletion takes priority
over a mod. The saved copy can have identical contents. Expand **Overwrite**
to see the paths. In Load Order, **Select conflicts** highlights the affected
layer and the locked **Overwrite** entry at the end of the list. Its folder
icon opens the game's writable folder. Overwrite is always enabled and
cannot be dragged, disabled or deleted. It never participates in bulk actions.

Choose **Show in Load Order…** to select that layer and the current mod's
layers that share its files. Within Load Order, **Select conflicts** selects
only the current layer and the layer on the clicked row, even when other
layers share the same files. The file list stays open. Drag the
selection by a handle, Ctrl-click to adjust it, click another row to replace
it, or click empty space to clear it.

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
- The platform selects the deployment backend at build time. Linux uses
  fuse-overlayfs with a writable upper directory. Windows uses a journal
  to track files placed in the game directory and restore originals after
  play. If FUSE is unavailable on Linux, modded launch stops with an error.
  Keep game-specific placement rules out of both backends.

A new provider should define its detection and build recipe, stable component
keys and any configuration UI it needs. Test replacement, inactive slots,
conflict reporting and deployment against the same root-relative trees.
