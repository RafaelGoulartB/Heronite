<#
.SYNOPSIS
  Builds Heronite's Windows release files in dist\:
    Heronite-Portable-<arch>.zip  one Heronite\ folder: heronite.exe (the cargo build's heronite-rs.exe),
                                  helpers\heronite-epic-login.exe (the
                                  stores' login window) and
                                  helpers\heronite-ext-host.exe (the
                                  extension host), out of the way of the
                                  program the user starts,
                                  portable.txt (keeps the data in that folder)
                                  and LICENSE
    Heronite-Setup-<arch>.exe     the per-user installer (Inno Setup 6,
                                  packaging\windows\heronite.iss)
  The minisign signatures for the in-app updater are made afterwards by
  scripts/sign-release.sh, with the Linux files.

  Authenticode: when a certificate is configured (WINDOWS_SIGN_COMMAND or
  WINDOWS_SIGN_PFX, see sign.ps1), heronite-rs.exe, heronite-epic-login.exe,
  heronite-ext-host.exe, the setup and its uninstaller are signed; otherwise
  they are not, and SmartScreen warns.

  Needs: Rust (MSVC), Inno Setup 6.3 or later (ISCC.exe: -Iscc, the ISCC variable,
  PATH, or its usual install folders). Windows PowerShell 5.1 or pwsh.

.PARAMETER Version
  The release version (X.Y.Z). Default: the workspace version in Cargo.toml.
.PARAMETER NoBuild
  Package the heronite-rs.exe, heronite-epic-login.exe and
  heronite-ext-host.exe already built in
  target\<profile> (target\release by default).
.PARAMETER CargoProfile
  The Cargo profile to build and package: release (the default, what
  releases ship) or quick (release without cross-crate LTO, much faster to build;
  the x64 packaging CI of pull requests uses it).
.PARAMETER Iscc
  Path to ISCC.exe.
.PARAMETER Arch
  Expected architecture of the native MSVC build (x86_64 or aarch64).
  Select the matching Rust toolchain before running this script.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\windows\package.ps1
#>
param(
    [string]$Version,
    [switch]$NoBuild,
    [string]$Iscc,
    [ValidateSet('release', 'quick')]
    [string]$CargoProfile = 'release',
    [ValidateSet('x86_64', 'aarch64')]
    [string]$Arch = 'x86_64'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Fail([string]$Message) {
    Write-Error "package.ps1: $Message" -ErrorAction Continue
    exit 1
}

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Packaging = Join-Path $Root 'packaging\windows'
$Dist = Join-Path $Root 'dist'
$Arch = $Arch.ToLowerInvariant()
$ZipName = "Heronite-Portable-$Arch.zip"
$SetupName = "Heronite-Setup-$Arch.exe"

& (Join-Path $PSScriptRoot 'test-installer-languages.ps1')

# ISCC.exe of Inno Setup 6.
function Find-Iscc {
    $candidates = @()
    if ($Iscc) { $candidates += $Iscc }
    if ($env:ISCC) { $candidates += $env:ISCC }
    $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($cmd) { $candidates += $cmd.Source }
    # Where its installer put it (machine or per-user install).
    foreach ($hive in @('HKLM:', 'HKCU:')) {
        foreach ($view in @('SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall', 'SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall')) {
            $key = "$hive\$view\Inno Setup 6_is1"
            $loc = (Get-ItemProperty -Path $key -Name InstallLocation -ErrorAction SilentlyContinue)
            if ($loc) { $candidates += (Join-Path $loc.InstallLocation 'ISCC.exe') }
        }
    }
    foreach ($dir in @(${env:ProgramFiles(x86)}, $env:ProgramFiles, (Join-Path $env:LOCALAPPDATA 'Programs'))) {
        if ($dir) { $candidates += (Join-Path $dir 'Inno Setup 6\ISCC.exe') }
    }
    foreach ($c in $candidates) {
        if ($c -and (Test-Path -LiteralPath $c -PathType Leaf)) { return $c }
    }
    Fail 'ISCC.exe (Inno Setup 6) not found: install it (winget install JRSoftware.InnoSetup), put it on PATH, or pass -Iscc'
}

# True when a code signing certificate is configured (see sign.ps1).
function Test-Signing {
    return [bool]($env:WINDOWS_SIGN_COMMAND -or $env:WINDOWS_SIGN_PFX)
}

if (-not $Version) {
    $line = Select-String -Path (Join-Path $Root 'Cargo.toml') -Pattern '^version = "(.*)"$' | Select-Object -First 1
    if (-not $line) { Fail 'no version = "..." in Cargo.toml' }
    $Version = $line.Matches[0].Groups[1].Value
}
if ($Version -notmatch '^\d+\.\d+\.\d+$') { Fail "version '$Version' is not X.Y.Z" }
Write-Host "Heronite $Version"

$IsccExe = Find-Iscc
Write-Host "ISCC: $IsccExe"

Push-Location $Root
try {
    if (-not $NoBuild) {
        & cargo build --profile $CargoProfile -p heronite -p heronite-epic-login -p heronite-ext-host --locked
        if ($LASTEXITCODE -ne 0) { Fail "cargo build failed ($LASTEXITCODE)" }
    }
    $meta = & cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { Fail "cargo metadata failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}
$BinDir = Join-Path $meta.target_directory $CargoProfile
$Exe = Join-Path $BinDir 'heronite-rs.exe'
$LoginExe = Join-Path $BinDir 'heronite-epic-login.exe'
$ExtHostExe = Join-Path $BinDir 'heronite-ext-host.exe'
# Windows on ARM can run x64 binaries under emulation, so a successful
# smoke test alone cannot establish that the payload is native.
$expectedMachine = if ($Arch -eq 'aarch64') { 0xAA64 } else { 0x8664 }
foreach ($f in @($Exe, $LoginExe, $ExtHostExe)) {
    if (-not (Test-Path -LiteralPath $f)) { Fail "$f not found (build it, or drop -NoBuild)" }
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($f))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550) { Fail "$f has no PE signature" }
        $machine = $reader.ReadUInt16()
        if ($machine -ne $expectedMachine) {
            Fail ("$f has PE machine 0x{0:X4}, expected $Arch (0x{1:X4})" -f $machine, $expectedMachine)
        }
    } finally {
        $reader.Dispose()
    }
}

$Signing = Test-Signing
$SignScript = Join-Path $PSScriptRoot 'sign.ps1'
if ($Signing) {
    foreach ($f in @($Exe, $LoginExe, $ExtHostExe)) {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $SignScript $f
        if ($LASTEXITCODE -ne 0) { Fail "signing $(Split-Path -Leaf $f) failed" }
    }
} else {
    Write-Host 'No code signing certificate configured: the files are not Authenticode-signed.'
}

New-Item -ItemType Directory -Force $Dist | Out-Null
foreach ($name in @($ZipName, $SetupName)) {
    foreach ($f in @($name, "$name.minisig")) {
        $p = Join-Path $Dist $f
        if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Force }
    }
}

# Portable zip: exactly these files, under Heronite/ (forward slashes: the
# zip format's separator; Compress-Archive in PowerShell 5.1 writes
# backslashes). Never data, config or cache.
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$ZipPath = Join-Path $Dist $ZipName
$entries = [ordered]@{
    'Heronite/heronite.exe'                    = $Exe
    'Heronite/helpers/heronite-epic-login.exe' = $LoginExe
    'Heronite/helpers/heronite-ext-host.exe'   = $ExtHostExe
    'Heronite/portable.txt'                    = (Join-Path $Packaging 'portable.txt')
    'Heronite/LICENSE'                         = (Join-Path $Root 'LICENSE')
}
$zip = [System.IO.Compression.ZipFile]::Open($ZipPath, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($e in $entries.GetEnumerator()) {
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $e.Value, $e.Key, [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
} finally {
    $zip.Dispose()
}
Write-Host "wrote $ZipPath"

# Installer.
$isccArgs = @('/Q', "/DAppVersion=$Version", "/DAppArch=$Arch", "/DBinDir=$BinDir", "/DOutputDir=$Dist")
if ($Signing) {
    # Inno Setup runs this for the setup and the uninstaller; $f is the file,
    # $q a quote. The certificate settings reach sign.ps1 through the
    # environment, so no secret is on a command line.
    $isccArgs += '/DSign'
    $isccArgs += "/Sheronite=powershell.exe -NoProfile -ExecutionPolicy Bypass -File `$q$SignScript`$q `$f"
}
$isccArgs += (Join-Path $Packaging 'heronite.iss')
& $IsccExe @isccArgs
if ($LASTEXITCODE -ne 0) { Fail "ISCC failed ($LASTEXITCODE)" }
$SetupPath = Join-Path $Dist $SetupName
if (-not (Test-Path -LiteralPath $SetupPath)) { Fail "ISCC did not write $SetupPath" }
Write-Host "wrote $SetupPath"

foreach ($p in @($ZipPath, $SetupPath)) {
    $item = Get-Item -LiteralPath $p
    $hash = (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLower()
    Write-Host ('{0}  {1,12:N0} bytes  sha256 {2}' -f $item.Name, $item.Length, $hash)
}
