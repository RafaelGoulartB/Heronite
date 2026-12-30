# Architecture

Heronite is a native Rust game launcher rendered on the GPU with GPUI. It runs on Linux and Windows, keeps its own data, state, and cache directories, never writes to Heroic's files, and reads Heroic's files only when the user enables the Heroic import (while keeping electron-store-compatible JSON layouts where useful).

See [CODE-STYLE.md](CODE-STYLE.md) for Rust style rules and [UI-CONVENTIONS.md](UI-CONVENTIONS.md) for the UI design system.

## Data, state, and cache layout

| Kind | Linux | Windows | Purpose |
|---|---|---|---|
| **Data** (`DataPaths`) | `~/.local/share/heronite/` | `%APPDATA%\heronite\data\` | Library, game configs, playtime, sessions, journal, achievements, backups, installed add-ons. Overridden by `HERONITE_DATA_DIR`. |
| **UI state** (`AppPaths`) | `~/.config/heronite/` | `%APPDATA%\heronite\config\` | `appearance.json`, `ui-state.json`, `console.json`, `overlay.json`, `replay.json`, `quick-launch.json`, `onboarding.json`, `hooks.json` and the `hooks/` scripts. |
| **Cache** (`AppPaths`) | `~/.cache/heronite/` | `%LOCALAPPDATA%\heronite\cache\` | Thumbnails, image cache, store media cache. |

When `HERONITE_DATA_DIR` points outside the default folder, `AppPaths::for_data` places UI state and cache in a sibling `<folder>.heronite/{config,cache}` directory so test copies never leak into your real config. Portable Windows builds keep `data/`, `config/`, and `cache/` beside `portable.txt`.

## Workspace crates

**Hard boundary:** library crates in `crates/` **never depend on GPUI**. Their APIs are synchronous/blocking; `app` runs them via `cx.background_spawn` or worker threads. Each crate's `Cargo.toml` `description` and `//!` module docs are the authoritative reference for its internals.

### Core and platform

| Crate | Role |
|---|---|
| `heronite-platform` | OS abstraction (Linux vs Windows): processes, paths, features (`Feature::*`), Flatpak detection, portals/keyring, Windows Win32/WinRT helpers, static SDL3 controller input. |
| `heronite-data` | Base domain layer: `DataPaths`/`AppPaths`, atomic `json_store` (preserves unknown keys, tab-indented), `temps`, process guards, library/collection/sideload/settings/playtime/sessions/stats/journal/smart groups/appearance models, the user's own fields (`custom_fields`) and the formatting of the descriptions they write (`rich_text`). |
| `heronite-i18n` | Interface localization (`tr!`, `trn!`, `trc!`, `n_!`). English is the source key; embedded JSON locales in `crates/i18n/locales/` (`pt-BR`, `es`, `de`, `fr`, `zh-CN`, `ru`, `tr`, `pl`). Polish plural forms are in `crates/i18n/plurals/pl.json`. `tests/coverage.rs` enforces full key and placeholder parity. |
| `heronite-images` | Decode/resize/blur pipeline, thumbnail cache, and public-only image fetching for extensions. |
| `heronite-launch` | Pure `LaunchPlan` builder, process-group `Launcher`, [Epic and GOG save comparison, protection and recovery](CLOUD-SAVES.md), session/playtime/focus-only tracking, launch diagnostics, frame generation (`mako`, `lsfg`), ReShade, bubblewrap sandbox, Comet (GOG Galaxy shim), and the user's MangoHud config file and installing MangoHud (`mangohud`). |
| `heronite-wine` | Wine/Proton build manager, detection, and automatic default/update selection (Linux). |
| `heronite-display` | Read-only monitor probing (modes, HDR, VRR) for per-game display settings. |

### Stores, clients, and launchers

| Crate | Role |
|---|---|
| `heronite-epic` | Epic Games Store via `legendary` (login, library, download queue and install/update), plus local save folder detection and a native BuildPatch cloud save adapter. |
| `heronite-gog` | GOG via `gogdl` and GOG web APIs (login, library, install/update and scoped authentication), plus a native cloud storage adapter. |
| `heronite-amazon` | Amazon Games via `nile` (login, library, install/update, move). |
| `heronite-itch` | itch.io via `butler` daemon over JSON-RPC 2.0 (browser OAuth or API-key login, library, install/update). |
| `heronite-steam` | Steam library and DLC reading and per-game Steam settings (launch options, Proton) without signing in to Steam. |
| `heronite-xbox` | Microsoft Store and PC Game Pass games on Windows (`Feature::XboxStore`). |
| `heronite-clients` | Third-party store clients (Battle.net, EA app, Ubisoft Connect, Rockstar Games Launcher): native on Windows, managed Wine prefixes on Linux. |
| `heronite-emulation` | Emulator detection/management, ROM scanning, disc IDs, save states, read-only PlayStation memory cards and individual save exports, and Ludusavi save backups. |
| `heronite-recomp` | Fan recompilations and ports of console games (recomps): the RecompLauncher and Quiver catalogues merged by project, choosing the build for the PC, installing and updating it (over `heronite-emulation`'s downloads), the record of the installed ones, and importing those RecompLauncher and Quiver Launcher installed (`import/`). |
| `heronite-import` | Library sync with Heroic, Lutris, Bottles and Faugus on Linux and Heroic, GOG Galaxy and Playnite on Windows. One-time imports from Playnite 10 ZIP backups on both systems. |
| `heronite-installer` | Installs local games from YAML/JSON install scripts. |

### Library, media, and system features

| Crate | Role |
|---|---|
| `heronite-metadata` | Built-in metadata/art source registry (IGDB, Steam, Lutris, LaunchBox, SteamGridDB, HLTB, ProtonDB, web images), field-level merge, match review, and store trailers/screenshots. |
| `heronite-achievements` | Unified achievement store across Steam, GOG/Comet, Epic, RetroAchievements (vendored `rcheevos`), and emulator trophies (RPCS3, shadPS4, Xenia). |
| `heronite-media` | Screenshot discovery/capture, thumbnails, lossless PNG → WebP compression, replay posters, ffmpeg video streaming for trailers and intro videos (sound through PulseAudio on Linux, WASAPI on Windows), and animated covers (converted once, hardware decoding with software fallback, bounded replay of short loops). |
| `heronite-overlay` | GPUI-free in-game overlay backend: controller input (`evdev` on Linux, XInput on Windows), system audio, media controls (MPRIS / SMTC), controller battery, replay buffer (`gpu-screen-recorder`). |
| `heronite-mods` | Per-game mod manager: Nexus Mods, Thunderstore, FOMOD installers, load order, and `fuse-overlayfs` mounts. |
| `heronite-storage` | Disk usage inventory across games, prefixes, Proton builds, Steam leftovers, and caches, plus cleanup. |
| `heronite-backup` | Incremental local snapshots of data/state folders with retention and restore. |
| `heronite-sync` | Multi-PC library, backup, save, and screenshot sync via a shared folder or `rclone` cloud account. |
| `heronite-shortcuts` | `.desktop` entries, Windows `.lnk`/icon extraction, and Steam `shortcuts.vdf` management. |
| `heronite-testing` | Only for tests: helpers they share, and the pinned dependency features ([Tests](#tests)). |
| `heronite-software` | Finds the programs installed on the computer (Start menu and Microsoft Store apps on Windows, `.desktop` entries on Linux, the host's from inside the Flatpak) for the Software page, and draws their icons and covers. The tools the user added are `heronite_data::software`; `heronite_launch::software` opens them. |
| `heronite-sunshine` | Syncs Heronite games into Sunshine's application list for Moonlight streaming. |
| `heronite-update` | Release checks, minisign-verified `SHA256SUMS` downloads, and AppImage/system-package/installer updates. |

### Add-ons and themes (extensibility layer)

New optional features, extra metadata sources, and visual overhauls usually fit better as **add-ons** than core changes, keeping Heronite fast and maintainable. See [CONTRIBUTING.md](../CONTRIBUTING.md#build-an-add-on-first) for what belongs in core vs. add-ons, and `docs/extension/` for authoring guides.

| Crate | Role |
|---|---|
| `heronite-package` | Shared packaging primitives for all add-ons: ID validation, safe zip extraction, atomic installs, catalogue index handling, URL/host rules, revocation, and the interface parts a theme or extension may hide plus the page route names header tabs open (`ui_parts`). |
| `heronite-ext-runtime` | Sandboxed QuickJS (`rquickjs`) engine: one-shot and persistent event-loop modes, in-memory module loader, HTML/XML parsers, and stdio RPC protocol. No GPUI, network, or filesystem access. |
| `heronite-ext` | General extensions (`extension.toml`): manifest/settings schema, capability permissions & grants, out-of-process supervisor (`bwrap`/JobObject + watchdog), confined file handles, KV SQLite, HUI AST, published data (`ExtDataStore`), and `LibraryHost`. Store extensions' ROM downloads and server covers (`store_download`: Heronite downloads through the extension's brokers, the secret only to the plan URL's origin, into a `.part` file inside a read-write grant), imported achievements, play history, pictures and library structure, the download queue for extensions (`downloads`), and one extension reading or running what another exposes (`data.read`, `ext.run`). |
| `heronite-metadata-ext` | Community metadata sources (`source.toml` + `source.js`) executed in the QuickJS sandbox and plugged directly into `heronite-metadata`'s registry. |
| `heronite-themes` | Desktop themes (`theme.toml`, XML layouts, WCAG contrast guard, crash guard) and console theme packages. |

### Binaries and vendored crates

| Target | Role |
|---|---|
| `app` (`heronite-rs`) | Main GPUI desktop/console application. |
| `heronite-ext-host` | Isolated stdio QuickJS worker process (one per active general extension; no GPUI, net, or fs). |
| `heronite-epic-login` | Small `wry` webview helper (WebKitGTK on Linux, WebView2 on Windows) for store/extension logins, keeping a web engine out of the main binary. |
| `vendor/gpui-pre-linux` | Patched GPUI Linux backend (releases GPU device when the last window closes; see its `PATCHES.md`). |
| `vendor/gpui-pre-windows` | Patched GPUI Windows backend (clean window teardown without handle leaks; see its `PATCHES.md`). |
| `vendor/gpui-zoom` | Interface zoom scaling layer (`Settings → Appearance → Zoom`) shared by both platforms. |

## App structure (`app/src`)

| Module | Role |
|---|---|
| `main.rs` | CLI parsing, logging, single-instance handoff, OS signals, GPUI event loop. |
| `env.rs` | Central `HERONITE_*` environment switch reader (`flag`, `value`, `parse`). |
| `runtime.rs` | Bridge between `heronite-launch` events and UI state. |
| `assets.rs`, `icons.rs`, `images.rs`, `language.rs` | Embedded assets, SVG icon registry, GPU texture cache (`ImageStore`), live language switching. |
| `system/` | Window/quit/launch lifecycle (`hub/`), CLI, single instance, tray icon/menu, notifications, shortcuts, UI scaling, desktop colours, extension start guard. |
| `services/` | Long-lived GPUI global entities shared across views: store/download queues (`downloads/`, `clients/`, `steam_library/`, `xbox_library`, `launcher_imports`), launch & media (`session`, `replay`, `compression`, `proton_setup`), library/system (`recomps/`, `achievements/`, `sync/`, `mods/`, `update/`, `upkeep`, `sunshine/`, `install_health`, `game_folders`, `hooks`), and add-ons (`extensions/`, `themes`). |
| `collection/` | Main library view (`CollectionView`): Focus, Grid and List views (virtual rows in `list_view`, table layout in `table`), View/filter menu, smart groups, multi-select dock, journal, context menu, command palette, welcome/onboarding, and desktop controller navigation. Extensions add header tabs (`nav_tabs`), keyboard shortcuts tried after Heronite's own (`ext_keys`), collections, filters and sort orders gathered once per change of their published data (`ext_views`), and palette searches behind a keyword (`palette/ext_search`). |
| `console/` | Controller-first TV/couch mode: themes, layouts, shelves, gamepad input, and summon-from-anywhere flow. |
| `overlay/` | In-game overlay panel, media/audio/notes/achievements/frame generation tabs, toast notices, and platform surfaces (Wayland layer-shell / Windows topmost window). |
| `quick_launch/` | Standalone command-palette launcher window (`--quick-launch` / global hotkey). |
| `diagnosis/` | Launch failure diagnosis gathering, fix application, and user-facing explanations. |
| `dialogs/` | Modal dialogs and right-hand drawers (`DialogEvent`), including game settings, metadata tools, covers, add-ons gallery/installer, mods, save backups, and onboarding. |
| `pages/` | Full-screen `☰` pages (`PageEvent`): Settings, Statistics, Downloads, Stores, Store Clients, Wine Manager, Emulators, Recomps, and extension-provided pages. |
| `ui/` | Shared glass UI primitives (`controls`, `fields`, `dialog`, `dropdown`, `glass`, `scrollbar`, `colour_picker`, `window_area`, `hui/`), plus `hidden_parts` (what a theme's `[interface] hide` and the running extensions' `[[contributes.hide]]` take away, less what the user showed again: a 64-bit set read with one atomic load) and `replaced_pages` (an extension's page standing in for one of Heronite's). |
| `theme/` | Colour, font, layout, and glass tokens; dark/light/custom/system schemes and runtime appearance state. |

## Key patterns and invariants

- **One window, one root view.** `CollectionView` owns active dialogs, pages, menus, and the palette. Large views are split into directories (`mod.rs` for struct + `Render`; sibling modules for `impl` blocks).
- **Services are GPUI globals.** Created on first use; views `observe` or `subscribe` to them. Background work survives closing the main window to the tray.
- **No I/O in `render`.** Blocking work runs off the UI thread and updates entities via `this.update(..)`. Long-lived channels are drained by pump tasks (`collection/pumps.rs`).
- **Atomic and batched writes.** JSON files are written atomically via `heronite_data::json_store` while preserving unknown keys. Bulk changes write once per file (never once per game) and keep previous snapshots for undo.
- **Safe shutdown.** `system/hub/quit.rs` is the single quit path (window, tray, signals): checkpoints playtime, pauses downloads, releases tray/socket, and leaves running game process groups alive.
- **Signed updates.** `heronite-update` verifies the minisign signature on `SHA256SUMS.minisig` before checking file hashes, swapping AppImages atomically or delegating to the system package manager / Windows installer.
- **Crash recovery for add-ons.** `system/start_guard.rs` disables general extensions automatically on the next launch if Heronite does not stay up after starting; desktop themes have their own crash guard in `services/themes.rs`. Starting with `--safe-mode` skips general extensions and the desktop theme for that run (metadata sources and console themes still run).
- **Extensions change the interface without costing it.** Hidden parts, header tabs, shortcuts, palette searches, replaced pages and an extension's collections, filters and sorts are recomputed when the extensions, their published data, the theme or the user's switches change, never per frame or per game; with no extension installed nothing of them runs. They all go away when the extension is turned off, stops after errors, or in safe mode, while the user's own picks of them stay saved for the next run.
- **Debug hooks.** `HERONITE_DEBUG_*` variables open specific screens or states on startup for reproducible screenshots via `scripts/shot.sh`.

## Tests

- Unit tests live alongside the code; integration tests live in `crates/*/tests/` (some optional fixture tests use `HERONITE_FIXTURE`).
- A library's integration tests are modules of its own test program (`#[path]` at the end of `src/lib.rs`), so run them by name: `cargo test -p heronite-launch integration::`. A file of its own in `tests/` compiles the library a second time and links again; keep that for `manual-tests` and for tests that need a built program (`heronite-ext-host`).
- `heronite-testing` holds the helpers tests share (fake command-line tools, a fake Steam, `alone` for a test that needs its own process). It also pins dependency features to the app's, so testing one crate reuses what the app or another crate built. Add it to the `[dev-dependencies]` of a new crate, and run `python3 scripts/test-features.py` after changing dependencies.
- See [CONTRIBUTING.md](../CONTRIBUTING.md#build-and-test) for the required workspace checks and [UI-CONVENTIONS.md](UI-CONVENTIONS.md#verifying-visually) for visual verification.
