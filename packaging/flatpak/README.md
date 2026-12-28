# Flatpak

`app.heronite.Heronite.yml` builds Heronite as a Flatpak on the GNOME runtime
(it has WebKitGTK 4.1 for the stores' login window), with the 32-bit
libraries Wine and Proton need (`org.freedesktop.Platform.Compat.i386` and
`GL32`), `vulkaninfo`, `7z` and `cabextract`. The build is offline:
`cargo-sources.json` lists every crate of `Cargo.lock` and is made by
[`scripts/flatpak.sh`](../../scripts/flatpak.sh), not kept in git.

## Build

```bash
scripts/flatpak.sh            # dist/Heronite-x86_64.flatpak
scripts/flatpak.sh --install  # and install it for this user
flatpak run app.heronite.Heronite
```

A bundle brings its runtime from Flathub but not the extensions the app
asks for, so Wine and Proton games also need the 32-bit libraries (Flathub
installs them by itself once the app comes from there):

```bash
flatpak install --user flathub org.freedesktop.Platform.Compat.i386//26.08 org.freedesktop.Platform.GL32.default//26.08
```

The build needs `flatpak`, `python3` and `flatpak-builder` (or the
`org.flatpak.Builder` Flatpak); the GNOME SDK, Rust and LLVM extensions come
from Flathub. On Ubuntu, [`scripts/ci-flatpak-deps.sh`](../../scripts/ci-flatpak-deps.sh)
installs what CI uses. Every release run and every pull request that
touches the Flatpak build the bundle and keep it as a workflow artifact. It
is not attached to the releases: a bundle gets no updates (neither from
Flatpak nor from the app), so Heronite's Flatpak waits for Flathub.

## What changes in the Flatpak

The app finds out it runs in a sandbox (`heronite_platform::flatpak`):

- Its data, settings and caches are in `~/.var/app/app.heronite.Heronite/`, apart
  from the AppImage's and the packages' `~/.local/share/heronite/`.
- Flatpak installs the updates: the in-app updater says so instead of
  installing them.
- The game sandbox (bubblewrap) cannot run inside Flatpak's sandbox: its
  settings are hidden and games run without it.
- Mods need to lay a game's mods over its folder with
  `fuse-overlayfs`, and a Flatpak cannot mount: "Mods" is not in a game's
  menu, Settings has no Mods section, the mod sites' links are not opened
  and games start without mods.
- Steam (starting and closing it) and Flatpak emulators start on the host
  through `flatpak-spawn --host`; Steam games open through `steam://` links.
- “Close Heronite when a game starts” is unavailable because games running
  inside Heronite's sandbox would close with it.
- Notifications go through the Notification portal, not through
  `org.freedesktop.Notifications`.
- Game shortcuts, Steam shortcuts and the autostart entry start the app
  through the launcher Flatpak exports (`exports/bin/app.heronite.Heronite`), and
  go in the host's `~/.local/share/applications` and `~/.config/autostart`.
- The overlay's media row talks to the players' MPRIS names
  (`--talk-name=org.mpris.MediaPlayer2.*`). A cover a browser writes to the
  host's `/tmp` is not in the sandbox, so its player shows an icon instead;
  covers in the home folder or on the web show.
- MangoHud and gamescope are Flathub's Vulkan layers:
  `flatpak install flathub org.freedesktop.Platform.VulkanLayer.MangoHud//26.08 org.freedesktop.Platform.VulkanLayer.gamescope//26.08`.
- "Keep the computer awake" has no effect: it runs `systemd-inhibit`, which
  the runtime does not have (and the manifest does not give the app the
  system bus name it talks to).
- "Count play time only while the game is in focus" is not offered: the
  sandbox numbers its processes apart from the desktop's, so the window that
  has the focus cannot be matched to a game. Every game counts the whole
  time it runs.
- The home permission excludes `~/.var/app`. Heronite has read-only access to
  the DuckStation and PCSX2 data folders there for memory card discovery.
  Choose an accessible folder for exports. RetroAchievements sign-in skips
  read-only folders. Other emulators' Flatpak data remains out of reach.

- ReShade (game settings → Performance) writes into the game's folder: the
  DLL, `d3dcompiler_47.dll`, `reshade-shaders/`, `ReShade.ini` and the preset
  copy. A game in a folder outside the home, `/mnt`, `/media` and
  `/run/media` is out of the app's reach until
  `flatpak override --user --filesystem=<folder> app.heronite.Heronite`.

Programs installed on the host itself (a native emulator, Ludusavi, the
system's Wine, gpu-screen-recorder) are not seen from inside the sandbox: use
their Flatpak or AppImage, or the AppImage of Heronite.

## Flathub

To publish on Flathub, a copy of the manifest goes to the
`flathub/app.heronite.Heronite` repository with these changes:

- the `heronite` module's `dir` source becomes the release's `git` source
  (`url`, `tag` and `commit`);
- `cargo-sources.json`, made by `scripts/flatpak.sh` from that tag's
  `Cargo.lock`, is committed next to it;
- the app id is verified through heronite.app: Flathub gives a token that
  goes in `https://heronite.app/.well-known/org.flathub.VerifiedApps.txt`.

The screenshots of the AppStream data are in `packaging/linux/screenshots/`
and linked by the raw URL of the commit that added them, not of a branch
(Flathub's guidelines ask for a tag or a commit): they stay where they are
even when the images change later. Flathub copies them to its own server
when it builds. To change one, add the new file under a new name and point
the metainfo to the commit that adds it.

To check the files the way Flathub's linter does, after `scripts/flatpak.sh`:

```bash
flatpak run --command=flatpak-builder-lint org.flatpak.Builder appstream packaging/linux/app.heronite.Heronite.metainfo.xml
flatpak run --command=flatpak-builder-lint org.flatpak.Builder repo target/flatpak/repo
```

