# Nix and NixOS

The flake at the root of the repository (`flake.nix`) builds Heronite from
source with `package.nix`, and `module.nix` is an optional NixOS module.
The package comes built from Heronite's [binary cache](#binary-cache) once
you add it; without it the first build compiles the app from source (a few
minutes with thin LTO). The libraries and tools come from `cache.nixos.org`.

```bash
nix run github:RafaelGoulartB/Heronite
```

The package's `share/heronite/package-format` says `nix`, so the app tells
that a new version is out but never downloads nor installs one: Nix updates
it (`nix flake update`, then rebuild).

## Installing it

### NixOS, with the module

```nix
# flake.nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # With its own nixpkgs (no `inputs.nixpkgs.follows`), so that the package
    # is the one in the binary cache.
    heronite.url = "github:RafaelGoulartB/Heronite";
  };

  outputs = { nixpkgs, heronite, ... }: {
    nixosConfigurations.my-pc = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        heronite.nixosModules.default
        ({ pkgs, ... }: {
          programs.heronite.enable = true;
          # Optional: more programs for the games it starts.
          environment.systemPackages = with pkgs; [ gamescope mangohud gamemode ];
          # The binary cache: see "Binary cache" below.
          nix.settings = {
            substituters = [ "https://heronite.cachix.org" ];
            trusted-public-keys = [ "heronite.cachix.org-1:MZ92ZIg83F/JKIuREz6mKZrsyGP3+oGCIdPV31yIgaA=" ];
          };
        })
      ];
    };
  };
}
```

`programs.heronite.enable` installs the package and turns on
`hardware.graphics` with its 32-bit drivers (Wine and Proton games), both as
defaults that the configuration can change.

### NixOS or any Nix, with the overlay

```nix
nixpkgs.overlays = [ heronite.overlays.default ];
environment.systemPackages = [ pkgs.heronite ];
```

With the overlay, `module.nix` works on its own too
(`imports = [ "${heronite}/packaging/nix/module.nix" ]`): it takes
`pkgs.heronite`.

### Home Manager

```nix
home.packages = [ inputs.heronite.packages.${pkgs.stdenv.hostPlatform.system}.heronite ];
```

### In a profile

```bash
nix profile install github:RafaelGoulartB/Heronite
```

## Binary cache

`https://heronite.cachix.org` has the package built: of every change to the
app on `main` and of every release, pushed by
[`.github/workflows/nix.yml`](../../.github/workflows/nix.yml). Its key:

```
heronite.cachix.org-1:MZ92ZIg83F/JKIuREz6mKZrsyGP3+oGCIdPV31yIgaA=
```

- **NixOS:** the `nix.settings` lines of the example above. They take effect
  with the rebuild that brings them, so add them one rebuild before Heronite,
  or that first build is still from source.
- **Any Nix:** `cachix use heronite`, or the same two values as
  `extra-substituters` and `extra-trusted-public-keys` in `nix.conf`.
- **`nix run` and `nix profile install`:** the flake names the cache
  (`nixConfig`), and Nix asks whether to use it. That only works for a
  [trusted user](https://nix.dev/manual/nix/latest/command-ref/conf-file#conf-trusted-users);
  for any other, set it up as above.

The cache has `packages.x86_64-linux.heronite` as the flake builds it, with
the nixpkgs of its `flake.lock`. Anything else builds from source:

- the flake with another nixpkgs (`inputs.nixpkgs.follows`), or the overlay,
  which builds with yours;
- `heronite-minimal`, and any `override` of the package, which includes the
  module's `programs.heronite.extraPackages`. Programs in
  `environment.systemPackages` (or `home.packages`) do the same without a
  rebuild: the app looks in the system's `PATH` first.

## Options of the package

`package.nix` takes these arguments, through `override`:

| Argument | Default | What it does |
|---|---|---|
| `withEpicLogin` | `true` | Builds `heronite-epic-login`, the WebKitGTK window that logs in to Epic Games, GOG and Amazon Games. Without it the app offers the login in the browser, and the closure has no WebKitGTK. |
| `withStoreTools` | `true` | Puts umu-launcher, legendary, gogdl, nile, comet, butler, rclone, fuse-overlayfs, innoextract, winetricks and Ludusavi on the app's `PATH`. The copies the app downloads itself are built for other distributions and do not run on NixOS. |
| `withNativeRun` | `true` | Runs prebuilt games, emulators and Wine in an environment like the usual distributions': see [Prebuilt games, emulators and Wine](#prebuilt-games-emulators-and-wine). |
| `extraLibraries` | `pkgs: [ ]` | More libraries for them. |
| `extraPackages` | `[ ]` | More programs on the app's `PATH` (gamescope, MangoHud, GameMode...). |

```nix
heronite.packages.x86_64-linux.heronite.override {
  withEpicLogin = false;
  extraPackages = with pkgs; [ gamescope mangohud ];
}
```

`heronite-minimal` is the package with the three `with...` options off.

## What the package does

- **Build:** `rustPlatform.buildRustPackage` with the crates of `Cargo.lock`
  (all from crates.io) and Nix's own linker wrapper (so every linked library
  gets its Nix store RUNPATH). Thin LTO with 16 codegen units keeps local and
  CI builds fast without changing startup time. SQLite is the system's, as
  nixpkgs does for every Rust package.
- **Libraries:** Vulkan, Wayland and fontconfig are loaded at run time, so they
  go in `heronite-rs`'s RUNPATH. Never in `LD_LIBRARY_PATH`: every game the app
  starts would inherit it.
- **Wrappers:** `heronite-rs` gets the tools above on its `PATH` (after the
  system's own); `heronite-epic-login` gets the GTK environment
  (`wrapGAppsHook3`, with glib-networking for TLS); `heronite-ext-host` is
  not wrapped, as the app starts it with an empty environment, in the sandbox.
- **Install check:** both binaries start, the marker says `nix`, and the
  desktop file and the AppStream metadata are valid (`desktop-file-validate`,
  `appstream-util validate-relax`), as in the COPR spec.

## Prebuilt games, emulators and Wine

A program built for other distributions expects what NixOS does not have at
the usual places: the loader (`/lib64/ld-linux-x86-64.so.2`), `/bin/bash`
(GOG's `start.sh`) and the libraries. On NixOS the app starts such a program
with `heronite-native-run`, which the package brings: nixpkgs' environment for
umu and Heroic, with the libraries games use. That is

- a native Linux game (GOG, itch.io, Humble, added by hand), its settings
  programs and the programs alongside it;
- an emulator that did not come from Nix, AppImages included;
- a Wine or Proton without umu: "Disable umu", the sandbox, or a Wine-GE.

Everything else starts as it is: what Nix built, Flatpaks, Proton through umu,
a script that calls `sudo` or `gamescope` (the environment would keep them from
the rights they need), and on a system set up for prebuilt games
(`programs.nix-ld` with OpenGL among its `libraries`,
`programs.appimage.binfmt`), what that runs. The rules are in
`crates/launch/src/nixos.rs`.

For a game that misses a library (this builds the app from source, as any
`override`):

```nix
heronite.packages.x86_64-linux.heronite.override {
  extraLibraries = pkgs: with pkgs; [ SDL2 openal ];
}
```

`HERONITE_NATIVE_RUN` empty turns it off: in the app's environment for every
program, in a game's environment variables for that game.

## Working on the app

```bash
nix develop
cargo build --profile quick -p heronite-epic-login -p heronite-ext-host && cargo run --profile quick -p heronite
```

The shell has the Rust toolchain (clippy, rustfmt, rust-analyzer), clang and
lld, the libraries, and the run-time ones in `LD_LIBRARY_PATH` for
`cargo run`.

## Testing it

In a container (Docker or Podman; nothing on the host), with the files git
knows about (tracked or new, not ignored: no `target/`):

```bash
src=$(mktemp -d)
git ls-files -co --exclude-standard -z | tar --null -T - -cf - | tar -xf - -C "$src"
docker run --rm -it -v "$src":/src:ro nixos/nix sh -c '
  export NIX_CONFIG="experimental-features = nix-command flakes"
  cp -r /src /work && cd /work &&
  nix flake check --no-build && nix build .#heronite --print-build-logs'
```

`checks.x86_64-linux.gog-linux-game` ([`tests/`](tests)) goes further: it starts
NixOS in a virtual machine, where the app installs a native Linux game from GOG
and starts it, with nixpkgs' gogdl and a stand-in for GOG's servers (no account,
no internet). `ci-fast-gog-linux-game` is the same with the unoptimised build,
much faster to compile. It needs KVM: add `--device /dev/kvm` to the
`docker run` above, and

```bash
nix build .#checks.x86_64-linux.ci-fast-gog-linux-game --print-build-logs \
  --option system-features "kvm nixos-test big-parallel benchmark"
```

`.github/workflows/nix.yml` runs the same on changes to the Nix files, the
lock files or the build settings, and on `main` on changes to the app too,
where it pushes the package to the binary cache.

## Going to nixpkgs

`package.nix` is written for it: in nixpkgs, `src` becomes a
`fetchFromGitHub` of the tag `v<version>`, `version` a string, and
`cargoLock` a `cargoHash`; it also needs a maintainer.
