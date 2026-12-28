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

  Authenticode: use WINDOWS_SIGN_COMMAND or WINDOWS_SIGN_PFX (see sign.ps1)
  for local signing, or -SignPathStage for the two signing requests in
  release.yml. With neither, the packages are unsigned.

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
.PARAMETER SignPathStage
  Prepare builds and stages the three binaries and Inno uninstaller for
  signing. Package consumes only the returned payload, without rebuilding,
  and leaves Setup outside dist for the second signing request. Both passes
  use the same RUNNER_TEMP, version, architecture and Inno Setup compiler.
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
    [ValidateSet('Prepare', 'Package')]
    [string]$SignPathStage,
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

# Compare the actual PE strings, including any padding, before either request.
function Write-InnoMetadata([string]$Path) {
    $info = (Get-Item -LiteralPath $Path).VersionInfo
    if (-not [string]::Equals($info.ProductName, $innoProduct, [StringComparison]::Ordinal) -or
        -not [string]::Equals($info.ProductVersion, $innoVersion, [StringComparison]::Ordinal)) {
        Fail "unexpected Inno product or version in $Path (lengths $($info.ProductName.Length), $($info.ProductVersion.Length))"
    }
    if ($env:GITHUB_OUTPUT) {
        "product=$(ConvertTo-Json -Compress $innoProduct)" >> $env:GITHUB_OUTPUT
        "version=$(ConvertTo-Json -Compress $innoVersion)" >> $env:GITHUB_OUTPUT
    }
}

if (-not $Version) {
    $line = Select-String -Path (Join-Path $Root 'Cargo.toml') -Pattern '^version = "(.*)"$' | Select-Object -First 1
    if (-not $line) { Fail 'no version = "..." in Cargo.toml' }
    $Version = $line.Matches[0].Groups[1].Value
}
if ($Version -notmatch '^\d+\.\d+\.\d+$') { Fail "version '$Version' is not X.Y.Z" }
Write-Host "Heronite $Version"

$Signing = Test-Signing
$SetupDir = $Dist
if ($SignPathStage) {
    if ($Signing) { Fail 'SignPath and local signing cannot be combined' }
    # Inno 6.7.1 overwrites the start of fixed 60/50-character fields.
    # Fill them exactly in both passes. Keep the numeric version at X.Y.Z.
    $innoProduct = 'Heronite - Windows application installer and removal utility'
    $revision = & git -C $Root rev-parse --verify HEAD
    if ($LASTEXITCODE -ne 0 -or $revision -cnotmatch '^[0-9a-f]{40}$' -or $Version.Length -gt 17) {
        Fail 'expected a Git checkout and a three-part Inno version'
    }
    $innoVersion = "$Version+git.$revision".Substring(0, 50)
    $Work = Join-Path $env:RUNNER_TEMP 'signpath'
    $UninstallerDir = Join-Path $Work 'uninstaller'
    $SetupDir = Join-Path $Work 'unsigned-setup'
}
$IsccExe = Find-Iscc
Write-Host "ISCC: $IsccExe"

Push-Location $Root
try {
    if (-not $NoBuild -and $SignPathStage -ne 'Package') {
        $cargoArgs = @('build', '--profile', $CargoProfile, '-p', 'heronite', '-p', 'heronite-epic-login', '-p', 'heronite-ext-host', '--locked')
        # CARGO_PROFILE_QUICK_OPT_LEVEL=0 does not override per-package entries
        # inherited from [profile.release.package.*], so reset them explicitly
        # for fast unoptimised CI packaging runs.
        if ($CargoProfile -eq 'quick' -and $env:CARGO_PROFILE_QUICK_OPT_LEVEL -eq '0') {
            $pkgNames = Select-String -Path (Join-Path $Root 'Cargo.toml') -Pattern '^\[profile\.release\.package\.([A-Za-z0-9_-]+)\]' |
                ForEach-Object { $_.Matches[0].Groups[1].Value }
            foreach ($pkg in $pkgNames) {
                $cargoArgs += @('--config', "profile.quick.package.$pkg.opt-level=0")
            }
        }
        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) { Fail "cargo build failed ($LASTEXITCODE)" }
    }
    $meta = & cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { Fail "cargo metadata failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}
$BinDir = if ($SignPathStage -eq 'Package') {
    Join-Path $Work 'signed-payload'
} else {
    Join-Path $meta.target_directory $CargoProfile
}
$Exe = Join-Path $BinDir 'heronite-rs.exe'
$LoginExe = Join-Path $BinDir 'heronite-epic-login.exe'
$ExtHostExe = Join-Path $BinDir 'heronite-ext-host.exe'
# Windows on ARM can run x64 binaries under emulation, so a successful
# smoke test alone cannot establish that the payload is native.
$expectedMachine = if ($Arch -eq 'aarch64') { 0xAA64 } else { 0x8664 }
foreach ($f in @($Exe, $LoginExe, $ExtHostExe)) {
    if (-not (Test-Path -LiteralPath $f -PathType Leaf)) {
        if ($SignPathStage -eq 'Package') { Fail "missing SignPath output: $f" }
        Fail "$f not found (build it, or drop -NoBuild)"
    }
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

$isccArgs = @('/Q', "/DAppVersion=$Version", "/DAppArch=$Arch", "/DBinDir=$BinDir", "/DOutputDir=$SetupDir")
$Installer = Join-Path $Packaging 'heronite.iss'
$SignScript = Join-Path $PSScriptRoot 'sign.ps1'
if ($SignPathStage) {
    $isccArgs += "/DSignPathUninstallerDir=$UninstallerDir"
    $isccArgs += @("/DSignPathProduct=$innoProduct", "/DSignPathTextVersion=$innoVersion")
    if ($SignPathStage -eq 'Prepare') {
        # A fresh directory is essential: ISCC reuses an existing signed file.
        New-Item -ItemType Directory -Path $Work | Out-Null
        $payload = New-Item -ItemType Directory -Path (Join-Path $Work 'unsigned-payload')
        Copy-Item -LiteralPath $Exe, $LoginExe, $ExtHostExe -Destination $payload.FullName
        # SignedUninstaller=yes without a SignTool stops compilation with
        # exit 2. Accept only that specific diagnostic and a single new PE.
        $PSNativeCommandUseErrorActionPreference = $false
        $output = & $IsccExe @isccArgs $Installer 2>&1 | Out-String
        if ($LASTEXITCODE -ne 2 -or $output -notmatch 'Signed uninstaller mode is enabled') {
            Fail "unexpected first ISCC pass ($LASTEXITCODE): $output"
        }
    }
    $uninstaller = @(Get-ChildItem -LiteralPath $UninstallerDir -File -Filter 'uninst-*.e??')
    if ($uninstaller.Count -ne 1) { Fail 'expected one Inno Setup uninstaller' }
    # Sign as an .exe, then restore Inno's version- and content-specific name.
    $name = 'heronite-uninstaller.exe'
    if ($SignPathStage -eq 'Prepare') {
        $staged = Join-Path $payload.FullName $name
        Copy-Item -LiteralPath $uninstaller[0].FullName -Destination $staged
        Write-InnoMetadata $staged
        Write-Host 'Staged the Windows binaries and uninstaller for SignPath'
        exit 0
    }
    $returned = Join-Path $BinDir $name
    foreach ($f in @($Exe, $LoginExe, $ExtHostExe, $returned)) {
        $original = Join-Path $Work "unsigned-payload/$(Split-Path -Leaf $f)"
        & (Join-Path $PSScriptRoot 'verify-test-signature.ps1') -File $f -Original $original
    }
    Copy-Item -LiteralPath $returned -Destination $uninstaller[0].FullName -Force
} elseif ($Signing) {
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
# Prefer 7-Zip's maximum-effort standard Deflate (method 8, 100% compatible
# with Windows Explorer, .NET ZipFile and heronite-update's zip crate) when
# available, falling back to .NET ZipFile.
$ZipPath = Join-Path $Dist $ZipName
$entries = [ordered]@{
    'Heronite/heronite.exe'                    = $Exe
    'Heronite/helpers/heronite-epic-login.exe' = $LoginExe
    'Heronite/helpers/heronite-ext-host.exe'   = $ExtHostExe
    'Heronite/portable.txt'                    = (Join-Path $Packaging 'portable.txt')
    'Heronite/LICENSE'                         = (Join-Path $Root 'LICENSE')
}
$SevenZip = $null
$szCandidates = @()
$szCmd = Get-Command 7z.exe -ErrorAction SilentlyContinue
if ($szCmd) { $szCandidates += $szCmd.Source }
foreach ($dir in @($env:ProgramFiles, ${env:ProgramFiles(x86)})) {
    if ($dir) { $szCandidates += (Join-Path $dir '7-Zip\7z.exe') }
}
foreach ($c in $szCandidates) {
    if ($c -and (Test-Path -LiteralPath $c -PathType Leaf)) { $SevenZip = $c; break }
}
if ($SevenZip) {
    $stage = Join-Path ([IO.Path]::GetTempPath()) ('heronite-zip-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    try {
        foreach ($e in $entries.GetEnumerator()) {
            $dst = Join-Path $stage ($e.Key -replace '/', '\')
            New-Item -ItemType Directory -Force (Split-Path -Parent $dst) | Out-Null
            Copy-Item -LiteralPath $e.Value -Destination $dst -Force
        }
        Push-Location $stage
        try {
            $relPaths = @($entries.Keys | ForEach-Object { $_ -replace '/', '\' })
            & $SevenZip a -tzip -mm=Deflate -mx=9 -mfb=258 -mpass=15 -bd -y -- $ZipPath @relPaths | Out-Null
            if ($LASTEXITCODE -ne 0) { Fail "7z failed ($LASTEXITCODE)" }
        } finally {
            Pop-Location
        }
    } finally {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    }
} else {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $level = if ([Enum]::IsDefined([System.IO.Compression.CompressionLevel], 'SmallestSize')) {
        [System.IO.Compression.CompressionLevel]::SmallestSize
    } else {
        [System.IO.Compression.CompressionLevel]::Optimal
    }
    $zip = [System.IO.Compression.ZipFile]::Open($ZipPath, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($e in $entries.GetEnumerator()) {
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $e.Value, $e.Key, $level) | Out-Null
        }
    } finally {
        $zip.Dispose()
    }
}
Write-Host "wrote $ZipPath"

# Installer.
if ($Signing) {
    # Inno Setup runs this for the setup and the uninstaller; $f is the file,
    # $q a quote. The certificate settings reach sign.ps1 through the
    # environment, so no secret is on a command line.
    $isccArgs += '/DSign'
    $isccArgs += "/Sheronite=powershell.exe -NoProfile -ExecutionPolicy Bypass -File `$q$SignScript`$q `$f"
}
& $IsccExe @isccArgs $Installer
if ($LASTEXITCODE -ne 0) { Fail "ISCC failed ($LASTEXITCODE)" }
$SetupPath = Join-Path $SetupDir $SetupName
if (-not (Test-Path -LiteralPath $SetupPath)) { Fail "ISCC did not write $SetupPath" }
if ($SignPathStage) { Write-InnoMetadata $SetupPath }
Write-Host "wrote $SetupPath"

foreach ($p in @($ZipPath, $SetupPath)) {
    $item = Get-Item -LiteralPath $p
    $hash = (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLower()
    Write-Host ('{0}  {1,12:N0} bytes  sha256 {2}' -f $item.Name, $item.Length, $hash)
}
