{
  # Heronite for Nix and NixOS: see packaging/nix/README.md.
  description = "Heronite: fast native game launcher for Steam, Epic, GOG, emulators and more";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  # The binary cache that .github/workflows/nix.yml pushes each release to.
  # Nix asks before using it, and only a trusted user may say yes: see
  # "Binary cache" in packaging/nix/README.md.
  nixConfig = {
    extra-substituters = [ "https://heronite.cachix.org" ];
    extra-trusted-public-keys = [ "heronite.cachix.org-1:MZ92ZIg83F/JKIuREz6mKZrsyGP3+oGCIdPV31yIgaA=" ];
  };

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      # The app is built and released for x86_64 Linux only.
      forAllSystems = f: lib.genAttrs [ "x86_64-linux" ] (system: f nixpkgs.legacyPackages.${system});
      # With the compiler as Rust distributes it, optimised for its own work: it
      # takes a third less time than nixpkgs' build of it. Not when nixpkgs has
      # an older one, which the app may be too new for.
      build =
        pkgs:
        let
          inherit (pkgs.rust.packages.prebuilt) rustc cargo;
        in
        pkgs.callPackage ./packaging/nix/package.nix (
          lib.optionalAttrs (lib.versionAtLeast rustc.version pkgs.rustc.version) {
            rustPlatform = pkgs.makeRustPlatform { inherit rustc cargo; };
          }
        );
      # What the flake offers: the last release, which the binary cache has. The
      # code of main changes several times a day, and would be compiled at every
      # update. nix.yml writes release.json once the cache has a new release; a
      # release's own commit has no such file (release.yml) and offers itself.
      pin = ./packaging/nix/release.json;
      release =
        if lib.pathExists pin then
          let
            inherit (lib.importJSON pin) rev narHash;
          in
          builtins.getFlake "github:RafaelGoulartB/Heronite/${rev}?narHash=${lib.escapeURL narHash}"
        else
          self;
    in
    {
      packages = forAllSystems (
        pkgs:
        let
          # In every release, `checks` has the package of its own code.
          inherit (release.checks.${pkgs.stdenv.hostPlatform.system}) heronite;
        in
        {
          inherit heronite;
          # The code of this commit, compiled.
          heronite-git = build pkgs;
          # No login window (no WebKitGTK), no store tools on PATH and nothing
          # to run prebuilt games with.
          heronite-minimal = heronite.override {
            withEpicLogin = false;
            withStoreTools = false;
            withNativeRun = false;
          };
          default = heronite;
        }
      );

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.heronite;
          meta.description = "Run Heronite";
        };
      });

      # Builds the package, which runs its install check (the binaries start,
      # the desktop file and the AppStream metadata are valid), and starts it on
      # NixOS in a virtual machine (packaging/nix/tests). The ci-fast ones do
      # the same with an unoptimised package, which pull-request CI builds.
      checks = forAllSystems (
        pkgs:
        let
          heronite = self.packages.${pkgs.stdenv.hostPlatform.system}.heronite-git;
          ci-fast = heronite.override { fastBuild = true; };
          gogLinuxGame =
            package:
            pkgs.testers.runNixOSTest (
              import ./packaging/nix/tests/gog-linux-game.nix {
                module = self.nixosModules.heronite;
                inherit package;
              }
            );
        in
        {
          inherit heronite ci-fast;
          gog-linux-game = gogLinuxGame heronite;
          ci-fast-gog-linux-game = gogLinuxGame ci-fast;
        }
      );

      # `nix develop`: the toolchain and libraries for `cargo build` and
      # `cargo run` (see "Run from source" in README.md).
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ (pkgs.callPackage ./packaging/nix/package.nix { }) ];
          packages = with pkgs; [
            rustc
            cargo
            clippy
            rustfmt
            rust-analyzer
            pkg-config
            # .cargo/config.toml links with clang and lld.
            clang
            lld
            rustPlatform.bindgenHook
          ];
          RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
          # `.cargo/config.toml` passes `-fuse-ld=lld`, which bypasses Nix's
          # ld-wrapper and drops RUNPATHs, so expose every linked and dlopen'd
          # library for `cargo run`. Listed as packages (not `heronite.buildInputs`,
          # whose entries are `-dev` outputs) so `makeLibraryPath` picks the
          # runtime `.so` outputs. Only for this shell: games started from a
          # `cargo run` inherit it.
          LD_LIBRARY_PATH = lib.makeLibraryPath (
            with pkgs;
            [
              udev
              libxcb
              libx11
              libxkbcommon
              wayland
              fontconfig
              freetype
              sqlite
              vulkan-loader
              gtk3
              webkitgtk_4_1
              libsoup_3
              glib
              stdenv.cc.cc.lib
            ]
          );
        };
      });

      overlays.default = final: _prev: {
        heronite = final.callPackage (release + "/packaging/nix/package.nix") { };
      };

      nixosModules = {
        heronite =
          { lib, pkgs, ... }:
          {
            imports = [ ./packaging/nix/module.nix ];
            programs.heronite.package = lib.mkDefault self.packages.${pkgs.stdenv.hostPlatform.system}.heronite;
          };
        default = self.nixosModules.heronite;
      };
    };
}
