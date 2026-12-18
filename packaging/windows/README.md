# Windows packages

`heronite.iss` builds Heronite's per-user Windows installer (`dist\Heronite-Setup-x86_64.exe`, Inno Setup 6) and `scripts/windows/package.ps1` builds both the installer and the portable zip (`dist\Heronite-Portable-x86_64.zip`).

## Prerequisites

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

### Installer languages

The installer supports English, Brazilian Portuguese, Spanish, German, and French using Inno Setup's bundled `.isl` translations; upgrades preserve the language chosen at install.

- `test-installer-languages.ps1` verifies that every custom message exists in every declared language with matching format tokens.
- On a disposable Windows machine without an existing Heronite install, pass `-Language <name>` (e.g. `scripts\windows\smoke.ps1 -Language german`) to test language selection, localized shortcuts, and silent upgrade retention.

## CI and signing

- Pull requests touching Windows packaging build unsigned artifacts via [`.github/workflows/windows-packages.yml`](../../.github/workflows/windows-packages.yml) using the `quick` Cargo profile.
- Packaging CI always validates all five languages statically; `smoke.ps1` runs `brazilianportuguese` on PRs and pushes, and all five languages on manual (`workflow_dispatch`) runs.
- Releases in [`.github/workflows/release.yml`](../../.github/workflows/release.yml) build with the `release` profile. Authenticode signing via `scripts/windows/sign.ps1` is used when signing secrets (`WINDOWS_SIGN_PFX_BASE64` / `WINDOWS_SIGN_PASSWORD`, or `WINDOWS_SIGN_COMMAND`) are configured.

## App icons

The source SVGs live in `packaging/icons/`. When an SVG changes, run [`scripts/make-app-icons.sh`](../../scripts/make-app-icons.sh) (needs `rsvg-convert` and Python `Pillow`) and commit its outputs:

- `app/assets/app-icon/graphite.png` and `graphite-small.png`
- `packaging/linux/app.heronite.Heronite.png`
- `packaging/windows/heronite.ico` (generated via [`scripts/windows/make-icon.py`](../../scripts/windows/make-icon.py))
