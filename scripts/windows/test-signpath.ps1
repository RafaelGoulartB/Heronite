# Run after unsigned packaging. Exercise the real Inno first pass with the
# same binaries, without credentials, network requests or changes to dist.
param(
    [ValidateSet('x86_64', 'aarch64')]
    [string]$Arch = 'x86_64',
    [ValidateSet('quick', 'release')]
    [string]$CargoProfile = 'release'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$configs = Join-Path $Root 'packaging\windows\signpath'
$previousTemp = $env:RUNNER_TEMP
$temp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temp | Out-Null
try {
    $env:RUNNER_TEMP = $temp
    & "$PSScriptRoot/package.ps1" -NoBuild -Arch $Arch -CargoProfile $CargoProfile -SignPathStage Prepare
    if ($LASTEXITCODE -ne 0) { throw 'Failed to prepare SignPath inputs' }

    [xml]$payload = Get-Content -Raw "$configs/windows-payload.xml"
    $expected = $payload.'artifact-configuration'.'zip-file'.'pe-file-set'.include.path | Sort-Object
    $files = Get-ChildItem -File "$env:RUNNER_TEMP/signpath/unsigned-payload" | Sort-Object Name
    if (($files.Name -join '|') -cne ($expected -join '|')) { throw 'SignPath payload differs from windows-payload.xml' }

    [xml]$setup = Get-Content -Raw "$configs/windows-setup.xml"
    $name = $setup.'artifact-configuration'.'zip-file'.'pe-file'.path.Replace('${arch}', $Arch)
    $installer = Get-Item -LiteralPath (Join-Path $Root "dist/$name")
    $version = $installer.VersionInfo.ProductVersion.TrimEnd(' ')
    foreach ($file in @($files) + $installer) {
        $info = $file.VersionInfo
        if ($info.ProductName.TrimEnd(' ') -cne 'Heronite' -or $info.ProductVersion.TrimEnd(' ') -cne $version) {
            throw "Unexpected product or version in $file"
        }
        try {
            & "$PSScriptRoot/verify-signature.ps1" -File $file.FullName -Signing signpath
        } catch {
            if ($_.Exception.Message -notlike 'Expected a trusted Authenticode signature*') { throw }
            continue
        }
        throw "Unsigned file accepted as a release signature: $file"
    }
    Write-Host "SignPath inputs and unsigned file rejection passed ($Arch)"
} finally {
    $env:RUNNER_TEMP = $previousTemp
    Remove-Item -LiteralPath $temp -Recurse -Force
}
