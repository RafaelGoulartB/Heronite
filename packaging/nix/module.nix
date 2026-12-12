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
  package =
    if cfg.extraPackages == [ ] then
      cfg.package
    else
      cfg.package.override { inherit (cfg) extraPackages; };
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
        MangoHud, GameMode...). The package must take `extraPackages` in
        `override`, as Heronite's own does.
      '';
    };

    enableNixLd = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Turn on `programs.nix-ld`, so that prebuilt native Linux games (GOG,
        itch.io, Humble...) and a Wine or Proton not run through umu find
        their libraries. Games run through umu (Proton) or an emulator do not
        need it.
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
