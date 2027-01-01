# Contributing to Heronite

Thanks for helping! Bug reports, ideas, add-ons, and pull requests are all welcome.

- **Questions and ideas:** start a thread in [Discussions](https://github.com/RafaelGoulartB/Heronite/discussions).
- **Bugs and feature requests:** open an [issue](https://github.com/RafaelGoulartB/Heronite/issues/new/choose) using one of the templates.
- **Security problems:** report them privately, as described in [SECURITY.md](SECURITY.md).

## Build an add-on first

Heronite is designed to stay fast, focused, and lean. Before proposing a new feature for the core app, consider building a **community add-on** instead. Add-ons let you ship optional features right away, without waiting for a core release or bloating Heronite for everyone else. Extensions and metadata sources run sandboxed, themes are plain data checked before install, and users can install them directly from inside the app.

| Add-on type | What it can do | Guide |
|---|---|---|
| **Extension** | Commands, pages, game-page widgets, console shelves, custom stores, intro videos (sandboxed JS) | [docs/extension/extensions.md](docs/extension/extensions.md) |
| **Metadata source** | Additional game databases, artwork, or extra game info | [docs/extension/metadata.md](docs/extension/metadata.md) |
| **Desktop theme** | Colours, fonts, icons, and desktop layouts | [docs/extension/themes.md](docs/extension/themes.md) |
| **Console theme** | Layouts, tiles, and styling for console mode | [docs/extension/console-themes.md](docs/extension/console-themes.md) |

Start an extension in three commands:

```bash
heronite-rs ext new my-extension --id my-extension --name "My extension"
heronite-rs ext check my-extension
heronite-rs --ext-dev my-extension
```

- **Working examples:** [heronite-addons-official](https://github.com/RafaelGoulartB/heronite-addons-official)
- **Publishing your add-on:** host it in your own repository and open a pull request on [heronite-addons](https://github.com/RafaelGoulartB/heronite-addons) adding one small entry that pins your files by commit and SHA-256 (see its [`CONTRIBUTING.md`](https://github.com/RafaelGoulartB/heronite-addons/blob/main/CONTRIBUTING.md); each update is a new PR).

**What belongs in core?** Features that are widely useful to most players (not situational workflows or personal-use tweaks, which belong in community add-ons), along with bug fixes, performance work, platform integration, core launcher functionality, and new extension APIs when an add-on needs a capability that does not exist yet. If you are unsure whether something belongs in core or as an add-on, ask in [Discussions](https://github.com/RafaelGoulartB/Heronite/discussions) before writing code.

## Build and test

Heronite supports Linux and Windows. The same commands build and check both:

```bash
# fast optimised build for trying the app (includes the login window and extension host)
cargo build --profile quick -p heronite-epic-login -p heronite-ext-host
cargo run --profile quick -p heronite

# checks CI runs on Linux and Windows (all must pass)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

### Fast checks while editing

With Python 3.11+, run one check against changes since the merge base with `origin/main`. This includes staged, unstaged and untracked files. Pass `--base REF` for a different branch.

```bash
python3 scripts/check-changed.py fmt
python3 scripts/check-changed.py test
python3 scripts/check-changed.py clippy
```

`fmt` checks changed Rust files without following child modules. Changes to Cargo manifests or rustfmt configuration trigger a full formatting check. Tests and Clippy use [the pull request scope](scripts/ci-affected.py). Tests cover directly changed crates and translation coverage for Rust source edits. Clippy also checks dependent crates. Global or unmapped edits fall back to the workspace. Use the full commands above for workspace verification.

To repeat one crate's tests while editing it, use `cargo test -p heronite-launch` with an optional name filter. Stay on the default profile: `--profile quick` optimises every crate again and takes several times longer.

### Prerequisites

The three release binaries require Rust 1.95.0 or newer. CI checks the [workspace minimum](Cargo.toml) on Linux with `cargo check --locked -p heronite -p heronite-epic-login -p heronite-ext-host`.

- **Linux:** stable Rust, `clang` and `lld` (set in `.cargo/config.toml`), `pkg-config`, `cmake`, `libclang-dev`, and development headers for xkbcommon, xcb, Wayland, udev, fontconfig, freetype, GTK 3, WebKitGTK 4.1, and libsoup 3.
  - On Ubuntu/Debian, [`scripts/ci-deps.sh`](scripts/ci-deps.sh) installs everything CI uses.
  - On Nix/NixOS, run `nix develop` (from [`flake.nix`](flake.nix)).
- **Windows:** stable Rust (`x86_64-pc-windows-msvc` or `aarch64-pc-windows-msvc` on Windows 11 ARM64), Visual Studio Build Tools with "Desktop development with C++" (MSVC + Windows SDK for your architecture), and [CMake](https://cmake.org) on `PATH` (`heronite-platform` builds SDL statically for console mode controllers). Run tests from PowerShell or `cmd`, not Git Bash (Git Bash adds Unix tools to `PATH` and sets `HOME`, masking Windows-only failures).

### Reusing dependencies in a new Linux worktree

Before the first debug build, you can seed the new worktree from a **trusted, idle** checkout on the same copy-on-write filesystem. Use matching Cargo versions, flags and profiles for the best reuse.

```bash
python3 scripts/seed-cargo.py /path/to/other/Heronite/target
cargo check --locked -p heronite-ext-runtime
```

This needs Python 3.11+, GNU `cp` with reflink support and Cargo's per-package `target/debug/build/<package>/<hash>` layout (tested with Cargo 1.100). It clones registry dependencies, including executable build tools, so only use a cache you would run directly. Local crates rebuild, and each worktree keeps its own locks and outputs. Pass `--target-dir PATH` if using a custom target directory. If the source is busy, the layout is unsupported or the destination already has a debug build, just run Cargo normally.

### Trying changes safely

- Set `HERONITE_DATA_DIR` to a copy of a data folder: UI state and cache automatically go to a sibling `<folder>.heronite/` directory, so your real library and config are never touched.
- Run [`scripts/fresh-start.sh`](scripts/fresh-start.sh) to build and launch Heronite with a clean home in `/tmp` (pass `--steam` to expose your Steam libraries read-only, or pass a binary/AppImage path).
- Use `HERONITE_DEBUG_*` variables to open a specific page, dialog, or menu on startup (handy for screenshots).
- To try the Windows GOG Galaxy importer in a debug build on Linux or Windows, use the [synthetic Galaxy library](crates/import/tests/fixtures/galaxy/README.md). It includes a second account option for shared PCs.
- To try Playnite imports on Linux or Windows, run `python3 scripts/playnite-backups.py target/playnite-backups` and follow the [ZIP fixture guide](crates/import/tests/fixtures/playnite10/generator/README.md#try-the-zip-importer).

## Code guidelines

- Read [ARCHITECTURE.md](docs/ARCHITECTURE.md) for the crate map and patterns, [CODE-STYLE.md](docs/CODE-STYLE.md) for Rust style rules, and [UI-CONVENTIONS.md](docs/UI-CONVENTIONS.md) for the UI design system.
- Format with `cargo fmt --all` ([`rustfmt.toml`](rustfmt.toml)), and make sure the CI checks above pass cleanly.
- Library crates in `crates/` never depend on GPUI; run slow or blocking work off the UI thread.
- Write UI text in English through `heronite_i18n` and add translations in every `crates/i18n/locales/` folder. Run `cargo test -p heronite-i18n` to verify coverage and placeholders.

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org/), e.g. `feat(stats): …`, `fix(epic): …`, `docs(readme): …`.
  Release notes are generated from commit messages via [`cliff.toml`](cliff.toml): `feat`, `fix`, `perf`, `ui`, `docs`, `revert`, and any other commit whose body mentions `security` appear in the notes; `refactor`, `style`, `test`, `ci`, `build`, and `chore` do not. Write user-facing commits for people reading the release notes.
- Keep each pull request focused on one change, and state how you tested it. For UI changes, include a screenshot or short video.
- Any new third-party file (icons, fonts, images) requires a GPL-compatible license and an entry in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Releases and packaging

Merging a pull request with one of these labels publishes a new version:

| Label           | When                              | Example       |
|-----------------|-----------------------------------|---------------|
| `release:patch` | Bug fixes only                    | 2.2.0 → 2.2.1 |
| `release:minor` | New features or behaviour changes | 2.2.0 → 2.3.0 |
| `release:major` | Major or breaking changes         | 2.2.0 → 3.0.0 |

The [release workflow](.github/workflows/release.yml) bumps the version (`scripts/bump-version.py`), tags `vX.Y.Z`, builds and signs the Linux and Windows packages, publishes the GitHub release, and triggers the Nix binary cache and winget PR. The Flatpak bundle is also built on every release, but stays a workflow artifact rather than a GitHub release download until Heronite is on Flathub. Pull requests without a release label merge without releasing; maintainers can also run a release manually from **Actions → Release → Run workflow**.

### Release notes

"What's new" in the app shows the text of the GitHub release, sorted by its headings. Edit the release on GitHub to change it, also for older versions:

```markdown
## ✨ Highlights

<!-- main -->
- **Animated covers:** bring your library to life…

  ![Animated covers](https://github.com/user-attachments/assets/…)

<!-- icon: palette -->
- **A fresh look:** redesigned Settings, Downloads…

## 🧩 New official extensions

- **Viewer Mode:** your library without Play…

## 🧩 New community extensions

- **[Custom Importer](https://github.com/…) by @author:** import a game in three steps…
```

- **Main highlight (optional):** `<!-- main -->` on the line above it. It opens the notes, large, with its picture or else its icon. Without the comment, the first highlight with a picture does; with neither, all look the same.
- **Picture (optional):** drag it into the release under its highlight. 2:1 fits best. Only the main highlight shows it.
- **Icon (optional):** `<!-- icon: name -->` on the line above the highlight, with a name from [`kind.rs`](app/src/dialogs/whats_new/kind.rs). Without it, the title picks one.
- **Small releases** need no `Highlights`: `Improvements` and `Fixes` then show open.
- **Headings:** `Highlights`, `New official extensions`, `New community extensions`, `Improvements`, `Fixes` and `Thanks` have their own place, `Download` is left out, and any other heading goes under "More".

Packaging guides live alongside their definitions:

- **Flatpak:** [`packaging/flatpak/README.md`](packaging/flatpak/README.md)
- **Windows installer and portable zip:** [`packaging/windows/README.md`](packaging/windows/README.md)
- **Nix / NixOS:** [`packaging/nix/README.md`](packaging/nix/README.md)
- **Fedora COPR:** [`packaging/copr/README.md`](packaging/copr/README.md)
- **Scoop / winget:** [`packaging/scoop/README.md`](packaging/scoop/README.md), [`packaging/winget/README.md`](packaging/winget/README.md)

By contributing, you agree that your work is licensed under [GPL-3.0](LICENSE).
