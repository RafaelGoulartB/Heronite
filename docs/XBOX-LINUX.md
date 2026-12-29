# Xbox PC on Linux

On x86-64 Linux, open **Stores and apps → Xbox**. Microsoft does not officially support this integration. You need a valid licence or active Game Pass subscription for the game. Some games and package formats are still unsupported by [Xodus](https://github.com/xodus-gaming/xodus).

## Set up once

1. Select **Build Xodus** to compile the Xodus client and service locally with Heronite’s keyring fix. You need Git, Rust 1.98 or newer, Cargo, a C toolchain, pkg-config, protoc and the development files for WebKitGTK 4.1, GTK 3 and D-Bus. Use a desktop with a Secret Service keyring. The build runs as your user. On Flatpak, install the dependencies on the host.
2. For games, select **Build Xodus Wine** or add an existing [Xodus Wine](https://github.com/xodus-gaming/wine) or [Xodus Proton](https://github.com/xodus-gaming/Proton) under **Settings → Wine and Proton → Other Wine and Proton builds**. The optional Wine build needs Make, Autoconf, Perl, Python, Flex, Bison, Clang, LLD and the [Wine development dependencies](https://gitlab.winehq.org/wine/wine/-/wikis/Building-Wine). Allow several gigabytes of space and time for a full build.
3. Select **Sign in with Microsoft**. Xodus opens the login window. You can sign in while Wine builds. [Read about the session, keyring and device registration](../PRIVACY.md#sign-ins-keys-and-passwords).

You can browse the catalogue and add games before signing in. Paste a Microsoft Store or Xbox product link or enter the 12-character product ID. Heronite looks up that ID in the public catalogue. Xodus does not export a list of purchases. **Refresh installed games** checks the local installation records.

Select a game in your Collection and choose **Install**. Use **Play** after it finishes. A paused or interrupted first download starts over in the same folder. Xodus can reuse an existing installation for updates. Progress is estimated from files on disk.

## Updating an older Xodus installation

If **Update Xodus** appears in **Stores and apps → Xbox**, select it before signing in. Heronite offers the update for its older build when you are signed out. An active session keeps using the existing client until you sign out. Manually supplied clients stay under your control. You do not need to rebuild Wine.

New and updated builds store Xbox session data as binary entries in the system keyring. This prevents GNOME Keyring from returning an empty token when it reloads a passwordless keyring containing escaped quotes. The build reuses the device registration and keeps its session separate from the original Xodus client. Binary storage does not add encryption. Use a password-protected keyring to protect credentials on disk.

## Wine Manager

Heronite recognises builds with `Xodus` in the build folder name. For example, select `Xodus-Wine/bin/wine` with its sibling `wineserver`, or `Proton-Xodus/proton` with Wine and wineserver in `files/bin` or `dist/bin`. Use builds from a source you trust. The folder name identifies a candidate and cannot prove its origin. Ordinary Wine and Proton builds lack the required Xbox support.

The game's Wine settings take precedence. If that build is unavailable, Heronite selects the first compatible build in descending natural name order. Each game starts with a separate prefix under `tools/xbox/prefixes/<product-ID>`. Removing the game keeps its prefix and saves.

Launches use the Wine Manager's prefix setup, graphics settings and wrappers. Flatpak runs the game on the host and skips wrappers installed in the sandbox. With Xodus Proton, Heronite runs the original Python launcher in non-Steam mode so Proton sets up DXVK and VKD3D. A small adapter keeps the files passed by Xodus open for Wine. This path does not require `umu-run`.

## Building from a checkout

The app and terminal use [the same script](../crates/xbox/src/pc/install-xodus.sh). The script fetches pinned commits from the Xodus organisation, uses the upstream Cargo lockfile and installs only after a successful build. The two commands below leave existing tool directories alone.

For video playback, install the GStreamer 1.0 and base plugins development files before building Wine. The script disables the optional FFmpeg backend because this Wine revision uses an older FFmpeg API.

```sh
crates/xbox/src/pc/install-xodus.sh
crates/xbox/src/pc/install-xodus.sh --wine
```

The second command is optional. The destination is `$XDG_DATA_HOME/heronite` (normally `~/.local/share/heronite`) or `HERONITE_DATA_DIR` when set. To supply your own upstream build, put the two executable files `xodus-cli` and `xodus-service` together under `tools/xodus`. Heronite does not search the system PATH for these programs. On a build failure, run the corresponding command in a terminal to see the compiler diagnostics.

To update the older Heronite build, run `crates/xbox/src/pc/install-xodus.sh --update` while signed out. This saves the previous build in `tools/xodus-original`. To switch back, sign out, close Heronite, move the patched `tools/xodus` aside and rename `tools/xodus-original` to `tools/xodus`.
