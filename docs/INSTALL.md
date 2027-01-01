# Install Heronite

[Downloaded files](#downloaded-files) · [Windows](#windows) · [Arch Linux](#arch-linux) · [Debian and Ubuntu](#debian-and-ubuntu) · [Fedora](#fedora) · [NixOS and Nix](#nixos-and-nix)

## Downloaded files

Choose a file from the [latest release](https://github.com/RafaelGoulartB/Heronite/releases/latest). On Linux, run the command in the folder where you saved the file.

| System | File | Install |
|---|---|---|
| Any Linux distribution | `Heronite-x86_64.AppImage` | `chmod +x Heronite-x86_64.AppImage && ./Heronite-x86_64.AppImage` |
| Debian 12+, Ubuntu 22.04+, Mint, Pop!_OS | `heronite_<version>-1_amd64.deb` | `sudo apt install ./heronite_*_amd64.deb` |
| Fedora 36+, openSUSE | `heronite-<version>-1.x86_64.rpm` | `sudo dnf install ./heronite-*.x86_64.rpm` |
| Windows 10 and 11 (x64) | `Heronite-Setup-x86_64.exe` | Run the installer for your user without administrator rights |
| Windows 10 and 11 (x64), portable | `Heronite-Portable-x86_64.zip` | Extract it anywhere and run `Heronite\heronite.exe` |
| Windows 11 on ARM (ARM64) | `Heronite-Setup-aarch64.exe` | Run the installer for your user without administrator rights |
| Windows 11 on ARM (ARM64), portable | `Heronite-Portable-aarch64.zip` | Extract it anywhere and run `Heronite\heronite.exe` |

[Install a standalone Arch package](#standalone-arch-package) without adding a repository.

## Windows

Check **Settings → System → About → System type**. Choose `aarch64` for an ARM-based processor such as Snapdragon and `x86_64` for an x64-based processor. Both portable ZIPs keep the library, settings and screenshots in the extracted folder. In-app updates keep the architecture you downloaded.

WinGet and Scoop currently install the x64 build. For native ARM64, download the `aarch64` installer or ZIP from the [latest release](https://github.com/RafaelGoulartB/Heronite/releases/latest).

### WinGet

```powershell
winget install --id Heronite.Heronite -e --source winget
```

To update Heronite, run `winget upgrade --id Heronite.Heronite -e --source winget`.

### Scoop

To install the x64 build with [Scoop](https://scoop.sh), use the [`scoop-heronite`](https://github.com/RafaelGoulartB/scoop-heronite) bucket.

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

## Debian and Ubuntu

On Debian 12+, Ubuntu 22.04+ and compatible x86_64 systems, the [APT installer](https://github.com/RafaelGoulartB/apt-heronite/blob/main/install.sh) checks the signing key, adds the Heronite repository and installs the package. You need curl, GnuPG and sudo.

```bash
curl -fsSL https://rafaelgoulartb.github.io/apt-heronite/install.sh | bash
```

Future versions arrive with `sudo apt update && sudo apt upgrade`.

<details>
<summary><b>Manual installation with APT</b></summary>

Download the public key and check its fingerprint before installing it.

```bash
curl -fsSL https://rafaelgoulartb.github.io/apt-heronite/heronite.asc -o heronite.asc
gpg --show-keys --fingerprint heronite.asc
```

Continue only if the fingerprint is `1175 CF23 312B AC59 CECD 7832 70E4 0602 BA24 6640`.

```bash
sudo install -Dm644 heronite.asc /etc/apt/keyrings/heronite.asc
echo 'deb [arch=amd64 signed-by=/etc/apt/keyrings/heronite.asc] https://rafaelgoulartb.github.io/apt-heronite/ stable main' | sudo tee /etc/apt/sources.list.d/heronite.list
sudo apt update
sudo apt install heronite
```

</details>

## Fedora

On Fedora x86_64 with DNF, the [RPM installer](https://github.com/RafaelGoulartB/rpm-heronite/blob/main/install.sh) checks the signing key, adds the Heronite repository and installs the package. You need curl, GnuPG and sudo.

```bash
curl -fsSL https://rafaelgoulartb.github.io/rpm-heronite/install.sh | bash
```

Future versions arrive with `sudo dnf upgrade`. If you already use the Heronite COPR, keep that repository enabled and skip the RPM installer.

### Fedora COPR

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
