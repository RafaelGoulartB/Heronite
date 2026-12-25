# Install Heronite

[Downloaded files](#downloaded-files) · [Windows](#windows) · [Arch Linux](#arch-linux) · [Fedora](#fedora) · [NixOS and Nix](#nixos-and-nix)

## Downloaded files

Choose a file from the [latest release](https://github.com/RafaelGoulartB/Heronite/releases/latest). On Linux, run the command in the folder where you saved the file.

| System | File | Install |
|---|---|---|
| Any Linux distribution | `Heronite-x86_64.AppImage` | `chmod +x Heronite-x86_64.AppImage && ./Heronite-x86_64.AppImage` |
| Debian 12+, Ubuntu 22.04+, Mint, Pop!_OS | `heronite_<version>-1_amd64.deb` | `sudo apt install ./heronite_*_amd64.deb` |
| Fedora 36+, openSUSE | `heronite-<version>-1.x86_64.rpm` | `sudo dnf install ./heronite-*.x86_64.rpm` |
| Windows 10 and 11 (**recommended**) | `Heronite-Setup-x86_64.exe` | Run it: it installs for your user, no administrator rights needed |
| Windows 10 and 11, portable | `Heronite-Portable-x86_64.zip` | Extract it anywhere and run `Heronite\heronite.exe`; the library, settings, and screenshots stay in that folder |

[Install a standalone Arch package](#standalone-arch-package) without adding a repository.

## Windows

With [Scoop](https://scoop.sh), from the [`scoop-heronite`](https://github.com/RafaelGoulartB/scoop-heronite) bucket:

```powershell
scoop bucket add heronite https://github.com/RafaelGoulartB/scoop-heronite
scoop install heronite/heronite
```

`scoop update heronite` installs new versions.

## Arch Linux

### Quick install

On Arch Linux, CachyOS, EndeavourOS or Manjaro (x86_64), run this in a terminal. The [installer](https://github.com/RafaelGoulartB/arch-heronite/blob/main/install.sh) verifies and trusts the signing key, adds the Heronite repository and runs a full system upgrade.

```bash
curl -fsSL https://rafaelgoulartb.github.io/arch-heronite/install.sh | bash
```

Already installed Heronite with `pacman -U`? You can use the same command to get future updates with `sudo pacman -Syu`.

<details>
<summary><b>Manual installation</b></summary>

Trust the Heronite signing key once:

```bash
curl -fsSL https://rafaelgoulartb.github.io/arch-heronite/heronite.asc | sudo pacman-key --add -
sudo pacman-key --lsign-key 74FB1BB90B24A2603437689F66C50A11CFDA226E
```

Add these lines once at the end of `/etc/pacman.conf`:

```ini
[heronite]
SigLevel = Required TrustedOnly
Server = https://rafaelgoulartb.github.io/arch-heronite/$arch
```

Install Heronite and update your system:

```bash
sudo pacman -Syu --needed heronite
```

</details>

### Standalone Arch package

Download the `.pkg.tar.zst` file from the [latest release](https://github.com/RafaelGoulartB/Heronite/releases/latest) and run this in the download folder:

```bash
sudo pacman -U ./heronite-*-x86_64.pkg.tar.zst
```

Repeat for each new version or add the repository above to get updates with Pacman.

## Fedora

On Fedora, Nobara and Ultramarine, enable the [`rafaelgoulart/heronite`](https://copr.fedorainfracloud.org/coprs/rafaelgoulart/heronite/) COPR and install Heronite:

```bash
sudo dnf copr enable rafaelgoulart/heronite
sudo dnf install heronite
```

`sudo dnf upgrade` installs new versions.

On atomic desktops (Bazzite, Silverblue, Kinoite), add the [COPR repo file](https://copr.fedorainfracloud.org/coprs/rafaelgoulart/heronite/) to `/etc/yum.repos.d/`, then run `rpm-ostree install heronite`.

## NixOS and Nix

Run it from the flake. Nix asks whether to use Heronite's binary cache; without it, the first run builds the app from source:

```bash
nix run github:RafaelGoulartB/Heronite
```

On NixOS, add the flake as an input and its module:

```nix
imports = [ inputs.heronite.nixosModules.default ];
programs.heronite.enable = true;
# Optional: download the built package instead of compiling it.
nix.settings = {
  substituters = [ "https://heronite.cachix.org" ];
  trusted-public-keys = [ "heronite.cachix.org-1:MZ92ZIg83F/JKIuREz6mKZrsyGP3+oGCIdPV31yIgaA=" ];
};
```

`nix flake update` and a rebuild install new versions. More on the binary cache (when it is used, and other ways to add it), the overlay, Home Manager, the package's options, and how native Linux games run are in [`packaging/nix`](../packaging/nix/README.md).
