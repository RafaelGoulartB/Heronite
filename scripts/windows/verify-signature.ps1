# Release gate. Local sign.ps1 also supports test certificates, which must
# never count as production signatures in release.yml.
param(
    [Parameter(Mandatory = $true)][string]$File,
    [Parameter(Mandatory = $true)][ValidateSet('pfx', 'signpath')][string]$Signing
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$sig = Get-AuthenticodeSignature -LiteralPath $File
if ($sig.Status -ne 'Valid' -or $sig.SignatureType -ne 'Authenticode' -or -not $sig.SignerCertificate) {
    throw "Expected a trusted Authenticode signature on $File (got $($sig.Status))"
}
if ($Signing -eq 'signpath') {
    $expected = $env:SIGNPATH_CERTIFICATE_SHA256
    if ($expected -notmatch '^[0-9a-f]{64}$' -or
        $sig.SignerCertificate.GetCertHashString([Security.Cryptography.HashAlgorithmName]::SHA256) -ne $expected) {
        throw "Unexpected SignPath release certificate on $File"
    }
}
Write-Host "Verified Authenticode signature on $File"
