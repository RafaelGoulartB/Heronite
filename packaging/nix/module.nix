# NixOS module `programs.heronite` (see README.md beside this file). The
# flake's nixosModules.heronite imports it and sets the package; on its own
# it takes `pkgs.heronite` (the flake's overlay, or nixpkgs).
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.heronite;
  # A wrapper around the package, not an `override` of it: that is another
  # package for Nix, which would compile the app instead of downloading it.
  package =
    if cfg.extraPackages == [ ] then
      cfg.package
    else
      pkgs.symlinkJoin {
        inherit (cfg.package) name meta;
        paths = [ cfg.package ];
        nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
        postBuild = ''
          wrapProgram "$out/bin/heronite-rs" \
            --suffix PATH : "${lib.makeBinPath cfg.extraPackages}"
        '';
      };
in
{
  options.programs.heronite = {
    enable = lib.mkEnableOption "Heronite, a native game launcher for Steam, Epic, GOG, emulators and more";

    package = lib.mkPackageOption pkgs "heronite" { };

    extraPackages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = [ ];
      example = lib.literalExpression "with pkgs; [ gamescope mangohud gamemode ]";
      description = ''
        More programs on Heronite's PATH, for the games it starts (gamescope,
        MangoHud, GameMode...). The package stays the one of the binary cache.
      '';
    };

    enableNixLd = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Turn on `programs.nix-ld`, for prebuilt programs started outside
        Heronite. Those it starts (native games, emulators, Wine) do not need
        it: the package runs them in an environment of their own.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ package ];

    # Vulkan for the app, and 32-bit drivers for Wine and Proton games.
    hardware.graphics = {
      enable = lib.mkDefault true;
      enable32Bit = lib.mkDefault true;
    };

    programs.nix-ld.enable = lib.mkIf cfg.enableNixLd true;
  };
}
