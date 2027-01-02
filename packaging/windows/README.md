# Windows packages

`scripts/windows/package.ps1` builds the per-user installer (`dist\Heronite-Setup-<arch>.exe`, using `heronite.iss`) and portable zip (`dist\Heronite-Portable-<arch>.zip`). The architecture is `x86_64` for Windows 10/11 x64 and `aarch64` for Windows 11 on ARM.

## Prerequisites

- Use the [Windows build tools](../../CONTRIBUTING.md) and a native MSVC Rust toolchain. On ARM64 include the Visual Studio ARM64 C++ tools and Windows SDK.
- [Inno Setup](https://jrsoftware.org/isinfo.php) **6.3 or later** (`winget install JRSoftware.InnoSetup`). `heronite.iss` is UTF-8 without a BOM, which versions older than 6.3 misread.

## Build and test locally

```powershell
# Build installer and portable zip into dist\ (also validates installer translations)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\windows\package.ps1

# Validate installer translations statically (no Inno Setup or install needed)
powershell -NoProfile -File scripts\windows\test-installer-languages.ps1

# Smoke test: installs, upgrades, and uninstalls in a temporary folder
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\windows\smoke.ps1
```

On Windows 11 on ARM, select the native toolchain and pass `-Arch aarch64` to both scripts. Packaging checks the PE machine type of the launcher and both helpers before signing them.

```powershell
rustup toolchain install stable-aarch64-pc-windows-msvc
$env:RUSTUP_TOOLCHAIN = 'stable-aarch64-pc-windows-msvc'
./scripts/windows/package.ps1 -Arch aarch64
./scripts/windows/smoke.ps1 -Arch aarch64
```

### Installer languages

The installer supports English, Brazilian Portuguese, Spanish, German, and French using Inno Setup's bundled `.isl` translations; upgrades preserve the language chosen at install.

- `test-installer-languages.ps1` verifies that every custom message exists in every declared language with matching format tokens.
- On a disposable Windows machine without an existing Heronite install, pass `-Language <name>` (e.g. `scripts\windows\smoke.ps1 -Language german`) to test language selection, localized shortcuts, and silent upgrade retention.

## CI and signing

- Pull requests touching Windows packaging build unsigned artifacts via [`.github/workflows/windows-packages.yml`](../../.github/workflows/windows-packages.yml). The x64 job uses the `quick` profile on `windows-latest`. The ARM64 job uses the full `release` profile on `windows-11-arm` to exercise the release linker and LTO before tagging.
- Packaging CI always validates all five languages statically; `smoke.ps1` runs `brazilianportuguese` on PRs and pushes, and all five languages on manual (`workflow_dispatch`) runs.
- Releases in [`.github/workflows/release.yml`](../../.github/workflows/release.yml) build both architectures with the `release` profile. Until SignPath is explicitly enabled they use the existing optional PFX or ship unsigned. See [Windows signing](SIGNING.md) for setup, verification and a test plan.
- Local builds can still set `WINDOWS_SIGN_COMMAND` or `WINDOWS_SIGN_PFX` as documented in [sign.ps1](../../scripts/windows/sign.ps1). After unsigned packaging, run `./scripts/windows/test-signpath.ps1 -Arch x86_64` (or `aarch64`) with PowerShell 7 to check the signing inputs without submitting them. Windows packaging CI does this on both runners.

## App icons

The source SVGs live in `packaging/icons/`. When an SVG changes, run [`scripts/make-app-icons.sh`](../../scripts/make-app-icons.sh) (needs `rsvg-convert` and Python `Pillow`) and commit its outputs:

- `app/assets/app-icon/graphite.png` and `graphite-small.png`
- `packaging/linux/app.heronite.Heronite.png`
- `packaging/windows/heronite.ico` (generated via [`scripts/windows/make-icon.py`](../../scripts/windows/make-icon.py))
