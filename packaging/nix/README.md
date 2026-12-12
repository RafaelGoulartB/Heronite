# Nix and NixOS

The flake at the root of the repository (`flake.nix`) builds Heronite from
source with `package.nix`, and `module.nix` is an optional NixOS module.
There is no binary cache: the first build compiles the app from source (a few
minutes with thin LTO), and the libraries and tools come from
`cache.nixos.org`.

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
    heronite = {
      url = "github:RafaelGoulartB/Heronite";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, heronite, ... }: {
    nixosConfigurations.my-pc = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        heronite.nixosModules.default
        ({ pkgs, ... }: {
          programs.heronite = {
            enable = true;
            # Optional: more programs for the games it starts.
            extraPackages = with pkgs; [ gamescope mangohud gamemode ];
            # Optional: see "Native games and Wine" below.
            enableNixLd = true;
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

## Options of the package

`package.nix` takes three arguments, through `override`:

| Argument | Default | What it does |
|---|---|---|
| `withEpicLogin` | `true` | Builds `heronite-epic-login`, the WebKitGTK window that logs in to Epic Games, GOG and Amazon Games. Without it the app offers the login in the browser, and the closure has no WebKitGTK. |
| `withStoreTools` | `true` | Puts umu-launcher, legendary, gogdl, nile, comet, butler, rclone, fuse-overlayfs, innoextract, winetricks and Ludusavi on the app's `PATH`. The copies the app downloads itself are built for other distributions and do not run on NixOS. |
| `extraPackages` | `[ ]` | More programs on the app's `PATH` (gamescope, MangoHud, GameMode...). |

```nix
heronite.packages.x86_64-linux.heronite.override {
  withEpicLogin = false;
  extraPackages = with pkgs; [ gamescope mangohud ];
}
```

`heronite-minimal` is the package with neither the login window nor the store
tools.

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

## Native games and Wine

Games run through umu-launcher (Proton) or an emulator work as on any other
distribution. A prebuilt native Linux game (GOG, itch.io, Humble...) or a
Wine that is not run through umu expects the libraries at the usual places,
which NixOS does not have: `programs.heronite.enableNixLd = true` (or
`programs.nix-ld.enable = true` and its `libraries`) gives them those.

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

`.github/workflows/nix.yml` runs the same on changes to the Nix files, the
lock files or the build settings.

## Going to nixpkgs

`package.nix` is written for it: in nixpkgs, `src` becomes a
`fetchFromGitHub` of the tag `v<version>`, `version` a string, and
`cargoLock` a `cargoHash`; it also needs a maintainer.
