# Isolated Inno probe. No Cargo, signing tool, credentials or executable payload.
#Requires -Version 7.4
param(
    [Parameter(Mandatory)][ValidateSet('x86_64','aarch64')][string]$Arch,
    [Parameter(Mandatory)][string]$Iscc,
    [Parameter(Mandatory)][string]$WorkspaceVersion
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Installer = Join-Path $Root 'packaging/windows/heronite.iss'
$Iscc = (Get-Item -LiteralPath $Iscc).FullName
$expectedRunner = if ($Arch -eq 'aarch64') { 'ARM64' } else { 'X64' }
if ($env:RUNNER_ARCH -cne $expectedRunner) { throw "Expected a native $expectedRunner runner" }
$revision = & git -C $Root rev-parse --verify HEAD
if ($LASTEXITCODE -ne 0 -or $revision -cnotmatch '^[0-9a-f]{40}$' -or $revision -cne $env:GITHUB_SHA) {
    throw 'Expected the dispatched commit'
}

function Assert-Metadata([string]$Path) {
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    $numeric = "$($info.ProductMajorPart).$($info.ProductMinorPart).$($info.ProductBuildPart).$($info.ProductPrivatePart)"
    # No trimming. JSON delimiters keep trailing spaces visible in the log.
    Write-Host "[$Arch $Version] $(Split-Path -Leaf $Path) numeric=$numeric"
    Write-Host "ProductName[$($info.ProductName.Length)]=$(ConvertTo-Json -Compress $info.ProductName)"
    Write-Host "ProductVersion[$($info.ProductVersion.Length)]=$(ConvertTo-Json -Compress $info.ProductVersion)"
    if (-not [string]::Equals($info.ProductName, $innoProduct, [StringComparison]::Ordinal) -or
        -not [string]::Equals($info.ProductVersion, $innoVersion, [StringComparison]::Ordinal) -or
        $numeric -cne "$Version.0") {
        throw "Unexpected raw or numeric product metadata in $Path"
    }
}

function Assert-SignatureNeeded([string]$Status) {
    # Keep verbose status messages here to distinguish creation from reuse.
    $log = & $Iscc @options "/DSignPathUninstallerDir=$UninstallerDir" $Installer 2>&1 | Out-String
    if ($LASTEXITCODE -ne 2 -or -not $log.Contains($Status) -or
        -not $log.Contains('Signed uninstaller mode is enabled') -or (Test-Path -LiteralPath $setup)) {
        throw "Expected '$Status' and a request for an external signature ($LASTEXITCODE): $log"
    }
    $files = @(Get-ChildItem -File -LiteralPath $UninstallerDir -Filter 'uninst-*.e??')
    if ($files.Count -ne 1) { throw 'Expected exactly one Inno uninstaller' }
    return $files[0].FullName
}

$temp = Join-Path $env:RUNNER_TEMP ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temp | Out-Null
try {
    $BinDir = Join-Path $temp 'bin'
    New-Item -ItemType Directory -Path $BinDir | Out-Null
    foreach ($name in 'heronite-rs.exe','heronite-epic-login.exe','heronite-ext-host.exe') {
        Set-Content -LiteralPath (Join-Path $BinDir $name) -Value 'Inert text fixture'
    }
    foreach ($Version in (@($WorkspaceVersion, '0.0.0', '10.0.0', '10.22.333', '65535.65535.65535') | Select-Object -Unique)) {
        if ($Version -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+$' -or $Version.Length -gt 17) {
            throw 'Expected a three-part Inno version'
        }
        # Same definitions as package.ps1. Independently check the retained Git prefix.
        $innoProduct = 'Heronite - Windows application installer and removal utility'
        $innoVersion = "$Version+git.$revision".Substring(0, 50)
        $prefixLength = 50 - $Version.Length - '+git.'.Length
        if ($innoProduct.Length -ne 60 -or $innoVersion.Length -ne 50 -or
            $prefixLength -lt 28 -or $prefixLength -gt 40 -or
            $innoVersion -cne ($Version + '+git.' + $revision.Substring(0, $prefixLength))) {
            throw "Unexpected field width or truncated version for $Version"
        }
        $out = Join-Path $temp $Version
        New-Item -ItemType Directory -Path $out | Out-Null
        $UninstallerDir = Join-Path $out 'uninstaller'
        $setup = Join-Path $out "Heronite-Setup-$Arch.exe"
        $options = @("/DAppVersion=$Version", "/DAppArch=$Arch", "/DBinDir=$BinDir", "/DOutputDir=$out",
                     "/DSignPathProduct=$innoProduct", "/DSignPathTextVersion=$innoVersion")

        $original = Assert-SignatureNeeded 'Creating new signed uninstaller file'
        $hash = (Get-FileHash -LiteralPath $original -Algorithm SHA256).Hash
        $staged = Join-Path $out 'heronite-uninstaller.exe'
        Copy-Item -LiteralPath $original -Destination $staged
        Assert-Metadata $staged

        # Restore the original name with identical unsigned bytes. ISCC must
        # reuse the file and stop again because no signature was supplied.
        Copy-Item -LiteralPath $staged -Destination $original -Force
        $reused = Assert-SignatureNeeded 'Using existing signed uninstaller file'
        if ($reused -cne $original -or (Get-FileHash -LiteralPath $reused -Algorithm SHA256).Hash -cne $hash) {
            throw 'The unsigned uninstaller changed between passes'
        }
        Write-Host 'ISCC reused the same unsigned file and still required a signature'

        # Separate unsigned build solely to inspect the Setup resource.
        & $Iscc /Q @options $Installer
        if ($LASTEXITCODE -ne 0) { throw "Unsigned Setup fixture failed ($LASTEXITCODE)" }
        Assert-Metadata $setup
    }
} finally {
    Remove-Item -Recurse -Force -LiteralPath $temp
}
